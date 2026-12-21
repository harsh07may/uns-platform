//! Who may call what, through the router, against an isolated schema.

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
