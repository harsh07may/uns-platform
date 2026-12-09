//! Model loading, validation and the two shipped fixtures.
//!
//! The database tests are `#[ignore]`d, because CI's Rust job has no stack and
//! a plain `cargo test` has to pass without one. Run them with
//! `cargo test -p modelling --test model -- --ignored`, once `make stack-up`
//! has brought the database up.

use std::path::{Path, PathBuf};

use modelling::model::{
    validate, AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, Rule, RuleId,
    RuleKind, ShiftCalendar, Transform, Value,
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
        sealing_fallback_s: None,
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

/// A rule whose kind cannot read its attribute's kind loads cleanly and then
/// counts nothing, forever — the same silent zero as a dangling reference.
#[test]
fn validate_rejects_a_rule_kind_that_cannot_read_its_attribute_kind() {
    let cases = [
        (RuleKind::RisingEdge, AttrKind::Integer),
        (RuleKind::FallingEdge, AttrKind::Real),
        (RuleKind::CounterDelta { max_step: 10 }, AttrKind::Real),
        (RuleKind::CounterDelta { max_step: 10 }, AttrKind::Boolean),
        (RuleKind::Threshold { above: 1.0 }, AttrKind::Boolean),
        (RuleKind::Threshold { above: 1.0 }, AttrKind::Text),
    ];
    for (kind, attr_kind) in cases {
        let mut a = attr(1, "pump", "running");
        a.kind = attr_kind;
        let m = model(
            vec![a],
            vec![Rule {
                id: RuleId(7),
                attr: AttrId(1),
                kind: kind.clone(),
                event: "e".to_string(),
            }],
            vec![],
        );
        let problems = problems(&m);
        assert!(
            mentions(&problems, "rule 7") && mentions(&problems, attr_kind.as_str()),
            "{kind:?} on {attr_kind:?} must be rejected, naming both: {problems:?}"
        );
    }
}

#[test]
fn validate_accepts_each_rule_kind_on_a_kind_it_can_read() {
    let cases = [
        (RuleKind::RisingEdge, AttrKind::Boolean),
        (RuleKind::FallingEdge, AttrKind::Boolean),
        (RuleKind::CounterDelta { max_step: 10 }, AttrKind::Integer),
        (RuleKind::Threshold { above: 1.0 }, AttrKind::Integer),
        (RuleKind::Threshold { above: 1.0 }, AttrKind::Real),
    ];
    for (kind, attr_kind) in cases {
        let mut a = attr(1, "pump", "running");
        a.kind = attr_kind;
        let m = model(
            vec![a],
            vec![Rule {
                id: RuleId(7),
                attr: AttrId(1),
                kind: kind.clone(),
                event: "e".to_string(),
            }],
            vec![],
        );
        assert_eq!(validate(&m), Ok(()), "{kind:?} on {attr_kind:?}");
    }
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

/// The events a KPI folds over are the ones this model's rules emit; nothing
/// else ever reaches the evaluator. A typo'd event name is the same silent
/// failure as a dangling attribute reference, and worse to spot: the KPI
/// publishes on every window and publishes zero, for the life of the
/// deployment. The rule set names the valid events, so `validate` can say so.
#[test]
fn validate_rejects_a_kpi_input_naming_an_event_no_rule_emits() {
    let kpi = |event: &str| Kpi {
        id: KpiId(1),
        path: format!("{ROOT}/kpi/parts_started"),
        kind: KpiKind::Count,
        inputs: vec![KpiInput::Event(event.to_string())],
        unit: None,
        ideal_cycle_time_s: None,
    };
    let with = |event: &str| {
        model(
            vec![attr(1, "pump", "running")],
            vec![Rule {
                id: RuleId(1),
                attr: AttrId(1),
                kind: RuleKind::RisingEdge,
                event: "pump_started".to_string(),
            }],
            vec![kpi(event)],
        )
    };

    let problems = problems(&with("pump_strated"));
    assert!(
        mentions(&problems, "pump_strated"),
        "the event no rule emits must be named: {problems:?}"
    );

    // And the same KPI, spelled the way the rule emits it, is accepted — the
    // check must reject the typo, not the shape.
    if let Err(problems) = validate(&with("pump_started")) {
        panic!("an event a rule does emit must be accepted, but: {problems:?}");
    }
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
/// rig counts and reads a packed status word; water treatment is
/// threshold-driven and does neither.
///
/// The shipped fixtures carry no KPIs or shift calendar — the platform is
/// connectivity, contextualisation and storage, and the seeded models show
/// that and nothing else. The KPI configuration lives in `testdata/models-kpi/`
/// and is covered by the test below.
#[test]
fn the_two_shipped_fixtures_exercise_different_rules_and_transforms() {
    let rig = load_fixture("rig.json");
    let water = load_fixture("water-treatment.json");

    assert_ne!(rig.root, water.root, "two different trees");

    // Two different gateway ids, so nothing downstream can be keyed on one.
    let gw = |m: &Model| -> Vec<String> {
        let mut v: Vec<String> = m.attributes.iter().map(|a| a.gateway.clone()).collect();
        v.sort();
        v.dedup();
        v
    };
    assert_ne!(gw(&rig), gw(&water), "two different gateways");

    let has_rule = |m: &Model, f: fn(&RuleKind) -> bool| m.rules.iter().any(|r| f(&r.kind));
    assert!(
        has_rule(&rig, |k| matches!(k, RuleKind::CounterDelta { .. })),
        "the rig counts"
    );
    assert!(
        !has_rule(&water, |k| matches!(k, RuleKind::CounterDelta { .. })),
        "water treatment must not fall back on the rig's rule kind"
    );
    assert!(
        has_rule(&water, |k| matches!(k, RuleKind::Threshold { .. })),
        "water treatment is threshold-driven"
    );
    assert!(
        !has_rule(&rig, |k| matches!(k, RuleKind::Threshold { .. })),
        "the rig must not fall back on water treatment's rule kind"
    );

    let has_transform =
        |m: &Model, f: fn(&Transform) -> bool| m.attributes.iter().any(|a| f(&a.transform));
    assert!(
        has_transform(&rig, |t| matches!(t, Transform::BitToState { .. })),
        "the rig reads a packed status word, which water treatment does not"
    );
    assert!(
        !has_transform(&water, |t| matches!(t, Transform::BitToState { .. })),
        "water treatment must not fall back on the rig's transform"
    );

    // Both carry none at all, or the strip was incomplete and the demo stack
    // would publish KPIs again.
    for (name, m) in [("rig.json", &rig), ("water-treatment.json", &water)] {
        assert!(
            m.kpis.is_empty(),
            "{name} is a seeded fixture and must carry no KPIs"
        );
        assert!(
            m.shifts.starts.is_empty(),
            "{name} is a seeded fixture and must carry no shift calendar"
        );
    }
}

/// `testdata/models-kpi/` holds the same two lines with their KPI
/// configuration, kept out of the directory the stack seeds so the demo
/// publishes none. Nothing runs them, so without this they would rot quietly:
/// this is what makes them still-valid configuration rather than a stale copy.
#[test]
fn the_kpi_reference_fixtures_validate_and_cover_different_kpi_kinds() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/models-kpi");
    let read = |name: &str| -> Model {
        let path = dir.join(name);
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let m = Model::from_json(&json).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
        if let Err(problems) = validate(&m) {
            panic!(
                "{} must be a valid model, but: {problems:?}",
                path.display()
            );
        }
        m
    };

    let rig = read("rig.json");
    let water = read("water-treatment.json");

    // A distinct revision from the seeded fixture of the same line. Seeding
    // both directories into one database is then a loud topic collision the
    // engine refuses, rather than one silently overwriting the other.
    assert_ne!(
        rig.revision,
        load_fixture("rig.json").revision,
        "the KPI reference must not share a revision with the seeded fixture"
    );

    let kinds = |m: &Model| -> Vec<KpiKind> { m.kpis.iter().map(|k| k.kind).collect() };
    assert!(
        kinds(&rig).contains(&KpiKind::Count),
        "the rig is count-driven: {:?}",
        kinds(&rig)
    );
    assert!(
        kinds(&water).contains(&KpiKind::TimeInState),
        "water treatment uses time_in_state: {:?}",
        kinds(&water)
    );
    assert!(
        !kinds(&water).contains(&KpiKind::Count),
        "water treatment must not fall back on the rig's KPI kind: {:?}",
        kinds(&water)
    );
    assert_ne!(
        rig.shifts.tz, water.shifts.tz,
        "two different timezones, so the calendar is not hardcoded"
    );
    assert!(
        water.shifts.starts.is_empty() && !rig.shifts.starts.is_empty(),
        "between them the two cover the default 24-hour window and an authored          calendar"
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

/// Nanoseconds since the epoch, for names that must be unique to one run.
fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// A model revision unique to this test, so tests can run together without
/// reading each other's rows.
fn revision(name: &str) -> String {
    format!("test-{name}-{}", stamp())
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
/// `pg_type`'s unique index.
///
/// That race only exists while the tables are still missing, and the compose
/// volume persists between runs: raced against `public`, this test is green
/// with or without the retry from the second run onwards, because
/// `IF NOT EXISTS` on a table that is already there inserts nothing to
/// collide. So each run creates its own empty schema and points both
/// connections at it, which forces the precondition every time and makes the
/// retry the only reason the test passes.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn ensure_schema_is_idempotent() {
    let client = connect().await;
    let other = connect().await;

    let schema = format!("test_ensure_schema_{}", stamp());
    client
        .batch_execute(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap_or_else(|e| panic!("create schema {schema}: {e}"));
    for c in [&client, &other] {
        c.batch_execute(&format!("SET search_path TO {schema}"))
            .await
            .unwrap_or_else(|e| panic!("point a connection at {schema}: {e}"));
    }

    // Both boots create the tables from nothing, so one of them loses the
    // catalogue race and has to retry.
    let (first, second) = tokio::join!(ensure_schema(&client), ensure_schema(&other));
    // And a third, against the tables the race left behind.
    let third = ensure_schema(&client).await;

    let mut missing = Vec::new();
    for table in [
        "models",
        "model_attributes",
        "model_rules",
        "model_kpis",
        "model_shifts",
    ] {
        // Schema-qualified, so a copy left in `public` by another test cannot
        // stand in for one this run was supposed to create.
        let qualified = format!("{schema}.{table}");
        let found = client
            .query_one("SELECT to_regclass($1) IS NOT NULL", &[&qualified])
            .await
            .map(|row| row.get::<_, bool>(0))
            .unwrap_or(false);
        if !found {
            missing.push(qualified);
        }
    }

    // Drop the run's schema before asserting: a failed assertion panics, and
    // the next run must not inherit the tables this one created.
    let _ = client
        .batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
        .await;
    for c in [&client, &other] {
        let _ = c.batch_execute("RESET search_path").await;
    }

    first.expect("one boot must create the schema despite racing another");
    second.expect("the other boot must succeed despite racing the first");
    third.expect("a later boot finds the tables and does nothing");
    assert!(
        missing.is_empty(),
        "ensure_schema returned Ok with tables missing: {missing:?}"
    );

    // And the engine's real search_path, where the tables now already exist:
    // still a no-op, and the other tests need them.
    ensure_schema(&client)
        .await
        .expect("a boot against the engine's own schema");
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

/// `load_models` reads four tables in four statements. A re-seed landing
/// between two of them -- which is what Plan 3's control API will be doing,
/// and what `seed_from_json`'s own transaction exists to make atomic on the
/// writing side -- would hand back a torn model: one revision's attributes
/// with the other's rules. That loads without complaint and never fires,
/// because its rules reference attributes the evaluator does not have.
///
/// Two shapes of one revision are seeded alternately, differing in every
/// attribute id, so any load that mixes them is visible as a rule or KPI
/// pointing at an attribute the same load did not read.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn load_models_does_not_tear_a_model_being_reseeded() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    const LOADS: usize = 400;

    let reader = connect().await;
    let writer = connect().await;
    ensure_schema(&reader).await.expect("ensure_schema");

    let revision = revision("torn");
    let mut first = load_fixture("rig.json");
    first.revision = revision.clone();
    let second = with_attr_ids_shifted(&first, 100);
    let seeds = [write_seed(&first), write_seed(&second)];

    cleanup(&reader, &revision).await;
    seed_from_json(&writer, &seeds[0])
        .await
        .unwrap_or_else(|e| panic!("seed the first shape: {e}"));

    let stop = Arc::new(AtomicBool::new(false));
    let reseeding = {
        let stop = Arc::clone(&stop);
        let seeds = seeds.clone();
        tokio::spawn(async move {
            let mut n = 0usize;
            while !stop.load(Ordering::Relaxed) {
                if let Err(e) = seed_from_json(&writer, &seeds[n % 2]).await {
                    return Err(format!("reseed {n}: {e}"));
                }
                n += 1;
            }
            Ok(n)
        })
    };

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut loads = 0usize;
    let mut torn = None;
    while loads < LOADS && std::time::Instant::now() < deadline && torn.is_none() {
        let models = load_models(&reader).await.expect("load the models");
        loads += 1;
        let Some(m) = models.iter().find(|m| m.revision == revision) else {
            // Each re-seed is one transaction, so the revision is never absent.
            torn = Some(format!(
                "load {loads} did not see revision {revision} at all"
            ));
            break;
        };
        let read: Vec<u32> = m.attributes.iter().map(|a| a.id.0).collect();
        for r in &m.rules {
            if m.attribute(r.attr).is_none() {
                torn = Some(format!(
                    "load {loads}: rule {} references attribute {}, \
                     but this load read attributes {read:?}",
                    r.id.0, r.attr.0
                ));
                break;
            }
        }
        for k in &m.kpis {
            for input in &k.inputs {
                if let KpiInput::Attr { attr, .. } = input {
                    if m.attribute(*attr).is_none() {
                        torn = Some(format!(
                            "load {loads}: kpi {} references attribute {}, \
                             but this load read attributes {read:?}",
                            k.id.0, attr.0
                        ));
                    }
                }
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
    let reseeds = reseeding.await.expect("the reseeding task");
    cleanup(&reader, &revision).await;
    for path in &seeds {
        let _ = std::fs::remove_file(path);
    }

    let reseeds = reseeds.unwrap_or_else(|e| panic!("the writer must keep succeeding: {e}"));
    assert!(torn.is_none(), "{}", torn.unwrap_or_default());
    // Both sides have to have run, or the test proved nothing.
    assert_eq!(loads, LOADS, "every load must have been attempted in time");
    assert!(
        reseeds > 1,
        "the model must have been reseeded under the reader, not {reseeds} times"
    );
}

/// The same model with every attribute id moved, references included, so two
/// shapes of one revision share no attribute id.
fn with_attr_ids_shifted(m: &Model, by: u32) -> Model {
    let mut m = m.clone();
    for a in &mut m.attributes {
        a.id = AttrId(a.id.0 + by);
    }
    for r in &mut m.rules {
        r.attr = AttrId(r.attr.0 + by);
    }
    for k in &mut m.kpis {
        for input in &mut k.inputs {
            if let KpiInput::Attr { attr, .. } = input {
                *attr = AttrId(attr.0 + by);
            }
        }
    }
    m
}

/// A model written out as JSON, for `seed_from_json` to read back.
fn write_seed(m: &Model) -> PathBuf {
    let path = std::env::temp_dir().join(format!("{}-{}.json", m.revision, stamp()));
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(m).expect("encode the model"),
    )
    .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    path
}

/// A `count`, `rate` or `ratio` KPI is fed by emissions and nothing else, and
/// an `oee`'s produced and rejected inputs likewise. `kpi::fold` skips a
/// non-event input and `kpi::fold_attr` returns at once for these kinds, so an
/// attribute in one of those positions accumulates nothing and `finish`
/// publishes a confident zero for as long as the engine runs. Arity alone was
/// satisfied, so validation let it through — and in a config-driven engine a
/// misconfiguration is the likeliest way it goes wrong in the field.
///
/// `oee` was the worse case: only input 0 was checked, so an attribute at 1 or
/// 2 left `made` at zero, which `finish` cannot tell from a true zero. It
/// published 0.0 rather than None: a plant reading 0% OEE with every machine
/// running.
#[test]
fn a_kpi_fed_by_events_rejects_an_attribute_in_an_event_position() {
    // (kind, how many inputs, which positions must be events)
    let cases: [(KpiKind, usize, &[usize]); 4] = [
        (KpiKind::Count, 1, &[0]),
        (KpiKind::Rate, 1, &[0]),
        (KpiKind::Ratio, 2, &[0, 1]),
        (KpiKind::Oee, 3, &[1, 2]),
    ];

    for (kind, arity, event_positions) in cases {
        for &at in event_positions {
            // Every input an event except the one under test, which names an
            // attribute. Input 0 of an oee is an attribute state by design, so
            // it keeps its `equals`.
            let inputs = (0..arity)
                .map(|i| {
                    // The input under test, and an oee's input 0, which is an
                    // attribute state by design and keeps its `equals`.
                    if i == at || (i == 0 && kind == KpiKind::Oee) {
                        KpiInput::Attr {
                            attr: AttrId(1),
                            equals: Some(Value::Bool(true)),
                        }
                    } else {
                        KpiInput::Event("e".to_string())
                    }
                })
                .collect();

            let m = model(
                vec![attr(1, "pump", "running")],
                vec![Rule {
                    id: RuleId(7),
                    attr: AttrId(1),
                    kind: RuleKind::RisingEdge,
                    event: "e".to_string(),
                }],
                vec![Kpi {
                    id: KpiId(1),
                    path: format!("{ROOT}/pump/kpi/k"),
                    kind,
                    inputs,
                    unit: None,
                    ideal_cycle_time_s: Some(10.0),
                }],
            );

            let found = problems(&m);
            assert!(
                mentions(&found, "must be an event"),
                "{kind:?} input {at}: an attribute there publishes zero for ever, \
                 and validate accepted it: {found:?}"
            );
        }
    }
}

/// The same kinds still accept the events they are meant to be fed by: the
/// check above must not reject a correct model. Without this, making
/// `check_kpi_inputs` reject every input of those kinds would pass.
#[test]
fn a_kpi_fed_by_events_accepts_events_in_those_positions() {
    let cases: [(KpiKind, Vec<KpiInput>); 4] = [
        (KpiKind::Count, vec![KpiInput::Event("e".into())]),
        (KpiKind::Rate, vec![KpiInput::Event("e".into())]),
        (
            KpiKind::Ratio,
            vec![KpiInput::Event("e".into()), KpiInput::Event("e".into())],
        ),
        (
            KpiKind::Oee,
            vec![
                KpiInput::Attr {
                    attr: AttrId(1),
                    equals: Some(Value::Bool(true)),
                },
                KpiInput::Event("e".into()),
                KpiInput::Event("e".into()),
            ],
        ),
    ];

    for (kind, inputs) in cases {
        let m = model(
            vec![attr(1, "pump", "running")],
            vec![Rule {
                id: RuleId(7),
                attr: AttrId(1),
                kind: RuleKind::RisingEdge,
                event: "e".to_string(),
            }],
            vec![Kpi {
                id: KpiId(1),
                path: format!("{ROOT}/pump/kpi/k"),
                kind,
                inputs,
                unit: None,
                ideal_cycle_time_s: Some(10.0),
            }],
        );
        assert_eq!(
            validate(&m),
            Ok(()),
            "{kind:?} with events must be accepted"
        );
    }
}

/// `published_paths` is what refuses two models that would publish to one
/// topic, so it has to name every topic a model publishes. A path it omits is
/// a collision the engine would not catch.
#[test]
fn published_paths_names_every_topic_a_model_publishes() {
    let m = model(
        vec![attr(1, "pump", "running")],
        vec![
            Rule {
                id: RuleId(7),
                attr: AttrId(1),
                kind: RuleKind::RisingEdge,
                event: "started".to_string(),
            },
            // Two rules, one event: the ordinary case, and the path must appear
            // once, not twice.
            Rule {
                id: RuleId(8),
                attr: AttrId(1),
                kind: RuleKind::FallingEdge,
                event: "started".to_string(),
            },
        ],
        vec![Kpi {
            id: KpiId(1),
            path: format!("{ROOT}/pump/kpi/starts"),
            kind: KpiKind::Count,
            inputs: vec![KpiInput::Event("started".into())],
            unit: None,
            ideal_cycle_time_s: None,
        }],
    );

    let mut got = modelling::model::published_paths(&m);
    got.sort();
    assert_eq!(
        got,
        vec![
            format!("{ROOT}/pump/kpi/starts"),
            format!("{ROOT}/events/started"),
            format!("{ROOT}/pump/state/running"),
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>(),
        "a topic missing here is a collision the engine cannot refuse"
    );
}

/// A model may only name gateway and source ids a gateway could actually be
/// configured with. The gateway config schema's pattern is `^[a-z0-9_]+$`, so
/// a hyphen means no gateway can ever be told to collect those tags: the model
/// loads, runs, and waits for readings that cannot arrive.
///
/// Both shipped fixtures did this -- `gw-lab-1` and `gw-water-1` -- and
/// validation never noticed, because it compared the model against itself and
/// never against the gateway's contract. It surfaced only when a gateway was
/// pointed at the rig for the first time and the broker returned
/// "'gw-lab-1' does not match pattern '^[a-z0-9_]+$'".
#[test]
fn a_model_naming_a_gateway_no_gateway_could_be_configured_with_is_rejected() {
    for (gateway, source) in [("gw-lab-1", "rig_plc"), ("gw_lab_1", "rig-plc")] {
        let mut a = attr(1, "pump", "running");
        a.gateway = gateway.to_string();
        a.source = source.to_string();
        a.raw_topic = format!("raw/{gateway}/{source}/ns=2;s=Pump.Running");
        let m = model(vec![a], vec![], vec![]);
        let found = problems(&m);
        assert!(
            mentions(&found, "no gateway could ever feed this attribute"),
            "{gateway}/{source} cannot be configured on a gateway, and validate accepted it: \
             {found:?}"
        );
    }
}

/// And the ids the fixtures now use are still accepted, so the check above
/// cannot be satisfied by rejecting everything.
#[test]
fn a_model_naming_ids_a_gateway_accepts_is_valid() {
    let mut a = attr(1, "pump", "running");
    a.gateway = "gw_lab_1".to_string();
    a.source = "rig_plc".to_string();
    a.raw_topic = "raw/gw_lab_1/rig_plc/ns=2;s=Pump.Running".to_string();
    assert_eq!(validate(&model(vec![a], vec![], vec![])), Ok(()));
}
