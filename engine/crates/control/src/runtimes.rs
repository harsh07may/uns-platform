//! The programs that read the devices, called gateways on the wire: what each
//! was told to collect and what it says it is doing.
//!
//! Nothing here changes one. What it is told is made from its connections, in
//! `connections`, and published to `config/<gw>/desired`; what it did with
//! that arrives later on `config/<gw>/reported`. This answers from the retained
//! copies of both, so it can say "desired 7, reported 6, last report 40 s ago"
//! rather than pretending.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde_json::{json, Value};

use modelling::model::Model;
use modelling::reach::{self, Configs, Finding};

use crate::http::AppState;
use crate::lines::finding_json;
use crate::overview::{health_is_current, mismatch_detail};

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
/// `reported` would never move.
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

/// One gateway, as `GET /v1/runtimes` reports it.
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
        "id": gateway,
        "desired_revision": floor.desired,
        "running_revision": floor.running,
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

/// How many gateways are running behind, and how many have never answered.
///
/// Read from the cache at scrape time rather than tracked, because the number
/// moves without anybody writing: a gateway that comes back and applies a
/// configuration from an hour ago fixes it on its own.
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

/// Which ids in the cache are gateways.
///
/// `_meta/` carries the historian's and the engine's health too, so health
/// alone does not identify a gateway. An id is a gateway if it has published
/// configuration or reported on some -- which is the cost the design accepted
/// of having no gateway registry, and it is stated in `GET`'s own response.
fn gateway_ids(state: &crate::cache::Cache) -> BTreeSet<String> {
    state
        .desired
        .keys()
        .chain(state.reported.keys())
        .cloned()
        .collect()
}

// --- handlers --------------------------------------------------------------

pub async fn list(State(s): State<Arc<AppState>>) -> Response {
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
            "runtimes": list,
            "note": "A runtime is listed once it has been told what to collect.",
        })),
    )
        .into_response()
}
