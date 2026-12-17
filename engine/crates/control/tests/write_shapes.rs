//! What the write path says, as distinct from what it does.
//!
//! Every function here is pure, so these tests need no database and no
//! socket. That is the point of lifting them out of the handlers: the
//! decisions a console depends on -- which status a refusal is, which field
//! names it can read, whether a finding blocks an activation -- are exactly
//! the decisions that are invisible until something downstream is already
//! broken, and they are cheap to pin here.
//!
//! The handlers themselves are in `tests/write_http.rs`, against a real
//! database.

use std::collections::BTreeSet;
use std::path::Path;

use axum::http::StatusCode;
use serde_json::Value;

use control::write::{
    any_refusal, error_body, finding_json, kpi_restart_warning, outcome_for, status_for,
    subject_of, submitted,
};
use modelling::model::{Model, ModelError};
use modelling::reach::Finding;
use modelling::schema::{Action, Outcome};

fn fixture(name: &str) -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    Model::from_json(&text).unwrap_or_else(|e| panic!("parse {path:?}: {e}"))
}

/// One of every `Finding`, so a test can sweep the whole enum.
///
/// Written out rather than generated: a new variant must be added here by
/// hand, and the tests below then say whether its wire shape was thought
/// about. The compiler does not force that -- `finding_json` matches
/// exhaustively, so a new variant breaks the build there -- but "it compiles"
/// is not the same as "a console can read it".
fn one_of_each() -> Vec<Finding> {
    vec![
        Finding::GatewayNotConfigured {
            attr: 1,
            gateway: "gw1".into(),
        },
        Finding::GatewayIdMismatch {
            attr: 2,
            gateway: "gw1".into(),
            declared: "gw_other".into(),
        },
        Finding::SourceNotConfigured {
            attr: 3,
            gateway: "gw1".into(),
            source: "plc1".into(),
        },
        Finding::TagNotCollected {
            attr: 4,
            gateway: "gw1".into(),
            source: "plc1".into(),
            raw_topic: "raw/gw1/plc1/ns=2;s=Press.Running".into(),
        },
        Finding::ProtocolUnknown {
            attr: 5,
            gateway: "gw1".into(),
            source: "plc1".into(),
            protocol: "profinet".into(),
        },
        Finding::RootNotWritable {
            root: "elsewhere/site/area/line".into(),
            writable: vec!["demo".into()],
        },
        Finding::TopicCollision {
            path: "demo/site/area/line/press/state/running".into(),
            revision: "r1".into(),
            root: "demo/site/area".into(),
        },
    ]
}

// --- statuses --------------------------------------------------------------

/// A console shows an invalid model's problems under the fields they belong
/// to, and shows a conflict as a thing that already exists. It can only do
/// either if the status says which happened.
///
/// `ModelError::Database` is absent because `tokio_postgres::Error` has no
/// public constructor; `tests/write_http.rs` reaches that arm with a real
/// database, and the three other internal failures stand in for it here.
#[test]
fn each_refusal_carries_the_status_that_tells_a_console_what_to_do() {
    let cases: Vec<(ModelError, StatusCode)> = vec![
        (
            ModelError::Invalid {
                revision: "r1".into(),
                problems: vec!["attribute 1: path is not under the root".into()],
            },
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            ModelError::NoSuchRevision {
                revision: "r1".into(),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            ModelError::RevisionExists {
                revision: "r1".into(),
                state: "active".into(),
            },
            StatusCode::CONFLICT,
        ),
        (
            ModelError::WrongState {
                revision: "r1".into(),
                state: "active".into(),
                wanted: "draft",
                action: "deleted",
            },
            StatusCode::CONFLICT,
        ),
        (
            ModelError::LostTheActiveSlot {
                root: "demo/site/area/line".into(),
            },
            StatusCode::CONFLICT,
        ),
        (
            ModelError::Json(serde_json::from_str::<u32>("not a number").unwrap_err()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            ModelError::Io {
                path: "/models/r1.json".into(),
                source: std::io::Error::other("disk"),
            },
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            ModelError::Corrupt {
                revision: "r1".into(),
                detail: "kind 'quaternion' is not a kind".into(),
            },
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    for (error, want) in cases {
        assert_eq!(
            status_for(&error),
            want,
            "{error:?} was not reported as {want}"
        );
    }
}

/// 422 and 400 are not interchangeable. 400 means the body could not be read,
/// and a console that gets one has nothing to show; 422 means it was read and
/// is wrong, which is the case where every problem has a field to sit under.
#[test]
fn an_unreadable_body_and_an_invalid_model_are_not_the_same_answer() {
    assert_eq!(
        status_for(&ModelError::Invalid {
            revision: "r1".into(),
            problems: vec!["root must not be empty".into()],
        }),
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    assert_ne!(
        status_for(&ModelError::Invalid {
            revision: "r1".into(),
            problems: vec!["root must not be empty".into()],
        }),
        StatusCode::BAD_REQUEST,
    );
}

// --- bodies ----------------------------------------------------------------

/// Each problem is its own array element, because a console lists them.
///
/// The error's own `Display` joins them with newlines, which is right for a
/// log and useless to a caller: a problem that itself contains a newline
/// cannot be split back out. This test holds one, so that the array stays an
/// array.
#[test]
fn an_invalid_model_lists_each_problem_separately() {
    let problems = vec![
        "attribute 1: path demo/x is not under the root demo/site".to_string(),
        "kpi 2: window\nspans two shifts".to_string(),
    ];
    let body = error_body(&ModelError::Invalid {
        revision: "r1".into(),
        problems: problems.clone(),
    });
    assert_eq!(body["revision"], "r1");
    assert_eq!(
        body["problems"],
        serde_json::to_value(&problems).unwrap(),
        "the problems were not carried through as a list"
    );
    assert_eq!(
        body["problems"].as_array().map(Vec::len),
        Some(2),
        "two problems did not arrive as two elements"
    );
}

/// A conflict says which revision and what state it is in, because "already
/// stored" is only actionable if the caller learns whether the thing it
/// collided with is a draft it may delete or a model that is running.
#[test]
fn a_conflict_names_the_revision_and_the_state_it_found() {
    let body = error_body(&ModelError::RevisionExists {
        revision: "2026-12-10.1".into(),
        state: "active".into(),
    });
    assert_eq!(body["revision"], "2026-12-10.1");
    assert_eq!(body["state"], "active");

    let body = error_body(&ModelError::WrongState {
        revision: "2026-12-10.1".into(),
        state: "active".into(),
        wanted: "draft",
        action: "deleted",
    });
    assert_eq!(body["revision"], "2026-12-10.1");
    assert_eq!(body["state"], "active");
    assert_eq!(body["wanted"], "draft");

    // A lost race is about the line, not the revision: the caller's revision
    // is fine and someone else's is now running.
    let body = error_body(&ModelError::LostTheActiveSlot {
        root: "demo/site/area/line".into(),
    });
    assert_eq!(body["root"], "demo/site/area/line");
}

/// A failure inside this service is not the caller's to read.
///
/// `Corrupt` and `Io` messages quote stored values and filesystem paths, and a
/// `Database` message quotes tables and columns. None of that goes over the
/// wire: the log has it, and the caller is told only that something failed.
#[test]
fn an_internal_failure_tells_the_caller_nothing_about_the_internals() {
    let revealing = [
        ModelError::Corrupt {
            revision: "r1".into(),
            detail: "column model_attributes.transform_spec held 'nonsense'".into(),
        },
        ModelError::Io {
            path: "/var/secrets/seed.json".into(),
            source: std::io::Error::other("permission denied"),
        },
        ModelError::Json(serde_json::from_str::<u32>("not a number").unwrap_err()),
    ];
    for error in revealing {
        let body = error_body(&error);
        assert_eq!(
            body,
            serde_json::json!({ "error": "the database did not answer" }),
            "{error:?} leaked something into the response body"
        );
        let text = body.to_string();
        for secret in [
            "model_attributes",
            "transform_spec",
            "/var/secrets",
            "permission denied",
        ] {
            assert!(
                !text.contains(secret),
                "{secret:?} reached the caller in {text}"
            );
        }
    }
}

// --- findings --------------------------------------------------------------

/// `kind` is the stable part of a finding: a console groups and filters on it,
/// so these slugs are a contract and renaming one silently breaks a UI that
/// has already shipped. Spelled out here so the rename has to come through
/// this test.
#[test]
fn every_finding_kind_is_distinct_and_spelled_the_way_it_shipped() {
    let kinds: Vec<String> = one_of_each()
        .iter()
        .map(|f| finding_json(f)["kind"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        vec![
            "gateway_not_configured",
            "gateway_id_mismatch",
            "source_not_configured",
            "tag_not_collected",
            "protocol_unknown",
            "root_not_writable",
            "topic_collision",
        ]
    );
    let distinct: BTreeSet<&String> = kinds.iter().collect();
    assert_eq!(distinct.len(), kinds.len(), "two findings share one kind");
}

/// A warning a person cannot act on is noise. Each finding has to name the
/// thing it is about -- the attribute, the gateway, the topic -- in a field,
/// not only inside the sentence.
#[test]
fn each_finding_points_at_what_a_person_would_have_to_change() {
    for finding in one_of_each() {
        let body = finding_json(&finding);
        let addressed =
            body.get("attr").is_some() || body.get("root").is_some() || body.get("path").is_some();
        assert!(
            addressed,
            "{finding:?} names nothing to go and look at: {body}"
        );

        let message = body["message"].as_str().unwrap_or("");
        assert!(
            message.len() > 20,
            "{finding:?} has no usable message: {message:?}"
        );
        // Every field but the message and the two meta fields is something the
        // message should be about, so the sentence and the fields cannot drift
        // into describing different things.
        for (key, value) in body.as_object().unwrap() {
            if matches!(key.as_str(), "kind" | "refuses" | "message" | "attr") {
                continue;
            }
            if let Some(s) = value.as_str() {
                assert!(
                    message.contains(s),
                    "{finding:?}: {key} is {s:?}, which its own message never mentions"
                );
            }
        }
    }
}

/// Only a topic collision stops an activation, and the wire has to say so per
/// finding -- a console decides whether to offer the activate button from
/// this field, not from a hardcoded list of kinds it would have to keep in
/// step with ours.
#[test]
fn only_a_collision_refuses_and_the_wire_agrees_with_the_engine() {
    let mut refusing = 0;
    for finding in one_of_each() {
        let body = finding_json(&finding);
        assert_eq!(
            body["refuses"],
            Value::Bool(finding.refuses()),
            "{finding:?}: the wire disagrees with Finding::refuses"
        );
        if finding.refuses() {
            refusing += 1;
            assert_eq!(body["kind"], "topic_collision");
        }
    }
    assert_eq!(refusing, 1, "exactly one finding kind should refuse");
}

#[test]
fn a_list_refuses_only_when_something_in_it_refuses() {
    let all = one_of_each();
    assert!(!any_refusal(&[]), "an empty list refused");
    let warnings: Vec<Finding> = all.iter().filter(|f| !f.refuses()).cloned().collect();
    assert!(
        !any_refusal(&warnings),
        "{} warnings with no collision refused",
        warnings.len()
    );
    assert!(
        any_refusal(&all),
        "a list containing a collision did not refuse"
    );
    let only_collision: Vec<Finding> = all.iter().filter(|f| f.refuses()).cloned().collect();
    assert!(any_refusal(&only_collision));
}

// --- the KPI warning -------------------------------------------------------

/// Activating a revision that carries KPIs restarts their current window,
/// because `engine_checkpoints` is keyed on the revision string. The warning
/// has to name the topics, or an operator cannot tell which figure on a screen
/// is about to step.
#[test]
fn activating_a_model_with_kpis_warns_and_names_their_topics() {
    let model = fixture("models-kpi/water-treatment.json");
    assert!(
        !model.kpis.is_empty(),
        "the fixture this test is built on has no kpis any more"
    );
    let warning = kpi_restart_warning(&model).expect("a model with kpis warns");

    assert_eq!(warning["kind"], "kpi_window_restarts");
    assert_eq!(
        warning["refuses"],
        Value::Bool(false),
        "the warning must not block the activation"
    );
    let named: Vec<&str> = warning["paths"]
        .as_array()
        .expect("paths is a list")
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    for kpi in &model.kpis {
        assert!(
            named.contains(&kpi.path.as_str()),
            "{} is a kpi of this model and the warning does not name it",
            kpi.path
        );
    }
    assert_eq!(named.len(), model.kpis.len());
}

/// The shipped fixtures configure no KPIs, and most models never will. A
/// warning on every activation would train an operator to ignore the field
/// that matters on the one activation that does.
#[test]
fn a_model_without_kpis_is_activated_without_a_word_about_windows() {
    let model = fixture("models/rig.json");
    assert!(
        model.kpis.is_empty(),
        "the shipped rig fixture grew a kpi; CLAUDE.md says it should not have"
    );
    assert!(
        kpi_restart_warning(&model).is_none(),
        "a model with no kpis warned about kpi windows"
    );
}

/// The trail's own question: was this the caller's fault or ours?
///
/// Read off the status so the two cannot disagree. The query an operator runs
/// -- what is this token being refused? -- is useless if our database failures
/// are filed under the same word, and the query that matters to us -- what are
/// we failing to do? -- is useless if a console's typos are in it.
#[test]
fn a_refusal_is_the_callers_fault_and_a_failure_is_ours() {
    let callers: Vec<ModelError> = vec![
        ModelError::Invalid {
            revision: "r1".into(),
            problems: vec!["attribute 1: path is not under the root".into()],
        },
        ModelError::NoSuchRevision {
            revision: "r1".into(),
        },
        ModelError::RevisionExists {
            revision: "r1".into(),
            state: "active".into(),
        },
        ModelError::WrongState {
            revision: "r1".into(),
            state: "active".into(),
            wanted: "draft",
            action: "deleted",
        },
        ModelError::LostTheActiveSlot {
            root: "demo/site/area/line".into(),
        },
    ];
    for e in callers {
        assert_eq!(
            outcome_for(&e),
            Outcome::Refused,
            "{e:?} was filed as our failure"
        );
        assert!(
            !status_for(&e).is_server_error(),
            "{e:?} answers 5xx but is filed as the caller's fault"
        );
    }

    let ours: Vec<ModelError> = vec![
        ModelError::Json(serde_json::from_str::<u32>("not a number").unwrap_err()),
        ModelError::Io {
            path: "/models/r1.json".into(),
            source: std::io::Error::other("disk"),
        },
        ModelError::Corrupt {
            revision: "r1".into(),
            detail: "kind 'quaternion' is not a kind".into(),
        },
    ];
    for e in ours {
        assert_eq!(
            outcome_for(&e),
            Outcome::Failed,
            "{e:?} was filed as the caller's fault"
        );
        assert!(
            status_for(&e).is_server_error(),
            "{e:?} does not answer 5xx"
        );
    }
}

/// The stored strings are a wire contract: a query for everything that
/// activated a revision reads them, so renaming one rewrites history. Pinned
/// here for the same reason the finding kinds are.
#[test]
fn the_trails_vocabulary_is_fixed() {
    let actions = [
        (Action::CreateDraft, "create_draft"),
        (Action::Activate, "activate"),
        (Action::DeleteDraft, "delete_draft"),
        (Action::PublishConfig, "publish_config"),
    ];
    for (action, slug) in actions {
        assert_eq!(action.as_str(), slug, "{action:?} was renamed");
    }

    let outcomes = [
        (Outcome::Accepted, "accepted"),
        (Outcome::Refused, "refused"),
        (Outcome::Failed, "failed"),
    ];
    for (outcome, slug) in outcomes {
        assert_eq!(outcome.as_str(), slug, "{outcome:?} was renamed");
    }

    // The column's CHECK holds these three and nothing else; a fourth outcome
    // needs a migration, and finding that out from a failed INSERT in
    // production is finding it out too late.
    let mut slugs: Vec<&str> = outcomes.iter().map(|(_, s)| *s).collect();
    slugs.sort_unstable();
    assert_eq!(slugs, ["accepted", "failed", "refused"]);
}

/// A body too broken to name a revision still gets a row. Dropping it because
/// the subject is unknown would hide exactly the attempts worth seeing, and a
/// row with an empty subject is one nobody can query for.
#[test]
fn an_attempt_that_names_no_revision_is_still_attributable() {
    let named = serde_json::json!({ "revision": "r1", "root": "demo/a/b/c" });
    assert_eq!(subject_of(Some(&named)), "r1");

    for anonymous in [
        serde_json::json!({ "root": "demo/a/b/c" }),
        serde_json::json!({ "revision": 7 }),
        serde_json::json!([]),
        serde_json::Value::Null,
    ] {
        let subject = subject_of(Some(&anonymous));
        assert!(
            !subject.is_empty(),
            "{anonymous} produced a row nobody can query for"
        );
        assert_eq!(subject, "(no revision)");
    }
    assert_eq!(subject_of(None), "(no revision)");
}

/// What goes in the `jsonb` column. A body that is JSON is kept whether or not
/// it is a model -- that is the attempt -- and one that is not is dropped
/// rather than stored as a string.
#[test]
fn only_a_json_body_is_kept_as_the_submitted_document() {
    use axum::body::Bytes;

    let doc = serde_json::json!({ "revision": "r1", "anything": [1, 2, 3] });
    assert_eq!(
        submitted(&Bytes::from(doc.to_string())),
        Some(doc),
        "a JSON body that is not a model was dropped"
    );

    for not_json in ["", "revision: r1", "{", "\u{feff}{}"] {
        assert_eq!(
            submitted(&Bytes::from(not_json)),
            None,
            "{not_json:?} was kept as a document"
        );
    }
}
