//! Storing rows in TimescaleDB.
//!
//! Insertion is idempotent and batched. Idempotent because the gateway
//! republishes anything it was not acknowledged for, so the same message
//! arrives more than once as a matter of course; batched because the replay
//! path has to sustain 12,000 messages a second, and a round trip per row
//! cannot.

use std::collections::HashMap;
use std::time::Duration;

use thiserror::Error;
use tokio_postgres::binary_copy::BinaryCopyInWriter;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::Type;
use tokio_postgres::Client;

use crate::decode::Row;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Database(#[from] tokio_postgres::Error),
}

/// What one flush achieved. `attempted` minus `inserted` is how many rows were
/// already stored, which is the duplicate count the historian reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlushStats {
    pub attempted: usize,
    pub inserted: usize,
}

impl FlushStats {
    pub fn duplicates(&self) -> usize {
        self.attempted.saturating_sub(self.inserted)
    }
}

/// TopicCache remembers the id of each topic, so a steady state of known tags
/// costs no topic lookups at all.
#[derive(Debug, Default)]
pub struct TopicCache {
    ids: HashMap<String, i32>,
}

impl TopicCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn get(&self, topic: &str) -> Option<i32> {
        self.ids.get(topic).copied()
    }
}

/// flush stores rows in one transaction: unknown topics are registered, the
/// rows are streamed into a temporary table with binary COPY, and that table
/// is inserted into samples ignoring anything already there.
///
/// One transaction matters because the MQTT acknowledgement is sent only after
/// this commits. A partial write would mean acknowledging messages that were
/// not stored.
/// How many times a deadlocked flush is retried before giving up.
///
/// Five is generous for what this is: the loser of a deadlock retries, finds
/// the chunk the winner created, and no longer needs the lock it lost. One
/// retry is normally enough.
const DEADLOCK_RETRIES: usize = 5;

/// `samples` is a hypertable whose `topic_id` references `topics`, so creating
/// a chunk means ALTER TABLE ... ADD CONSTRAINT against `topics`, which wants a
/// lock that conflicts with an ordinary insert into `topics`. Two writers
/// inserting a new topic into a time range whose chunk does not exist yet
/// therefore take the same two locks in opposite orders, and Postgres breaks
/// the cycle by killing one of them.
///
/// A deadlock is transient by definition -- Postgres has already rolled the
/// loser back -- and this insert is idempotent, so the whole flush is simply
/// replayed. Plan 1 runs one historian with one connection and never meets
/// this; the store tests do, because they run eight wide against a fresh
/// database, and so will anything that adds a second writer to `samples`.
fn is_deadlock(e: &tokio_postgres::Error) -> bool {
    e.code() == Some(&SqlState::T_R_DEADLOCK_DETECTED)
}

pub async fn flush(
    client: &mut Client,
    topics: &mut TopicCache,
    rows: &[Row],
) -> Result<FlushStats, StoreError> {
    if rows.is_empty() {
        return Ok(FlushStats::default());
    }

    for attempt in 0..=DEADLOCK_RETRIES {
        match flush_once(client, topics, rows).await {
            // The ids are published to the cache only here, after the commit.
            // Doing it inside the transaction was its own bug: a transaction
            // that failed after registering a topic left the cache holding an
            // id Postgres had rolled back, so every later flush wrote rows
            // against a topic that did not exist and the foreign key rejected
            // them -- for good, with the service still reporting itself
            // healthy. A deadlock was enough to trigger it.
            Ok((stats, fresh)) => {
                topics.ids.extend(fresh);
                return Ok(stats);
            }
            Err(StoreError::Database(e)) if is_deadlock(&e) && attempt < DEADLOCK_RETRIES => {
                tracing::warn!(
                    attempt = attempt + 1,
                    "a flush deadlocked against another writer; retrying"
                );
                tokio::time::sleep(Duration::from_millis(20 * (attempt as u64 + 1))).await;
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop returns on the last attempt")
}

/// One attempt at a flush. Returns the stats and the topic ids it registered,
/// which the caller publishes to the cache only once the transaction has
/// committed.
async fn flush_once(
    client: &mut Client,
    topics: &TopicCache,
    rows: &[Row],
) -> Result<(FlushStats, HashMap<String, i32>), StoreError> {
    let mut fresh: HashMap<String, i32> = HashMap::new();
    let tx = client.transaction().await?;

    // Register any topic not already known. ON CONFLICT DO UPDATE rather than
    // DO NOTHING because DO NOTHING returns no row for an existing topic, and
    // the id is needed either way.
    let unknown: Vec<&Row> = {
        let mut seen = HashMap::new();
        rows.iter()
            .filter(|r| topics.get(&r.topic).is_none())
            .filter(|r| seen.insert(r.topic.clone(), ()).is_none())
            .collect()
    };
    if !unknown.is_empty() {
        let statement = tx
            .prepare(
                "INSERT INTO topics (topic, kind) VALUES ($1, $2)
                 ON CONFLICT (topic) DO UPDATE SET kind = EXCLUDED.kind
                 RETURNING id",
            )
            .await?;
        for row in unknown {
            let inserted = tx.query_one(&statement, &[&row.topic, &row.kind]).await?;
            fresh.insert(row.topic.clone(), inserted.get::<_, i32>(0));
        }
    }

    tx.batch_execute(
        "CREATE TEMP TABLE samples_in (
             time      TIMESTAMPTZ NOT NULL,
             topic_id  INT NOT NULL,
             num       DOUBLE PRECISION,
             num_i64   BIGINT,
             txt       TEXT,
             quality   SMALLINT NOT NULL,
             seq       BIGINT NOT NULL,
             unit      TEXT
         ) ON COMMIT DROP",
    )
    .await?;

    let sink = tx
        .copy_in(
            "COPY samples_in (time, topic_id, num, num_i64, txt, quality, seq, unit) FROM STDIN BINARY",
        )
        .await?;
    let writer = BinaryCopyInWriter::new(
        sink,
        &[
            Type::TIMESTAMPTZ,
            Type::INT4,
            Type::FLOAT8,
            Type::INT8,
            Type::TEXT,
            Type::INT2,
            Type::INT8,
            Type::TEXT,
        ],
    );
    futures_write(writer, topics, &fresh, rows).await?;

    // The dedup index is (topic_id, time, seq), so a message the gateway
    // republished after a missed acknowledgement collides here and is ignored.
    let inserted = tx
        .execute(
            "INSERT INTO samples (time, topic_id, num, num_i64, txt, quality, seq, unit)
             SELECT time, topic_id, num, num_i64, txt, quality, seq, unit FROM samples_in
             ON CONFLICT DO NOTHING",
            &[],
        )
        .await?;

    tx.commit().await?;

    Ok((
        FlushStats {
            attempted: rows.len(),
            inserted: inserted as usize,
        },
        fresh,
    ))
}

/// futures_write streams the rows into the COPY sink. Split out because the
/// writer has to be pinned.
async fn futures_write(
    writer: BinaryCopyInWriter,
    topics: &TopicCache,
    fresh: &HashMap<String, i32>,
    rows: &[Row],
) -> Result<(), tokio_postgres::Error> {
    let writer = std::pin::pin!(writer);
    let mut writer = writer;
    for row in rows {
        // Every topic was registered above, so a missing id is impossible; 0
        // would violate the foreign key and fail the transaction loudly rather
        // than storing a row against the wrong tag.
        let topic_id = topics
            .get(&row.topic)
            .or_else(|| fresh.get(&row.topic).copied())
            .unwrap_or(0);
        writer
            .as_mut()
            .write(&[
                &row.time,
                &topic_id,
                &row.num,
                &row.num_i64,
                &row.txt,
                &row.quality,
                &row.seq,
                &row.unit,
            ])
            .await?;
    }
    writer.finish().await?;
    Ok(())
}
