//! `/v1/bundle`: the setup out as one file, and back in.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use modelling::schema::{Action, Audit, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Bundle, Item, Parts, Status, FORMAT};
use crate::connections::{store as connections, DEFAULT_RUNTIME};
use crate::http::AppState;
use crate::identity::http::{body, error};
use crate::identity::Principal;
use crate::metrics::{self, Id};

const EVERYTHING: &str = "connections,lines,integrations,alarms";

fn failed(why: String) -> Response {
    tracing::error!(error = %why, "a setup could not be read or written");
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the database could not do this just now; nothing was changed",
    )
}

async fn record(s: &AppState, action: Action, subject: &str, p: &Principal, document: Value) {
    let audit = Audit {
        actor: p.actor(),
        document: Some(&document),
    };
    let done = modelling::schema::record(
        &s.db,
        action,
        subject,
        Outcome::Accepted,
        None,
        Some(&audit),
    )
    .await;
    if let Err(e) = done {
        tracing::error!(error = %e, "the audit trail could not be written");
    }
}

#[derive(Deserialize)]
pub struct Which {
    what: Option<String>,
}

pub async fn export(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    Query(q): Query<Which>,
) -> Response {
    let what = q.what.unwrap_or_else(|| EVERYTHING.to_string());
    let Some(parts) = Parts::parse(&what) else {
        return error(
            StatusCode::BAD_REQUEST,
            "what is any of connections, lines, integrations and alarms",
        );
    };
    let bundle = match s.transactions.export_bundle(&s.site, parts).await {
        Ok(b) => b,
        Err(why) => return failed(why),
    };
    record(&s, Action::BundleExport, &what, &p, json!({ "what": what })).await;
    ([(header::CACHE_CONTROL, "no-store")], Json(bundle)).into_response()
}

fn readable(b: &Bundle) -> Result<(), Box<Response>> {
    if b.format == FORMAT {
        return Ok(());
    }
    Err(Box::new(error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "this file was made by another version of the platform and cannot be read by this one",
    )))
}

fn reply(site: &str, items: &[Item], imported: Option<Vec<&str>>) -> Response {
    let mut reply = json!({ "site": site, "items": items });
    if let Some(imported) = imported {
        reply["imported"] = json!(imported);
    }
    Json(reply).into_response()
}

pub async fn check(State(s): State<Arc<AppState>>, headers: HeaderMap, bytes: Bytes) -> Response {
    let bundle: Bundle = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(refused) => return refused,
    };
    if let Err(refused) = readable(&bundle) {
        return *refused;
    }
    match s.transactions.check_bundle(&bundle, &s.site).await {
        Ok(plan) => reply(&bundle.site, &plan.items, None),
        Err(why) => failed(why),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    bundle: Bundle,
    /// The ids of the items to bring in, as `:check` gave them.
    chosen: BTreeSet<String>,
    /// Those of them that `:check` called new: one that has been added here
    /// since is refused and not written over.
    #[serde(default)]
    as_new: BTreeSet<String>,
}

pub async fn import(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let Import {
        bundle,
        chosen,
        as_new,
    } = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(refused) => return refused,
    };
    if let Err(refused) = readable(&bundle) {
        return *refused;
    }
    // As when a first device is added: what a program was told by hand to read
    // becomes its connections before the new ones join them.
    match connections::import_is_due(&s.db).await {
        Ok(false) => {}
        Ok(true) => {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "this has just started and is still finding out what is already being read; \
                 try again in a few seconds",
            )
        }
        Err(e) => return failed(e.to_string()),
    }
    let runtimes: BTreeSet<&str> = bundle
        .connections
        .iter()
        .map(|c| c.runtime.as_str())
        .chain([DEFAULT_RUNTIME])
        .collect();
    for runtime in runtimes {
        if let Err(e) = crate::connections::publish::adopt(&s, runtime).await {
            return failed(e.to_string());
        }
    }
    // On its own task: a caller that goes away must not leave the transaction
    // half way.
    let task = {
        let (s, by) = (Arc::clone(&s), p.actor().to_string());
        tokio::spawn(async move {
            let plan = s
                .transactions
                .import_bundle(&bundle, &s.site, &chosen, &as_new, &by)
                .await;
            plan.map(|plan| (plan, bundle.site, chosen))
        })
    };
    let (plan, site, chosen) = match task.await {
        Ok(Ok(done)) => done,
        Ok(Err(why)) => return failed(why),
        Err(e) => return failed(e.to_string()),
    };
    metrics::inc(&s.figures, Id::WritesAccepted);
    let imported: Vec<&str> = plan
        .items
        .iter()
        .filter(|i| chosen.contains(&i.id) && matches!(i.status, Status::New | Status::Different))
        .map(|i| i.id.as_str())
        .collect();
    let document = json!({ "site": site, "imported": imported });
    record(&s, Action::BundleImport, "setup", &p, document).await;
    reply(&site, &plan.items, Some(imported))
}
