//! The draft/active/retired lifecycle, as the control API drives it.
//!
//! These are the operations behind `POST /v1/lines/revisions`,
//! `POST /v1/lines/revisions/{revision}/activate`, `DELETE /v1/lines/revisions/{revision}`,
//! `GET /v1/lines` and `GET /v1/lines/revisions/{revision}`. They live in `modelling`
//! rather than in the API so that "the API accepted it" and "the engine will
//! run it" are answered by one piece of code.
//!
//! Database-gated like the rest: run with
//! `cargo test -p modelling --test lifecycle -- --ignored --test-threads=1`.

use std::path::{Path, PathBuf};

use modelling::model::{Model, ModelError};
use modelling::schema::{
    activate, delete_draft, ensure_schema, lines, load_model, load_models, store_draft, Audit, Line,
};
use tokio_postgres::{Client, NoTls};

const DATABASE_URL: &str = "postgres://uns:uns@localhost:5432/uns";

async fn connect() -> Client {
    let (client, connection) = tokio_postgres::connect(DATABASE_URL, NoTls)
        .await
        .unwrap_or_else(|e| panic!("connect to {DATABASE_URL} (run `make stack-up`): {e}"));
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("connection: {e}");
        }
    });
    client
}

fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_nanos()
}

fn fixture(name: &str) -> Model {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/models")
        .join(name);
    let json =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    Model::from_json(&json).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// The fixture, moved onto a line and a revision nothing else uses.
///
/// `root` is the line's identity and only one revision of a line may be
/// active, so two tests sharing a root would fight over that slot.
fn on_its_own_line(root: &str) -> Model {
    let mut m = fixture("rig.json");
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
    m.revision = format!("{root}-r1");
    m
}

fn line(name: &str) -> String {
    format!("demo/test/{name}/{}", stamp())
}

async fn cleanup(client: &Client, root: &str) {
    let _ = client
        .execute("DELETE FROM models WHERE root = $1", &[&root])
        .await;
}

async fn state_of(client: &Client, revision: &str) -> Option<String> {
    client
        .query_opt("SELECT state FROM models WHERE revision = $1", &[&revision])
        .await
        .expect("read the state")
        .map(|r| r.get(0))
}

fn line_of<'a>(lines: &'a [Line], root: &str) -> &'a Line {
    lines
        .iter()
        .find(|l| l.root == root)
        .unwrap_or_else(|| panic!("{root} is not among the lines"))
}

/// A draft is stored, readable, and not run. That is the whole point of the
/// state: a person can write a model, look at it, and decide later.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_draft_is_stored_and_readable_and_does_not_run() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("draft");
    let model = on_its_own_line(&root);
    store_draft(&client, &model, Some(&Audit::by("someone@example.com")))
        .await
        .expect("store the draft");

    assert_eq!(
        state_of(&client, &model.revision).await.as_deref(),
        Some("draft")
    );

    // Readable, and equal to what was written: the round trip through four
    // tables is the same one `load_models` makes.
    let back = load_model(&client, &model.revision)
        .await
        .expect("load")
        .expect("the draft is stored");
    assert_eq!(back, model, "the draft did not round-trip");

    // And not run.
    let running = load_models(&client).await.expect("load the active models");
    assert!(
        !running.iter().any(|m| m.revision == model.revision),
        "a draft must not be among the models the engine runs"
    );

    let lines = lines(&client).await.expect("lines");
    let mine = line_of(&lines, &root);
    assert!(
        mine.active().is_none(),
        "a line of drafts has no active revision"
    );
    assert_eq!(
        mine.revisions
            .iter()
            .map(|r| r.revision.as_str())
            .collect::<Vec<_>>(),
        vec![model.revision.as_str()]
    );
    assert_eq!(
        mine.revisions[0].created_by.as_deref(),
        Some("someone@example.com"),
        "the author is recorded"
    );
    assert!(
        mine.revisions[0].activated_at.is_none(),
        "a draft has never been activated"
    );

    cleanup(&client, &root).await;
}

/// An invalid model is refused before anything is written, with every problem
/// listed. The API does not get to decide this: `store_draft` validates, so a
/// caller that forgot to cannot write a model the engine would reject at boot.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn an_invalid_model_is_refused_and_nothing_is_written() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("invalid");
    let mut model = on_its_own_line(&root);
    // Two problems, not one, so the error has to carry both: a rule naming an
    // attribute that does not exist, and an attribute outside the root.
    let missing = 9999;
    model.rules[0].attr = modelling::model::AttrId(missing);
    model.attributes[0].path = "somewhere/else/state/value".to_string();

    let e = store_draft(&client, &model, None)
        .await
        .expect_err("an invalid model must not be stored");
    let ModelError::Invalid { problems, .. } = &e else {
        panic!("refused for the wrong reason: {e}");
    };
    assert!(
        problems.len() >= 2,
        "a model with two problems must report both, not {problems:?}"
    );

    assert_eq!(
        state_of(&client, &model.revision).await,
        None,
        "nothing may be written for a model that was refused"
    );
    cleanup(&client, &root).await;
}

/// A revision's meaning must not change: every stored sample carries the
/// revision that produced it, so rewriting one makes all of them
/// unattributable. Refused in every state, including retired.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_revision_that_already_exists_is_refused_in_every_state() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("exists");
    let model = on_its_own_line(&root);
    store_draft(&client, &model, None).await.expect("store");

    for expected in ["draft", "active", "retired"] {
        if expected != "draft" {
            client
                .execute(
                    "UPDATE models SET state = $2 WHERE revision = $1",
                    &[&model.revision, &expected],
                )
                .await
                .expect("move it to the state under test");
        }
        let mut changed = model.clone();
        changed.attributes.truncate(1);
        changed.rules.clear();
        changed.kpis.clear();
        let e = store_draft(&client, &changed, None)
            .await
            .expect_err("a stored revision must not be rewritten");
        match &e {
            ModelError::RevisionExists { state, .. } => assert_eq!(state, expected),
            other => panic!("refused for the wrong reason: {other}"),
        }
    }

    // And the stored model is untouched.
    let back = load_model(&client, &model.revision)
        .await
        .expect("load")
        .expect("stored");
    assert_eq!(
        back, model,
        "a refused write still changed the stored model"
    );

    cleanup(&client, &root).await;
}

/// Activation retires the revision the line was running, in one transaction,
/// and the engine runs the new one.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn activating_a_draft_retires_the_revision_the_line_was_running() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("activate");
    let first = on_its_own_line(&root);
    let mut second = first.clone();
    second.revision = format!("{root}-r2");

    store_draft(&client, &first, None).await.expect("store r1");
    store_draft(&client, &second, None).await.expect("store r2");

    let one = activate(&client, &first.revision, Some(&Audit::by("alice")))
        .await
        .expect("activate r1");
    assert_eq!(one.root, root);
    assert_eq!(one.retired, None, "the line was running nothing");
    assert!(!one.already_active);

    let two = activate(&client, &second.revision, Some(&Audit::by("bob")))
        .await
        .expect("activate r2");
    assert_eq!(
        two.retired.as_deref(),
        Some(first.revision.as_str()),
        "activation must say what it stopped"
    );

    assert_eq!(
        state_of(&client, &first.revision).await.as_deref(),
        Some("retired")
    );
    assert_eq!(
        state_of(&client, &second.revision).await.as_deref(),
        Some("active")
    );

    let running = load_models(&client).await.expect("load");
    let on_this_line: Vec<&str> = running
        .iter()
        .filter(|m| m.root == root)
        .map(|m| m.revision.as_str())
        .collect();
    assert_eq!(
        on_this_line,
        vec![second.revision.as_str()],
        "the engine runs the revision that was activated, and only it"
    );

    cleanup(&client, &root).await;
}

/// Activation is a `POST` and may be retried. Asking for the state the line is
/// already in succeeds and says so, rather than failing on the index or
/// retiring the revision it was asked to activate.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn activating_the_revision_already_running_changes_nothing() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("retry");
    let model = on_its_own_line(&root);
    store_draft(&client, &model, None).await.expect("store");
    activate(&client, &model.revision, None)
        .await
        .expect("activate");

    let again = activate(&client, &model.revision, None)
        .await
        .expect("activating twice must not fail");
    assert!(again.already_active, "the second call changed something");
    assert_eq!(again.retired, None);
    assert_eq!(
        state_of(&client, &model.revision).await.as_deref(),
        Some("active")
    );

    cleanup(&client, &root).await;
}

/// A rollback: the revision that was running is activated again. Its model has
/// not changed, so there is nothing to refuse.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_retired_revision_can_be_activated_again() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("rollback");
    let first = on_its_own_line(&root);
    let mut second = first.clone();
    second.revision = format!("{root}-r2");
    store_draft(&client, &first, None).await.expect("store r1");
    store_draft(&client, &second, None).await.expect("store r2");
    activate(&client, &first.revision, None)
        .await
        .expect("activate r1");
    activate(&client, &second.revision, None)
        .await
        .expect("activate r2");

    let back = activate(&client, &first.revision, None)
        .await
        .expect("a retired revision is a rollback target, not an error");
    assert_eq!(back.retired.as_deref(), Some(second.revision.as_str()));
    assert_eq!(
        state_of(&client, &first.revision).await.as_deref(),
        Some("active")
    );

    cleanup(&client, &root).await;
}

#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn activating_a_revision_that_is_not_stored_says_so() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let e = activate(&client, "no-such-revision-ever", None)
        .await
        .expect_err("nothing to activate");
    assert!(
        matches!(e, ModelError::NoSuchRevision { .. }),
        "refused for the wrong reason: {e}"
    );
}

/// A draft can be thrown away; a revision that has run cannot. Every sample
/// stored while it ran carries its revision string, and deleting the row would
/// leave those rows naming a model nothing can describe.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn only_a_draft_can_be_deleted() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("delete");
    let model = on_its_own_line(&root);
    store_draft(&client, &model, None).await.expect("store");

    for state in ["active", "retired"] {
        client
            .execute(
                "UPDATE models SET state = $2 WHERE revision = $1",
                &[&model.revision, &state],
            )
            .await
            .expect("move it to the state under test");
        let e = delete_draft(&client, &model.revision, None)
            .await
            .expect_err("a revision that has run must be kept");
        match &e {
            ModelError::WrongState {
                state: got, action, ..
            } => {
                assert_eq!(got, state);
                assert_eq!(*action, "deleted");
            }
            other => panic!("refused for the wrong reason: {other}"),
        }
        assert!(
            state_of(&client, &model.revision).await.is_some(),
            "a refused delete still removed the row"
        );
    }

    client
        .execute(
            "UPDATE models SET state = 'draft' WHERE revision = $1",
            &[&model.revision],
        )
        .await
        .expect("back to a draft");
    delete_draft(&client, &model.revision, None)
        .await
        .expect("a draft can be deleted");
    assert_eq!(state_of(&client, &model.revision).await, None);

    // And the children went with it, rather than being left orphaned.
    let orphans: i64 = client
        .query_one(
            "SELECT count(*) FROM model_attributes WHERE model_revision = $1",
            &[&model.revision],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(orphans, 0, "the attributes outlived the model");

    cleanup(&client, &root).await;
}

#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn deleting_a_revision_that_is_not_stored_says_so() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let e = delete_draft(&client, "no-such-revision-ever", None)
        .await
        .expect_err("nothing to delete");
    assert!(
        matches!(e, ModelError::NoSuchRevision { .. }),
        "refused for the wrong reason: {e}"
    );
}

/// `GET /v1/lines` groups by the thing a person thinks in -- the line -- and
/// not by revision, so one entry carries the running revision and every draft
/// beside it.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn lines_group_every_revision_under_its_line() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("grouped");
    let r1 = on_its_own_line(&root);
    let mut r2 = r1.clone();
    r2.revision = format!("{root}-r2");
    let mut r3 = r1.clone();
    r3.revision = format!("{root}-r3");

    store_draft(&client, &r1, None).await.expect("store r1");
    store_draft(&client, &r2, None).await.expect("store r2");
    store_draft(&client, &r3, None).await.expect("store r3");
    activate(&client, &r1.revision, None)
        .await
        .expect("activate r1");
    activate(&client, &r2.revision, None)
        .await
        .expect("activate r2");

    let lines = lines(&client).await.expect("lines");
    let mine = line_of(&lines, &root);
    assert_eq!(
        mine.active().map(|r| r.revision.as_str()),
        Some(r2.revision.as_str()),
        "the line's active revision"
    );
    let states: Vec<(&str, &str)> = mine
        .revisions
        .iter()
        .map(|r| (r.revision.as_str(), r.state.as_str()))
        .collect();
    assert_eq!(
        states,
        vec![
            (r3.revision.as_str(), "draft"),
            (r2.revision.as_str(), "active"),
            (r1.revision.as_str(), "retired"),
        ],
        "every revision of the line, newest-looking first"
    );
    assert!(
        mine.active().and_then(|r| r.activated_at).is_some(),
        "the active revision records when it took the line"
    );

    // One entry per line, not one per revision.
    assert_eq!(
        lines.iter().filter(|l| l.root == root).count(),
        1,
        "the line appears more than once"
    );

    cleanup(&client, &root).await;
}

#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_revision_that_is_not_stored_loads_as_nothing() {
    let client = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");
    assert_eq!(
        load_model(&client, "no-such-revision-ever")
            .await
            .expect("load"),
        None
    );
}

/// Two activations of one line, racing. The loser gets
/// `models_one_active_per_root`, and the API reports a conflict rather than
/// retrying: the loser cannot know whether the winner is what the operator
/// meant, and quietly retrying would make the last write win a race nobody
/// asked to run.
///
/// Forced rather than hoped for. The winner's transaction is held open, so the
/// loser necessarily blocks on the row it is retiring; by the time that lock is
/// released the revision it meant to retire is already retired, so its own
/// retire matches nothing and its activate hits the index.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn the_loser_of_an_activation_race_is_told_it_lost() {
    let mut winner = connect().await;
    let loser = connect().await;
    let watcher = connect().await;
    ensure_schema(&winner).await.expect("ensure_schema");

    let root = line("race");
    let running = on_its_own_line(&root);
    let mut theirs = running.clone();
    theirs.revision = format!("{root}-theirs");
    let mut mine = running.clone();
    mine.revision = format!("{root}-mine");

    for m in [&running, &theirs, &mine] {
        store_draft(&winner, m, None).await.expect("store");
    }
    activate(&winner, &running.revision, None)
        .await
        .expect("the line starts out running one revision");

    let tx = winner.transaction().await.expect("begin");
    tx.execute(
        "UPDATE models SET state = 'retired' WHERE root = $1 AND state = 'active'",
        &[&root],
    )
    .await
    .expect("retire the running revision");
    tx.execute(
        "UPDATE models SET state = 'active', activated_at = now() WHERE revision = $1",
        &[&theirs.revision],
    )
    .await
    .expect("take the line, without committing");

    let racing = {
        let revision = mine.revision.clone();
        tokio::spawn(async move { (activate(&loser, &revision, None).await, loser) })
    };

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut blocked = false;
    while !blocked && std::time::Instant::now() < deadline {
        blocked = watcher
            .query_one(
                "SELECT count(*) > 0 FROM pg_stat_activity
                  WHERE datname = current_database()
                    AND wait_event_type = 'Lock'
                    AND query LIKE '%UPDATE models%'",
                &[],
            )
            .await
            .expect("read pg_stat_activity")
            .get(0);
        if !blocked {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    assert!(
        blocked,
        "the second activation never blocked, so this run never raced"
    );

    tx.commit().await.expect("the winner commits");
    let (result, loser) = racing.await.expect("the racing task");

    let e = result.expect_err("the loser must not also take the line");
    assert!(
        matches!(e, ModelError::LostTheActiveSlot { .. }),
        "refused for the wrong reason: {e}"
    );
    assert_eq!(
        state_of(&loser, &mine.revision).await.as_deref(),
        Some("draft"),
        "a lost race must leave the loser's revision exactly as it was"
    );
    assert_eq!(
        state_of(&loser, &theirs.revision).await.as_deref(),
        Some("active"),
        "the winner holds the line"
    );

    cleanup(&winner, &root).await;
}

/// A write that fails partway through leaves nothing behind.
///
/// Every operation here runs in one transaction for this reason: a model is
/// four tables, and a half-written revision would load as a model with
/// attributes and no rules -- which looks like a working model and never
/// fires. Worse, the `models` row alone would make its revision unwritable
/// for ever, because a revision that exists is refused in every state. So a
/// failed `POST /v1/lines/revisions` would permanently burn the revision string it was
/// retried with.
///
/// The failure is injected with a trigger, because every constraint the
/// database has that `validate` does not already enforce is one `validate`
/// does enforce -- there is no valid model that fails halfway on its own.
#[tokio::test]
#[ignore = "needs the compose database: make stack-up"]
async fn a_write_that_fails_halfway_leaves_nothing_behind() {
    let client = connect().await;
    let admin = connect().await;
    ensure_schema(&client).await.expect("ensure_schema");

    let root = line("halfway");
    let model = on_its_own_line(&root);
    assert!(
        !model.rules.is_empty() && !model.attributes.is_empty(),
        "the fixture must write attributes before rules for this to prove anything"
    );

    admin
        .batch_execute(
            "CREATE OR REPLACE FUNCTION test_refuse_rule_insert() RETURNS trigger
             LANGUAGE plpgsql AS $fn$
             BEGIN
               RAISE EXCEPTION 'refused by the test' USING ERRCODE = 'check_violation';
             END $fn$;
             CREATE TRIGGER test_refuse_rule_insert BEFORE INSERT ON model_rules
             FOR EACH ROW EXECUTE FUNCTION test_refuse_rule_insert()",
        )
        .await
        .expect("attach a trigger that fails the write after the attributes");

    let result = store_draft(&client, &model, None).await;
    let state = state_of(&client, &model.revision).await;
    let attributes: i64 = client
        .query_one(
            "SELECT count(*) FROM model_attributes WHERE model_revision = $1",
            &[&model.revision],
        )
        .await
        .expect("count")
        .get(0);

    // Drop the trigger before asserting: a failed assertion panics, and every
    // later test writes to this table.
    let _ = admin
        .batch_execute(
            "DROP TRIGGER IF EXISTS test_refuse_rule_insert ON model_rules;
             DROP FUNCTION IF EXISTS test_refuse_rule_insert()",
        )
        .await;
    cleanup(&client, &root).await;

    result.expect_err("the trigger refused the rules");
    assert_eq!(
        state, None,
        "the models row survived a failed write, so its revision can never be written again"
    );
    assert_eq!(attributes, 0, "the attributes survived a failed write");
}
