//! The database work that takes more than one statement, on a connection of
//! its own and one piece at a time.
//!
//! Requests share one client, and one client is one conversation: a statement
//! another request sends between a `BEGIN` and a `ROLLBACK` is rolled back
//! with it, after its own request was told it was stored.

use modelling::model::{Model, ModelError};
use modelling::schema::{self, Activated, Audit};
use tokio::sync::Mutex;
use tokio_postgres::Client;

use std::collections::{BTreeMap, BTreeSet};

use crate::backup::store::{self as backup, Refused};
use crate::backup::Contents;
use crate::bundle::{self, Bundle, Parts, Plan};
use crate::seal::Sealer;
use crate::storage;

pub struct Transactions(Mutex<Client>);

impl Transactions {
    pub fn on(client: Client) -> Self {
        Self(Mutex::new(client))
    }

    pub async fn load_models(&self) -> Result<Vec<Model>, ModelError> {
        schema::load_models(&*self.0.lock().await).await
    }

    pub async fn load_model(&self, revision: &str) -> Result<Option<Model>, ModelError> {
        schema::load_model(&*self.0.lock().await, revision).await
    }

    pub async fn store_draft(&self, m: &Model, by: Option<&Audit<'_>>) -> Result<(), ModelError> {
        schema::store_draft(&*self.0.lock().await, m, by).await
    }

    pub async fn activate(
        &self,
        rev: &str,
        by: Option<&Audit<'_>>,
    ) -> Result<Activated, ModelError> {
        schema::activate(&*self.0.lock().await, rev, by).await
    }

    pub async fn delete_draft(&self, rev: &str, by: Option<&Audit<'_>>) -> Result<(), ModelError> {
        schema::delete_draft(&*self.0.lock().await, rev, by).await
    }

    /// The setup as it is at one moment.
    pub async fn export_bundle(&self, site: &str, parts: Parts) -> Result<Bundle, String> {
        let client = self.0.lock().await;
        in_one(&client, async {
            let here = bundle::store::here(&client).await?;
            Ok(bundle::export(&here, site, parts))
        })
        .await
    }

    /// What the bundle would do, of one moment.
    pub async fn check_bundle(&self, b: &Bundle, site: &str) -> Result<Plan, String> {
        let client = self.0.lock().await;
        in_one(&client, async {
            let here = bundle::store::here(&client).await?;
            Ok(bundle::plan(b, &here, site, None, &BTreeSet::new()))
        })
        .await
    }

    /// Brings in what is chosen: all of it or none.
    pub async fn import_bundle(
        &self,
        b: &Bundle,
        site: &str,
        chosen: &BTreeSet<String>,
        as_new: &BTreeSet<String>,
        by: &str,
    ) -> Result<Plan, String> {
        let client = self.0.lock().await;
        in_one(&client, async {
            let here = bundle::store::here(&client).await?;
            let plan = bundle::plan(b, &here, site, Some(chosen), as_new);
            bundle::store::write(&client, &plan, &here, by).await?;
            Ok(plan)
        })
        .await
    }

    /// Every table that a backup holds, of one moment.
    pub async fn dump(
        &self,
    ) -> Result<
        (
            BTreeMap<String, Vec<serde_json::Value>>,
            BTreeMap<String, i64>,
        ),
        String,
    > {
        let client = self.0.lock().await;
        in_one(&client, backup::dump(&client)).await
    }

    /// Writes a backup into an empty install: all of it or none.
    pub async fn restore(
        &self,
        contents: Contents,
        key: Option<&Sealer>,
    ) -> Result<Vec<String>, Refused> {
        let client = self.0.lock().await;
        // Read committed: what another has just written must be seen.
        client.batch_execute("BEGIN").await?;
        match backup::restore(&client, contents, key).await {
            Ok(todo) => {
                client.batch_execute("COMMIT").await?;
                Ok(todo)
            }
            Err(e) => {
                let _ = client.batch_execute("ROLLBACK").await;
                Err(e)
            }
        }
    }

    pub async fn keep_readings(&self, days: Option<i32>, by: &Audit<'_>) -> Result<(), ModelError> {
        storage::keep(&*self.0.lock().await, days, by).await
    }
}

/// Runs `body` in one transaction on a connection nothing else is using.
async fn in_one<T>(
    client: &Client,
    body: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let words = |e: tokio_postgres::Error| e.to_string();
    client
        .batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ")
        .await
        .map_err(words)?;
    match body.await {
        Ok(value) => {
            client.batch_execute("COMMIT").await.map_err(words)?;
            Ok(value)
        }
        Err(e) => {
            let _ = client.batch_execute("ROLLBACK").await;
            Err(e)
        }
    }
}
