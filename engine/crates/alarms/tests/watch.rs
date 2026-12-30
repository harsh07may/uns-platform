//! When there is an alarm, and who is told.

use std::fmt::Write;

use alarms::rule::{CodeTable, Kind, Reads, Rule, Severity};
use alarms::watch::{Change, Device, Reading, Stored, Watch};
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::{json, Value};

const TAG: &str = "plant-1/hall/line/oven/state/temperature";

/// Seconds into the day the tests are on.
fn at(s: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 29, 10, 0, 0).unwrap() + Duration::seconds(s)
}

fn rule(kind: Kind) -> Rule {
    Rule {
        id: 1,
        kind,
        tag: Some(TAG.into()),
        connection_id: None,
        limit_value: Some(80.0),
        deadband: 0.0,
        delay_s: 0,
        bit: None,
        code_table_id: None,
        severity: Severity::Warning,
        message: None,
        enabled: true,
        version: 1,
    }
}

fn table(reads: Reads) -> CodeTable {
    let entries = json!([
        {"code": 0, "text": "Door open", "severity": "critical"},
        {"code": 1, "text": "Running", "severity": "none"},
        {"code": 417, "text": "Belt torn"},
        {"code": 53, "text": "Fan"}, {"code": 63, "text": "Emergency stop"},
    ]);
    CodeTable {
        id: 7,
        name: "Oven".into(),
        reads,
        entries: serde_json::from_value(entries).unwrap(),
        version: 1,
    }
}

fn with_codes(reads: Reads) -> (Rule, Vec<CodeTable>) {
    let mut r = rule(Kind::Codes);
    r.code_table_id = Some(7);
    (r, vec![table(reads)])
}

fn reading(value: Value, ts: i64) -> Reading {
    Reading {
        value,
        good: true,
        unit: None,
        ts: at(ts),
        seq: ts,
        read_at: Some(at(ts)),
    }
}

fn watching(rules: Vec<Rule>, codes: Vec<CodeTable>) -> Watch {
    let mut w = Watch::new(Stored::default());
    w.connected(at(-60));
    w.configure(rules, codes, vec![], at(-60));
    w
}

fn with_a_device(rules: Vec<Rule>) -> Watch {
    let mut w = Watch::new(Stored::default());
    w.connected(at(-60));
    w.configure(rules, vec![], vec![device()], at(-60));
    w
}

fn device() -> Device {
    Device {
        id: 3,
        runtime: "edge".into(),
        key: "press".into(),
        name: "Press".into(),
        enabled: true,
    }
}

/// What changed, in a line: `+` began, `!` announced, `-` ended, each with its
/// code and the second of its own time.
fn said(changes: &[Change]) -> String {
    let mut out = String::new();
    let s = |t: &DateTime<Utc>| (*t - at(0)).num_seconds();
    for c in changes {
        let _ = match c {
            Change::Began(key, a) => {
                let late = if a.late { " late" } else { "" };
                write!(out, "+{key}@{}{late} ", s(&a.began_at))
            }
            Change::Announce(key) => write!(out, "!{key} "),
            Change::Ended { key, at, why } => {
                let why = why.as_ref().map(|w| format!(" ({w})")).unwrap_or_default();
                write!(out, "-{key}@{}{why} ", s(at))
            }
            _ => Ok(()),
        };
    }
    out.trim_end().replace("rule/1/", "")
}

/// Values as they come, one after another and each at once.
fn live(w: &mut Watch, values: &[(i64, Value)]) -> String {
    let mut out = Vec::new();
    for (ts, v) in values {
        out.extend(w.value(TAG, reading(v.clone(), *ts), at(*ts)));
    }
    said(&out)
}

#[test]
fn each_kind_of_rule_says_when_it_is_wrong() {
    let mut band = rule(Kind::Above);
    band.deadband = 5.0;
    let mut bit = rule(Kind::Bit);
    bit.bit = Some(53);
    let n = |v: &[f64]| v.iter().map(|v| json!(v)).collect::<Vec<_>>();
    let i = |v: &[i64]| v.iter().map(|v| json!(v)).collect::<Vec<_>>();
    let b = |v: &[bool]| v.iter().map(|v| json!(v)).collect::<Vec<_>>();
    let one = "+0@1 !0 -0@3";
    let number = with_codes(Reads::Number);
    let bits = with_codes(Reads::Bits);
    for (r, codes, values, want) in [
        (rule(Kind::Above), vec![], n(&[80.0, 80.1, 81.0, 80.0]), one),
        // Around the limit and not yet back by the deadband.
        (band, vec![], n(&[79.0, 80.5, 76.0, 74.0]), one),
        (rule(Kind::Below), vec![], n(&[80.0, 79.0, 78.0, 80.0]), one),
        (rule(Kind::On), vec![], b(&[false, true, true, false]), one),
        (rule(Kind::Off), vec![], i(&[1, 0, 0, 1]), one),
        // One above what a double holds, next to one that is not the bit.
        (bit, vec![], i(&[1, (1 << 53) + 1, 1 << 53, 1 << 52]), one),
        // A line can change under a rule.
        (
            rule(Kind::Above),
            vec![],
            vec![json!("hot"), json!(true)],
            "",
        ),
        (
            number.0,
            number.1,
            i(&[0, 417, 500, 0]),
            "+417@1 !417 -417@2 +500@2 !500 -500@3",
        ),
        (
            bits.0,
            bits.1,
            i(&[2, 1 | 2 | (1 << 53), i64::MIN + 4, 0]),
            "+0@1 !0 +53@1 !53 -0@2 -53@2 +2@2 !2 +63@2 !63 -2@3 -63@3",
        ),
    ] {
        let kind = r.kind;
        let values: Vec<(i64, Value)> = (0..).zip(values).collect();
        let mut w = watching(vec![r], codes);
        assert_eq!(live(&mut w, &values), want, "{kind:?}");
    }
}

#[test]
fn an_alarm_says_what_it_is() {
    let (r, codes) = with_codes(Reads::Number);
    let mut w = watching(vec![r], codes);
    let mut told = Vec::new();
    for (ts, code) in [(1, 417), (2, 500)] {
        for c in w.value(TAG, reading(json!(code), ts), at(ts)) {
            if let Change::Began(_, a) = c {
                told.push(a.message);
            }
        }
    }
    let not_known = "oven temperature: code 500, not in the table";
    assert_eq!(told, ["oven temperature: Belt torn", not_known]);
}

#[test]
fn a_delay_is_how_long_it_has_to_be_wrong() {
    let mut r = rule(Kind::Above);
    r.delay_s = 10;
    let hot = |w: &mut Watch, ts: i64| w.value(TAG, reading(json!(90.0), ts), at(ts));
    let cold = |w: &mut Watch, ts: i64| w.value(TAG, reading(json!(20.0), ts), at(ts));

    let mut w = watching(vec![r.clone()], vec![]);
    hot(&mut w, 0);
    assert_eq!(said(&cold(&mut w, 9)), "", "a pulse");
    assert_eq!(said(&w.tick(at(30))), "", "and the wait is over with it");

    // The value does not change again, so nothing more arrives.
    hot(&mut w, 40);
    assert_eq!(said(&w.tick(at(49))), "");
    assert_eq!(said(&w.tick(at(50))), "+0@40 !0");
    assert_eq!(said(&cold(&mut w, 60)), "-0@60");

    // Nobody knows what it is while it is stale.
    hot(&mut w, 100);
    let mut stale = reading(json!(90.0), 100);
    (stale.good, stale.seq) = (false, 101);
    w.value(TAG, stale, at(105));
    assert_eq!(said(&w.tick(at(300))), "");
    // Back, and cold: it was seen to be hot for five seconds and no longer.
    assert_eq!(said(&cold(&mut w, 400)), "");
}

#[test]
fn stale_neither_begins_nor_ends_an_alarm() {
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    assert_eq!(live(&mut w, &[(1, json!(90.0))]), "+0@1 !0");
    for (ts, value) in [(2, json!(90.0)), (3, Value::Null)] {
        let mut r = reading(value, ts);
        r.good = false;
        assert_eq!(said(&w.value(TAG, r, at(ts))), "");
    }
    assert_eq!(said(&w.tick(at(600))), "");
    assert_eq!(live(&mut w, &[(700, json!(20.0))]), "-0@700");
}

#[test]
fn a_device_clock_two_hours_behind_makes_nothing_late() {
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    let mut r = reading(json!(90.0), -7200);
    r.read_at = Some(at(0));
    assert_eq!(said(&w.value(TAG, r, at(1))), "+0@-7200 !0");
}

#[test]
fn what_arrives_late_is_history_and_only_what_is_still_on_is_announced() {
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    let mut out = Vec::new();
    // An hour later: one that is over, and one that is not.
    let now = 3600;
    for (ts, v) in [(0, 90.0), (10, 20.0), (20, 95.0)] {
        out.extend(w.value(TAG, reading(json!(v), ts), at(now)));
    }
    assert_eq!(said(&out), "+0@0 late -0@10 +0@20 late");
    assert_eq!(said(&w.tick(at(now + 29))), "", "more may be on its way");
    assert_eq!(said(&w.tick(at(now + 30))), "!0");
    assert_eq!(said(&w.tick(at(now + 60))), "", "once");

    // The next live value says it sooner.
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    w.value(TAG, reading(json!(95.0), 0), at(now));
    let live = w.value(TAG, reading(json!(96.0), now), at(now));
    assert_eq!(said(&live), "!0");
}

#[test]
fn a_rule_that_changes_takes_its_alarm_with_it() {
    let start = || {
        let mut w = watching(vec![rule(Kind::Above)], vec![]);
        assert_eq!(live(&mut w, &[(1, json!(90.0))]), "+0@1 !0");
        w
    };
    let change = |change: &dyn Fn(&mut Rule)| {
        let mut r = rule(Kind::Above);
        r.version = 2;
        change(&mut r);
        said(&start().configure(vec![r], vec![], vec![], at(9)))
    };
    let changed = "-0@9 (the rule was changed)";
    let again = format!("{changed} +0@9 !0");
    // Still wrong. Whoever is told of critical ones only has not heard of it.
    assert_eq!(change(&|r| r.severity = Severity::Critical), again);
    assert_eq!(change(&|r| r.limit_value = Some(85.0)), again);
    assert_eq!(change(&|r| r.deadband = 1.0), "", "it says the same");
    assert_eq!(change(&|r| r.limit_value = Some(95.0)), changed);
    assert_eq!(change(&|r| r.tag = Some("plant-1/x".into())), changed);
    assert_eq!(
        change(&|r| r.enabled = false),
        "-0@9 (the rule was turned off)"
    );
    let deleted = start().configure(vec![], vec![], vec![], at(9));
    assert_eq!(said(&deleted), "-0@9 (the rule was deleted)");
    assert_eq!(said(&start().cleared(TAG, at(9))), "-0@9 (the tag is gone)");

    // And a new one is tried on the value there is.
    let mut w = watching(vec![], vec![]);
    live(&mut w, &[(1, json!(90.0))]);
    let new = w.configure(vec![rule(Kind::Above)], vec![], vec![], at(9));
    assert_eq!(said(&new), "+0@9 !0");
}

#[test]
fn the_brokers_copy_does_not_overtake_the_queue_behind_it() {
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    // What the tag is now, and then the queue: it was too hot for a while.
    assert_eq!(
        said(&w.standing(TAG, reading(json!(20.0), 30), true, at(40))),
        ""
    );
    let queue = live(&mut w, &[(10, json!(90.0)), (30, json!(20.0))]);
    assert_eq!(queue, "+0@10 !0 -0@30");

    // A tag without a queue is what the broker says, after a while.
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    w.standing(TAG, reading(json!(90.0), 0), true, at(40));
    assert_eq!(said(&w.tick(at(69))), "");
    assert_eq!(said(&w.tick(at(70))), "+0@0 late");
    // Without a queue there is nothing to wait for.
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    let first = w.standing(TAG, reading(json!(90.0), 0), false, at(1));
    assert_eq!(said(&first), "+0@0 !0");
}

fn health(ts: i64, sources: Value) -> contracts::health::Health {
    let status = if sources.is_null() {
        "offline"
    } else {
        "online"
    };
    let mut h = json!({"status": status, "ts": at(ts), "version": "t"});
    if !sources.is_null() {
        h["sources"] = json!({ "press": sources });
    }
    serde_json::from_value(h).unwrap()
}

#[test]
fn a_device_that_is_away_for_a_minute_is_an_alarm() {
    let mut w = with_a_device(vec![]);
    let away = |since: i64| {
        let error = "modbus: dial meter:502: dial tcp: lookup meter: i/o timeout";
        json!({"connected": false, "since": at(since), "error": error})
    };
    let back = |since: i64| json!({"connected": true, "since": at(since)});
    let mut hear = |ts: i64, s: Value| {
        let out = w.health("edge", health(ts, s), at(ts));
        let message = out.iter().find_map(|c| match c {
            Change::Began(_, a) => Some(a.message.clone()),
            _ => None,
        });
        (said(&out), message.unwrap_or_default())
    };
    hear(0, away(0));
    assert_eq!(hear(59, away(0)).0, "");
    assert_eq!(hear(61, back(59)).0, "", "it came back in time");
    hear(100, away(100));
    let (began, message) = hear(160, away(100));
    assert_eq!(began, "+device/3@100 !device/3");
    assert_eq!(message, "Press is not connected: it does not answer");
    assert_eq!(hear(200, back(195)).0, "-device/3@195");
    // Nobody heard anything between the two.
    hear(300, away(300));
    assert_eq!(
        hear(400, back(390)).0,
        "+device/3@300 !device/3 -device/3@390"
    );
}

#[test]
fn a_runtime_that_is_gone_is_one_alarm_and_not_one_for_each_device() {
    let mut w = with_a_device(vec![]);
    let there = || json!({"connected": true, "since": at(0)});
    w.health("edge", health(0, there()), at(0));
    assert_eq!(said(&w.health("edge", health(10, Value::Null), at(10))), "");
    assert_eq!(said(&w.tick(at(69))), "");
    assert_eq!(said(&w.tick(at(70))), "+service/edge@10 !service/edge");
    let out = w.health("edge", health(100, there()), at(100));
    assert_eq!(said(&out), "-service/edge@100");
    // Gone without a word.
    assert_eq!(said(&w.tick(at(159))), "");
    assert_eq!(said(&w.tick(at(160))), "+service/edge@100 !service/edge");
    // The computer slept, and wakes before the others have said anything.
    let mut w = with_a_device(vec![]);
    w.health("edge", health(0, there()), at(0));
    assert_eq!(said(&w.tick(at(1))), "");
    w.slept(at(3600));
    assert_eq!(said(&w.tick(at(3606))), "");
    assert_eq!(said(&w.tick(at(3660))), "+service/edge@0 !service/edge");
    // The broker noticed the silence before it was over, and says so.
    let mut w = with_a_device(vec![]);
    w.health("edge", health(0, there()), at(0));
    w.slept(at(3600));
    w.health("edge", health(-50, Value::Null), at(3601));
    assert_eq!(said(&w.tick(at(3610))), "");
    let back = w.health("edge", health(3612, there()), at(3612));
    assert_eq!(said(&back), "");
    // While we are not connected, nobody can be heard.
    let mut w = with_a_device(vec![]);
    w.health("edge", health(0, there()), at(0));
    w.disconnected();
    assert_eq!(said(&w.tick(at(500))), "");
    w.connected(at(500));
    assert_eq!(said(&w.tick(at(506))), "");
}

/// What the broker says for a service that is cut off was written when that
/// service connected.
#[test]
fn a_service_is_gone_since_it_was_last_heard() {
    let there = || json!({"connected": true, "since": at(0)});
    // It is being replaced, just as this one is.
    let mut w = with_a_device(vec![]);
    w.health("edge", health(0, Value::Null), at(5000));
    assert_eq!(said(&w.tick(at(5059))), "");
    let mut late = with_a_device(vec![]);
    late.health("edge", health(0, Value::Null), at(5000));
    assert_eq!(said(&w.health("edge", health(5059, there()), at(5059))), "");
    let began = "+service/edge@5000 !service/edge";
    assert_eq!(said(&late.tick(at(5060))), began);

    let mut w = with_a_device(vec![]);
    w.health("edge", health(100, there()), at(100));
    w.health("edge", health(0, Value::Null), at(105));
    assert_eq!(said(&w.tick(at(159))), "");
    assert_eq!(said(&w.tick(at(160))), "+service/edge@100 !service/edge");
}

#[test]
fn nothing_new_for_the_minutes_somebody_gave_is_an_alarm() {
    let mut r = rule(Kind::NoData);
    (r.tag, r.connection_id, r.delay_s) = (None, Some(3), 300);
    let mut w = with_a_device(vec![r.clone()]);
    let mut hear = |ts: i64, since: i64, last: i64| {
        let s = json!({"connected": true, "since": at(since), "last_value": at(last)});
        said(&w.health("edge", health(ts, s), at(ts)))
    };
    assert_eq!(hear(399, 0, 100), "");
    assert_eq!(hear(400, 0, 100), "+0@100 !0");
    assert_eq!(hear(410, 0, 405), "-0@405");
    // Connected again only now: it has had no chance yet.
    assert_eq!(hear(900, 890, 405), "");
    let mut off = device();
    off.enabled = false;
    assert_eq!(hear(1300, 890, 405), "+0@890 !0");
    let out = w.configure(vec![r], vec![], vec![off], at(1301));
    assert_eq!(said(&out), "-0@1301 (the device was turned off)");
}

/// The database had it and the broker did not hear that it had.
#[test]
fn messages_that_come_again_after_a_start_make_nothing_again() {
    let mut w = watching(vec![rule(Kind::Above)], vec![]);
    let values = [(1, json!(90.0)), (2, json!(20.0)), (3, json!(95.0))];
    let mut stored = Stored::default();
    for (ts, v) in &values {
        for c in w.value(TAG, reading(v.clone(), *ts), at(*ts)) {
            match c {
                Change::Began(key, _) => stored.open.push((key, true)),
                Change::Ended { .. } => stored.open.clear(),
                Change::Handled { tag, ts, seq } => stored.handled = vec![(tag, ts, seq)],
                _ => {}
            }
        }
    }
    let mut w = Watch::new(stored);
    w.connected(at(4));
    w.configure(vec![rule(Kind::Above)], vec![], vec![], at(4));
    assert_eq!(live(&mut w, &values), "");
    assert_eq!(live(&mut w, &[(5, json!(20.0))]), "-0@5");
}
