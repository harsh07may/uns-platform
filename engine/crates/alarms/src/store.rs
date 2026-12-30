//! The tables, and the queries of this service. The control API has its own on
//! the same tables: it writes the rules and acknowledges, and this service
//! writes everything else.

use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Error, Transaction};

use crate::rule::{CodeTable, Rule};
use crate::watch::{Change, Device, Key, Pending, Stored};

/// How long an alarm that is finished is kept, whatever the history's limit.
pub const KEPT: Duration = Duration::days(365);

const DDL: &str = "
CREATE TABLE IF NOT EXISTS code_tables (
  id         BIGSERIAL PRIMARY KEY,
  name       TEXT NOT NULL,
  reads      TEXT NOT NULL,
  entries    JSONB NOT NULL,
  version    BIGINT NOT NULL DEFAULT 1,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  created_by TEXT NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS alarm_rules (
  id            BIGSERIAL PRIMARY KEY,
  kind          TEXT NOT NULL,
  tag           TEXT,
  connection_id BIGINT,
  limit_value   DOUBLE PRECISION,
  deadband      DOUBLE PRECISION NOT NULL DEFAULT 0,
  delay_s       BIGINT NOT NULL DEFAULT 0,
  bit           SMALLINT,
  code_table_id BIGINT REFERENCES code_tables (id),
  severity      TEXT NOT NULL,
  message       TEXT,
  enabled       BOOLEAN NOT NULL DEFAULT true,
  version       BIGINT NOT NULL DEFAULT 1,
  created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
  created_by    TEXT NOT NULL,
  updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS alarms (
  id           BIGSERIAL PRIMARY KEY,
  -- What it is about, as `watch::Key` writes it.
  key          TEXT NOT NULL,
  rule_id      BIGINT,
  about        TEXT NOT NULL,
  subject      TEXT NOT NULL,
  device_id    BIGINT,
  severity     TEXT NOT NULL,
  message      TEXT NOT NULL,
  value        JSONB,
  unit         TEXT,
  began_at     TIMESTAMPTZ NOT NULL,
  ended_at     TIMESTAMPTZ,
  end_reason   TEXT,
  late         BOOLEAN NOT NULL,
  announced_at TIMESTAMPTZ,
  acked_at     TIMESTAMPTZ,
  acked_by     TEXT,
  comment      TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS alarms_one_open ON alarms (key) WHERE ended_at IS NULL;
CREATE INDEX IF NOT EXISTS alarms_began ON alarms (began_at DESC, id DESC);
CREATE TABLE IF NOT EXISTS alarm_pending (
  key   TEXT PRIMARY KEY,
  since TIMESTAMPTZ NOT NULL,
  known TIMESTAMPTZ NOT NULL,
  value JSONB
);
-- The newest value of a tag that changed anything here: see `Change::Handled`.
CREATE TABLE IF NOT EXISTS alarm_handled (
  tag TEXT PRIMARY KEY,
  ts  TIMESTAMPTZ NOT NULL,
  seq BIGINT NOT NULL
);
-- What has been decided to be sent and is not yet with the broker.
CREATE TABLE IF NOT EXISTS alarm_notices (
  id     BIGSERIAL PRIMARY KEY,
  notice JSONB NOT NULL
);
";

/// Creates the tables if they are not there. Safe at every start, and when two
/// services start at once, which this one and control do.
pub async fn ensure_schema(db: &Client) -> Result<(), Error> {
    let mut left = 5;
    loop {
        match db.batch_execute(DDL).await {
            Err(e)
                if left > 0
                    && matches!(
                        e.code(),
                        Some(&SqlState::UNIQUE_VIOLATION)
                            | Some(&SqlState::DUPLICATE_TABLE)
                            | Some(&SqlState::T_R_DEADLOCK_DETECTED)
                    ) =>
            {
                left -= 1
            }
            done => return done,
        }
    }
}

async fn all<T: DeserializeOwned>(db: &Client, sql: &str) -> Result<Vec<T>, Error> {
    let rows = db.query(sql, &[]).await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            // One row that a newer version wrote must not stop the others.
            serde_json::from_value(row.get(0))
                .inspect_err(|e| tracing::error!(error = %e, "a stored row cannot be read"))
                .ok()
        })
        .collect())
}

/// What there is to watch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub rules: Vec<Rule>,
    pub codes: Vec<CodeTable>,
    pub devices: Vec<Device>,
}

/// Fails until control has made its own tables, which hold the devices.
pub async fn settings(db: &Client) -> Result<Settings, Error> {
    Ok(Settings {
        rules: all(db, "SELECT to_jsonb(r) FROM alarm_rules r ORDER BY id").await?,
        codes: all(db, "SELECT to_jsonb(c) FROM code_tables c ORDER BY id").await?,
        devices: all(
            db,
            "SELECT to_jsonb(d) FROM (
               SELECT id, runtime, key, name, enabled FROM connections ORDER BY id
             ) d",
        )
        .await?,
    })
}

pub async fn stored(db: &Client) -> Result<Stored, Error> {
    let open = db
        .query(
            "SELECT key, announced_at IS NOT NULL FROM alarms WHERE ended_at IS NULL",
            &[],
        )
        .await?;
    let pending = db
        .query("SELECT key, since, known, value FROM alarm_pending", &[])
        .await?;
    let handled = db
        .query("SELECT tag, ts, seq FROM alarm_handled", &[])
        .await?;
    let key = |text: &str| Key::from_str(text).ok();
    Ok(Stored {
        open: open
            .iter()
            .filter_map(|r| Some((key(r.get(0))?, r.get(1))))
            .collect(),
        pending: pending
            .iter()
            .filter_map(|r| {
                let p = Pending {
                    since: r.get(1),
                    known: r.get(2),
                    value: r.get(3),
                };
                Some((key(r.get(0))?, p))
            })
            .collect(),
        handled: handled
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2)))
            .collect(),
    })
}

/// Stores what happened, all of it or nothing.
pub async fn apply(db: &mut Client, changes: &[Change]) -> Result<(), Error> {
    let tx = db.transaction().await?;
    for change in changes {
        one(&tx, change).await?;
    }
    tx.commit().await
}

async fn one(tx: &Transaction<'_>, change: &Change) -> Result<(), Error> {
    match change {
        Change::Pending { key, pending: p } => {
            execute(
                tx,
                "INSERT INTO alarm_pending (key, since, known, value) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (key) DO UPDATE SET since = $2, known = $3, value = $4",
                &[&key.to_string(), &p.since, &p.known, &p.value],
            )
            .await
        }
        Change::NotPending(key) => {
            execute(
                tx,
                "DELETE FROM alarm_pending WHERE key = $1",
                &[&key.to_string()],
            )
            .await
        }
        Change::Began(key, a) => {
            execute(
                tx,
                "INSERT INTO alarms (key, rule_id, about, subject, device_id, severity, message,
                                     value, unit, began_at, late)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                 ON CONFLICT (key) WHERE ended_at IS NULL DO NOTHING",
                &[
                    &key.to_string(),
                    &a.rule,
                    &a.about.as_str(),
                    &a.subject,
                    &a.device,
                    &a.severity.as_str(),
                    &a.message,
                    &a.value,
                    &a.unit,
                    &a.began_at,
                    &a.late,
                ],
            )
            .await
        }
        Change::Announce(key) => {
            execute(
                tx,
                &format!(
                    "WITH a AS (
                       UPDATE alarms SET announced_at = now()
                       WHERE key = $1 AND ended_at IS NULL AND announced_at IS NULL RETURNING *
                     ) {}",
                    notice("began")
                ),
                &[&key.to_string()],
            )
            .await
        }
        // An alarm nobody was told of ends as quietly as it began.
        Change::Ended { key, at, why } => {
            execute(
                tx,
                &format!(
                    "WITH a AS (
                       UPDATE alarms SET ended_at = greatest($2, began_at), end_reason = $3
                       WHERE key = $1 AND ended_at IS NULL RETURNING *
                     ) {} WHERE announced_at IS NOT NULL",
                    notice("ended")
                ),
                &[&key.to_string(), at, why],
            )
            .await
        }
        Change::Handled { tag, ts, seq } => {
            execute(
                tx,
                "INSERT INTO alarm_handled (tag, ts, seq) VALUES ($1, $2, $3)
                 ON CONFLICT (tag) DO UPDATE SET ts = $2, seq = $3",
                &[tag, ts, seq],
            )
            .await
        }
    }
}

async fn execute(
    tx: &Transaction<'_>,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<(), Error> {
    tx.execute(sql, params).await.map(|_| ())
}

/// The notice of an alarm `a`, as `alarm-notice.schema.json` has it but for the
/// site, which [`notices`] adds.
fn notice(state: &str) -> String {
    format!(
        "INSERT INTO alarm_notices (notice)
         SELECT jsonb_strip_nulls(jsonb_build_object(
           'id', id, 'state', '{state}', 'about', about, 'subject', subject,
           'severity', severity, 'message', message, 'value', value, 'unit', unit,
           'began_at', began_at, 'ended_at', ended_at, 'end_reason', end_reason, 'late', late))
         FROM a"
    )
}

/// The oldest notices that still have to be published.
pub async fn notices(db: &Client, site: &str, limit: i64) -> Result<Vec<(i64, Value)>, Error> {
    let rows = db
        .query(
            "SELECT id, notice || jsonb_build_object('site', $2::text)
               FROM alarm_notices ORDER BY id LIMIT $1",
            &[&limit, &site],
        )
        .await?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

pub async fn published(db: &Client, up_to: i64) -> Result<(), Error> {
    db.execute("DELETE FROM alarm_notices WHERE id <= $1", &[&up_to])
        .await
        .map(|_| ())
}

/// Removes alarms that have been over for longer than [`KEPT`].
pub async fn forget(db: &Client, now: DateTime<Utc>) -> Result<u64, Error> {
    db.execute("DELETE FROM alarms WHERE ended_at < $1", &[&(now - KEPT)])
        .await
}
