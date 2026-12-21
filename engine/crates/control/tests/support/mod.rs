//! A Postgres schema of the test's own, so identity tests can start from an
//! empty `users` table on the shared stack database without touching anyone
//! else's rows.

#![allow(dead_code)]

use std::sync::Arc;

use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

pub async fn connect() -> Client {
    let url = std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| DATABASE_URL.to_string());
    let (client, connection) = tokio_postgres::connect(&url, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {url} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client
}

pub struct Isolated {
    pub db: Arc<Client>,
    pub schema: String,
}

/// A fresh schema first on the search path, with the identity and model
/// tables created in it. `public` stays on the path for extensions.
pub async fn isolated() -> Isolated {
    let mut suffix = [0u8; 6];
    getrandom::fill(&mut suffix).expect("random");
    let schema = format!(
        "idt_{}",
        suffix.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let db = connect().await;
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema}, public;"
    ))
    .await
    .expect("create the test schema");
    modelling::schema::ensure_schema(&db).await.expect("model schema");
    control::identity::store::ensure_schema(&db)
        .await
        .expect("identity schema");
    Isolated {
        db: Arc::new(db),
        schema,
    }
}

impl Isolated {
    pub async fn drop_schema(self) {
        let admin = connect().await;
        admin
            .batch_execute(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .await
            .expect("drop the test schema");
    }
}
