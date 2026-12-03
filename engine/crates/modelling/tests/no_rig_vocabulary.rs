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

const FORBIDDEN: [&str; 6] = [
    "magazine",
    "conveyor",
    "chute",
    "sorter",
    "aluminium",
    "handling arm",
];

const MIN_FILES: usize = 5;

/// Source file extensions worth reading. Generated and binary files are not
/// source, and the gateway's `go.sum` or a build output must not trip the scan.
const EXTENSIONS: [&str; 2] = ["rs", "go"];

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
    let roots = [here.join("src"), root.join("gateway")];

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
            let lower = line.to_lowercase();
            for word in FORBIDDEN {
                if lower.contains(word) {
                    hits.push(format!(
                        "{}:{}: {word:?}: {}",
                        path.display(),
                        i + 1,
                        line.trim()
                    ));
                }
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
    let line = "the Conveyor stops".to_lowercase();
    assert!(FORBIDDEN.iter().any(|w| line.contains(w)));
}
