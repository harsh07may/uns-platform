//! The SQL, run against a real PostgreSQL.
//!
//! Every test here is `#[ignore]`d, because it needs a database -- the same
//! arrangement as `modelling`'s. Run it with the stack up:
//!
//! ```text
//! make stack-up
//! cargo test -p control --test postgres -- --ignored
//! ```
//!
//! This exists because `store.rs` is the one part of this crate that pure
//! unit tests cannot reach. A misspelled column, a `kind` filter that matches
//! nothing, a `DISTINCT ON` whose ordering picks the wrong row: none of those
//! are visible until the query runs. The model tables are created and seeded
//! by `modelling::schema`'s own code rather than a copy of its DDL, so a
//! column renamed there fails here instead of drifting.

use std::path::Path;

use chrono::{Duration, Utc};
use control::store;
use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

async fn connect() -> Client {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    historian::schema::ensure_units(&client)
        .await
        .expect("storage schema");
    client
}

/// A clean slate for this test's own revision, leaving anything else alone.
async fn reset(client: &Client, revision: &str) {
    modelling::schema::ensure_schema(client)
        .await
        .expect("model schema");
    client
        .execute("DELETE FROM models WHERE revision = $1", &[&revision])
        .await
        .expect("clear the model");
    client
        .batch_execute(
            "DELETE FROM samples WHERE topic_id IN
                 (SELECT id FROM topics WHERE topic LIKE 'demo/%'
                     OR topic LIKE '_meta/%');
             DELETE FROM topics WHERE topic LIKE 'demo/%' OR topic LIKE '_meta/%';",
        )
        .await
        .expect("clear samples");
}

async fn topic_id(client: &Client, topic: &str, kind: &str) -> i32 {
    client
        .query_one(
            "INSERT INTO topics (topic, kind) VALUES ($1, $2)
             ON CONFLICT (topic) DO UPDATE SET kind = EXCLUDED.kind
             RETURNING id",
            &[&topic, &kind],
        )
        .await
        .expect("topic")
        .get(0)
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_model_queries_read_what_the_engine_seeded() {
    let client = connect().await;
    let revision = {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/models/rig.json")
            .canonicalize()
            .expect("the rig fixture");
        let rev: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture).unwrap()).unwrap();
        let rev = rev["revision"].as_str().unwrap().to_string();
        reset(&client, &rev).await;
        modelling::schema::seed_from_json(&client, &fixture)
            .await
            .expect("seed");
        rev
    };

    let models = store::models(&client).await.expect("models");
    let m = models
        .iter()
        .find(|m| m.revision == revision)
        .unwrap_or_else(|| panic!("the seeded revision {revision} is not in {models:?}"));
    assert!(!m.root.is_empty(), "the model has no root");
    assert!(
        m.rule_count > 0,
        "the seeded model has rules; the join counted {}",
        m.rule_count
    );
    assert!(
        !m.events.is_empty(),
        "the seeded model's rules produce events; array_agg returned none"
    );

    let attrs = store::attributes(&client).await.expect("attributes");
    let mine: Vec<_> = attrs
        .iter()
        .filter(|a| a.model_revision == revision)
        .collect();
    assert!(
        mine.len() > 10,
        "the rig model has many attributes; the query returned {}",
        mine.len()
    );
    assert!(
        mine.iter().any(|a| a.unit.is_some()),
        "no attribute came back with a unit, though the fixture sets them"
    );
    assert!(
        mine.iter().all(|a| a.raw_topic.starts_with("raw/")),
        "an attribute came back without its raw-topic lineage"
    );
}

/// The overview is about what is running. A draft shares its line's root, so
/// its attributes sit on the same UNS paths as the active revision's -- and
/// nothing is ever published on them, because the engine does not run a draft.
/// Serving both would put two trees in the console, one of them permanently
/// empty.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_model_queries_leave_drafts_out() {
    let client = connect().await;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/models/rig.json")
        .canonicalize()
        .expect("the rig fixture");
    let mut model = modelling::model::Model::from_json(
        &std::fs::read_to_string(&fixture).expect("read the fixture"),
    )
    .expect("parse the fixture");

    // A line of this test's own, so the shipped fixture's own revision is not
    // what decides the result.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_nanos();
    let root = format!("demo/test/drafts/{stamp}");
    let old = model.root.clone();
    for a in &mut model.attributes {
        if let Some(rest) = a.path.strip_prefix(&old) {
            a.path = format!("{root}{rest}");
        }
    }
    for k in &mut model.kpis {
        if let Some(rest) = k.path.strip_prefix(&old) {
            k.path = format!("{root}{rest}");
        }
    }
    model.root = root.clone();
    let active = format!("{root}-active");
    let draft = format!("{root}-draft");

    model.revision = active.clone();
    modelling::schema::store_draft(&client, &model, None)
        .await
        .expect("store the one that will run");
    modelling::schema::activate(&client, &active, None)
        .await
        .expect("activate it");
    model.revision = draft.clone();
    modelling::schema::store_draft(&client, &model, None)
        .await
        .expect("store the draft");

    let models = store::models(&client).await.expect("models");
    let revisions: Vec<&str> = models
        .iter()
        .filter(|m| m.root == root)
        .map(|m| m.revision.as_str())
        .collect();
    assert_eq!(
        revisions,
        vec![active.as_str()],
        "the overview must list the revision that runs, and only it"
    );

    let attrs = store::attributes(&client).await.expect("attributes");
    assert!(
        attrs.iter().any(|a| a.model_revision == active),
        "the active revision's attributes are missing, so this proves nothing"
    );
    assert!(
        !attrs.iter().any(|a| a.model_revision == draft),
        "a draft's attributes reached the overview"
    );

    let _ = client
        .execute("DELETE FROM models WHERE root = $1", &[&root])
        .await;
}

/// `DISTINCT ON` has to pick the newest row per topic, and break a tie on the
/// same event time by `seq` -- which is what makes a correction win over the
/// value it corrects. Ordering by time alone would choose between them
/// arbitrarily, so a corrected reading would show the superseded value at
/// random, and only sometimes.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_newest_value_wins_and_a_correction_beats_what_it_corrects() {
    let client = connect().await;
    reset(&client, "none").await;

    let topic = "demo/lab/assembly/line1/conveyor/state/speed";
    let id = topic_id(&client, topic, "uns").await;
    let t0 = Utc::now() - Duration::seconds(60);

    for (time, seq, num) in [
        (t0, 1_i64, 10.0_f64),
        (t0 + Duration::seconds(10), 2, 20.0),
        // A correction: same event time as seq 2, higher seq.
        (t0 + Duration::seconds(10), 3, 22.0),
    ] {
        client
            .execute(
                "INSERT INTO samples (time, topic_id, num, quality, seq)
                 VALUES ($1, $2, $3, 0, $4)",
                &[&time, &id, &num, &seq],
            )
            .await
            .expect("insert");
    }

    let values = store::newest_values(&client).await.expect("newest");
    let v = values
        .get(topic)
        .unwrap_or_else(|| panic!("{topic} is missing from {:?}", values.keys()));
    assert_eq!(
        v.value,
        serde_json::json!(22.0),
        "the correction at seq 3 did not win over seq 2 at the same event time"
    );
    assert_eq!(v.seq, 3);
}

/// A raw or meta topic must not appear among the tree's values. The filter is
/// `t.kind = 'uns'`, and a filter that matches everything is the easiest way
/// for this query to be wrong while looking right.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn raw_and_meta_topics_are_not_served_as_tree_values() {
    let client = connect().await;
    reset(&client, "none").await;

    let now = Utc::now();
    for (topic, kind) in [
        ("demo/lab/assembly/line1/conveyor/state/speed", "uns"),
        ("raw/gw_lab_1/plc/ns=2;s=Speed", "raw"),
        ("_meta/historian/health", "meta"),
    ] {
        let id = topic_id(&client, topic, kind).await;
        client
            .execute(
                "INSERT INTO samples (time, topic_id, num, quality, seq)
                 VALUES ($1, $2, 1.0, 0, 1)",
                &[&now, &id],
            )
            .await
            .expect("insert");
    }

    let values = store::newest_values(&client).await.expect("newest");
    assert!(values.contains_key("demo/lab/assembly/line1/conveyor/state/speed"));
    for leaked in ["raw/gw_lab_1/plc/ns=2;s=Speed", "_meta/historian/health"] {
        assert!(
            !values.contains_key(leaked),
            "{leaked} was served as a tree value; the kind filter is not working"
        );
    }
}

/// Metrics topics live under `_meta/` too, and counting one as health would
/// make the lag read from whichever meta topic happened to be written last.
///
/// What this test can and cannot pin, measured rather than assumed: the SQL
/// `LIKE` and the Rust prefix/suffix check both exclude metrics rows, so
/// loosening *either one alone* leaves every assertion here passing. Loosening
/// both fails it. That is defence in depth working as intended, but it means
/// this test pins the pair and not either half -- do not read it as coverage
/// of the `LIKE` pattern.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_lag_query_reads_health_rows_and_only_those() {
    let client = connect().await;
    reset(&client, "none").await;

    let now = Utc::now();
    for (topic, kind, ago) in [
        ("_meta/historian/health", "meta", 2_i64),
        ("_meta/gw_lab_1/health", "meta", 9),
        ("_meta/historian/metrics/inserted", "meta", 1),
    ] {
        let id = topic_id(&client, topic, kind).await;
        let t = now - Duration::seconds(ago);
        client
            .execute(
                "INSERT INTO samples (time, topic_id, txt, quality, seq)
                 VALUES ($1, $2, 'online', 0, -1)",
                &[&t, &id],
            )
            .await
            .expect("insert");
    }

    let health = store::stored_health(&client).await.expect("stored health");
    assert!(health.contains_key("historian"), "got {health:?}");
    assert!(health.contains_key("gw_lab_1"), "got {health:?}");
    assert_eq!(
        health.len(),
        2,
        "a metrics topic was counted as health: {health:?}"
    );
}

/// History comes back oldest-first within the window, and the bound keeps the
/// *newest* rows -- handing back the start of a long window and calling it the
/// history would hide everything recent.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn history_is_bounded_to_the_newest_rows_and_returned_oldest_first() {
    let client = connect().await;
    reset(&client, "none").await;

    let topic = "demo/lab/assembly/line1/conveyor/state/speed";
    let id = topic_id(&client, topic, "uns").await;
    let t0 = Utc::now() - Duration::seconds(100);
    for n in 0..20_i64 {
        client
            .execute(
                "INSERT INTO samples (time, topic_id, num_i64, quality, seq)
                 VALUES ($1, $2, $3, 0, $4)",
                &[&(t0 + Duration::seconds(n)), &id, &n, &n],
            )
            .await
            .expect("insert");
    }

    let points = store::history(&client, topic, t0, Utc::now(), 5)
        .await
        .expect("history");
    assert_eq!(points.len(), 5);

    let values: Vec<i64> = points
        .iter()
        .map(|p| p.value.as_i64().expect("an exact integer"))
        .collect();
    assert_eq!(
        values,
        vec![15, 16, 17, 18, 19],
        "the limit kept the oldest rows instead of the newest, or the result \
         was not flipped back to oldest-first"
    );
}

/// The reason `num_i64` exists, proved through a real round trip rather than
/// through the column-decoding function alone.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_large_counter_survives_the_round_trip_exactly() {
    let client = connect().await;
    reset(&client, "none").await;

    let topic = "demo/lab/assembly/line1/counter/state/total";
    let id = topic_id(&client, topic, "uns").await;
    let exact = 9_007_199_254_740_993_i64;
    assert_ne!(exact as f64 as i64, exact, "the premise: the double lies");

    client
        .execute(
            "INSERT INTO samples (time, topic_id, num, num_i64, quality, seq)
             VALUES (now(), $1, $2, $3, 0, 1)",
            &[&id, &(exact as f64), &exact],
        )
        .await
        .expect("insert");

    let values = store::newest_values(&client).await.expect("newest");
    assert_eq!(
        values[topic].value,
        serde_json::json!(exact),
        "a counter above 2^53 came back changed"
    );
}
