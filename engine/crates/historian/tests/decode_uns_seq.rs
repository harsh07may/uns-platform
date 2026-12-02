//! A UNS envelope's `seq` is what keeps a recomputation from colliding with the
//! original on the `(topic_id, time, seq)` dedup index.

use historian::decode::{decode, NO_SEQ};

const TS: &str = "2026-11-26T10:00:00Z";

fn uns(extra: &str) -> String {
    format!(
        r#"{{"value":42,"quality":"good","ts":"{TS}","source":"raw/gw1/plc1/temp","model":"rev1"{extra}}}"#
    )
}

#[test]
fn uns_envelope_seq_reaches_the_row() {
    let rows =
        decode("demo/lab/press1/temperature", uns(r#","seq":7"#).as_bytes()).expect("decode");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].seq, 7);
}

#[test]
fn uns_envelope_without_seq_still_decodes_with_no_seq() {
    let rows = decode("demo/lab/press1/temperature", uns("").as_bytes()).expect("decode");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].seq, NO_SEQ, "Plan 1 payloads carry no seq");
}
