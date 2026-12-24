//! Every query on `connections` and `runtimes`.
//!
//! The service shares one database connection between requests, so a rule that
//! must hold under concurrency is one statement here, as in `identity::store`.
//! The rule is that a change to a connection and the note that its runtime
//! needs a new document are saved together. A change saved without the note
//! would never reach the runtime, and nothing would say so.

use serde_json::{json, Value};
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Json;
use tokio_postgres::{Client, Error, Row};

use super::{Connection, Runtime, Signal};

const DDL: &str = "
CREATE TABLE IF NOT EXISTS connections (
  id         BIGSERIAL PRIMARY KEY,
  runtime    TEXT NOT NULL CHECK (runtime ~ '^[a-z0-9_]+$'),
  key        TEXT NOT NULL CHECK (key ~ '^[a-z0-9_]+$'),
  name       TEXT NOT NULL,
  protocol   TEXT NOT NULL,
  settings   JSONB NOT NULL,
  signals    JSONB NOT NULL DEFAULT '[]',
  enabled    BOOLEAN NOT NULL DEFAULT true,
  -- What `crate::seal` made of it. Only a runtime can open it.
  sealed_password TEXT,
  version    BIGINT NOT NULL DEFAULT 1,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  created_by TEXT NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by TEXT NOT NULL,
  UNIQUE (runtime, key)
);
CREATE TABLE IF NOT EXISTS runtimes (
  id        TEXT PRIMARY KEY CHECK (id ~ '^[a-z0-9_]+$'),
  wanted    BIGINT NOT NULL DEFAULT 0,
  published BIGINT NOT NULL DEFAULT 0,
  revision  BIGINT NOT NULL DEFAULT 0
);
-- One row, ever: configurations from before there were connections are looked
-- for once, on the first start that knows what to do with them.
CREATE TABLE IF NOT EXISTS connections_import (
  singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK (singleton),
  at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
";

const CREATE_RETRIES: usize = 3;

/// Creates the tables if they are not there. Safe at every start, and when two
/// processes start at once.
pub async fn ensure_schema(db: &Client) -> Result<(), Error> {
    let mut attempts = 0;
    loop {
        match db.batch_execute(DDL).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                attempts += 1;
                let raced = matches!(
                    e.code(),
                    Some(&SqlState::UNIQUE_VIOLATION) | Some(&SqlState::DUPLICATE_TABLE)
                );
                if attempts > CREATE_RETRIES || !raced {
                    return Err(e);
                }
            }
        }
    }
}

/// Ends a statement whose `c` holds the row that changed: its runtime wants a
/// new document. No row, no note.
const NOTE: &str = "
, noted AS (
  INSERT INTO runtimes (id, wanted) SELECT runtime, 1 FROM c
  ON CONFLICT (id) DO UPDATE SET wanted = runtimes.wanted + 1
)
SELECT * FROM c";

fn connection(row: &Row) -> Connection {
    let Json(signals): Json<Vec<Signal>> = row.get("signals");
    Connection {
        id: row.get("id"),
        runtime: row.get("runtime"),
        key: row.get("key"),
        name: row.get("name"),
        protocol: row.get("protocol"),
        settings: row.get("settings"),
        signals,
        enabled: row.get("enabled"),
        sealed_password: row.get("sealed_password"),
        version: row.get("version"),
        created_at: row.get("created_at"),
        created_by: row.get("created_by"),
        updated_at: row.get("updated_at"),
        updated_by: row.get("updated_by"),
    }
}

pub async fn list(db: &Client) -> Result<Vec<Connection>, Error> {
    let rows = db
        .query("SELECT * FROM connections ORDER BY lower(name), id", &[])
        .await?;
    Ok(rows.iter().map(connection).collect())
}

pub async fn get(db: &Client, id: i64) -> Result<Option<Connection>, Error> {
    let row = db
        .query_opt("SELECT * FROM connections WHERE id = $1", &[&id])
        .await?;
    Ok(row.as_ref().map(connection))
}

/// Saves a new connection. Its key is `c.key`, or that with a number after it
/// when the runtime already has one of that name.
pub async fn create(db: &Client, c: &Connection, by: &str) -> Result<Connection, Error> {
    let mut n = 1;
    loop {
        let key = match n {
            1 => c.key.clone(),
            n => format!("{}_{n}", c.key),
        };
        let saved = db
            .query_one(
                &format!(
                    "WITH c AS (
                       INSERT INTO connections
                         (runtime, key, name, protocol, settings, signals, enabled, created_by, updated_by, sealed_password)
                       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, $9) RETURNING *
                     ){NOTE}"
                ),
                &[
                    &c.runtime,
                    &key,
                    &c.name,
                    &c.protocol,
                    &c.settings,
                    &Json(&c.signals),
                    &c.enabled,
                    &by,
                    &c.sealed_password,
                ],
            )
            .await;
        match saved {
            Ok(row) => return Ok(connection(&row)),
            Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Saves a change made to version `c.version`. `None` when that is no longer
/// the version stored, or the connection is gone.
pub async fn update(db: &Client, c: &Connection, by: &str) -> Result<Option<Connection>, Error> {
    let row = db
        .query_opt(
            &format!(
                "WITH c AS (
                   UPDATE connections
                      SET name = $3, settings = $4, signals = $5, enabled = $6, sealed_password = $8,
                          version = version + 1, updated_at = now(), updated_by = $7
                    WHERE id = $1 AND version = $2 RETURNING *
                 ){NOTE}"
            ),
            &[
                &c.id,
                &c.version,
                &c.name,
                &c.settings,
                &Json(&c.signals),
                &c.enabled,
                &by,
                &c.sealed_password,
            ],
        )
        .await?;
    Ok(row.as_ref().map(connection))
}

/// Deletes the connection if it is still at `version`.
pub async fn delete(db: &Client, id: i64, version: i64) -> Result<bool, Error> {
    let row = db
        .query_opt(
            &format!(
                "WITH c AS (
                   DELETE FROM connections WHERE id = $1 AND version = $2 RETURNING *
                 ){NOTE}"
            ),
            &[&id, &version],
        )
        .await?;
    Ok(row.is_some())
}

fn runtime(row: &Row) -> Runtime {
    Runtime {
        id: row.get("runtime_id"),
        wanted: row.get("wanted"),
        published: row.get("published"),
        revision: row.get("revision"),
    }
}

pub async fn runtimes(db: &Client) -> Result<Vec<Runtime>, Error> {
    let rows = db
        .query(
            "SELECT id AS runtime_id, wanted, published, revision FROM runtimes ORDER BY id",
            &[],
        )
        .await?;
    Ok(rows.iter().map(runtime).collect())
}

/// Whether this runtime's document is compiled from connections, and so not
/// anybody's to write by hand.
pub async fn compiled(db: &Client, id: &str) -> Result<bool, Error> {
    let row = db
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM runtimes WHERE id = $1)",
            &[&id],
        )
        .await?;
    Ok(row.get(0))
}

/// Whether the one look for older configurations is still to be taken.
pub async fn import_is_due(db: &Client) -> Result<bool, Error> {
    let row = db
        .query_one("SELECT NOT EXISTS (SELECT 1 FROM connections_import)", &[])
        .await?;
    Ok(row.get(0))
}

fn rows(found: &[Connection]) -> Value {
    found
        .iter()
        .map(|c| {
            json!({
                "runtime": c.runtime, "key": c.key, "name": c.name, "protocol": c.protocol,
                "settings": c.settings, "signals": c.signals, "by": c.created_by,
            })
        })
        .collect()
}

/// Stores what was found and that it was looked for, together or not at all:
/// half of it stored would never be looked for again.
pub async fn import(db: &Client, found: &[Connection]) -> Result<(), Error> {
    db.execute(
        "WITH done AS (
           INSERT INTO connections_import DEFAULT VALUES ON CONFLICT DO NOTHING RETURNING singleton
         ), c AS (
           INSERT INTO connections (runtime, key, name, protocol, settings, signals, created_by, updated_by)
           SELECT f.runtime, f.key, f.name, f.protocol, f.settings, f.signals, f.by, f.by
             FROM done, jsonb_to_recordset($1) AS f(runtime TEXT, key TEXT, name TEXT, protocol TEXT,
                                                   settings JSONB, signals JSONB, by TEXT)
           ON CONFLICT DO NOTHING RETURNING runtime
         )
         INSERT INTO runtimes (id, wanted) SELECT DISTINCT runtime, 1::bigint FROM c
         ON CONFLICT (id) DO UPDATE SET wanted = runtimes.wanted + 1",
        &[&rows(found)],
    )
    .await?;
    Ok(())
}

/// The same for one runtime that has had no connections so far.
pub async fn adopt(db: &Client, runtime: &str, found: &[Connection]) -> Result<(), Error> {
    db.execute(
        "WITH r AS (
           INSERT INTO runtimes (id, wanted) VALUES ($1, 1) ON CONFLICT DO NOTHING RETURNING id
         )
         INSERT INTO connections (runtime, key, name, protocol, settings, signals, created_by, updated_by)
         SELECT r.id, f.key, f.name, f.protocol, f.settings, f.signals, f.by, f.by
           FROM r, jsonb_to_recordset($2) AS f(key TEXT, name TEXT, protocol TEXT,
                                               settings JSONB, signals JSONB, by TEXT)",
        &[&runtime, &rows(found)],
    )
    .await?;
    Ok(())
}

/// The runtimes that want a new document, each with the connections it is to be
/// made from. One statement, so `wanted` and the connections are of one moment.
pub async fn unpublished(db: &Client) -> Result<Vec<(Runtime, Vec<Connection>)>, Error> {
    let rows = db
        .query(
            "SELECT r.id AS runtime_id, r.wanted, r.published, r.revision, c.*
               FROM runtimes r LEFT JOIN connections c ON c.runtime = r.id
              WHERE r.published < r.wanted
              ORDER BY r.id, c.key",
            &[],
        )
        .await?;
    let mut out: Vec<(Runtime, Vec<Connection>)> = Vec::new();
    for row in &rows {
        let r = runtime(row);
        if out.last().map(|(last, _)| &last.id) != Some(&r.id) {
            out.push((r, Vec::new()));
        }
        if row.get::<_, Option<i64>>("id").is_some() {
            out.last_mut().expect("just pushed").1.push(connection(row));
        }
    }
    Ok(out)
}

/// Notes that the document for `wanted` is on the broker. A change made while
/// it was being published has moved `wanted` on, and is still to come.
pub async fn published(db: &Client, id: &str, wanted: i64, revision: i64) -> Result<(), Error> {
    db.execute(
        "UPDATE runtimes SET published = $2, revision = $3 WHERE id = $1 AND published < $2",
        &[&id, &wanted, &revision],
    )
    .await?;
    Ok(())
}
