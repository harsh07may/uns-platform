//! Model loading, validation and the two shipped fixtures.
//!
//! The database tests are `#[ignore]`d, because CI's Rust job has no stack and
//! a plain `cargo test` has to pass without one. Run them with
//! `cargo test -p modelling --test model -- --ignored --test-threads=1`, once
//! `make stack-up` has brought the database up. Single-threaded because they
//! share the `models` table: one drops the partial unique index to recreate a
//! database that predates the lifecycle, and another attaches a trigger that
//! refuses inserts, so in parallel they break each other rather than what they
//! are testing.

use std::path::{Path, PathBuf};

use modelling::model::{
    validate, AttrId, AttrKind, Attribute, Kpi, KpiId, KpiInput, KpiKind, Model, Rule, RuleId,
    RuleKind, ShiftCalendar, Transform, Value,
};
use modelling::schema::{ensure_schema, load_models, seed_from_json, Seeded};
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
        // The fixture's own revision and root, replaced with ones unique to
        // this run so parallel tests and repeat runs do not collide -- a root
        // especially, since only one revision of a root may be active.
        let revision = revision(&format!("roundtrip-{i}"));
        let mut expected = with_root(&load_fixture(name), &root(&format!("roundtrip-{i}")));
        expected.revision = revision.clone();
        let path = write_seed(&expected);
        cleanup(&client, &revision).await;

        let seeded = seed_from_json(&client, &path)
            .await
            .unwrap_or_else(|e| panic!("seed {name}: {e}"));
        assert_eq!(
            seeded.revision, revision,
            "seeding reports the revision it stored"
        );
        assert_eq!(
            seeded.outcome,
            Seeded::Active,
            "the first revision of a line is the one that runs"
        );

        let loaded = load_models(&client).await.expect("load the models");
        let mine = loaded
            .iter()
            .find(|m| m.revision == revision)
            .unwrap_or_else(|| panic!("the seeded revision must load back: {revision}"));
        assert_eq!(mine, &expected, "{name} loads back as the model seeded");

        // Seeding the same revision again writes nothing. Compose seeds on
        // every boot, and a revision whose meaning could change would make
        // every stored sample carrying it unattributable.
        let again = seed_from_json(&client, &path)
            .await
            .unwrap_or_else(|e| panic!("re-seed {name}: {e}"));
        assert_eq!(again.outcome, Seeded::AlreadyStored);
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

/// The lifecycle: a line has at most one active revision, and only that one
/// runs. A draft is stored, readable and not run.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_second_revision_of_a_line_is_seeded_as_a_draft_and_does_not_run() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let line = root("second-revision");
    let mut first = with_root(&load_fixture("rig.json"), &line);
    first.revision = revision("lifecycle-first");
    let mut second = first.clone();
    second.revision = revision("lifecycle-second");

    let first_path = write_seed(&first);
    let second_path = write_seed(&second);

    let a = seed_from_json(&client, &first_path)
        .await
        .expect("seed first");
    assert_eq!(a.outcome, Seeded::Active);
    let b = seed_from_json(&client, &second_path)
        .await
        .expect("seed second");
    assert_eq!(
        b.outcome,
        Seeded::Draft,
        "a line that already has an active revision takes a draft, not a second active"
    );

    let loaded = load_models(&client).await.expect("load");
    let on_this_line: Vec<&str> = loaded
        .iter()
        .filter(|m| m.root == line)
        .map(|m| m.revision.as_str())
        .collect();
    assert_eq!(
        on_this_line,
        vec![first.revision.as_str()],
        "the engine runs the active revision and nothing else"
    );

    // And the draft really is stored, not dropped: the control API reads it.
    let stored: i64 = client
        .query_one(
            "SELECT count(*) FROM models WHERE revision = $1 AND state = 'draft'",
            &[&second.revision],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(stored, 1, "the draft was not stored");

    // `activated_at` is when a revision took the line, so a draft has none.
    // The console shows it, and "activated" on something that never ran is a
    // lie no amount of UI can correct.
    for (revision, activated) in [(&first.revision, true), (&second.revision, false)] {
        let at: Option<std::time::SystemTime> = client
            .query_one(
                "SELECT activated_at FROM models WHERE revision = $1",
                &[revision],
            )
            .await
            .expect("read activated_at")
            .get(0);
        assert_eq!(
            at.is_some(),
            activated,
            "{revision}: activated_at is {}, but this revision {} active",
            if at.is_some() { "set" } else { "null" },
            if activated { "is" } else { "is not" }
        );
    }

    cleanup(&client, &first.revision).await;
    cleanup(&client, &second.revision).await;
}

/// The guarantee the partial unique index exists for. Two active revisions on
/// one root publish to the same topics, each with its own `seq`, and the
/// historian's dedup index drops whichever lands second -- silently, and not
/// reliably the same one.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn one_line_cannot_have_two_active_revisions() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let line = root("two-actives");
    let mut first = with_root(&load_fixture("rig.json"), &line);
    first.revision = revision("collide-first");
    let mut second = first.clone();
    second.revision = revision("collide-second");

    seed_from_json(&client, &write_seed(&first))
        .await
        .expect("seed first");
    seed_from_json(&client, &write_seed(&second))
        .await
        .expect("seed second");

    let err = client
        .execute(
            "UPDATE models SET state = 'active' WHERE revision = $1",
            &[&second.revision],
        )
        .await
        .expect_err("a second active revision of one line must not be writable");
    assert_eq!(
        err.code(),
        Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION),
        "refused for the wrong reason: {err}"
    );

    cleanup(&client, &first.revision).await;
    cleanup(&client, &second.revision).await;
}

/// Two engines booting at once, both seeding a different revision of the same
/// line: both find the line unclaimed, and the loser hits
/// `models_one_active_per_root`. A seed failure is fatal under compose's
/// `restart: unless-stopped`, so the loser has to retry and settle for a draft
/// rather than crash the engine that drew the short straw.
///
/// The race is forced rather than hoped for. An uncommitted active row is
/// invisible to the seeder's `SELECT` but owns the index entry, so the seeder
/// necessarily reads an unclaimed line and then blocks on its own `INSERT`.
/// The test waits for it to be blocked -- which is the proof the first pass
/// really did lose -- before committing the row it is blocked on.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_seed_that_loses_the_race_for_a_line_retries_as_a_draft() {
    let mut blocker = connect().await;
    let seeder = connect().await;
    let watcher = connect().await;
    ensure_schema(&blocker).await.expect("ensure_schema");

    let line = root("race");
    let winner = revision("race-winner");
    let mut loser = with_root(&load_fixture("rig.json"), &line);
    loser.revision = revision("race-loser");
    let path = write_seed(&loser);

    let tx = blocker.transaction().await.expect("begin");
    tx.execute(
        "INSERT INTO models (revision, root, state, activated_at)
         VALUES ($1, $2, 'active', now())",
        &[&winner, &line],
    )
    .await
    .expect("claim the line without committing");

    let seeding = tokio::spawn(async move {
        let seed = seed_from_json(&seeder, &path).await;
        (seeder, path, seed)
    });

    // Wait for the seeder to be blocked on the uncommitted row's index entry.
    let blocked = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut waiting = false;
    while !waiting && std::time::Instant::now() < blocked {
        // The pattern needs no trailing space to be unambiguous: no other
        // table's name begins with the word the models table is called, so it
        // cannot match an insert into one of the child tables.
        waiting = watcher
            .query_one(
                "SELECT count(*) > 0 FROM pg_stat_activity
                  WHERE datname = current_database()
                    AND wait_event_type = 'Lock'
                    AND query LIKE '%INSERT INTO models%'",
                &[],
            )
            .await
            .expect("read pg_stat_activity")
            .get(0);
        if !waiting {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    assert!(
        waiting,
        "the seeder never blocked on the claimed line, so this run never raced"
    );

    tx.commit().await.expect("commit the winning claim");

    let (seeder, path, seed) = seeding.await.expect("the seeding task");
    let seed =
        seed.unwrap_or_else(|e| panic!("the engine that lost the race must not fail to boot: {e}"));
    assert_eq!(
        seed.outcome,
        Seeded::Draft,
        "the loser must settle for a draft, not take the line back"
    );

    let active: String = seeder
        .query_one(
            "SELECT revision FROM models WHERE root = $1 AND state = 'active'",
            &[&line],
        )
        .await
        .expect("one active revision")
        .get(0);
    assert_eq!(active, winner, "the line changed hands under the winner");

    cleanup(&seeder, &winner).await;
    cleanup(&seeder, &loser.revision).await;
    let _ = std::fs::remove_file(&path);
}

/// Only a lost race for a line is retried. Every other failure is the seed
/// file's own problem and gets one attempt: retrying a model the database has
/// already refused on its merits just does the same work twice and reports the
/// second refusal instead of the first.
///
/// A trigger on `models` refuses the insert with a chosen SQLSTATE and counts
/// the attempts in a sequence, which `nextval` advances outside the
/// transaction the refusal rolls back.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_failure_that_is_not_a_lost_race_is_not_retried() {
    // `ACTIVE_RETRIES` is private; this is the bound it sets.
    const ATTEMPTS_WHEN_RETRIED: i64 = 2;

    let client = connect().await;
    let admin = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let mut m = with_root(&load_fixture("rig.json"), &root("not-a-race"));
    m.revision = revision("not-a-race");
    let path = write_seed(&m);

    let refuse_with = |code: &str| {
        format!(
            "CREATE OR REPLACE FUNCTION test_refuse_models_insert() RETURNS trigger
             LANGUAGE plpgsql AS $fn$
             BEGIN
               PERFORM nextval('test_seed_attempts');
               RAISE EXCEPTION 'refused by the test' USING ERRCODE = '{code}';
             END $fn$"
        )
    };

    admin
        .batch_execute(
            "CREATE SEQUENCE IF NOT EXISTS test_seed_attempts;
             ALTER SEQUENCE test_seed_attempts RESTART",
        )
        .await
        .expect("create the attempt counter");
    admin
        .batch_execute(&refuse_with("check_violation"))
        .await
        .expect("create the refusing trigger function");
    admin
        .batch_execute(
            "CREATE TRIGGER test_refuse_models_insert BEFORE INSERT ON models
             FOR EACH ROW EXECUTE FUNCTION test_refuse_models_insert()",
        )
        .await
        .expect("attach the trigger");

    let plain = seed_from_json(&client, &path).await;
    let plain_attempts = attempts(&admin).await;

    admin
        .batch_execute(&refuse_with("unique_violation"))
        .await
        .expect("refuse with a lost-race code instead");
    admin
        .batch_execute("ALTER SEQUENCE test_seed_attempts RESTART")
        .await
        .expect("reset the counter");

    let raced = seed_from_json(&client, &path).await;
    let raced_attempts = attempts(&admin).await;

    // Drop the trigger before asserting: a failed assertion panics, and every
    // later test writes to this table.
    let _ = admin
        .batch_execute(
            "DROP TRIGGER IF EXISTS test_refuse_models_insert ON models;
             DROP FUNCTION IF EXISTS test_refuse_models_insert();
             DROP SEQUENCE IF EXISTS test_seed_attempts",
        )
        .await;
    cleanup(&client, &m.revision).await;
    let _ = std::fs::remove_file(&path);

    let e = plain.expect_err("the trigger refused the insert");
    assert!(
        matches!(e, modelling::model::ModelError::Database(_)),
        "the refusal must reach the caller as itself, not as {e}"
    );
    assert_eq!(
        plain_attempts, 1,
        "a refusal that is not a lost race must be attempted once, not {plain_attempts} times"
    );
    raced.expect_err("the trigger refused this one too");
    assert_eq!(
        raced_attempts, ATTEMPTS_WHEN_RETRIED,
        "a lost race must be retried and then give up, not attempted {raced_attempts} times"
    );
}

/// How many inserts into `models` the refusing trigger has counted.
async fn attempts(client: &Client) -> i64 {
    let row = client
        .query_one("SELECT last_value, is_called FROM test_seed_attempts", &[])
        .await
        .expect("read the attempt counter");
    let called: bool = row.get("is_called");
    if called {
        row.get("last_value")
    } else {
        0
    }
}

/// The crash loop this design exists to prevent.
///
/// Compose runs the engine with `--seed-dir` on every boot and a seed failure
/// is fatal under `restart: unless-stopped`. So: activate your own revision of
/// a line, restart the engine to adopt it -- which *is* the activation
/// procedure -- and a seed that re-activated the fixture would violate the
/// index and the engine would never come back.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn seeding_a_fixture_again_does_not_fight_an_operators_activation() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let line = root("operator-wins");
    let mut fixture = with_root(&load_fixture("rig.json"), &line);
    fixture.revision = revision("fixture");
    let fixture_path = write_seed(&fixture);
    seed_from_json(&client, &fixture_path)
        .await
        .expect("seed the fixture");

    // The operator writes their own revision and activates it, which is one
    // transaction retiring the old and activating the new.
    let mut theirs = fixture.clone();
    theirs.revision = revision("operators");
    seed_from_json(&client, &write_seed(&theirs))
        .await
        .expect("store the operator's revision");
    client
        .batch_execute(&format!(
            "BEGIN;
             UPDATE models SET state = 'retired' WHERE revision = '{}';
             UPDATE models SET state = 'active', activated_at = now() WHERE revision = '{}';
             COMMIT;",
            fixture.revision, theirs.revision
        ))
        .await
        .expect("activate the operator's revision");

    // The restart. This must not fail, and must not take the line back.
    let again = seed_from_json(&client, &fixture_path)
        .await
        .expect("re-seeding the fixture after an activation must not fail");
    assert_eq!(again.outcome, Seeded::AlreadyStored);

    let active: String = client
        .query_one(
            "SELECT revision FROM models WHERE root = $1 AND state = 'active'",
            &[&line],
        )
        .await
        .expect("one active revision")
        .get(0);
    assert_eq!(
        active, theirs.revision,
        "the fixture took the line back from the operator"
    );

    cleanup(&client, &fixture.revision).await;
    cleanup(&client, &theirs.revision).await;
}

/// A database written before `state` existed can hold two models on one root:
/// the engine refused to run the second but stored it. `ensure_schema` has to
/// resolve that, or the index can never be created and the engine never boots.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn ensure_schema_resolves_a_line_that_was_already_doubly_active() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let line = root("already-double");
    let mut first = with_root(&load_fixture("rig.json"), &line);
    first.revision = format!("aaa-{}", stamp());
    let mut second = first.clone();
    second.revision = format!("zzz-{}", stamp());

    seed_from_json(&client, &write_seed(&first))
        .await
        .expect("seed first");
    seed_from_json(&client, &write_seed(&second))
        .await
        .expect("seed second");

    // The state a pre-lifecycle database is in: the index does not exist yet
    // and both rows are active.
    client
        .batch_execute("DROP INDEX IF EXISTS models_one_active_per_root")
        .await
        .expect("drop the index");
    client
        .execute(
            "UPDATE models SET state = 'active' WHERE revision = $1",
            &[&second.revision],
        )
        .await
        .expect("make the second one active too");

    ensure_schema(&client)
        .await
        .expect("boot against a database that predates the lifecycle");

    let active: Vec<String> = client
        .query(
            "SELECT revision FROM models WHERE root = $1 AND state = 'active'",
            &[&line],
        )
        .await
        .expect("read")
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        active,
        vec![first.revision.clone()],
        "the engine already ran the first revision by revision order; the \
         migration must record that, not pick the other one"
    );

    cleanup(&client, &first.revision).await;
    cleanup(&client, &second.revision).await;
}

/// `load_models` reads four tables in four statements, so a write landing
/// between two of them could hand back a torn model: one revision's
/// attributes with another revision's rules. That loads without complaint and
/// then never fires, because its rules reference attributes the evaluator does
/// not have.
///
/// The write that moves under a reader is activation -- retiring the revision
/// running on a line and activating another -- which is one transaction in the
/// control API and two `UPDATE`s here. Re-seeding is no longer that write,
/// because `seed_from_json` leaves a revision that is already stored alone, so
/// activation churn is the live hazard and the one the reader's
/// `REPEATABLE READ, READ ONLY` snapshot has to cover.
///
/// The two revisions differ in every attribute id, so a load that mixes them
/// is visible twice over: as two active revisions of one line, and as a rule
/// or KPI pointing at an attribute the same load did not read.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn load_models_does_not_tear_a_model_being_activated() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    const LOADS: usize = 400;

    let reader = connect().await;
    let mut writer = connect().await;
    ensure_schema(&reader).await.expect("ensure_schema");

    let line = root("torn");
    let mut first = with_root(&load_fixture("rig.json"), &line);
    first.revision = revision("torn-a");
    let mut second = with_attr_ids_shifted(&first, 100);
    second.revision = revision("torn-b");
    let seeds = [write_seed(&first), write_seed(&second)];

    let a = seed_from_json(&writer, &seeds[0])
        .await
        .unwrap_or_else(|e| panic!("seed the line's first revision: {e}"));
    let b = seed_from_json(&writer, &seeds[1])
        .await
        .unwrap_or_else(|e| panic!("seed the line's second revision: {e}"));
    assert_eq!(a.outcome, Seeded::Active, "the line's first revision runs");
    assert_eq!(
        b.outcome,
        Seeded::Draft,
        "the second waits for someone to activate it"
    );

    let revisions = [first.revision.clone(), second.revision.clone()];
    let stop = Arc::new(AtomicBool::new(false));
    let activating = {
        let stop = Arc::clone(&stop);
        let revisions = revisions.clone();
        tokio::spawn(async move {
            let mut n = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let going = &revisions[n % 2];
                let coming = &revisions[(n + 1) % 2];
                let tx = writer
                    .transaction()
                    .await
                    .map_err(|e| format!("activation {n}: begin: {e}"))?;
                // Retire before activating: the partial unique index is
                // checked statement by statement, not at commit, so the other
                // order collides with the revision still holding the line.
                tx.execute(
                    "UPDATE models SET state = 'retired' WHERE revision = $1",
                    &[going],
                )
                .await
                .map_err(|e| format!("activation {n}: retire {going}: {e}"))?;
                tx.execute(
                    "UPDATE models SET state = 'active', activated_at = now() \
                       WHERE revision = $1",
                    &[coming],
                )
                .await
                .map_err(|e| format!("activation {n}: activate {coming}: {e}"))?;
                tx.commit()
                    .await
                    .map_err(|e| format!("activation {n}: commit: {e}"))?;
                n += 1;
            }
            Ok::<usize, String>(n)
        })
    };

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut loads = 0usize;
    let mut torn = None;
    while loads < LOADS && std::time::Instant::now() < deadline && torn.is_none() {
        let models = load_models(&reader).await.expect("load the models");
        loads += 1;
        let mine: Vec<&Model> = models
            .iter()
            .filter(|m| revisions.contains(&m.revision))
            .collect();
        // Exactly one, always: a line has one active revision, and each
        // activation is one transaction.
        let [m] = mine.as_slice() else {
            torn = Some(format!(
                "load {loads} read {} active revisions of {line}, not one: {:?}",
                mine.len(),
                mine.iter().map(|m| &m.revision).collect::<Vec<_>>()
            ));
            break;
        };
        let read: Vec<u32> = m.attributes.iter().map(|a| a.id.0).collect();
        for r in &m.rules {
            if m.attribute(r.attr).is_none() {
                torn = Some(format!(
                    "load {loads}: revision {} has rule {} referencing attribute {}, \
                     but this load read attributes {read:?}",
                    m.revision, r.id.0, r.attr.0
                ));
                break;
            }
        }
        for k in &m.kpis {
            for input in &k.inputs {
                if let KpiInput::Attr { attr, .. } = input {
                    if m.attribute(*attr).is_none() {
                        torn = Some(format!(
                            "load {loads}: revision {} has kpi {} referencing attribute {}, \
                             but this load read attributes {read:?}",
                            m.revision, k.id.0, attr.0
                        ));
                    }
                }
            }
        }
    }

    stop.store(true, Ordering::Relaxed);
    let activations = activating.await.expect("the activating task");
    for r in &revisions {
        cleanup(&reader, r).await;
    }
    for path in &seeds {
        let _ = std::fs::remove_file(path);
    }

    let activations =
        activations.unwrap_or_else(|e| panic!("the activating side must keep succeeding: {e}"));
    assert!(torn.is_none(), "{}", torn.unwrap_or_default());
    // Both sides have to have run, or the test proved nothing.
    assert_eq!(loads, LOADS, "every load must have been attempted in time");
    assert!(
        activations > 1,
        "the line must have been reactivated under the reader, not {activations} times"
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

/// The same model on a line of its own.
///
/// `root` is the line's identity and only one revision of a line may be
/// active, so two tests seeding the same fixture concurrently would fight over
/// that slot and the loser would be stored as a draft it never asked for.
/// Every test that seeds gives itself a root nothing else uses.
fn with_root(m: &Model, root: &str) -> Model {
    let mut m = m.clone();
    let old = m.root.clone();
    let rewrite = |path: &mut String| {
        if let Some(rest) = path.strip_prefix(&old) {
            *path = format!("{root}{rest}");
        }
    };
    for a in &mut m.attributes {
        rewrite(&mut a.path);
    }
    for k in &mut m.kpis {
        rewrite(&mut k.path);
    }
    m.root = root.to_string();
    m
}

/// A root unique to one test and one run.
fn root(name: &str) -> String {
    format!("demo/test/{name}/{}", stamp())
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
