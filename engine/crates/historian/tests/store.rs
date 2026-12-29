//! Store tests against the compose database.
//!
//! Every test here is `#[ignore]`d, because it needs a database and a plain
//! `cargo test` has to pass without one -- CI's Rust job has no stack, and
//! these seven tests failed it. Run them with `make test-integration`, or
//! directly with `cargo test -p historian --test store -- --ignored`, once
//! `make stack-up` has brought the database up.

use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use historian::decode::Row;
use historian::store::{flush, TopicCache};
use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

async fn connect() -> Client {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("database connection closed: {e}");
        }
    });
    historian::schema::ensure_units(&client)
        .await
        .expect("the schema this version stores into");
    client
}

/// A topic prefix unique to this test, so tests can run together without
/// reading each other's rows.
fn prefix(name: &str) -> String {
    format!(
        "raw/test/{name}/{}",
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

fn at(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1796000000 + seconds, 0).unwrap()
}

/// A time in a chunk no previous run has created, so a flush into it has to
/// create the chunk. Chunks are one day wide, so this moves by whole days.
/// Without this the race under test only happens on a fresh database.
fn in_a_fresh_chunk() -> DateTime<Utc> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    Utc.timestamp_opt(2_000_000_000 + (unique % 100_000) * 86_400, 0)
        .unwrap()
}

fn row(topic: &str, time: DateTime<Utc>, seq: i64) -> Row {
    Row {
        topic: topic.to_string(),
        kind: "raw",
        time,
        num: Some(21.5),
        num_i64: None,
        txt: None,
        quality: 0,
        seq,
        unit: None,
    }
}

async fn count(client: &Client, topic: &str) -> i64 {
    client
        .query_one(
            "SELECT count(*) FROM samples s JOIN topics t ON t.id = s.topic_id
             WHERE t.topic = $1",
            &[&topic],
        )
        .await
        .expect("count rows")
        .get(0)
}

// --- tests -----------------------------------------------------------------

/// The gateway republishes anything it was not acknowledged for, so the same
/// message arrives twice as a matter of course. Storing it twice would make
/// every count and every average wrong.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn same_message_twice_stores_once() {
    let mut client = connect().await;
    let p = prefix("dedup");
    let topic = format!("{p}/tag");
    cleanup(&client, &p).await;

    let rows = vec![row(&topic, at(0), 1)];
    let mut topics = TopicCache::new();

    let first = flush(&mut client, &mut topics, &rows)
        .await
        .expect("first flush");
    assert_eq!(first.attempted, 1);
    assert_eq!(first.inserted, 1, "the first flush stores the row");

    let second = flush(&mut client, &mut topics, &rows)
        .await
        .expect("second flush");
    assert_eq!(second.attempted, 1);
    assert_eq!(second.inserted, 0, "the second flush stores nothing");
    assert_eq!(second.duplicates(), 1);

    assert_eq!(count(&client, &topic).await, 1, "one row is stored");
    cleanup(&client, &p).await;
}

/// A tag's id is looked up once. In a steady state of known tags the hot path
/// does no topic queries at all.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn topic_cache_reuses_ids() {
    let mut client = connect().await;
    let p = prefix("cache");
    let topic = format!("{p}/tag");
    cleanup(&client, &p).await;

    let mut topics = TopicCache::new();
    flush(&mut client, &mut topics, &[row(&topic, at(0), 1)])
        .await
        .expect("first flush");
    let id = topics.get(&topic).expect("the topic was cached");

    flush(&mut client, &mut topics, &[row(&topic, at(1), 2)])
        .await
        .expect("second flush");

    assert_eq!(topics.get(&topic), Some(id), "the id did not change");
    assert_eq!(topics.len(), 1);

    let rows: i64 = client
        .query_one("SELECT count(*) FROM topics WHERE topic = $1", &[&topic])
        .await
        .expect("count topics")
        .get(0);
    assert_eq!(rows, 1, "one topics row for one topic");
    cleanup(&client, &p).await;
}

/// A gateway catching up after an outage replays old samples while new ones
/// keep arriving, so rows reach the database out of order. All of them must be
/// stored: the history is ordered by its event time, not by arrival.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn out_of_order_times_all_stored() {
    let mut client = connect().await;
    let p = prefix("order");
    let topic = format!("{p}/tag");
    cleanup(&client, &p).await;

    let mut topics = TopicCache::new();
    let rows = vec![
        row(&topic, at(300), 3),
        row(&topic, at(100), 1),
        row(&topic, at(200), 2),
    ];
    let stats = flush(&mut client, &mut topics, &rows).await.expect("flush");
    assert_eq!(stats.inserted, 3);

    let stored = client
        .query(
            "SELECT time FROM samples s JOIN topics t ON t.id = s.topic_id
             WHERE t.topic = $1 ORDER BY time",
            &[&topic],
        )
        .await
        .expect("read back");
    let times: Vec<DateTime<Utc>> = stored.iter().map(|r| r.get(0)).collect();
    assert_eq!(times, vec![at(100), at(200), at(300)]);
    cleanup(&client, &p).await;
}

/// The replay target is 12,000 messages a second, so a 5,000 row batch has to
/// commit well inside half a second.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn flush_5000_rows_under_500ms() {
    let mut client = connect().await;
    let p = prefix("rate");
    cleanup(&client, &p).await;

    let mut topics = TopicCache::new();
    let rows: Vec<Row> = (0..5000)
        .map(|i| row(&format!("{p}/tag{:04}", i % 500), at(i), i))
        .collect();

    // One warm batch first, so the measurement is not dominated by registering
    // five hundred new topics.
    let warm: Vec<Row> = rows
        .iter()
        .take(500)
        .map(|r| Row {
            seq: r.seq + 1_000_000,
            ..r.clone()
        })
        .collect();
    flush(&mut client, &mut topics, &warm)
        .await
        .expect("warm flush");

    // The best of three: what else the computer is doing can only add to it.
    let mut elapsed = Duration::MAX;
    for round in 0..3 {
        let rows: Vec<Row> = rows
            .iter()
            .map(|r| Row {
                time: r.time + chrono::Duration::hours(round),
                ..r.clone()
            })
            .collect();
        let start = Instant::now();
        let stats = flush(&mut client, &mut topics, &rows).await.expect("flush");
        elapsed = elapsed.min(start.elapsed());
        assert_eq!(stats.inserted, 5000, "every row stored");
    }
    println!("flushed 5000 rows in {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(500),
        "flushing 5000 rows took {elapsed:?}, want under 500ms"
    );
    cleanup(&client, &p).await;
}

/// The storage half of the large-integer decision: an Int64 above 2^53 must
/// read back exactly, and num must still hold the approximation so numeric
/// queries work for every tag.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn large_integer_round_trips_exactly() {
    const EXACT: i64 = 9007199254740993; // 2^53 + 1

    let mut client = connect().await;
    let p = prefix("exact");
    let topic = format!("{p}/counter");
    cleanup(&client, &p).await;

    let mut topics = TopicCache::new();
    let rows = vec![Row {
        topic: topic.clone(),
        kind: "raw",
        time: at(0),
        num: Some(EXACT as f64),
        num_i64: Some(EXACT),
        txt: None,
        quality: 0,
        seq: 1,
        unit: None,
    }];
    flush(&mut client, &mut topics, &rows).await.expect("flush");

    let stored = client
        .query_one(
            "SELECT num, num_i64 FROM samples s JOIN topics t ON t.id = s.topic_id
             WHERE t.topic = $1",
            &[&topic],
        )
        .await
        .expect("read back");

    let num: f64 = stored.get(0);
    let num_i64: i64 = stored.get(1);

    assert_eq!(num_i64, EXACT, "num_i64 must hold the exact value");
    assert_ne!(
        num as i64, EXACT,
        "num is a double and is expected to approximate; if it held the exact \
         value this test would no longer show why num_i64 exists"
    );
    cleanup(&client, &p).await;
}

/// A UInt64 above i64::MAX is stored as exact digits in txt, which is the one
/// corner the decision record calls out.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn uint64_above_i64_max_round_trips_as_text() {
    let mut client = connect().await;
    let p = prefix("huge");
    let topic = format!("{p}/serial");
    cleanup(&client, &p).await;

    let mut topics = TopicCache::new();
    let rows = vec![Row {
        topic: topic.clone(),
        kind: "raw",
        time: at(0),
        num: Some(18446744073709551615.0),
        num_i64: None,
        txt: Some("18446744073709551615".to_string()),
        quality: 0,
        seq: 1,
        unit: None,
    }];
    flush(&mut client, &mut topics, &rows).await.expect("flush");

    let stored = client
        .query_one(
            "SELECT txt, num_i64 FROM samples s JOIN topics t ON t.id = s.topic_id
             WHERE t.topic = $1",
            &[&topic],
        )
        .await
        .expect("read back");

    assert_eq!(
        stored.get::<_, Option<String>>(0).as_deref(),
        Some("18446744073709551615")
    );
    assert_eq!(stored.get::<_, Option<i64>>(1), None);
    cleanup(&client, &p).await;
}

/// Two writers inserting a new topic into a time range whose chunk does not
/// exist yet deadlock in Postgres: creating the chunk runs
/// `ALTER TABLE <chunk> ADD CONSTRAINT ... REFERENCES topics`, whose lock
/// conflicts with an ordinary insert into `topics`, so the two transactions
/// take the same pair of locks in opposite orders. Both must still store.
///
/// Plan 1 runs one historian on one connection and never meets this. These
/// tests did -- six of the eight failed on a fresh database, every one of them
/// with SQLSTATE 40P01 -- and so will anything that adds a second writer to
/// `samples`, which the modelling engine does.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn two_writers_creating_the_same_chunk_both_succeed() {
    let when = in_a_fresh_chunk();
    let p = prefix("chunkrace");

    let mut a = connect().await;
    let mut b = connect().await;
    let mut topics_a = TopicCache::new();
    let mut topics_b = TopicCache::new();

    let rows_a = vec![row(&format!("{p}/a"), when, 1)];
    let rows_b = vec![row(&format!("{p}/b"), when, 1)];

    let (first, second) = tokio::join!(
        flush(&mut a, &mut topics_a, &rows_a),
        flush(&mut b, &mut topics_b, &rows_b),
    );
    first.expect("one writer must store despite racing chunk creation");
    second.expect("the other writer must store despite racing chunk creation");

    assert_eq!(count(&a, &format!("{p}/a")).await, 1, "A's row is stored");
    assert_eq!(count(&a, &format!("{p}/b")).await, 1, "B's row is stored");

    cleanup(&a, &p).await;
}

/// An empty flush must not open a transaction or report anything.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn empty_flush_does_nothing() {
    let mut client = connect().await;
    let mut topics = TopicCache::new();
    let stats = flush(&mut client, &mut topics, &[]).await.expect("flush");
    assert_eq!(stats, Default::default());
    assert!(topics.is_empty());
}

/// A dropped database connection must be recoverable.
///
/// tokio_postgres gives no way back once a connection task has ended: every
/// later query on that client fails, forever. The historian retried the same
/// dead client once a second while publishing "online" and answering its
/// healthcheck, so an ordinary database restart lost everything the broker
/// could not hold. This pins the two facts the fix rests on -- the client
/// reports itself closed, and a fresh one stores again.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_dropped_connection_is_detectable_and_recoverable() {
    let mut client = connect().await;
    let prefix = prefix("reconnect");
    let mut topics = TopicCache::new();

    let rows = vec![row(&format!("{prefix}/a"), at(1), 1)];
    flush(&mut client, &mut topics, &rows)
        .await
        .expect("first flush");
    assert!(!client.is_closed(), "a working client is not closed");

    // What a database restart does to this connection, from the server side.
    //
    // Only this test's own backend is terminated. Killing every other client
    // backend -- which an earlier version of this did -- takes down the
    // sibling tests running in parallel and the historian itself.
    //
    // A note I had written here guessed that an unexplained "most of these
    // tests failed at once" flake was this same thing. It was not. That flake
    // was chunk-creation deadlocking against the topics insert, which
    // two_writers_creating_the_same_chunk_both_succeed now covers; it only
    // appears on a database with no chunk for the time range yet, which is why
    // it looked intermittent.
    let pid: i32 = client
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .expect("read this connection's backend pid")
        .get(0);
    let killer = connect().await;
    killer
        .execute("SELECT pg_terminate_backend($1)", &[&pid])
        .await
        .expect("terminate this test's own backend");

    // The next use of the dead client fails, and it says so.
    let after = flush(&mut client, &mut topics, &rows).await;
    assert!(
        after.is_err() || client.is_closed(),
        "a terminated connection must surface as an error or a closed client"
    );

    // A fresh client stores again, which is what the historian now does
    // rather than retrying the dead one forever.
    let mut fresh = connect().await;
    let mut fresh_topics = TopicCache::new();
    let rows = vec![row(&format!("{prefix}/b"), at(2), 2)];
    flush(&mut fresh, &mut fresh_topics, &rows)
        .await
        .expect("a fresh connection must store");

    cleanup(&fresh, &prefix).await;
}
