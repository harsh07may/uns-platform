//! Replay from `samples`.
//!
//! One code path serves two purposes: recovering a gap longer than the
//! broker's retention after a restart, and re-running a corrected model over
//! past data, which is why raw history is kept at all. Because both go through
//! here, every restart exercises it.
//!
//! History is bounded. `samples` compresses after 7 days and is dropped after
//! as many as Admin > Storage says, 90 unless somebody changed it, so a replay
//! reaches back that far and no further, and anything older than 7 days reads compressed chunks. Rows are therefore fetched a bounded batch at
//! a time rather than a range at a time.
//!
//! This module only ever reads. It never writes to `samples` or `topics`.
//!
//! `samples` records no declared type: `num`, `num_i64` and `txt` are all that
//! is left of the wire type. [`replay`] therefore yields raw [`StoredRow`]s and
//! knows nothing about models, and [`row_to_sample`] is the one place where an
//! attribute's `AttrKind` decides how a row is read back.

use chrono::{DateTime, Utc};
use thiserror::Error;
use tokio_postgres::Client;

use crate::model::{AttrKind, Attribute, Value};
use crate::transform::{Quality, Sample};

/// One row of `samples`, joined to its topic, exactly as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    pub topic: String,
    pub time: DateTime<Utc>,
    pub num: Option<f64>,
    pub num_i64: Option<i64>,
    pub txt: Option<String>,
    pub quality: i16,
    pub seq: i64,
    /// When this side got it: when the runtime read it, for a live message,
    /// and when it was stored, for one from history.
    pub read_at: DateTime<Utc>,
}

#[derive(Debug, Error)]
pub enum ReplayError {
    #[error("reading samples: {0}")]
    Db(#[from] tokio_postgres::Error),
}

/// Read `topics` from `samples` in event-time order, strictly after `from`, and
/// hand each row to `f`. Returns the event time of the last row yielded, or
/// `from` when there was none: the watermark to checkpoint.
///
/// `from` is exclusive. A checkpoint's watermark is the time of a row already
/// processed, so including it would process that row twice, and a counter delta
/// or an edge rule counts twice. The cost is that a row stored later with
/// exactly the watermark's timestamp (another source, or the same source with a
/// different `seq`) would be skipped; timestamps are source timestamps at
/// sub-millisecond precision and the historian writes a batch at a time, so this
/// is rare, and it errs toward missing rather than doubling.
///
/// Rows are fetched `batch` at a time by keyset on `(time, topic_id, seq)`, so
/// at most `batch` rows are held at once and a boundary falling inside a run of
/// equal timestamps loses and repeats nothing. A `batch` of 0 is read as 1.
pub async fn replay(
    client: &Client,
    from: DateTime<Utc>,
    topics: &[String],
    batch: usize,
    mut f: impl FnMut(StoredRow),
) -> Result<DateTime<Utc>, ReplayError> {
    let limit = batch.max(1) as i64;
    let topics: Vec<String> = topics.to_vec();
    // The cursor starts at the largest key sharing `from`'s time, so the first
    // page is exactly "time > from" under the same comparison as every later one.
    let mut cursor: (DateTime<Utc>, i32, i64) = (from, i32::MAX, i64::MAX);
    let mut last = from;
    loop {
        let rows = client
            .query(
                "SELECT s.time, s.topic_id, t.topic, s.num, s.num_i64, s.txt, s.quality, s.seq,
                        s.received_at
                 FROM samples s JOIN topics t ON t.id = s.topic_id
                 WHERE t.topic = ANY($1)
                   AND s.time >= $2
                   AND (s.time, s.topic_id, s.seq) > ($2, $3, $4)
                 ORDER BY s.time, s.topic_id, s.seq
                 LIMIT $5",
                &[&topics, &cursor.0, &cursor.1, &cursor.2, &limit],
            )
            .await?;
        let n = rows.len();
        for r in rows {
            let time: DateTime<Utc> = r.get("time");
            cursor = (time, r.get("topic_id"), r.get("seq"));
            last = time;
            f(StoredRow {
                topic: r.get("topic"),
                time,
                num: r.get("num"),
                num_i64: r.get("num_i64"),
                txt: r.get("txt"),
                quality: r.get("quality"),
                seq: r.get("seq"),
                read_at: r.get("received_at"),
            });
        }
        if (n as i64) < limit {
            return Ok(last);
        }
    }
}

/// The historian's quality codes: good 0, stale 1, bad 2. A code outside that
/// set is read as `Bad`, the worst, rather than trusted.
fn quality(code: i16) -> Quality {
    match code {
        0 => Quality::Good,
        1 => Quality::Stale,
        _ => Quality::Bad,
    }
}

/// Read a stored row as the attribute declares it.
///
/// - `Boolean`: stored as `num` 1.0 or 0.0, indistinguishable from a real, so it
///   is `num != 0` because the model says so.
/// - `Integer`: `num_i64`, else `txt` parsed. `num` is never read, since it is
///   the approximation ADR 0001 exists to avoid. A `txt` that does not fit an
///   `i64` (a `UInt64` above `i64::MAX`) comes back as `Value::Text` with its
///   exact digits, because `Value` has no unsigned variant and a lossy integer
///   would be the silent failure this guards against.
/// - `Real`: `num`.  `Text`: `txt`.
///
/// A `Bad` sample, or a column the kind needs being null, gives `Value::Null`,
/// never a zero. The attribute's transform is not applied here.
pub fn row_to_sample(row: &StoredRow, attr: &Attribute) -> Sample {
    let q = quality(row.quality);
    let value = if q == Quality::Bad {
        Value::Null
    } else {
        match attr.kind {
            AttrKind::Boolean => row.num.map_or(Value::Null, |n| Value::Bool(n != 0.0)),
            AttrKind::Integer => match (row.num_i64, row.txt.as_deref()) {
                (Some(i), _) => Value::Int(i),
                (None, Some(t)) => match t.trim().parse::<i64>() {
                    Ok(i) => Value::Int(i),
                    Err(_) => Value::Text(t.to_string()),
                },
                (None, None) => Value::Null,
            },
            AttrKind::Real => row.num.map_or(Value::Null, Value::Real),
            AttrKind::Text => row.txt.clone().map_or(Value::Null, Value::Text),
        }
    };
    Sample {
        attr: attr.id,
        source: attr.source_id(),
        value,
        quality: q,
        ts: row.time,
        read_at: row.read_at,
    }
}
