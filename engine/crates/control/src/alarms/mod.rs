//! Alarms as people see them: what is wrong, the rules that say so, and what
//! the codes of a machine mean.
//!
//! The `alarms` service decides and stores. This part writes the rules it
//! reads, and who has seen what.

pub mod http;
pub mod store;

use std::collections::BTreeSet;

use alarms::rule::{CodeTable, Kind, Reads, Rule};
use modelling::model::Transform;

const MESSAGE_LONGEST: usize = 200;
const DAY_S: i64 = 86_400;
/// The runtimes report every ten seconds, so less would be guessing.
const NO_DATA_LEAST_S: i64 = 60;
const CODES_MOST: usize = 5000;

/// What a tag's values are, once its line is done with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagType {
    Boolean,
    Integer,
    Real,
    Text,
}

impl TagType {
    pub fn of(kind: &str, transform: &Transform) -> Self {
        match (transform, kind) {
            (Transform::EnumToText(_) | Transform::BitToState { .. }, _) => TagType::Text,
            // An integer times a factor need not be one.
            (Transform::Scale { .. } | Transform::Unit { .. }, _) => TagType::Real,
            (Transform::None, "boolean") => TagType::Boolean,
            (Transform::None, "integer") => TagType::Integer,
            (Transform::None, "real") => TagType::Real,
            _ => TagType::Text,
        }
    }

    fn words(self) -> &'static str {
        match self {
            TagType::Boolean => "on or off",
            TagType::Integer => "a whole number",
            TagType::Real => "a number",
            TagType::Text => "text",
        }
    }
}

/// Drops what the rule's kind does not use, so that a rule changed from one
/// kind to another keeps nothing that nobody can see.
pub fn tidy(mut r: Rule) -> Rule {
    let limit = matches!(r.kind, Kind::Above | Kind::Below);
    if !limit {
        r.limit_value = None;
        r.deadband = 0.0;
    }
    if r.kind != Kind::Bit {
        r.bit = None;
    }
    if r.kind != Kind::Codes {
        r.code_table_id = None;
    }
    match r.kind {
        Kind::NoData => r.tag = None,
        _ => r.connection_id = None,
    }
    r.message = r
        .message
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    r
}

/// What there is besides the rule itself.
#[derive(Debug, Default)]
pub struct Around {
    /// Of the rule's tag, when a line that runs has it.
    pub tag: Option<TagType>,
    pub device: bool,
    pub code_table: bool,
    /// The device has a rule about nothing arriving already.
    pub no_data_twice: bool,
}

pub fn rule_problems(r: &Rule, around: &Around) -> Vec<String> {
    let mut out = Vec::new();
    let mut say = |wrong: bool, what: &str| {
        if wrong {
            out.push(what.to_string());
        }
    };
    if r.kind == Kind::NoData {
        say(!around.device, "choose the device it is about");
        say(
            around.no_data_twice,
            "this device already has an alarm for when nothing arrives",
        );
        say(
            !(NO_DATA_LEAST_S..=7 * DAY_S).contains(&r.delay_s),
            "nothing arriving is an alarm after 1 minute at the earliest and 7 days at the latest",
        );
    } else {
        say(r.tag.is_none(), "choose the tag it is about");
        say(
            !(0..=DAY_S).contains(&r.delay_s),
            "a delay is between 0 seconds and a day",
        );
    }
    say(
        matches!(r.kind, Kind::Above | Kind::Below) && !r.limit_value.is_some_and(f64::is_finite),
        "give the limit",
    );
    say(
        !(r.deadband.is_finite() && r.deadband >= 0.0),
        "how far back it has to come is a number from 0 up",
    );
    say(
        r.kind == Kind::Bit && !r.bit.is_some_and(|b| (0..64).contains(&b)),
        "a bit is between 0 and 63",
    );
    say(
        r.kind == Kind::Codes && !around.code_table,
        "choose the list of codes",
    );
    let long = r.message.as_ref().map_or(0, |m| m.chars().count());
    say(
        long > MESSAGE_LONGEST,
        "a message is at most 200 characters",
    );

    if let Some(tag) = &r.tag {
        match around.tag {
            None => out.push(format!("no line that runs has the tag {tag}")),
            Some(t) if !fits(r.kind, t) => out.push(format!(
                "{} is {}, and this kind of alarm needs {}",
                alarms::rule::tag_name(tag),
                t.words(),
                needs(r.kind),
            )),
            Some(_) => {}
        }
    }
    out
}

fn fits(kind: Kind, t: TagType) -> bool {
    use TagType::*;
    match kind {
        Kind::Above | Kind::Below => matches!(t, Integer | Real),
        Kind::On | Kind::Off => matches!(t, Boolean | Integer),
        Kind::Bit | Kind::Codes => t == Integer,
        Kind::NoData => true,
    }
}

fn needs(kind: Kind) -> &'static str {
    match kind {
        Kind::Above | Kind::Below => "a number",
        Kind::On | Kind::Off => "one that is on or off",
        _ => "a whole number",
    }
}

pub fn code_table_problems(t: &CodeTable) -> Vec<String> {
    let mut out = Vec::new();
    let name = t.name.chars().count();
    if !(1..=100).contains(&name) {
        out.push("give the list a name of at most 100 characters".to_string());
    }
    if !(1..=CODES_MOST).contains(&t.entries.len()) {
        out.push(format!("a list has between 1 and {CODES_MOST} codes"));
    }
    let mut seen = BTreeSet::new();
    let mut twice = BTreeSet::new();
    for e in &t.entries {
        if !seen.insert(e.code) {
            twice.insert(e.code);
        }
    }
    out.extend(twice.iter().map(|c| format!("code {c} is there twice")));
    if let Some(e) = t.entries.iter().find(|e| {
        let text = e.text.trim().chars().count();
        !(1..=MESSAGE_LONGEST).contains(&text)
    }) {
        out.push(format!(
            "say what code {} means, in at most {MESSAGE_LONGEST} characters",
            e.code
        ));
    }
    if t.reads == Reads::Bits {
        if let Some(e) = t.entries.iter().find(|e| !(0..64).contains(&e.code)) {
            out.push(format!("a bit is between 0 and 63, not {}", e.code));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// A rule about a whole number, with these fields changed.
    fn rule(fields: Value) -> Rule {
        let mut r = json!({
            "id": 0, "kind": "above", "tag": "a/oven/state/temperature", "connection_id": null,
            "limit_value": 80.0, "deadband": 0.0, "delay_s": 0, "bit": 3, "code_table_id": 1,
            "severity": "critical", "message": null, "enabled": true, "version": 1,
        });
        for (k, v) in fields.as_object().unwrap() {
            r[k] = v.clone();
        }
        tidy(serde_json::from_value(r).unwrap())
    }

    fn said(r: Rule, tag: Option<TagType>) -> String {
        let around = Around {
            tag,
            device: true,
            code_table: true,
            no_data_twice: false,
        };
        rule_problems(&r, &around).join("; ")
    }

    #[test]
    fn a_rule_that_could_never_be_right_is_refused_in_words() {
        use TagType::*;
        let kind = |k: &str| rule(json!({ "kind": k }));
        for (r, tag, want) in [
            (kind("above"), Some(Integer), ""),
            (kind("codes"), Some(Integer), ""),
            (kind("off"), Some(Boolean), ""),
            (
                kind("above"),
                Some(Boolean),
                "oven temperature is on or off, and this kind of alarm needs a number",
            ),
            (
                kind("bit"),
                Some(Real),
                "oven temperature is a number, and this kind of alarm needs a whole number",
            ),
            (
                kind("on"),
                Some(Text),
                "oven temperature is text, and this kind of alarm needs one that is on or off",
            ),
            (
                kind("above"),
                None,
                "no line that runs has the tag a/oven/state/temperature",
            ),
            (
                rule(json!({"kind": "bit", "bit": 64})),
                Some(Integer),
                "a bit is between 0 and 63",
            ),
            (
                rule(json!({"limit_value": null})),
                Some(Real),
                "give the limit",
            ),
            (
                rule(json!({"tag": null})),
                None,
                "choose the tag it is about",
            ),
            (
                rule(json!({"kind": "no_data", "connection_id": 1, "delay_s": 30})),
                None,
                "nothing arriving is an alarm after 1 minute at the earliest and 7 days at the latest",
            ),
        ] {
            assert_eq!(said(r.clone(), tag), want, "{r:?} on {tag:?}");
        }
    }

    #[test]
    fn a_tag_is_what_its_line_makes_of_it() {
        let bit = Transform::BitToState {
            bit: 1,
            on: "Open".into(),
            off: "Closed".into(),
        };
        assert_eq!(TagType::of("integer", &Transform::None), TagType::Integer);
        assert_eq!(TagType::of("integer", &bit), TagType::Text);
        let scale = Transform::Scale {
            factor: 0.1,
            offset: 0.0,
        };
        assert_eq!(TagType::of("integer", &scale), TagType::Real);
    }

    #[test]
    fn a_code_has_one_meaning() {
        let table = |reads: &str, entries: Value| -> CodeTable {
            let t =
                json!({"id": 0, "name": "Oven", "reads": reads, "entries": entries, "version": 1});
            serde_json::from_value(t).unwrap()
        };
        let good = json!([{"code": 417, "text": "Belt torn"}, {"code": -1, "text": "Unknown"}]);
        assert!(code_table_problems(&table("number", good)).is_empty());
        let bad =
            json!([{"code": 64, "text": "x"}, {"code": 1, "text": " "}, {"code": 64, "text": "y"}]);
        assert_eq!(
            code_table_problems(&table("bits", bad)),
            [
                "code 64 is there twice",
                "say what code 1 means, in at most 200 characters",
                "a bit is between 0 and 63, not 64",
            ]
        );
    }
}
