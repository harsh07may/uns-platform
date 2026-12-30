//! One rule against one value, with no memory and no clock.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Above,
    Below,
    On,
    Off,
    Bit,
    Codes,
    /// Of a device: nothing new came from it for `delay_s`.
    NoData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: i64,
    pub kind: Kind,
    /// The topic of the value it is about. A `no_data` rule has none.
    pub tag: Option<String>,
    /// The device a `no_data` rule is about.
    pub connection_id: Option<i64>,
    pub limit_value: Option<f64>,
    /// How far back past the limit the value must be before it is over.
    pub deadband: f64,
    /// How long it must have been wrong before it is an alarm.
    pub delay_s: i64,
    pub bit: Option<i16>,
    pub code_table_id: Option<i64>,
    pub severity: Severity,
    /// Instead of the sentence made from the rule.
    pub message: Option<String>,
    pub enabled: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reads {
    /// The value is one code, and 0 is none.
    Number,
    /// Each bit that is on is a code: its number, from 0.
    Bits,
}

/// What a table says about one code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeSeverity {
    /// It says something, and nothing is wrong.
    None,
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub code: i64,
    pub text: String,
    /// The rule's own when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<CodeSeverity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodeTable {
    pub id: i64,
    pub name: String,
    pub reads: Reads,
    pub entries: Vec<Entry>,
    pub version: i64,
}

impl CodeTable {
    fn entry(&self, code: i64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.code == code)
    }
}

/// What is wrong now, as codes. A rule about one thing has the code 0 for it;
/// one with a table has one per code. `open` is what was wrong before, which a
/// deadband needs.
///
/// A value of a type the rule is not about is not wrong. The API refuses such
/// a rule, but a line can change under one.
pub fn wrong(
    rule: &Rule,
    codes: Option<&CodeTable>,
    value: &Value,
    open: &BTreeSet<i64>,
) -> BTreeSet<i64> {
    let is = |wrong: bool| BTreeSet::from_iter(wrong.then_some(0));
    let back = if open.contains(&0) {
        rule.deadband
    } else {
        0.0
    };
    match (rule.kind, rule.limit_value) {
        (Kind::Above, Some(limit)) => is(value.as_f64().is_some_and(|v| v > limit - back)),
        (Kind::Below, Some(limit)) => is(value.as_f64().is_some_and(|v| v < limit + back)),
        (Kind::On, _) => is(truth(value) == Some(true)),
        (Kind::Off, _) => is(truth(value) == Some(false)),
        (Kind::Bit, _) => is(rule
            .bit
            .and_then(|bit| Some(is_on(value.as_i64()?, bit.into())))
            .unwrap_or(false)),
        (Kind::Codes, _) => match (codes, value.as_i64()) {
            (Some(table), Some(value)) => present(table, value),
            _ => BTreeSet::new(),
        },
        _ => BTreeSet::new(),
    }
}

fn truth(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| value.as_i64().map(|v| v != 0))
}

fn is_on(word: i64, bit: i64) -> bool {
    (0..64).contains(&bit) && (word >> bit) & 1 == 1
}

fn present(table: &CodeTable, value: i64) -> BTreeSet<i64> {
    let codes: Vec<i64> = match table.reads {
        Reads::Number => Vec::from_iter((value != 0).then_some(value)),
        Reads::Bits => (0..64).filter(|bit| is_on(value, *bit)).collect(),
    };
    codes
        .into_iter()
        .filter(|code| {
            table
                .entry(*code)
                .is_none_or(|e| e.severity != Some(CodeSeverity::None))
        })
        .collect()
}

pub fn severity(rule: &Rule, codes: Option<&CodeTable>, code: i64) -> Severity {
    match codes
        .and_then(|t| t.entry(code))
        .and_then(|e| e.severity)
        .filter(|_| rule.kind == Kind::Codes)
    {
        Some(CodeSeverity::Info) => Severity::Info,
        Some(CodeSeverity::Warning) => Severity::Warning,
        Some(CodeSeverity::Critical) => Severity::Critical,
        Some(CodeSeverity::None) | None => rule.severity,
    }
}

/// What the alarm says. `about` is the device's name, for a rule about one.
pub fn message(rule: &Rule, codes: Option<&CodeTable>, code: i64, about: &str) -> String {
    let own = rule
        .message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let what = own.unwrap_or(about);
    let limit = rule.limit_value.unwrap_or_default();
    match (rule.kind, own) {
        (Kind::Codes, _) => {
            let bits = codes.is_some_and(|t| t.reads == Reads::Bits);
            match codes.and_then(|t| t.entry(code)) {
                Some(entry) => format!("{what}: {}", entry.text),
                None if bits => format!("{what}: bit {code}, not in the table"),
                None => format!("{what}: code {code}, not in the table"),
            }
        }
        (_, Some(own)) => own.to_string(),
        (Kind::Above, _) => format!("{what} is above {limit}"),
        (Kind::Below, _) => format!("{what} is below {limit}"),
        (Kind::On, _) => format!("{what} is on"),
        (Kind::Off, _) => format!("{what} is off"),
        (Kind::Bit, _) => format!("{what}: bit {} is on", rule.bit.unwrap_or_default()),
        (Kind::NoData, _) => format!("{what} sends nothing new"),
    }
}

/// What a person calls a tag: the machine it belongs to and its name.
/// `plant-1/hall/line-2/oven/state/temperature` is `oven temperature`.
pub fn tag_name(tag: &str) -> String {
    let parts: Vec<&str> = tag.split('/').collect();
    match parts.as_slice() {
        [.., machine, "state", name] => format!("{machine} {name}"),
        [.., name] => name.to_string(),
        [] => String::new(),
    }
}

/// Why a device is not connected, for somebody who reads it on a phone. What
/// the network said word for word is on the page of the device.
pub fn away(error: &str) -> String {
    const WORDS: [(&[&str], &str); 6] = [
        (&["connection refused"], "it refuses the connection"),
        (&["no such host"], "there is no device by that name"),
        (&["no route to host", "unreachable"], "it cannot be reached"),
        (
            &["connection reset", "eof", "broken pipe"],
            "it ended the connection",
        ),
        (
            &[
                "identitytoken",
                "accessdenied",
                "not authorized",
                "bad user",
            ],
            "it does not accept the username or password",
        ),
        (
            &["timeout", "deadline exceeded", "no answer"],
            "it does not answer",
        ),
    ];
    let said = error.to_lowercase();
    WORDS
        .iter()
        .find(|(parts, _)| parts.iter().any(|p| said.contains(p)))
        .map_or_else(|| error.to_string(), |(_, words)| words.to_string())
}
