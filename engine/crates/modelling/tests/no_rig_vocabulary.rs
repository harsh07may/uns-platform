//! The anti-goal, enforced mechanically: no source file of the engine, and none
//! of the gateway, may name the rig.
//!
//! The engine's behaviour must come from configuration. A word from the first
//! customer's plant appearing in code is the early sign that the engine has
//! grown a shape of its own, which the second seeded model exists to catch
//! end to end; this catches it at the cheapest possible moment.
//!
//! The scan has a floor. A walk that looks in the wrong directory finds nothing
//! and "passes", so the test fails if it read fewer than [`MIN_FILES`] files.
//! `testdata/models/rig.json` legitimately says "magazine": it is a fixture,
//! not source, and lives outside both directories walked here.

use std::fs;
use std::path::{Path, PathBuf};

/// A word from the rig's vocabulary, paired with lines of the kind source would
/// hold if that word leaked. The examples are written the way code writes these
/// names — `HandlingArm`, the fixture's `handling_arm`, the spaced form in
/// prose — and never by pasting the term back in, so
/// [`every_forbidden_term_matches_a_realistic_leak`] fails for a term that no
/// realistic leak can reach.
///
/// `"handling arm"` was such a term. It stood alone for the arm, and the scan
/// matches by substring: `HandlingArm` lowercases to `handlingarm` and the rig
/// writes `handling_arm/state/mode`, neither of which contains a space. A
/// sixth of this list did nothing for every leak that could actually happen.
/// The bare word `handling` is deliberately absent: it would trip on "error
/// handling" and on "handling a message", which would make the scan useless.
const FORBIDDEN: [(&str, &[&str]); 8] = [
    ("magazine", &["    let magazine_level = reading.value;"]),
    (
        "conveyor",
        &["    // The Conveyor stops when the gate closes."],
    ),
    ("chute", &["    const CHUTE_COUNT: usize = 3;"]),
    (
        "sorter",
        &["\tsorterRate := float64(n) / elapsed.Seconds()"],
    ),
    ("aluminium", &["    Grade::Aluminium => 2.70,"]),
    (
        "handling_arm",
        &["    \"handling_arm/state/mode\" => Signal::Mode,"],
    ),
    (
        "handlingarm",
        &[
            "    struct HandlingArm {",
            "    let handlingArm = node(\"ns=2;s=HandlingArm.ModeCode\");",
        ],
    ),
    (
        "handling arm",
        &["    // The handling arm parks between cycles."],
    ),
];

const MIN_FILES: usize = 5;

/// Source file extensions worth reading. Generated and binary files are not
/// source, and the gateway's `go.sum` or a build output must not trip the scan.
const EXTENSIONS: [&str; 2] = ["rs", "go"];

/// The matcher itself, shared by the scan and by its self-checks below so that
/// a change to how matching works is a change to what they verify.
fn forbidden_words_in(line: &str) -> Vec<&'static str> {
    let lower = line.to_lowercase();
    FORBIDDEN
        .iter()
        .filter(|(word, _)| lower.contains(word))
        .map(|(word, _)| *word)
        .collect()
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            // A build directory is not source.
            if path
                .file_name()
                .is_some_and(|n| n == "build" || n == "target")
            {
                continue;
            }
            walk(&path, files);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e))
        {
            files.push(path);
        }
    }
}

#[test]
fn no_source_file_mentions_the_rig() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    // engine/crates/modelling -> the repository root.
    let root = here.join("..").join("..").join("..");
    // Every engine crate that is product code, plus the gateway. The read
    // API was added after this scan was written and was not covered by it:
    // a new crate is exactly where the rig's vocabulary leaks in, because
    // whoever writes it has the demo line in front of them.
    let roots = [
        here.join("src"),
        here.join("..").join("control").join("src"),
        here.join("..").join("historian").join("src"),
        here.join("..").join("topic").join("src"),
        root.join("gateway"),
    ];

    let mut files = Vec::new();
    for r in &roots {
        walk(r, &mut files);
    }

    let mut hits = Vec::new();
    for path in &files {
        // This file names the words it forbids. It is under tests/, which
        // neither walk reads.
        let text =
            fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        for (i, line) in text.lines().enumerate() {
            for word in forbidden_words_in(line) {
                hits.push(format!(
                    "{}:{}: {word:?}: {}",
                    path.display(),
                    i + 1,
                    line.trim()
                ));
            }
        }
    }

    assert!(
        files.len() >= MIN_FILES,
        "scanned only {} files under {:?}; a scan that looks in the wrong place \
         passes by finding nothing",
        files.len(),
        roots
    );
    assert!(
        hits.is_empty(),
        "the rig's vocabulary is in source, so the engine has grown a shape of its own:\n{}",
        hits.join("\n")
    );
}

#[test]
fn the_scan_finds_a_word_it_is_looking_for() {
    // Self-check: the matcher is not vacuous. Without it a typo in FORBIDDEN or
    // a broken lowercasing would let the real test pass on every input.
    assert_eq!(forbidden_words_in("the Conveyor stops"), ["conveyor"]);
}

#[test]
fn every_forbidden_term_matches_a_realistic_leak() {
    // The self-check above exercises one entry, so it cannot tell that another
    // is unreachable — and `"handling arm"` was, because code writes
    // `HandlingArm` or `handling_arm` and the scan matches by substring. Here
    // every entry must be tripped by a line spelled the way code spells it.
    // Without this, a term can sit in the list looking like protection while
    // matching nothing a leak would ever produce.
    for (word, leaks) in FORBIDDEN {
        assert!(
            !leaks.is_empty(),
            "{word:?} has no example leak, so nothing shows it can ever match"
        );
        for leak in leaks {
            assert!(
                forbidden_words_in(leak).contains(&word),
                "{word:?} does not match {leak:?}, a line code would plausibly \
                 write: the entry is dead and protects nothing"
            );
        }
    }
}
