//! What this service reads and writes in the alarm tables, which
//! `alarms::store` makes. Rows go out as they are stored.

use alarms::rule::{CodeTable, Rule};
use chrono::{DateTime, Utc};
use modelling::model::Transform;
use serde_json::Value;
use tokio_postgres::types::{Json, ToSql};
use tokio_postgres::{Client, Error};

use super::TagType;

type Params<'a> = &'a [&'a (dyn ToSql + Sync)];

async fn many(db: &Client, sql: &str, params: Params<'_>) -> Result<Vec<Value>, Error> {
    let rows = db.query(sql, params).await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

async fn maybe(db: &Client, sql: &str, params: Params<'_>) -> Result<Option<Value>, Error> {
    Ok(db.query_opt(sql, params).await?.map(|r| r.get(0)))
}

// --- alarms ------------------------------------------------------------------

/// The most of what is wrong now that one reply holds.
pub const OPEN_MOST: i64 = 500;
pub const PAGE: i64 = 100;

/// What still needs somebody: it is on, or nobody has said they saw it. What
/// nobody was told of, because it arrived late and was over, needs nobody.
const NEEDS_SOMEBODY: &str = "ended_at IS NULL
    OR (acked_at IS NULL AND announced_at IS NOT NULL AND severity <> 'info')";

/// What needs somebody, and how much there is of it.
pub async fn open(db: &Client) -> Result<(Vec<Value>, i64), Error> {
    let sql = format!(
        "SELECT to_jsonb(a) - 'key', count(*) OVER () FROM alarms a WHERE {NEEDS_SOMEBODY}
         ORDER BY began_at DESC, id DESC LIMIT {OPEN_MOST}"
    );
    let rows = db.query(&sql, &[]).await?;
    let total = rows.first().map_or(0, |r| r.get(1));
    Ok((rows.iter().map(|r| r.get(0)).collect(), total))
}

#[derive(Debug, Default)]
pub struct Search {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Of tags, or of everything else.
    pub machines: Option<bool>,
    pub subject: Option<String>,
    pub device: Option<i64>,
    pub before: Option<i64>,
}

/// Those that were on at some time between `from` and `to`, newest first.
pub async fn history(db: &Client, s: &Search) -> Result<Vec<Value>, Error> {
    many(
        db,
        &format!(
            "SELECT to_jsonb(a) - 'key' FROM alarms a
              WHERE ($1::timestamptz IS NULL OR ended_at IS NULL OR ended_at >= $1)
                AND ($2::timestamptz IS NULL OR began_at <= $2)
                AND ($3::bool IS NULL OR (about = 'tag') = $3)
                AND ($4::text IS NULL OR subject = $4)
                AND ($5::bigint IS NULL OR device_id = $5)
                AND ($6::bigint IS NULL
                     OR (began_at, id) < (SELECT began_at, id FROM alarms WHERE id = $6))
              ORDER BY began_at DESC, id DESC LIMIT {PAGE}"
        ),
        &[
            &s.from,
            &s.to,
            &s.machines,
            &s.subject,
            &s.device,
            &s.before,
        ],
    )
    .await
}

pub async fn alarm(db: &Client, id: i64) -> Result<Option<Value>, Error> {
    maybe(
        db,
        "SELECT to_jsonb(a) - 'key' FROM alarms a WHERE id = $1",
        &[&id],
    )
    .await
}

/// Notes who saw them. The first one stays: somebody who is a second later
/// saw it too, and did not take it on.
pub async fn acknowledge(
    db: &Client,
    ids: &[i64],
    by: &str,
    comment: Option<&str>,
) -> Result<Vec<Value>, Error> {
    many(
        db,
        "WITH a AS (
           UPDATE alarms SET acked_at = now(), acked_by = $2, comment = $3
            WHERE id = ANY($1) AND acked_at IS NULL RETURNING *
         )
         SELECT to_jsonb(a) - 'key' FROM a ORDER BY id",
        &[&ids, &by, &comment],
    )
    .await
}

// --- rules -------------------------------------------------------------------

/// With the name of the device it is about, and whether its tag still exists.
const RULE: &str = "SELECT to_jsonb(r) || jsonb_build_object(
      'device', (SELECT name FROM connections WHERE id = r.connection_id),
      'tag_exists', r.tag IS NULL OR EXISTS (
         SELECT 1 FROM model_attributes a JOIN models m ON m.revision = a.model_revision
          WHERE m.state = 'active' AND a.path = r.tag))
    FROM";

pub async fn rules(db: &Client) -> Result<Vec<Value>, Error> {
    many(db, &format!("{RULE} alarm_rules r ORDER BY tag, id"), &[]).await
}

pub async fn rule(db: &Client, id: i64) -> Result<Option<Value>, Error> {
    maybe(db, &format!("{RULE} alarm_rules r WHERE id = $1"), &[&id]).await
}

/// Saves a rule: a new one when `r.id` is 0, and otherwise the change made to
/// version `r.version`. `None` when that is no longer the one stored.
pub async fn save_rule(db: &Client, r: &Rule, by: &str) -> Result<Option<Value>, Error> {
    const FIELDS: &str = "kind = $1, tag = $2, connection_id = $3, limit_value = $4,
        deadband = $5, delay_s = $6, bit = $7, code_table_id = $8, severity = $9,
        message = $10, enabled = $11, updated_by = $12, updated_at = now()";
    let word = |v: Value| v.as_str().unwrap_or_default().to_string();
    let kind = word(serde_json::json!(r.kind));
    let severity = r.severity.as_str();
    let fields: [&(dyn ToSql + Sync); 12] = [
        &kind,
        &r.tag,
        &r.connection_id,
        &r.limit_value,
        &r.deadband,
        &r.delay_s,
        &r.bit,
        &r.code_table_id,
        &severity,
        &r.message,
        &r.enabled,
        &by,
    ];
    if r.id == 0 {
        let sql = format!(
            "WITH r AS (
               INSERT INTO alarm_rules (kind, tag, connection_id, limit_value, deadband, delay_s,
                 bit, code_table_id, severity, message, enabled, updated_by, created_by)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12) RETURNING *
             ) {RULE} r"
        );
        return maybe(db, &sql, &fields).await;
    }
    let sql = format!(
        "WITH r AS (
           UPDATE alarm_rules SET {FIELDS}, version = version + 1
            WHERE id = $13 AND version = $14 RETURNING *
         ) {RULE} r"
    );
    let mut params = fields.to_vec();
    params.extend([&r.id as &(dyn ToSql + Sync), &r.version]);
    maybe(db, &sql, &params).await
}

pub async fn delete_rule(db: &Client, id: i64) -> Result<Option<Value>, Error> {
    let sql = "DELETE FROM alarm_rules r WHERE id = $1 RETURNING to_jsonb(r)";
    maybe(db, sql, &[&id]).await
}

pub async fn has_no_data_rule(db: &Client, device: i64, but: i64) -> Result<bool, Error> {
    let row = db
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM alarm_rules
                             WHERE connection_id = $1 AND kind = 'no_data' AND id <> $2)",
            &[&device, &but],
        )
        .await?;
    Ok(row.get(0))
}

/// What a tag's values are, when a line that runs has it.
pub async fn tag_type(db: &Client, tag: &str) -> Result<Option<TagType>, Error> {
    let row = db
        .query_opt(
            "SELECT a.kind, a.transform FROM model_attributes a
               JOIN models m ON m.revision = a.model_revision
              WHERE m.state = 'active' AND a.path = $1 LIMIT 1",
            &[&tag],
        )
        .await?;
    Ok(row.map(|r| {
        let Json(transform): Json<Transform> = r.get(1);
        TagType::of(r.get(0), &transform)
    }))
}

// --- code tables -------------------------------------------------------------

/// With the rules that use it.
const TABLE: &str = "SELECT to_jsonb(t) || jsonb_build_object('rules', (
      SELECT count(*) FROM alarm_rules WHERE code_table_id = t.id)) FROM";

pub async fn code_tables(db: &Client) -> Result<Vec<Value>, Error> {
    let sql = format!("{TABLE} code_tables t ORDER BY lower(name), id");
    many(db, &sql, &[]).await
}

pub async fn code_table(db: &Client, id: i64) -> Result<Option<Value>, Error> {
    maybe(db, &format!("{TABLE} code_tables t WHERE id = $1"), &[&id]).await
}

/// As [`save_rule`].
pub async fn save_code_table(db: &Client, t: &CodeTable, by: &str) -> Result<Option<Value>, Error> {
    let reads = match t.reads {
        alarms::rule::Reads::Number => "number",
        alarms::rule::Reads::Bits => "bits",
    };
    let entries = Json(&t.entries);
    if t.id == 0 {
        let sql = format!(
            "WITH t AS (
               INSERT INTO code_tables (name, reads, entries, created_by, updated_by)
               VALUES ($1, $2, $3, $4, $4) RETURNING *
             ) {TABLE} t"
        );
        return maybe(db, &sql, &[&t.name, &reads, &entries, &by]).await;
    }
    let sql = format!(
        "WITH t AS (
           UPDATE code_tables SET name = $1, reads = $2, entries = $3, updated_by = $4,
                  updated_at = now(), version = version + 1
            WHERE id = $5 AND version = $6 RETURNING *
         ) {TABLE} t"
    );
    let params: Params = &[&t.name, &reads, &entries, &by, &t.id, &t.version];
    maybe(db, &sql, params).await
}

/// The tags of the rules that use it.
pub async fn used_by(db: &Client, id: i64) -> Result<Vec<String>, Error> {
    let rows = db
        .query(
            "SELECT tag FROM alarm_rules WHERE code_table_id = $1 AND tag IS NOT NULL ORDER BY tag",
            &[&id],
        )
        .await?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

/// Nothing when a rule uses it, also one made this moment.
pub async fn delete_code_table(db: &Client, id: i64) -> Result<Option<Value>, Error> {
    let sql = "DELETE FROM code_tables t WHERE id = $1
                  AND NOT EXISTS (SELECT 1 FROM alarm_rules WHERE code_table_id = t.id)
               RETURNING to_jsonb(t)";
    maybe(db, sql, &[&id]).await
}
