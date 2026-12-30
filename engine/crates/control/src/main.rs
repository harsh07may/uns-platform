//! The control API binary.
//!
//! Two long-lived things: a Postgres connection, queried per request, and an
//! MQTT subscription that keeps the retained configuration and health in
//! memory. Retained messages arrive on subscribe, so the second needs no
//! polling -- it sits in the event loop and folds in what the broker sends.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use anyhow::{Context, Result};
use chrono::Duration;
use clap::Parser;
use control::cache::{Cache, FILTERS};
use control::discover::{Pending, RESPONSE_FILTER};
use control::http::{router, AppState};
use control::overview::DEFAULT_STALENESS_HORIZON;
use control::SERVICE;
use rumqttc::v5::mqttbytes::v5::{ConnectProperties, Packet};
use rumqttc::v5::mqttbytes::QoS;
use rumqttc::v5::{AsyncClient, Event, MqttOptions};
use rumqttc::Transport;
use tokio::sync::RwLock;
use tokio_postgres::NoTls;

#[derive(Parser, Debug)]
#[command(about = "Serves what the console shows, and the model lifecycle it writes.")]
struct Args {
    #[arg(long, default_value = "localhost")]
    mqtt_host: String,
    #[arg(long, default_value_t = 8883)]
    mqtt_port: u16,

    /// TLS material. The certificate's common name is the MQTT username the
    /// broker's ACL is applied to.
    #[arg(long)]
    ca: String,
    #[arg(long)]
    cert: String,
    #[arg(long)]
    key: String,

    #[arg(long, env = "DATABASE_URL")]
    database_url: String,

    /// The bearer token every /v1 request must carry.
    ///
    /// Required, and taken from the environment rather than a flag so it does
    /// not sit in the process list for anyone with `ps`. Starting without one
    /// refuses every request rather than serving the plant openly.
    #[arg(long, env = "CONTROL_API_TOKEN")]
    token: String,

    /// Shown as the heading. One site per service for now.
    #[arg(long, env = "SITE", default_value = "plant-1")]
    site: String,

    #[arg(long, default_value = "0.0.0.0:9105")]
    listen: String,

    /// How many seconds a retained health message is believed. Past this a
    /// gateway is reported as having no health rather than as online.
    #[arg(long, default_value_t = DEFAULT_STALENESS_HORIZON.num_seconds())]
    staleness_horizon_s: i64,

    /// Mark the session cookie `Secure`. Set it when the console is served
    /// over TLS; leave it off for plain http on a local install, where a
    /// browser would otherwise refuse to send the cookie back at all.
    #[arg(long, env = "CONTROL_SECURE_COOKIES", default_value_t = false)]
    secure_cookies: bool,

    /// The key device passwords are sealed with. The runtimes have the same.
    #[arg(
        long,
        env = "CONTROL_PASSWORD_KEY",
        default_value = "/secrets/password-key"
    )]
    password_key: String,

    /// The UNS topic prefixes the broker's ACL lets the modelling engine
    /// publish to, repeatable or comma-separated.
    ///
    /// A model rooted outside them would compute values the broker then
    /// refuses, which looks from the console like an engine that has stopped
    /// working. Giving none disables that check rather than condemning every
    /// root: this service cannot read the broker's ACL file, so an empty list
    /// means "not known here", not "nothing is writable".
    #[arg(
        long = "writable-root",
        env = "CONTROL_WRITABLE_ROOTS",
        value_delimiter = ','
    )]
    writable_roots: Vec<String>,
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
    if args.token.trim().is_empty() {
        anyhow::bail!(
            "CONTROL_API_TOKEN is empty. The read API serves a plant's \
             configuration and data; starting it without a token would put \
             that on the network for anyone who finds the port."
        );
    }

    let (db, mut lost) = connect_database(&args.database_url).await?;
    let (second, mut second_lost) = connect_database(&args.database_url).await?;
    // Idempotent, and it runs here rather than being left to the engine or the
    // seeder because the audit table is this service's to write: a control API
    // that started first would otherwise refuse nothing, store everything, and
    // record none of it until something else created the table.
    modelling::schema::ensure_schema(&db)
        .await
        .context("ensuring the schema")?;
    control::identity::store::ensure_schema(&db)
        .await
        .context("ensuring the identity schema")?;
    control::connections::store::ensure_schema(&db)
        .await
        .context("ensuring the connections schema")?;
    alarms::store::ensure_schema(&db)
        .await
        .context("alarm tables")?;
    control::integrations::store::ensure_schema(&db)
        .await
        .context("ensuring the integrations schema")?;
    let cache = Arc::new(RwLock::new(Cache::default()));

    let figures = Arc::new(control::metrics::Figures::new());
    let link = Arc::new(control::health::Link::new());

    let (mqtt, mut eventloop) = connect_broker(&args)?;
    // The same client publishes desired configuration. One connection, so a
    // write and the read of its own retained message cannot disagree about
    // which broker they are talking to.
    // The cache and the link, because a publish is not confirmed by the call
    // returning: `AsyncClient::publish` queues and returns Ok with the broker
    // down. The publisher waits for its own document to come back through the
    // subscription below.
    let publisher = control::publish::BrokerPublisher::shared(
        mqtt.clone(),
        Arc::clone(&cache),
        Arc::clone(&link),
    );
    // Shared with the HTTP handler: it registers a correlation id before
    // publishing, the event loop below hands the answer back by that id.
    let pending = Arc::new(Pending::default());

    let mqtt_cache = Arc::clone(&cache);
    let mqtt_link = Arc::clone(&link);
    let mqtt_pending = Arc::clone(&pending);
    tokio::spawn(async move {
        loop {
            match eventloop.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    mqtt_link.connected();
                    // Subscribe on every connection, not only the first. A
                    // broker that lost our session accepts the connection and
                    // then delivers nothing -- the failure the historian's
                    // `should_subscribe` exists for, and the same one here
                    // would leave the console showing a configuration frozen
                    // at whenever the connection dropped.
                    // Discovery answers go on the same subscription set, so
                    // a reconnection restores them too. They are not
                    // retained: a browse that was in flight when the
                    // connection dropped is lost, and the handler's timeout
                    // is what reports that.
                    for f in FILTERS.iter().copied().chain([RESPONSE_FILTER]) {
                        if let Err(e) = mqtt.subscribe(f, QoS::AtLeastOnce).await {
                            tracing::error!(filter = f, error = %e, "subscribe failed");
                        }
                    }
                    tracing::info!(
                        "subscribed to retained configuration and health, and to discovery answers"
                    );
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let topic = String::from_utf8_lossy(&p.topic).to_string();
                    // A discovery answer is not cache state, so it is offered
                    // to the waiting handler first and only falls through if
                    // nobody is waiting for it -- which happens whenever a
                    // browse has already timed out, or when another control
                    // replica asked. `apply` ignores the topic either way.
                    if mqtt_pending.deliver(&topic, &p.payload).await {
                        tracing::debug!(topic = %topic, "discovery answer delivered");
                    } else if mqtt_cache.write().await.apply(&topic, &p.payload) {
                        tracing::debug!(topic = %topic, "retained state updated");
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    // `/healthz` answers 503 from here on: a service whose
                    // broker is gone publishes nothing and holds a frozen
                    // view of every gateway, however well it serves it.
                    mqtt_link.disconnected();
                    tracing::warn!(error = %e, "broker connection lost; retrying");
                    tokio::time::sleep(StdDuration::from_secs(2)).await;
                }
            }
        }
    });

    let state = Arc::new(AppState {
        db: Arc::new(db),
        transactions: control::transactions::Transactions::on(second),
        cache,
        token: args.token,
        site: args.site,
        horizon: Duration::seconds(args.staleness_horizon_s),
        publisher,
        writable_roots: args.writable_roots,
        secure_cookies: args.secure_cookies,
        throttle: Default::default(),
        figures,
        link,
        pending,
        sealer: password_key(&args.password_key)?,
    });

    tokio::spawn(control::connections::publish::run(Arc::clone(&state)));

    let listener = tokio::net::TcpListener::bind(&args.listen)
        .await
        .with_context(|| format!("binding {}", args.listen))?;
    tracing::info!(listen = %args.listen, "control API up");
    // A database that restarts takes its connections with it, and a client does
    // not come back. This service keeps nothing, so starting it again is all it
    // takes; staying up would be answering 503 until somebody noticed.
    tokio::select! {
        served = axum::serve(listener, router(state)) => Ok(served?),
        _ = &mut lost => anyhow::bail!("the database connection is gone; starting again"),
        _ = &mut second_lost => anyhow::bail!("the database connection is gone; starting again"),
    }
}

/// The key for device passwords. An install without one runs, and refuses to
/// store a password.
fn password_key(path: &str) -> Result<Option<control::seal::Sealer>> {
    match std::fs::read_to_string(path) {
        Ok(text) => control::seal::Sealer::parse(&text)
            .map(Some)
            .map_err(|e| anyhow::anyhow!("{path}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(
                path,
                "there is no key for device passwords, so none can be stored"
            );
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| format!("reading {path}")),
    }
}

/// A connection, and the task that ends when it does.
async fn connect_database(
    url: &str,
) -> Result<(tokio_postgres::Client, tokio::task::JoinHandle<()>)> {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .context("connecting to the database")?;
    let lost = tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::error!(error = %e, "database connection closed");
        }
    });
    Ok((client, lost))
}

fn connect_broker(args: &Args) -> Result<(AsyncClient, rumqttc::v5::EventLoop)> {
    let ca = std::fs::read(&args.ca).with_context(|| format!("reading {}", args.ca))?;
    let cert = std::fs::read(&args.cert).with_context(|| format!("reading {}", args.cert))?;
    let key = std::fs::read(&args.key).with_context(|| format!("reading {}", args.key))?;

    let mut options = MqttOptions::new(SERVICE, &args.mqtt_host, args.mqtt_port);
    // Clean start: this service holds no history and wants none. Everything it
    // needs is retained, so it arrives again on every subscribe, and a
    // persistent session would only have the broker queue traffic for a
    // read API that was not running.
    options.set_clean_start(true);
    let mut props = ConnectProperties::new();
    props.session_expiry_interval = Some(0);
    options.set_connect_properties(props);
    // A thousand-tag desired configuration is about 22 KiB; rumqttc defaults
    // to 10 KiB, which wedged the historian on exactly this kind of message.
    options.set_max_packet_size(Some(16 * 1024 * 1024));
    options.set_keep_alive(StdDuration::from_secs(20));
    options.set_transport(Transport::tls(ca, Some((cert, key)), None));

    Ok(AsyncClient::new(options, 64))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// Compose sets the site once and hands it to both the broker's rules and
    /// this service. By a flag it could not: a flag's value would have to be
    /// repeated in every file that replaces the command.
    #[test]
    fn the_writable_roots_can_come_from_the_environment() {
        let cmd = super::Args::command();
        let arg = cmd
            .get_arguments()
            .find(|a| a.get_id() == "writable_roots")
            .expect("the argument exists");
        assert_eq!(
            arg.get_env(),
            Some(std::ffi::OsStr::new("CONTROL_WRITABLE_ROOTS"))
        );
    }
}
