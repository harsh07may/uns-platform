//! Who may use which endpoint, through the real router.
//!
//! The list here is written out a second time on purpose. Held only against
//! the table the router is made from, a permission typed wrong there would
//! agree with itself.

mod support;

use axum::http::StatusCode;
use control::endpoints::{self, Access};
use control::identity::role::Role;
use support::{app, as_user, call, isolated, BOOTSTRAP};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Least {
    Nobody,
    Viewer,
    Editor,
    Admin,
}
use Least::*;

const WHO: &[(&str, &str, Least)] = &[
    ("get", "/v1/setup", Nobody),
    ("post", "/v1/setup", Nobody),
    ("post", "/v1/session", Nobody),
    ("delete", "/v1/session", Nobody),
    ("get", "/v1/me", Viewer),
    ("get", "/v1/openapi.json", Viewer),
    ("get", "/v1/overview", Viewer),
    ("get", "/v1/history", Viewer),
    ("get", "/v1/history/hourly", Viewer),
    ("get", "/v1/history/chart", Viewer),
    ("get", "/v1/storage", Viewer),
    ("get", "/v1/runtimes", Viewer),
    ("get", "/v1/connections", Viewer),
    ("get", "/v1/connections/{id}", Viewer),
    ("get", "/v1/lines", Viewer),
    ("get", "/v1/lines/revisions/{revision}", Viewer),
    ("get", "/v1/destinations", Viewer),
    ("get", "/v1/destinations/{id}", Viewer),
    ("get", "/v1/routes", Viewer),
    ("get", "/v1/routes/{id}", Viewer),
    ("get", "/v1/alarms", Viewer),
    ("get", "/v1/alarm-rules", Viewer),
    ("get", "/v1/alarm-rules/{id}", Viewer),
    ("get", "/v1/code-tables", Viewer),
    ("get", "/v1/code-tables/{id}", Viewer),
    ("post", "/v1/alarms/{id}/acknowledge", Editor),
    ("post", "/v1/alarms:acknowledge", Editor),
    ("post", "/v1/alarm-rules", Editor),
    ("put", "/v1/alarm-rules/{id}", Editor),
    ("delete", "/v1/alarm-rules/{id}", Editor),
    ("post", "/v1/code-tables", Editor),
    ("put", "/v1/code-tables/{id}", Editor),
    ("delete", "/v1/code-tables/{id}", Editor),
    // Anybody's own; somebody else's is refused by the handler.
    ("post", "/v1/users/{id}/password", Viewer),
    ("post", "/v1/connections", Editor),
    ("put", "/v1/connections/{id}", Editor),
    ("delete", "/v1/connections/{id}", Editor),
    ("post", "/v1/connections:test", Editor),
    ("post", "/v1/connections:browse", Editor),
    ("post", "/v1/lines:validate", Editor),
    ("post", "/v1/lines/revisions", Editor),
    ("delete", "/v1/lines/revisions/{revision}", Editor),
    ("post", "/v1/lines/revisions/{revision}/activate", Editor),
    ("post", "/v1/destinations", Editor),
    ("put", "/v1/destinations/{id}", Editor),
    ("delete", "/v1/destinations/{id}", Editor),
    ("post", "/v1/routes", Editor),
    ("put", "/v1/routes/{id}", Editor),
    ("delete", "/v1/routes/{id}", Editor),
    ("post", "/v1/destinations:test", Editor),
    ("get", "/v1/users", Admin),
    ("post", "/v1/users", Admin),
    ("patch", "/v1/users/{id}", Admin),
    ("get", "/v1/tokens", Admin),
    ("post", "/v1/tokens", Admin),
    ("delete", "/v1/tokens/{id}", Admin),
    ("get", "/v1/audit", Admin),
    ("put", "/v1/storage", Admin),
    ("get", "/v1/backup", Admin),
    ("post", "/v1/backup", Admin),
    ("post", "/v1/backup:restore", Nobody),
    ("get", "/v1/bundle", Editor),
    ("post", "/v1/bundle:check", Editor),
    ("post", "/v1/bundle:import", Editor),
];

/// An address that names something there is none of.
fn address(path: &str) -> String {
    path.replace("{id}", "987654")
        .replace("{revision}", "no-such-revision")
}

#[test]
fn every_endpoint_is_in_the_list() {
    let mut listed: Vec<_> = WHO.iter().map(|(m, p, _)| (*m, *p)).collect();
    let mut served: Vec<_> = endpoints::all()
        .iter()
        .map(|e| (e.method, e.path))
        .collect();
    listed.sort_unstable();
    served.sort_unstable();
    assert_eq!(served, listed);

    let open = endpoints::all()
        .iter()
        .filter(|e| e.access == Access::Open)
        .count();
    assert_eq!(
        open, 5,
        "only signing in and out, and restoring an empty install, is open"
    );
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn each_endpoint_answers_those_it_is_for_and_nobody_else() {
    let t = isolated().await;
    let app = app(&t);
    let mut people = Vec::new();
    for (role, least) in [
        (Role::Viewer, Viewer),
        (Role::Editor, Editor),
        (Role::Admin, Admin),
    ] {
        people.push((least, as_user(&t, role).await.1));
    }
    for &(method, path, needed) in WHO {
        let (method, uri) = (method.to_uppercase(), address(path));
        let body = (method != "GET" && method != "DELETE").then_some("{}");
        if needed == Nobody {
            continue;
        }
        for auth in [
            None,
            Some(("authorization", "Bearer not-the-token")),
            Some(("authorization", "Bearer ")),
            Some(("cookie", "uns_session=not-a-session")),
        ] {
            let r = call(&app, &method, &uri, auth, body).await;
            assert_eq!(r.status, 401, "{method} {uri} to {auth:?}: {}", r.body);
        }
        for (least, cookie) in &people {
            let r = call(&app, &method, &uri, Some(("cookie", cookie)), body).await;
            assert_ne!(r.status, 401, "{method} {uri}: {}", r.body);
            assert_eq!(
                r.status == StatusCode::FORBIDDEN,
                *least < needed,
                "{method} {uri} as {least:?}: {} {}",
                r.status,
                r.body
            );
        }
    }
    t.drop_schema().await;
}

#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_refusal_says_which_role_lacks_what() {
    let t = isolated().await;
    let app = app(&t);
    let (_, viewer) = as_user(&t, Role::Viewer).await;
    let r = call(
        &app,
        "POST",
        "/v1/lines:validate",
        Some(("cookie", &viewer)),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 403);
    assert!(
        r.body.contains("viewer") && r.body.contains("line:write"),
        "{}",
        r.body
    );
    t.drop_schema().await;
}

/// "Sign in" would send somebody after a password for a method that is not
/// there whoever they are.
#[tokio::test]
#[ignore = "needs the compose database"]
async fn a_method_that_is_not_there_is_not_a_question_of_who_asks() {
    let t = isolated().await;
    let app = app(&t);
    let r = call(&app, "PATCH", "/v1/lines", None, None).await;
    assert_eq!(r.status, 405, "{}", r.body);
    for gone in ["/v1/models", "/v1/gateways", "/v1/gateways/edge/config"] {
        let auth = format!("Bearer {BOOTSTRAP}");
        let r = call(&app, "GET", gone, Some(("authorization", &auth)), None).await;
        assert_eq!(r.status, 404, "{gone}");
    }
    t.drop_schema().await;
}
