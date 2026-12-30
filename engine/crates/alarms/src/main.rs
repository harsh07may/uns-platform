//! The alarms service: follow the tree, decide, store, and only then
//! acknowledge.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use alarms::broker;
use alarms::store::{self, Settings};
use alarms::watch::{Change, Reading, Watch};
use anyhow::{Context, Result};
use axum::http::StatusCode;
use chrono::{DateTime, TimeDelta, Utc};
use clap::Parser;
use rumqttc::v5::mqttbytes::v5::{Packet, Publish};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{AsyncClient, Event, EventLoop};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_postgres::{Client, NoTls};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How often health is published, and so how soon a stop is noticed.
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// How soon a changed rule applies.
const SETTINGS_EVERY: Duration = Duration::from_secs(2);
/// Messages dealt with in one transaction, at most.
const GROUP: usize = 1000;

#[derive(Parser, Debug)]
#[command(about = "Watches the tree and the devices, and raises alarms")]
struct Args {
    #[arg(long, default_value = "localhost")]
    mqtt_host: String,
    #[arg(long, default_value_t = 8883)]
    mqtt_port: u16,
    /// The certificate's common name is the MQTT username.
    #[arg(long)]
    ca: String,
    #[arg(long)]
    cert: String,
    #[arg(long)]
    key: String,
    #[arg(long, env = "DATABASE_URL")]
    database_url: String,
    /// First level of the tree.
    #[arg(long, env = "SITE")]
    site: String,
    #[arg(long, default_value = "0.0.0.0:9107")]
    metrics_addr: String,
}

/// What the tasks tell each other, and `/metrics` tells everybody.
#[derive(Default)]
struct Figures {
    messages: AtomicU64,
    unreadable: AtomicU64,
    began: AtomicU64,
    announced: AtomicU64,
    /// Published and not yet confirmed by the broker.
    unconfirmed: AtomicU64,
    connected: AtomicBool,
    /// Everything that arrived has been dealt with and stored.
    well: AtomicBool,
}

enum Incoming {
    Message(Box<Publish>),
    Connected { queued: bool },
    Disconnected,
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
    let figures = Arc::new(Figures::default());
    tokio::spawn(serve(args.metrics_addr.clone(), figures.clone()));

    let db = connect_database(&args.database_url).await?;
    store::ensure_schema(&db)
        .await
        .context("make the alarm tables")?;
    let mut watch = Watch::new(store::stored(&db).await.context("read the open alarms")?);
    let settings = first_settings(&db).await;
    let first = configure(&mut watch, settings.clone());

    let options = broker::options(broker::Settings {
        host: args.mqtt_host.clone(),
        port: args.mqtt_port,
        ca: read(&args.ca)?,
        cert: read(&args.cert)?,
        key: read(&args.key)?,
        will: health("offline"),
    });
    let (client, eventloop) = AsyncClient::new(options, 10_000);
    let (tx, incoming) = mpsc::unbounded_channel();
    let publisher = tokio::spawn(publish_notices(
        args.database_url.clone(),
        args.site.clone(),
        client.clone(),
        figures.clone(),
    ));
    let follow = Follow {
        db,
        url: args.database_url.clone(),
        client: client.clone(),
        figures: figures.clone(),
        settings,
        watch,
        queued: false,
        looked: Utc::now(),
    };
    let follower = tokio::spawn(follow.run(first, incoming));
    tokio::spawn(report(client.clone(), figures.clone()));
    let poller = tokio::spawn(poll(eventloop, client.clone(), args.site, tx, figures));
    tracing::info!(version = VERSION, "alarms started");

    // Docker starts it again. Everything it knew is in the tables or still
    // with the broker.
    tokio::select! {
        r = follower => anyhow::bail!("nothing is watched any more: {r:?}"),
        r = poller => anyhow::bail!("nothing is received any more: {r:?}"),
        r = publisher => anyhow::bail!("no notice is published any more: {r:?}"),
        _ = stopped() => {}
    }
    // After a clean goodbye the broker does not publish the will.
    let _ = client
        .publish(
            broker::health_topic(),
            QoS::AtLeastOnce,
            true,
            health("offline"),
        )
        .await;
    let _ = client.disconnect().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}

async fn stopped() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM can be waited for");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

fn read(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("read {path}"))
}

/// The error of a failed connection names the host and never the password.
async fn connect_database(url: &str) -> Result<Client> {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .context("connect to the database")?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!(error = %e, "the database connection closed");
        }
    });
    Ok(client)
}

/// On a new install control may still be making the table of devices.
async fn first_settings(db: &Client) -> Settings {
    loop {
        match store::settings(db).await {
            Ok(settings) => return settings,
            Err(e) => {
                tracing::warn!(error = %e, "the rules and devices cannot be read yet");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

fn configure(watch: &mut Watch, s: Settings) -> Vec<Change> {
    watch.configure(s.rules, s.codes, s.devices, Utc::now())
}

/// The poll task does nothing but poll: see `historian`'s `main.rs`.
async fn poll(
    mut eventloop: EventLoop,
    client: AsyncClient,
    site: String,
    tx: mpsc::UnboundedSender<Incoming>,
    figures: Arc<Figures>,
) {
    loop {
        let told = match eventloop.poll().await {
            Ok(Event::Incoming(Packet::Publish(p))) => tx.send(Incoming::Message(Box::new(p))),
            Ok(Event::Incoming(Packet::PubAck(_))) => {
                let _ = figures
                    .unconfirmed
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                Ok(())
            }
            Ok(Event::Incoming(Packet::ConnAck(ack))) => {
                figures.connected.store(true, Ordering::Relaxed);
                let (client, filters) = (client.clone(), broker::filters(&site));
                tokio::spawn(async move {
                    if let Err(e) = client.subscribe_many(filters).await {
                        tracing::error!(error = %e, "could not subscribe");
                    }
                });
                tx.send(Incoming::Connected {
                    queued: ack.session_present,
                })
            }
            Ok(_) => Ok(()),
            Err(e) => {
                figures.connected.store(false, Ordering::Relaxed);
                tracing::warn!(error = %e, "broker connection error");
                let told = tx.send(Incoming::Disconnected);
                tokio::time::sleep(Duration::from_secs(1)).await;
                told
            }
        };
        if told.is_err() {
            return;
        }
    }
}

/// Longer than this between two looks at the clock and the computer slept.
const SLEPT: TimeDelta = TimeDelta::seconds(15);

/// Everything between a message and its acknowledgement.
struct Follow {
    db: Client,
    url: String,
    client: AsyncClient,
    figures: Arc<Figures>,
    settings: Settings,
    watch: Watch,
    /// Whether the broker had kept a queue for us when it was last connected.
    queued: bool,
    /// When we last looked at the clock.
    looked: DateTime<Utc>,
}

impl Follow {
    async fn run(mut self, first: Vec<Change>, mut incoming: mpsc::UnboundedReceiver<Incoming>) {
        self.store(first).await;
        let mut look = tokio::time::interval(SETTINGS_EVERY);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut tidy = tokio::time::interval(Duration::from_secs(6 * 3600));
        for every in [&mut look, &mut tick, &mut tidy] {
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        }
        loop {
            tokio::select! {
                // Messages first, so that a tick finds everything that has
                // arrived already dealt with.
                biased;
                first = incoming.recv() => {
                    let Some(first) = first else { return };
                    let mut group = vec![first];
                    while group.len() < GROUP {
                        match incoming.try_recv() {
                            Ok(more) => group.push(more),
                            Err(_) => break,
                        }
                    }
                    self.group(group).await;
                    // A busy plant must not keep the rules from being read.
                    tokio::select! {
                        biased;
                        _ = look.tick() => self.look().await,
                        _ = std::future::ready(()) => {}
                    }
                }
                _ = look.tick() => self.look().await,
                _ = tick.tick() => {
                    let now = self.now();
                    let changes = self.watch.tick(now);
                    self.store(changes).await;
                }
                _ = tidy.tick() => match store::forget(&self.db, Utc::now()).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(n, "alarms of more than a year ago were removed"),
                    Err(e) => tracing::error!(error = %e, "could not remove old alarms"),
                },
            }
        }
    }

    /// The time, noticing when a lot of it went by at once.
    fn now(&mut self) -> DateTime<Utc> {
        let now = Utc::now();
        if now - self.looked > SLEPT {
            self.watch.slept(now);
        }
        self.looked = now;
        now
    }

    async fn group(&mut self, group: Vec<Incoming>) {
        let mut changes = Vec::new();
        let mut done = Vec::new();
        for i in group {
            let now = self.now();
            match i {
                Incoming::Connected { queued } => {
                    self.queued = queued;
                    self.watch.connected(now);
                }
                Incoming::Disconnected => self.watch.disconnected(),
                Incoming::Message(p) => {
                    changes.extend(self.message(&p, now));
                    done.push(p);
                }
            }
        }
        self.store(changes).await;
        for p in done.iter().filter(|p| p.qos != QoS::AtMostOnce) {
            // If it fails the broker sends it again, and it is known.
            if let Err(e) = self.client.ack(p).await {
                tracing::warn!(error = %e, "acknowledgement failed");
            }
        }
    }

    fn message(&mut self, p: &Publish, now: DateTime<Utc>) -> Vec<Change> {
        self.figures.messages.fetch_add(1, Ordering::Relaxed);
        let topic = String::from_utf8_lossy(&p.topic);
        let unreadable = |e: &str| {
            self.figures.unreadable.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(topic = %topic, error = e, "a message cannot be read; it is left out");
            Vec::new()
        };
        if let Some(service) = broker::health_of(&topic) {
            return match serde_json::from_slice(&p.payload) {
                Ok(h) if p.retain => self.watch.standing_health(service, h, self.queued, now),
                Ok(h) => self.watch.health(service, h, now),
                Err(e) => unreadable(&e.to_string()),
            };
        }
        if !broker::is_value(&topic) {
            return Vec::new();
        }
        if p.payload.is_empty() {
            return self.watch.cleared(&topic, now);
        }
        match reading(&p.payload) {
            Some(r) if p.retain => self.watch.standing(&topic, r, self.queued, now),
            Some(r) => self.watch.value(&topic, r, now),
            None => unreadable("it is not a value"),
        }
    }

    async fn look(&mut self) {
        match store::settings(&self.db).await {
            Ok(settings) if settings != self.settings => {
                let changes = configure(&mut self.watch, settings.clone());
                self.settings = settings;
                self.store(changes).await;
            }
            Ok(_) => {}
            Err(e) => {
                tracing::error!(error = %e, "the rules cannot be read; the ones from before apply");
                self.reconnect().await;
            }
        }
    }

    /// Stores changes, however long that takes. Nothing is acknowledged
    /// meanwhile, so what comes after stays with the broker.
    async fn store(&mut self, changes: Vec<Change>) {
        while !changes.is_empty() {
            match store::apply(&mut self.db, &changes).await {
                Ok(()) => break,
                Err(e) => {
                    self.figures.well.store(false, Ordering::Relaxed);
                    tracing::error!(error = %e, "alarms cannot be stored; trying again");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    self.reconnect().await;
                }
            }
        }
        for c in &changes {
            match c {
                Change::Began(key, a) => {
                    self.figures.began.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(%key, message = %a.message, late = a.late, "an alarm began");
                }
                Change::Announce(_) => {
                    self.figures.announced.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
        }
        self.figures
            .well
            .store(!self.db.is_closed(), Ordering::Relaxed);
    }

    async fn reconnect(&mut self) {
        if !self.db.is_closed() {
            return;
        }
        self.figures.well.store(false, Ordering::Relaxed);
        match tokio::time::timeout(Duration::from_secs(10), connect_database(&self.url)).await {
            Ok(Ok(db)) => {
                self.db = db;
                tracing::info!("connected to the database again");
            }
            Ok(Err(e)) => tracing::error!(error = %format!("{e:#}"), "no database"),
            Err(_) => tracing::error!("the database does not answer"),
        }
    }
}

fn reading(payload: &[u8]) -> Option<Reading> {
    let v: Value = serde_json::from_slice(payload).ok()?;
    let time = |key: &str| {
        let at = DateTime::parse_from_rfc3339(v.get(key)?.as_str()?).ok()?;
        Some(at.with_timezone(&Utc))
    };
    Some(Reading {
        good: v.get("quality")?.as_str()? == "good",
        unit: v.get("unit").and_then(Value::as_str).map(str::to_string),
        ts: time("ts")?,
        seq: v.get("seq").and_then(Value::as_i64).unwrap_or(-1),
        read_at: time("gw_ts"),
        value: v.get("value")?.clone(),
    })
}

/// Hands stored notices to the broker, in order. One is removed when the
/// broker has it, so a stop in between sends it again.
async fn publish_notices(url: String, site: String, client: AsyncClient, figures: Arc<Figures>) {
    let mut db: Option<Client> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if !figures.connected.load(Ordering::Relaxed) {
            continue;
        }
        let done = async {
            let client_db = match db.take().filter(|c| !c.is_closed()) {
                Some(c) => c,
                None => connect_database(&url).await?,
            };
            let notices = store::notices(&client_db, &site, 100).await?;
            if let Some((last, _)) = notices.last() {
                for (_, notice) in &notices {
                    publish(&client, &figures, broker::NOTICES, false, notice).await?;
                }
                while figures.unconfirmed.load(Ordering::Relaxed) > 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                store::published(&client_db, *last).await?;
            }
            db = Some(client_db);
            anyhow::Ok(())
        };
        match tokio::time::timeout(Duration::from_secs(20), done).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(error = %format!("{e:#}"), "notices wait"),
            Err(_) => tracing::warn!("the broker did not confirm the notices; sending them again"),
        }
    }
}

async fn publish(
    client: &AsyncClient,
    figures: &Figures,
    topic: &str,
    retain: bool,
    body: &Value,
) -> Result<()> {
    figures.unconfirmed.fetch_add(1, Ordering::Relaxed);
    client
        .publish(topic, QoS::AtLeastOnce, retain, body.to_string())
        .await
        .context("publish")
}

fn health(status: &str) -> Vec<u8> {
    health_body(status).to_string().into_bytes()
}

fn health_body(status: &str) -> Value {
    json!({ "status": status, "ts": Utc::now().to_rfc3339(), "version": VERSION })
}

/// Says that it is watching, and only while it is: control calls a silent one
/// not watching.
async fn report(client: AsyncClient, figures: Arc<Figures>) {
    let mut every = tokio::time::interval(REPORT_EVERY);
    let mut soon = tokio::time::interval(Duration::from_millis(200));
    while !figures.well.load(Ordering::Relaxed) || !figures.connected.load(Ordering::Relaxed) {
        soon.tick().await;
    }
    loop {
        every.tick().await;
        if !figures.well.load(Ordering::Relaxed) {
            continue;
        }
        let topic = broker::health_topic();
        if let Err(e) = publish(&client, &figures, &topic, true, &health_body("online")).await {
            tracing::warn!(error = %e, "health was not published");
        }
    }
}

async fn serve(addr: String, figures: Arc<Figures>) {
    let of = figures.clone();
    let app = axum::Router::new()
        .route(
            "/metrics",
            axum::routing::get(move || async move { exposition(&of) }),
        )
        .route(
            "/healthz",
            axum::routing::get(move || async move {
                let up = figures.well.load(Ordering::Relaxed)
                    && figures.connected.load(Ordering::Relaxed);
                match up {
                    true => (StatusCode::OK, "ok\n"),
                    false => (StatusCode::SERVICE_UNAVAILABLE, "not watching\n"),
                }
            }),
        );
    let addr = match addr.strip_prefix(':') {
        Some(port) => format!("0.0.0.0:{port}"),
        None => addr,
    };
    let served = async { axum::serve(tokio::net::TcpListener::bind(&addr).await?, app).await };
    if let Err(e) = served.await {
        tracing::error!(addr, error = %e, "metrics are not served");
    }
}

fn exposition(f: &Figures) -> String {
    let rows = [
        ("messages_total", "Messages looked at.", &f.messages),
        (
            "unreadable_total",
            "Messages that could not be read.",
            &f.unreadable,
        ),
        ("began_total", "Alarms that began.", &f.began),
        (
            "announced_total",
            "Alarms somebody was to be told of.",
            &f.announced,
        ),
    ];
    let mut out = String::new();
    for (name, help, n) in rows {
        let n = n.load(Ordering::Relaxed);
        out += &format!("# HELP uns_alarms_{name} {help}\n# TYPE uns_alarms_{name} counter\nuns_alarms_{name} {n}\n");
    }
    out
}
