//! Replay tests. The database tests are `#[ignore]`d because a plain
//! `cargo test` has to pass without one; run them with
//! `cargo test -p modelling --test replay -- --ignored`.
//!
//! The tests without `#[ignore]` pin `row_to_sample` on its edges and need no
//! database.

use chrono::{DateTime, TimeZone, Utc};
use modelling::model::{AttrId, AttrKind, Attribute, Transform, Value};
use modelling::replay::{replay, row_to_sample, StoredRow};
use modelling::transform::Quality;
use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

async fn connect() -> Client {
    let (client, connection) = tokio_postgres::connect(DATABASE_URL, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {DATABASE_URL}: {e}"));
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("database connection closed: {e}");
        }
    });
    client
}

fn prefix(name: &str) -> String {
    format!(
        "raw/test/replay-{name}/{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

async fn cleanup(client: &Client, prefix: &str) {
    let pattern = format!("{prefix}%");
    let _ = client
        .execute(
            "DELETE FROM samples WHERE topic_id IN (SELECT id FROM topics WHERE topic LIKE $1)",
            &[&pattern],
        )
        .await;
    let _ = client
        .execute("DELETE FROM topics WHERE topic LIKE $1", &[&pattern])
        .await;
}

/// Recent, so the rows land in an uncompressed chunk the retention policy has
/// not reached.
fn at(seconds: i64) -> DateTime<Utc> {
    static BASE: std::sync::OnceLock<DateTime<Utc>> = std::sync::OnceLock::new();
    let base = *BASE.get_or_init(|| Utc.timestamp_opt(Utc::now().timestamp() - 3600, 0).unwrap());
    base + chrono::Duration::seconds(seconds)
}

/// Fixture insert; tests may write what production code must not.
#[allow(clippy::too_many_arguments)]
async fn put(
    client: &Client,
    topic: &str,
    time: DateTime<Utc>,
    num: Option<f64>,
    num_i64: Option<i64>,
    txt: Option<&str>,
    quality: i16,
    seq: i64,
) {
    client
        .execute(
            "INSERT INTO topics (topic, kind) VALUES ($1, 'raw') ON CONFLICT DO NOTHING",
            &[&topic],
        )
        .await
        .unwrap();
    client
        .execute(
            "INSERT INTO samples (time, topic_id, num, num_i64, txt, quality, seq)
             SELECT $2, id, $3, $4, $5, $6, $7 FROM topics WHERE topic = $1",
            &[&topic, &time, &num, &num_i64, &txt, &quality, &seq],
        )
        .await
        .unwrap();
}

async fn collect(
    client: &Client,
    from: DateTime<Utc>,
    topics: &[String],
    batch: usize,
) -> (Vec<StoredRow>, DateTime<Utc>) {
    let mut rows = Vec::new();
    let last = replay(client, from, topics, batch, |r| rows.push(r))
        .await
        .unwrap();
    (rows, last)
}

fn attr(kind: AttrKind) -> Attribute {
    Attribute {
        id: AttrId(7),
        path: "site/state/x".into(),
        raw_topic: "raw/gw/src/x".into(),
        gateway: "gw".into(),
        source: "src".into(),
        kind,
        transform: Transform::None,
        unit: None,
    }
}

fn row(num: Option<f64>, num_i64: Option<i64>, txt: Option<&str>, quality: i16) -> StoredRow {
    StoredRow {
        topic: "raw/gw/src/x".into(),
        time: at(0),
        num,
        num_i64,
        txt: txt.map(String::from),
        quality,
        seq: 1,
        read_at: at(0),
    }
}

// --- database tests ----------------------------------------------------------

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_returns_rows_after_the_watermark_in_event_time_order() {
    let client = connect().await;
    let p = prefix("order");
    cleanup(&client, &p).await;
    let (a, b) = (format!("{p}/a"), format!("{p}/b"));
    // Inserted out of order, across two topics.
    put(&client, &a, at(30), Some(3.0), None, None, 0, 3).await;
    put(&client, &b, at(10), Some(1.0), None, None, 0, 1).await;
    put(&client, &a, at(20), Some(2.0), None, None, 0, 2).await;
    put(&client, &a, at(0), Some(0.0), None, None, 0, 0).await; // the watermark row
    put(&client, &a, at(-5), Some(-1.0), None, None, 0, -1).await; // before it

    let (rows, last) = collect(&client, at(0), &[a.clone(), b.clone()], 100).await;
    let got: Vec<f64> = rows.iter().map(|r| r.num.unwrap()).collect();
    // Exclusive: the row exactly at the watermark was already processed.
    assert_eq!(got, vec![1.0, 2.0, 3.0]);
    assert_eq!(rows[0].topic, b);
    assert_eq!(last, at(30));
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_with_nothing_new_returns_the_watermark_it_was_given() {
    let client = connect().await;
    let p = prefix("empty");
    cleanup(&client, &p).await;
    let a = format!("{p}/a");
    put(&client, &a, at(0), Some(1.0), None, None, 0, 0).await;
    let (rows, last) = collect(&client, at(0), &[a], 10).await;
    assert!(rows.is_empty());
    assert_eq!(last, at(0));
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_ignores_topics_not_asked_for() {
    let client = connect().await;
    let p = prefix("topics");
    cleanup(&client, &p).await;
    let (a, b) = (format!("{p}/a"), format!("{p}/b"));
    put(&client, &a, at(1), Some(1.0), None, None, 0, 0).await;
    put(&client, &b, at(2), Some(2.0), None, None, 0, 0).await;
    let (rows, _) = collect(&client, at(0), std::slice::from_ref(&a), 10).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].topic, a);
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_reads_txt_for_an_integral_value_whose_num_i64_is_null() {
    let client = connect().await;
    let p = prefix("txt");
    cleanup(&client, &p).await;
    let a = format!("{p}/a");
    // Above i64::MAX: only the digits are exact; num is the rounded double.
    put(
        &client,
        &a,
        at(1),
        Some(1.8446744073709552e19),
        None,
        Some("18446744073709551615"),
        0,
        1,
    )
    .await;
    let (rows, _) = collect(&client, at(0), &[a], 10).await;
    assert_eq!(rows[0].txt.as_deref(), Some("18446744073709551615"));
    assert_eq!(rows[0].num_i64, None);
    let s = row_to_sample(&rows[0], &attr(AttrKind::Integer));
    assert_eq!(s.value, Value::Text("18446744073709551615".into()));
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_carries_quality_through() {
    let client = connect().await;
    let p = prefix("quality");
    cleanup(&client, &p).await;
    let a = format!("{p}/a");
    put(&client, &a, at(1), Some(1.0), None, None, 0, 1).await;
    put(&client, &a, at(2), Some(1.0), None, None, 1, 2).await;
    put(&client, &a, at(3), None, None, None, 2, 3).await;
    let (rows, _) = collect(&client, at(0), &[a], 10).await;
    let q: Vec<Quality> = rows
        .iter()
        .map(|r| row_to_sample(r, &attr(AttrKind::Real)).quality)
        .collect();
    assert_eq!(q, vec![Quality::Good, Quality::Stale, Quality::Bad]);
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_reads_a_boolean_attribute_from_num_being_nonzero() {
    let client = connect().await;
    let p = prefix("bool");
    cleanup(&client, &p).await;
    let a = format!("{p}/a");
    put(&client, &a, at(1), Some(1.0), None, None, 0, 1).await;
    put(&client, &a, at(2), Some(0.0), None, None, 0, 2).await;
    let (rows, _) = collect(&client, at(0), &[a], 10).await;
    let vals: Vec<Value> = rows
        .iter()
        .map(|r| row_to_sample(r, &attr(AttrKind::Boolean)).value)
        .collect();
    assert_eq!(vals, vec![Value::Bool(true), Value::Bool(false)]);
    // The same stored row read as a Real is a number: the kind decides.
    assert_eq!(
        row_to_sample(&rows[0], &attr(AttrKind::Real)).value,
        Value::Real(1.0)
    );
    cleanup(&client, &p).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn replay_pages_in_order_and_loses_nothing_across_batch_sizes_and_cross_topic_ties() {
    let client = connect().await;
    let p = prefix("chunk");
    cleanup(&client, &p).await;
    let a = format!("{p}/a");
    let b = format!("{p}/b");
    // Rows sharing one timestamp, within a topic and across topics (a gateway
    // can stamp a whole poll cycle alike), so a page boundary falls inside a
    // tie. The same seqs on both topics mean the cursor needs topic_id to tell
    // the rows apart.
    for seq in 0..4 {
        put(&client, &a, at(5), Some(seq as f64), None, None, 0, seq).await;
        put(
            &client,
            &b,
            at(5),
            Some(10.0 + seq as f64),
            None,
            None,
            0,
            seq,
        )
        .await;
    }
    for i in 6..13 {
        put(&client, &a, at(i), Some(i as f64), None, None, 0, i).await;
    }
    let topics = [a.clone(), b.clone()];
    let (all, _) = collect(&client, at(0), &topics, 1000).await;
    assert_eq!(all.len(), 15);
    assert!(all.windows(2).all(|w| w[0].time <= w[1].time));

    // Paging at other batch sizes must give the identical sequence: nothing
    // lost or repeated at a boundary. (This does not show that `batch` bounds
    // memory; that is by construction, via LIMIT.)
    for batch in [3, 1, 4, 15, 16] {
        let (paged, last) = collect(&client, at(0), &topics, batch).await;
        assert_eq!(paged, all, "batch {batch}");
        assert_eq!(last, at(12));
    }
    cleanup(&client, &p).await;
}

// --- row_to_sample, no database -----------------------------------------------

#[test]
fn an_integral_attribute_takes_num_i64_exactly_at_i64_max() {
    // Pins that the largest i64 survives as itself. It does NOT guard against
    // reading `num`: the f64 -> i64 cast saturates to i64::MAX, so a `num` read
    // passes this. `an_integral_attribute_keeps_a_value_a_double_cannot_hold`
    // is the test that catches that; do not delete it as redundant.
    let r = row(Some(9.223372036854776e18), Some(i64::MAX), None, 0);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Integer)).value,
        Value::Int(i64::MAX)
    );
}

#[test]
fn an_integral_attribute_keeps_a_value_a_double_cannot_hold() {
    // 2^53 + 1: num rounds to 2^53, so only num_i64 is exact. The cast of the
    // rounded double would be a plausible, wrong, integer.
    let r = row(Some(9007199254740992.0), Some(9007199254740993), None, 0);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Integer)).value,
        Value::Int(9007199254740993)
    );
}

#[test]
fn an_integral_attribute_never_reads_num_even_when_it_is_all_there_is() {
    // No num_i64 and no txt: Null, not num as an integer.
    let r = row(Some(5.0), None, None, 0);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Integer)).value,
        Value::Null
    );
}

#[test]
fn an_integral_txt_that_fits_i64_becomes_an_int() {
    let r = row(Some(1.0), None, Some("-42"), 0);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Integer)).value,
        Value::Int(-42)
    );
}

#[test]
fn a_boolean_at_exactly_zero_is_false_and_a_tiny_nonzero_is_true() {
    let kind = attr(AttrKind::Boolean);
    assert_eq!(
        row_to_sample(&row(Some(0.0), None, None, 0), &kind).value,
        Value::Bool(false)
    );
    assert_eq!(
        row_to_sample(&row(Some(f64::MIN_POSITIVE), None, None, 0), &kind).value,
        Value::Bool(true)
    );
}

#[test]
fn a_bad_sample_carries_null_whatever_the_columns_hold() {
    let r = row(Some(1.0), Some(1), Some("x"), 2);
    for k in [
        AttrKind::Boolean,
        AttrKind::Integer,
        AttrKind::Real,
        AttrKind::Text,
    ] {
        let s = row_to_sample(&r, &attr(k));
        assert_eq!(s.quality, Quality::Bad);
        assert_eq!(s.value, Value::Null);
    }
}

#[test]
fn a_sample_carries_the_attribute_source_and_the_row_time() {
    let r = row(Some(1.5), None, None, 0);
    let s = row_to_sample(&r, &attr(AttrKind::Real));
    assert_eq!(s.attr, AttrId(7));
    assert_eq!(s.source.0, "src");
    assert_eq!(s.ts, r.time);
    assert_eq!(s.value, Value::Real(1.5));
}

#[test]
fn a_text_attribute_reads_txt() {
    let r = row(None, None, Some("running"), 0);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Text)).value,
        Value::Text("running".into())
    );
}

#[test]
fn an_unknown_quality_code_is_treated_as_bad() {
    let r = row(Some(1.0), None, None, 9);
    assert_eq!(
        row_to_sample(&r, &attr(AttrKind::Real)).quality,
        Quality::Bad
    );
}
