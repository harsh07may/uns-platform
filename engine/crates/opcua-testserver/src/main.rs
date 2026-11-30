use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::Parser;
use opcua_testserver::scenario::Scenario;
use opcua_testserver::server::{run, Security, ServerOptions};

#[derive(Parser, Debug)]
#[command(about = "Serves a scripted OPC UA address space for tests and drills")]
struct Args {
    /// Scenario file describing the tags and their value schedule.
    #[arg(long)]
    scenario: PathBuf,

    /// OPC UA port. 0 asks the operating system for a free one.
    #[arg(long, default_value_t = 4840)]
    port: u16,

    /// Endpoint security. `none` is for local drills; `basic256sha256` adds
    /// Sign and Encrypt, which is what the gateway uses against a real PLC.
    #[arg(long, default_value = "none")]
    security: String,

    /// Require username authentication, given as `name:password`. Without it
    /// the endpoint accepts anonymous sessions.
    #[arg(long)]
    user: Option<String>,

    /// Port for GET /stats, which reports how many value changes have been
    /// applied since start.
    #[arg(long)]
    stats_port: Option<u16>,

    /// Directory for the server's own PKI material.
    #[arg(long)]
    pki_dir: Option<String>,

    /// Hostname to advertise in the endpoint and discovery URLs. In compose
    /// this is the service name, so a sibling container can match an endpoint.
    /// The listener always binds every interface.
    #[arg(long)]
    host: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = Args::parse();
    let security = match args.security.as_str() {
        "none" => Security::None,
        "basic256sha256" => Security::Basic256Sha256,
        other => return Err(anyhow!("unknown --security {other}")),
    };
    let user = match args.user {
        None => None,
        Some(spec) => {
            let (name, password) = spec
                .split_once(':')
                .ok_or_else(|| anyhow!("--user must be name:password"))?;
            Some((name.to_string(), password.to_string()))
        }
    };

    let scenario = Scenario::load(&args.scenario)?;
    tracing::info!(
        tags = scenario.node_ids().len(),
        scenario = %args.scenario.display(),
        "serving scenario"
    );

    run(
        scenario,
        ServerOptions {
            port: args.port,
            security,
            user,
            stats_port: args.stats_port,
            pki_dir: args.pki_dir,
            host: args.host,
        },
    )
    .await
}
