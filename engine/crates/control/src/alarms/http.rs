//! `/v1/alarms`, `/v1/alarm-rules` and `/v1/code-tables`.

// Every refusal is a whole reply, as in `identity`.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use alarms::rule::{tag_name, CodeTable, Rule};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use modelling::schema::{Action, Outcome};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::store::{self, Search};
use super::{code_table_problems, rule_problems, tidy, Around};
use crate::http::AppState;
use crate::identity::http::{audit, body, error, unavailable};
use crate::identity::Principal;
use crate::integrations::http::{changed_meanwhile, no_store, not_found, refuse};
use crate::overview::health_is_current;

const COMMENT_LONGEST: usize = 500;

// --- alarms ------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct AlarmQuery {
    #[serde(default)]
    open: bool,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    about: Option<String>,
    subject: Option<String>,
    device: Option<i64>,
    before: Option<i64>,
}

pub async fn list(State(s): State<Arc<AppState>>, Query(q): Query<AlarmQuery>) -> Response {
    let watching = watching(&s).await;
    if q.open {
        let (alarms, total) = try_or!(store::open(&s.db).await.map_err(unavailable));
        return no_store(json!({ "alarms": alarms, "total": total, "watching": watching }));
    }
    let machines = match q.about.as_deref() {
        None => None,
        Some("machines") => Some(true),
        Some("platform") => Some(false),
        Some(_) => {
            return error(
                StatusCode::BAD_REQUEST,
                "`about` is `machines` or `platform`",
            )
        }
    };
    let search = Search {
        from: q.from,
        to: q.to,
        machines,
        subject: q.subject,
        device: q.device,
        before: q.before,
    };
    let alarms = try_or!(store::history(&s.db, &search).await.map_err(unavailable));
    let more = alarms.len() as i64 == store::PAGE;
    no_store(json!({ "alarms": alarms, "more": more, "watching": watching }))
}

/// Whether anybody would notice: an empty list means nothing while the service
/// that fills it is away. `since` is when it was last heard.
async fn watching(s: &AppState) -> Value {
    let cache = s.cache.read().await;
    let health = cache.health.get(alarms::broker::SERVICE);
    let ok = health
        .is_some_and(|h| h["status"] == "online" && health_is_current(h, Utc::now(), s.horizon));
    json!({ "ok": ok, "since": health.map(|h| h["ts"].clone()).filter(|_| !ok) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comment {
    comment: Option<String>,
}

pub async fn acknowledge(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let b: Comment = try_or!(body(&headers, &bytes));
    try_or!(note(&s, &p, &[id], b.comment).await);
    match try_or!(store::alarm(&s.db, id).await.map_err(unavailable)) {
        Some(a) => no_store(a),
        None => not_found("alarm"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Many {
    ids: Vec<i64>,
    comment: Option<String>,
}

pub async fn acknowledge_many(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: Many = try_or!(body(&headers, &bytes));
    let done = try_or!(note(&s, &p, &b.ids, b.comment).await);
    no_store(json!({ "acknowledged": done }))
}

/// Acknowledges them, and writes down that somebody did. How many that were
/// not yet.
async fn note(
    s: &AppState,
    p: &Principal,
    ids: &[i64],
    comment: Option<String>,
) -> Result<usize, Response> {
    let comment = comment
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    if comment
        .as_ref()
        .is_some_and(|c| c.chars().count() > COMMENT_LONGEST)
    {
        return Err(error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a comment is at most 500 characters",
        ));
    }
    let done = store::acknowledge(&s.db, ids, p.actor(), comment.as_deref())
        .await
        .map_err(unavailable)?;
    let subject = match done.as_slice() {
        [] => return Ok(0),
        [one] => one["message"].as_str().unwrap_or("an alarm").to_string(),
        all => format!("{} alarms", all.len()),
    };
    let ids: Vec<&Value> = done.iter().map(|a| &a["id"]).collect();
    audit(
        s,
        Action::AlarmAcknowledge,
        &subject,
        Outcome::Accepted,
        comment.as_deref().unwrap_or("acknowledged"),
        p.actor(),
        &json!({ "ids": ids, "comment": comment }),
    )
    .await;
    Ok(done.len())
}

// --- rules -------------------------------------------------------------------

pub async fn list_rules(State(s): State<Arc<AppState>>) -> Response {
    let rules = try_or!(store::rules(&s.db).await.map_err(unavailable));
    no_store(json!({ "rules": rules }))
}

pub async fn get_rule(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    match try_or!(store::rule(&s.db, id).await.map_err(unavailable)) {
        Some(r) => no_store(r),
        None => not_found("alarm rule"),
    }
}

/// What somebody may say about a rule; the rest is ours.
const RULE_FIELDS: [&str; 11] = [
    "bit",
    "code_table_id",
    "connection_id",
    "deadband",
    "delay_s",
    "enabled",
    "kind",
    "limit_value",
    "message",
    "severity",
    "tag",
];
const TABLE_FIELDS: [&str; 3] = ["entries", "name", "reads"];

/// `sent` on top of `stored`, as what it is to become.
fn with<T: serde::de::DeserializeOwned>(
    mut stored: Value,
    sent: Map<String, Value>,
    fields: &[&str],
) -> Result<T, Response> {
    let bad = |e: String| Err(error(StatusCode::BAD_REQUEST, &e));
    for (key, value) in sent {
        if key == "version" {
            continue;
        }
        if !fields.contains(&key.as_str()) {
            return bad(format!("there is no field `{key}`"));
        }
        stored[key] = value;
    }
    serde_json::from_value(stored).or_else(|e| bad(e.to_string()))
}

fn is_stale(stored: &Value, sent: &Map<String, Value>) -> bool {
    sent.get("version") != stored.get("version")
}

fn rule_name(r: &Rule) -> String {
    let tag = r.tag.as_deref().map(tag_name);
    tag.unwrap_or_else(|| "nothing arrives".to_string())
}

pub async fn create_rule(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let sent: Map<String, Value> = try_or!(body(&headers, &bytes));
    let blank = json!({ "id": 0, "deadband": 0.0, "delay_s": 0, "enabled": true, "version": 1 });
    let rule = try_or!(with(blank, sent, &RULE_FIELDS));
    save_rule(&s, &p, rule).await
}

pub async fn update_rule(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let sent: Map<String, Value> = try_or!(body(&headers, &bytes));
    let Some(stored) = try_or!(store::rule(&s.db, id).await.map_err(unavailable)) else {
        return not_found("alarm rule");
    };
    if is_stale(&stored, &sent) {
        return changed_meanwhile("alarm rule");
    }
    let rule = try_or!(with(stored, sent, &RULE_FIELDS));
    save_rule(&s, &p, rule).await
}

async fn save_rule(s: &AppState, p: &Principal, rule: Rule) -> Response {
    let rule = tidy(rule);
    let new = rule.id == 0;
    let action = match new {
        true => Action::AlarmRuleCreate,
        false => Action::AlarmRuleUpdate,
    };
    let name = rule_name(&rule);
    let around = try_or!(around(s, &rule).await.map_err(unavailable));
    let mut found = rule_problems(&rule, &around);
    // One whose tag is gone can still be turned off.
    if !new && !rule.enabled && around.tag.is_none() {
        found.clear();
    }
    if !found.is_empty() {
        return refuse(s, action, &name, &json!(rule), p, found).await;
    }
    let saved = store::save_rule(&s.db, &rule, p.actor()).await;
    let Some(saved) = try_or!(saved.map_err(unavailable)) else {
        return changed_meanwhile("alarm rule");
    };
    let detail = if new { "created" } else { "changed" };
    let by = p.actor();
    audit(s, action, &name, Outcome::Accepted, detail, by, &saved).await;
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (status, Json(saved)).into_response()
}

async fn around(s: &AppState, r: &Rule) -> Result<Around, tokio_postgres::Error> {
    let mut a = Around::default();
    if let Some(tag) = &r.tag {
        a.tag = store::tag_type(&s.db, tag).await?;
    }
    if let Some(id) = r.connection_id {
        a.device = crate::connections::store::get(&s.db, id).await?.is_some();
        a.no_data_twice = store::has_no_data_rule(&s.db, id, r.id).await?;
    }
    if let Some(id) = r.code_table_id {
        a.code_table = store::code_table(&s.db, id).await?.is_some();
    }
    Ok(a)
}

pub async fn delete_rule(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
) -> Response {
    let Some(r) = try_or!(store::delete_rule(&s.db, id).await.map_err(unavailable)) else {
        return not_found("alarm rule");
    };
    let name = r["tag"].as_str().map(tag_name);
    audit(
        &s,
        Action::AlarmRuleDelete,
        &name.unwrap_or_else(|| "nothing arrives".into()),
        Outcome::Accepted,
        "deleted",
        p.actor(),
        &r,
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}

// --- code tables -------------------------------------------------------------

pub async fn list_code_tables(State(s): State<Arc<AppState>>) -> Response {
    let tables = try_or!(store::code_tables(&s.db).await.map_err(unavailable));
    no_store(json!({ "code_tables": tables }))
}

pub async fn get_code_table(State(s): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    match try_or!(store::code_table(&s.db, id).await.map_err(unavailable)) {
        Some(t) => no_store(t),
        None => not_found("list of codes"),
    }
}

pub async fn create_code_table(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let sent: Map<String, Value> = try_or!(body(&headers, &bytes));
    let table = try_or!(with(json!({ "id": 0, "version": 1 }), sent, &TABLE_FIELDS));
    save_code_table(&s, &p, table).await
}

pub async fn update_code_table(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let sent: Map<String, Value> = try_or!(body(&headers, &bytes));
    let Some(stored) = try_or!(store::code_table(&s.db, id).await.map_err(unavailable)) else {
        return not_found("list of codes");
    };
    if is_stale(&stored, &sent) {
        return changed_meanwhile("list of codes");
    }
    let table = try_or!(with(stored, sent, &TABLE_FIELDS));
    save_code_table(&s, &p, table).await
}

async fn save_code_table(s: &AppState, p: &Principal, mut table: CodeTable) -> Response {
    table.name = table.name.trim().to_string();
    for e in &mut table.entries {
        e.text = e.text.trim().to_string();
    }
    table.entries.sort_by_key(|e| e.code);
    let new = table.id == 0;
    let action = match new {
        true => Action::CodeTableCreate,
        false => Action::CodeTableUpdate,
    };
    let found = code_table_problems(&table);
    if !found.is_empty() {
        return refuse(s, action, &table.name, &json!(table), p, found).await;
    }
    let saved = store::save_code_table(&s.db, &table, p.actor()).await;
    let Some(saved) = try_or!(saved.map_err(unavailable)) else {
        return changed_meanwhile("list of codes");
    };
    let detail = if new { "created" } else { "changed" };
    let (name, by) = (&table.name, p.actor());
    audit(s, action, name, Outcome::Accepted, detail, by, &saved).await;
    let status = if new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (status, Json(saved)).into_response()
}

pub async fn delete_code_table(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Path(id): Path<i64>,
) -> Response {
    let gone = store::delete_code_table(&s.db, id).await;
    let Some(t) = try_or!(gone.map_err(unavailable)) else {
        let tags = try_or!(store::used_by(&s.db, id).await.map_err(unavailable));
        if tags.is_empty() {
            return not_found("list of codes");
        }
        let names: Vec<String> = tags.iter().map(|t| tag_name(t)).collect();
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("alarms use this list: {}. Delete those first", names.join(", ")),
                "rules": names,
            })),
        )
            .into_response();
    };
    audit(
        &s,
        Action::CodeTableDelete,
        t["name"].as_str().unwrap_or_default(),
        Outcome::Accepted,
        "deleted",
        p.actor(),
        &t,
    )
    .await;
    StatusCode::NO_CONTENT.into_response()
}
