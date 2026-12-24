//! Asking a gateway what a device offers.
//!
//! **Why this is a request/response channel and not a query.** The gateway
//! holds the device connection -- it is the only thing on the network that can
//! reach a PLC behind a plant firewall, with the certificate the server
//! trusts -- so this service cannot browse anything itself. It publishes a
//! request on `discover/<gw>/request`, the gateway answers once on
//! `discover/<gw>/response`, and a correlation id ties the two together.
//!
//! **Neither message is retained**, which is the opposite of the configuration
//! channel and deliberately so. A retained request would be redelivered to the
//! gateway on every reconnect, so one browse would become a browse after every
//! outage, against a device nobody is looking at. A retained response would be
//! handed to the next person who subscribed as though it were current, and
//! they would see the previous person's answer about a different device before
//! their own arrived.
//!
//! **A timeout is an answer, not a bug.** A gateway that is offline cannot
//! browse, and the honest thing to tell someone onboarding a device is "that
//! gateway did not answer; enter the tags by hand" rather than a spinner. The
//! wait is bounded, the status says which happened, and the console falls back
//! to manual entry.

// A refusal here is a whole reply, as in `identity`.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use tokio::sync::{oneshot, Mutex};

use modelling::schema::{Action, Outcome};

use crate::http::AppState;
use crate::metrics::{self, Id};
use crate::write::actor;

/// How long a gateway is given to answer.
///
/// Longer than the gateway's own discovery budget (`discover.Budget`, 20 s),
/// which is in turn longer than the longest observation window a request may
/// ask for (15 s). The three are ordered on purpose: the innermost bound is
/// the one that fires, so a slow browse is cut short by the gateway -- which
/// can say so -- rather than by this service, which can only say that nothing
/// came back.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(25);

/// The topic a request is published on.
pub fn request_topic(gateway: &str) -> String {
    format!("discover/{gateway}/request")
}

/// The filter this service subscribes to for answers.
pub const RESPONSE_FILTER: &str = "discover/+/response";

/// The gateway a response topic belongs to, or `None` if it is not one.
pub fn gateway_of_response(topic: &str) -> Option<&str> {
    let rest = topic.strip_prefix("discover/")?;
    match rest.split_once('/') {
        Some((gw, "response")) if !gw.is_empty() => Some(gw),
        _ => None,
    }
}

/// The browses this service is waiting for.
///
/// Keyed by correlation id, and each entry remembers which gateway it was sent
/// to. Both halves are checked when an answer arrives: the id alone would let
/// a gateway answer a browse addressed to another gateway, and a person would
/// be shown one device's address space under another device's name. The
/// broker's ACL already stops a gateway publishing on a topic that is not its
/// own, so this is the second of two locks on the same door -- which is the
/// right number for a door that decides whose PLC a person is looking at.
#[derive(Default)]
pub struct Pending {
    waiting: Mutex<HashMap<String, Slot>>,
}

struct Slot {
    gateway: String,
    answer: oneshot::Sender<Value>,
}

/// A registered wait. Dropping it stops waiting, so a timed-out browse leaves
/// nothing behind: without this, a gateway that answered late would find a slot
/// still open and this service would hold a map entry per abandoned request
/// forever.
pub struct Ticket {
    pending: Arc<Pending>,
    id: String,
    answer: Option<oneshot::Receiver<Value>>,
}

impl Ticket {
    /// Waits for the answer, or `None` if the time ran out or the channel went
    /// away.
    pub async fn wait(&mut self, within: Duration) -> Option<Value> {
        let rx = self.answer.take()?;
        match tokio::time::timeout(within, rx).await {
            Ok(Ok(v)) => Some(v),
            // Err: the time ran out. Ok(Err): the sender was dropped, which
            // means this ticket was deregistered under us -- neither is an
            // answer, and both leave the caller to say "no answer".
            _ => None,
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let pending = Arc::clone(&self.pending);
        let id = std::mem::take(&mut self.id);
        // Drop cannot await, so the removal is spawned. It is a map entry, not
        // a lock anyone is blocked on, so arriving a moment later is fine.
        tokio::spawn(async move {
            pending.waiting.lock().await.remove(&id);
        });
    }
}

impl Pending {
    /// Starts waiting for one correlation id, or `None` if that id is already
    /// outstanding.
    ///
    /// Refusing a duplicate rather than replacing the waiter matters: an id
    /// reused while the first browse is still running would have the second
    /// caller receive the first's answer -- about whichever device the first
    /// one asked about.
    pub async fn register(self: &Arc<Self>, id: &str, gateway: &str) -> Option<Ticket> {
        let mut waiting = self.waiting.lock().await;
        if waiting.contains_key(id) {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        waiting.insert(
            id.to_string(),
            Slot {
                gateway: gateway.to_string(),
                answer: tx,
            },
        );
        Some(Ticket {
            pending: Arc::clone(self),
            id: id.to_string(),
            answer: Some(rx),
        })
    }

    /// Hands one response to whoever is waiting for it, reporting whether
    /// anybody was.
    ///
    /// Everything that does not match is dropped silently and counted as not
    /// delivered: a response for an id nobody is waiting for is the normal
    /// result of a browse that already timed out, and a second service sharing
    /// the broker sees every gateway's answers whether it asked or not.
    pub async fn deliver(&self, topic: &str, payload: &[u8]) -> bool {
        let Some(gateway) = gateway_of_response(topic) else {
            return false;
        };
        let Ok(doc) = serde_json::from_slice::<Value>(payload) else {
            return false;
        };
        // The gateway named in the document must be the one whose topic it
        // arrived on. They can only differ if something is publishing other
        // gateways' answers.
        if doc.get("gateway_id").and_then(Value::as_str) != Some(gateway) {
            tracing::warn!(
                topic = %topic,
                "a discovery response names a different gateway than its own topic; dropped"
            );
            return false;
        }
        let Some(id) = doc.get("correlation_id").and_then(Value::as_str) else {
            return false;
        };

        let mut waiting = self.waiting.lock().await;
        let Some(slot) = waiting.get(id) else {
            return false;
        };
        if slot.gateway != gateway {
            tracing::warn!(
                correlation_id = %id,
                answered_by = %gateway,
                asked = %slot.gateway,
                "a gateway answered a browse addressed to another gateway; dropped"
            );
            return false;
        }
        // Removed on delivery: one request, one answer. A gateway that
        // published twice must not be able to overwrite what the caller is
        // already reading.
        let slot = waiting.remove(id).expect("just found it");
        slot.answer.send(doc).is_ok()
    }

    #[cfg(test)]
    async fn outstanding(&self) -> usize {
        self.waiting.lock().await.len()
    }
}

/// A correlation id: 128 random bits, hex, which the schema's pattern accepts.
///
/// Random rather than a counter, because a counter restarts with the process
/// and a restarted service would reuse ids a gateway may still be answering.
fn correlation_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a submitted body may not set for itself.
///
/// The gateway id comes from the path, and the correlation id is this
/// service's to mint: a caller that chose its own could collide with another
/// caller's outstanding browse, or -- choosing one already outstanding -- be
/// handed somebody else's answer. The body carries the connection; the
/// addressing is ours.
const OURS_TO_SET: [&str; 2] = ["gateway_id", "correlation_id"];

/// Builds the request to publish from what the caller submitted.
///
/// Separated from the handler because it is the decision worth testing: which
/// fields the caller owns, which this service owns, and what a caller is told
/// when it tries to set one of ours.
pub fn request_from(body: &Value, gateway: &str, correlation: &str) -> Result<Value, Vec<String>> {
    let Some(obj) = body.as_object() else {
        return Err(vec!["the body must be a JSON object".to_string()]);
    };

    let mut problems: Vec<String> = Vec::new();
    for key in OURS_TO_SET {
        if obj.contains_key(key) {
            problems.push(format!(
                "{key} is set by this service, not by the caller: the gateway comes \
                 from the path and the correlation id has to be unique across \
                 everyone browsing at once"
            ));
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }

    for settings in obj.values().filter_map(Value::as_object) {
        if settings.contains_key(SEALED) {
            return Err(vec![format!(
                "{SEALED} is not the caller's to send: a runtime would open it for \
                 whatever address came with it"
            )]);
        }
    }
    address(body, gateway, correlation)
}

const SEALED: &str = "password_sealed";

/// Puts the addressing on a request and holds it to the contract.
fn address(body: &Value, gateway: &str, correlation: &str) -> Result<Value, Vec<String>> {
    let Some(obj) = body.as_object() else {
        return Err(vec!["the body must be a JSON object".to_string()]);
    };
    let mut out = obj.clone();
    out.insert("gateway_id".to_string(), json!(gateway));
    out.insert("correlation_id".to_string(), json!(correlation));
    let doc = Value::Object(out);

    // The same schema and hand-written rules the gateway will apply, so a
    // request that could never be answered is refused here, where the person
    // who wrote it is watching, rather than published and answered with a
    // refusal on a topic nobody is reading.
    contracts::discovery::validate_request(&doc)?;
    Ok(doc)
}

/// `POST /v1/gateways/{id}/discover`
pub async fn post_discover(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(gateway): Path<String>,
    body: axum::body::Bytes,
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
    metrics::inc(&s.figures, Id::DiscoveriesRequested);

    let submitted: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            let why = format!("the body is not JSON: {e}");
            record(&s, &principal, &gateway, Outcome::Refused, &why, None).await;
            return (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": why }))).into_response();
        }
    };

    let correlation = correlation_id();
    let request = match request_from(&submitted, &gateway, &correlation) {
        Ok(r) => r,
        Err(problems) => return refuse(&s, &principal, &gateway, &submitted, problems).await,
    };
    match answer(&s, &principal, &gateway, &correlation, request).await {
        // The gateway's document, passed through whole. This service adds
        // nothing to it: anything it computed here would be a second opinion
        // about a device it cannot see.
        Ok(doc) => (StatusCode::OK, axum::Json(doc)).into_response(),
        Err(r) => r,
    }
}

/// Asks a runtime about a connection this service put together itself, stored
/// password included.
pub(crate) async fn ask(
    s: &AppState,
    principal: &crate::identity::Principal,
    gateway: &str,
    body: &Value,
) -> Result<Value, Response> {
    metrics::inc(&s.figures, Id::DiscoveriesRequested);
    let correlation = correlation_id();
    match address(body, gateway, &correlation) {
        Ok(request) => answer(s, principal, gateway, &correlation, request).await,
        Err(problems) => Err(refuse(s, principal, gateway, body, problems).await),
    }
}

async fn refuse(
    s: &AppState,
    principal: &crate::identity::Principal,
    gateway: &str,
    submitted: &Value,
    problems: Vec<String>,
) -> Response {
    record(
        s,
        principal,
        gateway,
        Outcome::Refused,
        &problems.join("; "),
        Some(submitted),
    )
    .await;
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        axum::Json(json!({
            "error": "this is not a discovery request a gateway would answer",
            "gateway_id": gateway,
            "problems": problems,
        })),
    )
        .into_response()
}

async fn answer(
    s: &AppState,
    principal: &crate::identity::Principal,
    gateway: &str,
    correlation: &str,
    request: Value,
) -> Result<Value, Response> {
    // Registered before publishing, not after. A gateway on the same host can
    // answer in single-digit milliseconds, and a wait registered afterwards
    // would miss that answer and time out on a browse that had already
    // succeeded.
    let Some(mut ticket) = s.pending.register(correlation, gateway).await else {
        // 128 random bits collided, or something is minting ids badly. Either
        // way this service will not hand one caller another's answer.
        record(
            s,
            principal,
            gateway,
            Outcome::Failed,
            "the correlation id is already outstanding",
            Some(&request),
        )
        .await;
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({ "error": "could not start a browse; try again" })),
        )
            .into_response());
    };

    let topic = request_topic(gateway);
    let payload = serde_json::to_vec(&request).expect("a Value serialises");
    if let Err(e) = s.publisher.publish_unretained(&topic, payload).await {
        tracing::error!(topic = %topic, error = %e, "publishing the discovery request failed");
        record(
            s,
            principal,
            gateway,
            Outcome::Failed,
            &format!("the broker refused the publish: {e}"),
            Some(&request),
        )
        .await;
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({
                "error": format!("the request was not published, so nothing was asked: {e}"),
                "gateway_id": gateway,
            })),
        )
            .into_response());
    }

    let Some(answer) = ticket.wait(ANSWER_WITHIN).await else {
        metrics::inc(&s.figures, Id::DiscoveriesUnanswered);
        record(
            s,
            principal,
            gateway,
            Outcome::Failed,
            "the gateway did not answer in time",
            Some(&request),
        )
        .await;
        // 504, because that is what this is: an upstream that did not answer.
        // The body says what to do about it, because for the person onboarding
        // a device this is an answer -- the gateway is offline or busy, and
        // the tags can still be entered by hand.
        return Err((
            StatusCode::GATEWAY_TIMEOUT,
            axum::Json(json!({
                "error": format!(
                    "{gateway} did not answer within {}s. It may be offline, or busy \
                     with other browses. The tags can still be entered by hand.",
                    ANSWER_WITHIN.as_secs()
                ),
                "gateway_id": gateway,
                "answered": false,
            })),
        )
            .into_response());
    };

    // The gateway's own document, checked against the contract before it is
    // passed on. A gateway publishing a response this service cannot vouch for
    // -- `ok` with neither nodes nor a reason, say -- would show a person an
    // empty address space and no explanation.
    if let Err(problems) = contracts::discovery::validate_response(&answer) {
        tracing::error!(
            gateway = %gateway,
            problems = ?problems,
            "a gateway answered with a document the contract refuses"
        );
        record(
            s,
            principal,
            gateway,
            Outcome::Failed,
            &format!(
                "the gateway's answer is not a valid response: {}",
                problems.join("; ")
            ),
            Some(&answer),
        )
        .await;
        return Err((
            StatusCode::BAD_GATEWAY,
            axum::Json(json!({
                "error": "the gateway answered with something this service cannot read",
                "gateway_id": gateway,
                "problems": problems,
            })),
        )
            .into_response());
    }

    let status = answer
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("ok")
        .to_string();
    let found = answer
        .get("nodes")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);

    // Accepted covers every status the gateway may answer with, including
    // `refused`. The write this records is "a browse was asked for and
    // answered"; what the device said is the answer's content, and a Modbus
    // refusal is a correct, expected answer rather than a failed write.
    record(
        s,
        principal,
        gateway,
        Outcome::Accepted,
        &format!("discovery answered {status} with {found} node(s)"),
        Some(&request),
    )
    .await;

    Ok(answer)
}

async fn record(
    s: &AppState,
    p: &crate::identity::Principal,
    gateway: &str,
    outcome: Outcome,
    detail: &str,
    document: Option<&Value>,
) {
    // The trail says which device was asked, and not what it was told to
    // prove who is asking.
    let document = document.cloned().map(|mut d| {
        for settings in d.as_object_mut().into_iter().flat_map(|d| d.values_mut()) {
            if let Some(settings) = settings.as_object_mut() {
                settings.remove(SEALED);
            }
        }
        d
    });
    let audit = actor(p, document.as_ref());
    crate::write::record_attempt(s, Action::Discover, gateway, outcome, detail, Some(&audit)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opcua_body() -> Value {
        json!({
            "source_id": "rig_plc",
            "protocol": "opcua",
            "opcua": {
                "endpoint": "opc.tcp://testserver:4840",
                "security_policy": "Basic256Sha256",
                "security_mode": "SignAndEncrypt"
            }
        })
    }

    #[test]
    fn a_request_is_the_callers_connection_with_our_addressing() {
        let doc = request_from(&opcua_body(), "gw_lab_1", "0f8c2a4b6d1e3f50").unwrap();
        assert_eq!(doc["gateway_id"], json!("gw_lab_1"));
        assert_eq!(doc["correlation_id"], json!("0f8c2a4b6d1e3f50"));
        assert_eq!(doc["source_id"], json!("rig_plc"));
        assert_eq!(
            doc["opcua"]["endpoint"],
            json!("opc.tcp://testserver:4840"),
            "the connection must reach the gateway unchanged"
        );
    }

    /// A caller choosing its own correlation id could pick one already
    /// outstanding and be handed somebody else's answer -- about somebody
    /// else's device.
    #[test]
    fn a_caller_may_not_address_its_own_request() {
        for key in OURS_TO_SET {
            let mut body = opcua_body();
            body[key] = json!("gw_somebody_else");
            let problems = request_from(&body, "gw_lab_1", "0f8c2a4b6d1e3f50")
                .expect_err("setting our fields must be refused");
            assert!(
                problems.iter().any(|p| p.contains(key)),
                "the refusal must name {key}, got {problems:?}"
            );
        }
    }

    #[test]
    fn a_request_the_gateway_would_refuse_is_refused_here() {
        // The hand-written rule: modbus_tcp has no discovery and takes no
        // connection object. Published, it would come back refused on a topic
        // the person who wrote it is not watching.
        let body = json!({
            "source_id": "press_meter",
            "protocol": "modbus_tcp",
            "opcua": {
                "endpoint": "opc.tcp://testserver:4840",
                "security_policy": "None",
                "security_mode": "None"
            }
        });
        let problems = request_from(&body, "gw1", "0f8c2a4b6d1e3f50")
            .expect_err("modbus with a connection object must be refused");
        assert!(
            problems.iter().any(|p| p.contains("no discovery")),
            "got {problems:?}"
        );

        // And the schema's own rules, through the same door.
        let bad_endpoint = json!({
            "source_id": "rig_plc",
            "protocol": "opcua",
            "opcua": {
                "endpoint": "http://testserver:4840",
                "security_policy": "None",
                "security_mode": "None"
            }
        });
        request_from(&bad_endpoint, "gw1", "0f8c2a4b6d1e3f50")
            .expect_err("an endpoint that is not opc.tcp:// must be refused");
    }

    #[test]
    fn a_body_that_is_not_an_object_is_refused() {
        for body in [json!([1, 2, 3]), json!("browse please"), json!(7)] {
            request_from(&body, "gw1", "0f8c2a4b6d1e3f50")
                .expect_err("only an object can carry a connection");
        }
    }

    #[test]
    fn topics_are_the_ones_the_contract_names() {
        assert_eq!(request_topic("gw_lab_1"), "discover/gw_lab_1/request");
        assert_eq!(
            gateway_of_response("discover/gw_lab_1/response"),
            Some("gw_lab_1")
        );
        for other in [
            "discover/gw_lab_1/request",
            "discover//response",
            "discover/gw_lab_1",
            "discover/gw_lab_1/response/extra",
            "config/gw_lab_1/reported",
        ] {
            assert_eq!(
                gateway_of_response(other),
                None,
                "{other} is not a response topic"
            );
        }
    }

    #[test]
    fn a_correlation_id_matches_the_schemas_pattern_and_does_not_repeat() {
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..64 {
            let id = correlation_id();
            assert_eq!(id.len(), 32, "128 bits as hex");
            assert!(
                id.chars().all(|c| c.is_ascii_hexdigit()),
                "{id} must match the schema's ^[A-Za-z0-9_-]+$"
            );
            assert!(!seen.contains(&id), "{id} came up twice");
            seen.push(id);
        }
    }

    fn response(gateway: &str, correlation: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "gateway_id": gateway,
            "correlation_id": correlation,
            "source_id": "rig_plc",
            "protocol": "opcua",
            "status": "ok",
            "ts": "2026-12-18T09:14:02Z",
            "nodes": []
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn an_answer_reaches_the_browse_that_asked_for_it() {
        let pending = Arc::new(Pending::default());
        let mut ticket = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();

        assert!(
            pending
                .deliver(
                    "discover/gw_lab_1/response",
                    &response("gw_lab_1", "0f8c2a4b6d1e3f50")
                )
                .await
        );
        let answer = ticket
            .wait(Duration::from_secs(1))
            .await
            .expect("the answer must arrive");
        assert_eq!(answer["status"], json!("ok"));
    }

    /// The id alone is not enough. A gateway answering a browse addressed to
    /// another gateway would show a person one device's address space under
    /// another device's name.
    #[tokio::test]
    async fn a_gateway_may_not_answer_another_gateways_browse() {
        let pending = Arc::new(Pending::default());
        let mut ticket = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();

        assert!(
            !pending
                .deliver(
                    "discover/gw_other/response",
                    &response("gw_other", "0f8c2a4b6d1e3f50")
                )
                .await,
            "an answer from the wrong gateway must not be delivered"
        );
        assert!(
            ticket.wait(Duration::from_millis(50)).await.is_none(),
            "and the browse must still be waiting, not satisfied by it"
        );
    }

    /// A response whose body names a different gateway than the topic it
    /// arrived on can only come from something publishing other gateways'
    /// answers.
    #[tokio::test]
    async fn a_response_must_agree_with_its_own_topic() {
        let pending = Arc::new(Pending::default());
        let _ticket = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();

        assert!(
            !pending
                .deliver(
                    "discover/gw_lab_1/response",
                    &response("gw_other", "0f8c2a4b6d1e3f50")
                )
                .await
        );
    }

    #[tokio::test]
    async fn one_request_gets_one_answer() {
        let pending = Arc::new(Pending::default());
        let mut ticket = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();
        let payload = response("gw_lab_1", "0f8c2a4b6d1e3f50");

        assert!(
            pending
                .deliver("discover/gw_lab_1/response", &payload)
                .await
        );
        assert!(
            !pending
                .deliver("discover/gw_lab_1/response", &payload)
                .await,
            "a gateway that published twice must not overwrite what the caller is reading"
        );
        assert!(ticket.wait(Duration::from_secs(1)).await.is_some());
    }

    #[tokio::test]
    async fn an_id_already_outstanding_is_not_registered_twice() {
        let pending = Arc::new(Pending::default());
        let _first = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();
        assert!(
            pending
                .register("0f8c2a4b6d1e3f50", "gw_lab_1")
                .await
                .is_none(),
            "replacing the waiter would hand the second caller the first's answer"
        );
    }

    /// Dropping a ticket stops the wait. Without it, every timed-out browse
    /// would leave a map entry behind for the life of the process.
    #[tokio::test]
    async fn a_finished_browse_leaves_nothing_behind() {
        let pending = Arc::new(Pending::default());
        {
            let mut ticket = pending
                .register("0f8c2a4b6d1e3f50", "gw_lab_1")
                .await
                .unwrap();
            assert_eq!(pending.outstanding().await, 1);
            assert!(
                ticket.wait(Duration::from_millis(20)).await.is_none(),
                "nothing answered"
            );
        }
        // The removal is spawned, so it lands on the next scheduler pass.
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            pending.outstanding().await,
            0,
            "a timed-out browse must not hold its slot; the next one with that \
             id would be refused as a duplicate"
        );
    }

    #[tokio::test]
    async fn noise_on_the_response_filter_is_dropped() {
        let pending = Arc::new(Pending::default());
        let _ticket = pending
            .register("0f8c2a4b6d1e3f50", "gw_lab_1")
            .await
            .unwrap();

        for (topic, payload) in [
            ("discover/gw_lab_1/response", b"{not json".to_vec()),
            (
                "config/gw_lab_1/reported",
                response("gw_lab_1", "0f8c2a4b6d1e3f50"),
            ),
            (
                "discover/gw_lab_1/response",
                serde_json::to_vec(&json!({"gateway_id": "gw_lab_1"})).unwrap(),
            ),
            (
                "discover/gw_lab_1/response",
                response("gw_lab_1", "an-id-nobody-asked-for"),
            ),
        ] {
            assert!(
                !pending.deliver(topic, &payload).await,
                "{topic} with that payload must not be delivered to anybody"
            );
        }
        assert_eq!(
            pending.outstanding().await,
            1,
            "and the real browse is still waiting"
        );
    }

    /// The three bounds are nested on purpose: the gateway's budget fires
    /// before this service's wait, so a slow browse is cut short by the one
    /// party that can explain why.
    #[test]
    fn the_wait_outlasts_the_gateways_own_budget() {
        const GATEWAY_BUDGET: Duration = Duration::from_secs(20);
        assert!(
            ANSWER_WITHIN > GATEWAY_BUDGET,
            "this service gives up after {ANSWER_WITHIN:?} but the gateway browses \
             for up to {GATEWAY_BUDGET:?}; every slow browse would be reported as \
             no answer even though one was coming"
        );
    }
}
