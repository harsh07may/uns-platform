//! The scripted OPC UA server: an address space built from a scenario, and a
//! ticker that applies scheduled and generated value changes to it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use opcua::nodes::Variable;
use opcua::server::diagnostics::NamespaceMetadata;
use opcua::server::node_manager::memory::{simple_node_manager, SimpleNodeManager};
use opcua::server::{ServerBuilder, ServerHandle, ServerUserToken, ANONYMOUS_USER_TOKEN_ID};
use opcua::types::{
    DataValue, DateTime as UaDateTime, MessageSecurityMode, NodeId, QualifiedName, StatusCode,
    UAString, Variant,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::scenario::{namespace_index_of, Scenario, TagType};

/// How often the ticker looks for values to apply. Fine enough to resolve the
/// 20 ms pulse in pulses.json, which is the point of that scenario: a change
/// shorter than any sane sampling interval is only caught if it reaches the
/// monitored item queue, and that only happens if the server applies it.
const TICK: Duration = Duration::from_millis(5);

/// The user token id used when a scenario is served with username auth.
const USER_TOKEN_ID: &str = "scenario_user";

/// A scripted tag resolved for the hot loop: its node, the namespace that owns
/// it, its steps as (at_ms, value), and its repeat period.
type ScriptedTag = (NodeId, u16, Vec<(u64, Variant)>, Option<u64>);

/// A generated tag resolved for the hot loop: its node, the namespace that owns
/// it, and its stagger offset within the generator's period.
type GeneratedTag = (NodeId, u16, u64);

/// A generator resolved for the hot loop: its tags, its period, and their type.
type GeneratedBlock = (Vec<GeneratedTag>, u64, TagType);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Security {
    #[default]
    None,
    Basic256Sha256,
}

#[derive(Debug, Clone, Default)]
pub struct ServerOptions {
    /// 0 asks the operating system for a free port, which tests use so they
    /// never race each other for a fixed one.
    pub port: u16,
    pub security: Security,
    pub user: Option<(String, String)>,
    pub stats_port: Option<u16>,
    /// Directory for the server's own PKI. Tests give each server its own so
    /// they can run in parallel.
    pub pki_dir: Option<String>,
    /// The hostname the server advertises in its endpoint and discovery URLs.
    /// A client matches on that URL, so in compose this is the service name,
    /// not the loopback name. Defaults to "localhost". The listener itself
    /// always binds every interface.
    pub host: Option<String>,
}

/// Counts what the server has done, served over HTTP so a drill knows how many
/// rows to expect without reading the scenario itself.
#[derive(Debug, Default)]
pub struct Stats {
    changes: AtomicU64,
}

impl Stats {
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }
    fn add(&self, n: u64) {
        if n > 0 {
            self.changes.fetch_add(n, Ordering::Relaxed);
        }
    }
}

/// A running server. `port` is the port actually bound, which matters when
/// `ServerOptions::port` was 0.
pub struct Started {
    pub port: u16,
    pub stats: Arc<Stats>,
    pub handle: ServerHandle,
    tasks: Vec<JoinHandle<()>>,
}

impl Started {
    /// Runs until the server stops.
    pub async fn join(mut self) -> Result<()> {
        if let Some(server) = self.tasks.first_mut() {
            server.await.context("server task")?;
        }
        Ok(())
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// Serves `scenario` until the process is stopped.
pub async fn run(scenario: Scenario, opts: ServerOptions) -> Result<()> {
    start(scenario, opts).await?.join().await
}

/// Builds and starts the server, returning once it is listening. Separate from
/// `run` so a test can learn the bound port and read the counters without
/// racing the server's startup.
pub async fn start(scenario: Scenario, opts: ServerOptions) -> Result<Started> {
    let indices = scenario.namespace_indices()?;
    let highest = *indices
        .iter()
        .max()
        .ok_or_else(|| anyhow!("no namespaces"))?;
    if highest < 2 {
        return Err(anyhow!(
            "namespace index {highest} is reserved; scenario node ids start at ns=2"
        ));
    }

    // Bind before configuring, because port 0 means "any free port" and the
    // endpoint and discovery URLs have to name the port that was actually
    // taken, or a client cannot match an endpoint.
    //
    // Bind every interface, not the advertised host. Binding "localhost" would
    // listen on loopback alone, which is unreachable from a sibling container
    // that resolves this service by name.
    let listener = TcpListener::bind(("0.0.0.0", opts.port))
        .await
        .with_context(|| format!("bind OPC UA port {}", opts.port))?;
    let port = listener.local_addr().context("read bound port")?.port();
    let host = opts.host.clone().unwrap_or_else(|| "localhost".to_string());

    // Namespace indices are handed out in registration order after the two the
    // server reserves, so register 2..=highest in order and the indices a
    // scenario writes by hand resolve to the namespaces registered here.
    let mut builder = ServerBuilder::new()
        .application_name("uns-opcua-testserver")
        .application_uri("urn:uns:opcua-testserver")
        .product_uri("urn:uns:opcua-testserver")
        .host(host.clone())
        .port(port)
        .discovery_urls(vec![format!("opc.tcp://{host}:{port}/")])
        .create_sample_keypair(true)
        .trust_client_certs(true);
    if let Some(dir) = &opts.pki_dir {
        builder = builder.pki_dir(dir.clone());
    }

    let mut managers = Vec::new();
    for index in 2..=highest {
        let uri = namespace_uri(index);
        managers.push(uri.clone());
        builder = builder.with_node_manager(simple_node_manager(
            NamespaceMetadata {
                namespace_uri: uri,
                ..Default::default()
            },
            &format!("scenario_ns{index}"),
        ));
    }

    let token_ids: Vec<&str> = match &opts.user {
        Some((name, pass)) => {
            builder = builder.add_user_token(
                USER_TOKEN_ID,
                ServerUserToken::user_pass(name.as_str(), pass.as_str()),
            );
            vec![USER_TOKEN_ID]
        }
        None => vec![ANONYMOUS_USER_TOKEN_ID],
    };

    let (policy, mode, name) = match opts.security {
        Security::None => (
            opcua::crypto::SecurityPolicy::None,
            MessageSecurityMode::None,
            "none",
        ),
        Security::Basic256Sha256 => (
            opcua::crypto::SecurityPolicy::Basic256Sha256,
            MessageSecurityMode::SignAndEncrypt,
            "basic256sha256_sign_encrypt",
        ),
    };
    builder = builder.add_endpoint(name, ("/", policy, mode, &token_ids as &[&str]));

    let (server, handle) = builder
        .build()
        .map_err(|e| anyhow!("build OPC UA server: {e}"))?;

    // Resolve each registered namespace URI to the index the server gave it,
    // and fail loudly if it is not the index the scenario expects.
    let mut namespace_of = BTreeMap::new();
    for (offset, uri) in managers.iter().enumerate() {
        let expected = 2 + offset as u16;
        let got = handle
            .get_namespace_index(uri)
            .ok_or_else(|| anyhow!("namespace {uri} was not registered"))?;
        if got != expected {
            return Err(anyhow!(
                "namespace {uri} landed at index {got}, not {expected}; scenario node ids \
                 name indices directly and would not resolve"
            ));
        }
        namespace_of.insert(expected, uri.clone());
    }

    let node_managers: BTreeMap<u16, Arc<SimpleNodeManager>> = namespace_of
        .keys()
        .map(|index| {
            let name = format!("scenario_ns{index}");
            let nm = handle
                .node_managers()
                .get_by_name::<SimpleNodeManager>(&name)
                .ok_or_else(|| anyhow!("node manager {name} is missing"))?;
            Ok((*index, nm))
        })
        .collect::<Result<_>>()?;

    build_address_space(&scenario, &node_managers)?;

    let stats = Arc::new(Stats::default());
    let mut tasks = Vec::new();
    tasks.push(tokio::spawn(async move {
        if let Err(e) = server.run_with(listener).await {
            tracing::error!("OPC UA server stopped: {e}");
        }
    }));
    tasks.push(tokio::spawn(tick(
        scenario,
        node_managers,
        handle.clone(),
        stats.clone(),
    )));
    if let Some(stats_port) = opts.stats_port {
        tasks.push(tokio::spawn(serve_stats(stats_port, stats.clone())));
    }

    Ok(Started {
        port,
        stats,
        handle,
        tasks,
    })
}

fn namespace_uri(index: u16) -> String {
    format!("urn:uns:opcua-testserver:ns{index}")
}

/// Creates a variable per scenario tag, under the Objects folder, with an
/// initial value of the declared type so the server reports the right data
/// type for it.
fn build_address_space(
    scenario: &Scenario,
    managers: &BTreeMap<u16, Arc<SimpleNodeManager>>,
) -> Result<()> {
    // Variables hang off a folder inside their own namespace rather than
    // straight off Objects. Objects belongs to the core namespace, whose node
    // manager is a different one, and a browse of it would not return
    // references held in this manager's address space.
    for (index, nm) in managers {
        let folder = scenario_folder(*index);
        let mut space = nm.address_space().write();
        if !space.add_folder(
            &folder,
            "Scenario",
            "Scenario",
            &NodeId::objects_folder_id(),
        ) {
            return Err(anyhow!("could not add the scenario folder for ns={index}"));
        }
    }

    for tag in &scenario.tags {
        let first = tag
            .script
            .first()
            .ok_or_else(|| anyhow!("tag {} has an empty script", tag.node_id))?;
        let value = variant_for(tag.tag_type, &first.value)
            .with_context(|| format!("tag {} initial value", tag.node_id))?;
        insert(managers, &tag.node_id, value)?;
    }

    for g in &scenario.generators {
        let zero = zero_for(g.tag_type);
        for i in 0..g.count {
            insert(managers, &g.node_id(i), zero.clone())?;
        }
    }
    Ok(())
}

/// The folder that a namespace's scenario variables are organized by.
pub fn scenario_folder(namespace: u16) -> NodeId {
    NodeId::new(namespace, UAString::from("Scenario"))
}

fn insert(
    managers: &BTreeMap<u16, Arc<SimpleNodeManager>>,
    node_id: &str,
    value: Variant,
) -> Result<()> {
    let index = namespace_index_of(node_id)?;
    let parent = &scenario_folder(index);
    let nm = managers
        .get(&index)
        .ok_or_else(|| anyhow!("no node manager for ns={index}"))?;
    let id = parse_node_id(node_id)?;
    let name = display_name(node_id);
    let browse_name = QualifiedName::new(index, UAString::from(name.clone()));

    let mut space = nm.address_space().write();
    let variable = Variable::new(&id, browse_name, name, value);
    if space.add_variables(vec![variable], parent) != vec![true] {
        return Err(anyhow!("could not add {node_id} to the address space"));
    }
    Ok(())
}

/// Parses `ns=<n>;s=<string>` into a NodeId. Only the string identifier form is
/// used by scenarios, and taking the identifier as the whole remainder keeps
/// node ids that contain `;`, quotes or slashes intact.
pub fn parse_node_id(node_id: &str) -> Result<NodeId> {
    let index = namespace_index_of(node_id)?;
    let rest = node_id
        .split_once(';')
        .map(|(_, rest)| rest)
        .ok_or_else(|| anyhow!("node id {node_id} has no identifier"))?;
    let identifier = rest
        .strip_prefix("s=")
        .ok_or_else(|| anyhow!("node id {node_id} is not a string identifier (s=...)"))?;
    Ok(NodeId::new(index, UAString::from(identifier)))
}

/// The identifier part of a node id, used as the browse and display name.
/// Splitting on ";s=" rather than "s=" matters: the first "s=" in
/// "ns=2;s=Load.Tag0001" is the one inside "ns=", which would leave the name
/// as "2;s=Load.Tag0001".
fn display_name(node_id: &str) -> String {
    node_id
        .split_once(";s=")
        .map(|(_, name)| name.to_string())
        .unwrap_or_else(|| node_id.to_string())
}

/// Converts a scenario value to an OPC UA variant of the declared type.
///
/// Integral types go through serde_json's i64/u64 accessors, which are exact,
/// so a scenario can carry an Int64 above 2^53 and the server presents the
/// value the scenario asked for rather than a float approximation of it.
pub fn variant_for(tag_type: TagType, value: &serde_json::Value) -> Result<Variant> {
    use TagType::*;
    let wrong = || anyhow!("value {value} is not a {tag_type:?}");
    Ok(match tag_type {
        Boolean => Variant::Boolean(value.as_bool().ok_or_else(wrong)?),
        SByte => Variant::SByte(i8::try_from(value.as_i64().ok_or_else(wrong)?)?),
        Byte => Variant::Byte(u8::try_from(value.as_u64().ok_or_else(wrong)?)?),
        Int16 => Variant::Int16(i16::try_from(value.as_i64().ok_or_else(wrong)?)?),
        UInt16 => Variant::UInt16(u16::try_from(value.as_u64().ok_or_else(wrong)?)?),
        Int32 => Variant::Int32(i32::try_from(value.as_i64().ok_or_else(wrong)?)?),
        UInt32 => Variant::UInt32(u32::try_from(value.as_u64().ok_or_else(wrong)?)?),
        Int64 => Variant::Int64(value.as_i64().ok_or_else(wrong)?),
        UInt64 => Variant::UInt64(value.as_u64().ok_or_else(wrong)?),
        Float => Variant::Float(value.as_f64().ok_or_else(wrong)? as f32),
        Double => Variant::Double(value.as_f64().ok_or_else(wrong)?),
        String => Variant::String(UAString::from(value.as_str().ok_or_else(wrong)?)),
        DateTime => {
            let text = value.as_str().ok_or_else(wrong)?;
            let parsed: UaDateTime = text
                .parse()
                .map_err(|_| anyhow!("value {text} is not an RFC 3339 date-time"))?;
            Variant::DateTime(Box::new(parsed))
        }
    })
}

fn zero_for(tag_type: TagType) -> Variant {
    use TagType::*;
    match tag_type {
        Boolean => Variant::Boolean(false),
        SByte => Variant::SByte(0),
        Byte => Variant::Byte(0),
        Int16 => Variant::Int16(0),
        UInt16 => Variant::UInt16(0),
        Int32 => Variant::Int32(0),
        UInt32 => Variant::UInt32(0),
        Int64 => Variant::Int64(0),
        UInt64 => Variant::UInt64(0),
        Float => Variant::Float(0.0),
        Double => Variant::Double(0.0),
        String => Variant::String(UAString::from("")),
        DateTime => Variant::DateTime(Box::new(UaDateTime::now())),
    }
}

/// Applies scheduled and generated values. Setting a value through the node
/// manager notifies subscriptions, so a change that lasts less than one
/// sampling interval still reaches a monitored item's queue.
async fn tick(
    scenario: Scenario,
    managers: BTreeMap<u16, Arc<SimpleNodeManager>>,
    handle: ServerHandle,
    stats: Arc<Stats>,
) {
    // Pre-resolve node ids and the step schedule, so the hot loop does no
    // parsing and no allocation per tag.
    let scripted: Vec<ScriptedTag> = scenario
        .tags
        .iter()
        .filter_map(|tag| {
            let id = parse_node_id(&tag.node_id).ok()?;
            let ns = namespace_index_of(&tag.node_id).ok()?;
            let mut steps: Vec<(u64, Variant)> = tag
                .script
                .iter()
                .filter_map(|s| {
                    variant_for(tag.tag_type, &s.value)
                        .ok()
                        .map(|v| (s.at_ms, v))
                })
                .collect();
            steps.sort_by_key(|(at, _)| *at);
            Some((id, ns, steps, tag.repeat_ms))
        })
        .collect();

    // Each generated tag changes once per period, staggered across the block so
    // the load arrives evenly rather than as one burst per period.
    let generated: Vec<GeneratedBlock> = scenario
        .generators
        .iter()
        .map(|g| {
            let period_ms = (1000.0 / g.rate_hz).round().max(1.0) as u64;
            let ids = (0..g.count)
                .filter_map(|i| {
                    let raw = g.node_id(i);
                    let id = parse_node_id(&raw).ok()?;
                    let ns = namespace_index_of(&raw).ok()?;
                    let offset = (i as u64 * period_ms) / g.count.max(1) as u64;
                    Some((id, ns, offset))
                })
                .collect();
            (ids, period_ms, g.tag_type)
        })
        .collect();

    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let subscriptions = handle.subscriptions().clone();

    // The schedule runs on the real clock, not on a tick count. A tick that
    // arrives late widens the window rather than shifting the schedule, so a
    // step still fires exactly once even when the runtime is busy -- which it
    // is under load, and in a single-threaded test runtime.
    let start = tokio::time::Instant::now();
    let mut prev_ms = 0u64;
    let mut n: u64 = 0;

    loop {
        ticker.tick().await;
        let now_ms = start.elapsed().as_millis() as u64;
        if now_ms == prev_ms {
            continue;
        }
        n += 1;
        let mut applied = 0u64;

        for (id, ns, steps, repeat) in &scripted {
            for (at, value) in steps {
                if firings_in(*at, *repeat, prev_ms, now_ms) == 0 {
                    continue;
                }
                if let Some(nm) = managers.get(ns) {
                    if set(nm, &subscriptions, id, value.clone()) {
                        applied += 1;
                    }
                }
            }
        }

        for (ids, period_ms, tag_type) in &generated {
            for (id, ns, offset) in ids {
                let times = firings_in(*offset, Some(*period_ms), prev_ms, now_ms);
                if times == 0 {
                    continue;
                }
                let value = generated_value(*tag_type, n);
                if let Some(nm) = managers.get(ns) {
                    if set(nm, &subscriptions, id, value) {
                        applied += 1;
                    }
                }
            }
        }

        prev_ms = now_ms;
        stats.add(applied);
    }
}

/// How many times a step at `offset` ms, repeating every `period` ms, falls in
/// the half-open window (prev, now]. Counting rather than testing means a
/// window wider than one period is handled instead of silently dropping
/// firings, which is what a stalled runtime produces.
fn firings_in(offset: u64, period: Option<u64>, prev: u64, now: u64) -> u64 {
    match period {
        None | Some(0) => u64::from(offset > prev && offset <= now),
        Some(period) => {
            // Firings are at offset, offset + period, offset + 2*period, ...
            // Count how many are at or below `now` and subtract those at or
            // below `prev`.
            let upto = |t: u64| -> u64 {
                if t < offset {
                    0
                } else {
                    (t - offset) / period + 1
                }
            };
            upto(now).saturating_sub(upto(prev))
        }
    }
}

fn generated_value(tag_type: TagType, n: u64) -> Variant {
    match tag_type {
        TagType::Double => Variant::Double(n as f64),
        TagType::Float => Variant::Float(n as f32),
        TagType::Int64 => Variant::Int64(n as i64),
        TagType::UInt64 => Variant::UInt64(n),
        TagType::Int32 => Variant::Int32((n % i32::MAX as u64) as i32),
        TagType::UInt32 => Variant::UInt32((n % u32::MAX as u64) as u32),
        TagType::Boolean => Variant::Boolean(n.is_multiple_of(2)),
        TagType::String => Variant::String(UAString::from(format!("v{n}"))),
        other => zero_for(other),
    }
}

fn set(
    nm: &SimpleNodeManager,
    subscriptions: &opcua::server::SubscriptionCache,
    id: &NodeId,
    value: Variant,
) -> bool {
    let now = UaDateTime::now();
    let dv = DataValue {
        value: Some(value),
        status: Some(StatusCode::Good),
        source_timestamp: Some(now),
        server_timestamp: Some(now),
        ..Default::default()
    };
    match nm.set_value(subscriptions, id, None, dv) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("set {id} failed: {e}");
            false
        }
    }
}

/// Serves `GET /stats`, which drills read to learn how many changes the server
/// has applied and therefore how many rows they should find stored.
async fn serve_stats(port: u16, stats: Arc<Stats>) {
    use axum::{routing::get, Json, Router};
    let app = Router::new().route(
        "/stats",
        get(move || {
            let stats = stats.clone();
            async move { Json(serde_json::json!({ "changes": stats.changes() })) }
        }),
    );
    match TcpListener::bind(("0.0.0.0", port)).await {
        Ok(listener) => {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!("stats server stopped: {e}");
            }
        }
        Err(e) => tracing::error!("bind stats port {port}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_fires_once_in_the_window_that_covers_it() {
        assert_eq!(firings_in(1000, None, 990, 995), 0);
        assert_eq!(firings_in(1000, None, 995, 1000), 1);
        assert_eq!(firings_in(1000, None, 1000, 1005), 0);
    }

    #[test]
    fn a_repeating_step_fires_once_per_period() {
        // At 1000 ms, repeating every 2000 ms: 1000, 3000, 5000, ...
        assert_eq!(firings_in(1000, Some(2000), 995, 1000), 1);
        assert_eq!(firings_in(1000, Some(2000), 1995, 2000), 0);
        assert_eq!(firings_in(1000, Some(2000), 2995, 3000), 1);
        assert_eq!(firings_in(1000, Some(2000), 4995, 5000), 1);
    }

    /// A late tick must not lose firings: this is what the tick-count clock got
    /// wrong, and it made the 1000 ms step arrive hundreds of milliseconds late.
    #[test]
    fn a_window_wider_than_the_period_counts_every_firing() {
        // 400 ms of stall across a 100 ms period is four firings, not one.
        assert_eq!(firings_in(0, Some(100), 600, 1000), 4);
        // And a step whose window was skipped entirely still fires.
        assert_eq!(firings_in(1000, Some(2000), 500, 1500), 1);
    }

    #[test]
    fn display_name_is_the_identifier_not_part_of_the_namespace() {
        assert_eq!(display_name("ns=2;s=Load.Tag0001"), "Load.Tag0001");
        assert_eq!(
            display_name(r#"ns=3;s="DB_Main"."Station/1""#),
            r#""DB_Main"."Station/1""#
        );
    }

    #[test]
    fn node_ids_with_reserved_characters_parse_whole() {
        let id = parse_node_id(r#"ns=3;s="DB_Main"."Station/1""#).unwrap();
        assert_eq!(id.namespace, 3);
        assert_eq!(
            id.identifier,
            opcua::types::Identifier::String(UAString::from(r#""DB_Main"."Station/1""#))
        );
    }

    #[test]
    fn an_int64_above_2p53_reaches_the_variant_exactly() {
        let v = variant_for(TagType::Int64, &serde_json::json!(9007199254740993u64)).unwrap();
        assert_eq!(v, Variant::Int64(9007199254740993));
    }
}
