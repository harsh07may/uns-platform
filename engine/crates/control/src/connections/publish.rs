//! Sending each runtime the document its connections compile to.
//!
//! One task does it, from what the database says is still to be sent. A change
//! made while the broker was away, or just before this service stopped, is sent
//! when it can be.

use std::sync::Arc;
use std::time::Duration;

use super::{compile, from_configuration, store, Connection, Runtime};
use crate::http::AppState;
use crate::runtimes::{desired_topic, Floor};

const EVERY: Duration = Duration::from_secs(1);

/// How long the broker connection has to have been up. The revision to use
/// comes from what the broker retains, which arrives just after connecting; a
/// document sent before that could carry a revision the runtime has already
/// passed, and it ignores those without a word.
const SETTLED: u32 = 3;

pub async fn run(s: Arc<AppState>) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut up = 0;
    let mut failing = false;
    loop {
        every.tick().await;
        up = if s.link.is_up() { up + 1 } else { 0 };
        if up < SETTLED {
            continue;
        }
        let done = match import(&s).await {
            Ok(()) => publish_waiting(&s).await,
            Err(e) => Err(e),
        };
        let sent = crate::integrations::publish::publish_waiting(&s).await;
        match done.and(sent) {
            Ok(()) => failing = false,
            Err(e) if !failing => {
                failing = true;
                tracing::error!(error = %e, "a program could not be sent what to do; trying again");
            }
            Err(_) => {}
        }
    }
}

/// Makes connections of the configurations that were written before there were
/// any, so that what an install already reads is there to be seen and changed.
pub async fn import(s: &AppState) -> Result<(), String> {
    let e = |e: tokio_postgres::Error| e.to_string();
    if !store::import_is_due(&s.db).await.map_err(e)? {
        return Ok(());
    }
    let written = s.cache.read().await.desired.clone();
    let found: Vec<Connection> = written.values().flat_map(from_configuration).collect();
    store::import(&s.db, &found).await.map_err(e)?;
    if !found.is_empty() {
        tracing::info!(
            connections = found.len(),
            "made connections of the configurations there were"
        );
    }
    Ok(())
}

/// Makes connections of what `runtime` was told to read by hand, if it has none
/// yet. The next document it is sent is made from its connections alone.
pub async fn adopt(s: &AppState, runtime: &str) -> Result<(), tokio_postgres::Error> {
    let written = s.cache.read().await.desired.get(runtime).cloned();
    let found = written.as_ref().map(from_configuration).unwrap_or_default();
    if found.is_empty() {
        return Ok(());
    }
    store::adopt(&s.db, runtime, &found).await
}

/// Publishes for every runtime that is waiting, and says how many it did.
pub async fn publish_waiting(s: &AppState) -> Result<usize, String> {
    let waiting = store::unpublished(&s.db).await.map_err(|e| e.to_string())?;
    let mut done = 0;
    let mut failed = None;
    for (runtime, connections) in waiting {
        // One that cannot be sent does not hold back the others.
        match publish_one(s, &runtime, &connections).await {
            Ok(()) => done += 1,
            Err(e) => failed = Some(format!("{}: {e}", runtime.id)),
        }
    }
    failed.map_or(Ok(done), Err)
}

async fn publish_one(
    s: &AppState,
    runtime: &Runtime,
    connections: &[Connection],
) -> Result<(), String> {
    let floor = {
        let cache = s.cache.read().await;
        Floor::of(
            cache.health.get(&runtime.id),
            cache.desired.get(&runtime.id),
        )
    };
    let revision = floor.highest().unwrap_or(0).max(runtime.revision) + 1;
    let doc = compile(&runtime.id, connections, revision);
    contracts::shape::validate_document(&doc).map_err(|p| p.join("; "))?;
    let payload = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    s.publisher
        .publish_retained(&desired_topic(&runtime.id), payload)
        .await?;
    store::published(&s.db, &runtime.id, runtime.wanted, revision)
        .await
        .map_err(|e| e.to_string())?;
    tracing::info!(runtime = %runtime.id, revision, "published its connections");
    Ok(())
}
