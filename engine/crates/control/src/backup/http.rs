//! `/v1/backup`: made by an administrator, and put back at the first screen of
//! an empty install, where nobody can sign in yet.

use std::sync::Arc;

use axum::body::{to_bytes, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use modelling::schema::{Action, Audit, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::store::{self, Refused};
use super::{Contents, File, Unreadable};
use crate::http::AppState;
use crate::identity::http::{body, error};
use crate::identity::secret::MIN_PASSWORD_LEN;
use crate::identity::Principal;
use crate::metrics::{self, Id};

/// The most a backup may be on its way back. `deploy/web/nginx.conf` says the
/// same.
const LARGEST: usize = 200 * 1024 * 1024;

fn failed(why: String) -> Response {
    tracing::error!(error = %why, "a backup could not be made or restored");
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the database could not do this just now; nothing was changed",
    )
}

async fn record(s: &AppState, action: Action, actor: &str, document: Value) {
    let audit = Audit {
        actor,
        document: Some(&document),
    };
    let done = modelling::schema::record(
        &s.db,
        action,
        "backup",
        Outcome::Accepted,
        None,
        Some(&audit),
    )
    .await;
    if let Err(e) = done {
        tracing::error!(error = %e, "the audit trail could not be written");
    }
}

/// When the last one was made.
pub async fn last(State(s): State<Arc<AppState>>) -> Response {
    let row =
        s.db.query_one(
            "SELECT max(at) FROM control_audit
              WHERE action = 'backup_create' AND outcome = 'accepted'",
            &[],
        )
        .await;
    match row {
        Ok(row) => {
            let at: Option<DateTime<Utc>> = row.get(0);
            Json(json!({ "last": at.map(|at| at.to_rfc3339()) })).into_response()
        }
        Err(e) => failed(e.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct New {
    passphrase: String,
}

pub async fn create(
    State(s): State<Arc<AppState>>,
    Extension(p): Extension<Principal>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let New { passphrase } = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(refused) => return refused,
    };
    if passphrase.chars().count() < MIN_PASSWORD_LEN {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("a passphrase has at least {MIN_PASSWORD_LEN} characters"),
        );
    }
    let keep_days = match crate::storage::read(&s.db).await {
        Ok(storage) => storage.keep_days,
        Err(e) => return failed(e.to_string()),
    };
    let (tables, sequences) = match s.transactions.dump().await {
        Ok(dumped) => dumped,
        Err(why) => return failed(why),
    };
    let contents = Contents {
        site: s.site.clone(),
        password_key: s.sealer.as_ref().map(|key| key.text().to_string()),
        keep_days,
        tables,
        sequences,
    };
    let now = Utc::now();
    let made_at = now.to_rfc3339();
    // Deriving the key is slow on purpose.
    let file =
        tokio::task::spawn_blocking(move || super::seal(&contents, &passphrase, &made_at)).await;
    let file = match file {
        Ok(file) => file,
        Err(e) => return failed(e.to_string()),
    };
    // Said now, and not on the day it is needed. The margin is for what a
    // restore sends around the file.
    let size = serde_json::to_vec(&file).map_or(usize::MAX, |f| f.len());
    if size > LARGEST - 1024 * 1024 {
        return unfit(&format!(
            "the backup would be {} MB, and a restore takes at most 200 MB",
            size / (1024 * 1024)
        ));
    }
    metrics::inc(&s.figures, Id::WritesAccepted);
    record(
        &s,
        Action::BackupCreate,
        p.actor(),
        json!({ "made_at": file.made_at }),
    )
    .await;
    let name = format!(
        "attachment; filename=\"backup-{}.unsbackup\"",
        now.format("%Y-%m-%d")
    );
    (
        [
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::CONTENT_DISPOSITION, name),
        ],
        Json(file),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    passphrase: String,
    backup: File,
}

fn taken() -> Response {
    error(
        StatusCode::CONFLICT,
        "a backup can only be restored into an install with nothing in it yet",
    )
}

fn unfit(words: &str) -> Response {
    error(StatusCode::UNPROCESSABLE_ENTITY, words)
}

pub async fn restore(State(s): State<Arc<AppState>>, request: Request) -> Response {
    // Before the body is read: nobody signs in to reach this, and an install
    // that is in use takes nothing from a stranger.
    match store::occupied(&s.db).await {
        Ok(false) => {}
        Ok(true) => return taken(),
        Err(e) => return failed(e.to_string()),
    }
    match crate::identity::store::setup_needed(&s.db).await {
        Ok(true) => {}
        Ok(false) => return taken(),
        Err(e) => return failed(format!("{e:?}")),
    }
    let headers = request.headers().clone();
    let Ok(bytes) = to_bytes(request.into_body(), LARGEST).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "a backup is at most 200 MB");
    };
    let Restore { passphrase, backup } = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(refused) => return refused,
    };
    let made_at = backup.made_at.clone();
    let opened = tokio::task::spawn_blocking(move || super::open(&backup, &passphrase)).await;
    let contents = match opened {
        Ok(Ok(contents)) => contents,
        Ok(Err(why)) => return unfit(Unreadable::words(&why)),
        Err(e) => return failed(e.to_string()),
    };
    if contents.site != s.site {
        return unfit(&format!(
            "this backup is of the site {:?} and this install is {:?}; set SITE to the same and \
             start it again",
            contents.site, s.site
        ));
    }
    let keep_days = contents.keep_days;
    let count = |table: &str| contents.tables.get(table).map_or(0, Vec::len);
    let restored = json!({
        "people": count("users"),
        "devices": count("connections"),
        "destinations": count("destinations"),
        "alarm_rules": count("alarm_rules"),
    });
    // On its own task: a caller that goes away must not leave the transaction
    // half way.
    let task = {
        let s = Arc::clone(&s);
        tokio::spawn(async move { s.transactions.restore(contents, s.sealer.as_ref()).await })
    };
    let mut todo = match task.await {
        Ok(Ok(todo)) => todo,
        Ok(Err(Refused::Occupied)) => return taken(),
        Ok(Err(Refused::File(why))) => return unfit(&why),
        Ok(Err(Refused::Failed(why))) => return failed(why),
        Err(e) => return failed(e.to_string()),
    };
    let by = "restore";
    // After the rest, and by itself: a setting of the database, not a row.
    let audit = Audit {
        actor: by,
        document: None,
    };
    if keep_days.is_some() {
        if let Err(e) = s.transactions.keep_readings(keep_days, &audit).await {
            tracing::error!(error = %e, "how long readings are kept could not be restored");
            todo.push("set how long readings are kept, under Admin".to_string());
        }
    }
    metrics::inc(&s.figures, Id::WritesAccepted);
    record(&s, Action::BackupRestore, by, json!({ "made_at": made_at })).await;
    Json(json!({ "restored": restored, "todo": todo })).into_response()
}
