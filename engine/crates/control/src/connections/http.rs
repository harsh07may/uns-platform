//! `/v1/connections`.

// Every refusal is a whole reply, as in `identity`.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use modelling::schema::{Action, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    compile, key_for, password_goes_elsewhere, problems, question, status, store, Connection,
    Retained, Runtime, Signal,
};
use crate::discover;
use crate::gateways::model_warnings;
use crate::http::AppState;
use crate::identity::guard;
use crate::identity::http::{audit, body, error, unavailable};
use crate::identity::role::Permission;

macro_rules! try_or {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

/// What the API says about a connection. `signals` in full only where one was
/// asked for: a list of machines does not need every tag of each.
async fn views(
    s: &AppState,
    connections: &[Connection],
    full: bool,
) -> Result<Vec<Value>, Response> {
    let runtimes = store::runtimes(&s.db).await.map_err(unavailable)?;
    let cache = s.cache.read().await;
    Ok(connections
        .iter()
        .map(|c| {
            let runtime = runtimes
                .iter()
                .find(|r| r.id == c.runtime)
                .cloned()
                .unwrap_or_else(|| Runtime {
                    id: c.runtime.clone(),
                    ..Runtime::default()
                });
            let said = Retained {
                desired: cache.desired.get(&c.runtime),
                reported: cache.reported.get(&c.runtime),
                health: cache.health.get(&c.runtime),
            };
            let mut v = json!({
                "id": c.id, "runtime": c.runtime, "key": c.key, "name": c.name,
                "protocol": c.protocol, "enabled": c.enabled, "version": c.version,
                "settings": c.settings, "signal_count": c.signals.len(),
                "has_password": c.has_password(),
                "status": status(c, &runtime, said, Utc::now(), s.horizon),
                "created_at": c.created_at.to_rfc3339(), "created_by": c.created_by,
                "updated_at": c.updated_at.to_rfc3339(), "updated_by": c.updated_by,
            });
            if full {
                v["signals"] = json!(c.signals);
            }
            v
        })
        .collect())
}

async fn reply(s: &AppState, code: StatusCode, c: Connection) -> Response {
    let mut v = try_or!(views(s, &[c], true).await);
    (code, Json(v.remove(0))).into_response()
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "there is no such connection")
}

pub async fn list(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    try_or!(guard(&headers, &s, Permission::DataRead).await);
    let connections = try_or!(store::list(&s.db).await.map_err(unavailable));
    let views = try_or!(views(&s, &connections, false).await);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "connections": views })),
    )
        .into_response()
}

pub async fn get(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    try_or!(guard(&headers, &s, Permission::DataRead).await);
    match try_or!(store::get(&s.db, id).await.map_err(unavailable)) {
        Some(c) => reply(&s, StatusCode::OK, c).await,
        None => not_found(),
    }
}

/// What the trail keeps: the connection as it was saved.
fn document(c: &Connection) -> Value {
    let mut settings = c.settings.clone();
    if let Some(settings) = settings.as_object_mut() {
        // They are refused there, and a refusal is written down too.
        settings.remove("password");
        settings.remove("password_sealed");
    }
    json!({
        "runtime": c.runtime, "key": c.key, "name": c.name, "protocol": c.protocol,
        "enabled": c.enabled, "settings": settings, "signals": c.signals,
        "has_password": c.has_password(),
    })
}

/// Seals a password that was typed. Nothing typed keeps the one there is, and
/// an empty one takes it away.
fn set_password(s: &AppState, c: &mut Connection, typed: Option<String>) -> Result<(), Response> {
    match typed {
        None => {}
        Some(p) if p.is_empty() => {
            c.sealed_password = None;
            c.forget_password_env();
        }
        Some(p) => match &s.sealer {
            Some(sealer) => {
                c.sealed_password = Some(sealer.seal(&p));
                c.forget_password_env();
            }
            None => {
                return Err(error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "this install has no key to store a password with; start it again so that it makes one",
                ))
            }
        },
    }
    Ok(())
}

const TYPE_IT_AGAIN: &str =
    "type the password again: it was for the address, username and encryption this connection had";

async fn refuse(
    s: &AppState,
    action: Action,
    c: &Connection,
    by: &str,
    found: Vec<String>,
) -> Response {
    audit(
        s,
        action,
        &c.name,
        Outcome::Refused,
        &found.join("; "),
        by,
        &document(c),
    )
    .await;
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({ "error": "this connection cannot be saved", "problems": found })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    name: String,
    protocol: String,
    settings: Value,
    #[serde(default)]
    signals: Vec<Signal>,
    runtime: Option<String>,
    enabled: Option<bool>,
    password: Option<String>,
}

pub async fn create(State(s): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::ConnectionWrite).await);
    let b: New = try_or!(body(&headers, &bytes));
    let now = Utc::now();
    let mut c = Connection {
        id: 0,
        runtime: b.runtime.unwrap_or_else(|| super::DEFAULT_RUNTIME.into()),
        key: key_for(&b.name),
        name: b.name.trim().to_string(),
        protocol: b.protocol,
        settings: b.settings,
        signals: b.signals,
        enabled: b.enabled.unwrap_or(true),
        sealed_password: None,
        version: 1,
        created_at: now,
        created_by: p.actor().to_string(),
        updated_at: now,
        updated_by: p.actor().to_string(),
    };
    try_or!(set_password(&s, &mut c, b.password));
    let found = problems(&c);
    if !found.is_empty() {
        return refuse(&s, Action::ConnectionCreate, &c, p.actor(), found).await;
    }
    // The first device makes a runtime's document one that is compiled, and
    // that must not be the end of what it was reading before.
    if try_or!(store::import_is_due(&s.db).await.map_err(unavailable)) {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this has just started and is still finding out what is already being read; \
             try again in a few seconds",
        );
    }
    try_or!(super::publish::adopt(&s, &c.runtime)
        .await
        .map_err(unavailable));
    let c = try_or!(store::create(&s.db, &c, p.actor())
        .await
        .map_err(unavailable));
    audit(
        &s,
        Action::ConnectionCreate,
        &c.name,
        Outcome::Accepted,
        "created",
        p.actor(),
        &document(&c),
    )
    .await;
    reply(&s, StatusCode::CREATED, c).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    /// The version the change was made to.
    version: i64,
    name: Option<String>,
    settings: Option<Value>,
    signals: Option<Vec<Signal>>,
    enabled: Option<bool>,
    /// Left out, the stored one stays. Empty, it is taken away.
    password: Option<String>,
}

#[derive(Deserialize)]
pub struct Confirm {
    #[serde(default)]
    confirm: bool,
}

/// What running lines would lose if `before` became `after`. The same check
/// that activating a line makes, from the other side.
async fn loses(
    s: &AppState,
    before: &Connection,
    after: Option<&Connection>,
) -> Result<Vec<Value>, Response> {
    let active = s.transactions.load_models().await.map_err(unavailable)?;
    let all = store::list(&s.db).await.map_err(unavailable)?;
    let changed: Vec<Connection> = all
        .iter()
        .filter_map(|c| {
            if c.id == before.id {
                after.cloned()
            } else {
                Some(c.clone())
            }
        })
        .collect();
    let configs = s.cache.read().await.desired.clone();
    let warnings = |connections: &[Connection]| {
        let doc = compile(&before.runtime, connections, 1);
        model_warnings(&doc, &before.runtime, &active, &configs, &s.writable_roots)
    };
    let already = warnings(&all);
    Ok(warnings(&changed)
        .into_iter()
        .filter(|w| !already.contains(w))
        .collect())
}

fn ask_first(loses: Vec<Value>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": "lines that are running use this",
            "loses": loses,
            "confirm": "send this again with ?confirm=true to do it anyway",
        })),
    )
        .into_response()
}

fn changed_meanwhile() -> Response {
    error(
        StatusCode::CONFLICT,
        "somebody changed this connection after you opened it; open it again to see it as it is now",
    )
}

pub async fn update(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<Confirm>,
    bytes: Bytes,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::ConnectionWrite).await);
    let b: Change = try_or!(body(&headers, &bytes));
    let Some(before) = try_or!(store::get(&s.db, id).await.map_err(unavailable)) else {
        return not_found();
    };
    if before.version != b.version {
        return changed_meanwhile();
    }
    let mut after = before.clone();
    after.name = b.name.map_or(after.name, |n| n.trim().to_string());
    after.settings = b.settings.unwrap_or(after.settings);
    after.signals = b.signals.unwrap_or(after.signals);
    after.enabled = b.enabled.unwrap_or(after.enabled);

    let mut found = Vec::new();
    if b.password.is_none()
        && after.has_password()
        && password_goes_elsewhere(&before.settings, &after.settings)
    {
        found.push(TYPE_IT_AGAIN.to_string());
    }
    try_or!(set_password(&s, &mut after, b.password));
    found.extend(problems(&after));
    if !found.is_empty() {
        return refuse(&s, Action::ConnectionUpdate, &after, p.actor(), found).await;
    }
    if !q.confirm {
        let loses = try_or!(loses(&s, &before, Some(&after)).await);
        if !loses.is_empty() {
            return ask_first(loses);
        }
    }
    match try_or!(store::update(&s.db, &after, p.actor())
        .await
        .map_err(unavailable))
    {
        Some(c) => {
            audit(
                &s,
                Action::ConnectionUpdate,
                &c.name,
                Outcome::Accepted,
                "changed",
                p.actor(),
                &document(&c),
            )
            .await;
            reply(&s, StatusCode::OK, c).await
        }
        None => changed_meanwhile(),
    }
}

pub async fn delete(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<Confirm>,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::ConnectionWrite).await);
    let Some(c) = try_or!(store::get(&s.db, id).await.map_err(unavailable)) else {
        return not_found();
    };
    if !q.confirm {
        let loses = try_or!(loses(&s, &c, None).await);
        if !loses.is_empty() {
            return ask_first(loses);
        }
    }
    if !try_or!(store::delete(&s.db, id, c.version)
        .await
        .map_err(unavailable))
    {
        return changed_meanwhile();
    }
    audit(
        &s,
        Action::ConnectionDelete,
        &c.name,
        Outcome::Accepted,
        "deleted",
        p.actor(),
        &document(&c),
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

/// A device somebody is setting up, or one that is stored and being looked at
/// again.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    protocol: String,
    settings: Value,
    runtime: Option<String>,
    password: Option<String>,
    /// The connection these settings are of, whose stored password is used if
    /// none is typed and it is for the same address.
    id: Option<i64>,
    /// Where in the device to look.
    path: Option<String>,
}

async fn ask(
    s: &AppState,
    headers: &HeaderMap,
    bytes: &Bytes,
    is_test: bool,
) -> Result<Value, Response> {
    let p = guard(headers, s, Permission::ConnectionWrite).await?;
    let b: Ask = body(headers, bytes)?;
    let stored = match b.id {
        Some(id) => Some(
            store::get(&s.db, id)
                .await
                .map_err(unavailable)?
                .ok_or_else(not_found)?,
        ),
        None => None,
    };
    let now = Utc::now();
    let mut c = Connection {
        id: 0,
        runtime: b.runtime.unwrap_or_else(|| super::DEFAULT_RUNTIME.into()),
        key: "test".into(),
        name: "test".into(),
        protocol: b.protocol,
        settings: b.settings,
        signals: vec![],
        enabled: true,
        sealed_password: None,
        version: 1,
        created_at: now,
        created_by: String::new(),
        updated_at: now,
        updated_by: String::new(),
    };
    let mut found = Vec::new();
    if let Some(stored) = stored {
        c.runtime = stored.runtime;
        c.sealed_password = stored.sealed_password;
        if c.has_password()
            && b.password.is_none()
            && password_goes_elsewhere(&stored.settings, &c.settings)
        {
            found.push(TYPE_IT_AGAIN.to_string());
        }
    }
    set_password(s, &mut c, b.password)?;
    found.extend(problems(&c));
    if !found.is_empty() {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "these settings cannot be tried", "problems": found })),
        )
            .into_response());
    }
    let mut answer =
        discover::ask(s, &p, &c.runtime, &question(&c, is_test, b.path.as_deref())).await?;
    // The runtime names the source it is speaking of, and this one is nameless.
    if let Some(why) = answer["error"].as_str() {
        answer["error"] = json!(why.strip_prefix("source test: ").unwrap_or(why));
    }
    Ok(answer)
}

/// Whether the device answers, before anything is saved.
pub async fn test(State(s): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes) -> Response {
    let answer = try_or!(ask(&s, &headers, &bytes, true).await);
    Json(json!({ "ok": answer["status"] == "ok", "reason": answer["error"] })).into_response()
}

/// What the device has to collect.
pub async fn browse(State(s): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes) -> Response {
    Json(try_or!(ask(&s, &headers, &bytes, false).await)).into_response()
}
