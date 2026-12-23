//! Who is calling, and what they may do.
//!
//! People sign in with an email and a password and carry a session cookie;
//! integrations carry an API token; `CONTROL_API_TOKEN` survives as the
//! bootstrap credential for scripts and break-glass. Each resolves to a
//! `Principal`, and each handler names the one `Permission` it needs.

// The `Err` here is the refusal itself, an axum `Response` the handler returns
// as it stands. Boxing it would add an unboxing to every caller to save moving
// 128 bytes on a request about to make a database round trip.
#![allow(clippy::result_large_err)]

pub mod admin;
pub mod cookie;
pub mod http;
pub mod role;
pub mod secret;
pub mod store;
pub mod throttle;

use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde_json::json;

use crate::auth::bearer_ok;
use crate::http::AppState;
use crate::metrics::{self, Id};
use role::{grants, Permission, Role};
use store::{ApiToken, User};

#[derive(Debug, Clone)]
pub enum Who {
    User(User),
    Token(ApiToken),
    /// `CONTROL_API_TOKEN`: scripts, the e2e suite, and break-glass.
    Bootstrap,
}

/// The caller, resolved once per request with their role as it is *now*.
#[derive(Debug, Clone)]
pub struct Principal {
    pub who: Who,
    actor: String,
}

impl Principal {
    pub fn new(who: Who) -> Self {
        let actor = match &who {
            Who::User(u) => format!("user:{}:{}", u.id, u.email),
            Who::Token(t) => format!("token:{}", t.name),
            Who::Bootstrap => "token:bootstrap".to_string(),
        };
        Principal { who, actor }
    }

    pub fn role(&self) -> Role {
        match &self.who {
            Who::User(u) => u.role,
            Who::Token(t) => t.role,
            Who::Bootstrap => Role::Admin,
        }
    }

    /// What `control_audit.actor` records.
    pub fn actor(&self) -> &str {
        &self.actor
    }
}

fn unauthorised() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        Json(json!({"error": "sign in, or send a bearer token"})),
    )
        .into_response()
}

/// The session cookie first, then a bearer token: the bootstrap token, then
/// an API token. Anything else is 401, and counted -- a credential that stops
/// working is the first thing to look at when a console stops working.
pub async fn authenticate(headers: &HeaderMap, s: &AppState) -> Result<Principal, Response> {
    match resolve(headers, s).await {
        Ok(Some(p)) => Ok(p),
        Ok(None) => {
            metrics::inc(&s.figures, Id::Unauthorised);
            Err(unauthorised())
        }
        Err(e) => {
            tracing::error!(error = %e, "identity lookup failed");
            Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "the database did not answer"})),
            )
                .into_response())
        }
    }
}

async fn resolve(
    headers: &HeaderMap,
    s: &AppState,
) -> Result<Option<Principal>, store::StoreError> {
    if let Some(session) = cookie::session_from(headers) {
        if let Some(u) =
            store::user_for_session(&s.db, &secret::digest(&session), Utc::now()).await?
        {
            return Ok(Some(Principal::new(Who::User(u))));
        }
    }
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if bearer_ok(auth, &s.token) {
        return Ok(Some(Principal::new(Who::Bootstrap)));
    }
    if let Some(given) = auth.and_then(|h| h.strip_prefix("Bearer ")) {
        if !given.is_empty() {
            if let Some(t) = store::token_for(&s.db, &secret::digest(given)).await? {
                return Ok(Some(Principal::new(Who::Token(t))));
            }
        }
    }
    Ok(None)
}

/// 403 naming the role and the permission it lacks, so a refusal on screen
/// says what to ask an administrator for.
pub fn require(p: &Principal, perm: Permission) -> Result<(), Response> {
    if grants(p.role(), perm) {
        return Ok(());
    }
    Err((
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": format!("your role ({}) cannot {}", p.role().as_str(), perm.as_str())
        })),
    )
        .into_response())
}

/// `authenticate` then `require`, for the handlers that need nothing else.
pub async fn guard(
    headers: &HeaderMap,
    s: &AppState,
    perm: Permission,
) -> Result<Principal, Response> {
    let p = authenticate(headers, s).await?;
    require(&p, perm)?;
    Ok(p)
}
