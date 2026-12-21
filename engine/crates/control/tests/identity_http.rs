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
