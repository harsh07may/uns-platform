//! What the console's charts are drawn from.

mod support;

use serde_json::{json, Value};
use support::{app, call, own_database, remove_database, BOOTSTRAP};

async fn chart(app: &axum::Router, topic: &str, window: &str) -> Value {
    let auth = format!("Bearer {BOOTSTRAP}");
    let uri = format!("/v1/history/chart?topic={topic}&{window}");
    let r = call(
        app,
        "GET",
        &uri,
        Some(("authorization", auth.as_str())),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_chart_hides_nothing_that_happened_in_its_window() {
    let name = "ctl_chart";
    let t = own_database(name).await;
    let app = app(&t);
    // The days below are fixed ones, and would be deleted for their age.
    t.db.batch_execute("SELECT remove_retention_policy('samples')")
        .await
        .unwrap();
    // Six hours of a reading a second at 20, with one second at 90 and a bad
    // minute. A door that opened once for a second. A month of old hours.
    t.db.batch_execute(
        "INSERT INTO topics (topic, kind) VALUES ('p/temp', 'uns'), ('p/door', 'uns'), ('p/old', 'uns'), ('p/long', 'uns');
         INSERT INTO samples (time, topic_id, txt, quality, seq)
         SELECT '2026-02-01T00:00:00Z'::timestamptz + n * INTERVAL '1 second', 4, 'on', 0, 1
           FROM generate_series(1, 300100) n;
         INSERT INTO samples (time, topic_id, num, quality, seq, unit)
         SELECT t, 1, CASE WHEN bad THEN NULL WHEN t = '2026-03-01T02:00:30Z' THEN 90 ELSE 20 END,
                CASE WHEN bad THEN 2 ELSE 0 END, 1, CASE WHEN bad THEN NULL ELSE '°C' END
           FROM (SELECT t, t >= '2026-03-01T03:00:00Z' AND t < '2026-03-01T03:01:30Z' AS bad
                   FROM generate_series('2026-03-01T00:00:00Z'::timestamptz,
                                        '2026-03-01T05:59:59Z', INTERVAL '1 second') t) r;
         INSERT INTO samples (time, topic_id, txt, quality, seq)
         SELECT t, 2, (t = '2026-03-01T04:00:00Z')::text, 0, 1
           FROM generate_series('2026-03-01T00:00:00Z'::timestamptz,
                                '2026-03-01T05:59:59Z', INTERVAL '1 second') t;
         INSERT INTO samples (time, topic_id, num, quality, seq)
         SELECT '2026-01-01T00:00:00Z'::timestamptz + h * INTERVAL '1 hour' + n * INTERVAL '1 minute',
                3, CASE WHEN h % 6 = 0 THEN 10 ELSE 40 END, 0, 1
           FROM generate_series(0, 719) h, generate_series(0, 9) n WHERE h % 6 IN (0, 1) AND (h % 6 = 0 OR n < 5);",
    )
    .await
    .unwrap();
    t.db.batch_execute("CALL refresh_continuous_aggregate('samples_hourly', NULL, NULL)")
        .await
        .unwrap();

    let day = "from=2026-03-01T00:00:00Z&to=2026-03-01T06:00:00Z";
    let temp = chart(&app, "p/temp", day).await;
    assert_eq!(temp["step_s"], 60);
    let points = temp["averages"].as_array().unwrap();
    assert_eq!(points.len(), 360, "one for each minute, the bad ones too");
    let spike = &points[120];
    assert_eq!(spike["ts"], "2026-03-01T02:00:00Z");
    assert_eq!((&spike["min"], &spike["max"]), (&json!(20.0), &json!(90.0)));
    assert_eq!(spike["readings"], 60);
    assert_eq!(points[180]["average"], Value::Null, "a gap, not a value");
    assert_eq!(points[180]["readings"], 0);
    let half = &points[181];
    assert_eq!(
        (&half["average"], &half["readings"]),
        (&json!(20.0), &json!(30))
    );
    assert_eq!(half["unit"], "°C");
    assert_eq!(temp["spans"], json!([]), "a number has no states");

    let door = chart(&app, "p/door", day).await;
    assert_eq!(door["averages"], json!([]));
    assert_eq!(door["truncated"], false);
    let spans = door["spans"].as_array().unwrap();
    let said: Vec<_> = spans
        .iter()
        .map(|s| (&s["value"], &s["from"], &s["to"]))
        .collect();
    let [shut, open] = [json!(false), json!(true)];
    let at = |time: &str| json!(format!("2026-03-01T{time}Z"));
    assert_eq!(
        said,
        [
            (&shut, &at("00:00:00"), &at("03:59:59")),
            (&open, &at("04:00:00"), &at("04:00:00")),
            (&shut, &at("04:00:01"), &at("05:59:59")),
        ]
    );

    // Days of one state are one span, of as much as is looked through.
    let long = "from=2026-02-01T00:00:00Z&to=2026-02-05T00:00:00Z";
    let long = chart(&app, "p/long", long).await;
    assert_eq!(long["truncated"], true);
    assert_eq!(long["spans"].as_array().unwrap().len(), 1);
    assert_eq!(long["spans"][0]["from"], "2026-02-01T00:01:41Z");

    // Ten readings of 10 and five of 40 in every six hours.
    let month = "from=2026-01-01T00:00:00Z&to=2026-01-30T23:00:00Z";
    let read = |v: Value| {
        assert_eq!(v["step_s"], 21_600);
        assert_eq!(v["averages"].as_array().unwrap().len(), 120);
        assert_eq!(v["averages"][7]["average"], 20.0);
        assert_eq!(v["averages"][7]["readings"], 15);
    };
    read(chart(&app, "p/old", month).await);
    t.db.batch_execute("DELETE FROM samples WHERE topic_id = 3")
        .await
        .unwrap();
    read(chart(&app, "p/old", month).await);

    drop((app, t));
    remove_database(name).await;
}
