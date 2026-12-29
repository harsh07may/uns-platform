//! What a start does to a database that is already in use.
//!
//! Each test has a database of its own on the test server, made from
//! `init.sql`: these change tables and delete history.

use chrono::{DateTime, Duration, Utc};
use historian::decode::decode;
use historian::schema::{ensure_summaries, ensure_units, SUMMARIES};
use historian::store::{flush, TopicCache};
use tokio_postgres::{Client, Config, NoTls};

async fn connect(database: Option<&str>) -> Client {
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://uns:uns@localhost:5432/uns".to_string());
    let mut config: Config = url.parse().expect("the database address");
    if let Some(name) = database {
        config.dbname(name);
    }
    let (client, connection) = config
        .connect(NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// The database as an install from before this version has it.
async fn installed(name: &str) -> Client {
    let admin = connect(None).await;
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        admin.batch_execute(&sql).await.expect("a database");
    }
    let client = connect(Some(name)).await;
    client
        .batch_execute(include_str!("../../../../deploy/timescale/init.sql"))
        .await
        .expect("init.sql");
    client
}

async fn remove(name: &str, client: Client) {
    drop(client);
    connect(None)
        .await
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .await
        .expect("remove the test database");
}

/// One reading every ten minutes from `from` days ago to `to` days ago.
async fn readings(client: &Client, from: i32, to: i32) {
    client
        .execute(
            "INSERT INTO topics (topic, kind) VALUES ('plant/press/speed', 'uns')
             ON CONFLICT DO NOTHING",
            &[],
        )
        .await
        .expect("topic");
    client
        .execute(
            "INSERT INTO samples (time, topic_id, num, quality, seq)
             SELECT t, 1, extract(minute FROM t), 0, 1
               FROM generate_series(now() - make_interval(days => $1),
                                    now() - make_interval(days => $2),
                                    INTERVAL '10 minutes') t",
            &[&from, &to],
        )
        .await
        .expect("readings");
}

async fn number(client: &Client, sql: &str) -> i64 {
    client.query_one(sql, &[]).await.expect(sql).get(0)
}

fn message(value: f64, unit: &str, ts: DateTime<Utc>) -> Vec<u8> {
    format!(
        r#"{{"value":{value},"quality":"good","ts":"{}","source":"raw/edge/press/speed","model":"r1","unit":"{unit}"}}"#,
        ts.to_rfc3339()
    )
    .into_bytes()
}

#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn an_install_with_history_gets_units_and_keeps_what_it_had() {
    let name = "hist_units";
    let mut client = installed(name).await;
    readings(&client, 20, 10).await;
    let before = number(&client, "SELECT count(*) FROM samples").await;
    client
        .batch_execute("SELECT compress_chunk(c) FROM show_chunks('samples') c")
        .await
        .expect("compress, as a week-old day is");

    ensure_units(&client).await.expect("upgrade");
    ensure_units(&client).await.expect("the next start");

    // A late reading into a day that is already compressed, and a new one.
    let topic = "plant/press/speed";
    let mut rows = decode(topic, &message(5.0, "bar", Utc::now() - Duration::days(15))).unwrap();
    rows.extend(decode(topic, &message(41.0, "°F", Utc::now())).unwrap());
    flush(&mut client, &mut TopicCache::new(), &rows)
        .await
        .expect("store");

    let units: Vec<Option<String>> = client
        .query(
            "SELECT unit FROM samples WHERE unit IS NOT NULL ORDER BY time",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(units, [Some("bar".into()), Some("°F".into())]);
    assert_eq!(
        number(&client, "SELECT count(*) FROM samples WHERE unit IS NULL").await,
        before,
        "what was stored without a unit is still there, and is not given one"
    );
    remove(name, client).await;
}

/// The reason for the summaries, and the one way to lose them: a refresh that
/// reaches back over days whose readings are gone.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn summaries_outlive_the_readings_they_were_made_from() {
    let name = "hist_summaries";
    let client = installed(name).await;
    readings(&client, 40, 0).await;
    // One a device could not vouch for, in every hour: it is not to count.
    client
        .batch_execute(
            "INSERT INTO samples (time, topic_id, num, quality, seq)
             SELECT time, 1, 5000, 2, 3 FROM samples WHERE num < 10",
        )
        .await
        .expect("bad readings");
    ensure_units(&client).await.expect("units");
    ensure_summaries(&client).await.expect("summaries");

    let hour = client
        .query_one(
            "SELECT readings, min, max, average, first, last FROM samples_hourly
              WHERE hour < now() - INTERVAL '2 days' ORDER BY hour DESC LIMIT 1",
            &[],
        )
        .await
        .expect("an hour");
    let figures: Vec<f64> = (1..6).map(|i| hour.get(i)).collect();
    let (min, max) = (figures[0], figures[1]);
    assert_eq!(hour.get::<_, i64>(0), 6);
    assert_eq!(max - min, 50.0, "six readings, ten minutes apart");
    assert!((figures[2] - (min + 25.0)).abs() < 1e-9);
    assert_eq!((figures[3], figures[4]), (min, max));

    let before = number(&client, "SELECT count(*) FROM samples_hourly").await;
    assert!(
        before > 950,
        "all 40 days are summarised, not only {before} hours"
    );

    // The shortest time readings may be kept.
    client
        .batch_execute("SELECT drop_chunks('samples', INTERVAL '7 days')")
        .await
        .expect("delete");
    // A late reading, so that the job has something to do.
    client
        .batch_execute(
            "INSERT INTO samples (time, topic_id, num, quality, seq)
             VALUES (now() - INTERVAL '5 days', 1, 999, 0, 2)",
        )
        .await
        .expect("late reading");
    let job = number(
        &client,
        "SELECT job_id::bigint FROM timescaledb_information.jobs
          WHERE proc_name = 'policy_refresh_continuous_aggregate'",
    )
    .await;
    client
        .batch_execute(&format!("CALL run_job({job})"))
        .await
        .expect("refresh");
    ensure_summaries(&client).await.expect("the next start");

    assert_eq!(
        number(&client, "SELECT count(*) FROM samples_hourly").await,
        before,
        "the hours whose readings are gone are still summarised"
    );
    assert_eq!(
        number(
            &client,
            "SELECT count(*) FROM samples_hourly WHERE max = 999"
        )
        .await,
        1,
        "the late reading counts"
    );
    remove(name, client).await;
}

/// Cut short after the view was made and before it was filled.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_first_run_that_was_cut_short_is_done_again() {
    let name = "hist_cut_short";
    let client = installed(name).await;
    readings(&client, 20, 10).await;
    ensure_units(&client).await.expect("units");
    client.batch_execute(SUMMARIES).await.expect("the view");

    ensure_summaries(&client).await.expect("the next start");

    // Only what is stored in it, and not what it would work out when asked.
    client
        .batch_execute(
            "ALTER MATERIALIZED VIEW samples_hourly SET (timescaledb.materialized_only = true)",
        )
        .await
        .expect("stored rows only");
    let hours = number(&client, "SELECT count(*) FROM samples_hourly").await;
    assert!(hours >= 240, "ten days are {hours} hours");
    remove(name, client).await;
}
