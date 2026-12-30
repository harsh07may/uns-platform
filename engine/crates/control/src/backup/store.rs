//! Every table into the file and back. Rows go as the database writes them in
//! JSON, so a column added later is backed up without anybody remembering it.
//! Both halves run inside a transaction the caller has open.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use tokio_postgres::error::SqlState;
use tokio_postgres::Client;

use super::{Contents, TABLES};
use crate::seal::Sealer;

/// The tables whose ids come from a sequence.
const NUMBERED: [&str; 9] = [
    "users",
    "api_tokens",
    "connections",
    "destinations",
    "routes",
    "code_tables",
    "alarm_rules",
    "alarms",
    "control_audit",
];

/// Where a password lies sealed.
const SEALED: [&str; 2] = ["connections", "destinations"];

#[derive(Debug)]
pub enum Refused {
    /// Something is configured here already.
    Occupied,
    /// Why this file cannot go into this install.
    File(String),
    Failed(String),
}

impl From<tokio_postgres::Error> for Refused {
    fn from(e: tokio_postgres::Error) -> Self {
        Refused::Failed(e.to_string())
    }
}

type Tables = BTreeMap<String, Vec<Value>>;

pub async fn dump(db: &Client) -> Result<(Tables, BTreeMap<String, i64>), String> {
    let words = |e: tokio_postgres::Error| e.to_string();
    let mut tables = Tables::new();
    for table in TABLES {
        let rows = db
            .query(&format!("SELECT to_jsonb(t) FROM {table} t"), &[])
            .await
            .map_err(words)?;
        tables.insert(table.to_string(), rows.iter().map(|r| r.get(0)).collect());
    }
    let mut sequences = BTreeMap::new();
    for table in NUMBERED {
        // Higher than the highest id there is, where the newest was deleted:
        // a queue on disk is named after one, and it is not given out twice.
        let row = db
            .query_one(
                "SELECT pg_sequence_last_value(pg_get_serial_sequence($1, 'id')::regclass)",
                &[&table],
            )
            .await
            .map_err(words)?;
        if let Some(last) = row.get::<_, Option<i64>>(0) {
            sequences.insert(table.to_string(), last);
        }
    }
    Ok((tables, sequences))
}

/// Takes the install for itself, or says that it is not empty. Held until the
/// transaction ends, so that neither a first administrator nor a second restore
/// can come between.
async fn claim(db: &Client) -> Result<(), Refused> {
    db.batch_execute(
        "LOCK TABLE users, connections, destinations, models, alarm_rules IN EXCLUSIVE MODE",
    )
    .await?;
    let marked = db
        .execute("INSERT INTO identity_setup DEFAULT VALUES", &[])
        .await;
    match marked {
        Ok(_) => {}
        Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => return Err(Refused::Occupied),
        Err(e) => return Err(e.into()),
    }
    if occupied(db).await? {
        return Err(Refused::Occupied);
    }
    Ok(())
}

/// Whether there is anything a restore would write over.
pub async fn occupied(db: &Client) -> Result<bool, tokio_postgres::Error> {
    let row = db
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM users) OR EXISTS (SELECT 1 FROM connections)
                 OR EXISTS (SELECT 1 FROM destinations) OR EXISTS (SELECT 1 FROM models)
                 OR EXISTS (SELECT 1 FROM alarm_rules)",
            &[],
        )
        .await?;
    Ok(row.get(0))
}

/// The columns of `rows`, all of which the table here must have. One it has and
/// the rows do not gets its default: a backup of an older version.
async fn columns(db: &Client, table: &str, rows: &[Value]) -> Result<String, Refused> {
    let here: BTreeSet<String> = db
        .query(
            "SELECT attname::text FROM pg_attribute
              WHERE attrelid = to_regclass($1) AND attnum > 0 AND NOT attisdropped",
            &[&table],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let theirs: BTreeSet<&String> = rows
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|row| row.keys())
        .collect();
    if let Some(unknown) = theirs.iter().find(|c| !here.contains(**c)) {
        return Err(Refused::File(format!(
            "this backup was made by a newer version of the platform: {table} has {unknown:?}"
        )));
    }
    let quoted: Vec<String> = theirs.iter().map(|c| format!("\"{c}\"")).collect();
    Ok(quoted.join(", "))
}

async fn insert(db: &Client, table: &str, rows: Vec<Value>) -> Result<(), Refused> {
    let columns = columns(db, table, &rows).await?;
    let rows = Value::Array(rows);
    db.execute(
        &format!(
            "INSERT INTO {table} ({columns})
             SELECT {columns} FROM jsonb_populate_recordset(NULL::{table}, $1)"
        ),
        &[&rows],
    )
    .await?;
    Ok(())
}

/// Seals again, under this install's key, what was sealed under the other's.
fn reseal(rows: &mut [Value], was: Option<&Sealer>, is: Option<&Sealer>) -> Result<(), Refused> {
    for row in rows {
        let Some(sealed) = row.get("sealed_password").and_then(Value::as_str) else {
            continue;
        };
        let password = was
            .and_then(|key| key.open(sealed))
            .ok_or_else(|| Refused::File("a password in this backup cannot be opened".into()))?;
        let key = is.ok_or_else(|| {
            Refused::Failed("this install has no key to store a password with".into())
        })?;
        row["sealed_password"] = Value::String(key.seal(&password));
    }
    Ok(())
}

/// Writes all of `contents` into an empty install.
pub async fn restore(
    db: &Client,
    mut contents: Contents,
    key: Option<&Sealer>,
) -> Result<(), Refused> {
    claim(db).await?;
    if let Some(unknown) = contents
        .tables
        .keys()
        .find(|t| !TABLES.contains(&t.as_str()))
    {
        return Err(Refused::File(format!(
            "this backup was made by a newer version of the platform: it holds {unknown:?}"
        )));
    }
    let was = match &contents.password_key {
        Some(text) => Some(Sealer::parse(text).map_err(Refused::File)?),
        None => None,
    };
    for table in SEALED {
        if let Some(rows) = contents.tables.get_mut(table) {
            reseal(rows, was.as_ref(), key)?;
        }
    }
    // What a new install has written about itself gives way. Its few lines of
    // audit trail are kept, after the ones that come.
    db.batch_execute(
        "CREATE TEMPORARY TABLE kept_audit ON COMMIT DROP AS SELECT * FROM control_audit;
         DELETE FROM control_audit; DELETE FROM alarms; DELETE FROM alarm_pending;
         DELETE FROM alarm_handled; DELETE FROM alarm_notices;",
    )
    .await?;
    for table in TABLES {
        let rows = contents.tables.remove(table).unwrap_or_default();
        if rows.is_empty() {
            continue;
        }
        db.execute(&format!("DELETE FROM {table}"), &[]).await?;
        insert(db, table, rows).await?;
    }
    for table in NUMBERED {
        let last = contents.sequences.get(table).copied().unwrap_or(0);
        db.execute(
            &format!(
                "SELECT setval(pg_get_serial_sequence($1, 'id'),
                               greatest($2, (SELECT coalesce(max(id), 0) FROM {table}), 1))"
            ),
            &[&table, &last],
        )
        .await?;
    }
    db.batch_execute(
        "INSERT INTO control_audit (at, actor, action, subject, document, outcome, detail)
         SELECT at, actor, action, subject, document, outcome, detail FROM kept_audit ORDER BY id;
         -- Every program is told again what to do.
         UPDATE runtimes SET wanted = wanted + 1;
         UPDATE integrations_document SET wanted = wanted + 1;",
    )
    .await?;
    Ok(())
}
