//! The gateway half of the control API: what each gateway was told to
//! collect, what it says it is collecting, and the one write that changes it.
//!
//! A runtime that has connections is not written here: its document is made from
//! them, in `connections`. For one that has none, retained MQTT is the authority
//! on what it was told. A `PUT`
//! publishes to `config/<gw>/desired` and returns `202` with the revision
//! published -- not `200`, and not "applied". What the gateway did with it
//! arrives later on `config/<gw>/reported`, and `GET` answers from the cache
//! that the subscription fills, so it can say "desired 7, reported 6, last
//! report 40 s ago" rather than pretending. Holding the request open until a
//! gateway answered would turn a draining gateway into an API timeout and
//! teach whoever is watching that timeouts are normal.
//!
//! The decisions worth testing are pure functions at the top of this file:
//! which revisions are already spoken for, whether a document is addressed to
//! the gateway in the path, and what an active model would lose. The handlers
//! gather, call them, and serialise.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde_json::{json, Value};

use modelling::model::Model;
use modelling::reach::{self, Configs, Finding};
use modelling::schema::{Action, Outcome};

use crate::http::AppState;
use crate::metrics::{self, Id};
use crate::overview::{health_is_current, mismatch_detail};
use crate::write::{actor, finding_json};

/// The retained `desired` topic for a gateway.
pub fn desired_topic(gateway: &str) -> String {
    format!("config/{gateway}/desired")
}

/// The revisions a new desired configuration may not use.
///
/// Two of them, and both produce the same silence. A gateway **ignores a
/// desired revision at or below the one it is running and publishes no report
/// at all** -- that is the normal case on every reconnect, because the message
/// is retained (`gateway/internal/config/apply.go`). And a revision at or
/// below what is already retained as desired is a message the gateway will
/// either have applied already or will ignore when it catches up. Either way
/// the caller would get a `202` and watch `reported` never move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Floor {
    /// What the gateway's health says it is running, including from its
    /// on-disk last-good cache.
    pub running: Option<i64>,
    /// What is retained on `config/<gw>/desired` now.
    pub desired: Option<i64>,
}

impl Floor {
    pub fn of(health: Option<&Value>, desired: Option<&Value>) -> Self {
        Self {
            running: health
                .and_then(|h| h.get("config_revision"))
                .and_then(Value::as_i64),
            desired: desired
                .and_then(|d| d.get("revision"))
                .and_then(Value::as_i64),
        }
    }

    /// The highest revision already spoken for, if any.
    pub fn highest(&self) -> Option<i64> {
        match (self.running, self.desired) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Why this revision would go unnoticed, or `None` if it would not.
    ///
    /// A gateway nobody has heard from has no floor, and the write is allowed:
    /// refusing would make a gateway that has never been configured
    /// impossible to configure, which is the first thing onboarding does.
    pub fn blocks(&self, revision: i64) -> Option<String> {
        let highest = self.highest()?;
        if revision > highest {
            return None;
        }
        let mut because = Vec::new();
        if let Some(running) = self.running {
            if revision <= running {
                because.push(format!("the gateway reports running revision {running}"));
            }
        }
        if let Some(desired) = self.desired {
            if revision <= desired {
                because.push(format!(
                    "revision {desired} is already published as desired"
                ));
            }
        }
        Some(format!(
            "revision {revision} is at or below what this gateway already has: {}. \
             A gateway silently ignores a revision at or below the one it is running \
             and publishes no report at all, so this would have been accepted and \
             then never applied. Publish {} or higher.",
            because.join(", and "),
            highest + 1
        ))
    }
}

/// Whether a document is addressed to the gateway it is being written to.
///
/// `gateway/internal/config.Validate` refuses a document addressed elsewhere
/// outright, so a mismatch would leave the gateway running nothing at all --
/// not merely missing the change. Caught here because the path and the body
/// disagreeing is a mistake a person makes while copying one gateway's
/// configuration to another.
pub fn addressed_to(doc: &Value, gateway: &str) -> Result<(), String> {
    match doc.get("gateway_id").and_then(Value::as_str) {
        Some(id) if id == gateway => Ok(()),
        Some(id) => Err(format!(
            "this document is addressed to gateway {id:?} but is being written to \
             {gateway:?}; a gateway refuses a configuration that is not its own, so \
             it would stop collecting entirely rather than apply this"
        )),
        None => Err("this document names no gateway_id".to_string()),
    }
}

/// What the active models would lose if this configuration were applied.
///
/// The same `reach::check` the model write path runs, from the other side:
/// there, one new model against the stored configurations; here, one new
/// configuration against the stored models. Removing a tag an active model
/// depends on is the mistake this catches, and it is a warning rather than a
/// refusal because the model may be about to change too -- but it is a warning
/// naming the model and the attribute, which is what makes it actionable.
pub fn model_warnings(
    proposed: &Value,
    gateway: &str,
    active: &[Model],
    configs: &Configs,
    writable: &[String],
) -> Vec<Value> {
    let mut with_proposal: Configs = configs.clone();
    with_proposal.insert(gateway.to_string(), proposed.clone());

    let mut out = Vec::new();
    for model in active {
        for finding in reach::check(model, active, &with_proposal, writable) {
            if !about(&finding, gateway) {
                continue;
            }
            let mut body = finding_json(&finding);
            // A finding alone does not say whose model it is about, and the
            // person writing a gateway configuration is not the person who
            // wrote the model.
            body["model"] = json!(model.revision);
            body["root"] = json!(model.root);
            out.push(body);
        }
    }
    out
}

/// Whether a finding is about this gateway at all.
///
/// The two findings that carry no gateway -- an unwritable root and a topic
/// collision -- are properties of the model, not of this configuration, and
/// reporting them on a gateway write would be blaming the wrong document.
fn about(f: &Finding, gateway: &str) -> bool {
    match f {
        Finding::GatewayNotConfigured { gateway: g, .. }
        | Finding::GatewayIdMismatch { gateway: g, .. }
        | Finding::SourceNotConfigured { gateway: g, .. }
        | Finding::TagNotCollected { gateway: g, .. }
        | Finding::ProtocolUnknown { gateway: g, .. } => g == gateway,
        Finding::RootNotWritable { .. } | Finding::TopicCollision { .. } => false,
    }
}

/// One gateway, as `GET /v1/gateways` reports it.
///
/// `desired`, `reported` and `health` are kept apart rather than reduced to
/// one status, because the three disagreeing *is* the information: a gateway
/// that rejected revision 5 reports revision 5, so the numbers agree while it
/// runs something else.
pub fn summarise(
    gateway: &str,
    desired: Option<&Value>,
    reported: Option<&Value>,
    health: Option<&Value>,
    horizon: chrono::Duration,
) -> Value {
    let now = Utc::now();
    let current = health.map(|h| health_is_current(h, now, horizon));
    let floor = Floor::of(health, desired);
    json!({
        "gateway_id": gateway,
        "desired_revision": floor.desired,
        "running_revision": floor.running,
        "next_revision": floor.highest().map(|h| h + 1),
        "reported": reported.map(|r| json!({
            "revision": r.get("revision"),
            "status": r.get("status"),
            "ts": r.get("ts"),
            "error": r.get("error"),
        })),
        "health": health.map(|h| json!({
            "status": h.get("status"),
            "ts": h.get("ts"),
            // Said out loud: a retained health message older than the horizon
            // is a gateway we have not heard from, not a gateway that is up.
            "current": current,
        })),
        "in_step": mismatch_detail(desired, reported).is_empty(),
        "detail": mismatch_detail(desired, reported),
    })
}

/// Which ids in the cache are gateways.
///
/// `_meta/` carries the historian's and the engine's health too, so health
/// alone does not identify a gateway. An id is a gateway if it has published
/// configuration or reported on some -- which is the cost the design accepted
/// of having no gateway registry, and it is stated in `GET`'s own response.
/// How many gateways are running behind, and how many have never answered.
///
/// Read from the cache at scrape time rather than tracked by the write path,
/// because the number moves without anybody writing: a gateway that comes back
/// and applies a configuration from an hour ago fixes it on its own, and a
/// counter nudged on each `PUT` would still claim it was behind.
///
/// *Behind* is a reported revision below the desired one. *Silent* is a
/// gateway with a desired configuration that has reported nothing at all --
/// counted separately, because a gateway that has never answered is a
/// different problem from one that answered an older number, and summing them
/// would let a fleet of dead gateways look like a fleet of slow ones.
pub fn lagging(state: &crate::cache::Cache) -> (u64, u64) {
    let mut behind = 0;
    let mut silent = 0;
    for (id, desired) in &state.desired {
        let Some(want) = desired.get("revision").and_then(Value::as_i64) else {
            continue;
        };
        match state
            .reported
            .get(id)
            .and_then(|r| r.get("revision"))
            .and_then(Value::as_i64)
        {
            Some(have) if have < want => behind += 1,
            Some(_) => {}
            None => silent += 1,
        }
    }
    (behind, silent)
}

fn gateway_ids(state: &crate::cache::Cache) -> BTreeSet<String> {
    state
        .desired
        .keys()
        .chain(state.reported.keys())
        .cloned()
        .collect()
}

// --- handlers --------------------------------------------------------------

pub async fn gateways(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let _principal =
        match crate::identity::guard(&headers, &s, crate::identity::role::Permission::DataRead)
            .await
        {
            Ok(p) => p,
            Err(r) => return r,
        };
    let cache = s.cache.read().await;
    let ids = gateway_ids(&cache);
    let list: Vec<Value> = ids
        .iter()
        .map(|id| {
            summarise(
                id,
                cache.desired.get(id),
                cache.reported.get(id),
                cache.health.get(id),
                s.horizon,
            )
        })
        .collect();
    (
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(json!({
            "gateways": list,
            "note": "A gateway appears here once it has configuration published for \
                     it or has reported on some. There is no registry of gateways \
                     that have never been configured.",
        })),
    )
        .into_response()
}

pub async fn get_config(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(gateway): Path<String>,
) -> Response {
    let _principal =
        match crate::identity::guard(&headers, &s, crate::identity::role::Permission::DataRead)
            .await
        {
            Ok(p) => p,
            Err(r) => return r,
        };
    let cache = s.cache.read().await;
    let (desired, reported) = (cache.desired.get(&gateway), cache.reported.get(&gateway));
    if desired.is_none() && reported.is_none() {
        // Unknown rather than absent: this service knows what the broker
        // retains, and a gateway it has never seen may still exist.
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({
                "error": format!(
                    "nothing is retained for gateway {gateway:?}: no desired \
                     configuration and no report. It may never have been configured."
                ),
                "gateway_id": gateway,
            })),
        )
            .into_response();
    }
    let floor = Floor::of(cache.health.get(&gateway), desired);
    (
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(json!({
            "gateway_id": gateway,
            "desired": desired,
            "reported": reported,
            "next_revision": floor.highest().map(|h| h + 1).unwrap_or(1),
            "detail": mismatch_detail(desired, reported),
        })),
    )
        .into_response()
}

/// Publishes a desired configuration.
///
/// The order is deliberate: addressed to this gateway, then valid, then not
/// already spoken for, and only then published. Each of those is a refusal a
/// person can act on; publishing first and letting the gateway sort it out is
/// the thing this endpoint exists to stop.
/// Records one attempt to publish a configuration, and counts it.
///
/// Unlike the model lifecycle there is no transaction to join -- the change is
/// a retained MQTT message, not a row -- so the trail is written after the
/// fact, and the order matters: the row for an accepted publish is written
/// *after* the broker has taken it, so a row saying `accepted` is never
/// stronger than what actually happened. The cost is the opposite gap, a
/// publish that succeeded and a row that failed to write, which is why
/// `control_audit_write_failures_total` exists.
async fn record_config(
    s: &AppState,
    p: &crate::identity::Principal,
    gateway: &str,
    outcome: Outcome,
    detail: &str,
    document: Option<&Value>,
) {
    let audit = actor(p, document);
    crate::write::record_attempt(
        s,
        Action::PublishConfig,
        gateway,
        outcome,
        detail,
        Some(&audit),
    )
    .await;
}

pub async fn put_config(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(gateway): Path<String>,
    body: Bytes,
) -> Response {
    let principal = match crate::identity::guard(
        &headers,
        &s,
        crate::identity::role::Permission::ConnectionWrite,
    )
    .await
    {
        Ok(p) => p,
        Err(r) => return r,
    };
    match crate::connections::store::compiled(&s.db, &gateway).await {
        Ok(false) => {}
        Ok(true) => {
            let why = "this runtime's configuration is made from its connections; change those";
            record_config(&s, &principal, &gateway, Outcome::Refused, why, None).await;
            return (StatusCode::CONFLICT, axum::Json(json!({ "error": why }))).into_response();
        }
        Err(e) => return crate::identity::http::unavailable(e),
    }
    let doc: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            // No document to record: it is not JSON, so there is nothing the
            // `jsonb` column can hold. The row still goes in, because
            // somebody tried.
            record_config(
                &s,
                &principal,
                &gateway,
                Outcome::Refused,
                &format!("the body is not JSON: {e}"),
                None,
            )
            .await;
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({ "error": format!("the body is not JSON: {e}") })),
            )
                .into_response();
        }
    };

    let mut problems: Vec<String> = Vec::new();
    if let Err(p) = addressed_to(&doc, &gateway) {
        problems.push(p);
    }
    if String::from_utf8_lossy(&body).contains("password_sealed") {
        problems.push(
            "password_sealed is not the caller's to send; a connection stores its password itself"
                .to_string(),
        );
    }
    match contracts::shape::validate_document(&doc) {
        Ok(_) => {}
        Err(p) => problems.extend(p),
    }
    if !problems.is_empty() {
        record_config(
            &s,
            &principal,
            &gateway,
            Outcome::Refused,
            &problems.join("; "),
            Some(&doc),
        )
        .await;
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            axum::Json(json!({
                "error": "this configuration is not one the gateway would accept",
                "gateway_id": gateway,
                "problems": problems,
            })),
        )
            .into_response();
    }

    // Valid, so it has a revision and the schema has checked its type.
    let revision = doc
        .get("revision")
        .and_then(Value::as_i64)
        .expect("a valid configuration carries an integer revision");

    let (floor, configs) = {
        let cache = s.cache.read().await;
        (
            Floor::of(cache.health.get(&gateway), cache.desired.get(&gateway)),
            cache.desired.clone(),
        )
    };
    if let Some(why) = floor.blocks(revision) {
        record_config(&s, &principal, &gateway, Outcome::Refused, &why, Some(&doc)).await;
        return (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "error": why,
                "gateway_id": gateway,
                "revision": revision,
                "running_revision": floor.running,
                "desired_revision": floor.desired,
                "next_revision": floor.highest().map(|h| h + 1),
            })),
        )
            .into_response();
    }

    let active = match s.transactions.load_models().await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(error = %e, "could not read the active models");
            record_config(
                &s,
                &principal,
                &gateway,
                Outcome::Failed,
                "the active models could not be read",
                Some(&doc),
            )
            .await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({ "error": "the database did not answer" })),
            )
                .into_response();
        }
    };
    let warnings = model_warnings(&doc, &gateway, &active, &configs, &s.writable_roots);

    let topic = desired_topic(&gateway);
    if let Err(e) = s.publisher.publish_retained(&topic, body.to_vec()).await {
        tracing::error!(topic = %topic, error = %e, "publishing the configuration failed");
        record_config(
            &s,
            &principal,
            &gateway,
            Outcome::Failed,
            &format!("the broker refused the publish: {e}"),
            Some(&doc),
        )
        .await;
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({
                // The publisher's own reason, not a paraphrase: "the broker
                // connection is down" and "the broker did not hand it back"
                // are different situations, and the second leaves a person
                // with a configuration that may or may not be on the broker.
                "error": format!(
                    "the configuration was not published, so nothing has changed: {e}"
                ),
                "gateway_id": gateway,
                "revision": revision,
            })),
        )
            .into_response();
    }

    metrics::add(&s.figures, Id::ReachabilityWarnings, warnings.len() as u64);
    record_config(
        &s,
        &principal,
        &gateway,
        Outcome::Accepted,
        &format!("published revision {revision} on {topic}"),
        Some(&doc),
    )
    .await;

    (
        StatusCode::ACCEPTED,
        axum::Json(json!({
            "gateway_id": gateway,
            "revision": revision,
            "published": topic,
            "applied": "not yet: poll this gateway for the revision it reports",
            "warnings": warnings,
        })),
    )
        .into_response()
}

/// Unused outside tests, but kept beside the handler it describes: the ids
/// `GET /v1/gateways` would list for a given cache.
pub fn listed_gateways(cache: &crate::cache::Cache) -> Vec<String> {
    gateway_ids(cache).into_iter().collect()
}

/// Unused outside tests: the per-gateway map a summary is built from.
pub fn summaries(
    cache: &crate::cache::Cache,
    horizon: chrono::Duration,
) -> BTreeMap<String, Value> {
    gateway_ids(cache)
        .into_iter()
        .map(|id| {
            let v = summarise(
                &id,
                cache.desired.get(&id),
                cache.reported.get(&id),
                cache.health.get(&id),
                horizon,
            );
            (id, v)
        })
        .collect()
}
