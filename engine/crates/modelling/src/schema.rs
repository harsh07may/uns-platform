//! The engine's own tables, and reading models out of them.
//!
//! Postgres is the source of truth for configuration. The JSON fixtures in
//! `testdata/models/` only seed it; Plan 3's control API will later write these
//! same tables, which is why the constraints that matter are expressed in the
//! schema and not only in `validate`.
//!
//! The tables are created at every boot with `CREATE TABLE IF NOT EXISTS`:
//! `deploy/timescale/init.sql` runs only on an empty volume and there is no
//! migration runner, so the engine owns its schema. It owns only its own —
//! nothing here reads, writes or alters `samples` or `topics`.

use std::path::Path;
use std::str::FromStr;

use chrono::{DateTime, NaiveTime, Utc};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_postgres::error::SqlState;
use tokio_postgres::Client;

use crate::model::{
    validate, AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, ModelError, Rule,
    RuleId, RuleKind, ShiftCalendar, Tz,
};

/// Keyed on `(model_revision, …)` throughout: a revision is the unit a model is
/// deployed, replaced and published under.
///
/// Three constraints are the database's and not only `validate`'s, because the
/// control API will write here too: a rule may only reference an attribute of
/// its own revision, one path belongs to one attribute and one KPI, and an
/// `oee` KPI cannot exist without an ideal cycle time.
const DDL: &str = "
CREATE TABLE IF NOT EXISTS models (
    revision  TEXT PRIMARY KEY,
    root      TEXT NOT NULL,
    seeded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- NULL takes the engine's default. Added after the table first shipped, so
    -- the ALTER below is what an existing database gets.
    sealing_fallback_s DOUBLE PRECISION,
    -- The lifecycle. A row that existed before these columns is `active`,
    -- which is what every row meant when `state` did not exist.
    state       TEXT NOT NULL DEFAULT 'active'
                CHECK (state IN ('draft', 'active', 'retired')),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    activated_at TIMESTAMPTZ,
    created_by  TEXT
);
ALTER TABLE models ADD COLUMN IF NOT EXISTS sealing_fallback_s DOUBLE PRECISION;
ALTER TABLE models ADD COLUMN IF NOT EXISTS state TEXT NOT NULL DEFAULT 'active'
    CHECK (state IN ('draft', 'active', 'retired'));
ALTER TABLE models ADD COLUMN IF NOT EXISTS created_at TIMESTAMPTZ NOT NULL DEFAULT now();
ALTER TABLE models ADD COLUMN IF NOT EXISTS activated_at TIMESTAMPTZ;
ALTER TABLE models ADD COLUMN IF NOT EXISTS created_by TEXT;

CREATE TABLE IF NOT EXISTS model_shifts (
    model_revision TEXT PRIMARY KEY REFERENCES models (revision) ON DELETE CASCADE,
    tz             TEXT   NOT NULL,
    starts         TIME[] NOT NULL DEFAULT '{}'
);

CREATE TABLE IF NOT EXISTS model_attributes (
    model_revision TEXT   NOT NULL REFERENCES models (revision) ON DELETE CASCADE,
    id             BIGINT NOT NULL,
    path           TEXT   NOT NULL,
    raw_topic      TEXT   NOT NULL,
    gateway        TEXT   NOT NULL,
    source         TEXT   NOT NULL,
    kind           TEXT   NOT NULL,
    transform      JSONB  NOT NULL,
    unit           TEXT,
    PRIMARY KEY (model_revision, id),
    UNIQUE (model_revision, path)
);

CREATE TABLE IF NOT EXISTS model_rules (
    model_revision TEXT   NOT NULL REFERENCES models (revision) ON DELETE CASCADE,
    id             BIGINT NOT NULL,
    attr           BIGINT NOT NULL,
    kind           JSONB  NOT NULL,
    event          TEXT   NOT NULL,
    PRIMARY KEY (model_revision, id),
    FOREIGN KEY (model_revision, attr)
        REFERENCES model_attributes (model_revision, id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS model_kpis (
    model_revision     TEXT   NOT NULL REFERENCES models (revision) ON DELETE CASCADE,
    id                 BIGINT NOT NULL,
    path               TEXT   NOT NULL,
    kind               TEXT   NOT NULL,
    inputs             JSONB  NOT NULL,
    unit               TEXT,
    ideal_cycle_time_s DOUBLE PRECISION,
    PRIMARY KEY (model_revision, id),
    UNIQUE (model_revision, path),
    CHECK (kind <> 'oee' OR ideal_cycle_time_s IS NOT NULL)
);

-- Who asked for which change, and what happened. Append-only by convention
-- and by code: nothing in this crate updates or deletes a row, because a
-- trail that can be edited answers nothing. The engine never reads it; it is
-- written by the control API and read by a person.
--
-- `document` is the model or configuration exactly as submitted, so the trail
-- answers `what did we activate on the 14th` after the revision is retired or
-- the draft deleted -- the only way to answer it then.
--
-- `outcome` is checked because queries filter on it and it is a closed set;
-- `action` is not, because every increment that adds an endpoint adds one.
CREATE TABLE IF NOT EXISTS control_audit (
    id       BIGSERIAL PRIMARY KEY,
    at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    actor    TEXT NOT NULL,
    action   TEXT NOT NULL,
    subject  TEXT NOT NULL,
    document JSONB,
    outcome  TEXT NOT NULL CHECK (outcome IN ('accepted', 'refused', 'failed')),
    detail   TEXT
);
CREATE INDEX IF NOT EXISTS control_audit_at ON control_audit (at DESC);
CREATE INDEX IF NOT EXISTS control_audit_subject ON control_audit (subject, at DESC);
";

/// How many times a lost `CREATE TABLE IF NOT EXISTS` race is retried.
///
/// `IF NOT EXISTS` is not atomic. Two connections creating the same table at
/// once both pass the existence check, and the loser fails on the catalogue's
/// own unique index -- SQLSTATE 23505 on `pg_type_typname_nsp_index` -- or with
/// 42P07. This is reproducible rather than theoretical: it failed these tests
/// on every fresh database until this retry existed. A retry finds the table
/// the winner created and `IF NOT EXISTS` skips it, so one is normally enough.
const CREATE_RETRIES: usize = 3;

fn lost_a_create_race(e: &tokio_postgres::Error) -> bool {
    matches!(
        e.code(),
        Some(&SqlState::UNIQUE_VIOLATION)
            | Some(&SqlState::DUPLICATE_TABLE)
            | Some(&SqlState::DUPLICATE_OBJECT)
    )
}

/// One active revision per root, which is the lifecycle's whole point.
///
/// `root` is the line's identity: a revision that changes its root changes
/// every topic it publishes, so it *is* a different line. There is deliberately
/// no separate `line` column -- `model.schema.json` is
/// `additionalProperties: false`, so one could not come from the document, and
/// it would duplicate `root` under another name.
///
/// This index turns the engine's boot-time refusal of a topic collision into a
/// guarantee: the collision can no longer be written.
const ONE_ACTIVE_PER_ROOT: &str = "CREATE UNIQUE INDEX IF NOT EXISTS models_one_active_per_root
         ON models (root) WHERE state = 'active'";

/// Retires every active revision but one per root, keeping the lowest by
/// revision string.
///
/// A database written before `state` existed can hold two models on one root.
/// The engine already refuses to run the second -- `boot` rejects the topic
/// collision and keeps the first by revision order -- so this changes which
/// row is *recorded* as active, never which model runs. Without it the index
/// below could never be created on such a database, and the engine would fail
/// to boot for good.
const RETIRE_DUPLICATE_ACTIVES: &str = "
UPDATE models SET state = 'retired'
 WHERE state = 'active'
   AND revision NOT IN (
       SELECT DISTINCT ON (root) revision
         FROM models WHERE state = 'active'
        ORDER BY root, revision)";

/// Creates the engine's tables if they are not there. Safe at every boot, and
/// safe when two processes boot at once.
pub async fn ensure_schema(client: &Client) -> Result<(), ModelError> {
    let mut attempts = 0usize;
    loop {
        match client.batch_execute(DDL).await {
            Ok(()) => break,
            Err(e) => {
                attempts += 1;
                if attempts > CREATE_RETRIES || !lost_a_create_race(&e) {
                    return Err(e.into());
                }
            }
        }
    }

    // Before the index, not after: the index cannot be created while a root
    // holds two active revisions, and a database from before the lifecycle
    // existed may.
    let retired = client.execute(RETIRE_DUPLICATE_ACTIVES, &[]).await?;
    if retired > 0 {
        tracing::warn!(
            retired,
            "two or more revisions of one line were recorded active; the lowest \
             revision of each line stays active and the rest are now retired. \
             The engine was already running only the first of each -- this \
             records what it was already doing."
        );
    }

    attempts = 0;
    loop {
        match client.batch_execute(ONE_ACTIVE_PER_ROOT).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                attempts += 1;
                if attempts > CREATE_RETRIES || !lost_a_create_race(&e) {
                    return Err(e.into());
                }
            }
        }
    }
}

/// What seeding a file did.
///
/// Seeding is idempotent, and has to be: compose runs the engine with
/// `--seed-dir` on *every* boot, and a seed that re-activated a fixture would
/// violate `models_one_active_per_root` the moment an operator activated their
/// own revision of that line -- making the engine crash-loop under
/// `restart: unless-stopped`, with the stored configuration unreachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seeded {
    /// The revision was already stored. Nothing was written, in any state: a
    /// revision's meaning must not change, or every stored sample carrying it
    /// becomes unattributable.
    AlreadyStored,
    /// Written as a draft, because this line already has an active revision
    /// that someone chose. Worth saying out loud at boot, because it reads
    /// like a failed seed otherwise: the fixture for this line will never take
    /// effect again until it is activated.
    Draft,
    /// Written and active: this line had no active revision.
    Active,
}

impl Seeded {
    pub fn as_str(self) -> &'static str {
        match self {
            Seeded::AlreadyStored => "already stored",
            Seeded::Draft => "stored as a draft",
            Seeded::Active => "stored and active",
        }
    }
}

/// The revision a seed file holds, and what seeding it did.
#[derive(Debug, Clone)]
pub struct Seed {
    pub revision: String,
    pub outcome: Seeded,
}

/// How many times a lost race for a root's active slot is retried.
///
/// Two engines booting at once can both find no active revision for a root;
/// the loser violates `models_one_active_per_root`. One retry is enough: the
/// second pass finds the winner's row and writes a draft instead.
const ACTIVE_RETRIES: usize = 2;

fn lost_the_active_slot(e: &ModelError) -> bool {
    let ModelError::Database(e) = e else {
        return false;
    };
    e.code() == Some(&SqlState::UNIQUE_VIOLATION)
}

/// Reads a model from JSON, validates it, and stores it if the revision is new.
///
/// Validation runs before anything is written, so a model with three problems
/// reports all three rather than failing on whichever constraint the database
/// reached first.
pub async fn seed_from_json(client: &Client, path: &Path) -> Result<Seed, ModelError> {
    let json = std::fs::read_to_string(path).map_err(|source| ModelError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let model = Model::from_json(&json)?;
    validate(&model).map_err(|problems| ModelError::Invalid {
        revision: model.revision.clone(),
        problems,
    })?;

    let mut attempts = 0usize;
    loop {
        match seed_once(client, &model).await {
            Ok(outcome) => {
                return Ok(Seed {
                    revision: model.revision,
                    outcome,
                })
            }
            Err(e) => {
                attempts += 1;
                if attempts >= ACTIVE_RETRIES || !lost_the_active_slot(&e) {
                    return Err(e);
                }
            }
        }
    }
}

/// Runs `body` in a transaction, committing on success and rolling back on
/// any error.
///
/// `&Client` rather than `&mut Client` is the interface the rest of the engine
/// holds -- the router, the service and the control API all share one
/// connection behind an `Arc` -- so the transaction is driven by statement
/// rather than by `Client::transaction`.
///
/// Every write in this module needs it for the same reason: a half-written
/// revision loads as a model with attributes and no rules, which looks like a
/// working model that never fires -- and worse, its `models` row alone makes
/// that revision unwritable for ever, since a revision that exists is refused
/// in every state.
///
/// The explicit `ROLLBACK` is belt and braces, and known to be: Postgres puts
/// a transaction into an aborted state at the first failed statement, and
/// `COMMIT` on an aborted transaction discards everything anyway. So for every
/// error reachable today -- all of which are either a database error or raised
/// before any write -- rolling back and committing are the same thing, and
/// `tests/lifecycle.rs` cannot tell them apart. It stays because the next
/// operation to return a *logical* error after a successful statement would
/// otherwise commit that statement, which is a hard failure to see and a
/// one-word fix to prevent.
pub async fn transact<T, Fut>(client: &Client, body: impl FnOnce() -> Fut) -> Result<T, ModelError>
where
    Fut: std::future::Future<Output = Result<T, ModelError>>,
{
    client.batch_execute("BEGIN").await?;
    match body().await {
        Ok(value) => {
            client.batch_execute("COMMIT").await?;
            Ok(value)
        }
        Err(e) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(e)
        }
    }
}

async fn seed_once(client: &Client, model: &Model) -> Result<Seeded, ModelError> {
    transact(client, || seed_within(client, model)).await
}

async fn seed_within(client: &Client, m: &Model) -> Result<Seeded, ModelError> {
    let stored = client
        .query_opt(
            "SELECT state FROM models WHERE revision = $1",
            &[&m.revision],
        )
        .await?;
    if stored.is_some() {
        return Ok(Seeded::AlreadyStored);
    }

    let taken = client
        .query_opt(
            "SELECT revision FROM models WHERE root = $1 AND state = 'active'",
            &[&m.root],
        )
        .await?
        .is_some();
    let state = if taken { "draft" } else { "active" };

    // A seed has no author: it is a file the deployment put there.
    write(client, m, state, None).await?;
    Ok(if taken { Seeded::Draft } else { Seeded::Active })
}

async fn write(
    client: &Client,
    m: &Model,
    state: &str,
    created_by: Option<&str>,
) -> Result<(), ModelError> {
    // Replace rather than merge: the children cascade, so a revision rewritten
    // after an attribute was removed does not keep the removed one. Nothing in
    // the system rewrites a revision today -- seeding skips one that exists and
    // the control API refuses one -- but the delete keeps that a property of
    // this function rather than of its callers.
    client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await?;
    client
        .execute(
            "INSERT INTO models
               (revision, root, sealing_fallback_s, state, activated_at, created_by)
             VALUES ($1, $2, $3, $4, CASE WHEN $4 = 'active' THEN now() END, $5)",
            &[
                &m.revision,
                &m.root,
                &m.sealing_fallback_s,
                &state,
                &created_by,
            ],
        )
        .await?;
    client
        .execute(
            "INSERT INTO model_shifts (model_revision, tz, starts) VALUES ($1, $2, $3)",
            &[&m.revision, &m.shifts.tz.name(), &m.shifts.starts],
        )
        .await?;

    // Attributes first: a rule's attribute reference is a foreign key.
    for a in &m.attributes {
        client
            .execute(
                "INSERT INTO model_attributes
                   (model_revision, id, path, raw_topic, gateway, source, kind, transform, unit)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                &[
                    &m.revision,
                    &i64::from(a.id.0),
                    &a.path,
                    &a.raw_topic,
                    &a.gateway,
                    &a.source,
                    &a.kind.as_str(),
                    &serde_json::to_value(&a.transform)?,
                    &a.unit,
                ],
            )
            .await?;
    }
    for r in &m.rules {
        client
            .execute(
                "INSERT INTO model_rules (model_revision, id, attr, kind, event)
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &m.revision,
                    &i64::from(r.id.0),
                    &i64::from(r.attr.0),
                    &serde_json::to_value(&r.kind)?,
                    &r.event,
                ],
            )
            .await?;
    }
    for k in &m.kpis {
        client
            .execute(
                "INSERT INTO model_kpis
                   (model_revision, id, path, kind, inputs, unit, ideal_cycle_time_s)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &m.revision,
                    &i64::from(k.id.0),
                    &k.path,
                    &k.kind.as_str(),
                    &serde_json::to_value(&k.inputs)?,
                    &k.unit,
                    &k.ideal_cycle_time_s,
                ],
            )
            .await?;
    }
    Ok(())
}

/// The revisions `load_models` would load, in the order it would.
pub async fn active_revisions(client: &Client) -> Result<Vec<String>, ModelError> {
    let rows = client
        .query(
            "SELECT revision FROM models WHERE state = 'active' ORDER BY revision",
            &[],
        )
        .await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

/// Every **active** model, each with its attributes, rules and KPIs. Ordered by
/// id within a model, so a seeded model and a loaded one compare equal.
///
/// Drafts and retired revisions are stored, readable through the control API,
/// and not run. That is the whole lifecycle: a model takes effect when it is
/// activated, not when it is written.
pub async fn load_models(client: &Client) -> Result<Vec<Model>, ModelError> {
    // One snapshot across all four tables. The reads below are separate
    // statements, and a write landing between two of them would otherwise
    // return a torn model: one revision's attributes with another revision's
    // rules. That loads as a working model whose rules never fire. The write
    // that moves under this reader is activation — retiring the revision a
    // line is running and activating another, one transaction in the control
    // API — which this filter makes visible as attributes and rules from two
    // different revisions. Repeatable read gives every statement the snapshot
    // the first one took; read only, because nothing here writes.
    client
        .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await?;
    match read_models(client).await {
        Ok(models) => {
            client.batch_execute("COMMIT").await?;
            Ok(models)
        }
        Err(e) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(e)
        }
    }
}

/// Every stored revision of every line with its state, read statement by
/// statement: for a caller that is in a transaction of its own already, which
/// [`load_models`] would end.
pub async fn read_revisions(client: &Client) -> Result<Vec<(Model, String)>, ModelError> {
    let rows = client
        .query(
            "SELECT revision, root, sealing_fallback_s, state FROM models ORDER BY revision",
            &[],
        )
        .await?;
    let mut models = Vec::with_capacity(rows.len());
    for row in rows {
        let state: String = row.get("state");
        models.push((hydrate(client, row).await?, state));
    }
    Ok(models)
}

async fn read_models(client: &Client) -> Result<Vec<Model>, ModelError> {
    let rows = client
        .query(
            "SELECT revision, root, sealing_fallback_s FROM models
              WHERE state = 'active'
              ORDER BY revision",
            &[],
        )
        .await?;

    let mut models = Vec::with_capacity(rows.len());
    for row in rows {
        models.push(hydrate(client, row).await?);
    }
    Ok(models)
}

async fn load_shifts(client: &Client, revision: &str) -> Result<ShiftCalendar, ModelError> {
    let Some(row) = client
        .query_opt(
            "SELECT tz, starts FROM model_shifts WHERE model_revision = $1",
            &[&revision],
        )
        .await?
    else {
        // No calendar authored: one 24-hour shift from 00:00, UTC.
        return Ok(ShiftCalendar::default());
    };

    let name: String = row.get("tz");
    let tz = Tz::from_str(&name).map_err(|_| ModelError::Corrupt {
        revision: revision.to_string(),
        detail: format!("{name:?} is not an IANA timezone"),
    })?;
    let starts: Vec<NaiveTime> = row.get("starts");
    Ok(ShiftCalendar { tz, starts })
}

async fn load_attributes(client: &Client, revision: &str) -> Result<Vec<Attribute>, ModelError> {
    let rows = client
        .query(
            "SELECT id, path, raw_topic, gateway, source, kind, transform, unit
               FROM model_attributes WHERE model_revision = $1 ORDER BY id",
            &[&revision],
        )
        .await?;

    rows.iter()
        .map(|row| {
            let kind: String = row.get("kind");
            Ok(Attribute {
                id: AttrId(id_from_row(revision, row.get("id"))?),
                path: row.get("path"),
                raw_topic: row.get("raw_topic"),
                gateway: row.get("gateway"),
                source: row.get("source"),
                kind: enum_from_text::<AttrKind>(revision, "kind", &kind)?,
                transform: serde_json::from_value(row.get("transform"))?,
                unit: row.get("unit"),
            })
        })
        .collect()
}

async fn load_rules(client: &Client, revision: &str) -> Result<Vec<Rule>, ModelError> {
    let rows = client
        .query(
            "SELECT id, attr, kind, event FROM model_rules
               WHERE model_revision = $1 ORDER BY id",
            &[&revision],
        )
        .await?;

    rows.iter()
        .map(|row| {
            Ok(Rule {
                id: RuleId(id_from_row(revision, row.get("id"))?),
                attr: AttrId(id_from_row(revision, row.get("attr"))?),
                kind: serde_json::from_value::<RuleKind>(row.get("kind"))?,
                event: row.get("event"),
            })
        })
        .collect()
}

async fn load_kpis(client: &Client, revision: &str) -> Result<Vec<Kpi>, ModelError> {
    let rows = client
        .query(
            "SELECT id, path, kind, inputs, unit, ideal_cycle_time_s FROM model_kpis
               WHERE model_revision = $1 ORDER BY id",
            &[&revision],
        )
        .await?;

    rows.iter()
        .map(|row| {
            let kind: String = row.get("kind");
            Ok(Kpi {
                id: KpiId(id_from_row(revision, row.get("id"))?),
                path: row.get("path"),
                kind: enum_from_text::<KpiKind>(revision, "kind", &kind)?,
                inputs: serde_json::from_value::<Vec<KpiInput>>(row.get("inputs"))?,
                unit: row.get("unit"),
                ideal_cycle_time_s: row.get("ideal_cycle_time_s"),
            })
        })
        .collect()
}

/// The ids are `u32` in the model and `BIGINT` in the database, which is the
/// wider of the two. A stored id outside the range is a corrupt row, not a
/// silent truncation.
fn id_from_row(revision: &str, stored: i64) -> Result<u32, ModelError> {
    u32::try_from(stored).map_err(|_| ModelError::Corrupt {
        revision: revision.to_string(),
        detail: format!("id {stored} is outside the range of an id"),
    })
}

/// A kind is stored under the name the model file uses -- `as_str` writes it,
/// serde reads it back, and an in-file test pins the two together. A stored
/// name the types no longer know is a corrupt row, not a panic.
fn enum_from_text<T: DeserializeOwned>(
    revision: &str,
    field: &str,
    stored: &str,
) -> Result<T, ModelError> {
    serde_json::from_value(serde_json::Value::String(stored.to_string())).map_err(|_| {
        ModelError::Corrupt {
            revision: revision.to_string(),
            detail: format!("{stored:?} is not a known {field}"),
        }
    })
}

// --- the lifecycle, as the control API drives it ---------------------------

/// One stored revision of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub revision: String,
    /// `draft`, `active` or `retired`.
    pub state: String,
    pub created_at: DateTime<Utc>,
    pub activated_at: Option<DateTime<Utc>>,
    pub created_by: Option<String>,
}

/// One line: its root, and every revision stored against it.
///
/// The line is the unit a person thinks in — "the bottling line" — and `root`
/// is its identity, so this is the grouping the console lists rather than a
/// flat list of revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub root: String,
    pub revisions: Vec<Revision>,
}

impl Line {
    /// The revision this line is configured to run, if it has one.
    ///
    /// Configured, not running: the engine notices a moment later and may refuse
    /// it, so what it has actually loaded is a separate fact, published on its health
    /// and read by `control::engine::Loaded`.
    pub fn active(&self) -> Option<&Revision> {
        self.revisions.iter().find(|r| r.state == "active")
    }
}

/// Every line, with its revisions, newest-looking first within each line.
///
/// Ordered by revision descending inside a line because a revision string is
/// usually dated (`2026-12-09.1`), so that puts the likely newest draft at the
/// top of a list. It is *not* treated as an ordering anywhere a decision
/// depends on it: a revision string is not ordered by age, which is why
/// activation is explicit rather than "run the newest".
pub async fn lines(client: &Client) -> Result<Vec<Line>, ModelError> {
    let rows = client
        .query(
            "SELECT root, revision, state, created_at, activated_at, created_by
               FROM models
              ORDER BY root, revision DESC",
            &[],
        )
        .await?;

    let mut lines: Vec<Line> = Vec::new();
    for row in rows {
        let root: String = row.get("root");
        let revision = Revision {
            revision: row.get("revision"),
            state: row.get("state"),
            created_at: row.get("created_at"),
            activated_at: row.get("activated_at"),
            created_by: row.get("created_by"),
        };
        match lines.last_mut() {
            Some(line) if line.root == root => line.revisions.push(revision),
            _ => lines.push(Line {
                root,
                revisions: vec![revision],
            }),
        }
    }
    Ok(lines)
}

/// One stored revision, whatever state it is in.
///
/// Drafts and retired revisions are readable: the control API serves them for
/// editing and for comparison, which is most of what the lifecycle is for.
pub async fn load_model(client: &Client, revision: &str) -> Result<Option<Model>, ModelError> {
    client
        .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await?;
    match read_model(client, revision).await {
        Ok(model) => {
            client.batch_execute("COMMIT").await?;
            Ok(model)
        }
        Err(e) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(e)
        }
    }
}

async fn read_model(client: &Client, revision: &str) -> Result<Option<Model>, ModelError> {
    let Some(row) = client
        .query_opt(
            "SELECT revision, root, sealing_fallback_s FROM models WHERE revision = $1",
            &[&revision],
        )
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(hydrate(client, row).await?))
}

/// Fills in a model's four child tables from its `models` row.
async fn hydrate(client: &Client, row: tokio_postgres::Row) -> Result<Model, ModelError> {
    let revision: String = row.get("revision");
    Ok(Model {
        root: row.get("root"),
        sealing_fallback_s: row.get("sealing_fallback_s"),
        shifts: load_shifts(client, &revision).await?,
        attributes: load_attributes(client, &revision).await?,
        rules: load_rules(client, &revision).await?,
        kpis: load_kpis(client, &revision).await?,
        revision,
    })
}

/// The state a revision is stored in, if it is stored at all.
async fn state_of(client: &Client, revision: &str) -> Result<Option<String>, ModelError> {
    Ok(client
        .query_opt("SELECT state FROM models WHERE revision = $1", &[&revision])
        .await?
        .map(|row| row.get("state")))
}

/// Stores a model as a draft: readable, not run until it is activated.
///
/// What a lifecycle operation records about the person who asked for it.
///
/// Passed *into* the operation rather than written beside it, so the audit row
/// lands in the same transaction as the change. The two failures that
/// separates are both lies: a change that committed with no row to show for
/// it, and a row describing a change that rolled back.
#[derive(Debug, Clone, Copy)]
pub struct Audit<'a> {
    /// Whoever the caller can name. Today the control API's token label; a
    /// user id fits the column unchanged once a UI has sessions.
    pub actor: &'a str,
    /// The document as submitted, where there was one.
    pub document: Option<&'a Value>,
}

impl<'a> Audit<'a> {
    pub fn by(actor: &'a str) -> Self {
        Self {
            actor,
            document: None,
        }
    }

    pub fn submitting(actor: &'a str, document: &'a Value) -> Self {
        Self {
            actor,
            document: Some(document),
        }
    }
}

/// What was asked for. `as_str` is the stored value, and the strings are a
/// wire contract: a query for everything that activated a revision reads
/// them, so renaming one rewrites history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    CreateDraft,
    Activate,
    DeleteDraft,
    /// A browse of a device: not a change to anything, but an outward action
    /// this service caused -- a session opened on somebody's PLC, with
    /// credentials -- so it leaves the same trail a write does.
    Discover,
    /// First-run setup: the first administrator created.
    Setup,
    /// A sign-in, accepted or refused. Never carries the password.
    SignIn,
    UserCreate,
    UserUpdate,
    PasswordSet,
    TokenCreate,
    TokenRevoke,
    ConnectionCreate,
    ConnectionUpdate,
    ConnectionDelete,
    DestinationCreate,
    DestinationUpdate,
    DestinationDelete,
    /// It is sent an empty list with its password, so it leaves a trail as
    /// `Discover` does.
    DestinationTest,
    RouteCreate,
    RouteUpdate,
    RouteDelete,
    /// How long readings are kept.
    StorageUpdate,
    AlarmAcknowledge,
    AlarmRuleCreate,
    AlarmRuleUpdate,
    AlarmRuleDelete,
    CodeTableCreate,
    CodeTableUpdate,
    CodeTableDelete,
    /// The setup was taken out of this install as a file, or one brought in.
    BundleExport,
    BundleImport,
    BackupCreate,
    BackupRestore,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::CreateDraft => "create_draft",
            Action::Activate => "activate",
            Action::DeleteDraft => "delete_draft",
            Action::Discover => "discover",
            Action::Setup => "setup",
            Action::SignIn => "sign_in",
            Action::UserCreate => "user_create",
            Action::UserUpdate => "user_update",
            Action::PasswordSet => "password_set",
            Action::TokenCreate => "token_create",
            Action::TokenRevoke => "token_revoke",
            Action::ConnectionCreate => "connection_create",
            Action::ConnectionUpdate => "connection_update",
            Action::ConnectionDelete => "connection_delete",
            Action::DestinationCreate => "destination_create",
            Action::DestinationUpdate => "destination_update",
            Action::DestinationDelete => "destination_delete",
            Action::DestinationTest => "destination_test",
            Action::RouteCreate => "route_create",
            Action::RouteUpdate => "route_update",
            Action::RouteDelete => "route_delete",
            Action::StorageUpdate => "storage_update",
            Action::AlarmAcknowledge => "alarm_acknowledge",
            Action::AlarmRuleCreate => "alarm_rule_create",
            Action::AlarmRuleUpdate => "alarm_rule_update",
            Action::AlarmRuleDelete => "alarm_rule_delete",
            Action::CodeTableCreate => "code_table_create",
            Action::CodeTableUpdate => "code_table_update",
            Action::CodeTableDelete => "code_table_delete",
            Action::BundleExport => "bundle_export",
            Action::BundleImport => "bundle_import",
            Action::BackupCreate => "backup_create",
            Action::BackupRestore => "backup_restore",
        }
    }
}

/// How it ended. The `CHECK` on the column holds the same three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The change was made.
    Accepted,
    /// The service refused it: invalid, in the wrong state, in conflict.
    Refused,
    /// The service meant to make it and could not -- a broker that would not
    /// take the publish, a query that failed. Separate from `refused` because
    /// one is the caller's problem and the other is ours.
    Failed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Accepted => "accepted",
            Outcome::Refused => "refused",
            Outcome::Failed => "failed",
        }
    }
}

/// Appends one row to the trail.
///
/// Public because a refusal has no transaction to join: a trail holding only
/// the writes that succeeded answers "what changed" but not "what was
/// attempted", and the attempts are what an operator reads it for. Called on
/// the same client inside an open transaction, it joins that transaction,
/// which is how the lifecycle operations below use it.
pub async fn record(
    client: &Client,
    action: Action,
    subject: &str,
    outcome: Outcome,
    detail: Option<&str>,
    audit: Option<&Audit<'_>>,
) -> Result<(), ModelError> {
    let actor = audit.map_or("unattributed", |a| a.actor);
    let document = audit.and_then(|a| a.document);
    client
        .execute(
            "INSERT INTO control_audit (actor, action, subject, document, outcome, detail)
             VALUES ($1, $2, $3, $4, $5, $6)",
            &[
                &actor,
                &action.as_str(),
                &subject,
                &document,
                &outcome.as_str(),
                &detail,
            ],
        )
        .await?;
    Ok(())
}

/// Validation runs here rather than only in the caller, so that "the API
/// accepted it" and "the engine will run it" cannot come apart — the same
/// reason the control API calls `validate` and never reimplements it.
///
/// A revision that already exists is refused in every state, including a
/// retired one. Rewriting a revision would change the meaning of every sample
/// already stored against it.
///
/// The audit row is written inside the same transaction, so a stored draft
/// without a row for it cannot happen. A *refused* draft rolls back and
/// records nothing here: the caller knows what it refused and records that
/// itself, because this function is also called by the seeder, which is not a
/// person doing something.
pub async fn store_draft(
    client: &Client,
    model: &Model,
    audit: Option<&Audit<'_>>,
) -> Result<(), ModelError> {
    transact(client, || store_draft_within(client, model, audit)).await
}

/// [`store_draft`] as part of a transaction the caller has open.
pub async fn store_draft_within(
    client: &Client,
    model: &Model,
    audit: Option<&Audit<'_>>,
) -> Result<(), ModelError> {
    validate(model).map_err(|problems| ModelError::Invalid {
        revision: model.revision.clone(),
        problems,
    })?;
    if let Some(state) = state_of(client, &model.revision).await? {
        return Err(ModelError::RevisionExists {
            revision: model.revision.clone(),
            state,
        });
    }
    write(client, model, "draft", audit.map(|a| a.actor)).await?;
    record(
        client,
        Action::CreateDraft,
        &model.revision,
        Outcome::Accepted,
        None,
        audit,
    )
    .await
}

/// What activating a revision did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activated {
    pub root: String,
    /// The revision that was running and is now retired, if there was one.
    pub retired: Option<String>,
    /// True when the revision was already the active one and nothing changed.
    /// Activation is a `POST` that may be retried, so asking for the state the
    /// line is already in succeeds rather than failing on the index.
    pub already_active: bool,
}

/// Activates a revision, retiring whichever revision of its line was running.
///
/// One transaction, and in this order: the index is checked statement by
/// statement, so activating before retiring collides with the revision still
/// holding the line.
///
/// A retired revision may be activated again — that is a rollback, and the
/// model it names has not changed. The engine takes it up a moment later.
pub async fn activate(
    client: &Client,
    revision: &str,
    audit: Option<&Audit<'_>>,
) -> Result<Activated, ModelError> {
    let by = audit.map(|a| a.actor);
    transact(client, || async {
        let Some(row) = client
            .query_opt(
                "SELECT root, state FROM models WHERE revision = $1",
                &[&revision],
            )
            .await?
        else {
            return Err(ModelError::NoSuchRevision {
                revision: revision.to_string(),
            });
        };
        let root: String = row.get("root");
        let state: String = row.get("state");
        if state == "active" {
            // Recorded even though nothing changed: a retried activation is
            // still somebody asking for one, and a trail that silently drops
            // the retry cannot explain the gap.
            record(
                client,
                Action::Activate,
                revision,
                Outcome::Accepted,
                Some("already active; nothing changed"),
                audit,
            )
            .await?;
            return Ok(Activated {
                root,
                retired: None,
                already_active: true,
            });
        }

        let retired: Option<String> = client
            .query_opt(
                "UPDATE models SET state = 'retired'
                  WHERE root = $1 AND state = 'active' AND revision <> $2
                 RETURNING revision",
                &[&root, &revision],
            )
            .await?
            .map(|row| row.get("revision"));

        let activated = client
            .execute(
                "UPDATE models
                    SET state = 'active', activated_at = now(), created_by = coalesce($2, created_by)
                  WHERE revision = $1",
                &[&revision, &by],
            )
            .await;
        match activated {
            Ok(_) => {
                record(
                    client,
                    Action::Activate,
                    revision,
                    Outcome::Accepted,
                    Some(&match &retired {
                        Some(r) => format!("retired {r}"),
                        None => "no revision was running".to_string(),
                    }),
                    audit,
                )
                .await?;
                Ok(Activated {
                    root,
                    retired,
                    already_active: false,
                })
            }
            Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => {
                Err(ModelError::LostTheActiveSlot { root })
            }
            Err(e) => Err(e.into()),
        }
    })
    .await
}

/// Deletes a draft, and only a draft.
///
/// An active or retired revision stays: every sample stored while it ran
/// carries its revision string, and deleting the row would leave those rows
/// naming a model nothing can describe. Withdrawing a running model is
/// activating another revision of the line, not deleting this one.
pub async fn delete_draft(
    client: &Client,
    revision: &str,
    audit: Option<&Audit<'_>>,
) -> Result<(), ModelError> {
    transact(client, || async {
        match state_of(client, revision).await? {
            None => Err(ModelError::NoSuchRevision {
                revision: revision.to_string(),
            }),
            Some(state) if state != "draft" => Err(ModelError::WrongState {
                revision: revision.to_string(),
                state,
                wanted: "draft",
                action: "deleted",
            }),
            Some(_) => {
                // The four child tables cascade on the foreign key. The audit
                // row does not: it is not keyed on the revision, so what was
                // deleted stays answerable after the row is gone, which is the
                // only reason `document` is stored.
                client
                    .execute("DELETE FROM models WHERE revision = $1", &[&revision])
                    .await?;
                record(
                    client,
                    Action::DeleteDraft,
                    revision,
                    Outcome::Accepted,
                    None,
                    audit,
                )
                .await
            }
        }
    })
    .await
}
