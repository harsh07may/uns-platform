//! What is stored, and that a start goes on from it. They need a database:
//! `TEST_DATABASE_URL`, or the test stack's.

use alarms::rule::Severity;
use alarms::store;
use alarms::watch::{About, Alarm, Change, Key, Pending};
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::{json, Value};
use tokio_postgres::{Client, NoTls};

/// A database schema of the test's own, on a connection of its own.
async fn database(name: &str) -> Client {
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://uns:uns@localhost:5432/uns".into());
    let (db, connection) = tokio_postgres::connect(&url, NoTls).await.expect("connect");
    tokio::spawn(connection);
    db.batch_execute(&format!(
        "DROP SCHEMA IF EXISTS {name} CASCADE; CREATE SCHEMA {name}; SET search_path = {name}"
    ))
    .await
    .expect("a schema of its own");
    store::ensure_schema(&db).await.expect("the tables");
    db
}

fn at(s: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 29, 10, 0, 0).unwrap() + Duration::seconds(s)
}

fn began(key: &Key, message: &str) -> Change {
    let alarm = Alarm {
        rule: Some(1),
        about: About::Tag,
        subject: "plant-1/oven/state/temperature".into(),
        device: None,
        severity: Severity::Warning,
        message: message.into(),
        value: Some(json!(90.5)),
        unit: None,
        began_at: at(1),
        late: false,
    };
    Change::Began(key.clone(), alarm)
}

fn ended(key: &Key, s: i64) -> Change {
    Change::Ended {
        key: key.clone(),
        at: at(s),
        why: None,
    }
}

#[tokio::test]
#[ignore = "needs a database"]
async fn who_was_told_that_it_began_is_told_that_it_ended() {
    let mut db = database("alarms_told").await;
    let told = Key::Rule { rule: 1, code: 0 };
    let quiet = Key::Rule { rule: 1, code: 417 };
    let changes = [
        began(&told, "oven temperature is above 80"),
        Change::Announce(told.clone()),
        began(&quiet, "over before anybody could be told"),
        ended(&quiet, 5),
        ended(&told, 9),
    ];
    store::apply(&mut db, &changes).await.unwrap();

    let notices = store::notices(&db, "plant-1", 10).await.unwrap();
    let said: Vec<_> = notices
        .iter()
        .map(|(_, n)| (n["state"].as_str().unwrap(), n["message"].as_str().unwrap()))
        .collect();
    let message = "oven temperature is above 80";
    assert_eq!(said, [("began", message), ("ended", message)]);
    for (_, n) in &notices {
        let n: contracts::alarm_notice::AlarmNotice = serde_json::from_value(n.clone()).unwrap();
        assert_eq!(n.site, "plant-1");
    }
    let (last, notice) = &notices[1];
    assert_eq!(notice["value"], json!(90.5));
    assert_eq!(notice.get("unit"), None, "{notice}");
    let time = notice["ended_at"].as_str().unwrap();
    assert_eq!(DateTime::parse_from_rfc3339(time).unwrap(), at(9));

    // The first is with the broker and the second is not.
    store::published(&db, last - 1).await.unwrap();
    assert_eq!(store::notices(&db, "plant-1", 10).await.unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "needs a database"]
async fn a_start_goes_on_from_what_is_stored() {
    let mut db = database("alarms_start").await;
    let (open, over) = (Key::Device(3), Key::Service("edge".into()));
    let waiting = Key::Rule { rule: 7, code: -4 };
    let pending = Pending {
        since: at(1),
        known: at(2),
        value: Some(Value::Bool(true)),
    };
    let handled = |s| Change::Handled {
        tag: "a/state/b".into(),
        ts: at(s),
        seq: s,
    };
    let changes = [
        began(&open, "Press is not connected"),
        Change::Announce(open.clone()),
        began(&over, "edge is not running"),
        ended(&over, 4),
        // Again, later: a new alarm and not the old one.
        began(&over, "edge is not running"),
        Change::Pending {
            key: waiting.clone(),
            pending: pending.clone(),
        },
        Change::Pending {
            key: Key::Device(4),
            pending: pending.clone(),
        },
        Change::NotPending(Key::Device(4)),
        handled(1),
        handled(2),
    ];
    store::apply(&mut db, &changes).await.unwrap();

    let mut stored = store::stored(&db).await.unwrap();
    stored.open.sort();
    assert_eq!(stored.open, [(open, true), (over, false)]);
    assert_eq!(stored.pending, [(waiting, pending)]);
    assert_eq!(stored.handled, [("a/state/b".to_string(), at(2), 2)]);

    // Only what is over is forgotten, and only after a year.
    let year = at(4) + store::KEPT;
    assert_eq!(store::forget(&db, year).await.unwrap(), 0);
    let later = year + Duration::seconds(1);
    assert_eq!(store::forget(&db, later).await.unwrap(), 1);
}
