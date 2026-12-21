//! Administering people and API tokens, and reading the audit trail.
//!
//! There is no email delivery: an administrator creating someone sets a
//! temporary password and tells them, and the person changes it.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use modelling::schema::{Action, Outcome};
use serde::Deserialize;
use serde_json::{json, Value};

use super::http::{audit, body, error, hash, unavailable};
use super::role::{Permission, Role};
use super::secret;
use super::store::{self, normalise_email, ApiToken, StoreError, User};
use super::{authenticate, cookie, guard, require, Who};
use crate::http::AppState;

fn at(t: &DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn user_json(u: &User) -> Value {
    json!({
        "id": u.id, "email": u.email, "name": u.name, "role": u.role.as_str(),
        "disabled": u.disabled, "created_at": at(&u.created_at),
        "last_sign_in": u.last_sign_in.as_ref().map(at),
    })
}

fn token_json(t: &ApiToken) -> Value {
    json!({
        "id": t.id, "name": t.name, "role": t.role.as_str(), "created_by": t.created_by,
        "created_at": at(&t.created_at), "last_used": t.last_used.as_ref().map(at),
        "revoked": t.revoked,
    })
}

fn role_from(s: &str) -> Result<Role, Response> {
    Role::parse(s).ok_or_else(|| {
        error(
            StatusCode::BAD_REQUEST,
            &format!("{s:?} is not a role: admin, editor or viewer"),
        )
    })
}

fn store_failure(e: StoreError) -> Response {
    match e {
        StoreError::Duplicate => error(StatusCode::CONFLICT, "that email already has an account"),
        StoreError::NotFound => error(StatusCode::NOT_FOUND, "no such user"),
        StoreError::LastAdmin => error(StatusCode::CONFLICT, &StoreError::LastAdmin.to_string()),
        StoreError::Db(e) => unavailable(e),
    }
}

macro_rules! try_or {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

pub async fn list_users(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    try_or!(guard(&headers, &s, Permission::UserAdmin).await);
    match store::list_users(&s.db).await {
        Ok(users) => Json(json!({ "users": users.iter().map(user_json).collect::<Vec<_>>() }))
            .into_response(),
        Err(e) => unavailable(e),
    }
}

#[derive(Deserialize)]
struct NewUser {
    email: String,
    name: String,
    role: String,
    password: String,
}

pub async fn create_user(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::UserAdmin).await);
    let b: NewUser = try_or!(body(&headers, &bytes));
    let role = try_or!(role_from(&b.role));
    if let Some(r) = super::http::email_too_long(&b.email) {
        return r;
    }
    let (email, name) = (normalise_email(&b.email), b.name.trim().to_string());
    if email.is_empty() || name.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "an email and a name are both required",
        );
    }
    let hashed = try_or!(hash(b.password).await);
    let doc = json!({ "email": email, "name": name, "role": role.as_str() });
    match store::create_user(&s.db, &email, &name, role, &hashed).await {
        Ok(u) => {
            audit(
                &s,
                Action::UserCreate,
                &email,
                Outcome::Accepted,
                "created",
                p.actor(),
                &doc,
            )
            .await;
            (StatusCode::CREATED, Json(user_json(&u))).into_response()
        }
        Err(e) => {
            let r = store_failure(e);
            audit(
                &s,
                Action::UserCreate,
                &email,
                Outcome::Refused,
                "refused",
                p.actor(),
                &doc,
            )
            .await;
            r
        }
    }
}

#[derive(Deserialize)]
struct UserChange {
    role: Option<String>,
    disabled: Option<bool>,
    name: Option<String>,
}

pub async fn update_user(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::UserAdmin).await);
    let b: UserChange = try_or!(body(&headers, &bytes));
    let role = match b.role.as_deref().map(role_from) {
        Some(Ok(r)) => Some(r),
        Some(Err(r)) => return r,
        None => None,
    };
    let name = b.name.as_deref().map(str::trim);
    if name == Some("") {
        return error(StatusCode::BAD_REQUEST, "a name cannot be empty");
    }
    let doc = json!({ "role": role.map(Role::as_str), "disabled": b.disabled, "name": name });
    let subject = format!("user:{id}");
    match store::update_user(&s.db, id, role, b.disabled, name).await {
        Ok(u) => {
            audit(
                &s,
                Action::UserUpdate,
                &subject,
                Outcome::Accepted,
                "updated",
                p.actor(),
                &doc,
            )
            .await;
            Json(user_json(&u)).into_response()
        }
        Err(e) => {
            let detail = e.to_string();
            let r = store_failure(e);
            audit(
                &s,
                Action::UserUpdate,
                &subject,
                Outcome::Refused,
                &detail,
                p.actor(),
                &doc,
            )
            .await;
            r
        }
    }
}

#[derive(Deserialize)]
struct PasswordChange {
    password: String,
    current: Option<String>,
}

/// An administrator sets anyone else's password. Anyone -- administrators
/// included -- changing their *own* proves the current one first, so a
/// session left open on a shared terminal cannot lock its owner out. Either
/// way every session the account had ends; the person who changed their own
/// gets a fresh one in the reply.
pub async fn set_password(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    bytes: Bytes,
) -> Response {
    let p = try_or!(authenticate(&headers, &s).await);
    let b: PasswordChange = try_or!(body(&headers, &bytes));
    let own = matches!(&p.who, Who::User(u) if u.id == id);
    if own {
        let (_, current_hash) = match store::user_by_id(&s.db, id).await {
            Ok(Some(found)) => found,
            Ok(None) => return error(StatusCode::NOT_FOUND, "no such user"),
            Err(e) => return unavailable(e),
        };
        let given = b.current.unwrap_or_default();
        let ok =
            tokio::task::spawn_blocking(move || secret::verify_password(&given, &current_hash))
                .await
                .unwrap_or(false);
        if !ok {
            return error(StatusCode::FORBIDDEN, "the current password is not right");
        }
    } else {
        try_or!(require(&p, Permission::UserAdmin));
    }
    let hashed = try_or!(hash(b.password).await);
    let subject = format!("user:{id}");
    if let Err(e) = store::set_password(&s.db, id, &hashed).await {
        return store_failure(e);
    }
    let detail = if own {
        "changed their own"
    } else {
        "set by an administrator"
    };
    audit(
        &s,
        Action::PasswordSet,
        &subject,
        Outcome::Accepted,
        detail,
        p.actor(),
        &json!({}),
    )
    .await;
    if !own {
        return StatusCode::NO_CONTENT.into_response();
    }
    let fresh = secret::new_secret();
    let expires = Utc::now() + Duration::hours(cookie::LIFETIME_HOURS);
    if let Err(e) = store::create_session(&s.db, id, &secret::digest(&fresh), expires).await {
        return unavailable(e);
    }
    (
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie::set(&fresh, s.secure_cookies))],
    )
        .into_response()
}

pub async fn list_tokens(State(s): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    try_or!(guard(&headers, &s, Permission::TokenAdmin).await);
    match store::list_tokens(&s.db).await {
        Ok(t) => {
            Json(json!({ "tokens": t.iter().map(token_json).collect::<Vec<_>>() })).into_response()
        }
        Err(e) => unavailable(e),
    }
}

#[derive(Deserialize)]
struct NewToken {
    name: String,
    role: String,
}

/// The secret is in this reply and nowhere else: only its digest is stored.
pub async fn create_token(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::TokenAdmin).await);
    let b: NewToken = try_or!(body(&headers, &bytes));
    let role = try_or!(role_from(&b.role));
    let name = b.name.trim();
    if name.is_empty() {
        return error(StatusCode::BAD_REQUEST, "a token needs a name");
    }
    let fresh = secret::new_secret();
    match store::create_token(&s.db, name, role, &secret::digest(&fresh), p.actor()).await {
        Ok(t) => {
            let doc = json!({ "name": name, "role": role.as_str() });
            audit(
                &s,
                Action::TokenCreate,
                &format!("token:{}", t.id),
                Outcome::Accepted,
                "created",
                p.actor(),
                &doc,
            )
            .await;
            let mut out = token_json(&t);
            out["token"] = Value::String(fresh);
            (StatusCode::CREATED, Json(out)).into_response()
        }
        Err(e) => unavailable(e),
    }
}

pub async fn revoke_token(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    let p = try_or!(guard(&headers, &s, Permission::TokenAdmin).await);
    match store::revoke_token(&s.db, id).await {
        Ok(()) => {
            audit(
                &s,
                Action::TokenRevoke,
                &format!("token:{id}"),
                Outcome::Accepted,
                "revoked",
                p.actor(),
                &json!({}),
            )
            .await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(StoreError::NotFound) => error(StatusCode::NOT_FOUND, "no such token"),
        Err(e) => unavailable(e),
    }
}

const AUDIT_DEFAULT: i64 = 100;
const AUDIT_MAX: i64 = 500;

#[derive(Deserialize)]
pub struct AuditQuery {
    limit: Option<i64>,
    /// An entry id: the page holds entries older than it.
    before: Option<i64>,
}

pub async fn list_audit(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<AuditQuery>,
) -> Response {
    try_or!(guard(&headers, &s, Permission::AuditRead).await);
    let limit = q.limit.unwrap_or(AUDIT_DEFAULT).clamp(1, AUDIT_MAX);
    let rows =
        s.db.query(
            "SELECT id, at, actor, action, subject, outcome, detail FROM control_audit
              WHERE $1::BIGINT IS NULL
                 OR (at, id) < (SELECT at, id FROM control_audit WHERE id = $1)
              ORDER BY at DESC, id DESC LIMIT $2",
            &[&q.before, &limit],
        )
        .await;
    match rows {
        Ok(rows) => {
            let entries: Vec<Value> = rows
                .iter()
                .map(|r| {
                    json!({
                        "id": r.get::<_, i64>("id"),
                        "at": at(&r.get::<_, DateTime<Utc>>("at")),
                        "actor": r.get::<_, String>("actor"),
                        "action": r.get::<_, String>("action"),
                        "subject": r.get::<_, String>("subject"),
                        "outcome": r.get::<_, String>("outcome"),
                        "detail": r.get::<_, Option<String>>("detail"),
                    })
                })
                .collect();
            Json(json!({ "entries": entries })).into_response()
        }
        Err(e) => unavailable(e),
    }
}
