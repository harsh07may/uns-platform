//! How long readings are kept, and what there is.
//!
//! The database's own deletion job is the setting: there is no second copy of
//! it that could say something else than what happens.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use modelling::model::ModelError;
use modelling::schema::{self, Action, Audit, Outcome};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_postgres::Client;

use crate::http::AppState;
use crate::identity::http::{body, error, unavailable};
use crate::identity::Principal;

/// The fewest days readings may be kept. The hourly summaries are made from
/// the last days of readings, and have to be done with them.
pub const FEWEST_DAYS: i32 = 7;
/// Ten years. For longer there is keeping them for good.
pub const MOST_DAYS: i32 = 3650;

#[derive(Debug, PartialEq, Serialize)]
pub struct Storage {
    /// `null` keeps them for good.
    pub keep_days: Option<i32>,
    /// The start of the oldest day there is.
    pub oldest: Option<DateTime<Utc>>,
    pub bytes: i64,
}

pub async fn read(db: &Client) -> Result<Storage, tokio_postgres::Error> {
    let row = db
        .query_one(
            "SELECT (SELECT (extract(epoch FROM (config->>'drop_after')::interval) / 86400)::int
                       FROM timescaledb_information.jobs
                      WHERE proc_name = 'policy_retention' AND hypertable_name = 'samples'
                    ) AS keep_days,
                    (SELECT min(range_start) FROM timescaledb_information.chunks
                      WHERE hypertable_name = 'samples') AS oldest,
                    coalesce(hypertable_size('samples'), 0) AS bytes",
            &[],
        )
        .await?;
    Ok(Storage {
        keep_days: row.get("keep_days"),
        oldest: row.get("oldest"),
        bytes: row.get("bytes"),
    })
}

/// What keeping readings for `days` deletes: from when, and up to when.
///
/// Whole days, as the deletion job does it.
async fn deletes(
    db: &Client,
    days: i32,
) -> Result<Option<(DateTime<Utc>, DateTime<Utc>)>, tokio_postgres::Error> {
    let row = db
        .query_one(
            "SELECT min(range_start), max(range_end) FROM timescaledb_information.chunks
              WHERE hypertable_name = 'samples' AND range_end <= now() - make_interval(days => $1)",
            &[&days],
        )
        .await?;
    Ok(row
        .get::<_, Option<DateTime<Utc>>>(0)
        .zip(row.get::<_, Option<DateTime<Utc>>>(1)))
}

/// Sets how long readings are kept, in one transaction with its audit entry.
/// A new job runs at once, so what is too old goes within moments.
pub(crate) async fn keep(db: &Client, days: Option<i32>, by: &Audit<'_>) -> Result<(), ModelError> {
    schema::transact(db, || async {
        db.execute(
            "SELECT remove_retention_policy('samples', if_exists => true)",
            &[],
        )
        .await?;
        if let Some(days) = days {
            db.execute(
                "SELECT add_retention_policy('samples', make_interval(days => $1))",
                &[&days],
            )
            .await?;
        }
        let detail = match days {
            Some(days) => format!("readings are kept for {days} days"),
            None => "readings are kept for good".to_string(),
        };
        schema::record(
            db,
            Action::StorageUpdate,
            "readings",
            Outcome::Accepted,
            Some(&detail),
            Some(by),
        )
        .await
    })
    .await
}

pub async fn get(State(s): State<Arc<AppState>>) -> Response {
    match read(&s.db).await {
        Ok(storage) => Json(storage).into_response(),
        Err(e) => unavailable(e),
    }
}

#[derive(Deserialize)]
struct Change {
    /// Has to be there. Left out, it is a mistake, and not "for good".
    #[serde(deserialize_with = "Option::deserialize")]
    keep_days: Option<i32>,
}

#[derive(Deserialize)]
pub struct Confirm {
    #[serde(default)]
    confirm: bool,
}

pub async fn put(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Query(q): Query<Confirm>,
    bytes: Bytes,
) -> Response {
    let Change { keep_days } = try_or!(body(&headers, &bytes));
    if let Some(days) = keep_days {
        if !(FEWEST_DAYS..=MOST_DAYS).contains(&days) {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("readings are kept for {FEWEST_DAYS} to {MOST_DAYS} days, or for good"),
            );
        }
        let gone = try_or!(deletes(&s.db, days).await.map_err(unavailable));
        if let (Some((from, to)), false) = (gone, q.confirm) {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "this deletes readings that are stored now",
                    "deletes": { "from": from, "to": to },
                    "confirm": "send this again with ?confirm=true to do it anyway",
                })),
            )
                .into_response();
        }
    }
    let document = json!({ "keep_days": keep_days });
    let by = Audit {
        actor: p.actor(),
        document: Some(&document),
    };
    if let Err(e) = s.transactions.keep_readings(keep_days, &by).await {
        return unavailable(e);
    }
    get(State(s)).await
}
