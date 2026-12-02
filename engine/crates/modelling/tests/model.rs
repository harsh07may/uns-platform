//! Model loading, validation and the two shipped fixtures.
//!
//! The database tests are `#[ignore]`d, because CI's Rust job has no stack and
//! a plain `cargo test` has to pass without one. Run them with
//! `cargo test -p modelling --test model -- --ignored`, once `make stack-up`
//! has brought the database up.

use std::path::{Path, PathBuf};

use modelling::model::{
    validate, AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, Rule, RuleId,
    RuleKind, ShiftCalendar, Transform,
};
use modelling::schema::{ensure_schema, load_models, seed_from_json};
use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

const ROOT: &str = "demo/site/area/line";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/models")
        .join(name)
}

fn load_fixture(name: &str) -> Model {
    let path = fixture(name);
    let json =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    Model::from_json(&json).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// An attribute whose every field is consistent, so a test can introduce one
/// fault and know that is the only thing wrong.
fn attr(id: u32, asset: &str, name: &str) -> Attribute {
    Attribute {
        id: AttrId(id),
        path: format!("{ROOT}/{asset}/state/{name}"),
        raw_topic: format!("raw/gw/src/ns=2;s={asset}.{name}"),
        gateway: "gw".to_string(),
        source: "src".to_string(),
        kind: AttrKind::Boolean,
        transform: Transform::None,
        unit: None,
    }
}

fn model(attributes: Vec<Attribute>, rules: Vec<Rule>, kpis: Vec<Kpi>) -> Model {
    Model {
        revision: "test-model-1".to_string(),
        root: ROOT.to_string(),
        attributes,
        rules,
        kpis,
        shifts: ShiftCalendar::default(),
    }
}

/// The problems `validate` reported, or a panic if it accepted the model.
fn problems(m: &Model) -> Vec<String> {
    match validate(m) {
        Ok(()) => panic!("validate accepted a model it should have rejected"),
        Err(problems) => problems,
    }
}

fn mentions(problems: &[String], needle: &str) -> bool {
    problems.iter().any(|p| p.contains(needle))
}

// --- validation ------------------------------------------------------------

/// Two attributes on one UNS path means two values fighting over one retained
/// topic: whichever published last wins, and a subscriber cannot tell which
/// tag it is reading.
#[test]
fn validate_rejects_two_attributes_on_one_uns_path() {
    let mut second = attr(2, "pump", "running");
    second.path = attr(1, "pump", "running").path;
    let m = model(vec![attr(1, "pump", "running"), second], vec![], vec![]);

    let problems = problems(&m);
    assert!(
        mentions(&problems, &format!("{ROOT}/pump/state/running")),
        "the duplicated path must be named: {problems:?}"
    );
}

/// Rules reference attributes, never raw topics, so a re-mapped tag changes one
/// row. A dangling reference means a rule that silently never fires.
#[test]
fn validate_rejects_a_rule_referencing_an_unknown_attribute() {
    let m = model(
        vec![attr(1, "pump", "running")],
        vec![Rule {
            id: RuleId(1),
            attr: AttrId(99),
            kind: RuleKind::RisingEdge,
            event: "pump_started".to_string(),
        }],
        vec![],
    );

    let problems = problems(&m);
    assert!(
        mentions(&problems, "99"),
        "the unknown attribute id must be named: {problems:?}"
    );
}

/// Ideal cycle time is still something to be measured on the plant. A defaulted
/// value would make every OEE a fabricated number, so the model must carry one.
#[test]
fn validate_rejects_a_kpi_whose_oee_kind_has_no_ideal_cycle_time() {
    let m = model(
        vec![attr(1, "pump", "running")],
        vec![],
        vec![Kpi {
            id: KpiId(1),
            path: format!("{ROOT}/kpi/overall_effectiveness"),
            kind: KpiKind::Oee,
            inputs: vec![
                KpiInput::Event("cycle_completed".to_string()),
                KpiInput::Event("part_rejected".to_string()),
            ],
            unit: None,
            ideal_cycle_time_s: None,
        }],
    );

    let problems = problems(&m);
    assert!(
        mentions(&problems, "ideal_cycle_time_s"),
        "the missing field must be named: {problems:?}"
    );
}

/// An operator fixing one error per deploy cycle is the experience to avoid.
#[test]
fn validate_reports_every_problem_not_just_the_first() {
    let mut duplicate = attr(2, "pump", "running");
    duplicate.path = attr(1, "pump", "running").path;
    let m = model(
        vec![attr(1, "pump", "running"), duplicate],
        vec![Rule {
            id: RuleId(1),
            attr: AttrId(99),
            kind: RuleKind::RisingEdge,
            event: "pump_started".to_string(),
        }],
        vec![Kpi {
            id: KpiId(1),
            path: format!("{ROOT}/kpi/overall_effectiveness"),
            kind: KpiKind::Oee,
            inputs: vec![KpiInput::Event("cycle_completed".to_string())],
            unit: None,
            ideal_cycle_time_s: None,
        }],
    );

    let problems = problems(&m);
    assert!(
        mentions(&problems, "/pump/state/running"),
        "the duplicate path is reported: {problems:?}"
    );
    assert!(
        mentions(&problems, "99"),
        "the dangling rule is reported: {problems:?}"
    );
    assert!(
        mentions(&problems, "ideal_cycle_time_s"),
        "the OEE without an ideal cycle time is reported: {problems:?}"
    );
}

// --- the two shipped fixtures ---------------------------------------------

#[test]
fn validate_accepts_both_shipped_fixtures() {
    for name in ["rig.json", "water-treatment.json"] {
        let m = load_fixture(name);
        if let Err(problems) = validate(&m) {
            panic!("{name} must be a valid model, but: {problems:?}");
        }
    }
}

/// The anti-goal, from the configuration side: if the second fixture drifts
/// into a copy of the first, it stops proving that one binary runs both. The
/// rig is count-driven; water treatment is threshold-driven with a
/// `time_in_state` KPI.
#[test]
fn the_two_fixtures_exercise_different_rule_and_kpi_kinds() {
    let rig = load_fixture("rig.json");
    let water = load_fixture("water-treatment.json");

    assert_ne!(rig.root, water.root, "two different trees");
    assert_ne!(
        rig.shifts.tz, water.shifts.tz,
        "two different timezones, so the calendar is not hardcoded"
    );
    assert!(
        rig.shifts.starts.is_empty() && water.shifts.starts.is_empty(),
        "both exercise the default single 24-hour shift rather than bypassing it"
    );

    let rig_kpis: Vec<KpiKind> = rig.kpis.iter().map(|k| k.kind).collect();
    let water_kpis: Vec<KpiKind> = water.kpis.iter().map(|k| k.kind).collect();
    assert!(
        rig_kpis.contains(&KpiKind::Count),
        "the rig is count-driven: {rig_kpis:?}"
    );
    assert!(
        water_kpis.contains(&KpiKind::TimeInState),
        "water treatment uses time_in_state rather than a count: {water_kpis:?}"
    );
    assert!(
        !water_kpis.contains(&KpiKind::Count),
        "water treatment must not fall back on the rig's KPI kind: {water_kpis:?}"
    );

    assert!(
        water
            .rules
            .iter()
            .any(|r| matches!(r.kind, RuleKind::Threshold { .. })),
        "water treatment is threshold-driven"
    );
    assert!(
        rig.rules
            .iter()
            .any(|r| matches!(r.kind, RuleKind::CounterDelta { .. })),
        "the rig counts"
    );
}

// --- the database ----------------------------------------------------------

async fn connect() -> Client {
    let (client, connection) = tokio_postgres::connect(DATABASE_URL, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {DATABASE_URL} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("database connection closed: {e}");
        }
    });
    client
}

/// A model revision unique to this test, so tests can run together without
/// reading each other's rows.
fn revision(name: &str) -> String {
    format!(
        "test-{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

async fn cleanup(client: &Client, revision: &str) {
    let _ = client
        .execute("DELETE FROM models WHERE revision = $1", &[&revision])
        .await;
}

/// The engine owns its own schema and creates it at every boot, because
/// `init.sql` runs only on an empty volume and there is no migration runner.
/// A second boot must not fail.
///
/// Two boots at once must not fail either. `CREATE TABLE IF NOT EXISTS` is not
/// atomic: both connections pass the existence check and the loser fails on
/// `pg_type`'s unique index. That only happens on a database that has not got
/// the tables yet -- which is every fresh one, and is where this failed before
/// `ensure_schema` retried.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn ensure_schema_is_idempotent() {
    let client = connect().await;
    let other = connect().await;

    let (first, second) = tokio::join!(ensure_schema(&client), ensure_schema(&other));
    first.expect("one boot must create the schema despite racing another");
    second.expect("the other boot must succeed despite racing the first");

    ensure_schema(&client)
        .await
        .expect("a later boot finds the tables and does nothing");

    for table in [
        "models",
        "model_attributes",
        "model_rules",
        "model_kpis",
        "model_shifts",
    ] {
        let exists: bool = client
            .query_one("SELECT to_regclass($1) IS NOT NULL", &[&table])
            .await
            .unwrap_or_else(|e| panic!("look up {table}: {e}"))
            .get(0);
        assert!(exists, "{table} must exist after ensure_schema");
    }
}

/// Postgres is the source of truth: the JSON fixtures only seed it. What the
/// engine then runs on is what `load_models` returns, so the two must agree
/// down to every rule and KPI — both fixtures, because between them they use
/// every transform, rule and KPI kind there is.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn seeding_then_loading_round_trips_a_model() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    for (i, name) in ["rig.json", "water-treatment.json"].iter().enumerate() {
        // The fixture's own revision, replaced with one unique to this run so
        // parallel tests and repeat runs do not collide.
        let mut expected = load_fixture(name);
        let revision = revision(&format!("roundtrip-{i}"));
        expected.revision = revision.clone();
        let path = std::env::temp_dir().join(format!("{revision}.json"));
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&expected).expect("re-encode"),
        )
        .expect("write the seed file");
        cleanup(&client, &revision).await;

        let seeded = seed_from_json(&client, &path)
            .await
            .unwrap_or_else(|e| panic!("seed {name}: {e}"));
        assert_eq!(seeded, revision, "seeding reports the revision it stored");

        let loaded = load_models(&client).await.expect("load the models");
        let mine = loaded
            .iter()
            .find(|m| m.revision == revision)
            .unwrap_or_else(|| panic!("the seeded revision must load back: {revision}"));
        assert_eq!(mine, &expected, "{name} loads back as the model seeded");

        // Seeding the same revision again replaces it rather than duplicating
        // it, because Plan 3's control API will write these same tables.
        seed_from_json(&client, &path)
            .await
            .unwrap_or_else(|e| panic!("re-seed {name}: {e}"));
        let loaded = load_models(&client).await.expect("reload the models");
        assert_eq!(
            loaded.iter().filter(|m| m.revision == revision).count(),
            1,
            "one row per revision, however often it is seeded"
        );

        cleanup(&client, &revision).await;
        let _ = std::fs::remove_file(&path);
    }
}
