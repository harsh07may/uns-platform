//! The model write path: drafts, activation, deletion.
//!
//! Thin, like the read handlers: each one gathers, calls `modelling`, and
//! serialises. Nothing here decides what a valid model is, what is reachable,
//! or what the lifecycle allows -- `modelling::model::validate`,
//! `modelling::reach::check` and `modelling::schema`'s operations do, and are
//! called rather than reimplemented. A second implementation that drifted
//! would make "the API accepted it" and "the engine will run it" two different
//! questions, which is the first thing this layer must not become.
//!
//! What *is* decided here is HTTP: which status a refusal is, and what the
//! body says. Those are in pure functions below rather than inside the
//! handlers, so they can be tested without a socket or a database.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use modelling::model::{Model, ModelError};
use modelling::reach::{self, Finding};
use modelling::schema;

use crate::auth::bearer_ok;
use crate::http::AppState;

/// The HTTP status a lifecycle refusal deserves.
///
/// `422` rather than `400` for an invalid model: the body parsed and was
/// understood, and what is wrong with it is semantic. A console showing
/// `problems` under the field they belong to needs to know the difference,
/// because a `400` means "I could not read this" and there is nothing to show.
pub fn status_for(e: &ModelError) -> StatusCode {
    match e {
        ModelError::Invalid { .. } => StatusCode::UNPROCESSABLE_ENTITY,
        ModelError::NoSuchRevision { .. } => StatusCode::NOT_FOUND,
        ModelError::RevisionExists { .. }
        | ModelError::WrongState { .. }
        | ModelError::LostTheActiveSlot { .. } => StatusCode::CONFLICT,
        // Json here is a document this service built, not one a caller sent:
        // a caller's bad JSON is handled before `modelling` sees it.
        ModelError::Database(_)
        | ModelError::Json(_)
        | ModelError::Io { .. }
        | ModelError::Corrupt { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// The body for a lifecycle refusal.
///
/// Every variant's own `Display` is the message, so the text an operator reads
/// in the console is the text in the engine's log. `problems` is lifted out as
/// an array because a console lists them, and parsing them back out of a
/// newline-joined string would be the kind of thing that works until a problem
/// contains a newline.
pub fn error_body(e: &ModelError) -> Value {
    let mut body = json!({ "error": e.to_string() });
    match e {
        ModelError::Invalid { revision, problems } => {
            body["revision"] = json!(revision);
            body["problems"] = json!(problems);
        }
        ModelError::RevisionExists { revision, state } => {
            body["revision"] = json!(revision);
            body["state"] = json!(state);
        }
        ModelError::WrongState {
            revision,
            state,
            wanted,
            ..
        } => {
            body["revision"] = json!(revision);
            body["state"] = json!(state);
            body["wanted"] = json!(wanted);
        }
        ModelError::NoSuchRevision { revision } => body["revision"] = json!(revision),
        ModelError::LostTheActiveSlot { root } => body["root"] = json!(root),
        // A database or encoding failure is the service's problem, not the
        // caller's, and its message can name tables and columns. The log gets
        // the detail; the caller gets that something failed.
        ModelError::Database(_)
        | ModelError::Json(_)
        | ModelError::Io { .. }
        | ModelError::Corrupt { .. } => {
            body = json!({ "error": "the database did not answer" });
        }
    }
    body
}

/// One reachability finding, on the wire.
///
/// `kind` is a stable machine-readable slug and the rest is the finding's own
/// fields, so a console can group by kind, point at the attribute, and show
/// the sentence. `message` is the human form; nothing parses it.
pub fn finding_json(f: &Finding) -> Value {
    let mut body = match f {
        Finding::GatewayNotConfigured { attr, gateway } => json!({
            "kind": "gateway_not_configured", "attr": attr, "gateway": gateway,
            "message": format!(
                "no configuration is published for gateway {gateway:?}, \
                 so nothing collects for this attribute yet"
            ),
        }),
        Finding::GatewayIdMismatch {
            attr,
            gateway,
            declared,
        } => json!({
            "kind": "gateway_id_mismatch", "attr": attr, "gateway": gateway,
            "declared": declared,
            "message": format!(
                "the configuration retained for {gateway:?} is addressed to {declared:?}, \
                 which that gateway refuses outright -- so it is collecting nothing at all"
            ),
        }),
        Finding::SourceNotConfigured {
            attr,
            gateway,
            source,
        } => json!({
            "kind": "source_not_configured", "attr": attr, "gateway": gateway,
            "source": source,
            "message": format!("gateway {gateway:?} has no source {source:?}"),
        }),
        Finding::TagNotCollected {
            attr,
            gateway,
            source,
            raw_topic,
        } => json!({
            "kind": "tag_not_collected", "attr": attr, "gateway": gateway,
            "source": source, "raw_topic": raw_topic,
            "message": format!(
                "{gateway}/{source} does not collect this tag, so {raw_topic} \
                 is never published and this attribute will never have a value"
            ),
        }),
        Finding::ProtocolUnknown {
            attr,
            gateway,
            source,
            protocol,
        } => json!({
            "kind": "protocol_unknown", "attr": attr, "gateway": gateway,
            "source": source, "protocol": protocol,
            "message": format!(
                "{gateway}/{source} speaks {protocol:?}, which this build does not know, \
                 so whether it collects this tag could not be checked"
            ),
        }),
        Finding::RootNotWritable { root, writable } => json!({
            "kind": "root_not_writable", "root": root, "writable": writable,
            "message": format!(
                "the engine may only publish under {}, so a model rooted at {root} \
                 would compute values the broker then refuses",
                writable.join(", ")
            ),
        }),
        Finding::TopicCollision {
            path,
            revision,
            root,
        } => json!({
            "kind": "topic_collision", "path": path, "revision": revision, "root": root,
            "message": format!(
                "{path} is already published by revision {revision} of {root}; \
                 two models on one topic each keep their own seq, so stored history \
                 would silently lose one of them"
            ),
        }),
    };
    body["refuses"] = json!(f.refuses());
    body
}

/// What activation costs a model that carries KPIs.
///
/// The engine adopts an activation by restarting, `engine_checkpoints` is keyed
/// on the revision string, and a newly activated revision therefore finds no
/// checkpoint: its window accumulators start empty. For a model with no KPIs
/// that is invisible -- the next reading publishes and is stored. For a model
/// with KPIs the current window's figures restart, and saying nothing about
/// that would be the engine quietly publishing a discontinuity.
///
/// This API states the cost rather than solving it. The fix belongs with
/// keying checkpoints on `root`, which is §8.1 of the design and waits until
/// KPIs matter.
pub fn kpi_restart_warning(model: &Model) -> Option<Value> {
    if model.kpis.is_empty() {
        return None;
    }
    let topics: Vec<&str> = model.kpis.iter().map(|k| k.path.as_str()).collect();
    Some(json!({
        "kind": "kpi_window_restarts",
        "refuses": false,
        "paths": topics,
        "message": format!(
            "the engine adopts this on its next start, and a newly activated revision \
             has no checkpoint, so the current window of these {} kpi(s) restarts from \
             empty rather than carrying on",
            topics.len()
        ),
    }))
}

/// `true` when at least one finding must block the write.
pub fn any_refusal(findings: &[Finding]) -> bool {
    findings.iter().any(Finding::refuses)
}

pub(crate) fn unauthorised() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        axum::Json(json!({"error": "a bearer token is required"})),
    )
        .into_response()
}

pub(crate) fn authorised(headers: &HeaderMap, state: &AppState) -> bool {
    bearer_ok(
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()),
        &state.token,
    )
}

fn refused(e: &ModelError) -> Response {
    if status_for(e) == StatusCode::INTERNAL_SERVER_ERROR {
        tracing::error!(error = %e, "the model write path failed");
    }
    (status_for(e), axum::Json(error_body(e))).into_response()
}

/// Parses a request body as a model document.
///
/// `Model::from_json` rather than axum's `Json` extractor, so the message is
/// the one the engine gives for the same document in a file -- and so
/// `deny_unknown_fields` is enforced here, which is how a typo in a field name
/// becomes an error instead of a silently dropped setting.
fn parse(body: &Bytes) -> Result<Model, String> {
    let text = std::str::from_utf8(body).map_err(|e| format!("the body is not UTF-8: {e}"))?;
    Model::from_json(text).map_err(|e| e.to_string())
}

/// The reachability findings for one model, against the stack as it stands.
async fn findings(state: &AppState, model: &Model) -> Result<Vec<Finding>, ModelError> {
    let active = schema::load_models(&state.db).await?;
    let configs = state.cache.read().await.desired.clone();
    Ok(reach::check(
        model,
        &active,
        &configs,
        &state.writable_roots,
    ))
}

fn warnings(findings: &[Finding]) -> Vec<Value> {
    findings
        .iter()
        .filter(|f| !f.refuses())
        .map(finding_json)
        .collect()
}

fn refusals(findings: &[Finding]) -> Vec<Value> {
    findings
        .iter()
        .filter(|f| f.refuses())
        .map(finding_json)
        .collect()
}

pub async fn lines(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    let lines = match schema::lines(&s.db).await {
        Ok(v) => v,
        Err(e) => return refused(&e),
    };
    let body: Vec<Value> = lines
        .iter()
        .map(|l| {
            json!({
                "root": l.root,
                "active": l.active().map(|r| r.revision.clone()),
                "revisions": l.revisions.iter().map(|r| json!({
                    "revision": r.revision,
                    "state": r.state,
                    "created_at": r.created_at.to_rfc3339(),
                    "activated_at": r.activated_at.map(|t| t.to_rfc3339()),
                    "created_by": r.created_by,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    (
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(json!({ "lines": body })),
    )
        .into_response()
}

/// The stored document, in the shape `model.schema.json` describes, so that
/// what comes out of here can be edited and posted back.
pub async fn get_model(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(revision): Path<String>,
) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    match schema::load_model(&s.db, &revision).await {
        Ok(Some(model)) => (
            [(header::CACHE_CONTROL, "no-store")],
            axum::Json(serde_json::to_value(&model).unwrap_or(Value::Null)),
        )
            .into_response(),
        Ok(None) => refused(&ModelError::NoSuchRevision { revision }),
        Err(e) => refused(&e),
    }
}

/// Validates a submitted document without writing anything.
///
/// For an editor checking as someone types, which is why it takes a document
/// rather than a stored revision: the model being written does not exist yet.
/// A document that will not even parse is an answer, not a failure, so this
/// returns `200` with `valid: false` either way and reserves non-2xx for the
/// request being wrong about something other than the model.
pub async fn validate_model(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    let model = match parse(&body) {
        Ok(m) => m,
        Err(problem) => {
            return axum::Json(json!({ "valid": false, "problems": [problem] })).into_response();
        }
    };
    if let Err(problems) = modelling::model::validate(&model) {
        return axum::Json(json!({
            "valid": false,
            "revision": model.revision,
            "problems": problems,
        }))
        .into_response();
    }
    let found = match findings(&s, &model).await {
        Ok(f) => f,
        Err(e) => return refused(&e),
    };
    axum::Json(json!({
        "valid": true,
        "revision": model.revision,
        "root": model.root,
        "problems": [],
        "warnings": warnings(&found),
        "refusals": refusals(&found),
    }))
    .into_response()
}

/// Writes a draft.
///
/// Reachability is reported, not enforced: a draft publishes nothing, so even
/// a topic collision is only a problem at activation -- and writing a draft is
/// a reasonable way to start fixing one. The refusals come back in the
/// response so a console can show the activation that will be refused before
/// anyone tries it.
pub async fn post_model(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    let model = match parse(&body) {
        Ok(m) => m,
        Err(problem) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({ "error": problem })),
            )
                .into_response();
        }
    };

    if let Err(e) = schema::store_draft(&s.db, &model, None).await {
        return refused(&e);
    }
    let found = match findings(&s, &model).await {
        Ok(f) => f,
        Err(e) => return refused(&e),
    };
    (
        StatusCode::CREATED,
        axum::Json(json!({
            "revision": model.revision,
            "root": model.root,
            "state": "draft",
            "warnings": warnings(&found),
            "refusals": refusals(&found),
        })),
    )
        .into_response()
}

/// Activates a revision, retiring whichever revision of its line was running.
///
/// This is where a topic collision refuses rather than warns: from here on
/// both models would publish, each with its own `seq`, and the historian's
/// dedup would drop one of them silently.
pub async fn activate_model(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(revision): Path<String>,
) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    let model = match schema::load_model(&s.db, &revision).await {
        Ok(Some(m)) => m,
        Ok(None) => return refused(&ModelError::NoSuchRevision { revision }),
        Err(e) => return refused(&e),
    };
    let found = match findings(&s, &model).await {
        Ok(f) => f,
        Err(e) => return refused(&e),
    };
    if any_refusal(&found) {
        return (
            StatusCode::CONFLICT,
            axum::Json(json!({
                "error": "activating this revision would publish to a topic another \
                          line's active model already publishes",
                "revision": revision,
                "refusals": refusals(&found),
                "warnings": warnings(&found),
            })),
        )
            .into_response();
    }

    let done = match schema::activate(&s.db, &revision, None).await {
        Ok(d) => d,
        Err(e) => return refused(&e),
    };
    let mut notes = warnings(&found);
    notes.extend(kpi_restart_warning(&model));
    axum::Json(json!({
        "revision": revision,
        "root": done.root,
        "retired": done.retired,
        "already_active": done.already_active,
        "adopted": "on the engine's next start",
        "warnings": notes,
    }))
    .into_response()
}

pub async fn delete_model(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(revision): Path<String>,
) -> Response {
    if !authorised(&headers, &s) {
        return unauthorised();
    }
    match schema::delete_draft(&s.db, &revision).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refused(&e),
    }
}
