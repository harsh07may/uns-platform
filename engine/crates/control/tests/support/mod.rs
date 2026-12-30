//! A Postgres schema of the test's own, so identity tests can start from an
//! empty `users` table on the shared stack database without touching anyone
//! else's rows.

#![allow(dead_code)]

use std::sync::Arc;

use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

pub async fn connect() -> Client {
    connect_to(None).await
}

async fn connect_to(database: Option<&str>) -> Client {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let mut config: tokio_postgres::Config = url.parse().expect("the database address");
    if let Some(name) = database {
        config.dbname(name);
    }
    let (client, connection) = config
        .connect(NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

/// A whole database of the test's own, as an install has it, for what deletes
/// history or changes how long it is kept. End with [`remove_database`].
pub async fn own_database(name: &str) -> Isolated {
    let admin = connect().await;
    for sql in [
        format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        format!("CREATE DATABASE {name}"),
    ] {
        admin.batch_execute(&sql).await.expect("a database");
    }
    let db = connect_to(Some(name)).await;
    db.batch_execute(include_str!("../../../../../deploy/timescale/init.sql"))
        .await
        .expect("init.sql");
    historian::schema::ensure_units(&db).await.expect("units");
    historian::schema::ensure_summaries(&db)
        .await
        .expect("summaries");
    modelling::schema::ensure_schema(&db)
        .await
        .expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    Isolated {
        db: Arc::new(db),
        second: std::sync::Mutex::new(Some(connect_to(Some(name)).await)),
        schema: "public".to_string(),
    }
}

pub async fn remove_database(name: &str) {
    connect()
        .await
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .await
        .expect("remove the test database");
}

pub struct Isolated {
    pub db: Arc<Client>,
    second: std::sync::Mutex<Option<Client>>,
    pub schema: String,
}

/// A fresh schema first on the search path, with the identity and model
/// tables created in it. `public` stays on the path for extensions.
pub async fn isolated() -> Isolated {
    let mut suffix = [0u8; 6];
    getrandom::fill(&mut suffix).expect("random");
    let schema = format!(
        "idt_{}",
        suffix
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let db = connect().await;
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema}, public;"
    ))
    .await
    .expect("create the test schema");
    modelling::schema::ensure_schema(&db)
        .await
        .expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    control::connections::store::ensure_schema(&db)
        .await
        .expect("connections schema");
    control::integrations::store::ensure_schema(&db)
        .await
        .expect("integrations schema");
    alarms::store::ensure_schema(&db)
        .await
        .expect("alarm schema");
    let second = connect().await;
    second
        .batch_execute(&format!("SET search_path TO {schema}, public;"))
        .await
        .expect("use the test schema");
    Isolated {
        db: Arc::new(db),
        second: std::sync::Mutex::new(Some(second)),
        schema,
    }
}

impl Isolated {
    /// The other connection a router needs. There is one, for one router.
    pub fn transactions(&self) -> control::transactions::Transactions {
        let client = self.second.lock().unwrap().take();
        control::transactions::Transactions::on(client.expect("one router for each schema"))
    }

    pub async fn drop_schema(self) {
        let admin = connect().await;
        admin
            .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .await
            .expect("drop the test schema");
    }
}

pub const BOOTSTRAP: &str = "bootstrap-test-token";

/// The router over an isolated schema, with the bootstrap token above.
pub fn app(t: &Isolated) -> axum::Router {
    app_with(t, control::cache::Cache::default())
}

/// The same, knowing what `cache` says the broker retains.
pub fn app_with(t: &Isolated, cache: control::cache::Cache) -> axum::Router {
    use chrono::Duration;
    use control::health::Link;
    use control::http::{router, AppState};
    use control::metrics::Figures;
    use control::publish::NoPublisher;

    let link = Arc::new(Link::new());
    link.connected();
    router(Arc::new(AppState {
        db: Arc::clone(&t.db),
        transactions: t.transactions(),
        cache: Arc::new(tokio::sync::RwLock::new(cache)),
        token: BOOTSTRAP.to_string(),
        site: "plant-1".to_string(),
        horizon: Duration::seconds(30),
        publisher: Arc::new(NoPublisher),
        writable_roots: vec!["demo".to_string()],
        secure_cookies: false,
        throttle: Default::default(),
        figures: Arc::new(Figures::new()),
        link,
        pending: Default::default(),
        sealer: None,
    }))
}

/// A user of `role` with a live session, made through the store. Returns the
/// user and the `Cookie` header value that carries the session.
pub async fn as_user(
    t: &Isolated,
    role: control::identity::role::Role,
) -> (control::identity::store::User, String) {
    use control::identity::secret::{digest, new_secret};
    use control::identity::store;
    let mut n = [0u8; 4];
    getrandom::fill(&mut n).expect("random");
    let email = format!("u{}@plant.example", u32::from_le_bytes(n));
    let u = store::create_user(
        &t.db,
        &email,
        "Test",
        role,
        "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0$aGFzaA",
    )
    .await
    .expect("create the user");
    let secret = new_secret();
    store::create_session(
        &t.db,
        u.id,
        &digest(&secret),
        chrono::Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .expect("create the session");
    (u, format!("uns_session={secret}"))
}

pub struct Reply {
    pub status: axum::http::StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: String,
}

/// One request through the router. `auth` is a full header line, e.g.
/// `("cookie", "uns_session=…")` or `("authorization", "Bearer …")`.
pub async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    auth: Option<(&str, &str)>,
    body: Option<&str>,
) -> Reply {
    use tower::ServiceExt;
    let mut req = axum::http::Request::builder().method(method).uri(uri);
    if let Some((k, v)) = auth {
        req = req.header(k, v);
    }
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    let req = req
        .body(axum::body::Body::from(body.unwrap_or("").to_string()))
        .expect("build the request");
    let res = app.clone().oneshot(req).await.expect("the router answered");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
        .await
        .expect("the body");
    Reply {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// A second, independent connection onto the same isolated schema, for tests
/// that need two sessions to genuinely overlap.
pub async fn second_connection(t: &Isolated) -> Client {
    let c = connect().await;
    c.batch_execute(&format!("SET search_path TO {}, public", t.schema))
        .await
        .expect("set the search path");
    c
}

/// The `uns_session=…` pair from a reply's `Set-Cookie`, ready to send back.
pub fn session_cookie(r: &Reply) -> Option<String> {
    r.headers
        .get_all(axum::http::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("uns_session=") && !v.starts_with("uns_session=;"))
        .map(|v| v.split(';').next().unwrap_or_default().to_string())
}

/// A request with a body of the given `Content-Type` and no credential.
pub async fn call_typed(
    app: &axum::Router,
    method: &str,
    uri: &str,
    content_type: &str,
    body: &str,
) -> Reply {
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", content_type)
        .body(axum::body::Body::from(body.to_string()))
        .expect("build the request");
    let res = app.clone().oneshot(req).await.expect("the router answered");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("the body");
    Reply {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}
