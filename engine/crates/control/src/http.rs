//! The routes.
//!
//! Thin on purpose: each handler gathers, calls a pure function in `overview`
//! or `store`, and serialises. The decisions are in those modules, where they
//! can be tested without a socket.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;
use tokio_postgres::Client;

use crate::cache::Cache;
use crate::engine::{self, Loaded};
use crate::gateways;
use crate::health::{probed, Link, Readiness, DATABASE_PROBE};
use crate::metrics::{self, Figures, Id};
use crate::overview::{assemble, Inputs};
use crate::publish::Publisher;
use crate::store;
use crate::write;

pub struct AppState {
    /// For single statements only; see `transactions`.
    pub db: Arc<Client>,
    pub transactions: crate::transactions::Transactions,
    pub cache: Arc<RwLock<Cache>>,
    pub token: String,
    pub site: String,
    pub horizon: Duration,
    /// The one thing this service writes to the broker: a desired gateway
    /// configuration. Behind a trait so the decisions around it can be tested
    /// without one.
    pub publisher: Arc<dyn Publisher>,
    /// The UNS topic prefixes the broker's ACL lets the engine publish to.
    /// Reachability warns about a model rooted outside them; empty means the
    /// question cannot be answered and the check is not made.
    pub writable_roots: Vec<String>,
    /// Whose name goes in the audit trail. One shared token, so one label
    /// until a UI has sessions; the column takes a user id unchanged.
    /// `Secure` on the session cookie: set when the console is served over TLS.
    pub secure_cookies: bool,
    /// Failed sign-ins per email.
    pub throttle: std::sync::Mutex<crate::identity::throttle::Throttle>,
    /// What this service reports about itself on `/metrics`.
    pub figures: Arc<Figures>,
    /// Whether the broker connection is up, as the event loop last saw it.
    pub link: Arc<Link>,
    /// Browses this service has published and is still waiting to hear back
    /// about.
    ///
    /// Discovery is the one request/response exchange in this stack: every
    /// other write publishes and then reads what the broker retains back. A
    /// browse cannot work that way -- its answer is not state, it is an
    /// answer to one question -- so the correlation id has to be matched up
    /// here, between the handler that asked and the event loop that hears
    /// the reply.
    pub pending: Arc<crate::discover::Pending>,
    /// Seals the device passwords people type. `None` when the install has no
    /// key, and then a password is refused rather than stored in the clear.
    pub sealer: Option<crate::seal::Sealer>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        // Both unauthenticated, as everywhere else in this stack: a probe
        // runs before anything has a token, and a scrape is a sidecar. What
        // they reveal is this service's own state -- counts and whether its
        // dependencies answer -- not a plant's configuration or its data.
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics_scrape))
        .route("/v1/overview", get(overview))
        .route("/v1/history", get(history))
        // The model lifecycle. `models:validate` is a literal path, not a
        // capture: axum captures with braces, so the colon is just a
        // character, and this reads as the sub-resource it is.
        // Identity. Setup and sign-in are the only /v1 routes that take no
        // credential: they are how one is obtained.
        .route(
            "/v1/setup",
            get(crate::identity::http::get_setup).post(crate::identity::http::post_setup),
        )
        .route(
            "/v1/session",
            post(crate::identity::http::post_session).delete(crate::identity::http::delete_session),
        )
        .route("/v1/me", get(crate::identity::http::get_me))
        .route(
            "/v1/users",
            get(crate::identity::admin::list_users).post(crate::identity::admin::create_user),
        )
        .route("/v1/users/{id}", patch(crate::identity::admin::update_user))
        .route(
            "/v1/users/{id}/password",
            post(crate::identity::admin::set_password),
        )
        .route(
            "/v1/tokens",
            get(crate::identity::admin::list_tokens).post(crate::identity::admin::create_token),
        )
        .route(
            "/v1/tokens/{id}",
            delete(crate::identity::admin::revoke_token),
        )
        .route("/v1/audit", get(crate::identity::admin::list_audit))
        .route("/v1/lines", get(write::lines))
        .route("/v1/models", post(write::post_model))
        .route("/v1/models:validate", post(write::validate_model))
        .route(
            "/v1/models/{revision}",
            get(write::get_model).delete(write::delete_model),
        )
        .route(
            "/v1/models/{revision}/activate",
            post(write::activate_model),
        )
        // Connections: what a person sets up. Each runtime's configuration is
        // compiled from them; see `connections`.
        .route(
            "/v1/connections",
            get(crate::connections::http::list).post(crate::connections::http::create),
        )
        .route("/v1/connections:test", post(crate::connections::http::test))
        .route(
            "/v1/connections:browse",
            post(crate::connections::http::browse),
        )
        .route(
            "/v1/connections/{id}",
            get(crate::connections::http::get)
                .put(crate::connections::http::update)
                .delete(crate::connections::http::delete),
        )
        // The gateway half. `PUT` is the only write this service makes to the
        // broker; everything else here reads what the broker retains.
        .route("/v1/gateways", get(gateways::gateways))
        .route(
            "/v1/gateways/{gateway_id}/config",
            get(gateways::get_config).put(gateways::put_config),
        )
        // Discovery. `POST` because it makes the gateway do something, even
        // though it stores nothing: a browse dials a device and reads its
        // address space, which is neither safe nor idempotent in the sense
        // `GET` promises.
        .route(
            "/v1/gateways/{gateway_id}/discover",
            post(crate::discover::post_discover),
        )
        .with_state(state)
}

/// Ready only when both dependencies answer.
///
/// The database is probed rather than assumed: `tokio_postgres` hands back a
/// client whose connection task has died exactly as readily as a live one, so
/// "we hold a client" says nothing. The broker's state comes from the event
/// loop, which is the only thing that knows.
async fn healthz(State(s): State<Arc<AppState>>) -> Response {
    let database = probed(
        async { s.db.query_one("SELECT 1", &[]).await.is_ok() },
        DATABASE_PROBE,
    )
    .await;

    let verdict = Readiness::of(database, s.link.is_up());
    if !verdict.ready() {
        tracing::warn!(
            database,
            broker = s.link.is_up(),
            "answering /healthz with 503"
        );
    }
    (
        StatusCode::from_u16(verdict.status()).expect("a valid status"),
        [(header::CACHE_CONTROL, "no-store")],
        verdict.reason(),
    )
        .into_response()
}

/// The figures, in Prometheus text format.
///
/// Two gauges are read here rather than maintained: the drafts outstanding
/// come from a query, and the gateways running behind come from the retained
/// cache. A gauge every write path has to remember to adjust is a gauge that
/// drifts, and these are cheap to count when somebody asks.
async fn metrics_scrape(State(s): State<Arc<AppState>>) -> Response {
    match store::draft_count(&s.db).await {
        Ok(n) => metrics::set(&s.figures, Id::DraftsOutstanding, n),
        // A scrape that cannot reach the database still reports every counter
        // it holds; dropping the whole response would hide the write failures
        // that are the reason to look.
        Err(e) => tracing::warn!(error = %e, "counting drafts for /metrics failed"),
    }
    let (behind, silent, loaded) = {
        let cache = s.cache.read().await;
        let (behind, silent) = gateways::lagging(&cache);
        (behind, silent, Loaded::of(&cache))
    };
    metrics::set(&s.figures, Id::GatewaysBehind, behind);
    metrics::set(&s.figures, Id::GatewaysSilent, silent);
    // Reported first, and unconditionally: a scrape that could not reach the
    // database must still say whether the engine is answering, because "the
    // engine went quiet" and "this service lost Postgres" are two incidents
    // and only one of them is about the engine.
    metrics::set(
        &s.figures,
        Id::EngineReporting,
        u64::from(loaded.revisions().is_some()),
    );
    match modelling::schema::lines(&s.db).await {
        Ok(lines) => metrics::set(
            &s.figures,
            Id::LinesOutOfStep,
            engine::out_of_step(&lines, &loaded),
        ),
        Err(e) => tracing::warn!(error = %e, "reading the lines for /metrics failed"),
    }

    (
        [
            (header::CONTENT_TYPE, "text/plain; version=0.0.4"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        metrics::prometheus(&s.figures),
    )
        .into_response()
}

fn db_error(e: tokio_postgres::Error) -> Response {
    // The message can name tables, columns and the connection. It goes to the
    // log, where an operator can read it; the caller gets that something
    // failed, because an error page is not a place to publish schema.
    tracing::error!(error = %e, "query failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": "the database did not answer"})),
    )
        .into_response()
}

async fn overview(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // `write::authorised` rather than `bearer_ok` directly: it counts the
    // refusals, and a token that stopped working is the same incident whether
    // it was reading or writing.
    let _principal =
        match crate::identity::guard(&headers, &s, crate::identity::role::Permission::DataRead)
            .await
        {
            Ok(p) => p,
            Err(r) => return r,
        };

    let models = match store::models(&s.db).await {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    let attributes = match store::attributes(&s.db).await {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    let values = match store::newest_values(&s.db).await {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };
    let stored_health = match store::stored_health(&s.db).await {
        Ok(v) => v,
        Err(e) => return db_error(e),
    };

    let cache = s.cache.read().await.clone();
    let body = assemble(Inputs {
        site: s.site.clone(),
        cache: &cache,
        models: &models,
        attributes: &attributes,
        values: &values,
        stored_health: &stored_health,
        now: Utc::now(),
        horizon: s.horizon,
    });

    // No caching anywhere in front of this. The whole value of the response is
    // that it is current, and a proxy holding it for even a few seconds would
    // make the ages it carries wrong.
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    pub topic: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<i64>,
}

/// The most rows one history request may return.
///
/// A tag changing ten times a second over a day is nearly a million rows;
/// serving that would spend the service's memory on a chart nobody can read.
pub const MAX_POINTS: i64 = 5_000;

/// How far back a history request reaches when it does not say.
pub const DEFAULT_WINDOW: Duration = Duration::hours(1);

/// Resolves the window and row limit, clamping both.
///
/// Returned separately from the handler so the clamping is testable: an
/// unclamped `limit` is a denial of service spelled `?limit=100000000`.
pub fn resolve_window(
    q: &HistoryQuery,
    now: DateTime<Utc>,
) -> Result<(DateTime<Utc>, DateTime<Utc>, i64), String> {
    let parse = |s: &str| {
        DateTime::parse_from_rfc3339(s)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|_| format!("{s:?} is not an RFC 3339 date-time"))
    };

    let to = match &q.to {
        Some(s) => parse(s)?,
        None => now,
    };
    let from = match &q.from {
        Some(s) => parse(s)?,
        None => to - DEFAULT_WINDOW,
    };
    if from > to {
        return Err("from is after to".into());
    }

    let limit = q.limit.unwrap_or(MAX_POINTS).clamp(1, MAX_POINTS);
    Ok((from, to, limit))
}

async fn history(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<HistoryQuery>,
) -> Response {
    let _principal =
        match crate::identity::guard(&headers, &s, crate::identity::role::Permission::DataRead)
            .await
        {
            Ok(p) => p,
            Err(r) => return r,
        };

    let (from, to, limit) = match resolve_window(&q, Utc::now()) {
        Ok(v) => v,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
        }
    };

    match store::history(&s.db, &q.topic, from, to, limit).await {
        Ok(points) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "topic": q.topic,
                "from": from.to_rfc3339(),
                "to": to.to_rfc3339(),
                "truncated": points.len() as i64 == limit,
                "points": points,
            })),
        )
            .into_response(),
        Err(e) => db_error(e),
    }
}

/// Unused outside tests, but kept beside the handlers it describes: the
/// mapping from a service name to the key `stored_health` returns.
pub fn health_services(stored: &BTreeMap<String, DateTime<Utc>>) -> Vec<String> {
    stored.keys().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(limit: Option<i64>, from: Option<&str>, to: Option<&str>) -> HistoryQuery {
        HistoryQuery {
            topic: "demo/lab/assembly/line1/state/mode".into(),
            from: from.map(str::to_string),
            to: to.map(str::to_string),
            limit,
        }
    }

    /// `?limit=100000000` is a request to build a hundred-million-row response
    /// in memory. The clamp is the only thing between that and the process.
    #[test]
    fn the_row_limit_is_clamped_at_both_ends() {
        let now = Utc::now();
        for asked in [MAX_POINTS + 1, 100_000_000, i64::MAX] {
            let (_, _, limit) = resolve_window(&q(Some(asked), None, None), now).unwrap();
            assert_eq!(
                limit, MAX_POINTS,
                "a request for {asked} rows was not clamped"
            );
        }
        for asked in [0, -1, i64::MIN] {
            let (_, _, limit) = resolve_window(&q(Some(asked), None, None), now).unwrap();
            assert_eq!(limit, 1, "a request for {asked} rows did not clamp to 1");
        }
        let (_, _, limit) = resolve_window(&q(Some(10), None, None), now).unwrap();
        assert_eq!(limit, 10, "a reasonable limit was not honoured");
    }

    #[test]
    fn an_absent_window_is_the_last_hour_ending_now() {
        let now = Utc::now();
        let (from, to, _) = resolve_window(&q(None, None, None), now).unwrap();
        assert_eq!(to, now);
        assert_eq!(to - from, DEFAULT_WINDOW);
    }

    #[test]
    fn a_backwards_or_unparseable_window_is_refused() {
        let now = Utc::now();
        assert!(resolve_window(
            &q(
                None,
                Some("2026-12-09T10:00:00Z"),
                Some("2026-12-09T09:00:00Z")
            ),
            now
        )
        .is_err());
        assert!(resolve_window(&q(None, Some("yesterday"), None), now).is_err());
        assert!(resolve_window(&q(None, None, Some("")), now).is_err());
    }
}
