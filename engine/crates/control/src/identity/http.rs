//! First-run setup, signing in and out, and who the caller is.

use std::sync::{Arc, OnceLock};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{Duration, Utc};
use modelling::schema::{self, Action, Audit, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::role::permissions;
use super::secret::{self, SecretError};
use super::store::{self, normalise_email, StoreError, User};
use super::throttle::Instant;
use super::{authenticate, cookie, Principal, Who};
use crate::http::AppState;
use crate::metrics::{self, Id};

pub(crate) fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub(crate) fn unavailable(e: impl std::fmt::Display) -> Response {
    tracing::error!(error = %e, "identity request failed");
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the database did not answer",
    )
}

/// The longest email accepted anywhere: RFC 5321's path limit. A longer one
/// is refused before it reaches the store, a hash or the audit trail.
pub(crate) const MAX_EMAIL: usize = 254;

pub(crate) fn email_too_long(email: &str) -> Option<Response> {
    (email.chars().count() > MAX_EMAIL).then(|| {
        error(
            StatusCode::BAD_REQUEST,
            &format!("an email has at most {MAX_EMAIL} characters"),
        )
    })
}

/// Parses a JSON body into `T`, or a 400 saying the body would not read.
///
/// Only `application/json` is read, and anything else is 415. That is what
/// keeps another web site out: a page can send a cross-origin `text/plain`
/// POST without asking, but `application/json` needs a CORS preflight, which
/// this API never grants. Setup and sign-in carry no cookie, so `SameSite`
/// cannot protect them; this does.
pub(crate) fn body<T: for<'de> Deserialize<'de>>(
    headers: &HeaderMap,
    bytes: &Bytes,
) -> Result<T, Response> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send the body as application/json",
        ));
    }
    serde_json::from_slice(bytes).map_err(|e| {
        error(
            StatusCode::BAD_REQUEST,
            &format!("the body is not valid: {e}"),
        )
    })
}

/// Writes one identity event to `control_audit`. The document is always
/// built by the caller from named fields -- never the request body -- so a
/// password cannot reach the trail by being part of what was sent.
pub(crate) async fn audit(
    s: &AppState,
    action: Action,
    subject: &str,
    outcome: Outcome,
    detail: &str,
    actor: &str,
    document: &Value,
) {
    let a = Audit {
        actor,
        document: Some(document),
    };
    if let Err(e) = schema::record(&s.db, action, subject, outcome, Some(detail), Some(&a)).await {
        metrics::inc(&s.figures, Id::AuditWriteFailures);
        tracing::error!(error = %e, "the audit row could not be written");
    }
}

/// Argon2 is deliberately slow; it runs off the async workers.
pub(crate) async fn hash(password: String) -> Result<String, Response> {
    match tokio::task::spawn_blocking(move || secret::hash_password(&password)).await {
        Ok(Ok(h)) => Ok(h),
        Ok(Err(SecretError::TooShort)) => Err(error(
            StatusCode::BAD_REQUEST,
            &format!(
                "a password needs at least {} characters",
                secret::MIN_PASSWORD_LEN
            ),
        )),
        Ok(Err(e)) => Err(unavailable(e)),
        Err(e) => Err(unavailable(e)),
    }
}

async fn verify(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || secret::verify_password(&password, &hash))
        .await
        .unwrap_or(false)
}

/// A hash no password matches, checked when the email is unknown so that a
/// wrong email costs the same time as a wrong password.
fn decoy() -> &'static str {
    static DECOY: OnceLock<String> = OnceLock::new();
    DECOY.get_or_init(|| {
        secret::hash_password(&secret::new_secret()).expect("hashing a random secret")
    })
}

pub(crate) fn me_body(p: &Principal) -> Value {
    let perms: Vec<&str> = permissions(p.role()).iter().map(|x| x.as_str()).collect();
    match &p.who {
        Who::User(u) => json!({
            "id": u.id, "email": u.email, "name": u.name, "role": u.role.as_str(),
            "permissions": perms, "kind": "user",
        }),
        Who::Token(t) => json!({
            "id": t.id, "email": null, "name": t.name, "role": t.role.as_str(),
            "permissions": perms, "kind": "token",
        }),
        Who::Bootstrap => json!({
            "id": null, "email": null, "name": "bootstrap", "role": p.role().as_str(),
            "permissions": perms, "kind": "token",
        }),
    }
}

/// Opens a session for `u` and returns the `Set-Cookie` value carrying it.
async fn open_session(s: &AppState, u: &User) -> Result<header::HeaderValue, Response> {
    let secret = secret::new_secret();
    let expires = Utc::now() + Duration::hours(cookie::LIFETIME_HOURS);
    store::create_session(&s.db, u.id, &secret::digest(&secret), expires)
        .await
        .map_err(unavailable)?;
    Ok(cookie::set(&secret, s.secure_cookies))
}

pub async fn get_setup(State(s): State<Arc<AppState>>) -> Response {
    match store::setup_needed(&s.db).await {
        Ok(needed) => Json(json!({ "needed": needed })).into_response(),
        Err(e) => unavailable(e),
    }
}

#[derive(Deserialize)]
struct SetupBody {
    email: String,
    name: String,
    password: String,
}

/// The first administrator, open to whoever reaches the console first, as
/// MaestroHub's own first run is. Once anyone exists it answers 409.
pub async fn post_setup(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: SetupBody = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Some(r) = email_too_long(&b.email) {
        return r;
    }
    let (email, name) = (normalise_email(&b.email), b.name.trim().to_string());
    if email.is_empty() || name.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "an email and a name are both required",
        );
    }
    match store::setup_needed(&s.db).await {
        Ok(true) => {}
        Ok(false) => return error(StatusCode::CONFLICT, "setup is already complete"),
        Err(e) => return unavailable(e),
    }
    let hashed = match hash(b.password).await {
        Ok(h) => h,
        Err(r) => return r,
    };
    let u = match store::create_first_admin(&s.db, &email, &name, &hashed).await {
        Ok(u) => u,
        Err(StoreError::Duplicate) => {
            return error(StatusCode::CONFLICT, "setup is already complete")
        }
        Err(e) => return unavailable(e),
    };
    let set = match open_session(&s, &u).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let _ = store::note_sign_in(&s.db, u.id).await;
    let p = Principal::new(Who::User(u));
    let doc = json!({ "email": email });
    audit(
        &s,
        Action::Setup,
        &email,
        Outcome::Accepted,
        "the first administrator",
        p.actor(),
        &doc,
    )
    .await;
    (
        StatusCode::CREATED,
        [(header::SET_COOKIE, set)],
        Json(me_body(&p)),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SignInBody {
    email: String,
    password: String,
}

const INVALID: &str = "invalid email or password";

pub async fn post_session(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let b: SignInBody = match body(&headers, &bytes) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Some(r) = email_too_long(&b.email) {
        return r;
    }
    let email = normalise_email(&b.email);
    let doc = json!({ "email": email });
    // The attempt is counted as a failure before it is checked, in the same
    // lock as the check, so concurrent guesses cannot all slip in before any
    // of them is counted; a success clears it. A throttled attempt writes no
    // audit row: only the checked ones are recorded, so the throttle also
    // bounds what an anonymous caller can add to the trail per email.
    let reserved = s
        .throttle
        .lock()
        .expect("the throttle lock")
        .reserve(&email, Instant::now());
    if !reserved {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "too many attempts, try again later",
        );
    }
    let found = match store::password_hash_for(&s.db, &email).await {
        Ok(f) => f,
        Err(e) => return unavailable(e),
    };
    let (user, ok) = match found {
        Some((u, h)) => {
            let ok = verify(b.password, h).await && !u.disabled;
            (Some(u), ok)
        }
        None => {
            verify(b.password, decoy().to_string()).await;
            (None, false)
        }
    };
    let Some(u) = user.filter(|_| ok) else {
        audit(
            &s,
            Action::SignIn,
            &email,
            Outcome::Refused,
            INVALID,
            "anonymous",
            &doc,
        )
        .await;
        return error(StatusCode::UNAUTHORIZED, INVALID);
    };
    s.throttle
        .lock()
        .expect("the throttle lock")
        .succeeded(&email);
    let set = match open_session(&s, &u).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let _ = store::note_sign_in(&s.db, u.id).await;
    let p = Principal::new(Who::User(u));
    audit(
        &s,
        Action::SignIn,
        &email,
        Outcome::Accepted,
        "signed in",
        p.actor(),
        &doc,
    )
    .await;
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, set)]).into_response()
}

/// Ends the session the cookie names, if any, and clears the cookie. Needs no
/// credential: signing out of a session that has already ended is not an
/// error, and the browser should forget the cookie either way.
pub async fn delete_session(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Some(secret) = cookie::session_from(&headers) {
        if let Err(e) = store::delete_session(&s.db, &secret::digest(&secret)).await {
            return unavailable(e);
        }
    }
    (
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie::clear(s.secure_cookies))],
    )
        .into_response()
}

pub async fn get_me(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    match authenticate(&headers, &s).await {
        Ok(p) => Json(me_body(&p)).into_response(),
        Err(r) => r,
    }
}
