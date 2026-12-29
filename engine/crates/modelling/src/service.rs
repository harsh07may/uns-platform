//! Boot, and the processing task.
//!
//! The binary is thin: it owns the sockets and the signal handlers, and this
//! module owns the order things happen in and the loop that does the work.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use std::future::Future;

use chrono::{DateTime, Utc};
use rumqttc::v5::mqttbytes::v5::{Packet, Publish};
use rumqttc::v5::Event;
use thiserror::Error;
use tokio::sync::mpsc::UnboundedSender;
use tokio_postgres::Client;

use crate::broker;

use crate::checkpoint::{self, CheckpointError};
use crate::metrics::{Id, Metrics};
use crate::model::{self, validate, Model, ModelError};
use crate::publish::Message;
use crate::replay::{self, ReplayError};
use crate::router::{Config, Router};
use crate::schema;

/// What boot does, in the order it does it. The order is the design, and the
/// test that pins it exists because getting it wrong is silent until a first
/// start on a fresh install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootStep {
    /// Create the engine's tables. Before `Restore`, which does not create
    /// its own: a fresh install that restored first would die with "relation
    /// engine_checkpoints does not exist" instead of getting `None` and
    /// starting clean.
    EnsureSchema,
    /// Seed any model files the operator named.
    Seed,
    LoadModels,
    Restore,
    /// Read `samples` back from each source's watermark, with publishing
    /// suppressed and no sealing, so replayed data -- late by definition -- is
    /// not dropped by a lateness horizon, and nothing already announced is
    /// announced again.
    Replay,
    EnablePublishing,
}

pub const BOOT_SEQUENCE: &[BootStep] = &[
    BootStep::EnsureSchema,
    BootStep::Seed,
    BootStep::LoadModels,
    BootStep::Restore,
    BootStep::Replay,
    BootStep::EnablePublishing,
];

#[derive(Debug, Error)]
pub enum BootError {
    #[error("model: {0}")]
    Model(#[from] ModelError),
    #[error("checkpoint: {0}")]
    Checkpoint(#[from] CheckpointError),
    #[error("replay: {0}")]
    Replay(#[from] ReplayError),
}

/// Runs `BOOT_SEQUENCE` and returns a router that is ready to join the live
/// stream.
pub async fn boot(
    client: &Client,
    seeds: &[PathBuf],
    config: Config,
    metrics: Arc<Metrics>,
    replay_batch: usize,
) -> Result<Router, BootError> {
    schema::ensure_schema(client).await?;
    checkpoint::ensure_schema(client).await?;

    for path in seeds {
        let seed = schema::seed_from_json(client, path).await?;
        // Said at info, and said plainly, because "stored as a draft" reads
        // like a failed seed otherwise. Once an operator has activated their
        // own revision of a line, the fixture for that line is seeded as a
        // draft and never takes effect again.
        tracing::info!(
            revision = %seed.revision,
            outcome = seed.outcome.as_str(),
            path = %path.display(),
            "seeded model"
        );
    }

    let (models, rejected) = accept(schema::load_models(client).await?);
    metrics.set(Id::ModelsRejected, rejected);

    let mut restored = HashMap::new();
    for m in &models {
        if let Some(cp) = checkpoint::restore(client, &m.revision).await? {
            tracing::info!(revision = %m.revision, saved_at = %cp.saved_at, "restored checkpoint");
            restored.insert(m.revision.clone(), cp);
        }
    }

    let mut router = Router::new(models, restored, config, metrics.clone());
    metrics.set_models_loaded(router.model_count() as u64);

    let legs = router.replay_legs();
    if !legs.is_empty() {
        metrics.set_replaying(true);
        for leg in &legs {
            let started = std::time::Instant::now();
            replay::replay(client, leg.from, &leg.topics, replay_batch, |row| {
                router.on_replay_row(&row, Utc::now());
            })
            .await?;
            tracing::info!(
                model = %leg.model,
                source = %leg.source.0,
                from = %leg.from,
                ms = started.elapsed().as_millis() as u64,
                "replayed"
            );
        }
        metrics.set_replaying(false);
    }

    router.set_publishing(true);
    metrics.set_booted();
    Ok(router)
}

/// Which of the stored models can run, and how many cannot.
///
/// A model that fails validation is left out, not fatal: the control API
/// writes these tables, and one bad row must not stop the others.
pub fn accept(stored: Vec<Model>) -> (Vec<Model>, u64) {
    let mut models = Vec::new();
    let mut rejected = 0;
    // The topic each accepted model has claimed, and which revision claimed it.
    let mut claimed: HashMap<String, String> = HashMap::new();
    for m in stored {
        match validate(&m) {
            Ok(()) => {
                // `revision` is identity and version at once in the `models`
                // table, and `seed_from_json` clears only the revision it
                // writes. So bumping a revision does not replace a model: both
                // rows load, both publish to the same topics, and each keeps
                // its own `seq`. They then emit identical (topic, time, seq)
                // triples, the historian's `samples_dedup` drops whichever
                // lands second -- silently, and not reliably the same one --
                // and the retained state topic flaps between two models'
                // values. That breaks the rule that a published number may be
                // revised but never silently, because `seq` stops being a
                // per-topic ordinal the moment two writers share a topic.
                //
                // So refuse the collision. Models arrive ordered by revision,
                // so the first to claim a topic keeps it and later ones are
                // refused: deterministic, and never a guess about which
                // revision was meant. A revision string cannot answer that --
                // it is not ordered by age -- so guessing "the newest" would be
                // wrong by construction. This is a refusal, not an upgrade
                // path: removing the old row is the operator's job.
                let paths = model::published_paths(&m);
                if let Some((topic, holder)) = paths.iter().find_map(|p| claimed.get_key_value(p)) {
                    rejected += 1;
                    tracing::error!(revision = %m.revision, conflicts_with = %holder, topic = %topic,
                        "two models publish to one topic and this one will not run; \
                         if this is a new revision of the same model, remove the old row");
                } else {
                    for p in paths {
                        claimed.insert(p, m.revision.clone());
                    }
                    models.push(m);
                }
            }
            Err(problems) => {
                rejected += 1;
                tracing::error!(revision = %m.revision, problems = ?problems,
                    "stored model is not valid and will not run");
            }
        }
    }
    (models, rejected)
}

/// The lines the engine should be running, as the database has them now.
#[derive(Debug)]
pub struct Adoption {
    pub models: Vec<Model>,
    pub rejected: u64,
    /// The last `seq` each topic reached, from the stored checkpoints.
    pub seqs: HashMap<String, i64>,
}

/// Notices that somebody activated a line.
///
/// It asks rather than being told: a notification is lost with the connection
/// it would have come down, and would need this behind it anyway.
#[derive(Debug, Default)]
pub struct Watcher {
    /// The active revisions last looked at, the refused ones included, so that
    /// a line which cannot run is tried once and not every time.
    seen: Option<Vec<String>>,
}

impl Watcher {
    /// What to run, if that has changed since the last call. The first call
    /// always answers: something may have been activated while the engine was
    /// replaying.
    pub async fn poll(&mut self, client: &Client) -> Result<Option<Adoption>, BootError> {
        let active = schema::active_revisions(client).await?;
        if self.seen.as_ref() == Some(&active) {
            return Ok(None);
        }
        let stored = schema::load_models(client).await?;
        let looked_at = stored.iter().map(|m| m.revision.clone()).collect();
        let (models, rejected) = accept(stored);
        let mut seqs: HashMap<String, i64> = HashMap::new();
        for m in &models {
            if let Some(cp) = checkpoint::restore(client, &m.revision).await? {
                for (topic, seq) in cp.seq {
                    let known = seqs.entry(topic).or_insert(seq);
                    *known = (*known).max(seq);
                }
            }
        }
        self.seen = Some(looked_at);
        Ok(Some(Adoption {
            models,
            rejected,
            seqs,
        }))
    }
}

/// Gives the router what the watcher found. Returns what to publish, or
/// `None` when the router is already running exactly that.
pub fn adopt(
    router: &mut Router,
    adoption: Adoption,
    metrics: &Metrics,
    now: DateTime<Utc>,
) -> Option<Vec<Message>> {
    metrics.set(Id::ModelsRejected, adoption.rejected);
    let wanted = adoption.models.iter().map(|m| m.revision.as_str());
    if wanted.eq(router.revisions()) {
        return None;
    }
    let out = router.adopt(adoption.models, adoption.seqs, now);
    metrics.set_models_loaded(router.model_count() as u64);
    Some(out)
}

/// How long one checkpoint save may take. A database that has stopped
/// answering must not wedge the processing task, which is also what
/// acknowledges the broker's messages.
pub const SAVE_TIMEOUT: Duration = Duration::from_secs(10);

/// Saves every model's checkpoint. Returns whether all of them were saved.
pub async fn save_checkpoints(client: &Client, router: &Router, metrics: &Metrics) -> bool {
    let mut ok = true;
    for (model, cp) in router.checkpoints(Utc::now()) {
        match tokio::time::timeout(SAVE_TIMEOUT, checkpoint::save(client, &model, &cp)).await {
            Ok(Ok(())) => metrics.inc(Id::CheckpointsSaved),
            Ok(Err(e)) => {
                ok = false;
                tracing::error!(model, error = %e, "could not save checkpoint");
            }
            Err(_) => {
                ok = false;
                tracing::error!(model, "saving a checkpoint timed out");
            }
        }
    }
    if !ok {
        metrics.inc(Id::CheckpointFailures);
    }
    metrics.set_checkpoint_failing(!ok);
    ok
}

/// Waits until the broker has confirmed everything that was published, and no
/// longer than `limit`.
///
/// The last checkpoint says that it was all said. What is still on its way
/// when the program ends is not said again, so it has to arrive first.
pub async fn confirmed(metrics: &Metrics, limit: Duration) {
    let confirmed = async {
        while metrics.snapshot().get("unconfirmed") > 0.0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(limit, confirmed).await.is_err() {
        tracing::warn!("the broker did not confirm everything that was published");
    }
}

// --- the poll task ---------------------------------------------------------

/// What the poll task hands the processing task.
///
/// A message is the common case by orders of magnitude, so it is held by value:
/// boxing it would add an allocation to every message to save space in the
/// two variants that carry nothing.
#[allow(clippy::large_enum_variant)]
pub enum Incoming {
    Message(Publish),
    /// A broker connection was made: gateways must be re-asked how much they
    /// still have buffered before their windows may seal.
    Connected,
}

/// Where the poll task's events come from. rumqttc's event loop in the binary;
/// a script in the test that pins what the poll task may and may not wait on.
pub trait EventSource: Send {
    fn next_event(&mut self) -> impl Future<Output = Result<Event, String>> + Send;
}

impl EventSource for rumqttc::v5::EventLoop {
    async fn next_event(&mut self) -> Result<Event, String> {
        self.poll().await.map_err(|e| e.to_string())
    }
}

/// The poll task: it does nothing but poll.
///
/// Every message goes down an unbounded channel, so this loop never waits on
/// the task that processes them. That is the whole point of it, and it is why
/// `tx` is an `UnboundedSender`: acknowledging from inside rumqttc's poll loop
/// deadlocked the historian under a burst, because an acknowledgement is a
/// request on a bounded channel only this loop drains, and `poll` returns the
/// ten packets of one read one at a time without re-entering its select. See
/// `main.rs` for the account. Nothing in here may `.await` anything but the
/// next event (and the pause after an error); `on_connect` must not block
/// either, and in the binary it spawns.
///
/// Returns when the processing task is gone, since there is then nothing to
/// feed.
pub async fn pump(
    mut source: impl EventSource,
    tx: UnboundedSender<Incoming>,
    metrics: Arc<Metrics>,
    mut on_connect: impl FnMut() + Send,
) {
    loop {
        match source.next_event().await {
            Ok(Event::Incoming(Packet::Publish(publish))) => {
                metrics.inc(Id::QueueDepth);
                if tx.send(Incoming::Message(publish)).is_err() {
                    return;
                }
            }
            Ok(Event::Incoming(Packet::PubAck(_))) => metrics.dec(Id::Unconfirmed),
            Ok(ref e) if broker::should_subscribe(e) => {
                if tx.send(Incoming::Connected).is_err() {
                    return;
                }
                on_connect();
            }
            Ok(_) => {}
            Err(e) => {
                // rumqttc reconnects on its own, and nothing received is lost:
                // none of it has been acknowledged.
                tracing::warn!(error = %e, "broker connection error");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}
