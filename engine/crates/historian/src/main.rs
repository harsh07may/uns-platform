//! The historian binary: subscribe to everything, store it, acknowledge last.
//!
//! The order matters and is the whole design. A message is acknowledged to the
//! broker only after the database transaction holding it has committed, so a
//! historian that dies mid-batch loses nothing: the broker still holds those
//! messages for its persistent session and redelivers them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use historian::batch::{Batcher, Pending};
use historian::broker;
use historian::decode::decode;
use historian::metrics::Metrics;
use historian::schema;
use historian::store::{flush, TopicCache};
use rumqttc::v5::mqttbytes::v5::{Packet, Publish};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{AsyncClient, Event};
use serde_json::json;
use tokio_postgres::{Client, NoTls};

/// How often health and metrics are published.
const REPORT_EVERY: Duration = Duration::from_secs(10);

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser, Debug)]
#[command(about = "Stores everything on the broker into TimescaleDB")]
struct Args {
    /// Broker host.
    #[arg(long, default_value = "localhost")]
    mqtt_host: String,
    #[arg(long, default_value_t = 8883)]
    mqtt_port: u16,

    /// TLS material. The certificate's common name is the MQTT username the
    /// broker's ACL is applied to, so it must be the historian's.
    #[arg(long)]
    ca: String,
    #[arg(long)]
    cert: String,
    #[arg(long)]
    key: String,

    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL")]
    database_url: String,

    /// Address for GET /metrics.
    #[arg(long, default_value = ":9102")]
    metrics_addr: String,

    #[arg(long, default_value_t = 5000)]
    max_rows: usize,
    #[arg(long, default_value_t = 500)]
    max_wait_ms: u64,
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
    let batcher = Batcher {
        max_rows: args.max_rows,
        max_wait: Duration::from_millis(args.max_wait_ms),
    };

    let db = connect_database(&args.database_url).await?;
    schema::ensure_units(&db)
        .await
        .context("prepare the storage schema")?;
    tokio::spawn(summarise(args.database_url.clone()));
    let (client, mut eventloop) = connect_broker(&args)?;

    tokio::spawn(serve_metrics(args.metrics_addr.clone(), metrics.clone()));
    tokio::spawn(report(client.clone(), metrics.clone()));

    // Storing and acknowledging happen on their own task, and the event loop
    // does nothing but poll. They must not share a task, because each needs
    // the other to make progress and both channels between them are bounded:
    //
    //   poll task --(publishes)--> store task --(acks)--> rumqttc requests
    //                    ^                                      |
    //                    +------- drained only by poll ---------+
    //
    // rumqttc's acknowledgement is a request on a bounded channel that only
    // its event loop drains, and `readb` buffers up to ten packets per read
    // which `poll` then returns one at a time without re-entering its select,
    // so a busy historian produces acknowledgements about ten times faster
    // than one call in ten can drain them. With both jobs on one task the
    // 10,000th unsent acknowledgement parked the task inside `ack` for good:
    // no more pings, no more inserts, and nothing logged, because `poll` was
    // never called again to notice. The broker dropped the session thirty
    // seconds later and the historian carried on reporting itself healthy
    // while storing nothing. Found by TestHistorianOutageLosesNothing after
    // the broker's inflight window went from 500 to 20,000: a 500 message
    // window had been throttling the whole pipeline below the deadlock.
    //
    // The publish channel is unbounded so the poll task never waits on the
    // store task, which is what breaks the cycle. It cannot grow without
    // limit: the broker sends at most `max_inflight_messages` unacknowledged
    // messages, so its own Receive Maximum is the backpressure, and that
    // setting and this channel are two ends of one decision.
    let (publishes, incoming) = tokio::sync::mpsc::unbounded_channel::<Publish>();
    tokio::spawn(ingest(
        db,
        args.database_url.clone(),
        client.clone(),
        metrics.clone(),
        batcher,
        incoming,
    ));

    tracing::info!(
        max_rows = batcher.max_rows,
        max_wait_ms = args.max_wait_ms,
        "historian started"
    );

    // Poll in a tight loop. The timeout that used to wrap this call is gone:
    // rumqttc's poll is not cancel-safe, and the batch's wait limit belongs
    // with the batch, which is now on the store task.
    loop {
        match eventloop.poll().await {
            Ok(Event::Incoming(Packet::Publish(publish))) => {
                if publishes.send(publish).is_err() {
                    anyhow::bail!("the store task stopped; nothing can be stored");
                }
            }
            Ok(ref e) if broker::should_subscribe(e) => {
                // Every connection, not just the first: see should_subscribe.
                //
                // Spawned, not awaited. AsyncClient::subscribe awaits a send
                // on rumqttc's request channel, and this loop is the only
                // thing that drains it: awaiting here is the same cycle that
                // deadlocked the historian when acknowledgements were sent
                // from this task. On reconnect after an outage the store task
                // can already have that channel full of acknowledgements, and
                // this loop would then be waiting on a queue only it can
                // empty.
                let client = client.clone();
                tokio::spawn(async move {
                    match client
                        .subscribe(broker::SUBSCRIBE_FILTER, QoS::AtLeastOnce)
                        .await
                    {
                        Ok(()) => {
                            tracing::info!(filter = broker::SUBSCRIBE_FILTER, "subscribed")
                        }
                        Err(e) => tracing::error!(error = %e,
                            "subscribe failed; it will be retried on the next connection"),
                    }
                });
            }
            Ok(_) => {}
            Err(e) => {
                // rumqttc reconnects on its own; nothing pending is lost,
                // because none of it has been acknowledged.
                tracing::warn!(error = %e, "broker connection error");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// ingest decodes, batches, stores and acknowledges, off the polling task.
///
/// Waiting on the channel with a timeout is what gives a part-filled batch its
/// wait limit: a quiet broker looks like a receive that times out, and tokio's
/// mpsc receive is cancel-safe, unlike the event loop poll this used to wrap.
async fn ingest(
    mut db: Client,
    database_url: String,
    client: AsyncClient,
    metrics: Arc<Metrics>,
    batcher: Batcher,
    mut incoming: tokio::sync::mpsc::UnboundedReceiver<Publish>,
) {
    let mut topics = TopicCache::new();
    let mut pending = Pending::new();

    loop {
        match tokio::time::timeout(batcher.max_wait, incoming.recv()).await {
            Ok(Some(publish)) => take(&mut pending, &publish, &metrics),
            Ok(None) => {
                tracing::error!("the broker connection stopped; storing what is pending");
                if !pending.is_empty() {
                    store(&mut db, &mut topics, &mut pending, &client, &metrics).await;
                }
                return;
            }
            Err(_) => {} // nothing arrived, which is how a quiet broker looks
        }

        if pending.ready(&batcher) {
            store(&mut db, &mut topics, &mut pending, &client, &metrics).await;

            // A dropped database connection is permanent for tokio_postgres:
            // its connection task ends and every later query on that client
            // fails. Without this the historian retried a corpse once a
            // second forever, acknowledging nothing, publishing "online" and
            // answering its TCP healthcheck, while the broker queued until it
            // hit max_queued_messages and began dropping. An ordinary
            // database restart lost everything after the first hour, silently.
            if db.is_closed() {
                metrics.set_stalled(true);
                tracing::warn!("the database connection is closed; reconnecting");
                match connect_database(&database_url).await {
                    Ok(fresh) => {
                        db = fresh;
                        // The topic ids were cached against the old session's
                        // view; they are stable rows, but re-reading them is
                        // cheap next to storing a wrong id.
                        topics = TopicCache::new();
                        tracing::info!("reconnected to the database");
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "could not reconnect to the database");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
    }
}

/// take decodes one message into the pending batch.
///
/// A message that does not match its contract is counted and acknowledged
/// immediately rather than retried: redelivering it would produce the same
/// error forever and nothing behind it would ever be stored.
fn take(pending: &mut Pending, publish: &Publish, metrics: &Metrics) {
    let topic = String::from_utf8_lossy(&publish.topic).to_string();
    match decode(&topic, &publish.payload) {
        Ok(rows) => pending.add(rows, publish.pkid),
        Err(e) => {
            metrics.add_decode_error();
            tracing::warn!(topic = %topic, error = %e, "message did not decode; acknowledged and dropped");
            // Acknowledged by adding it with no rows, so it leaves the queue
            // with the batch rather than being left for redelivery.
            pending.add(Vec::new(), publish.pkid);
        }
    }
}

/// store commits the batch and only then acknowledges it.
async fn store(
    db: &mut Client,
    topics: &mut TopicCache,
    pending: &mut Pending,
    client: &AsyncClient,
    metrics: &Metrics,
) {
    let started = Instant::now();
    match flush(db, topics, pending.rows()).await {
        Ok(stats) => {
            metrics.set_stalled(false);
            metrics.observe_flush(started.elapsed());
            metrics.add_inserted(stats.inserted);
            metrics.add_duplicates(stats.duplicates());

            for pkid in pending.acks() {
                if let Err(e) = client.ack(&ack_for(*pkid)).await {
                    // The batch is stored; a failed acknowledgement only means
                    // the broker will redeliver, and the dedup index makes
                    // that harmless.
                    tracing::warn!(pkid = pkid, error = %e, "acknowledgement failed");
                }
            }
            if stats.attempted > 0 {
                tracing::debug!(
                    attempted = stats.attempted,
                    inserted = stats.inserted,
                    duplicates = stats.duplicates(),
                    ms = started.elapsed().as_millis(),
                    "batch stored"
                );
            }
            pending.clear();
        }
        Err(e) => {
            // Nothing is acknowledged, so the broker keeps every message in
            // this batch. The rows are kept too, and the next attempt retries
            // them; the dedup index means a partial earlier attempt cannot
            // double-store.
            metrics.set_stalled(true);
            tracing::error!(
                error = %e,
                rows = pending.rows().len(),
                "could not store batch; it will be retried and nothing was acknowledged"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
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

/// summarise sees to the hourly summaries, apart from the storing: the first
/// run goes over the whole history, and what arrives meanwhile cannot wait.
async fn summarise(database_url: String) {
    loop {
        let done = async {
            let db = connect_database(&database_url).await?;
            schema::ensure_summaries(&db).await?;
            anyhow::Ok(())
        };
        match done.await {
            Ok(()) => {
                tracing::info!("hourly summaries are kept");
                return;
            }
            Err(e) => {
                tracing::error!(error = %e, "the hourly summaries could not be set up; trying again in a minute");
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        }
    }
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

fn connect_broker(args: &Args) -> Result<(AsyncClient, rumqttc::v5::EventLoop)> {
    let options = broker::options(broker::Settings {
        host: args.mqtt_host.clone(),
        port: args.mqtt_port,
        ca: std::fs::read(&args.ca).with_context(|| format!("read CA {}", args.ca))?,
        cert: std::fs::read(&args.cert).with_context(|| format!("read cert {}", args.cert))?,
        key: std::fs::read(&args.key).with_context(|| format!("read key {}", args.key))?,
        will_payload: health_payload("offline"),
    });

    // A generous capacity: the ingest loop is what drains this, and a stall
    // there should not drop messages the broker has already delivered.
    Ok(AsyncClient::new(options, 10_000))
}

fn health_payload(status: &str) -> Vec<u8> {
    json!({
        "status": status,
        "ts": Utc::now().to_rfc3339(),
        "version": VERSION,
    })
    .to_string()
    .into_bytes()
}

/// report publishes health and metrics on the usual interval.
async fn report(client: AsyncClient, metrics: Arc<Metrics>) {
    let health_topic = broker::health_topic();
    let metrics_topic = broker::metrics_topic();

    // Say online once as soon as possible, so an operator sees the historian
    // before the first interval elapses.
    let _ = client
        .publish(
            &health_topic,
            QoS::AtLeastOnce,
            true,
            health_payload("online"),
        )
        .await;

    let mut ticker = tokio::time::interval(REPORT_EVERY);
    loop {
        ticker.tick().await;

        if let Err(e) = client
            .publish(
                &health_topic,
                QoS::AtLeastOnce,
                true,
                health_payload("online"),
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

/// serve_metrics exposes the same figures over HTTP, for a scrape rather than a
/// subscription.
async fn serve_metrics(addr: String, metrics: Arc<Metrics>) {
    use axum::{routing::get, Router};

    let health_metrics = metrics.clone();

    let bind = if let Some(port) = addr.strip_prefix(':') {
        format!("0.0.0.0:{port}")
    } else {
        addr
    };

    let app = Router::new()
        .route(
            "/metrics",
            get(move || {
                let metrics = metrics.clone();
                async move { metrics.prometheus() }
            }),
        )
        .route(
            "/healthz",
            get({
                let metrics = health_metrics.clone();
                move || {
                    let metrics = metrics.clone();
                    async move {
                        // Unhealthy while a batch cannot be stored, so the
                        // container healthcheck can act on it. Every failure
                        // this service has had looked the same from outside:
                        // it stopped doing its job and went on reporting
                        // itself fine.
                        if metrics.stalled() {
                            (
                                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                                "cannot store batches\n",
                            )
                        } else {
                            (axum::http::StatusCode::OK, "ok\n")
                        }
                    }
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

/// ack_for builds the minimal packet an acknowledgement needs.
///
/// rumqttc's ack takes a whole Publish but reads only its QoS and packet id,
/// so holding every payload until its batch commits would waste megabytes on a
/// five thousand message batch for no benefit. Everything the historian
/// subscribes to is QoS 1.
fn ack_for(pkid: u16) -> Publish {
    let mut publish = Publish::new("", QoS::AtLeastOnce, Vec::new(), None);
    publish.pkid = pkid;
    publish
}
