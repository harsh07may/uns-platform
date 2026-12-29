//! The modelling engine binary: raw tags in, the UNS tree out.
//!
//! The shape of this file is one decision. The MQTT event loop does nothing but
//! poll. Processing runs on its own task, with an unbounded channel between
//! them, and the reason is a deadlock the historian had.
//!
//! rumqttc's acknowledgement is a request on a bounded channel that only its
//! event loop drains, and `readb` buffers up to ten packets per read which
//! `poll` then returns one at a time without re-entering its select, so about
//! one call in ten can drain a request while every message produces one. With
//! processing and polling on one task, the 10,000th unsent acknowledgement
//! parked the task inside `ack` for good: no pings, no work, nothing logged,
//! because `poll` was never called again to notice. The historian carried on
//! reporting itself healthy for twelve minutes. `crates/historian/src/main.rs`
//! has the account in full.
//!
//!   poll task --(messages)--> processing task --(acks, publishes)--> requests
//!        ^                                                               |
//!        +--------------- drained only by the poll task -----------------+
//!
//! The channel is unbounded so the poll task never waits on the processing
//! task, which is what breaks the cycle. It cannot grow without limit: the
//! engine acknowledges by hand, only after a message is handled, so the
//! broker's own Receive Maximum bounds how much is in flight.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use modelling::broker::{self, Dispatch};
use modelling::metrics::{Id, Metrics};
use modelling::router::{Config, Router};
use modelling::service::{self, Adoption, Incoming, Watcher};
use rumqttc::v5::mqttbytes::v5::{Filter, Publish};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::AsyncClient;
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio_postgres::{Client, NoTls};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How often health and metrics are published.
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// How often the database is asked which lines are active. A person who
/// activates one is watching for it.
const WATCH_EVERY: Duration = Duration::from_secs(2);

/// How often open windows are checked for sealing. A window seals on a
/// watermark or a fallback measured in seconds, so a second is fine enough.
const TICK_EVERY: Duration = Duration::from_secs(1);

#[derive(Parser, Debug)]
#[command(about = "Models raw tags into the ISA-95 UNS tree")]
struct Args {
    #[arg(long, default_value = "localhost")]
    mqtt_host: String,
    #[arg(long, default_value_t = 8883)]
    mqtt_port: u16,

    /// TLS material. The certificate's common name is the MQTT username the
    /// broker's ACL is applied to, so it must be `modelling`.
    #[arg(long)]
    ca: String,
    #[arg(long)]
    cert: String,
    #[arg(long)]
    key: String,

    #[arg(long, env = "DATABASE_URL")]
    database_url: String,

    /// Address for GET /metrics and GET /healthz.
    #[arg(long, default_value = ":9104")]
    metrics_addr: String,

    /// Seed every `*.json` model file in this directory at boot. Seeding
    /// replaces a revision, so it is safe to repeat.
    #[arg(long)]
    seed_dir: Option<PathBuf>,

    #[arg(long, default_value_t = 10)]
    checkpoint_secs: u64,

    /// Rows read per query during the start-up replay.
    #[arg(long, default_value_t = 5000)]
    replay_batch: usize,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = Args::parse();
    let metrics = Arc::new(Metrics::new());

    // Up before anything slow, so a boot that takes a while is visible: 503
    // until the stored models have been read, 200 through a replay.
    tokio::spawn(serve_http(args.metrics_addr.clone(), metrics.clone()));

    let db = connect_database(&args.database_url).await?;
    let seeds = seed_files(args.seed_dir.as_deref())?;
    let router = service::boot(
        &db,
        &seeds,
        Config::default(),
        metrics.clone(),
        args.replay_batch,
    )
    .await
    .context("boot")?;

    // What the engine says it is running. The processing task changes it.
    let (loaded, says_loaded) = watch::channel(revisions(&router));
    tracing::info!(revisions = ?*loaded.borrow(), "loaded");

    let (client, eventloop) = connect_broker(&args)?;
    tokio::spawn(report(client.clone(), metrics.clone(), says_loaded));

    let (to_processor, incoming) = mpsc::unbounded_channel::<Incoming>();
    // Shutdown does not travel down the channel: queued behind a backlog it
    // would wait out the whole drain, and the final checkpoint, which a
    // restart during catch-up needs most, would not be written in time.
    let shutdown = Arc::new(tokio::sync::Notify::new());
    // Like shutdown, activations do not queue behind the backlog.
    let (to_adopt, adoptions) = mpsc::unbounded_channel::<Adoption>();
    tokio::spawn(watch_lines(args.database_url.clone(), to_adopt));
    let mut processor = tokio::spawn(process(
        router,
        Io {
            db,
            database_url: args.database_url.clone(),
            client: client.clone(),
            metrics: metrics.clone(),
            checkpoint_every: Duration::from_secs(args.checkpoint_secs),
            loaded,
        },
        incoming,
        adoptions,
        shutdown.clone(),
    ));

    // The poll task is `service::pump`: it does nothing but poll, and the only
    // thing it does on a connection is spawn the subscription.
    let poll_client = client.clone();
    let mut poller = tokio::spawn(service::pump(
        eventloop,
        to_processor.clone(),
        metrics.clone(),
        move || {
            // Every connection, not just the first: see
            // `broker::should_subscribe`. Spawned, not awaited:
            // `subscribe_many` awaits a send on the request channel the poll
            // task alone drains, which is the cycle in the module comment.
            tokio::spawn(subscribe(poll_client.clone()));
        },
    ));

    tracing::info!(version = VERSION, "modelling engine started");

    tokio::select! {
        r = &mut processor => {
            anyhow::bail!("the processing task stopped, and nothing can be modelled: {r:?}");
        }
        r = &mut poller => {
            anyhow::bail!("the poll task stopped, and nothing can be received: {r:?}");
        }
        _ = shutdown_signal() => {
            tracing::info!("shutting down");
            shutdown.notify_one();
            // The processing task saves a last checkpoint and reports what it
            // was holding; give it a bounded time to.
            let _ = tokio::time::timeout(Duration::from_secs(15), &mut processor).await;
            // In a catch-up thousands of messages are on their way. Compose gives
            // this service 30 s to stop.
            service::confirmed(&metrics, Duration::from_secs(15)).await;
            Ok(())
        }
    }
}

async fn subscribe(client: AsyncClient) {
    let filters = broker::SUBSCRIBE_FILTERS
        .iter()
        .map(|f| Filter::new(*f, QoS::AtLeastOnce));
    match client.subscribe_many(filters).await {
        Ok(()) => tracing::info!(filters = ?broker::SUBSCRIBE_FILTERS, "subscribed"),
        Err(e) => {
            tracing::error!(error = %e, "subscribe failed; it will be retried on the next connection")
        }
    }
}

fn revisions(router: &Router) -> Vec<String> {
    router.revisions().into_iter().map(str::to_owned).collect()
}

/// Asks the database which lines are active and passes on what changed. It has
/// a connection of its own, so a slow answer cannot hold up the stream, and
/// while there is no answer the engine goes on with the lines it has.
async fn watch_lines(database_url: String, adoptions: mpsc::UnboundedSender<Adoption>) {
    let mut watcher = Watcher::default();
    let mut db: Option<Client> = None;
    // Said once, not every two seconds for as long as it lasts.
    let mut failing = false;
    let mut every = tokio::time::interval(WATCH_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let looked = tokio::time::timeout(service::SAVE_TIMEOUT, async {
            let client = match db.take().filter(|c| !c.is_closed()) {
                Some(c) => c,
                None => connect_database(&database_url).await?,
            };
            let found = watcher.poll(&client).await;
            db = Some(client);
            anyhow::Ok(found?)
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the database did not answer in time")));
        match looked {
            Ok(found) => {
                failing = false;
                if let Some(adoption) = found {
                    if adoptions.send(adoption).is_err() {
                        return;
                    }
                }
            }
            Err(e) if !failing => {
                failing = true;
                tracing::error!(error = %format!("{e:#}"),
                    "could not read which lines are active; running the ones already loaded");
            }
            Err(_) => {}
        }
    }
}

/// What the processing task talks to.
struct Io {
    db: Client,
    database_url: String,
    client: AsyncClient,
    metrics: Arc<Metrics>,
    checkpoint_every: Duration,
    loaded: watch::Sender<Vec<String>>,
}

/// The processing task: everything that is not polling.
async fn process(
    mut router: Router,
    io: Io,
    mut incoming: mpsc::UnboundedReceiver<Incoming>,
    mut adoptions: mpsc::UnboundedReceiver<Adoption>,
    shutdown: Arc<tokio::sync::Notify>,
) {
    let Io {
        mut db,
        database_url,
        client,
        metrics,
        checkpoint_every,
        loaded,
    } = io;
    // What changed while publishing was off, now that it is on.
    publish_all(&client, router.flush_replayed(), &metrics).await;

    let mut tick = tokio::time::interval(TICK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut checkpoint = tokio::time::interval(checkpoint_every);
    checkpoint.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        // What /healthz reads to tell a stalled task from a quiet one.
        metrics.heartbeat();

        tokio::select! {
            // Biased, and first: a backlog must not be able to starve it.
            biased;
            _ = shutdown.notified() => {
                service::save_checkpoints(&db, &router, &metrics).await;
                router.shutdown();
                return;
            }
            Some(adoption) = adoptions.recv() => {
                // Before, so that a line which leaves can come back and carry
                // on its numbering. After, so that one which came back is not
                // restored from what it was doing when it left.
                service::save_checkpoints(&db, &router, &metrics).await;
                if let Some(out) = service::adopt(&mut router, adoption, &metrics, Utc::now()) {
                    service::save_checkpoints(&db, &router, &metrics).await;
                    publish_all(&client, out, &metrics).await;
                    let now_running = revisions(&router);
                    tracing::info!(revisions = ?now_running, "the active lines changed");
                    let _ = loaded.send(now_running);
                    // The broker answers a subscription with every retained
                    // reading, which is where a new line's first values come
                    // from. Spawned for the reason in `main`.
                    tokio::spawn(subscribe(client.clone()));
                }
            }
            msg = incoming.recv() => match msg {
                Some(Incoming::Message(publish)) => {
                    metrics.dec(Id::QueueDepth);
                    let out = handle(&mut router, &publish);
                    publish_all(&client, out, &metrics).await;
                    acknowledge(&client, &publish).await;
                }
                Some(Incoming::Connected) => {
                    metrics.inc(Id::BrokerConnections);
                    router.on_connected(Utc::now())
                }
                None => {
                    service::save_checkpoints(&db, &router, &metrics).await;
                    router.shutdown();
                    return;
                }
            },
            _ = tick.tick() => publish_all(&client, router.tick(Utc::now()), &metrics).await,
            _ = checkpoint.tick() => {
                // A dropped database connection is permanent for
                // tokio_postgres: later queries on that client all fail.
                if db.is_closed() {
                    tracing::warn!("the database connection is closed; reconnecting");
                    // Bounded like the save: a database that swallows the
                    // connection attempt must not park this task for the
                    // operating system's connect timeout.
                    match tokio::time::timeout(service::SAVE_TIMEOUT, connect_database(&database_url)).await {
                        Ok(Ok(fresh)) => db = fresh,
                        Ok(Err(e)) => tracing::error!(error = %e, "could not reconnect to the database"),
                        Err(_) => tracing::error!("reconnecting to the database timed out"),
                    }
                }
                service::save_checkpoints(&db, &router, &metrics).await;
            }
        }
    }
}

fn handle(router: &mut Router, publish: &Publish) -> Vec<modelling::publish::Message> {
    let topic = String::from_utf8_lossy(&publish.topic);
    let now = Utc::now();
    // Which call this is, including whether the broker handed it over as a
    // retained copy, is `broker::dispatch`'s decision and is tested there.
    // This match only makes the call, and the compiler keeps it exhaustive.
    match broker::dispatch(&topic, publish.retain) {
        Dispatch::RawRetained => router.on_raw_retained(&topic, &publish.payload, now),
        Dispatch::Raw => router.on_raw(&topic, &publish.payload, now),
        Dispatch::Health(gw) => router.on_health(gw, &publish.payload, now),
        Dispatch::Metrics(gw) => {
            router.on_metrics(gw, &publish.payload, now);
            Vec::new()
        }
        Dispatch::Ignore => Vec::new(),
    }
}

async fn publish_all(
    client: &AsyncClient,
    messages: Vec<modelling::publish::Message>,
    metrics: &Metrics,
) {
    for m in messages {
        metrics.inc(Id::Unconfirmed);
        if let Err(e) = client
            .publish(&m.topic, QoS::AtLeastOnce, m.retain, m.payload)
            .await
        {
            metrics.dec(Id::Unconfirmed);
            tracing::warn!(topic = %m.topic, error = %e, "publish failed");
        }
    }
}

/// Acknowledged after the message is handled, which is what lets the broker's
/// Receive Maximum bound the channel. Lost on a crash only in the way the
/// replay from `samples` already covers.
async fn acknowledge(client: &AsyncClient, publish: &Publish) {
    // A QoS 0 message carries no packet id and has nothing to acknowledge.
    if publish.qos == QoS::AtMostOnce {
        return;
    }
    if let Err(e) = client.ack(&ack_for(publish.pkid)).await {
        tracing::warn!(pkid = publish.pkid, error = %e, "acknowledgement failed");
    }
}

/// rumqttc's ack takes a whole Publish but reads only its QoS and packet id.
fn ack_for(pkid: u16) -> Publish {
    let mut publish = Publish::new("", QoS::AtLeastOnce, Vec::new(), None);
    publish.pkid = pkid;
    publish
}

async fn connect_database(url: &str) -> Result<Client> {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .with_context(|| format!("connect to the database at {}", redact(url)))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!(error = %e, "database connection closed");
        }
    });
    Ok(client)
}

/// redact keeps a password out of the log when a connection string is reported.
fn redact(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            if u.password().is_some() {
                let _ = u.set_password(Some("***"));
            }
            u.to_string()
        }
        Err(_) => "the configured database".to_string(),
    }
}

fn seed_files(dir: Option<&std::path::Path>) -> Result<Vec<PathBuf>> {
    let Some(dir) = dir else {
        return Ok(Vec::new());
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read the seed directory {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    Ok(files)
}

fn connect_broker(args: &Args) -> Result<(AsyncClient, rumqttc::v5::EventLoop)> {
    let options = broker::options(broker::Settings {
        host: args.mqtt_host.clone(),
        port: args.mqtt_port,
        ca: std::fs::read(&args.ca).with_context(|| format!("read CA {}", args.ca))?,
        cert: std::fs::read(&args.cert).with_context(|| format!("read cert {}", args.cert))?,
        key: std::fs::read(&args.key).with_context(|| format!("read key {}", args.key))?,
        // The will carries no revision list. It is retained on the same topic
        // as the live report, so a list in it would outlive the process and go
        // on naming models nothing is running; see `health_payload`.
        will_payload: broker::health_payload("offline", None, Utc::now()),
    });
    // The processing task is what drains this, and a stall there should not
    // drop what the broker has already delivered.
    Ok(AsyncClient::new(options, 10_000))
}

/// report publishes health and metrics on the usual interval, and at once when
/// the lines being run change: somebody who has just activated one is waiting
/// to be told.
async fn report(
    client: AsyncClient,
    metrics: Arc<Metrics>,
    mut loaded: watch::Receiver<Vec<String>>,
) {
    let health_topic = broker::health_topic();
    let metrics_topic = broker::metrics_topic();

    let mut ticker = tokio::time::interval(REPORT_EVERY);
    loop {
        // The first tick is immediate, so the engine says online as soon as
        // it can.
        tokio::select! {
            _ = ticker.tick() => {}
            Ok(()) = loaded.changed() => {}
        }
        let running = loaded.borrow_and_update().clone();

        if let Err(e) = client
            .publish(
                &health_topic,
                QoS::AtLeastOnce,
                true,
                broker::health_payload("online", Some(&running), Utc::now()),
            )
            .await
        {
            tracing::warn!(error = %e, "publishing health");
        }
        let body = json!({ "ts": Utc::now().to_rfc3339(), "values": metrics.values() });
        if let Err(e) = client
            .publish(
                &metrics_topic,
                QoS::AtLeastOnce,
                false,
                body.to_string().into_bytes(),
            )
            .await
        {
            tracing::warn!(error = %e, "publishing metrics");
        }
    }
}

/// serve_http exposes the figures for a scrape, and the answer a container
/// healthcheck acts on.
async fn serve_http(addr: String, metrics: Arc<Metrics>) {
    use axum::http::StatusCode;
    use axum::{routing::get, Router as Http};

    let bind = match addr.strip_prefix(':') {
        Some(port) => format!("0.0.0.0:{port}"),
        None => addr,
    };
    let scrape = metrics.clone();
    let app = Http::new()
        .route(
            "/metrics",
            get(move || {
                let metrics = scrape.clone();
                async move { metrics.prometheus() }
            }),
        )
        .route(
            "/healthz",
            get(move || {
                let metrics = metrics.clone();
                async move {
                    // Every failure this service family has had looked the
                    // same from outside: it stopped doing its job and went on
                    // reporting itself fine.
                    let r = metrics.readiness();
                    (
                        StatusCode::from_u16(r.status()).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
                        r.reason(),
                    )
                }
            }),
        );
    match tokio::net::TcpListener::bind(&bind).await {
        Ok(listener) => {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!(error = %e, "metrics endpoint stopped");
            }
        }
        Err(e) => tracing::error!(error = %e, addr = %bind, "could not bind the metrics endpoint"),
    }
}

async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("install a SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
