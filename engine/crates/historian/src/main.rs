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
use historian::decode::decode;
use historian::metrics::Metrics;
use historian::store::{flush, TopicCache};
use rumqttc::v5::mqttbytes::v5::{ConnectProperties, LastWill, Packet, Publish};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{AsyncClient, Event, MqttOptions};
use rumqttc::Transport;
use serde_json::json;
use tokio_postgres::{Client, NoTls};

/// A week, so a historian that is down over a weekend still has its messages
/// waiting when it comes back.
const SESSION_EXPIRY_SECS: u32 = 604_800;

/// How often health and metrics are published.
const REPORT_EVERY: Duration = Duration::from_secs(10);

const SERVICE: &str = "historian";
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

    let mut db = connect_database(&args.database_url).await?;
    let (client, mut eventloop) = connect_broker(&args)?;

    // Subscribe to everything. The historian is the one service that stores
    // the whole tree, raw and modelled alike.
    client
        .subscribe("#", QoS::AtLeastOnce)
        .await
        .context("subscribe to #")?;

    tokio::spawn(serve_metrics(args.metrics_addr.clone(), metrics.clone()));
    tokio::spawn(report(client.clone(), metrics.clone()));

    let mut topics = TopicCache::new();
    let mut pending = Pending::new();

    tracing::info!(
        max_rows = batcher.max_rows,
        max_wait_ms = args.max_wait_ms,
        "historian started"
    );

    loop {
        // Poll with a timeout so a quiet broker still lets a part-filled batch
        // reach its wait limit and be stored.
        let event = tokio::time::timeout(batcher.max_wait, eventloop.poll()).await;

        match event {
            Ok(Ok(Event::Incoming(Packet::Publish(publish)))) => {
                take(&mut pending, &publish, &metrics);
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                // rumqttc reconnects on its own; nothing pending is lost,
                // because none of it has been acknowledged.
                tracing::warn!(error = %e, "broker connection error");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(_) => {} // the poll timed out, which is how a quiet broker looks
        }

        if pending.ready(&batcher) {
            store(&mut db, &mut topics, &mut pending, &client, &metrics).await;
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
    let mut options = MqttOptions::new(SERVICE, &args.mqtt_host, args.mqtt_port);

    // A persistent session is what makes a historian outage lossless: the
    // broker holds every message published while it was away.
    options.set_clean_start(false);
    // The session has to outlive a long outage, or the broker would discard
    // the queue the historian depends on.
    let mut connect_properties = ConnectProperties::new();
    connect_properties.session_expiry_interval = Some(SESSION_EXPIRY_SECS);
    options.set_connect_properties(connect_properties);
    // Acknowledge by hand, after the database commit.
    options.set_manual_acks(true);
    options.set_keep_alive(Duration::from_secs(20));

    let ca = std::fs::read(&args.ca).with_context(|| format!("read CA {}", args.ca))?;
    let cert = std::fs::read(&args.cert).with_context(|| format!("read cert {}", args.cert))?;
    let key = std::fs::read(&args.key).with_context(|| format!("read key {}", args.key))?;
    options.set_transport(Transport::tls(ca, Some((cert, key)), None));

    let last_will = LastWill::new(
        format!("_meta/{SERVICE}/health"),
        health_payload("offline"),
        QoS::AtLeastOnce,
        true,
        None,
    );
    options.set_last_will(last_will);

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
    let health_topic = format!("_meta/{SERVICE}/health");
    let metrics_topic = format!("_meta/{SERVICE}/metrics");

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
        .route("/healthz", get(|| async { "ok\n" }));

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
