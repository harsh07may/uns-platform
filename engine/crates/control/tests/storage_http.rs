//! How long readings are kept, and the hours that outlive them.

mod support;

use control::storage::{FEWEST_DAYS, MOST_DAYS};
use serde_json::{json, Value};
use support::{app, call, own_database, remove_database, Isolated, BOOTSTRAP};

const TOPIC: &str = "plant/press/pressure";

async fn ask(app: &axum::Router, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
    let auth = format!("Bearer {BOOTSTRAP}");
    let body = body.map(|b| b.to_string());
    let auth = Some(("authorization", auth.as_str()));
    let r = call(app, method, uri, auth, body.as_deref()).await;
    let json = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    (r.status.as_u16(), json)
}

/// A reading every ten minutes for `days` days, in bar for the last of them.
async fn readings(t: &Isolated, days: i32) {
    t.db.execute(
        "INSERT INTO topics (topic, kind) VALUES ($1, 'uns')",
        &[&TOPIC],
    )
    .await
    .unwrap();
    t.db.execute(
        "INSERT INTO samples (time, topic_id, num, quality, seq, unit)
         SELECT t, 1, extract(minute FROM t), 0, 1,
                CASE WHEN t > now() - INTERVAL '1 day' THEN 'bar' END
           FROM generate_series(now() - make_interval(days => $1), now(),
                                INTERVAL '10 minutes') t",
        &[&days],
    )
    .await
    .unwrap();
}

/// Deletes what is too old, as the database's own job does in its time.
async fn delete_old(t: &Isolated) {
    let job: i32 =
        t.db.query_one(
            "SELECT job_id FROM timescaledb_information.jobs WHERE proc_name = 'policy_retention'",
            &[],
        )
        .await
        .expect("there is a deletion job")
        .get(0);
    t.db.batch_execute(&format!("CALL run_job({job})"))
        .await
        .unwrap();
}

/// The hours are made from the last days of readings, so a shorter limit than
/// those would empty them.
const _: () = assert!(FEWEST_DAYS > historian::schema::SUMMARIES_FOLLOW_DAYS);

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_limit_is_asked_about_before_it_deletes_and_then_deletes() {
    let name = "ctl_storage_limit";
    let t = own_database(name).await;
    let app = app(&t);
    readings(&t, 40).await;

    let (status, now) = ask(&app, "GET", "/v1/storage", None).await;
    assert_eq!((status, &now["keep_days"]), (200, &json!(90)));
    assert!(now["bytes"].as_i64().unwrap() > 0, "{now}");
    let oldest = now["oldest"].as_str().unwrap().to_string();

    let shorter = || Some(json!({ "keep_days": 30 }));
    let (status, refused) = ask(&app, "PUT", "/v1/storage", shorter()).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["deletes"]["from"], json!(oldest));
    assert!(refused["deletes"]["to"].as_str().unwrap() > oldest.as_str());
    let (_, still) = ask(&app, "GET", "/v1/storage", None).await;
    assert_eq!(still["keep_days"], 90, "asking changes nothing");
    assert_eq!(still["oldest"], json!(oldest));

    let (status, set) = ask(&app, "PUT", "/v1/storage?confirm=true", shorter()).await;
    assert_eq!((status, &set["keep_days"]), (200, &json!(30)));
    delete_old(&t).await;
    let days: i64 =
        t.db.query_one(
            "SELECT count(DISTINCT time::date) FROM samples WHERE time < now() - INTERVAL '32 days'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(days, 0, "older readings are gone");

    // Nothing is older now, so the same again deletes nothing and needs no yes.
    let (status, _) = ask(&app, "PUT", "/v1/storage", shorter()).await;
    assert_eq!(status, 200);

    let (status, set) = ask(
        &app,
        "PUT",
        "/v1/storage",
        Some(json!({ "keep_days": null })),
    )
    .await;
    assert_eq!((status, &set["keep_days"]), (200, &Value::Null));
    let jobs: i64 =
        t.db.query_one(
            "SELECT count(*) FROM timescaledb_information.jobs WHERE proc_name = 'policy_retention'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(jobs, 0, "for good is without a deletion job");

    let trail =
        t.db.query(
            "SELECT outcome, detail, document FROM control_audit
              WHERE action = 'storage_update' ORDER BY id",
            &[],
        )
        .await
        .unwrap();
    let said: Vec<&str> = trail.iter().map(|r| r.get("detail")).collect();
    assert_eq!(
        said,
        [
            "readings are kept for 30 days",
            "readings are kept for 30 days",
            "readings are kept for good"
        ]
    );
    drop((app, t));
    remove_database(name).await;
}

/// "Keep for good" is asked for with `null`. A body without the field is
/// somebody's mistake, and a limit under a week would empty the summaries.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_limit_that_makes_no_sense_changes_nothing() {
    let name = "ctl_storage_refused";
    let t = own_database(name).await;
    let app = app(&t);
    for bad in [
        json!({}),
        json!({ "keep_days": "30" }),
        json!({ "keep_days": 0 }),
        json!({ "keep_days": -1 }),
        json!({ "keep_days": FEWEST_DAYS - 1 }),
        json!({ "keep_days": MOST_DAYS + 1 }),
    ] {
        let uri = "/v1/storage?confirm=true";
        let (status, said) = ask(&app, "PUT", uri, Some(bad.clone())).await;
        assert_eq!(status, 400, "{bad}: {said}");
    }
    let (_, now) = ask(&app, "GET", "/v1/storage", None).await;
    assert_eq!(now["keep_days"], 90);
    assert_eq!(now["oldest"], Value::Null, "nothing is stored yet");
    for good in [FEWEST_DAYS, MOST_DAYS] {
        let (status, _) = ask(
            &app,
            "PUT",
            "/v1/storage",
            Some(json!({ "keep_days": good })),
        )
        .await;
        assert_eq!(status, 200, "{good}");
    }
    drop((app, t));
    remove_database(name).await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn history_says_the_unit_and_the_hours_outlive_it() {
    let name = "ctl_storage_hours";
    let t = own_database(name).await;
    let app = app(&t);
    readings(&t, 20).await;
    t.db.batch_execute(
        "CALL refresh_continuous_aggregate('samples_hourly', NULL, now() - INTERVAL '1 hour')",
    )
    .await
    .unwrap();

    let (_, h) = ask(&app, "GET", &format!("/v1/history?topic={TOPIC}"), None).await;
    let points = h["points"].as_array().unwrap();
    assert!(!points.is_empty());
    assert!(points.iter().all(|p| p["unit"] == "bar"), "{h}");

    let hourly = format!("/v1/history/hourly?topic={TOPIC}");
    let (status, week) = ask(&app, "GET", &hourly, None).await;
    let hours = week["hours"].as_array().unwrap();
    assert_eq!(status, 200, "{week}");
    // The day the unit started has an hour with a row for each.
    assert!((166..=170).contains(&hours.len()), "{} hours", hours.len());
    assert_eq!(week["truncated"], false);
    assert_eq!(hours[0]["unit"], Value::Null, "stored before units were");
    assert_eq!(hours[hours.len() - 1]["unit"], "bar");
    let one = &hours[10];
    assert_eq!(one["readings"], 6);
    let [min, max] = ["min", "max"].map(|k| one[k].as_f64().unwrap());
    assert_eq!(max - min, 50.0);
    assert!((one["average"].as_f64().unwrap() - (min + 25.0)).abs() < 1e-9);
    assert_eq!(
        (one["first"].as_f64(), one["last"].as_f64()),
        (Some(min), Some(max))
    );

    let (_, two) = ask(&app, "GET", &format!("{hourly}&limit=2"), None).await;
    assert_eq!(two["truncated"], true);
    assert_eq!(two["hours"][1], hours[hours.len() - 1], "the newest ones");

    t.db.batch_execute("SELECT drop_chunks('samples', INTERVAL '7 days')")
        .await
        .unwrap();
    let from = (chrono::Utc::now() - chrono::Duration::days(19)).format("%Y-%m-%dT%H:%M:%SZ");
    let (_, long) = ask(&app, "GET", &format!("{hourly}&from={from}"), None).await;
    let left = long["hours"].as_array().unwrap().len();
    assert!(left > 450, "{left} hours of 19 days");
    drop((app, t));
    remove_database(name).await;
}
