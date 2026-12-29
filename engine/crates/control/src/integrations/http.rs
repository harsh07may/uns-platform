//! `/v1/destinations` and `/v1/routes`.

// Every refusal is a whole reply, as in `identity`.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::Utc;
use modelling::schema::{Action, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    destination_problems, password_goes_elsewhere, route_problems, status, store, tidy,
    Destination, Document, Route, ALARMS, EGRESS, NOTICES, VALUES,
};
use crate::connections::http::{seal_typed, Confirm};
use crate::connections::Retained;
use crate::discover;
use crate::http::AppState;
use crate::identity::http::{audit, body, error, unavailable};
use crate::identity::role::{grants, Permission};
use crate::identity::Principal;

const TYPE_IT_AGAIN: &str = "type the password again: it was for the settings this destination had";

pub(crate) fn not_found(what: &str) -> Response {
    error(StatusCode::NOT_FOUND, &format!("there is no such {what}"))
}

pub(crate) fn changed_meanwhile(what: &str) -> Response {
    error(
        StatusCode::CONFLICT,
        &format!("somebody changed this {what} after you opened it; open it again to see it as it is now"),
    )
}

pub(crate) fn no_store(v: Value) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
}

/// Writes a refusal down and answers with it.
pub(crate) async fn refuse(
    s: &AppState,
    action: Action,
    name: &str,
    document: &Value,
    by: &Principal,
    found: Vec<String>,
) -> Response {
    let detail = found.join("; ");
    audit(
        s,
        action,
        name,
        Outcome::Refused,
        &detail,
        by.actor(),
        document,
    )
    .await;
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": "this cannot be saved", "problems": found })),
    )
        .into_response()
}

// --- destinations ------------------------------------------------------------

/// Who may change a destination sees all of it. For anybody else the address
/// of a webhook ends at its host, and whom a mail goes to is not said.
fn destination_view(d: &Destination, p: &Principal) -> Value {
    let settings = if grants(p.role(), Permission::ConnectionWrite) {
        d.settings.clone()
    } else {
        let mut settings = d.settings_without_secrets();
        if let Some(settings) = settings.as_object_mut() {
            settings.remove("to");
        }
        settings
    };
    json!({
        "id": d.id, "name": d.name, "kind": d.kind, "settings": settings,
        "has_password": d.sealed_password.is_some(), "version": d.version,
        "created_at": d.created_at.to_rfc3339(), "created_by": d.created_by,
        "updated_at": d.updated_at.to_rfc3339(), "updated_by": d.updated_by,
    })
}

/// What the trail keeps.
fn destination_record(d: &Destination) -> Value {
    json!({
        "name": d.name, "kind": d.kind, "settings": d.settings_without_secrets(),
        "has_password": d.sealed_password.is_some(),
    })
}

pub async fn list_destinations(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
) -> Response {
    let all = try_or!(store::destinations(&s.db).await.map_err(unavailable));
    let views: Vec<Value> = all.iter().map(|d| destination_view(d, &p)).collect();
    no_store(json!({ "destinations": views }))
}

pub async fn get_destination(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
) -> Response {
    match try_or!(store::destination(&s.db, id).await.map_err(unavailable)) {
        Some(d) => no_store(destination_view(&d, &p)),
        None => not_found("destination"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDestination {
    name: String,
    kind: String,
    settings: Value,
    password: Option<String>,
}

fn unsaved(name: &str, kind: String, settings: Value, by: &Principal) -> Destination {
    let now = Utc::now();
    Destination {
        id: 0,
        name: name.trim().to_string(),
        kind,
        settings: tidy(settings),
        sealed_password: None,
        version: 1,
        created_at: now,
        created_by: by.actor().to_string(),
        updated_at: now,
        updated_by: by.actor().to_string(),
    }
}

pub async fn create_destination(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: NewDestination = try_or!(body(&headers, &bytes));
    let mut d = unsaved(&b.name, b.kind, b.settings, &p);
    d.sealed_password = try_or!(seal_typed(&s, None, b.password));
    let found = destination_problems(&d);
    if !found.is_empty() {
        return refuse(
            &s,
            Action::DestinationCreate,
            &d.name,
            &destination_record(&d),
            &p,
            found,
        )
        .await;
    }
    let d = try_or!(store::create_destination(&s.db, &d, p.actor())
        .await
        .map_err(unavailable));
    audit(
        &s,
        Action::DestinationCreate,
        &d.name,
        Outcome::Accepted,
        "created",
        p.actor(),
        &destination_record(&d),
    )
    .await;
    (StatusCode::CREATED, Json(destination_view(&d, &p))).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DestinationChange {
    version: i64,
    name: Option<String>,
    settings: Option<Value>,
    /// Left out, the stored one stays. Empty, it is taken away.
    password: Option<String>,
}

pub async fn update_destination(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let b: DestinationChange = try_or!(body(&headers, &bytes));
    let Some(before) = try_or!(store::destination(&s.db, id).await.map_err(unavailable)) else {
        return not_found("destination");
    };
    if before.version != b.version {
        return changed_meanwhile("destination");
    }
    let mut after = before.clone();
    after.name = b.name.map_or(after.name, |n| n.trim().to_string());
    after.settings = b.settings.map_or(after.settings, tidy);
    let mut found = password_problem(&before, &after.settings, b.password.as_deref());
    after.sealed_password = try_or!(seal_typed(&s, after.sealed_password, b.password));
    found.extend(destination_problems(&after));
    if !found.is_empty() {
        return refuse(
            &s,
            Action::DestinationUpdate,
            &after.name,
            &destination_record(&after),
            &p,
            found,
        )
        .await;
    }
    match try_or!(store::update_destination(&s.db, &after, p.actor())
        .await
        .map_err(unavailable))
    {
        Some(d) => {
            audit(
                &s,
                Action::DestinationUpdate,
                &d.name,
                Outcome::Accepted,
                "changed",
                p.actor(),
                &destination_record(&d),
            )
            .await;
            Json(destination_view(&d, &p)).into_response()
        }
        None => changed_meanwhile("destination"),
    }
}

fn password_problem(stored: &Destination, settings: &Value, typed: Option<&str>) -> Vec<String> {
    if stored.sealed_password.is_some()
        && typed.is_none()
        && password_goes_elsewhere(&stored.settings, settings)
    {
        return vec![TYPE_IT_AGAIN.to_string()];
    }
    vec![]
}

pub async fn delete_destination(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
    Query(q): Query<Confirm>,
) -> Response {
    let Some(d) = try_or!(store::destination(&s.db, id).await.map_err(unavailable)) else {
        return not_found("destination");
    };
    let mut routes = try_or!(store::routes(&s.db).await.map_err(unavailable));
    routes.retain(|r| r.destination_id == id);
    let names: Vec<&str> = routes.iter().map(|r| r.name.as_str()).collect();
    if !names.is_empty() && !q.confirm {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "routes send to this destination",
                "routes": names,
                "confirm": "send this again with ?confirm=true to delete them too, with what they have not sent yet",
            })),
        )
            .into_response();
    }
    if !try_or!(store::delete_destination(&s.db, id, d.version, q.confirm)
        .await
        .map_err(unavailable))
    {
        return changed_meanwhile("destination");
    }
    let detail = match names.is_empty() {
        true => "deleted".to_string(),
        false => format!("deleted with its routes: {}", names.join(", ")),
    };
    audit(
        &s,
        Action::DestinationDelete,
        &d.name,
        Outcome::Accepted,
        &detail,
        p.actor(),
        &destination_record(&d),
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Try {
    kind: String,
    settings: Value,
    password: Option<String>,
    /// The destination these settings are of, whose stored password is used if
    /// none is typed and it is for the same address.
    id: Option<i64>,
}

/// Whether it can be sent to, before anything is saved.
pub async fn test_destination(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: Try = try_or!(body(&headers, &bytes));
    let mut d = unsaved("test", b.kind, b.settings, &p);
    let mut found = Vec::new();
    if let Some(id) = b.id {
        let Some(stored) = try_or!(store::destination(&s.db, id).await.map_err(unavailable)) else {
            return not_found("destination");
        };
        found = password_problem(&stored, &d.settings, b.password.as_deref());
        d.sealed_password = stored.sealed_password;
        d.name = stored.name;
    }
    d.sealed_password = try_or!(seal_typed(&s, d.sealed_password, b.password));
    found.extend(destination_problems(&d));
    let record = destination_record(&d);
    if !found.is_empty() {
        return refuse(&s, Action::DestinationTest, &d.name, &record, &p, found).await;
    }

    let correlation = discover::correlation_id();
    let request = json!({
        "gateway_id": EGRESS, "correlation_id": correlation, "destination": d.document(),
    });
    let (outcome, detail, reply) =
        match discover::exchange(&s, EGRESS, &correlation, &request).await {
            Ok(answer) => {
                let ok = answer["ok"] == true;
                let detail = if ok {
                    "it works"
                } else {
                    answer["error"].as_str().unwrap_or("it does not work")
                };
                (
                    Outcome::Accepted,
                    detail.to_string(),
                    Json(json!({ "ok": ok, "reason": answer["error"] })).into_response(),
                )
            }
            Err(discover::Unanswered::NotAsked(why)) => (
                Outcome::Failed,
                why,
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the broker is not answering, so nothing was tried",
                ),
            ),
            Err(discover::Unanswered::Silent) => (
                Outcome::Failed,
                "no answer".to_string(),
                error(
                    StatusCode::GATEWAY_TIMEOUT,
                    "the program that sends did not answer; it may not be running",
                ),
            ),
        };
    audit(
        &s,
        Action::DestinationTest,
        &d.name,
        outcome,
        &detail,
        p.actor(),
        &record,
    )
    .await;
    reply
}

// --- routes --------------------------------------------------------------------

async fn route_views(s: &AppState, routes: &[Route], document: Document) -> Vec<Value> {
    let cache = s.cache.read().await;
    let said = Retained {
        desired: cache.desired.get(EGRESS),
        reported: cache.reported.get(EGRESS),
        health: cache.health.get(EGRESS),
    };
    routes
        .iter()
        .map(|r| {
            let mut v = json!(status(r, document, said, Utc::now(), s.horizon));
            for (key, value) in route_record(r).as_object().expect("an object") {
                v[key] = value.clone();
            }
            v["id"] = json!(r.id);
            v["version"] = json!(r.version);
            v["created_at"] = json!(r.created_at.to_rfc3339());
            v["created_by"] = json!(r.created_by);
            v["updated_at"] = json!(r.updated_at.to_rfc3339());
            v["updated_by"] = json!(r.updated_by);
            v
        })
        .collect()
}

fn route_record(r: &Route) -> Value {
    json!({
        "name": r.name, "destination_id": r.destination_id, "filter": r.filter, "format": r.format,
        "batch_size": r.batch_size, "interval_ms": r.interval_ms, "enabled": r.enabled,
        "carries": r.carries, "least_severity": r.least_severity, "began_only": r.began_only,
    })
}

async fn route_reply(s: &AppState, code: StatusCode, r: Route) -> Response {
    let (document, _, _) = try_or!(store::everything(&s.db).await.map_err(unavailable));
    let mut views = route_views(s, &[r], document).await;
    (code, Json(views.remove(0))).into_response()
}

pub async fn list_routes(State(s): State<Arc<AppState>>) -> Response {
    let (document, _, mut routes) = try_or!(store::everything(&s.db).await.map_err(unavailable));
    routes.sort_by_key(|r| (r.name.to_lowercase(), r.id));
    no_store(json!({ "routes": route_views(&s, &routes, document).await }))
}

pub async fn get_route(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    match try_or!(store::route(&s.db, id).await.map_err(unavailable)) {
        Some(r) => route_reply(&s, StatusCode::OK, r).await,
        None => not_found("route"),
    }
}

async fn problems(s: &AppState, r: &Route) -> Result<Vec<String>, Response> {
    let to = store::destination(&s.db, r.destination_id)
        .await
        .map_err(unavailable)?;
    let mut found = route_problems(r, to.as_ref().map(|d| d.kind.as_str()), &s.site);
    if to.is_none() {
        found.push("there is no such destination".to_string());
    }
    Ok(found)
}

/// Alarms have one place of their own, whatever was sent.
fn where_from(carries: &str, filter: &str) -> String {
    match carries {
        ALARMS => NOTICES.to_string(),
        _ => filter.trim().to_string(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewRoute {
    name: String,
    destination_id: i64,
    /// Needed for values. Alarms are not from a part of the tree.
    #[serde(default)]
    filter: String,
    format: Option<String>,
    batch_size: Option<i32>,
    interval_ms: Option<i32>,
    enabled: Option<bool>,
    carries: Option<String>,
    least_severity: Option<String>,
    began_only: Option<bool>,
}

pub async fn create_route(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: NewRoute = try_or!(body(&headers, &bytes));
    let now = Utc::now();
    let carries = b.carries.unwrap_or_else(|| VALUES.into());
    let alarms = carries == ALARMS;
    let r = Route {
        id: 0,
        name: b.name.trim().to_string(),
        destination_id: b.destination_id,
        filter: where_from(&carries, &b.filter),
        format: b
            .format
            .unwrap_or_else(|| if alarms { "envelope" } else { "flat" }.into()),
        batch_size: b.batch_size.unwrap_or(100),
        interval_ms: b.interval_ms.unwrap_or(1000),
        enabled: b.enabled.unwrap_or(true),
        carries,
        least_severity: b.least_severity.unwrap_or_else(|| "info".into()),
        began_only: b.began_only.unwrap_or(false),
        version: 1,
        created_at: now,
        created_by: p.actor().to_string(),
        updated_at: now,
        updated_by: p.actor().to_string(),
    };
    let found = try_or!(problems(&s, &r).await);
    if !found.is_empty() {
        return refuse(
            &s,
            Action::RouteCreate,
            &r.name,
            &route_record(&r),
            &p,
            found,
        )
        .await;
    }
    let r = try_or!(store::create_route(&s.db, &r, p.actor())
        .await
        .map_err(unavailable));
    audit(
        &s,
        Action::RouteCreate,
        &r.name,
        Outcome::Accepted,
        "created",
        p.actor(),
        &route_record(&r),
    )
    .await;
    route_reply(&s, StatusCode::CREATED, r).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteChange {
    version: i64,
    name: Option<String>,
    destination_id: Option<i64>,
    filter: Option<String>,
    format: Option<String>,
    batch_size: Option<i32>,
    interval_ms: Option<i32>,
    enabled: Option<bool>,
    carries: Option<String>,
    least_severity: Option<String>,
    began_only: Option<bool>,
}

pub async fn update_route(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let b: RouteChange = try_or!(body(&headers, &bytes));
    let Some(mut r) = try_or!(store::route(&s.db, id).await.map_err(unavailable)) else {
        return not_found("route");
    };
    if r.version != b.version {
        return changed_meanwhile("route");
    }
    r.name = b.name.map_or(r.name, |n| n.trim().to_string());
    r.destination_id = b.destination_id.unwrap_or(r.destination_id);
    if b.carries.is_some_and(|c| c != r.carries) {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a route keeps carrying what it was made for: make another one",
        );
    }
    r.filter = where_from(&r.carries, b.filter.as_deref().unwrap_or(&r.filter));
    r.least_severity = b.least_severity.unwrap_or(r.least_severity);
    r.began_only = b.began_only.unwrap_or(r.began_only);
    r.format = b.format.unwrap_or(r.format);
    r.batch_size = b.batch_size.unwrap_or(r.batch_size);
    r.interval_ms = b.interval_ms.unwrap_or(r.interval_ms);
    r.enabled = b.enabled.unwrap_or(r.enabled);
    let found = try_or!(problems(&s, &r).await);
    if !found.is_empty() {
        return refuse(
            &s,
            Action::RouteUpdate,
            &r.name,
            &route_record(&r),
            &p,
            found,
        )
        .await;
    }
    match try_or!(store::update_route(&s.db, &r, p.actor())
        .await
        .map_err(unavailable))
    {
        Some(r) => {
            audit(
                &s,
                Action::RouteUpdate,
                &r.name,
                Outcome::Accepted,
                "changed",
                p.actor(),
                &route_record(&r),
            )
            .await;
            route_reply(&s, StatusCode::OK, r).await
        }
        None => changed_meanwhile("route"),
    }
}

pub async fn delete_route(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
) -> Response {
    let Some(r) = try_or!(store::route(&s.db, id).await.map_err(unavailable)) else {
        return not_found("route");
    };
    if !try_or!(store::delete_route(&s.db, id, r.version)
        .await
        .map_err(unavailable))
    {
        return changed_meanwhile("route");
    }
    audit(
        &s,
        Action::RouteDelete,
        &r.name,
        Outcome::Accepted,
        "deleted",
        p.actor(),
        &route_record(&r),
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}
