//! Sending `egress` its document. `connections::publish` decides when.

use super::{compile, store, EGRESS};
use crate::http::AppState;
use crate::runtimes::{desired_topic, Floor};

/// Publishes the document if something in it has changed since the last time.
pub async fn publish_waiting(s: &AppState) -> Result<(), String> {
    let e = |e: tokio_postgres::Error| e.to_string();
    let (document, destinations, routes) = store::everything(&s.db).await.map_err(e)?;
    if document.published >= document.wanted {
        return Ok(());
    }
    let floor = {
        let cache = s.cache.read().await;
        Floor::of(cache.health.get(EGRESS), cache.desired.get(EGRESS))
    };
    let revision = floor.highest().unwrap_or(0).max(document.revision) + 1;
    let doc = compile(&destinations, &routes, revision);
    contracts::shape::validate_egress(&doc).map_err(|p| p.join("; "))?;
    let payload = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    s.publisher
        .publish_retained(&desired_topic(EGRESS), payload)
        .await?;
    store::published(&s.db, document.wanted, revision)
        .await
        .map_err(e)?;
    tracing::info!(
        revision,
        routes = routes.len(),
        "published the integrations"
    );
    Ok(())
}
