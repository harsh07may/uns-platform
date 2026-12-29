//! One topic, prepared for a chart: at most a few hundred points however long
//! the window is, with nothing that happened in it averaged out of sight.

use crate::api::Quality;
use crate::http::{bad_request, db_error, resolve_window, AppState, HistoryQuery, DEFAULT_WINDOW};
use crate::store::value_from_columns;
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_postgres::{Client, Error};

/// The widths a point may stand for, in seconds.
const STEPS: [i64; 11] = [1, 5, 10, 30, 60, 300, 900, 3_600, 21_600, 86_400, 604_800];

/// About as many points as a chart has room for.
const MOST_STEPS: i64 = 400;

/// From here on the hourly summaries answer. They outlive the readings.
const HOUR: i64 = 3_600;

/// The most changes of state one chart may hold, the newest ones.
const MOST_SPANS: i64 = 1_000;

/// The most readings looked through for them, again the newest: nothing sums
/// up a state by the hour, and months of a reading a second are millions.
const MOST_READ: i64 = 300_000;

/// The narrowest step that keeps a window within [`MOST_STEPS`].
pub fn step_for(window: Duration) -> i64 {
    let seconds = window.num_seconds();
    STEPS
        .into_iter()
        .find(|step| seconds <= step * MOST_STEPS)
        .unwrap_or(STEPS[STEPS.len() - 1])
}

// The topic is looked up first and not joined: joined, the summaries of its
// newest hours are made for every topic there is and then thrown away.

/// What a numeric topic did in one step. Without a good reading in it there is
/// a count of nothing and no value, so that a chart can leave the gap.
#[derive(Debug, serde::Serialize)]
pub struct Average {
    pub ts: DateTime<Utc>,
    pub unit: Option<String>,
    pub readings: i64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub average: Option<f64>,
}

/// How long a topic that is not a number stayed as it was.
#[derive(Debug, serde::Serialize)]
pub struct Span {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub value: Value,
    pub quality: Quality,
}

pub async fn chart(State(s): State<Arc<AppState>>, Query(q): Query<HistoryQuery>) -> Response {
    let (from, to, _) =
        try_or!(resolve_window(&q, Utc::now(), DEFAULT_WINDOW).map_err(bad_request));
    let step = step_for(to - from);
    let answer = async {
        let averages = averages(&s.db, &q.topic, from, to, step).await?;
        // A number has no states to look for.
        let number = averages.iter().any(|a| a.readings > 0);
        let (spans, truncated) = if number {
            (Vec::new(), false)
        } else {
            spans(&s.db, &q.topic, from, to).await?
        };
        Ok::<_, Error>((averages, spans, truncated))
    };
    match answer.await {
        Ok((averages, spans, truncated)) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "topic": q.topic,
                "from": from.to_rfc3339(),
                "to": to.to_rfc3339(),
                "step_s": step,
                "averages": averages,
                "truncated": truncated,
                "spans": spans,
            })),
        )
            .into_response(),
        Err(e) => db_error(e),
    }
}

async fn averages(
    db: &Client,
    topic: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    step: i64,
) -> Result<Vec<Average>, Error> {
    // A step with a good reading and a bad one is two rows when the bad one
    // has no unit. The good one comes first, and only it is kept.
    let readings = "
        SELECT time_bucket(make_interval(secs => $4::bigint), s.time) AS ts, s.unit,
               count(s.num) FILTER (WHERE s.quality = 0) AS readings,
               min(s.num) FILTER (WHERE s.quality = 0) AS min,
               max(s.num) FILTER (WHERE s.quality = 0) AS max,
               avg(s.num) FILTER (WHERE s.quality = 0) AS average
          FROM samples s
         WHERE s.topic_id = (SELECT id FROM topics WHERE topic = $1) AND s.time >= $2 AND s.time <= $3 AND s.txt IS NULL
         GROUP BY 1, 2 ORDER BY 1, 3 DESC";
    // An average of averages has to count the readings behind each.
    let hours = "
        SELECT time_bucket(make_interval(secs => $4::bigint), h.hour) AS ts, h.unit,
               sum(h.readings)::bigint AS readings, min(h.min) AS min, max(h.max) AS max,
               sum(h.average * h.readings) / sum(h.readings)::float8 AS average
          FROM samples_hourly h
         WHERE h.topic_id = (SELECT id FROM topics WHERE topic = $1) AND h.hour >= $2 AND h.hour <= $3
         GROUP BY 1, 2 ORDER BY 1, 3 DESC";
    let sql = if step < HOUR { readings } else { hours };
    let rows = db.query(sql, &[&topic, &from, &to, &step]).await?;
    let mut out: Vec<Average> = Vec::with_capacity(rows.len());
    for r in &rows {
        let one = Average {
            ts: r.get("ts"),
            unit: r.get("unit"),
            readings: r.get("readings"),
            min: r.get("min"),
            max: r.get("max"),
            average: r.get("average"),
        };
        if one.readings > 0 || out.last().is_none_or(|before| before.ts != one.ts) {
            out.push(one);
        }
    }
    Ok(out)
}

async fn spans(
    db: &Client,
    topic: &str,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<(Vec<Span>, bool), Error> {
    let rows = db
        .query(
            "SELECT * FROM (
                 SELECT min(time) AS from, max(time) AS to, txt, quality,
                        sum(count(*)) OVER ()::bigint AS read FROM (
                     SELECT time, seq, txt, quality,
                            count(*) FILTER (WHERE changed) OVER (ORDER BY time, seq) AS run
                       FROM (SELECT s.time, s.seq, s.txt, s.quality,
                                    (s.txt, s.quality) IS DISTINCT FROM
                                    (lag(s.txt) OVER w, lag(s.quality) OVER w) AS changed
                               FROM (SELECT s.time, s.seq, s.txt, s.quality
                                       FROM samples s
                                      WHERE s.topic_id = (SELECT id FROM topics WHERE topic = $1) AND s.time >= $2 AND s.time <= $3
                                        AND s.num IS NULL
                                      ORDER BY s.time DESC, s.seq DESC LIMIT $5) s
                             WINDOW w AS (ORDER BY s.time, s.seq)) one
                 ) numbered GROUP BY run, txt, quality ORDER BY 1 DESC LIMIT $4
             ) newest ORDER BY 1",
            &[&topic, &from, &to, &MOST_SPANS, &MOST_READ],
        )
        .await?;
    let read: i64 = rows.first().map_or(0, |r| r.get("read"));
    let truncated = read == MOST_READ || rows.len() as i64 == MOST_SPANS;
    let spans = rows
        .iter()
        .map(|r| Span {
            from: r.get("from"),
            to: r.get("to"),
            value: value_from_columns(None, None, r.get("txt")),
            quality: Quality::from_code(r.get("quality")),
        })
        .collect();
    Ok((spans, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_as_narrow_as_the_chart_has_room_for() {
        assert_eq!(step_for(Duration::zero()), 1);
        assert_eq!(step_for(Duration::minutes(5)), 1);
        assert_eq!(step_for(Duration::seconds(400)), 1);
        assert_eq!(step_for(Duration::seconds(401)), 5);
        assert_eq!(step_for(Duration::hours(1)), 10);
        assert_eq!(step_for(Duration::hours(24)), 300);
        assert_eq!(step_for(Duration::days(7)), HOUR);
        assert_eq!(step_for(Duration::days(365)), 86_400);
        assert_eq!(step_for(Duration::days(36_500)), 604_800);
    }
}
