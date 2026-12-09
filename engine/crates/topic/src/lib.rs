//! The raw topics a gateway publishes to, read and written from Rust.
//!
//! This is the Rust half of a contract whose other half is Go's
//! `gateway/topic`. The gateway publishes the topics, so its encoder defines
//! the encoding and this one is held to it: `tests/parity.rs` checks every
//! vector in `testdata/topic-vectors.json`, which is generated from the Go
//! implementation by `make gen` and guarded by CI's drift check.
//!
//! It exists because the control API has to compute a model attribute's
//! `raw_topic` from the `(gateway, source, node_id)` a person picked in the UI,
//! and the router matches `raw_topic` byte for byte. An attribute whose topic
//! is escaped differently from the gateway's receives nothing, for ever,
//! silently -- and neither shipped fixture contains a character that escapes,
//! so a naive join would pass every test in the repo and fail on the first S7
//! node id.

use thiserror::Error;

/// Where a sample from one node is published.
pub fn raw_topic(gateway: &str, source: &str, node_id: &str) -> String {
    format!("raw/{gateway}/{source}/{}", encode_node_id(node_id))
}

/// Makes a node id safe to use as a single MQTT topic level.
///
/// S7 string addressing produces node ids like `ns=3;s="DB_Main"."Station/1"`,
/// which carry characters that either add topic levels (`/`) or are MQTT
/// wildcards (`+`, `#`). Those are percent-encoded, along with `%` itself so
/// the encoding is reversible, and with the control bytes below `0x20` and
/// `DEL`.
///
/// Everything else, non-ASCII included, is left alone: MQTT topics are UTF-8
/// and a readable topic is worth more than a fully escaped one.
pub fn encode_node_id(node_id: &str) -> String {
    // By byte, because that is what the Go implementation does. UTF-8
    // guarantees that no byte of a multi-byte rune is ASCII, so iterating
    // `chars()` would reach the same answer -- but only because of that
    // guarantee, and the escaped set is ASCII today. Byte for byte is the
    // formulation that stays right without appealing to either.
    let mut out = Vec::with_capacity(node_id.len());
    for b in node_id.bytes() {
        if must_escape(b) {
            out.push(b'%');
            out.push(hex(b >> 4));
            out.push(hex(b & 0x0F));
        } else {
            out.push(b);
        }
    }
    // Bytes, not `char`s, all the way: `out.push(b as char)` on a String would
    // turn each byte of a rune into its own code point and re-encode it as
    // two, so `Au\u{df}en` would come out as mojibake. Unescaped bytes are
    // copied in order and an escape is three ASCII bytes, so what comes out is
    // always valid UTF-8.
    String::from_utf8(out).expect("escapes are ASCII and other bytes are copied in order")
}

fn must_escape(b: u8) -> bool {
    // MQTT 5 forbids only U+0000 in a topic name, so escaping the rest of the
    // C0 range and DEL is a readability choice rather than a conformance one:
    // a node id carrying one should show up as %7F in a topic a human reads,
    // not as an invisible byte.
    matches!(b, b'%' | b'/' | b'+' | b'#') || b < 0x20 || b == 0x7F
}

fn hex(nibble: u8) -> u8 {
    b"0123456789ABCDEF"[nibble as usize]
}

/// Why a topic level could not be read back as a node id.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("truncated escape at offset {offset} in {level:?}")]
    Truncated { offset: usize, level: String },
    #[error("bad escape at offset {offset} in {level:?}: {digit:?} is not a hex digit")]
    BadDigit {
        offset: usize,
        level: String,
        digit: char,
    },
    /// Go's `DecodeNodeID` returns a string that may hold arbitrary bytes;
    /// Rust's cannot. Only an escape can produce a byte that was not already
    /// in the input, so this is reachable only from a level that no
    /// [`encode_node_id`] produced.
    #[error("{level:?} decodes to bytes that are not UTF-8")]
    NotUtf8 { level: String },
}

/// Reverses [`encode_node_id`].
pub fn decode_node_id(level: &str) -> Result<String, DecodeError> {
    let bytes = level.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        if i + 2 >= bytes.len() {
            return Err(DecodeError::Truncated {
                offset: i,
                level: level.to_string(),
            });
        }
        let hi = unhex(bytes[i + 1]).ok_or_else(|| DecodeError::BadDigit {
            offset: i,
            level: level.to_string(),
            digit: char::from(bytes[i + 1]),
        })?;
        let lo = unhex(bytes[i + 2]).ok_or_else(|| DecodeError::BadDigit {
            offset: i,
            level: level.to_string(),
            digit: char::from(bytes[i + 2]),
        })?;
        out.push(hi << 4 | lo);
        i += 3;
    }
    String::from_utf8(out).map_err(|_| DecodeError::NotUtf8 {
        level: level.to_string(),
    })
}

fn unhex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Does an MQTT topic filter match a topic name, by MQTT 5 §4.7?
///
/// Needed to judge whether a model attribute fed by MQTT ingest can ever
/// receive anything. An ingest source names a `topic_filter`, not a tag list:
/// its raw topics are only known once a message arrives, so the reachability
/// check cannot compare sets the way it can for OPC UA and Modbus. What it can
/// say for certain is that a topic the filter does not match will never be
/// published at all.
///
/// `+` matches exactly one level. `#` matches the remaining levels and must be
/// the last level of the filter; it also matches the parent, so `a/#` matches
/// `a`. A filter beginning with a wildcard does not match a topic beginning
/// with `$`, which is how brokers keep `$SYS` out of a subscription to `#`.
pub fn filter_matches(filter: &str, topic: &str) -> bool {
    let mut f = filter.split('/');
    let mut t = topic.split('/');

    let mut first = true;
    loop {
        match (f.next(), t.next()) {
            (Some("#"), Some(level)) => {
                // Rejected at the first level only: `$SYS/#` is a legitimate
                // subscription, `#` is not a way to receive it.
                return !(first && level.starts_with('$')) && f.next().is_none();
            }
            (Some("#"), None) => {
                // `a/#` matches `a`: the parent is included in the filter.
                return f.next().is_none();
            }
            (Some("+"), Some(level)) => {
                if first && level.starts_with('$') {
                    return false;
                }
            }
            (Some(want), Some(level)) if want == level => {}
            (None, None) => return true,
            _ => return false,
        }
        first = false;
    }
}
