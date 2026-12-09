//! The Rust encoder is held to the Go one, vector by vector.
//!
//! `testdata/topic-vectors.json` is generated from `gateway/topic` by
//! `make gen` and committed; CI's contracts job regenerates it and fails on
//! drift, and `gateway/topic`'s own test holds the file to the Go encoder. So
//! a disagreement between the two languages fails here, and a stale file fails
//! there, which between them is the whole of the contract.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use topic::{decode_node_id, encode_node_id, raw_topic, DecodeError};

#[derive(Debug, Deserialize)]
struct EncodeCase {
    why: String,
    node_id: String,
    encoded: String,
}

#[derive(Debug, Deserialize)]
struct TopicCase {
    gateway: String,
    source: String,
    node_id: String,
    topic: String,
}

#[derive(Debug, Deserialize)]
struct Vectors {
    encode: Vec<EncodeCase>,
    topics: Vec<TopicCase>,
}

fn vectors_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/topic-vectors.json")
}

fn vectors() -> Vectors {
    let path = vectors_path();
    let json =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&json).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

#[test]
fn every_vector_encodes_the_way_the_gateway_does() {
    let v = vectors();
    // The sweep is 128 bytes twice over, so a file that lost its body -- or a
    // path that resolved to something else -- is a failure rather than a
    // vacuous pass.
    assert!(
        v.encode.len() >= 256,
        "{} holds only {} encode vectors; the ASCII sweep alone is 256",
        vectors_path().display(),
        v.encode.len()
    );

    let mut wrong = Vec::new();
    for c in &v.encode {
        let got = encode_node_id(&c.node_id);
        if got != c.encoded {
            wrong.push(format!(
                "{}: encode_node_id({:?}) = {:?}, the gateway says {:?}",
                c.why, c.node_id, got, c.encoded
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} vectors disagree with the gateway:\n{}",
        wrong.len(),
        v.encode.len(),
        wrong.join("\n")
    );
}

#[test]
fn every_vector_decodes_back_to_its_node_id() {
    for c in &vectors().encode {
        assert_eq!(
            decode_node_id(&c.encoded).as_deref(),
            Ok(c.node_id.as_str()),
            "{}: decoding {:?}",
            c.why,
            c.encoded
        );
    }
}

#[test]
fn every_vector_builds_the_topic_the_gateway_publishes_to() {
    let v = vectors();
    assert!(!v.topics.is_empty(), "no topic vectors");
    for c in &v.topics {
        assert_eq!(
            raw_topic(&c.gateway, &c.source, &c.node_id),
            c.topic,
            "raw_topic({:?}, {:?}, {:?})",
            c.gateway,
            c.source,
            c.node_id
        );
    }
}

/// The property the vectors cannot state: every distinct node id gets a
/// distinct topic level. Two that collided would make one tag's samples land
/// under the other's name, and the historian would reverse the topic to the
/// wrong tag.
#[test]
fn encoding_is_injective_over_the_vectors() {
    let v = vectors();
    let mut seen = std::collections::HashMap::new();
    for c in &v.encode {
        if let Some(other) = seen.insert(encode_node_id(&c.node_id), c.node_id.clone()) {
            assert_eq!(
                other, c.node_id,
                "{:?} and {:?} encode to the same topic level",
                other, c.node_id
            );
        }
    }
}

#[test]
fn a_truncated_escape_is_refused_rather_than_read_as_text() {
    for level in ["%", "%2", "ns=2;s=A%", "ns=2;s=A%4"] {
        let e = decode_node_id(level).expect_err("a truncated escape must not decode");
        assert!(matches!(e, DecodeError::Truncated { .. }), "{level:?}: {e}");
    }
}

#[test]
fn a_bad_hex_digit_is_refused_and_named() {
    let e = decode_node_id("ns=2;s=A%2GB").expect_err("G is not a hex digit");
    assert_eq!(
        e,
        DecodeError::BadDigit {
            // The escape's offset, not the digit's, the same as Go reports.
            offset: 8,
            level: "ns=2;s=A%2GB".to_string(),
            digit: 'G',
        },
        "the offset and the digit are what makes the error actionable"
    );
}

/// Lowercase escapes are accepted on the way in even though the encoder only
/// writes uppercase, because something other than this gateway may have
/// published the topic.
#[test]
fn lowercase_escapes_decode() {
    assert_eq!(decode_node_id("ns=2;s=A%2fB").as_deref(), Ok("ns=2;s=A/B"));
}

/// Go's `DecodeNodeID` hands back a string that may hold arbitrary bytes;
/// Rust's cannot, so this is the one place the two deliberately differ. It is
/// unreachable from anything `encode_node_id` produced -- only an escape can
/// introduce a byte the input did not have.
#[test]
fn a_level_that_decodes_to_non_utf8_is_refused_rather_than_mangled() {
    let e = decode_node_id("ns=2;s=%FF").expect_err("0xFF alone is not UTF-8");
    assert!(matches!(e, DecodeError::NotUtf8 { .. }), "{e}");
}

/// Non-ASCII survives the round trip whole. Iterating `char`s rather than
/// bytes would pass every ASCII vector and break here.
#[test]
fn a_multibyte_rune_is_left_alone() {
    for id in [
        "ns=2;s=Temperatur_Au\u{df}en",
        "ns=4;s=\u{6e29}\u{5ea6}",
        "ns=2;s=Tag\u{1f69c}",
    ] {
        assert_eq!(encode_node_id(id), id, "{id:?} has no byte that escapes");
        assert_eq!(decode_node_id(id).as_deref(), Ok(id));
    }
}
