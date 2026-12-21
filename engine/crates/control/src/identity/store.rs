//! Every query on `users`, `sessions` and `api_tokens`.
//!
//! The control service shares one `tokio_postgres::Client` across requests,
//! and a shared client cannot hold a multi-statement transaction. So each rule
//! that must hold under concurrency is one statement here:
//!
//! - **One first administrator.** `create_first_admin` inserts the single row
//!   of `identity_setup` in the same statement as the user; a second setup
//!   racing it fails on that row's primary key.
//! - **Never zero administrators.** `update_user` changes a user only if they
//!   stay an enabled admin or another enabled admin exists, and it locks those
//!   other admins `FOR UPDATE` while it decides. Two concurrent demotions of
//!   the last two admins serialise (or one deadlocks and fails) — neither
//!   outcome leaves the install with nobody able to administer it.

use chrono::{DateTime, Utc};
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Row};

use super::role::Role;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("that already exists")]
    Duplicate,
    #[error("not found")]
    NotFound,
    #[error("this would leave no enabled administrator")]
    LastAdmin,
    #[error(transparent)]
    Db(#[from] tokio_postgres::Error),
}

const DDL: &str = "
CREATE TABLE IF NOT EXISTS users (
  id            BIGSERIAL PRIMARY KEY,
  email         TEXT NOT NULL UNIQUE CHECK (email = lower(btrim(email)) AND email <> ''),
  name          TEXT NOT NULL,
  role          TEXT NOT NULL CHECK (role IN ('admin','editor','viewer')),
  password_hash TEXT NOT NULL,
  disabled      BOOLEAN NOT NULL DEFAULT false,
  created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_sign_in  TIMESTAMPTZ
);
CREATE TABLE IF NOT EXISTS sessions (
  digest     BYTEA PRIMARY KEY,
  user_id    BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user_id);
CREATE TABLE IF NOT EXISTS api_tokens (
  id         BIGSERIAL PRIMARY KEY,
  name       TEXT NOT NULL,
  role       TEXT NOT NULL CHECK (role IN ('admin','editor','viewer')),
  digest     BYTEA NOT NULL UNIQUE,
  created_by TEXT NOT NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_used  TIMESTAMPTZ,
  revoked_at TIMESTAMPTZ
);
-- One row, ever: its primary key is what makes first-run setup happen once.
CREATE TABLE IF NOT EXISTS identity_setup (
  singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK (singleton),
  at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
";

const CREATE_RETRIES: usize = 3;

/// Creates the identity tables if they are not there. Safe at every boot and
/// when two processes boot at once, as `modelling::schema::ensure_schema` is.
pub async fn ensure_schema(db: &Client) -> Result<(), StoreError> {
    let mut attempts = 0;
    loop {
        match db.batch_execute(DDL).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                attempts += 1;
                let raced = matches!(
                    e.code(),
                    Some(&SqlState::UNIQUE_VIOLATION) | Some(&SqlState::DUPLICATE_TABLE)
                );
                if attempts > CREATE_RETRIES || !raced {
                    return Err(e.into());
                }
            }
        }
    }
}

/// Emails are compared in one spelling: trimmed and lowercased.
pub fn normalise_email(email: &str) -> String {
    email.trim().to_lowercase()
}

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub role: Role,
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
    pub last_sign_in: Option<DateTime<Utc>>,
}

const USER_COLUMNS: &str = "id, email, name, role, disabled, created_at, last_sign_in";

fn user(row: &Row) -> User {
    User {
        id: row.get("id"),
        email: row.get("email"),
        name: row.get("name"),
        role: role_of(row.get("role")),
        disabled: row.get("disabled"),
        created_at: row.get("created_at"),
        last_sign_in: row.get("last_sign_in"),
    }
}

/// The column's CHECK admits only the three spellings, so anything else is a
/// database someone edited by hand; refusing to serve it is safer than
/// guessing a role for it.
fn role_of(s: &str) -> Role {
    Role::parse(s).unwrap_or_else(|| panic!("users.role holds {s:?}, which is not a role"))
}

fn duplicate_or(e: tokio_postgres::Error) -> StoreError {
    if e.code() == Some(&SqlState::UNIQUE_VIOLATION) {
        StoreError::Duplicate
    } else {
        StoreError::Db(e)
    }
}

pub async fn user_count(db: &Client) -> Result<i64, StoreError> {
    Ok(db
        .query_one("SELECT count(*) FROM users", &[])
        .await?
        .get(0))
}

/// True until first-run setup has happened or an administrator exists some
/// other way. Accounts a script made with the bootstrap token beforehand do
/// not close it unless one is an admin: otherwise an install could end up
/// with people in it and nobody able to administer it from the console.
pub async fn setup_needed(db: &Client) -> Result<bool, StoreError> {
    Ok(db
        .query_one(
            "SELECT NOT EXISTS (SELECT 1 FROM identity_setup)
                AND NOT EXISTS (SELECT 1 FROM users WHERE role = 'admin')",
            &[],
        )
        .await?
        .get(0))
}

pub async fn create_user(
    db: &Client,
    email: &str,
    name: &str,
    role: Role,
    password_hash: &str,
) -> Result<User, StoreError> {
    let row = db
        .query_one(
            &format!(
                "INSERT INTO users (email, name, role, password_hash)
                 VALUES ($1, $2, $3, $4) RETURNING {USER_COLUMNS}"
            ),
            &[
                &normalise_email(email),
                &name,
                &role.as_str(),
                &password_hash,
            ],
        )
        .await
        .map_err(duplicate_or)?;
    Ok(user(&row))
}

/// The first administrator, once per install. `Duplicate` when setup has
/// already happened or an administrator exists.
pub async fn create_first_admin(
    db: &Client,
    email: &str,
    name: &str,
    password_hash: &str,
) -> Result<User, StoreError> {
    let rows = db
        .query(
            &format!(
                "WITH once AS (INSERT INTO identity_setup DEFAULT VALUES RETURNING 1)
                 INSERT INTO users (email, name, role, password_hash)
                 SELECT $1, $2, 'admin', $3 FROM once
                  WHERE NOT EXISTS (SELECT 1 FROM users WHERE role = 'admin')
                 RETURNING {USER_COLUMNS}"
            ),
            &[&normalise_email(email), &name, &password_hash],
        )
        .await
        .map_err(duplicate_or)?;
    rows.first().map(user).ok_or(StoreError::Duplicate)
}

pub async fn password_hash_for(
    db: &Client,
    email: &str,
) -> Result<Option<(User, String)>, StoreError> {
    let row = db
        .query_opt(
            &format!("SELECT {USER_COLUMNS}, password_hash FROM users WHERE email = $1"),
            &[&normalise_email(email)],
        )
        .await?;
    Ok(row.map(|r| (user(&r), r.get("password_hash"))))
}

pub async fn user_by_id(db: &Client, id: i64) -> Result<Option<(User, String)>, StoreError> {
    let row = db
        .query_opt(
            &format!("SELECT {USER_COLUMNS}, password_hash FROM users WHERE id = $1"),
            &[&id],
        )
        .await?;
    Ok(row.map(|r| (user(&r), r.get("password_hash"))))
}

pub async fn list_users(db: &Client) -> Result<Vec<User>, StoreError> {
    let rows = db
        .query(
            &format!("SELECT {USER_COLUMNS} FROM users ORDER BY id"),
            &[],
        )
        .await?;
    Ok(rows.iter().map(user).collect())
}

pub async fn note_sign_in(db: &Client, id: i64) -> Result<(), StoreError> {
    db.execute(
        "UPDATE users SET last_sign_in = now() WHERE id = $1",
        &[&id],
    )
    .await?;
    Ok(())
}

/// Changes what is given and leaves the rest. Refused with `LastAdmin` when
/// the change would leave no enabled administrator.
pub async fn update_user(
    db: &Client,
    id: i64,
    role: Option<Role>,
    disabled: Option<bool>,
    name: Option<&str>,
) -> Result<User, StoreError> {
    let role = role.map(Role::as_str);
    let rows = db
        .query(
            &format!(
                "UPDATE users u
                    SET role = COALESCE($2, u.role),
                        disabled = COALESCE($3, u.disabled),
                        name = COALESCE($4, u.name)
                  WHERE u.id = $1
                    AND (
                          -- not an enabled admin now, so no change to them can lose one
                          NOT (u.role = 'admin' AND NOT u.disabled)
                          -- or still an enabled admin afterwards
                       OR (COALESCE($2, u.role) = 'admin' AND NOT COALESCE($3, u.disabled))
                       OR EXISTS (SELECT 1 FROM users o
                                   WHERE o.id <> $1 AND o.role = 'admin' AND NOT o.disabled
                                   FOR UPDATE)
                        )
                  RETURNING {USER_COLUMNS}"
            ),
            &[&id, &role, &disabled, &name],
        )
        .await?;
    if let Some(row) = rows.first() {
        return Ok(user(row));
    }
    match user_by_id(db, id).await? {
        Some(_) => Err(StoreError::LastAdmin),
        None => Err(StoreError::NotFound),
    }
}

/// A new password also ends every session the user had: whoever knew the old
/// one is signed out with it.
pub async fn set_password(db: &Client, id: i64, password_hash: &str) -> Result<(), StoreError> {
    let n = db
        .execute(
            "WITH gone AS (DELETE FROM sessions WHERE user_id = $1)
             UPDATE users SET password_hash = $2 WHERE id = $1",
            &[&id, &password_hash],
        )
        .await?;
    if n == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

pub async fn create_session(
    db: &Client,
    user_id: i64,
    secret_digest: &[u8],
    expires_at: DateTime<Utc>,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO sessions (digest, user_id, expires_at) VALUES ($1, $2, $3)",
        &[&secret_digest, &user_id, &expires_at],
    )
    .await?;
    Ok(())
}

/// The user behind a session, read fresh: a role change or a disabling
/// applies to the very next request, not at the session's expiry.
pub async fn user_for_session(
    db: &Client,
    secret_digest: &[u8],
    now: DateTime<Utc>,
) -> Result<Option<User>, StoreError> {
    let row = db
        .query_opt(
            "SELECT u.id, u.email, u.name, u.role, u.disabled, u.created_at, u.last_sign_in
               FROM sessions s JOIN users u ON u.id = s.user_id
              WHERE s.digest = $1 AND s.expires_at > $2 AND NOT u.disabled",
            &[&secret_digest, &now],
        )
        .await?;
    Ok(row.as_ref().map(user))
}

pub async fn delete_session(db: &Client, secret_digest: &[u8]) -> Result<(), StoreError> {
    db.execute("DELETE FROM sessions WHERE digest = $1", &[&secret_digest])
        .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiToken {
    pub id: i64,
    pub name: String,
    pub role: Role,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub last_used: Option<DateTime<Utc>>,
    pub revoked: bool,
}

const TOKEN_COLUMNS: &str =
    "id, name, role, created_by, created_at, last_used, revoked_at IS NOT NULL AS revoked";

fn token(row: &Row) -> ApiToken {
    ApiToken {
        id: row.get("id"),
        name: row.get("name"),
        role: role_of(row.get("role")),
        created_by: row.get("created_by"),
        created_at: row.get("created_at"),
        last_used: row.get("last_used"),
        revoked: row.get("revoked"),
    }
}

pub async fn create_token(
    db: &Client,
    name: &str,
    role: Role,
    secret_digest: &[u8],
    created_by: &str,
) -> Result<ApiToken, StoreError> {
    let row = db
        .query_one(
            &format!(
                "INSERT INTO api_tokens (name, role, digest, created_by)
                 VALUES ($1, $2, $3, $4) RETURNING {TOKEN_COLUMNS}"
            ),
            &[&name, &role.as_str(), &secret_digest, &created_by],
        )
        .await
        .map_err(duplicate_or)?;
    Ok(token(&row))
}

/// The token behind a secret, recording that it was used. `None` once revoked.
pub async fn token_for(db: &Client, secret_digest: &[u8]) -> Result<Option<ApiToken>, StoreError> {
    let row = db
        .query_opt(
            &format!(
                "UPDATE api_tokens SET last_used = now()
                  WHERE digest = $1 AND revoked_at IS NULL
                  RETURNING {TOKEN_COLUMNS}"
            ),
            &[&secret_digest],
        )
        .await?;
    Ok(row.as_ref().map(token))
}

pub async fn list_tokens(db: &Client) -> Result<Vec<ApiToken>, StoreError> {
    let rows = db
        .query(
            &format!("SELECT {TOKEN_COLUMNS} FROM api_tokens ORDER BY id"),
            &[],
        )
        .await?;
    Ok(rows.iter().map(token).collect())
}

pub async fn revoke_token(db: &Client, id: i64) -> Result<(), StoreError> {
    let n = db
        .execute(
            "UPDATE api_tokens SET revoked_at = COALESCE(revoked_at, now()) WHERE id = $1",
            &[&id],
        )
        .await?;
    if n == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}
