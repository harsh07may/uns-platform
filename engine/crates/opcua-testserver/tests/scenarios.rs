//! Integration tests: a real OPC UA client against the scripted server.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use opcua::client::{Client, ClientBuilder, IdentityToken, Session};
use opcua::crypto::SecurityPolicy;
use opcua::types::{
    AttributeId, BrowseDescription, BrowseDirection, BrowseResultMask, MessageSecurityMode,
    ReadValueId, ReferenceTypeId, TimestampsToReturn, Variant,
};
use opcua_testserver::scenario::Scenario;
use opcua_testserver::server::{
    parse_node_id, scenario_folder, start, Security, ServerOptions, Started,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The server listens on IPv4 only, and `localhost` may resolve to `::1` first,
/// which the OPC UA client does not fall back from.
const HOST: &str = "127.0.0.1";

fn scenario_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../../testdata/scenarios/{name}"))
}

/// Each test gets its own PKI directory under the system temp dir, so the
/// tests can run in parallel and nothing lands in the working tree.
fn pki_dir(test: &str) -> String {
    let dir = std::env::temp_dir().join(format!("uns-testserver-pki/{test}"));
    dir.to_string_lossy().into_owned()
}

async fn serve(test: &str, scenario: &str, opts: ServerOptions) -> Started {
    let scenario = Scenario::load(&scenario_path(scenario)).expect("load scenario");
    start(
        scenario,
        ServerOptions {
            port: 0,
            pki_dir: Some(pki_dir(test)),
            host: Some(HOST.to_string()),
            ..opts
        },
    )
    .await
    .expect("start server")
}

fn client(test: &str) -> Client {
    ClientBuilder::new()
        .application_name("uns-testserver-tests")
        .application_uri("urn:uns:testserver:tests")
        .pki_dir(pki_dir(&format!("{test}-client")))
        .create_sample_keypair(true)
        .trust_server_certs(true)
        .session_retry_limit(1)
        .session_retry_initial(Duration::from_millis(200))
        .client()
        .expect("build client")
}

async fn session_for(
    test: &str,
    port: u16,
    policy: SecurityPolicy,
    mode: MessageSecurityMode,
    identity: IdentityToken,
) -> Result<Arc<Session>, String> {
    let endpoint = format!("opc.tcp://{HOST}:{port}/");
    let (session, loop_) = client(test)
        .connect_to_matching_endpoint((endpoint.as_str(), policy.to_str(), mode), identity)
        .await
        .map_err(|e| format!("connect: {e}"))?;
    loop_.spawn();
    tokio::time::timeout(Duration::from_secs(10), session.wait_for_connection())
        .await
        .map_err(|_| "session did not connect within 10 s".to_string())?;
    Ok(session)
}

async fn anonymous_session(test: &str, port: u16) -> Arc<Session> {
    session_for(
        test,
        port,
        SecurityPolicy::None,
        MessageSecurityMode::None,
        IdentityToken::Anonymous,
    )
    .await
    .expect("connect anonymously")
}

async fn read_value(session: &Session, node_id: &str) -> opcua::types::DataValue {
    let id = parse_node_id(node_id).expect("parse node id");
    let mut values = session
        .read(
            &[ReadValueId {
                node_id: id,
                attribute_id: AttributeId::Value as u32,
                ..Default::default()
            }],
            TimestampsToReturn::Both,
            0.0,
        )
        .await
        .expect("read");
    values.pop().expect("one value")
}

/// Sleeps until `ms` after the server's own clock started, so an assertion
/// lands inside the interval the scenario intends rather than wherever the
/// connection handshake happened to finish.
async fn at_ms(t0: Instant, ms: u64) {
    let target = t0 + Duration::from_millis(ms);
    let now = Instant::now();
    if target > now {
        tokio::time::sleep(target - now).await;
    }
}

// --- tests -----------------------------------------------------------------

/// Machine.Running is false from the start and goes true at 1000 ms, so a read
/// either side of that boundary must see the scripted value.
#[tokio::test]
async fn scripted_values_follow_schedule() {
    // Building a client generates an RSA key when its PKI directory is empty,
    // which takes seconds and blocks this thread -- the one the server's clock
    // runs on. Left until after `serve`, that clock would start seconds after
    // `t0` and both reads would land before the step. Generate the key first.
    drop(client("schedule"));
    let server = serve("schedule", "basic.json", ServerOptions::default()).await;
    let t0 = Instant::now();
    let session = anonymous_session("schedule", server.port).await;

    at_ms(t0, 600).await;
    let early = read_value(&session, "ns=2;s=Machine.Running").await;
    assert_eq!(
        early.value,
        Some(Variant::Boolean(false)),
        "at 600 ms the scenario has not yet set it true"
    );

    at_ms(t0, 1600).await;
    let late = read_value(&session, "ns=2;s=Machine.Running").await;
    assert_eq!(
        late.value,
        Some(Variant::Boolean(true)),
        "at 1600 ms the 1000 ms step should have fired"
    );
}

/// An Int64 above 2^53 must reach the client unchanged. This is what makes the
/// end-to-end drill meaningful: if the server itself rounded the value, the
/// pipeline could not be shown to carry it.
#[tokio::test]
async fn large_int64_reaches_the_client_exactly() {
    let server = serve("exact", "basic.json", ServerOptions::default()).await;
    let session = anonymous_session("exact", server.port).await;

    let dv = read_value(&session, "ns=2;s=Machine.PartCount").await;
    assert_eq!(
        dv.value,
        Some(Variant::Int64(9007199254740993)),
        "the scenario's 2^53+1 part count must not be rounded"
    );
}

/// The load scenario declares 1000 generated tags, and a drill sizes its
/// expectations from that count, so browsing must find exactly that many.
#[tokio::test]
async fn generator_creates_count_tags() {
    let server = serve("generator", "load-1000.json", ServerOptions::default()).await;
    let session = anonymous_session("generator", server.port).await;

    let mut found = 0usize;
    let mut results = session
        .browse(
            &[BrowseDescription {
                node_id: scenario_folder(2),
                browse_direction: BrowseDirection::Forward,
                reference_type_id: ReferenceTypeId::Organizes.into(),
                include_subtypes: true,
                node_class_mask: 0,
                result_mask: BrowseResultMask::All as u32,
            }],
            0,
            None,
        )
        .await
        .expect("browse");

    // A thousand references can arrive over several calls, so follow the
    // continuation points rather than counting only the first page.
    loop {
        let mut continuations = Vec::new();
        for result in results {
            for reference in result.references.unwrap_or_default() {
                if reference.browse_name.name.as_ref().starts_with("Load.Tag") {
                    found += 1;
                }
            }
            if !result.continuation_point.is_null() {
                continuations.push(result.continuation_point);
            }
        }
        if continuations.is_empty() {
            break;
        }
        results = session
            .browse_next(false, &continuations)
            .await
            .expect("browse_next");
    }
    assert_eq!(found, 1000, "load-1000.json declares 1000 generated tags");
}

/// Node IDs from S7 string addressing carry quotes, slashes, plus, hash,
/// spaces and non-ASCII. The server must serve them unchanged, because the
/// gateway's topic encoding is tested against exactly these.
#[tokio::test]
async fn odd_node_ids_are_readable() {
    let server = serve("odd", "odd-node-ids.json", ServerOptions::default()).await;
    let session = anonymous_session("odd", server.port).await;

    let scenario = Scenario::load(&scenario_path("odd-node-ids.json")).expect("load");
    for node_id in scenario.node_ids() {
        let dv = read_value(&session, &node_id).await;
        assert!(
            dv.value.is_some(),
            "{node_id} read back no value (status {:?})",
            dv.status
        );
        assert!(
            dv.status.unwrap_or(opcua::types::StatusCode::Bad).is_good(),
            "{node_id} read back status {:?}",
            dv.status
        );
    }
}

/// A secured endpoint with username auth must refuse the wrong password. The
/// gateway's own test for this depends on the server actually enforcing it.
#[tokio::test]
async fn rejects_wrong_password() {
    let server = serve(
        "password",
        "basic.json",
        ServerOptions {
            security: Security::Basic256Sha256,
            user: Some(("uns_reader".into(), "correct-password".into())),
            ..Default::default()
        },
    )
    .await;

    let good = session_for(
        "password-good",
        server.port,
        SecurityPolicy::Basic256Sha256,
        MessageSecurityMode::SignAndEncrypt,
        IdentityToken::UserName("uns_reader".into(), "correct-password".into()),
    )
    .await;
    assert!(
        good.is_ok(),
        "the right password must work, or this test cannot tell a refusal \
         from a broken endpoint: {:?}",
        good.err()
    );

    let bad = session_for(
        "password-bad",
        server.port,
        SecurityPolicy::Basic256Sha256,
        MessageSecurityMode::SignAndEncrypt,
        IdentityToken::UserName("uns_reader".into(), "wrong-password".into()),
    )
    .await;
    assert!(bad.is_err(), "a wrong password must not activate a session");
}

/// 1000 tags at 1 Hz is 1000 changes a second, so three seconds should land
/// between two and four thousand. The bounds are wide because the first second
/// overlaps server startup.
#[tokio::test]
async fn stats_counts_changes() {
    let stats_port = free_port().await;
    let server = serve(
        "stats",
        "load-1000.json",
        ServerOptions {
            stats_port: Some(stats_port),
            ..Default::default()
        },
    )
    .await;

    tokio::time::sleep(Duration::from_secs(3)).await;

    let counted = server.stats.changes();
    assert!(
        (2_000..=4_000).contains(&counted),
        "after 3 s at 1000 changes/s, stats counted {counted}, want 2000..=4000"
    );

    // The same number must be readable over HTTP, which is how drills read it.
    let body = http_get(stats_port, "/stats").await;
    let doc: serde_json::Value = serde_json::from_str(&body)
        .unwrap_or_else(|e| panic!("stats body {body:?} is not JSON: {e}"));
    let served = doc["changes"].as_u64().expect("changes is a number");
    assert!(
        served >= counted,
        "the endpoint reported {served} changes, fewer than the {counted} already counted"
    );
}

async fn free_port() -> u16 {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    l.local_addr().expect("addr").port()
}

/// A minimal HTTP/1.1 GET, so the test can read the stats endpoint without
/// pulling an HTTP client into the dependency tree.
async fn http_get(port: u16, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to stats port");
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or(response)
}
