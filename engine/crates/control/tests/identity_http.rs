//! Who may call what, through the router, against an isolated schema.
//!
//! `#[ignore]`d because it needs Postgres; `make test-integration` runs it.

mod support;

use axum::http::StatusCode;
use control::identity::role::Role;
use control::identity::store;
use support::{app, as_user, call, isolated, BOOTSTRAP};

const BEARER: &str = "Bearer bootstrap-test-token";

async fn latest_actor(t: &support::Isolated, subject: &str) -> String {
    t.db.query_one(
        "SELECT actor FROM control_audit WHERE subject = $1 ORDER BY id DESC LIMIT 1",
        &[&subject],
    )
    .await
    .expect("an audit row for the subject")
    .get(0)
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_viewer_reads_but_cannot_write() {
    let t = isolated().await;
    let app = app(&t);
    let (_, cookie) = as_user(&t, Role::Viewer).await;
    let auth = Some(("cookie", cookie.as_str()));

    assert_eq!(
        call(&app, "GET", "/v1/lines", auth, None).await.status,
        StatusCode::OK
    );
    for (method, uri, body) in [
        ("POST", "/v1/models:validate", Some("{}")),
        ("POST", "/v1/models", Some("{}")),
        ("POST", "/v1/models/r1/activate", None),
        ("DELETE", "/v1/models/r1", None),
        ("PUT", "/v1/gateways/gwx/config", Some("{}")),
        ("POST", "/v1/gateways/gwx/discover", Some("{}")),
    ] {
        let r = call(&app, method, uri, auth, body).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "{method} {uri}: {}",
            r.body
        );
        assert!(r.body.contains("viewer"), "{method} {uri}: {}", r.body);
    }
    let r = call(&app, "POST", "/v1/models:validate", auth, Some("{}")).await;
    assert!(r.body.contains("model:write"), "{}", r.body);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_editor_writes_models_and_gateways() {
    let t = isolated().await;
    let app = app(&t);
    let (_, cookie) = as_user(&t, Role::Editor).await;
    let auth = Some(("cookie", cookie.as_str()));
    for (method, uri, body) in [
        ("POST", "/v1/models:validate", Some("{}")),
        ("PUT", "/v1/gateways/gwx/config", Some("{}")),
    ] {
        let r = call(&app, method, uri, auth, body).await;
        assert!(
            r.status != StatusCode::FORBIDDEN && r.status != StatusCode::UNAUTHORIZED,
            "{method} {uri} = {}: {}",
            r.status,
            r.body
        );
    }
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn demotion_applies_to_the_next_request() {
    let t = isolated().await;
    let app = app(&t);
    let (u, cookie) = as_user(&t, Role::Editor).await;
    let auth = Some(("cookie", cookie.as_str()));
    let r = call(&app, "POST", "/v1/models:validate", auth, Some("{}")).await;
    assert_ne!(r.status, StatusCode::FORBIDDEN, "{}", r.body);

    store::update_user(&t.db, u.id, Some(Role::Viewer), None, None)
        .await
        .unwrap();
    let r = call(&app, "POST", "/v1/models:validate", auth, Some("{}")).await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "the old role outlived the demotion: {}",
        r.body
    );

    store::update_user(&t.db, u.id, None, Some(true), None)
        .await
        .unwrap();
    let r = call(&app, "GET", "/v1/lines", auth, None).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "a disabled user still reads: {}",
        r.body
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_bootstrap_token_still_works_and_is_named_in_the_audit() {
    let t = isolated().await;
    let app = app(&t);
    let r = call(
        &app,
        "POST",
        "/v1/models/no-such-rev-boot/activate",
        Some(("authorization", BEARER)),
        None,
    )
    .await;
    assert_ne!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_ne!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(
        latest_actor(&t, "no-such-rev-boot").await,
        "token:bootstrap"
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_users_write_is_attributed_to_them() {
    let t = isolated().await;
    let app = app(&t);
    let (u, cookie) = as_user(&t, Role::Editor).await;
    let r = call(
        &app,
        "POST",
        "/v1/models/no-such-rev-user/activate",
        Some(("cookie", cookie.as_str())),
        None,
    )
    .await;
    assert_ne!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(
        latest_actor(&t, "no-such-rev-user").await,
        format!("user:{}:{}", u.id, u.email)
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_api_token_acts_with_its_own_role() {
    use control::identity::secret::{digest, new_secret};
    let t = isolated().await;
    let app = app(&t);
    let secret = new_secret();
    store::create_token(&t.db, "exporter", Role::Viewer, &digest(&secret), "test")
        .await
        .unwrap();
    let bearer = format!("Bearer {secret}");
    let auth = Some(("authorization", bearer.as_str()));
    assert_eq!(
        call(&app, "GET", "/v1/lines", auth, None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "POST", "/v1/models:validate", auth, Some("{}"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn no_credential_or_a_wrong_one_is_401() {
    let t = isolated().await;
    let app = app(&t);
    for auth in [
        None,
        Some(("authorization", "Bearer wrong")),
        Some(("cookie", "uns_session=not-a-session")),
        Some(("authorization", "bootstrap-test-token")),
    ] {
        let r = call(&app, "GET", "/v1/lines", auth, None).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{auth:?}: {}", r.body);
    }
    let _ = BOOTSTRAP;
    t.drop_schema().await;
}

// ---- Task 6: setup, sign-in, sign-out, me ----

use support::session_cookie;

const PASSWORD: &str = "correct horse battery";

fn setup_body(email: &str) -> String {
    format!(r#"{{"email":"{email}","name":"Root","password":"{PASSWORD}"}}"#)
}

async fn user_with_password(t: &support::Isolated, email: &str, role: Role) -> store::User {
    let hash = control::identity::secret::hash_password(PASSWORD).unwrap();
    store::create_user(&t.db, email, "Person", role, &hash)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn setup_is_needed_once_and_then_refused() {
    let t = isolated().await;
    let app = app(&t);
    let r = call(&app, "GET", "/v1/setup", None, None).await;
    assert_eq!(
        (r.status, r.body.contains(r#""needed":true"#)),
        (StatusCode::OK, true),
        "{}",
        r.body
    );

    let r = call(
        &app,
        "POST",
        "/v1/setup",
        None,
        Some(&setup_body("root@plant.example")),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let cookie = session_cookie(&r).expect("setup signs the new admin in");
    assert!(r.body.contains(r#""role":"admin""#), "{}", r.body);
    let me = call(
        &app,
        "GET",
        "/v1/me",
        Some(("cookie", cookie.as_str())),
        None,
    )
    .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);

    let r = call(&app, "GET", "/v1/setup", None, None).await;
    assert!(r.body.contains(r#""needed":false"#), "{}", r.body);
    let r = call(
        &app,
        "POST",
        "/v1/setup",
        None,
        Some(&setup_body("other@plant.example")),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(session_cookie(&r).is_none());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn setup_refuses_a_short_password_or_an_empty_field() {
    let t = isolated().await;
    let app = app(&t);
    for body in [
        r#"{"email":"a@b.c","name":"A","password":"short"}"#,
        r#"{"email":"  ","name":"A","password":"long enough password"}"#,
        r#"{"email":"a@b.c","name":"","password":"long enough password"}"#,
        r#"{"email":"a@b.c"}"#,
    ] {
        let r = call(&app, "POST", "/v1/setup", None, Some(body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}: {}", r.body);
    }
    assert_eq!(store::user_count(&t.db).await.unwrap(), 0);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn sign_in_gives_a_cookie_that_me_accepts() {
    let t = isolated().await;
    let app = app(&t);
    let u = user_with_password(&t, "ed@plant.example", Role::Editor).await;
    let body = format!(r#"{{"email":" ED@plant.example","password":"{PASSWORD}"}}"#);
    let r = call(&app, "POST", "/v1/session", None, Some(&body)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    let cookie = session_cookie(&r).expect("a session cookie");

    let me = call(
        &app,
        "GET",
        "/v1/me",
        Some(("cookie", cookie.as_str())),
        None,
    )
    .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    let me: serde_json::Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(me["id"], u.id);
    assert_eq!(me["role"], "editor");
    assert_eq!(me["kind"], "user");
    let want: Vec<&str> = control::identity::role::permissions(Role::Editor)
        .iter()
        .map(|p| p.as_str())
        .collect();
    assert_eq!(me["permissions"], serde_json::json!(want));
    let (_, hash) = store::user_by_id(&t.db, u.id).await.unwrap().unwrap();
    let _ = hash;
    let (after, _) = store::user_by_id(&t.db, u.id).await.unwrap().unwrap();
    assert!(after.last_sign_in.is_some(), "the sign-in was not noted");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn me_names_the_bootstrap_token() {
    let t = isolated().await;
    let app = app(&t);
    let me = call(&app, "GET", "/v1/me", Some(("authorization", BEARER)), None).await;
    let me: serde_json::Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(
        (
            me["kind"].as_str(),
            me["name"].as_str(),
            me["role"].as_str()
        ),
        (Some("token"), Some("bootstrap"), Some("admin"))
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_wrong_password_and_an_unknown_email_look_the_same() {
    let t = isolated().await;
    let app = app(&t);
    user_with_password(&t, "fi@plant.example", Role::Viewer).await;
    let wrong = call(
        &app,
        "POST",
        "/v1/session",
        None,
        Some(r#"{"email":"fi@plant.example","password":"not the password"}"#),
    )
    .await;
    let unknown = call(
        &app,
        "POST",
        "/v1/session",
        None,
        Some(r#"{"email":"nobody@plant.example","password":"not the password"}"#),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!((unknown.status, &unknown.body), (wrong.status, &wrong.body));
    assert!(session_cookie(&wrong).is_none());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_disabled_user_cannot_sign_in() {
    let t = isolated().await;
    let app = app(&t);
    let u = user_with_password(&t, "gi@plant.example", Role::Viewer).await;
    store::update_user(&t.db, u.id, None, Some(true), None)
        .await
        .unwrap();
    let body = format!(r#"{{"email":"gi@plant.example","password":"{PASSWORD}"}}"#);
    let r = call(&app, "POST", "/v1/session", None, Some(&body)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert!(session_cookie(&r).is_none());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_sixth_failure_is_429_even_with_the_right_password() {
    let t = isolated().await;
    let app = app(&t);
    user_with_password(&t, "hu@plant.example", Role::Viewer).await;
    for _ in 0..5 {
        let r = call(
            &app,
            "POST",
            "/v1/session",
            None,
            Some(r#"{"email":"hu@plant.example","password":"wrong wrong wrong"}"#),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let body = format!(r#"{{"email":"hu@plant.example","password":"{PASSWORD}"}}"#);
    let r = call(&app, "POST", "/v1/session", None, Some(&body)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.body);
    assert!(session_cookie(&r).is_none());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn sign_out_ends_the_session() {
    let t = isolated().await;
    let app = app(&t);
    user_with_password(&t, "io@plant.example", Role::Viewer).await;
    let body = format!(r#"{{"email":"io@plant.example","password":"{PASSWORD}"}}"#);
    let cookie =
        session_cookie(&call(&app, "POST", "/v1/session", None, Some(&body)).await).unwrap();
    let auth = Some(("cookie", cookie.as_str()));
    let r = call(&app, "DELETE", "/v1/session", auth, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let cleared = r
        .headers
        .get(axum::http::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    assert_eq!(
        call(&app, "GET", "/v1/me", auth, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn no_password_reaches_the_audit_trail() {
    let t = isolated().await;
    let app = app(&t);
    call(
        &app,
        "POST",
        "/v1/setup",
        None,
        Some(&setup_body("root@plant.example")),
    )
    .await;
    let body = format!(r#"{{"email":"root@plant.example","password":"{PASSWORD}"}}"#);
    call(&app, "POST", "/v1/session", None, Some(&body)).await;
    call(
        &app,
        "POST",
        "/v1/session",
        None,
        Some(r#"{"email":"root@plant.example","password":"a wrong guess here"}"#),
    )
    .await;
    let rows = t
        .db
        .query("SELECT action, coalesce(document::text, ''), coalesce(detail, '') FROM control_audit WHERE action IN ('setup','sign_in')", &[])
        .await
        .unwrap();
    assert!(
        rows.len() >= 3,
        "setup and both sign-ins should be recorded, got {}",
        rows.len()
    );
    for r in &rows {
        let (doc, detail): (String, String) = (r.get(1), r.get(2));
        for secret in [PASSWORD, "a wrong guess here"] {
            assert!(
                !doc.contains(secret) && !detail.contains(secret),
                "a password reached the trail: {doc} / {detail}"
            );
        }
    }
    t.drop_schema().await;
}

// ---- Task 7: administering users and tokens; reading the trail ----

async fn signed_in(app: &axum::Router, email: &str, password: &str) -> Option<String> {
    let body = format!(r#"{{"email":"{email}","password":"{password}"}}"#);
    session_cookie(&call(app, "POST", "/v1/session", None, Some(&body)).await)
}

fn json(r: &support::Reply) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_admin_creates_a_user_who_can_then_sign_in() {
    let t = isolated().await;
    let app = app(&t);
    let (_, admin) = as_user(&t, Role::Admin).await;
    let auth = Some(("cookie", admin.as_str()));
    let body = r#"{"email":"New@Plant.Example","name":"New","role":"editor","password":"temporary password 1"}"#;
    let r = call(&app, "POST", "/v1/users", auth, Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let made = json(&r);
    assert_eq!(
        (made["email"].as_str(), made["role"].as_str()),
        (Some("new@plant.example"), Some("editor"))
    );
    assert!(!r.body.contains("password"), "{}", r.body);

    assert_eq!(
        call(&app, "POST", "/v1/users", auth, Some(body))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let list = call(&app, "GET", "/v1/users", auth, None).await;
    assert!(
        list.body.contains("new@plant.example") && !list.body.contains("argon2"),
        "{}",
        list.body
    );
    assert!(signed_in(&app, "new@plant.example", "temporary password 1")
        .await
        .is_some());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn creating_a_user_with_a_role_that_does_not_exist_is_400() {
    let t = isolated().await;
    let app = app(&t);
    let (_, admin) = as_user(&t, Role::Admin).await;
    let body = r#"{"email":"x@plant.example","name":"X","role":"superuser","password":"temporary password 1"}"#;
    let r = call(
        &app,
        "POST",
        "/v1/users",
        Some(("cookie", admin.as_str())),
        Some(body),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn demoting_the_last_admin_is_409() {
    let t = isolated().await;
    let app = app(&t);
    let (me, admin) = as_user(&t, Role::Admin).await;
    let auth = Some(("cookie", admin.as_str()));
    let uri = format!("/v1/users/{}", me.id);
    let r = call(&app, "PATCH", &uri, auth, Some(r#"{"role":"viewer"}"#)).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert!(
        r.body.contains("this would leave no enabled administrator"),
        "{}",
        r.body
    );
    let r = call(&app, "PATCH", &uri, auth, Some(r#"{"disabled":true}"#)).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let r = call(
        &app,
        "PATCH",
        "/v1/users/987654",
        auth,
        Some(r#"{"name":"x"}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_user_changes_their_own_password_only_with_the_current_one() {
    let t = isolated().await;
    let app = app(&t);
    let u = user_with_password(&t, "jo@plant.example", Role::Viewer).await;
    let cookie = signed_in(&app, "jo@plant.example", PASSWORD).await.unwrap();
    let auth = Some(("cookie", cookie.as_str()));
    let uri = format!("/v1/users/{}/password", u.id);

    let r = call(
        &app,
        "POST",
        &uri,
        auth,
        Some(r#"{"password":"a brand new password","current":"not my password"}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    let r = call(
        &app,
        "POST",
        &uri,
        auth,
        Some(r#"{"password":"a brand new password"}"#),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "no current password was accepted: {}",
        r.body
    );

    let body = format!(r#"{{"password":"a brand new password","current":"{PASSWORD}"}}"#);
    let r = call(&app, "POST", &uri, auth, Some(&body)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        call(&app, "GET", "/v1/me", auth, None).await.status,
        StatusCode::UNAUTHORIZED,
        "the old session survived"
    );
    let fresh = session_cookie(&r).expect("the person who changed it stays signed in");
    assert_eq!(
        call(
            &app,
            "GET",
            "/v1/me",
            Some(("cookie", fresh.as_str())),
            None
        )
        .await
        .status,
        StatusCode::OK
    );
    assert!(signed_in(&app, "jo@plant.example", "a brand new password")
        .await
        .is_some());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_viewer_cannot_set_someone_elses_password() {
    let t = isolated().await;
    let app = app(&t);
    let other = user_with_password(&t, "ka@plant.example", Role::Admin).await;
    let (_, viewer) = as_user(&t, Role::Viewer).await;
    let uri = format!("/v1/users/{}/password", other.id);
    let body = format!(r#"{{"password":"hijacked password!","current":"{PASSWORD}"}}"#);
    let r = call(
        &app,
        "POST",
        &uri,
        Some(("cookie", viewer.as_str())),
        Some(&body),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_admin_resets_someone_elses_password_without_theirs() {
    let t = isolated().await;
    let app = app(&t);
    let u = user_with_password(&t, "li@plant.example", Role::Viewer).await;
    let (_, admin) = as_user(&t, Role::Admin).await;
    let uri = format!("/v1/users/{}/password", u.id);
    let r = call(
        &app,
        "POST",
        &uri,
        Some(("cookie", admin.as_str())),
        Some(r#"{"password":"reset by the admin"}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert!(signed_in(&app, "li@plant.example", "reset by the admin")
        .await
        .is_some());
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_token_is_shown_once_and_works_until_revoked() {
    let t = isolated().await;
    let app = app(&t);
    let (_, admin) = as_user(&t, Role::Admin).await;
    let auth = Some(("cookie", admin.as_str()));
    let r = call(
        &app,
        "POST",
        "/v1/tokens",
        auth,
        Some(r#"{"name":"exporter","role":"viewer"}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.body);
    let made = json(&r);
    let secret = made["token"].as_str().expect("the secret").to_string();
    let bearer = format!("Bearer {secret}");
    let tok = Some(("authorization", bearer.as_str()));
    assert_eq!(
        call(&app, "GET", "/v1/lines", tok, None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "POST", "/v1/models:validate", tok, Some("{}"))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    let list = call(&app, "GET", "/v1/tokens", auth, None).await;
    assert!(
        list.body.contains("exporter")
            && !list.body.contains(&secret)
            && !list.body.contains(r#""token""#),
        "{}",
        list.body
    );
    let r = call(
        &app,
        "DELETE",
        &format!("/v1/tokens/{}", made["id"]),
        auth,
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);
    assert_eq!(
        call(&app, "GET", "/v1/lines", tok, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn the_audit_lists_newest_first_and_caps_the_limit() {
    let t = isolated().await;
    let app = app(&t);
    let (_, admin) = as_user(&t, Role::Admin).await;
    t.db.execute(
        "INSERT INTO control_audit (at, actor, action, subject, outcome, detail)
         SELECT now() - make_interval(secs => g), 'test', 'activate', 's' || g, 'accepted', 'seeded'
           FROM generate_series(1, 600) g",
        &[],
    )
    .await
    .unwrap();
    let auth = Some(("cookie", admin.as_str()));
    let r = call(&app, "GET", "/v1/audit?limit=1000", auth, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let entries = json(&r)["entries"].as_array().unwrap().clone();
    assert_eq!(entries.len(), 500);
    assert!(entries[0].get("document").is_none(), "{}", entries[0]);
    let at: Vec<String> = entries
        .iter()
        .map(|e| e["at"].as_str().unwrap().to_string())
        .collect();
    let parsed: Vec<chrono::DateTime<chrono::Utc>> =
        at.iter().map(|s| s.parse().unwrap()).collect();
    assert!(parsed.windows(2).all(|w| w[0] >= w[1]), "not newest first");

    let first = json(&call(&app, "GET", "/v1/audit?limit=2", auth, None).await)["entries"].clone();
    let before = first[1]["id"].as_i64().unwrap();
    let next = json(
        &call(
            &app,
            "GET",
            &format!("/v1/audit?limit=2&before={before}"),
            auth,
            None,
        )
        .await,
    )["entries"]
        .clone();
    // Two pages of two are the first four entries, in order, with no gap or repeat.
    let four = json(&call(&app, "GET", "/v1/audit?limit=4", auth, None).await)["entries"].clone();
    let ids = |v: &serde_json::Value| -> Vec<i64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(
        [ids(&first), ids(&next)].concat(),
        ids(&four),
        "paging skipped or repeated an entry"
    );
    assert_eq!(
        json(&call(&app, "GET", "/v1/audit", auth, None).await)["entries"]
            .as_array()
            .unwrap()
            .len(),
        100
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_editor_cannot_reach_any_admin_route() {
    let t = isolated().await;
    let app = app(&t);
    let (_, editor) = as_user(&t, Role::Editor).await;
    let auth = Some(("cookie", editor.as_str()));
    for (method, uri, body) in [
        ("GET", "/v1/users", None),
        (
            "POST",
            "/v1/users",
            Some(r#"{"email":"a@b.c","name":"A","role":"admin","password":"long enough pass"}"#),
        ),
        ("PATCH", "/v1/users/1", Some(r#"{"role":"admin"}"#)),
        ("GET", "/v1/tokens", None),
        ("POST", "/v1/tokens", Some(r#"{"name":"x","role":"admin"}"#)),
        ("DELETE", "/v1/tokens/1", None),
        ("GET", "/v1/audit", None),
    ] {
        let r = call(&app, method, uri, auth, body).await;
        assert_eq!(
            r.status,
            StatusCode::FORBIDDEN,
            "{method} {uri}: {}",
            r.body
        );
    }
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn administering_is_audited_under_the_admins_name() {
    let t = isolated().await;
    let app = app(&t);
    let (admin_user, admin) = as_user(&t, Role::Admin).await;
    let auth = Some(("cookie", admin.as_str()));
    call(&app, "POST", "/v1/users", auth, Some(r#"{"email":"au@plant.example","name":"A","role":"viewer","password":"temporary password 1"}"#)).await;
    call(
        &app,
        "POST",
        "/v1/tokens",
        auth,
        Some(r#"{"name":"audited","role":"viewer"}"#),
    )
    .await;
    let rows = t
        .db
        .query("SELECT action, actor, coalesce(document::text,'') FROM control_audit WHERE action IN ('user_create','token_create')", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for r in &rows {
        let (actor, doc): (String, String) = (r.get(1), r.get(2));
        assert_eq!(
            actor,
            format!("user:{}:{}", admin_user.id, admin_user.email)
        );
        assert!(!doc.contains("temporary password 1"), "{doc}");
    }
    t.drop_schema().await;
}

// ---- Final review fixes ----

#[tokio::test]
#[ignore = "needs the compose database"]
async fn concurrent_guesses_cannot_outrun_the_throttle() {
    let t = isolated().await;
    let app = app(&t);
    user_with_password(&t, "par@plant.example", Role::Viewer).await;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let app = app.clone();
        set.spawn(async move {
            call(
                &app,
                "POST",
                "/v1/session",
                None,
                Some(r#"{"email":"par@plant.example","password":"wrong wrong wrong"}"#),
            )
            .await
            .status
        });
    }
    let mut throttled = 0;
    while let Some(s) = set.join_next().await {
        if s.unwrap() == StatusCode::TOO_MANY_REQUESTS {
            throttled += 1;
        }
    }
    assert_eq!(
        throttled, 3,
        "eight concurrent guesses: only five may be checked"
    );
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_throttled_attempt_writes_no_audit_row() {
    let t = isolated().await;
    let app = app(&t);
    user_with_password(&t, "aud@plant.example", Role::Viewer).await;
    for _ in 0..9 {
        call(
            &app,
            "POST",
            "/v1/session",
            None,
            Some(r#"{"email":"aud@plant.example","password":"wrong wrong wrong"}"#),
        )
        .await;
    }
    let n: i64 =
        t.db.query_one(
            "SELECT count(*) FROM control_audit WHERE action = 'sign_in'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 5, "only the five checked attempts are recorded");
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn an_absurdly_long_email_is_refused_before_anything_is_recorded() {
    let t = isolated().await;
    let app = app(&t);
    let long = format!("{}@plant.example", "a".repeat(300));
    let body = format!(r#"{{"email":"{long}","password":"wrong wrong wrong"}}"#);
    let r = call(&app, "POST", "/v1/session", None, Some(&body)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    let n: i64 =
        t.db.query_one("SELECT count(*) FROM control_audit", &[])
            .await
            .unwrap()
            .get(0);
    assert_eq!(n, 0);
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn setup_and_sign_in_refuse_a_body_that_is_not_json() {
    // A cross-site page can send text/plain without a preflight; it cannot
    // send application/json without one, and this API never grants one.
    let t = isolated().await;
    let app = app(&t);
    let r = support::call_typed(
        &app,
        "POST",
        "/v1/setup",
        "text/plain",
        &setup_body("evil@x.example"),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{}", r.body);
    assert_eq!(
        store::user_count(&t.db).await.unwrap(),
        0,
        "a text/plain setup created someone"
    );
    let r = support::call_typed(
        &app,
        "POST",
        "/v1/session",
        "text/plain;charset=UTF-8",
        r#"{"email":"a@b.c","password":"x"}"#,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{}", r.body);
    let r = support::call_typed(
        &app,
        "POST",
        "/v1/setup",
        "application/json; charset=utf-8",
        &setup_body("ok@x.example"),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::CREATED,
        "a charset parameter must still be JSON: {}",
        r.body
    );
    t.drop_schema().await;
}
