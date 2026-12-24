# Phase 1: Users and Roles Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the control API's single shared token with people: first-run setup, email-and-password sign-in, three roles, API tokens, and an attributed audit trail — all from the console.

**Architecture:** Identity lives in the control service (`engine/crates/control/src/identity/`) with its tables in the same Postgres. Every `/v1` request resolves to a `Principal` — from a session cookie (console), an API token (integrations), or the bootstrap token (`CONTROL_API_TOKEN`, kept for e2e and break-glass) — and each handler states the one `Permission` it needs. The console drops its pasted token for a cookie session, and shows what the signed-in role may do.

**Tech Stack:** Rust (axum 0.8, tokio-postgres), `argon2` 0.5 (Argon2id), `sha2` 0.10, existing `getrandom`; React 18 + TypeScript in `web/`; Go e2e in `e2e/`.

**Spec:** `docs/strategy/2026-12-21-platform-parity.md`, Phase 1 and decision 5.

## Global Constraints

- Roles are exactly `admin`, `editor`, `viewer`. Permissions are `resource:action` strings; roles map to permissions in code, not in the database.
- Passwords: Argon2id via the `argon2` crate defaults; minimum length 12 characters; never logged, never stored, never echoed in an audit document.
- Session and API token secrets: 32 random bytes from `getrandom`, sent as base64url (no padding); only their SHA-256 is stored.
- Session cookie: name `uns_session`, `HttpOnly; SameSite=Strict; Path=/`, plus `Secure` when `--secure-cookies` (env `CONTROL_SECURE_COOKIES`) is set. Absolute lifetime 12 hours.
- Emails are stored trimmed and lowercased; uniqueness is on that form.
- A failed sign-in answers `401 {"error":"invalid email or password"}` whether the email exists or not.
- Throttle: 5 failed sign-ins for one email within 15 minutes → `429` for that email until the window passes, even with the right password.
- `CONTROL_API_TOKEN` keeps working as a bearer credential with the `admin` role; its audit actor is `token:bootstrap`.
- Audit `actor` format: `user:<id>:<email>` for a person, `token:<name>` for an API token.
- Reply-reading in the console lives in plain tested modules, never inline in hooks (CLAUDE.md rule; `web/src/data/verdict.ts` precedent).
- Mutation is the acceptance criterion: each task's tests must fail when the stated mutation is applied.
- Rust and Postgres tests run in WSL with the stack up (`make stack-up`); Postgres at `localhost:5432`.

## Review Focus

1. **Last administrator.** Demoting, disabling or deleting the only enabled admin must answer `409`, or the install is locked out with no UI path back. Test in Task 7.
2. **A change takes effect on the next request.** Disabling a user, or demoting them, must apply to their existing session immediately, not at its expiry. Test in Task 5.
3. **Setup race.** Two `POST /v1/setup` at once on an empty install must create exactly one admin; the other gets `409`. Test in Task 6.
4. **Email spelling.** `" Ana@Plant.Example "` and `"ana@plant.example"` are one account at create, sign-in and duplicate check. Test in Task 3.
5. **Brute force.** The sixth attempt in the window is `429` even when correct, and a success does not reset another email's counter. Test in Task 4 (unit) and Task 6 (HTTP).

---

## File Structure

| File | Responsibility |
| --- | --- |
| `engine/crates/control/src/identity/mod.rs` | Module root; `Principal`; `authenticate`, `require`. |
| `engine/crates/control/src/identity/role.rs` | `Role`, `Permission`, `grants`. Pure. |
| `engine/crates/control/src/identity/secret.rs` | Password hashing, random secrets, SHA-256 digests. Pure. |
| `engine/crates/control/src/identity/throttle.rs` | Failed sign-in window per email. Pure. |
| `engine/crates/control/src/identity/store.rs` | DDL and every query on `users`, `sessions`, `api_tokens`. |
| `engine/crates/control/src/identity/cookie.rs` | Read the session cookie; build `Set-Cookie`. Pure. |
| `engine/crates/control/src/identity/http.rs` | Handlers: setup, session, me, users, tokens, audit. |
| `engine/crates/control/tests/identity_store.rs` | Store tests against Postgres. |
| `engine/crates/control/tests/identity_http.rs` | HTTP tests through the router. |
| `web/src/data/session.ts` (+ `.test.ts`) | Reading `/v1/me`, `/v1/setup`, sign-in replies; `can()`. |
| `web/src/data/useSession.ts` | Hook over `session.ts`. |
| `web/src/components/SignIn.tsx`, `Setup.tsx` | The two screens before the console. |
| `web/src/components/admin/Users.tsx`, `Tokens.tsx`, `Audit.tsx` | Admin tab. |
| `e2e/console_test.go` | Sign-in through the console's origin. |

Removed: `web/src/components/TokenGate.tsx`, `web/src/data/useToken.ts`, `web/src/data/token.ts`, `web/src/data/token.test.ts`.

---

### Task 1: Roles and permissions

**Files:**
- Create: `engine/crates/control/src/identity/mod.rs`, `engine/crates/control/src/identity/role.rs`
- Modify: `engine/crates/control/src/lib.rs` (add `pub mod identity;`)

**Interfaces:**
- Produces:
  - `pub enum Role { Admin, Editor, Viewer }` with `fn as_str(self) -> &'static str`, `fn parse(s: &str) -> Option<Role>`
  - `pub enum Permission { DataRead, ModelWrite, ConnectionWrite, UserAdmin, TokenAdmin, AuditRead }` with `fn as_str(self) -> &'static str` returning `"data:read"`, `"model:write"`, `"connection:write"`, `"user:admin"`, `"token:admin"`, `"audit:read"`
  - `pub fn grants(role: Role, p: Permission) -> bool`
  - `pub fn permissions(role: Role) -> Vec<Permission>` (for `/v1/me`)

- [ ] **Step 1: Write the failing test** in `role.rs` `#[cfg(test)]`:

```rust
#[test]
fn each_role_holds_exactly_its_permissions() {
    use Permission::*;
    let all = [DataRead, ModelWrite, ConnectionWrite, UserAdmin, TokenAdmin, AuditRead];
    let want = |r: Role| -> Vec<Permission> { match r {
        Role::Admin => all.to_vec(),
        Role::Editor => vec![DataRead, ModelWrite, ConnectionWrite],
        Role::Viewer => vec![DataRead],
    }};
    for r in [Role::Admin, Role::Editor, Role::Viewer] {
        for p in all {
            assert_eq!(grants(r, p), want(r).contains(&p), "{r:?} / {p:?}");
        }
        assert_eq!(permissions(r), want(r));
    }
}

#[test]
fn role_names_round_trip_and_nothing_else_parses() {
    for r in [Role::Admin, Role::Editor, Role::Viewer] { assert_eq!(Role::parse(r.as_str()), Some(r)); }
    for bad in ["", "Admin", "root", "admin "] { assert_eq!(Role::parse(bad), None, "{bad:?}"); }
}
```

- [ ] **Step 2: Run it to verify it fails**
Run: `cd engine && cargo test -p control identity::role`
Expected: FAIL — `identity` module does not exist.

- [ ] **Step 3: Implement** `Role`, `Permission`, `grants`, `permissions` in `role.rs`; `mod.rs` declares `pub mod role;`. `grants` is a `match` on `(role, permission)` — no wildcard arm for Admin, so a new `Permission` forces a decision.

- [ ] **Step 4: Run tests to verify they pass** — same command, PASS.

- [ ] **Step 5: Mutation check** — give `Editor` `UserAdmin`; the first test must fail. Revert.

- [ ] **Step 6: Commit**
```bash
git add engine/crates/control/src/identity engine/crates/control/src/lib.rs
git commit -m "identity: roles and the permissions they grant"
```

---

### Task 2: Secrets — passwords, tokens, digests

**Files:**
- Create: `engine/crates/control/src/identity/secret.rs`
- Modify: `engine/Cargo.toml` (`[workspace.dependencies]`: `argon2 = "0.5"`, `sha2 = "0.10"`, `base64 = "0.22"`), `engine/crates/control/Cargo.toml` (use all three)

**Interfaces:**
- Produces:
  - `pub const MIN_PASSWORD_LEN: usize = 12;`
  - `pub fn hash_password(plain: &str) -> Result<String, SecretError>` — refuses `< MIN_PASSWORD_LEN` chars with `SecretError::TooShort`
  - `pub fn verify_password(plain: &str, stored: &str) -> bool`
  - `pub fn new_secret() -> String` — 32 random bytes, base64url without padding (43 chars)
  - `pub fn digest(secret: &str) -> Vec<u8>` — SHA-256, 32 bytes

- [ ] **Step 1: Write the failing tests** in `secret.rs`:
  - `a_password_verifies_against_its_own_hash_only`: hash `"correct horse battery"`; verify true; verify `"correct horse batterY"` false; verify against `"not-a-phc-string"` false (no panic).
  - `two_hashes_of_one_password_differ`: salts differ, both verify.
  - `short_passwords_are_refused`: 11 chars → `Err(TooShort)`, 12 chars → `Ok`.
  - `the_stored_form_is_argon2id`: hash starts with `"$argon2id$"`.
  - `secrets_are_43_url_safe_chars_and_do_not_repeat`: 1000 secrets, all length 43, all match `^[A-Za-z0-9_-]+$`, all distinct.
  - `digest_is_sha256`: `digest("abc")` equals hex `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.

- [ ] **Step 2: Run to verify failure** — `cd engine && cargo test -p control identity::secret` → FAIL (module missing).
- [ ] **Step 3: Implement** with `argon2::Argon2::default()` and `password_hash::SaltString::generate` seeded from `getrandom`; `verify_password` returns false on any parse error.
- [ ] **Step 4: Run tests** → PASS.
- [ ] **Step 5: Mutation check** — make `verify_password` ignore its result and return `true` on parse success; first test must fail. Revert.
- [ ] **Step 6: Commit** — `git commit -m "identity: password hashing and random secrets"`

---

### Task 3: The identity store

**Files:**
- Create: `engine/crates/control/src/identity/store.rs`, `engine/crates/control/tests/identity_store.rs`
- Modify: `engine/crates/control/src/main.rs` (call `identity::store::ensure_schema(&db)` after `modelling::schema::ensure_schema`)

**Interfaces:**
- Consumes: `Role` (Task 1); `digest` (Task 2).
- Produces (all `async`, all take `&tokio_postgres::Client` first; errors are `StoreError`, a `thiserror` enum with `Duplicate`, `NotFound`, `LastAdmin`, `Db(tokio_postgres::Error)`):
  - `ensure_schema(db) -> Result<(), StoreError>`
  - `pub struct User { id: i64, email: String, name: String, role: Role, disabled: bool, created_at: DateTime<Utc>, last_sign_in: Option<DateTime<Utc>> }`
  - `user_count(db) -> Result<i64, StoreError>`
  - `create_user(db, email: &str, name: &str, role: Role, password_hash: &str) -> Result<User, StoreError>` — email normalised here (`trim().to_lowercase()`); `Duplicate` on conflict
  - `create_first_admin(db, email, name, password_hash) -> Result<User, StoreError>` — in one transaction under `pg_advisory_xact_lock(7_000_001)`; `Duplicate` if any user exists
  - `password_hash_for(db, email: &str) -> Result<Option<(User, String)>, StoreError>` — normalises the email
  - `list_users(db) -> Result<Vec<User>, StoreError>`
  - `update_user(db, id: i64, role: Option<Role>, disabled: Option<bool>, name: Option<&str>) -> Result<User, StoreError>` — `LastAdmin` if the change leaves zero enabled admins (checked in the same transaction, `SELECT … FOR UPDATE` on admins)
  - `set_password(db, id: i64, password_hash: &str) -> Result<(), StoreError>` — also deletes that user's sessions
  - `create_session(db, user_id: i64, secret_digest: &[u8], expires_at: DateTime<Utc>) -> Result<(), StoreError>`
  - `user_for_session(db, secret_digest: &[u8], now: DateTime<Utc>) -> Result<Option<User>, StoreError>` — joins users; `None` if expired **or the user is disabled**
  - `delete_session(db, secret_digest: &[u8]) -> Result<(), StoreError>`
  - `pub struct ApiToken { id: i64, name: String, role: Role, created_by: String, created_at: DateTime<Utc>, last_used: Option<DateTime<Utc>>, revoked: bool }`
  - `create_token(db, name: &str, role: Role, secret_digest: &[u8], created_by: &str) -> Result<ApiToken, StoreError>`
  - `token_for(db, secret_digest: &[u8]) -> Result<Option<ApiToken>, StoreError>` — `None` if revoked; touches `last_used`
  - `list_tokens(db)`, `revoke_token(db, id: i64)`

DDL (exact):

```sql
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
```

- [ ] **Step 1: Write the failing tests** in `tests/identity_store.rs`, using the `connect()` pattern of `tests/postgres.rs` and a per-test email prefix (`format!("t{}-", nanos)`) so runs do not collide; each test deletes its own rows at the end.
  - `email_is_one_account_however_it_is_spelled` (Review Focus 4): create `" Ana@Plant.Example "`; `password_hash_for("ana@plant.example")` is `Some`; creating `"ANA@plant.example"` is `Err(Duplicate)`.
  - `a_disabled_users_session_resolves_to_nobody` (Review Focus 2): create user + session; `user_for_session` is `Some`; `update_user(disabled=Some(true))`; now `None`.
  - `an_expired_session_resolves_to_nobody`: `expires_at = now - 1s` → `None`.
  - `the_last_admin_cannot_be_demoted_or_disabled` (Review Focus 1): in a schema where this test's admin is the only enabled admin — run inside a transaction-scoped temp setup: `DELETE FROM users` is **not** allowed against a shared DB, so this test creates its admin and **disables every other admin it finds first, restoring them at the end**. Demote → `Err(LastAdmin)`; disable → `Err(LastAdmin)`; create a second admin; demote the first → `Ok`.
  - `setting_a_password_ends_every_session`: two sessions; `set_password`; both resolve to `None`.
  - `a_revoked_token_resolves_to_nothing`.

- [ ] **Step 2: Run to verify failure** — `cd engine && cargo test -p control --test identity_store` → FAIL (functions missing).
- [ ] **Step 3: Implement** `store.rs`, and wire `ensure_schema` into `main.rs`.
- [ ] **Step 4: Run tests** → PASS.
- [ ] **Step 5: Mutation check** — remove `AND NOT u.disabled` from `user_for_session`; the disabled-session test must fail. Remove the last-admin check; its test must fail. Revert both.
- [ ] **Step 6: Commit** — `git commit -m "identity: users, sessions and API tokens in Postgres"`

---

### Task 4: Sign-in throttle

**Files:**
- Create: `engine/crates/control/src/identity/throttle.rs`

**Interfaces:**
- Produces: `pub struct Throttle` with `pub fn new(limit: u32, window: std::time::Duration) -> Self`, `pub fn allowed(&mut self, email: &str, now: Instant) -> bool`, `pub fn failed(&mut self, email: &str, now: Instant)`, `pub fn succeeded(&mut self, email: &str)`. Keys are normalised emails. Production values: `limit = 5`, `window = 15 min`, held in `AppState` as `Mutex<Throttle>`.

- [ ] **Step 1: Write the failing tests** (Review Focus 5):
  - `the_sixth_attempt_inside_the_window_is_refused`: 5× `failed`; `allowed` false.
  - `the_window_passing_lets_attempts_through_again`: 5× `failed` at `t0`; `allowed(t0 + window + 1ms)` true.
  - `one_email_does_not_lock_another`: 5 failures for `a`; `allowed("b")` true; `succeeded("b")` leaves `a` locked.
  - `success_clears_that_email`: 4 failures, `succeeded`, 4 more failures → still allowed.
- [ ] **Step 2: Run to verify failure** — `cargo test -p control identity::throttle` → FAIL.
- [ ] **Step 3: Implement** with a `HashMap<String, VecDeque<Instant>>`, pruning entries older than `window` on each call.
- [ ] **Step 4: Run tests** → PASS.
- [ ] **Step 5: Mutation check** — `>` for `>=` at the limit; first test fails. Revert.
- [ ] **Step 6: Commit** — `git commit -m "identity: throttle failed sign-ins per email"`

---

### Task 5: Principals and the route guard

Every handler that today calls `authorised(&headers, &s)` instead resolves a `Principal` and requires one permission; every audit row names the principal.

**Files:**
- Create: `engine/crates/control/src/identity/cookie.rs`
- Modify: `engine/crates/control/src/identity/mod.rs`, `engine/crates/control/src/http.rs` (`AppState`: remove `actor`, add `secure_cookies: bool`, `throttle: Mutex<Throttle>`; overview/history guards at lines ~209 and ~300), `engine/crates/control/src/write.rs` (guards at ~416, 463, 491, 536, 599, 671; `actor()` at 323), `engine/crates/control/src/gateways.rs` (guards at ~277, 311, 385; audit at 367), `engine/crates/control/src/discover.rs` (guard ~268; audit 448), `engine/crates/control/src/main.rs` (drop `--actor`/`CONTROL_API_ACTOR`, add `--secure-cookies`/`CONTROL_SECURE_COOKIES`), `engine/crates/control/src/auth.rs` (keep `bearer_ok` for the bootstrap token), every test rig constructing `AppState`.
- Test: `engine/crates/control/tests/identity_http.rs`

**Interfaces:**
- Consumes: Tasks 1–3.
- Produces:
  - `pub enum Principal { User(store::User), Token(store::ApiToken), Bootstrap }` with `fn role(&self) -> Role` (Bootstrap → Admin) and `fn actor(&self) -> String` (`user:<id>:<email>`, `token:<name>`, `token:bootstrap`)
  - `pub async fn authenticate(headers: &HeaderMap, s: &AppState) -> Result<Principal, Response>` — order: `uns_session` cookie → `Authorization: Bearer` matching the bootstrap token (constant-time, `bearer_ok`) → `Authorization: Bearer` matching an API token digest. Anything else: `401` and the existing `Unauthorised` metric.
  - `pub fn require(p: &Principal, perm: Permission) -> Result<(), Response>` — `403 {"error":"your role (<role>) cannot <perm>"}`
  - `cookie::session_from(headers: &HeaderMap) -> Option<String>`, `cookie::set(secret: &str, secure: bool) -> HeaderValue`, `cookie::clear(secure: bool) -> HeaderValue`
  - `write::actor(p: &Principal, document: Option<&Value>) -> Audit<'_>` replaces `actor(s, document)`; `Audit.actor` becomes an owned `String` field on a local binding the handler keeps alive.

Permission for each existing route:

| Route | Permission |
| --- | --- |
| `GET /v1/overview`, `/v1/history`, `/v1/lines`, `/v1/models/{rev}`, `/v1/gateways`, `/v1/gateways/{id}/config` | `DataRead` |
| `POST /v1/models`, `/v1/models:validate`, `/v1/models/{rev}/activate`, `DELETE /v1/models/{rev}` | `ModelWrite` |
| `PUT /v1/gateways/{id}/config`, `POST /v1/gateways/{id}/discover` | `ConnectionWrite` |

- [ ] **Step 1: Write the failing tests** in `cookie.rs` (unit) and `tests/identity_http.rs` (router + Postgres, built like `tests/service_http.rs`'s `Rig`, with a helper `rig.as_user(role) -> String` that creates a user and a session directly through the store and returns the cookie value):
  - `cookie::the_session_is_found_among_other_cookies`: `"a=1; uns_session=abc; b=2"` → `Some("abc")`; `"uns_sessionX=abc"` → `None`.
  - `cookie::the_cookie_is_httponly_strict_and_secure_only_when_asked`.
  - `a_viewer_reads_but_cannot_write`: viewer cookie → `GET /v1/lines` 200; `POST /v1/models:validate` 403 with body naming `viewer` and `model:write`.
  - `an_editor_writes_models_and_gateways_but_not_users`: `POST /v1/models:validate` not 403; `PUT /v1/gateways/gwx/config` not 403 (it may 4xx on validation — assert `!= 403`); `GET /v1/users` 403.
  - `demotion_applies_to_the_next_request` (Review Focus 2): editor cookie gets past `model:write`; demote to viewer through the store; same cookie → 403.
  - `the_bootstrap_token_still_works_and_is_named_in_the_audit`: bearer bootstrap → `POST /v1/models` (a valid draft from `testdata/models/rig.json` with a fresh revision) → audit row's actor is `token:bootstrap`.
  - `a_users_write_is_attributed_to_them`: editor cookie → same write → actor is `user:<id>:<email>`.
  - `no_credential_is_401_and_a_wrong_one_is_401`.
- [ ] **Step 2: Run to verify failure** — `cargo test -p control --test identity_http` → FAIL.
- [ ] **Step 3: Implement** `authenticate`, `require`, `cookie`; replace all 12 guard sites with
  ```rust
  let p = match identity::authenticate(&headers, &s).await { Ok(p) => p, Err(r) => return r };
  if let Err(r) = identity::require(&p, Permission::ModelWrite) { return r; }
  ```
  and every `actor(s, doc)` with `write::actor(&p, doc)`. Update every existing test rig's `AppState` literal.
- [ ] **Step 4: Run the whole control suite** — `cargo test -p control` → all PASS, including the existing `write_http`, `gateway_http`, `discover_http`, `service_http` (they use the bootstrap token).
- [ ] **Step 5: Mutation check** — in the route table, give `PUT /v1/gateways/{id}/config` `DataRead`; `a_viewer_reads_but_cannot_write` must be extended to cover it if it does not fail — add `PUT /v1/gateways/gwx/config` → 403 to that test. Revert.
- [ ] **Step 6: Commit** — `git commit -m "identity: every route names the permission it needs and the person who used it"`

---

### Task 6: Setup, sign-in, sign-out, me

**Files:**
- Create: `engine/crates/control/src/identity/http.rs`
- Modify: `engine/crates/control/src/http.rs` (routes), `engine/crates/control/tests/identity_http.rs`

**Interfaces:**
- Consumes: Tasks 2–5.
- Produces routes (all JSON):
  - `GET /v1/setup` → `200 {"needed": bool}` — unauthenticated
  - `POST /v1/setup` `{email, name, password}` → `201` + `Set-Cookie` + the `me` body; `409 {"error":"setup is already complete"}` once any user exists; `400` for a short password or empty email/name. Audited as action `setup`, actor = the new user.
  - `POST /v1/session` `{email, password}` → `204` + `Set-Cookie`; `401 {"error":"invalid email or password"}`; `429 {"error":"too many attempts, try again later"}`. Sets `last_sign_in`.
  - `DELETE /v1/session` → `204` + clearing `Set-Cookie`; deletes the session row.
  - `GET /v1/me` → `200 {"id","email","name","role","permissions":[…as_str…],"kind":"user"|"token"}`; for the bootstrap token `{"kind":"token","name":"bootstrap","role":"admin",…}`.
  - Neither setup nor sign-in documents carry the password into `control_audit.document` — they record `{"email": …}` only.

- [ ] **Step 1: Write the failing tests** in `tests/identity_http.rs`. Setup tests need an empty `users` table, which a shared database does not have; run them in a dedicated schema: the rig sets `search_path` to a fresh `identity_test_<nanos>` schema, runs `ensure_schema` plus the modelling schema there, and drops it at the end.
  - `setup_is_needed_once_and_then_refused`: `GET /v1/setup` → `needed: true`; `POST` → 201 with a `uns_session` cookie; `GET` → `needed: false`; second `POST` → 409.
  - `two_setups_at_once_make_one_admin` (Review Focus 3): `tokio::join!` two `POST /v1/setup` with different emails → statuses sorted are `[201, 409]`; `user_count == 1`.
  - `sign_in_gives_a_cookie_that_me_accepts`: create user via store; `POST /v1/session` → 204; `GET /v1/me` with cookie → role and permissions match `permissions(Role::Editor)`.
  - `a_wrong_password_and_an_unknown_email_look_the_same`: both → 401 with identical bodies.
  - `the_sixth_failure_is_429_even_with_the_right_password` (Review Focus 5).
  - `sign_out_ends_the_session`: `DELETE /v1/session` → 204; old cookie on `/v1/me` → 401.
  - `no_password_reaches_the_audit_trail`: after setup and a sign-in, `SELECT document::text FROM control_audit WHERE action IN ('setup','sign_in')` contains no row with the password string.
- [ ] **Step 2: Run to verify failure** → FAIL (404s).
- [ ] **Step 3: Implement** the handlers in `identity/http.rs`; register routes in `http::router`. Add `setup` and `sign_in` to modelling's audit `Action` enum (`modelling::schema::Action`).
- [ ] **Step 4: Run** `cargo test -p control` → PASS.
- [ ] **Step 5: Mutation check** — drop the advisory lock in `create_first_admin`; run `two_setups_at_once_make_one_admin` 20 times (`for i in $(seq 20); do cargo test … ; done`) — it must fail at least once. Revert.
- [ ] **Step 6: Commit** — `git commit -m "identity: first-run setup, sign-in and sign-out"`

---

### Task 7: Administering users and API tokens; reading the audit

**Files:**
- Modify: `engine/crates/control/src/identity/http.rs`, `engine/crates/control/src/http.rs`, `engine/crates/control/tests/identity_http.rs`

**Interfaces:**
- Produces routes:
  - `GET /v1/users` (`UserAdmin`) → `{"users":[User…]}` (no hashes)
  - `POST /v1/users` (`UserAdmin`) `{email,name,role,password}` → `201 User`; `409` duplicate. The admin passes a temporary password and tells the person; there is no email delivery in Phase 1.
  - `PATCH /v1/users/{id}` (`UserAdmin`) `{role?, disabled?, name?}` → `200 User`; `409 {"error":"this would leave no enabled administrator"}`
  - `POST /v1/users/{id}/password` → `204`. Allowed for `UserAdmin`, or for the user themself when the body's `current` password verifies.
  - `GET /v1/tokens`, `POST /v1/tokens {name, role}` → `201 {"token": "<secret>", …ApiToken}` (the only time the secret is shown), `DELETE /v1/tokens/{id}` → `204` (`TokenAdmin`)
  - `GET /v1/audit?limit=&before=` (`AuditRead`) → `{"entries":[{"id","at","actor","action","subject","outcome","detail"}]}`, newest first, `limit` default 100, max 500. `document` is not returned in the list.
  - Every route above is audited with actions `user_create`, `user_update`, `password_set`, `token_create`, `token_revoke`.

- [ ] **Step 1: Write the failing tests:**
  - `an_admin_creates_a_user_who_can_then_sign_in`.
  - `demoting_the_last_admin_is_409` (Review Focus 1, through HTTP).
  - `a_user_changes_their_own_password_only_with_the_current_one`: wrong `current` → 403; right → 204; old sessions → 401.
  - `a_token_is_shown_once_and_works_until_revoked`: create (role viewer) → secret works as bearer on `GET /v1/lines`, 403 on a write; `GET /v1/tokens` has no secret field; revoke → 401.
  - `the_audit_lists_newest_first_and_caps_the_limit`: `limit=1000` returns at most 500; `at` is non-increasing.
  - `an_editor_cannot_reach_any_admin_route`: each of the routes above → 403.
- [ ] **Step 2: Run to verify failure** → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p control` → PASS.
- [ ] **Step 5: Mutation check** — let a self password change skip the `current` check; its test must fail. Revert.
- [ ] **Step 6: Commit** — `git commit -m "identity: administer users and API tokens, and read the trail"`

---

### Task 8: Console — sign in with a session instead of a pasted token

**Files:**
- Create: `web/src/data/session.ts`, `web/src/data/session.test.ts`, `web/src/data/useSession.ts`, `web/src/components/SignIn.tsx`, `web/src/components/Setup.tsx`
- Modify: `web/src/data/client.ts` (`send`: drop the `token` field, send `credentials: "same-origin"`, keep the 401 branch), every hook that takes `(token, reject)` — `useOverview`, `useLines`, `useGateways`, `useConfigEditor`, `useDiscovery`, `useModelEditor`, `useGatewayConfigs`, `useHistory` — to take `(onUnauthorised: () => void)`; `web/src/App.tsx`; `web/src/components/TagDetail.tsx`, `Lines.tsx`, `Gateways.tsx` (stop threading a token)
- Delete: `TokenGate.tsx`, `useToken.ts`, `token.ts`, `token.test.ts`

**Interfaces:**
- Produces in `session.ts`:
  - `export interface Me { id?: number; email?: string; name: string; role: "admin"|"editor"|"viewer"; permissions: string[]; kind: "user"|"token" }`
  - `export function readMe(status: number, body: unknown): { me: Me } | { signedOut: true } | { error: string }`
  - `export function readSetup(status: number, body: unknown): { needed: boolean } | { error: string }`
  - `export function readSignIn(status: number, body: unknown): { ok: true } | { refused: string } | { throttled: string } | { error: string }`
  - `export function can(me: Me | null, permission: string): boolean`
- `useSession()` returns `{ state: "loading" | "setup" | "signed-out" | "signed-in", me: Me | null, signIn(email, password), setup(email, name, password), signOut(), lost() }` where `lost()` is what hooks call on a 401.

- [ ] **Step 1: Write the failing tests** in `session.test.ts` (node test runner, as `verdict.test.ts`):
  - `readMe` 200 with a valid body → `me`; 401 → `signedOut`; 200 with `role: "root"` → `error` (an unknown role is not quietly treated as a viewer).
  - `readSignIn` 204 → ok; 401 → `refused` carrying the API's message; 429 → `throttled`; 500 → `error`.
  - `readSetup` 200 `{needed:true}` → needed; 200 `{}` → `error` (a missing field is not "no").
  - `can`: viewer has `data:read` only; `null` has nothing; permission strings are matched exactly (`"model:write"` ≠ `"model:writer"`).
- [ ] **Step 2: Run** `cd web && npm test` → FAIL (module missing).
- [ ] **Step 3: Implement** `session.ts`, `useSession.ts`, the two screens (Setup: email, name, password + confirm, 12-char minimum shown inline; SignIn: email, password, the API's message on refusal), the client change, and the hook signature change. `App` renders `Setup` when `state === "setup"`, `SignIn` when `"signed-out"`, the console otherwise, with the signed-in name, role and a Sign out button in the header.
- [ ] **Step 4: Verify** — `npm test` PASS; `npm run build` (type-check) PASS; `make web-image && docker compose -f deploy/docker-compose.yml up -d web`; in a browser on `http://localhost:8088`, an empty install shows Setup, setup lands in the console, sign out shows Sign in.
- [ ] **Step 5: Mutation check** — make `readMe` map an unknown role to `"viewer"`; its test must fail. Revert.
- [ ] **Step 6: Commit** — `git commit -m "console: sign in as a person, not with a pasted token"`

---

### Task 9: Console — role-aware screens and the Admin tab

**Files:**
- Create: `web/src/components/admin/Users.tsx`, `web/src/components/admin/Tokens.tsx`, `web/src/components/admin/Audit.tsx`, `web/src/data/admin.ts`, `web/src/data/admin.test.ts`, `web/src/data/useAdmin.ts`
- Modify: `web/src/App.tsx` (tab `"admin"` shown when `can(me, "user:admin")`), `web/src/components/Gateways.tsx`, `web/src/components/Lines.tsx`, `web/src/components/GatewayForm.tsx`, `web/src/components/ModelForm.tsx` (write controls hidden without the permission)

**Interfaces:**
- Consumes: `can`, `Me` (Task 8); routes from Task 7.
- Produces in `admin.ts`: `readUsers`, `readTokens`, `readAudit`, `readUserWrite(status, body)` → `{ user } | { conflict: string } | { error: string }`, `readTokenCreated(status, body)` → `{ secret: string, token } | { error }`.

- [ ] **Step 1: Write the failing tests** in `admin.test.ts`:
  - `readUserWrite` 409 → `conflict` with the API's sentence (so "this would leave no enabled administrator" reaches the screen verbatim).
  - `readTokenCreated` 201 without a `token` field → `error`, not a success with an empty secret.
  - `readAudit` keeps the API's order (does not re-sort).
- [ ] **Step 2: Run** `npm test` → FAIL.
- [ ] **Step 3: Implement** the three admin screens: Users (table: name, email, role select, enabled toggle, reset password; "Add person" form with a temporary password), Tokens (create with name + role, the secret shown once in a copy box with "you will not see this again", revoke), Audit (newest first, actor, action, subject, outcome, "Load older"). Hide Configure / New / Activate / Delete buttons when the role lacks the permission.
- [ ] **Step 4: Verify** — `npm test`, `npm run build` PASS; in the browser: an admin sees Admin; a viewer created there signs in and sees no Admin tab and no Configure buttons.
- [ ] **Step 5: Mutation check** — let `readTokenCreated` accept a missing `token`; its test must fail. Revert.
- [ ] **Step 6: Commit** — `git commit -m "console: admin screens for people, tokens and the audit trail"`

---

### Task 10: End to end, and the documents

**Files:**
- Modify: `e2e/console_test.go`, `e2e/helpers.go`, `deploy/docker-compose.yml` (control: remove `CONTROL_API_ACTOR`, add `CONTROL_SECURE_COOKIES: "false"`), `README.md`, `web/README.md`, `CLAUDE.md` (the "Known gaps" bullets about the single token and curl), `docs/roadmap.md` (one line at the top pointing to the strategy)

- [ ] **Step 1: Write the failing e2e test** `TestConsoleSignsInAPerson` in `e2e/console_test.go`:
  - with the bootstrap token, `POST http://localhost:8088/v1/users` creates `e2e-<nanos>@example.test` as `viewer` with a 16-char password;
  - `POST /v1/session` through **:8088** → 204 and a `Set-Cookie` containing `uns_session=`, `HttpOnly`, `SameSite=Strict`;
  - with only that cookie, `GET /v1/me` → role `viewer`, and `POST /v1/models:validate` → 403;
  - `DELETE /v1/session` → the cookie no longer works.
- [ ] **Step 2: Run** `make e2e RUN=TestConsole` → the new test FAILs against the old images.
- [ ] **Step 3: Rebuild** `make stack-down && make stack-up` (the control and web images carry Tasks 5–9).
- [ ] **Step 4: Run** `make e2e RUN=TestConsole` → all three console tests PASS; `make e2e-stack` PASS.
- [ ] **Step 5: Documents** — README "Opening the console": first visit creates the administrator; the bootstrap token is for scripts and break-glass. CLAUDE.md: replace the two bullets that say only `curl` / one token reaches the API with the identity model in two sentences.
- [ ] **Step 6: Commit** — `git commit -m "Phase 1: people sign in, roles decide, the trail names them"`

---

## Self-review notes

- Spec coverage: setup (T6), sign-in/out (T6), three roles (T1, T5), admin pages (T7, T9), attributed audit (T5–T7), UI hides what a role cannot do (T9), API refuses regardless (T5). No uncovered item.
- Out of scope by the strategy: SSO, groups, workspaces, email delivery, password-reset links.
