//! Checkpoint tests against the compose database.
//!
//! Every test here is `#[ignore]`d, because it needs a database and a plain
//! `cargo test` has to pass without one. Run them with
//! `cargo test -p modelling --test checkpoint -- --ignored` once the stack is up.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use modelling::checkpoint::{ensure_schema, restore, save, Checkpoint};
use modelling::kpi::{fold, KpiValue, WindowAccum};
use modelling::model::{AttrId, Kpi, KpiId, KpiInput, KpiKind, RuleId, SourceId, Value};
use modelling::publish::{kpi_message, next_seq, state_message, Publisher};
use modelling::rule::{Emission, RuleState};
use modelling::transform::Quality;
use modelling::window::{Watermark, WindowKey};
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
    ensure_schema(&client).await.unwrap();
    client
}

/// A model name unique to this test, so tests can run together.
fn model(name: &str) -> String {
    format!(
        "test-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

async fn cleanup(client: &Client, model: &str) {
    let _ = client
        .execute("DELETE FROM engine_checkpoints WHERE model = $1", &[&model])
        .await;
}

fn t(s: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_800_000_000 + s, 0).unwrap()
}

fn win(day: u32, seq_in_day: u8) -> WindowKey {
    WindowKey {
        shift: "06:00".into(),
        local_date: NaiveDate::from_ymd_opt(2026, 12, day).unwrap(),
        seq_in_day,
    }
}

fn count_kpi() -> Kpi {
    Kpi {
        id: KpiId(1),
        path: "plant/line1/cell1/kpi/good_count".into(),
        kind: KpiKind::Count,
        inputs: vec![KpiInput::Event("done".into())],
        unit: Some("pcs".into()),
        ideal_cycle_time_s: None,
    }
}

fn accum_with(parts: i64) -> WindowAccum {
    let mut acc = WindowAccum::default();
    for i in 0..parts {
        fold(
            &mut acc,
            &count_kpi(),
            &Emission {
                event: "done".into(),
                delta: 1,
                ts: t(i),
                quality: Quality::Good,
            },
        );
    }
    acc
}

/// One window's accumulators, one per KPI: a window holds a running state for
/// every KPI of its model, so the checkpoint keys them by KPI as well.
fn accums(parts: i64) -> HashMap<KpiId, WindowAccum> {
    HashMap::from([(KpiId(1), accum_with(parts))])
}

fn checkpoint(saved_at: DateTime<Utc>) -> Checkpoint {
    let mut wm = Watermark::default();
    wm.per_source.insert(SourceId("plc1".into()), t(500));
    let mut windows = HashMap::new();
    windows.insert(win(2, 0), accums(7));
    windows.insert(win(2, 1), accums(3));
    let mut rules = HashMap::new();
    rules.insert(
        RuleId(4),
        RuleState {
            last: Some(Value::Int(12)),
        },
    );
    let mut p = Publisher::default();
    p.seq.insert("a/b".into(), 41);
    p.last_ts.insert("a/b".into(), t(400));
    p.last_window.insert("k/x".into(), win(2, 1));
    p.last_value.insert("a/b".into(), Value::Text("run".into()));
    // One closed window awaiting republication, so the round trip carries it.
    Checkpoint::capture(wm, windows, rules, &p, saved_at)
        .with_reopened(std::collections::HashSet::from([win(2, 0)]))
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_checkpoint_round_trips() {
    let client = connect().await;
    let m = model("roundtrip");
    cleanup(&client, &m).await;
    let cp = checkpoint(t(600));
    save(&client, &m, &cp).await.unwrap();
    let back = restore(&client, &m).await.unwrap().unwrap();
    cleanup(&client, &m).await;
    // Whole-value equality covers watermark, windows, rules and all four
    // publisher maps, and the part count the operator would otherwise lose.
    assert_eq!(back, cp);
    assert_eq!(back.windows[&win(2, 0)][&KpiId(1)], accum_with(7));
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn restoring_with_no_checkpoint_returns_none() {
    let client = connect().await;
    let m = model("none");
    cleanup(&client, &m).await;
    assert!(restore(&client, &m).await.unwrap().is_none());
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn saving_twice_keeps_only_the_latest_per_model() {
    let client = connect().await;
    let (a, b) = (model("latest-a"), model("latest-b"));
    cleanup(&client, &a).await;
    cleanup(&client, &b).await;
    let mut first = checkpoint(t(600));
    first.windows.remove(&win(2, 1));
    let second = checkpoint(t(700));
    save(&client, &a, &first).await.unwrap();
    save(&client, &b, &first).await.unwrap();
    save(&client, &a, &second).await.unwrap();
    let got_a = restore(&client, &a).await.unwrap().unwrap();
    let got_b = restore(&client, &b).await.unwrap().unwrap();
    let rows: i64 = client
        .query_one(
            "SELECT count(*) FROM engine_checkpoints WHERE model = $1",
            &[&a],
        )
        .await
        .unwrap()
        .get(0);
    cleanup(&client, &a).await;
    cleanup(&client, &b).await;
    assert_eq!(got_a, second);
    assert_eq!(got_b, first, "saving model a must not touch model b");
    assert_eq!(rows, 1);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn saving_twice_in_the_same_instant_keeps_the_second() {
    // The edge: two saves can carry one `saved_at` (a coarse clock, or a test
    // clock). Which one is latest must not be decided by comparing it.
    let client = connect().await;
    let m = model("same-instant");
    cleanup(&client, &m).await;
    let first = checkpoint(t(600));
    let mut second = checkpoint(t(600));
    second.windows.insert(win(2, 0), accums(9));
    save(&client, &m, &first).await.unwrap();
    save(&client, &m, &second).await.unwrap();
    let got = restore(&client, &m).await.unwrap().unwrap();
    cleanup(&client, &m).await;
    assert_eq!(got, second);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_seq_high_water_mark_survives_so_republishes_stay_monotonic() {
    let client = connect().await;
    let m = model("seq");
    cleanup(&client, &m).await;
    let mut p = Publisher::default();
    p.seq.insert("a".into(), 41);
    // The highest value ever issued: the edge where saturation decides.
    p.seq.insert("top".into(), i64::MAX);
    let cp = Checkpoint::capture(
        Watermark::default(),
        HashMap::new(),
        HashMap::new(),
        &p,
        t(0),
    );
    save(&client, &m, &cp).await.unwrap();
    let mut back = restore(&client, &m).await.unwrap().unwrap().publisher();
    cleanup(&client, &m).await;
    assert_eq!(next_seq(&mut back, "a"), 42, "must not restart at 0");
    assert_eq!(next_seq(&mut back, "top"), i64::MAX);
    assert_eq!(next_seq(&mut back, "fresh"), 0);
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_restored_publisher_still_drops_an_older_window_and_keeps_event_time() {
    let client = connect().await;
    let m = model("memory");
    cleanup(&client, &m).await;
    let kpi = count_kpi();
    let kv = |n: i64| KpiValue {
        value: Value::Int(n),
        unit: None,
        quality: Quality::Good,
        ts: t(100),
    };
    let mut p = Publisher::default();
    kpi_message(&mut p, &kpi, &kv(5), &win(3, 0), "m").unwrap();
    let attr = modelling::model::Attribute {
        id: AttrId(1),
        path: "s/mode".into(),
        raw_topic: "raw/x".into(),
        gateway: "gw".into(),
        source: "plc".into(),
        kind: modelling::model::AttrKind::Text,
        transform: Default::default(),
        unit: None,
    };
    state_message(
        &mut p,
        &attr,
        &Value::Text("run".into()),
        Quality::Good,
        t(50),
        None,
        "m",
    )
    .unwrap();
    let cp = Checkpoint::capture(
        Watermark::default(),
        HashMap::new(),
        HashMap::new(),
        &p,
        t(0),
    );
    save(&client, &m, &cp).await.unwrap();
    let mut back = restore(&client, &m).await.unwrap().unwrap().publisher();
    cleanup(&client, &m).await;
    // The anti-goal: a replayed older window must not replace the newer one.
    assert!(
        !kpi_message(&mut back, &kpi, &kv(9), &win(2, 1), "m")
            .unwrap()
            .retain
    );
    // Event time and last value came back too.
    assert!(state_message(
        &mut back,
        &attr,
        &Value::Text("idle".into()),
        Quality::Good,
        t(49),
        None,
        "m"
    )
    .is_none());
    assert_eq!(back.last_value["s/mode"], Value::Text("run".into()));
}
