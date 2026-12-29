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

    pub async fn keep_readings(&self, days: Option<i32>, by: &Audit<'_>) -> Result<(), ModelError> {
        storage::keep(&*self.0.lock().await, days, by).await
    }
}
