//! Decode tests: what each kind of message becomes as rows.

use historian::decode::{classify, decode, TopicKind};

const TS: &str = "2026-11-26T10:00:00Z";
const GW_TS: &str = "2026-11-26T10:00:00.001Z";

fn raw(value: &str, type_: &str, quality: &str, seq: i64) -> String {
    format!(
        r#"{{"value":{value},"type":"{type_}","quality":"{quality}","ts":"{TS}","gw_ts":"{GW_TS}","seq":{seq}}}"#
    )
}

#[test]
fn classify_sorts_topics_by_namespace() {
    assert_eq!(classify("raw/gw1/plc1/ns%3D2%3Bs%3DTemp"), TopicKind::Raw);
    assert_eq!(classify("_meta/gw1/health"), TopicKind::MetaHealth);
    assert_eq!(classify("_meta/historian/metrics"), TopicKind::MetaMetrics);
    assert_eq!(classify("config/gw1/desired"), TopicKind::Ignore);
    assert_eq!(classify("config/gw1/reported"), TopicKind::Ignore);
    // Discovery is control traffic. This subscription is `#`, so if it were
    // not ignored it would be decoded as a UNS envelope and counted as a
    // malformed one -- a decode error per browse, on a message that is not
    // history.
    assert_eq!(classify("discover/gw1/request"), TopicKind::Ignore);
    assert_eq!(classify("discover/gw1/response"), TopicKind::Ignore);
    assert_eq!(classify("_alarm/notice"), TopicKind::Ignore);
    assert_eq!(classify("demo/lab/press1/temperature"), TopicKind::Uns);
}

#[test]
fn raw_bool_becomes_num() {
    let rows = decode(
        "raw/gw1/plc1/run",
        raw("true", "Boolean", "good", 7).as_bytes(),
    )
    .expect("decode");
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r.num, Some(1.0));
    assert_eq!(r.num_i64, None, "a boolean is not an exact integer value");
    assert_eq!(r.txt, None);
    assert_eq!(r.seq, 7, "a raw row keeps its sequence number");
    assert_eq!(r.quality, 0);
    assert_eq!(r.kind, "raw");
}

#[test]
fn raw_false_becomes_zero() {
    let rows = decode(
        "raw/gw1/plc1/run",
        raw("false", "Boolean", "good", 1).as_bytes(),
    )
    .expect("decode");
    assert_eq!(rows[0].num, Some(0.0));
}

#[test]
fn uns_string_becomes_txt() {
    let payload = format!(
        r#"{{"value":"Running","quality":"good","ts":"{TS}","source":"raw/gw1/plc1/state","model":"demo/lab/press1/state"}}"#
    );
    let rows = decode("demo/lab/press1/state", payload.as_bytes()).expect("decode");
    assert_eq!(rows.len(), 1);
    let r = &rows[0];
    assert_eq!(r.txt.as_deref(), Some("Running"));
    assert_eq!(r.num, None);
    assert_eq!(r.seq, -1, "only raw rows carry a sequence number");
    assert_eq!(r.kind, "uns");
}

#[test]
fn health_becomes_one_row_carrying_the_status() {
    let payload = format!(r#"{{"status":"online","ts":"{TS}","version":"0.1.0"}}"#);
    let rows = decode("_meta/gw1/health", payload.as_bytes()).expect("decode");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].txt.as_deref(), Some("online"));
    assert_eq!(rows[0].seq, -1);
    assert_eq!(rows[0].kind, "meta");
}

#[test]
fn metrics_expand_per_value() {
    let payload = format!(
        r#"{{"ts":"{TS}","values":{{"published_total":42,"buffer_depth":3,"flush_ms_p95":1.5}}}}"#
    );
    let rows = decode("_meta/gw1/metrics", payload.as_bytes()).expect("decode");
    assert_eq!(rows.len(), 3, "one row per metric");

    let mut topics: Vec<&str> = rows.iter().map(|r| r.topic.as_str()).collect();
    topics.sort();
    assert_eq!(
        topics,
        vec![
            "_meta/gw1/metrics/buffer_depth",
            "_meta/gw1/metrics/flush_ms_p95",
            "_meta/gw1/metrics/published_total",
        ]
    );
    for r in &rows {
        assert_eq!(r.kind, "meta");
        assert_eq!(r.seq, -1);
        assert!(r.num.is_some(), "{} has no numeric value", r.topic);
    }
}

#[test]
fn config_topics_produce_nothing() {
    let rows = decode("config/gw1/desired", br#"{"revision":1}"#).expect("decode");
    assert!(rows.is_empty(), "configuration is not history");
}

#[test]
fn malformed_json_is_decode_error() {
    assert!(decode("raw/gw1/plc1/x", b"{not json").is_err());
    assert!(decode("demo/lab/x", b"{\"value\":").is_err());
}

/// A zero-length retained publish is how MQTT clears a retained message, and
/// every subscriber receives it. Treating it as malformed counted thousands of
/// decode errors for something that is not data at all.
#[test]
fn an_empty_payload_is_not_an_error() {
    for topic in [
        "raw/gw1/plc1/x",
        "demo/lab/press1/state",
        "_meta/gw1/health",
        "_meta/gw1/metrics",
    ] {
        let rows = decode(topic, b"")
            .unwrap_or_else(|e| panic!("clearing {topic} should not be an error: {e}"));
        assert!(rows.is_empty(), "clearing {topic} should store nothing");
    }
}

/// The envelope contract is what the historian relies on. A payload that does
/// not match it is a decode error, not something to store and puzzle over
/// later.
#[test]
fn schema_invalid_raw_is_decode_error() {
    // quality "uncertain" is not in the enum.
    assert!(decode(
        "raw/gw1/plc1/x",
        raw("1", "Int32", "uncertain", 1).as_bytes()
    )
    .is_err());
    // seq must be at least 1.
    assert!(decode("raw/gw1/plc1/x", raw("1", "Int32", "good", 0).as_bytes()).is_err());
    // an unknown type.
    assert!(decode("raw/gw1/plc1/x", raw("1", "Int128", "good", 1).as_bytes()).is_err());
}

#[test]
fn quality_maps_to_its_code() {
    for (quality, code) in [("good", 0i16), ("stale", 1), ("bad", 2)] {
        let rows =
            decode("raw/gw1/plc1/x", raw("1", "Int32", quality, 1).as_bytes()).expect("decode");
        assert_eq!(rows[0].quality, code, "quality {quality}");
    }
}

#[test]
fn null_value_stores_neither_number_nor_text() {
    let rows =
        decode("raw/gw1/plc1/x", raw("null", "String", "bad", 1).as_bytes()).expect("decode");
    assert_eq!(rows[0].num, None);
    assert_eq!(rows[0].num_i64, None);
    assert_eq!(rows[0].txt, None);
    assert_eq!(rows[0].quality, 2);
}

// --- exactness -------------------------------------------------------------

/// 2^53+1 is the smallest positive integer a float64 cannot represent. The
/// gateway publishes it exactly; the historian has to store it exactly, which
/// is what samples.num_i64 is for. num is still populated, as the approximate
/// value every numeric query can use.
#[test]
fn int64_above_2p53_keeps_its_exact_value() {
    let rows = decode(
        "raw/gw1/plc1/count",
        raw("9007199254740993", "Int64", "good", 1).as_bytes(),
    )
    .expect("decode");

    assert_eq!(
        rows[0].num_i64,
        Some(9007199254740993),
        "the exact value belongs in num_i64"
    );
    assert!(
        rows[0].num.is_some(),
        "num stays populated so numeric queries work for every tag"
    );
    assert_eq!(rows[0].txt, None);
}

#[test]
fn every_integral_type_lands_in_num_i64() {
    for (type_, value, want) in [
        ("SByte", "-128", -128i64),
        ("Byte", "255", 255),
        ("Int16", "-32768", -32768),
        ("UInt16", "65535", 65535),
        ("Int32", "-2147483648", -2147483648),
        ("UInt32", "4294967295", 4294967295),
        ("Int64", "-9223372036854775808", i64::MIN),
        ("Int64", "9223372036854775807", i64::MAX),
        ("UInt64", "9223372036854775807", i64::MAX),
    ] {
        let rows =
            decode("raw/gw1/plc1/x", raw(value, type_, "good", 1).as_bytes()).expect("decode");
        assert_eq!(rows[0].num_i64, Some(want), "{type_} {value}");
        assert_eq!(rows[0].txt, None, "{type_} {value} should not need txt");
    }
}

/// A UInt64 above i64::MAX does not fit num_i64. It is stored as an exact
/// decimal string in txt rather than rounded away, which is the one corner
/// docs/decisions/0001-large-integer-tag-values.md records.
#[test]
fn uint64_above_i64_max_is_stored_exactly_as_text() {
    let rows = decode(
        "raw/gw1/plc1/serial",
        raw("18446744073709551615", "UInt64", "good", 1).as_bytes(),
    )
    .expect("decode");

    assert_eq!(rows[0].num_i64, None, "it does not fit a BIGINT");
    assert_eq!(
        rows[0].txt.as_deref(),
        Some("18446744073709551615"),
        "the exact digits must survive somewhere"
    );
    assert!(rows[0].num.is_some(), "num still carries the approximation");
}

/// A declared floating-point type must not be claimed as an exact integer,
/// even when its value happens to have no fractional part.
#[test]
fn a_double_is_not_treated_as_an_integer() {
    let rows = decode(
        "raw/gw1/plc1/temp",
        raw("3", "Double", "good", 1).as_bytes(),
    )
    .expect("decode");
    assert_eq!(rows[0].num, Some(3.0));
    assert_eq!(rows[0].num_i64, None);
}

/// The UNS envelope carries no declared type, so the JSON literal decides.
#[test]
fn uns_integral_literal_keeps_its_exact_value() {
    let payload = format!(
        r#"{{"value":9007199254740993,"quality":"good","ts":"{TS}","source":"raw/gw1/plc1/c","model":"demo/lab/press1/count"}}"#
    );
    let rows = decode("demo/lab/press1/count", payload.as_bytes()).expect("decode");

    assert_eq!(rows[0].num_i64, Some(9007199254740993));
    assert!(rows[0].num.is_some());
}

#[test]
fn uns_fractional_literal_is_only_a_number() {
    let payload = format!(
        r#"{{"value":21.5,"quality":"good","ts":"{TS}","source":"raw/gw1/plc1/t","model":"demo/lab/press1/temp"}}"#
    );
    let rows = decode("demo/lab/press1/temp", payload.as_bytes()).expect("decode");

    assert_eq!(rows[0].num, Some(21.5));
    assert_eq!(rows[0].num_i64, None);
}

#[test]
fn a_modelled_value_keeps_its_unit_and_nothing_else_has_one() {
    let with = r#"{"value":21.5,"quality":"good","ts":"2026-12-29T08:00:00Z","source":"raw/a/b/c","model":"r1","unit":"°C"}"#;
    let rows = decode("plant/press/temperature", with.as_bytes()).expect("decode");
    assert_eq!(rows[0].unit.as_deref(), Some("°C"));

    let without = with.replace(r#","unit":"°C""#, "");
    let rows = decode("plant/press/temperature", without.as_bytes()).expect("decode");
    assert_eq!(rows[0].unit, None);
}
