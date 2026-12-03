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

use chrono::NaiveTime;
use serde::de::DeserializeOwned;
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
    sealing_fallback_s DOUBLE PRECISION
);
ALTER TABLE models ADD COLUMN IF NOT EXISTS sealing_fallback_s DOUBLE PRECISION;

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

/// Creates the engine's tables if they are not there. Safe at every boot, and
/// safe when two processes boot at once.
pub async fn ensure_schema(client: &Client) -> Result<(), ModelError> {
    let mut attempts = 0usize;
    loop {
        match client.batch_execute(DDL).await {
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

/// Reads a model from JSON, validates it, and stores it as the given revision,
/// replacing that revision if it is already there. Returns the revision.
///
/// Validation runs before anything is written, so a model with three problems
/// reports all three rather than failing on whichever constraint the database
/// reached first.
pub async fn seed_from_json(client: &Client, path: &Path) -> Result<String, ModelError> {
    let json = std::fs::read_to_string(path).map_err(|source| ModelError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let model = Model::from_json(&json)?;
    validate(&model).map_err(|problems| ModelError::Invalid {
        revision: model.revision.clone(),
        problems,
    })?;

    // One transaction: a half-written revision would load as a model with
    // attributes and no rules, which looks like a working model that never
    // fires. `&Client` rather than `&mut Client` is the interface the rest of
    // the engine holds, so the transaction is driven by statement.
    client.batch_execute("BEGIN").await?;
    match write(client, &model).await {
        Ok(()) => {
            client.batch_execute("COMMIT").await?;
            Ok(model.revision)
        }
        Err(e) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(e)
        }
    }
}

async fn write(client: &Client, m: &Model) -> Result<(), ModelError> {
    // Replace rather than merge: the children cascade, so a revision reseeded
    // after an attribute was removed does not keep the removed one.
    client
        .execute("DELETE FROM models WHERE revision = $1", &[&m.revision])
        .await?;
    client
        .execute(
            "INSERT INTO models (revision, root, sealing_fallback_s) VALUES ($1, $2, $3)",
            &[&m.revision, &m.root, &m.sealing_fallback_s],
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

/// Every stored model, each with its attributes, rules and KPIs. Ordered by id
/// within a model, so a seeded model and a loaded one compare equal.
pub async fn load_models(client: &Client) -> Result<Vec<Model>, ModelError> {
    // One snapshot across all four tables. The reads below are separate
    // statements, and a re-seed landing between two of them — exactly what the
    // control API does, and what `seed_from_json`'s own transaction exists to
    // make atomic — would otherwise return a torn model: one revision's
    // attributes with the previous revision's rules. That loads as a working
    // model whose rules never fire. Repeatable read gives every statement the
    // snapshot the first one took; read only, because nothing here writes.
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

async fn read_models(client: &Client) -> Result<Vec<Model>, ModelError> {
    let rows = client
        .query(
            "SELECT revision, root, sealing_fallback_s FROM models ORDER BY revision",
            &[],
        )
        .await?;

    let mut models = Vec::with_capacity(rows.len());
    for row in rows {
        let revision: String = row.get("revision");
        models.push(Model {
            root: row.get("root"),
            sealing_fallback_s: row.get("sealing_fallback_s"),
            shifts: load_shifts(client, &revision).await?,
            attributes: load_attributes(client, &revision).await?,
            rules: load_rules(client, &revision).await?,
            kpis: load_kpis(client, &revision).await?,
            revision,
        });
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
