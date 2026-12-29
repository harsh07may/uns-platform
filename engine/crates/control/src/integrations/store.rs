//! Every query on `destinations` and `routes`.
//!
//! A change and the note that `egress` needs a new document are one statement,
//! for the reasons in `connections::store`.

use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::{Json, ToSql};
use tokio_postgres::{Client, Error, Row};

use super::{Destination, Document, Route};

const DDL: &str = "
CREATE TABLE IF NOT EXISTS destinations (
  id         BIGSERIAL PRIMARY KEY,
  name       TEXT NOT NULL,
  kind       TEXT NOT NULL,
  settings   JSONB NOT NULL,
  -- What `crate::seal` made of it. Only a runtime or egress can open it.
  sealed_password TEXT,
  version    BIGINT NOT NULL DEFAULT 1,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  created_by TEXT NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS routes (
  id             BIGSERIAL PRIMARY KEY,
  name           TEXT NOT NULL,
  destination_id BIGINT NOT NULL REFERENCES destinations (id) ON DELETE CASCADE,
  filter         TEXT NOT NULL,
  format         TEXT NOT NULL,
  batch_size     INTEGER NOT NULL,
  interval_ms    INTEGER NOT NULL,
  enabled        BOOLEAN NOT NULL DEFAULT true,
  carries        TEXT NOT NULL DEFAULT 'values',
  least_severity TEXT NOT NULL DEFAULT 'info',
  began_only     BOOLEAN NOT NULL DEFAULT false,
  version        BIGINT NOT NULL DEFAULT 1,
  created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
  created_by     TEXT NOT NULL,
  updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_by     TEXT NOT NULL
);
-- Routes from before there were alarms.
ALTER TABLE routes ADD COLUMN IF NOT EXISTS carries TEXT NOT NULL DEFAULT 'values';
ALTER TABLE routes ADD COLUMN IF NOT EXISTS least_severity TEXT NOT NULL DEFAULT 'info';
ALTER TABLE routes ADD COLUMN IF NOT EXISTS began_only BOOLEAN NOT NULL DEFAULT false;
CREATE TABLE IF NOT EXISTS integrations_document (
  singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK (singleton),
  wanted    BIGINT NOT NULL DEFAULT 0,
  published BIGINT NOT NULL DEFAULT 0,
  revision  BIGINT NOT NULL DEFAULT 0
);
INSERT INTO integrations_document DEFAULT VALUES ON CONFLICT DO NOTHING;
";

/// Creates the tables if they are not there. Safe at every start, and when two
/// processes start at once.
pub async fn ensure_schema(db: &Client) -> Result<(), Error> {
    let mut left = 3;
    loop {
        match db.batch_execute(DDL).await {
            Err(e)
                if left > 0
                    && matches!(
                        e.code(),
                        Some(&SqlState::UNIQUE_VIOLATION) | Some(&SqlState::DUPLICATE_TABLE)
                    ) =>
            {
                left -= 1
            }
            done => return done,
        }
    }
}

/// Runs a change whose rows are `c`, and notes that the document is out of
/// date if there is one.
async fn change<T: DeserializeOwned>(
    db: &Client,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Option<T>, Error> {
    let sql = format!(
        "WITH c AS ({sql} RETURNING *), noted AS (
           UPDATE integrations_document SET wanted = wanted + 1 WHERE EXISTS (SELECT 1 FROM c)
         )
         SELECT to_jsonb(c) FROM c"
    );
    Ok(db.query_opt(&sql, params).await?.as_ref().map(one))
}

fn one<T: DeserializeOwned>(row: &Row) -> T {
    read(row.get(0))
}

fn read<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("a row of our own table")
}

pub async fn destinations(db: &Client) -> Result<Vec<Destination>, Error> {
    let rows = db
        .query(
            "SELECT to_jsonb(d) FROM destinations d ORDER BY lower(name), id",
            &[],
        )
        .await?;
    Ok(rows.iter().map(one).collect())
}

pub async fn destination(db: &Client, id: i64) -> Result<Option<Destination>, Error> {
    let row = db
        .query_opt(
            "SELECT to_jsonb(d) FROM destinations d WHERE id = $1",
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(one))
}

pub async fn create_destination(
    db: &Client,
    d: &Destination,
    by: &str,
) -> Result<Destination, Error> {
    let saved = change(
        db,
        "INSERT INTO destinations (name, kind, settings, sealed_password, created_by, updated_by)
         VALUES ($1, $2, $3, $4, $5, $5)",
        &[&d.name, &d.kind, &d.settings, &d.sealed_password, &by],
    )
    .await?;
    Ok(saved.expect("an insert returns its row"))
}

/// Saves a change made to version `d.version`. `None` when that is no longer
/// the version stored, or it is gone.
pub async fn update_destination(
    db: &Client,
    d: &Destination,
    by: &str,
) -> Result<Option<Destination>, Error> {
    change(
        db,
        "UPDATE destinations SET name = $3, settings = $4, sealed_password = $5,
                version = version + 1, updated_at = now(), updated_by = $6
          WHERE id = $1 AND version = $2",
        &[
            &d.id,
            &d.version,
            &d.name,
            &d.settings,
            &d.sealed_password,
            &by,
        ],
    )
    .await
}

/// Deletes it if it is still at `version`: with its routes, or only when it
/// has none.
pub async fn delete_destination(
    db: &Client,
    id: i64,
    version: i64,
    with_routes: bool,
) -> Result<bool, Error> {
    let gone: Option<Destination> = change(
        db,
        "DELETE FROM destinations d WHERE id = $1 AND version = $2
            AND ($3 OR NOT EXISTS (SELECT 1 FROM routes WHERE destination_id = d.id))",
        &[&id, &version, &with_routes],
    )
    .await?;
    Ok(gone.is_some())
}

pub async fn routes(db: &Client) -> Result<Vec<Route>, Error> {
    let rows = db
        .query(
            "SELECT to_jsonb(r) FROM routes r ORDER BY lower(name), id",
            &[],
        )
        .await?;
    Ok(rows.iter().map(one).collect())
}

pub async fn route(db: &Client, id: i64) -> Result<Option<Route>, Error> {
    let row = db
        .query_opt("SELECT to_jsonb(r) FROM routes r WHERE id = $1", &[&id])
        .await?;
    Ok(row.as_ref().map(one))
}

pub async fn create_route(db: &Client, r: &Route, by: &str) -> Result<Route, Error> {
    let saved = change(
        db,
        "INSERT INTO routes (name, destination_id, filter, format, batch_size, interval_ms, enabled,
                             created_by, updated_by, carries, least_severity, began_only)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, $9, $10, $11)",
        &[
            &r.name, &r.destination_id, &r.filter, &r.format, &r.batch_size, &r.interval_ms,
            &r.enabled, &by, &r.carries, &r.least_severity, &r.began_only,
        ],
    )
    .await?;
    Ok(saved.expect("an insert returns its row"))
}

pub async fn update_route(db: &Client, r: &Route, by: &str) -> Result<Option<Route>, Error> {
    change(
        db,
        "UPDATE routes SET name = $3, destination_id = $4, filter = $5, format = $6, batch_size = $7,
                interval_ms = $8, enabled = $9, version = version + 1, updated_at = now(), updated_by = $10,
                carries = $11, least_severity = $12, began_only = $13
          WHERE id = $1 AND version = $2",
        &[
            &r.id, &r.version, &r.name, &r.destination_id, &r.filter, &r.format, &r.batch_size,
            &r.interval_ms, &r.enabled, &by, &r.carries, &r.least_severity, &r.began_only,
        ],
    )
    .await
}

pub async fn delete_route(db: &Client, id: i64, version: i64) -> Result<bool, Error> {
    let gone: Option<Route> = change(
        db,
        "DELETE FROM routes WHERE id = $1 AND version = $2",
        &[&id, &version],
    )
    .await?;
    Ok(gone.is_some())
}

/// How far the document has got, and what it is to be made from: one
/// statement, so that they are of one moment.
pub async fn everything(db: &Client) -> Result<(Document, Vec<Destination>, Vec<Route>), Error> {
    let row = db
        .query_one(
            "SELECT i.wanted, i.published, i.revision,
                    (SELECT coalesce(jsonb_agg(to_jsonb(d) ORDER BY d.id), '[]') FROM destinations d),
                    (SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY r.id), '[]') FROM routes r)
               FROM integrations_document i",
            &[],
        )
        .await?;
    let Json(destinations): Json<Value> = row.get(3);
    let Json(routes): Json<Value> = row.get(4);
    let document = Document {
        wanted: row.get(0),
        published: row.get(1),
        revision: row.get(2),
    };
    Ok((document, read(destinations), read(routes)))
}

pub async fn published(db: &Client, wanted: i64, revision: i64) -> Result<(), Error> {
    db.execute(
        "UPDATE integrations_document SET published = $1, revision = $2 WHERE published < $1",
        &[&wanted, &revision],
    )
    .await?;
    Ok(())
}
