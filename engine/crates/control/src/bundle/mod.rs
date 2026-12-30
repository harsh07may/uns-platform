//! A setup in one file: the devices, lines, integrations and alarm rules of one
//! install, to bring into another.
//!
//! Nothing in it refers to a database id: things name each other. It holds no
//! password, not even a sealed one, and of a webhook's address only the host.
//! [`plan`] says what a file would do here and what it takes to do it; it reads
//! nothing and writes nothing, so that the answer to `:check` and what
//! `:import` does cannot differ.

pub mod http;
pub mod store;

use std::collections::{BTreeMap, BTreeSet};

use alarms::rule::{CodeTable, Entry, Kind, Reads, Rule, Severity};
use chrono::Utc;
use modelling::model::{Model, Transform};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::alarms::{code_table_problems, rule_problems, Around, TagType};
use crate::connections::{
    compile, password_goes_elsewhere, problems, Connection, Signal, DEFAULT_RUNTIME,
};
use crate::integrations::{
    self, destination_problems, route_problems, Destination, Route, ALARMS, NOTICES,
};
use crate::runtimes::model_warnings;

/// The form of the file. A later one is refused rather than half understood.
pub const FORMAT: u32 = 1;

/// Stands for a password that a thing needs and the file does not have, while
/// the thing is checked. It is never stored.
const TO_BE_TYPED: &str = "v1.AAAA";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub format: u32,
    pub site: String,
    pub made_at: String,
    #[serde(default)]
    pub connections: Vec<Device>,
    /// The running revision of each line, as its model document.
    #[serde(default)]
    pub lines: Vec<Value>,
    #[serde(default)]
    pub destinations: Vec<Target>,
    #[serde(default)]
    pub routes: Vec<Sent>,
    #[serde(default)]
    pub code_tables: Vec<CodeList>,
    #[serde(default)]
    pub alarm_rules: Vec<AlarmRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub runtime: String,
    /// What lines call it, in their raw topics.
    pub key: String,
    pub name: String,
    pub protocol: String,
    pub enabled: bool,
    pub settings: Value,
    pub signals: Vec<Signal>,
    pub has_password: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub name: String,
    pub kind: String,
    pub settings: Value,
    pub has_password: bool,
    /// The address is cut to its host, and the rest has to be typed again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub address_incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sent {
    pub name: String,
    pub destination: String,
    pub filter: String,
    pub format: String,
    pub batch_size: i32,
    pub interval_ms: i32,
    pub enabled: bool,
    pub carries: String,
    pub least_severity: String,
    pub began_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeList {
    pub name: String,
    pub reads: Reads,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlarmRule {
    pub kind: Kind,
    pub tag: Option<String>,
    /// The device a `no_data` rule is about, by name.
    pub device: Option<String>,
    pub limit_value: Option<f64>,
    pub deadband: f64,
    pub delay_s: i64,
    pub bit: Option<i16>,
    pub code_table: Option<String>,
    pub severity: Severity,
    pub message: Option<String>,
    pub enabled: bool,
}

/// What an install has, as far as a bundle is about it.
#[derive(Debug, Default)]
pub struct Here {
    pub runtimes: BTreeSet<String>,
    pub connections: Vec<Connection>,
    /// Every stored revision of every line, and whether it runs.
    pub lines: Vec<(Model, bool)>,
    pub revisions: Vec<String>,
    pub destinations: Vec<Destination>,
    pub routes: Vec<Route>,
    pub code_tables: Vec<CodeTable>,
    pub rules: Vec<Rule>,
}

/// Which parts somebody asked for.
#[derive(Debug, Clone, Copy, Default)]
pub struct Parts {
    pub connections: bool,
    pub lines: bool,
    pub integrations: bool,
    pub alarms: bool,
}

impl Parts {
    pub fn parse(what: &str) -> Option<Parts> {
        let mut parts = Parts::default();
        for word in what.split(',').map(str::trim) {
            match word {
                "connections" => parts.connections = true,
                "lines" => parts.lines = true,
                "integrations" => parts.integrations = true,
                "alarms" => parts.alarms = true,
                _ => return None,
            }
        }
        Some(parts)
    }
}

/// Each name once: the second of a name is "name (2)", in the order given.
/// Names are not unique here, and a file refers to things by nothing else.
fn labels(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut used = BTreeSet::new();
    names
        .into_iter()
        .map(|name| {
            let mut label = name.clone();
            let mut n = 1;
            while !used.insert(label.clone()) {
                n += 1;
                label = format!("{name} ({n})");
            }
            label
        })
        .collect()
}

/// What a file calls each thing that is here, in the order of [`Here`].
pub struct Names {
    pub devices: Vec<String>,
    pub destinations: Vec<String>,
    pub routes: Vec<String>,
    pub code_tables: Vec<String>,
    /// The ids of the rules, as [`Item::id`] writes them.
    pub rules: Vec<String>,
}

impl Names {
    pub fn of(here: &Here) -> Names {
        let devices = labels(here.connections.iter().map(|c| c.name.clone()));
        let code_tables = labels(here.code_tables.iter().map(|t| t.name.clone()));
        let mut names = Names {
            destinations: labels(here.destinations.iter().map(|d| d.name.clone())),
            routes: labels(here.routes.iter().map(|r| r.name.clone())),
            devices,
            code_tables,
            rules: Vec::new(),
        };
        let rules: Vec<AlarmRule> = here
            .rules
            .iter()
            .map(|r| alarm_rule(r, here, &names))
            .collect();
        // Numbered in the order they have in a file, which is by their limits.
        let order = in_order(&rules);
        let ids = labels(order.iter().map(|i| rule_identity(&rules[*i])));
        names.rules = vec![String::new(); rules.len()];
        for (i, id) in order.into_iter().zip(ids) {
            names.rules[i] = id;
        }
        names
    }
}

/// The places of `rules` in the order a file has them.
fn in_order(rules: &[AlarmRule]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rules.len()).collect();
    order.sort_by(|a, b| {
        let (a, b) = (&rules[*a], &rules[*b]);
        rule_identity(a).cmp(&rule_identity(b)).then(
            a.limit_value
                .unwrap_or(0.0)
                .total_cmp(&b.limit_value.unwrap_or(0.0)),
        )
    });
    order
}

fn device(c: &Connection, name: &str) -> Device {
    Device {
        runtime: c.runtime.clone(),
        key: c.key.clone(),
        name: name.to_string(),
        protocol: c.protocol.clone(),
        enabled: c.enabled,
        settings: c.settings_without_secrets(),
        signals: c.signals.clone(),
        has_password: c.sealed_password.is_some(),
    }
}

fn target(d: &Destination, name: &str) -> Target {
    let settings = d.settings_without_secrets();
    let address_incomplete = ["url", "broker"]
        .iter()
        .any(|key| !same_address(d.settings.get(key), settings.get(key)));
    Target {
        name: name.to_string(),
        kind: d.kind.clone(),
        settings,
        has_password: d.sealed_password.is_some(),
        address_incomplete,
    }
}

/// A `/` at the end of an address with nothing behind it is not a loss.
fn same_address(a: Option<&Value>, b: Option<&Value>) -> bool {
    let bare = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(|s| s.trim_end_matches('/').to_string())
    };
    bare(a) == bare(b)
}

fn sent(r: &Route, name: &str, here: &Here, names: &Names) -> Option<Sent> {
    let to = here
        .destinations
        .iter()
        .position(|d| d.id == r.destination_id)?;
    Some(Sent {
        name: name.to_string(),
        destination: names.destinations[to].clone(),
        filter: r.filter.clone(),
        format: r.format.clone(),
        batch_size: r.batch_size,
        interval_ms: r.interval_ms,
        enabled: r.enabled,
        carries: r.carries.clone(),
        least_severity: r.least_severity.clone(),
        began_only: r.began_only,
    })
}

fn code_list(t: &CodeTable, name: &str) -> CodeList {
    CodeList {
        name: name.to_string(),
        reads: t.reads,
        entries: t.entries.clone(),
    }
}

fn alarm_rule(r: &Rule, here: &Here, names: &Names) -> AlarmRule {
    AlarmRule {
        kind: r.kind,
        tag: r.tag.clone(),
        device: r.connection_id.and_then(|id| {
            let at = here.connections.iter().position(|c| c.id == id)?;
            Some(names.devices[at].clone())
        }),
        limit_value: r.limit_value,
        deadband: r.deadband,
        delay_s: r.delay_s,
        bit: r.bit,
        code_table: r.code_table_id.and_then(|id| {
            let at = here.code_tables.iter().position(|t| t.id == id)?;
            Some(names.code_tables[at].clone())
        }),
        severity: r.severity,
        message: r.message.clone(),
        enabled: r.enabled,
    }
}

pub fn export(here: &Here, site: &str, parts: Parts) -> Bundle {
    let mut lines: Vec<&Model> = here
        .lines
        .iter()
        .filter(|(_, running)| parts.lines && *running)
        .map(|(model, _)| model)
        .collect();
    lines.sort_by(|a, b| a.root.cmp(&b.root));
    let names = Names::of(here);
    let mut bundle = Bundle {
        format: FORMAT,
        site: site.to_string(),
        made_at: Utc::now().to_rfc3339(),
        connections: Vec::new(),
        lines: lines.into_iter().map(|m| json!(m)).collect(),
        destinations: Vec::new(),
        routes: Vec::new(),
        code_tables: Vec::new(),
        alarm_rules: Vec::new(),
    };
    if parts.connections {
        bundle.connections = here
            .connections
            .iter()
            .zip(&names.devices)
            .map(|(c, name)| device(c, name))
            .collect();
    }
    if parts.integrations {
        bundle.destinations = here
            .destinations
            .iter()
            .zip(&names.destinations)
            .map(|(d, name)| target(d, name))
            .collect();
        bundle.routes = here
            .routes
            .iter()
            .zip(&names.routes)
            .filter_map(|(r, name)| sent(r, name, here, &names))
            .collect();
    }
    if parts.alarms {
        bundle.code_tables = here
            .code_tables
            .iter()
            .zip(&names.code_tables)
            .map(|(t, name)| code_list(t, name))
            .collect();
        let rules: Vec<AlarmRule> = here
            .rules
            .iter()
            .map(|r| alarm_rule(r, here, &names))
            .collect();
        bundle.alarm_rules = in_order(&rules)
            .into_iter()
            .map(|i| rules[i].clone())
            .collect();
    }
    // By name, so that two installs that hold the same give the same file.
    bundle.connections.sort_by(|a, b| a.name.cmp(&b.name));
    bundle.destinations.sort_by(|a, b| a.name.cmp(&b.name));
    bundle.routes.sort_by(|a, b| a.name.cmp(&b.name));
    bundle.code_tables.sort_by(|a, b| a.name.cmp(&b.name));
    bundle
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    CodeTable,
    Connection,
    Line,
    Destination,
    Route,
    AlarmRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    New,
    Different,
    Same,
    Refused,
}

/// What the file holds one of, and what would become of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    /// Names it in `chosen`.
    pub id: String,
    pub part: Part,
    pub name: String,
    pub status: Status,
    /// Of a different one: what differs.
    pub fields: Vec<String>,
    /// Of a refused one: why.
    pub why: Vec<String>,
    /// What is left to do by hand once it is here.
    pub todo: Vec<String>,
    /// What bringing it in does to what runs now.
    pub warns: Vec<String>,
}

/// One thing to write. `id` 0 is a new one. What refers to another thing names
/// it, because a new one has no id yet.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    CodeTable(CodeTable),
    Connection(Box<Connection>),
    Line(Box<Model>),
    Destination(Box<Destination>),
    Route(Box<Route>, String),
    AlarmRule {
        rule: Rule,
        device: Option<String>,
        code_table: Option<String>,
    },
}

#[derive(Debug, Default)]
pub struct Plan {
    pub items: Vec<Item>,
    /// In the order they can be written in.
    pub writes: Vec<Write>,
}

fn json_fields<T: Serialize>(t: &T) -> BTreeMap<String, Value> {
    match json!(t) {
        Value::Object(map) => map.into_iter().collect(),
        other => BTreeMap::from([("value".to_string(), other)]),
    }
}

/// The names of what differs between the two.
fn differs<T: Serialize>(a: &T, b: &T) -> Vec<String> {
    let (a, b) = (json_fields(a), json_fields(b));
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

fn item(part: Part, id: String, name: String) -> Item {
    Item {
        id,
        part,
        name,
        status: Status::New,
        fields: Vec::new(),
        why: Vec::new(),
        todo: Vec::new(),
        warns: Vec::new(),
    }
}

impl Item {
    fn compared(&mut self, fields: Vec<String>) {
        self.status = if fields.is_empty() {
            Status::Same
        } else {
            Status::Different
        };
        self.fields = fields;
    }

    fn refuse(&mut self, why: Vec<String>) {
        self.status = Status::Refused;
        self.why = why;
        self.todo.clear();
        self.warns.clear();
    }
}

fn rule_identity(r: &AlarmRule) -> String {
    let about = r.tag.as_deref().or(r.device.as_deref()).unwrap_or("");
    let kind = json!(r.kind);
    let bit = r.bit.map(|b| format!(" {b}")).unwrap_or_default();
    format!(
        "rule:{about} {}{bit} {}",
        kind.as_str().unwrap_or(""),
        r.severity.as_str()
    )
}

/// What tells one rule from another where they are listed.
fn rule_name(r: &AlarmRule) -> String {
    let about = r.tag.as_deref().or(r.device.as_deref()).unwrap_or("");
    let kind = json!(r.kind).as_str().unwrap_or("").replace('_', " ");
    let limit = r.limit_value.map(|v| format!(" {v}")).unwrap_or_default();
    let bit = r.bit.map(|b| format!(" {b}")).unwrap_or_default();
    format!("{about}: {kind}{limit}{bit}")
}

/// `site/...` under the name this install has.
fn moved(text: &str, from: &str, to: &str) -> String {
    match text.strip_prefix(from).and_then(|t| t.strip_prefix('/')) {
        Some(rest) if from != to => format!("{to}/{rest}"),
        _ => text.to_string(),
    }
}

fn move_document(v: &mut Value, from: &str, to: &str) {
    match v {
        Value::String(s) => *s = moved(s, from, to),
        Value::Array(a) => a.iter_mut().for_each(|v| move_document(v, from, to)),
        Value::Object(o) => o.values_mut().for_each(|v| move_document(v, from, to)),
        _ => {}
    }
}

/// The name of the next revision of a line, as the console counts them.
fn next_revision(root: &str, taken: &[String]) -> String {
    let last = root.rsplit('/').find(|p| !p.is_empty()).unwrap_or("");
    let mut base = String::new();
    for c in last.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c);
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = match base.trim_end_matches('-') {
        "" => "line",
        b => b,
    };
    let highest = taken
        .iter()
        .filter_map(|r| r.strip_prefix(base)?.strip_prefix('-')?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    format!("{base}-{}", highest + 1)
}

fn without_revision(m: &Model) -> Value {
    let mut v = json!(m);
    if let Some(o) = v.as_object_mut() {
        o.remove("revision");
    }
    v
}

fn free_key(wanted: &str, runtime: &str, taken: &[(String, String)]) -> String {
    let used = |k: &str| taken.iter().any(|(r, t)| r == runtime && t == k);
    if !used(wanted) {
        return wanted.to_string();
    }
    (2..)
        .map(|n| format!("{wanted}_{n}"))
        .find(|k| !used(k))
        .expect("a number that is not taken")
}

struct Planner<'a> {
    here: &'a Here,
    names: Names,
    site: &'a str,
    from: &'a str,
    chosen: Option<&'a BTreeSet<String>>,
    /// Of those chosen, the ones that were not here when they were looked at.
    as_new: &'a BTreeSet<String>,
    plan: Plan,
    /// The bundle's (runtime, key) of a device to the one it has here.
    devices: BTreeMap<(String, String), (String, String)>,
}

impl Planner<'_> {
    fn wanted(&self, item: &Item) -> bool {
        self.chosen.is_none_or(|c| c.contains(&item.id))
    }

    /// Records the item, and its write when it is chosen and changes something.
    fn keep(&mut self, mut item: Item, write: Option<Write>) -> bool {
        // Two of one would be written over each other.
        if self.plan.items.iter().any(|i| i.id == item.id) {
            item.refuse(vec!["the file holds two of these".to_string()]);
        }
        // What was looked at as new must not replace what somebody added since.
        if item.status == Status::Different && self.as_new.contains(&item.id) {
            item.refuse(vec![
                "it was added here while you were looking; choose the file again".to_string(),
            ]);
        }
        let writes = matches!(item.status, Status::New | Status::Different) && self.wanted(&item);
        self.plan.items.push(item);
        if let (true, Some(w)) = (writes, write) {
            self.plan.writes.push(w);
        }
        writes
    }

    /// The code lists that are here once this is done, by name.
    fn code_tables(&mut self, lists: &[CodeList]) -> BTreeMap<String, Reads> {
        let mut there: BTreeMap<String, Reads> = self
            .here
            .code_tables
            .iter()
            .zip(&self.names.code_tables)
            .map(|(t, name)| (name.clone(), t.reads))
            .collect();
        for list in lists {
            let mut it = item(
                Part::CodeTable,
                format!("codes:{}", list.name),
                list.name.clone(),
            );
            let stored = self
                .names
                .code_tables
                .iter()
                .position(|n| *n == list.name)
                .map(|at| &self.here.code_tables[at]);
            if let Some(t) = stored {
                it.compared(differs(&code_list(t, &list.name), list));
            }
            let table = CodeTable {
                id: stored.map_or(0, |t| t.id),
                name: stored.map_or_else(|| list.name.clone(), |t| t.name.clone()),
                reads: list.reads,
                entries: list.entries.clone(),
                version: stored.map_or(1, |t| t.version),
            };
            let why = code_table_problems(&table);
            if !why.is_empty() {
                it.refuse(why);
            }
            if self.keep(it, Some(Write::CodeTable(table))) {
                there.insert(list.name.clone(), list.reads);
            }
        }
        there
    }

    /// The names of the devices that are here once this is done.
    fn connections(&mut self, devices: &[Device]) -> BTreeSet<String> {
        let mut there: BTreeSet<String> = self.names.devices.iter().cloned().collect();
        let mut keys: Vec<(String, String)> = self
            .here
            .connections
            .iter()
            .map(|c| (c.runtime.clone(), c.key.clone()))
            .collect();
        for d in devices {
            // A runtime this install does not have would never be told.
            let runtime = if self.here.runtimes.contains(&d.runtime) {
                d.runtime.clone()
            } else {
                DEFAULT_RUNTIME.to_string()
            };
            let mut it = item(
                Part::Connection,
                format!("connection:{}/{}", d.runtime, d.name),
                d.name.clone(),
            );
            let stored = self
                .names
                .devices
                .iter()
                .position(|n| *n == d.name)
                .map(|at| &self.here.connections[at])
                .filter(|c| c.runtime == runtime);
            let now = Utc::now();
            let mut c = match stored {
                Some(c) => c.clone(),
                None => Connection {
                    id: 0,
                    runtime: runtime.clone(),
                    key: free_key(&d.key, &runtime, &keys),
                    name: d.name.clone(),
                    protocol: d.protocol.clone(),
                    settings: json!({}),
                    signals: Vec::new(),
                    enabled: true,
                    sealed_password: None,
                    version: 1,
                    created_at: now,
                    created_by: String::new(),
                    updated_at: now,
                    updated_by: String::new(),
                },
            };
            if let Some(stored) = stored {
                let mut theirs = d.clone();
                theirs.runtime = stored.runtime.clone();
                theirs.key = stored.key.clone();
                // Whether it has a password is not something a file can change.
                theirs.has_password = stored.sealed_password.is_some();
                it.compared(differs(&device(stored, &d.name), &theirs));
                if it.status == Status::Different && stored.protocol != d.protocol {
                    it.refuse(vec![format!(
                        "{} is read over {} here, and a device keeps its protocol",
                        d.name, stored.protocol
                    )]);
                }
            }
            // A password stays, stored or in the runtime's environment, unless
            // it would now go somewhere it was not given for.
            if c.sealed_password.is_some() && password_goes_elsewhere(&c.settings, &d.settings) {
                c.sealed_password = None;
            }
            let keeps_env = stored.is_some_and(|s| {
                s.settings.get("password_env").is_some()
                    && !password_goes_elsewhere(&s.settings, &d.settings)
            });
            let wants_password = d.has_password || d.settings.get("password_env").is_some();
            c.settings = d.settings.clone();
            if !keeps_env {
                c.forget_password_env();
            }
            c.signals = d.signals.clone();
            c.enabled = d.enabled;
            c.protocol = d.protocol.clone();
            let missing = wants_password && !c.has_password();
            if it.status != Status::Refused {
                let mut checked = c.clone();
                if missing {
                    checked.sealed_password = Some(TO_BE_TYPED.to_string());
                }
                let why = problems(&checked);
                if !why.is_empty() {
                    it.refuse(why);
                }
            }
            if missing && matches!(it.status, Status::New | Status::Different) {
                c.enabled = false;
                it.todo
                    .push(format!("type the password of {} and turn it on", d.name));
            }
            let at = (c.runtime.clone(), c.key.clone());
            let here_already = stored.is_some() && it.status != Status::Refused;
            let name = d.name.clone();
            if let (Status::Different, Some(before)) = (it.status, stored) {
                let lines = self.lines_that_lose(before, &c);
                if !lines.is_empty() {
                    it.warns.push(format!(
                        "running lines lose data from this: {}",
                        lines.join(", ")
                    ));
                }
            }
            let writes = self.keep(it, Some(Write::Connection(Box::new(c))));
            if writes || here_already {
                self.devices
                    .insert((d.runtime.clone(), d.key.clone()), at.clone());
                there.insert(name);
                keys.push(at);
            }
        }
        there
    }

    /// The running lines that would no longer be fed if `before` became
    /// `after`: what the form asks to have confirmed.
    fn lines_that_lose(&self, before: &Connection, after: &Connection) -> Vec<String> {
        let active: Vec<Model> = self
            .here
            .lines
            .iter()
            .filter(|(_, running)| *running)
            .map(|(m, _)| m.clone())
            .collect();
        let changed: Vec<Connection> = self
            .here
            .connections
            .iter()
            .map(|c| if c.id == before.id { after } else { c }.clone())
            .collect();
        let warnings = |connections: &[Connection]| {
            let doc = compile(&before.runtime, connections, 1);
            model_warnings(&doc, &before.runtime, &active, &Default::default(), &[])
        };
        let already = warnings(&self.here.connections);
        let roots: BTreeSet<String> = warnings(&changed)
            .into_iter()
            .filter(|w| !already.contains(w))
            .filter_map(|w| w["root"].as_str().map(str::to_string))
            .collect();
        roots.into_iter().collect()
    }

    /// Points a line at its devices under the names they have here.
    fn repoint(&self, m: &mut Model) {
        for a in &mut m.attributes {
            let Some((runtime, key)) = self.devices.get(&(a.gateway.clone(), a.source.clone()))
            else {
                continue;
            };
            let from = format!("raw/{}/{}/", a.gateway, a.source);
            if let Some(address) = a.raw_topic.strip_prefix(&from) {
                a.raw_topic = format!("raw/{runtime}/{key}/{address}");
            }
            a.gateway = runtime.clone();
            a.source = key.clone();
        }
    }

    /// A line that reads a device of the file must not be left to read whatever
    /// else has that name here.
    fn all_coming(&self, m: &Model, theirs: &[Device]) -> Result<(), Vec<String>> {
        let left: BTreeSet<&str> = m
            .attributes
            .iter()
            .filter(|a| {
                !self
                    .devices
                    .contains_key(&(a.gateway.clone(), a.source.clone()))
            })
            .filter_map(|a| {
                theirs
                    .iter()
                    .find(|d| d.runtime == a.gateway && d.key == a.source)
            })
            .map(|d| d.name.as_str())
            .collect();
        if left.is_empty() {
            return Ok(());
        }
        Err(left
            .into_iter()
            .map(|name| format!("it reads {name}, which is not coming: bring that in with it"))
            .collect())
    }

    /// The types of the tags there are once this is done: of the lines that
    /// run, and of the lines that arrive and wait to be started.
    fn lines(&mut self, documents: &[Value], theirs: &[Device]) -> BTreeMap<String, TagType> {
        let mut tags = BTreeMap::new();
        let types = |tags: &mut BTreeMap<String, TagType>, m: &Model| {
            for a in &m.attributes {
                let kind = json!(a.kind);
                let transform: &Transform = &a.transform;
                tags.insert(
                    a.path.clone(),
                    TagType::of(kind.as_str().unwrap_or(""), transform),
                );
            }
        };
        for (m, running) in &self.here.lines {
            if *running {
                types(&mut tags, m);
            }
        }
        let mut taken = self.here.revisions.clone();
        for document in documents {
            let mut document = document.clone();
            move_document(&mut document, self.from, self.site);
            let root = document
                .get("root")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            let mut it = item(Part::Line, format!("line:{root}"), root.clone());
            let model = Model::from_json(&document.to_string())
                .map_err(|e| vec![e.to_string()])
                .and_then(|mut m| {
                    self.all_coming(&m, theirs)?;
                    self.repoint(&mut m);
                    modelling::model::validate(&m)?;
                    Ok(m)
                });
            let mut model = match model {
                Ok(m) => m,
                Err(why) => {
                    it.refuse(why);
                    self.keep(it, None);
                    continue;
                }
            };
            let theirs = without_revision(&model);
            let stored: Vec<&(Model, bool)> = self
                .here
                .lines
                .iter()
                .filter(|(m, _)| m.root == root)
                .collect();
            // Also a draft from an earlier import, which must not come twice.
            if stored.iter().any(|(m, _)| without_revision(m) == theirs) {
                it.compared(Vec::new());
            } else if let Some((running, _)) = stored.iter().find(|(_, running)| *running) {
                it.compared(differs(&without_revision(running), &theirs));
            }
            model.revision = next_revision(&root, &taken);
            if matches!(it.status, Status::New | Status::Different) {
                it.todo.push(format!("start {root}; it arrives as a draft"));
            }
            let same = it.status == Status::Same;
            let arrives = model.clone();
            if self.keep(it, Some(Write::Line(Box::new(model)))) {
                taken.push(arrives.revision.clone());
                types(&mut tags, &arrives);
            } else if same {
                types(&mut tags, &arrives);
            }
        }
        tags
    }

    /// The destinations that are here once this is done, by name: their kind,
    /// and whether something of theirs is still to be typed.
    fn destinations(&mut self, targets: &[Target]) -> BTreeMap<String, (String, bool)> {
        let mut there: BTreeMap<String, (String, bool)> = self
            .here
            .destinations
            .iter()
            .zip(&self.names.destinations)
            .map(|(d, name)| (name.clone(), (d.kind.clone(), false)))
            .collect();
        for t in targets {
            let mut it = item(
                Part::Destination,
                format!("destination:{}", t.name),
                t.name.clone(),
            );
            let stored = self
                .names
                .destinations
                .iter()
                .position(|n| *n == t.name)
                .map(|at| &self.here.destinations[at]);
            let now = Utc::now();
            let mut d = match stored {
                Some(d) => d.clone(),
                None => Destination {
                    id: 0,
                    name: t.name.clone(),
                    kind: t.kind.clone(),
                    settings: json!({}),
                    sealed_password: None,
                    version: 1,
                    created_at: now,
                    created_by: String::new(),
                    updated_at: now,
                    updated_by: String::new(),
                },
            };
            let mut settings = t.settings.clone();
            let mut cut = t.address_incomplete;
            if let Some(stored) = stored {
                let mine = target(stored, &t.name);
                let mut theirs = t.clone();
                theirs.has_password = mine.has_password;
                // The address that is here is the whole of the one in the file.
                let here_is_it = ["url", "broker"]
                    .iter()
                    .all(|k| same_address(mine.settings.get(k), t.settings.get(k)));
                if here_is_it {
                    theirs.address_incomplete = mine.address_incomplete;
                    for key in ["url", "broker"] {
                        if let Some(whole) = stored.settings.get(key) {
                            settings[key] = whole.clone();
                        }
                    }
                    cut = false;
                }
                it.compared(differs(&mine, &theirs));
                if stored.kind != t.kind {
                    it.refuse(vec![format!(
                        "{} is {} here, and a destination keeps its kind",
                        t.name, stored.kind
                    )]);
                }
            }
            if d.sealed_password.is_some()
                && integrations::password_goes_elsewhere(&d.settings, &settings)
            {
                d.sealed_password = None;
            }
            d.settings = settings;
            let missing = t.has_password && d.sealed_password.is_none();
            if it.status != Status::Refused {
                let mut checked = d.clone();
                if missing {
                    checked.sealed_password = Some(TO_BE_TYPED.to_string());
                }
                let why = destination_problems(&checked);
                if !why.is_empty() {
                    it.refuse(why);
                }
            }
            let changes = matches!(it.status, Status::New | Status::Different);
            if changes && missing {
                it.todo.push(format!("type the password of {}", t.name));
            }
            if changes && cut {
                it.todo
                    .push(format!("type the whole address of {}", t.name));
            }
            let unfinished = changes && (missing || cut);
            if self.keep(it, Some(Write::Destination(Box::new(d)))) {
                there.insert(t.name.clone(), (t.kind.clone(), unfinished));
            }
        }
        there
    }

    fn routes(&mut self, routes: &[Sent], destinations: &BTreeMap<String, (String, bool)>) {
        self.turn_off(routes, destinations);
        for s in routes {
            let mut s = s.clone();
            if s.carries == ALARMS {
                s.filter = NOTICES.to_string();
            } else {
                s.filter = moved(&s.filter, self.from, self.site);
            }
            let mut it = item(Part::Route, format!("route:{}", s.name), s.name.clone());
            let stored = self
                .names
                .routes
                .iter()
                .position(|n| *n == s.name)
                .map(|at| &self.here.routes[at]);
            if let Some(mine) = stored.and_then(|r| sent(r, &s.name, self.here, &self.names)) {
                it.compared(differs(&mine, &s));
            }
            let Some((kind, unfinished)) = destinations.get(&s.destination) else {
                it.refuse(vec![format!(
                    "its destination {} is not here",
                    s.destination
                )]);
                self.keep(it, None);
                continue;
            };
            let now = Utc::now();
            let mut r = match stored {
                Some(r) => r.clone(),
                None => Route {
                    id: 0,
                    name: s.name.clone(),
                    destination_id: 0,
                    filter: String::new(),
                    format: String::new(),
                    batch_size: 0,
                    interval_ms: 0,
                    enabled: false,
                    carries: s.carries.clone(),
                    least_severity: String::new(),
                    began_only: false,
                    version: 1,
                    created_at: now,
                    created_by: String::new(),
                    updated_at: now,
                    updated_by: String::new(),
                },
            };
            r.filter = s.filter.clone();
            r.format = s.format.clone();
            r.batch_size = s.batch_size;
            r.interval_ms = s.interval_ms;
            r.enabled = s.enabled;
            r.carries = s.carries.clone();
            r.least_severity = s.least_severity.clone();
            r.began_only = s.began_only;
            let why = route_problems(&r, Some(kind), self.site);
            if !why.is_empty() {
                it.refuse(why);
            }
            if *unfinished && r.enabled && matches!(it.status, Status::New | Status::Different) {
                r.enabled = false;
                it.todo.push(format!(
                    "turn on {} once {} is complete",
                    s.name, s.destination
                ));
            }
            self.keep(it, Some(Write::Route(Box::new(r), s.destination.clone())));
        }
    }

    /// A destination that is left incomplete must not go on being sent to by a
    /// route that was here before. A route the file changes is seen to below.
    fn turn_off(&mut self, theirs: &[Sent], destinations: &BTreeMap<String, (String, bool)>) {
        for (route, name) in self.here.routes.iter().zip(self.names.routes.clone()) {
            let Some(at) = self
                .here
                .destinations
                .iter()
                .position(|d| d.id == route.destination_id)
            else {
                continue;
            };
            let to = self.names.destinations[at].clone();
            if !route.enabled || !destinations.get(&to).is_some_and(|(_, left)| *left) {
                continue;
            }
            let id = format!("route:{name}");
            let replaced = theirs.iter().any(|s| s.name == name)
                && self.chosen.is_none_or(|c| c.contains(&id))
                && sent(route, &name, self.here, &self.names).is_some_and(|mine| {
                    theirs.iter().any(|s| {
                        let mut s = s.clone();
                        if s.carries != ALARMS {
                            s.filter = moved(&s.filter, self.from, self.site);
                        } else {
                            s.filter = NOTICES.to_string();
                        }
                        s.name == name && !differs(&mine, &s).is_empty()
                    })
                });
            if replaced {
                continue;
            }
            let mut off = route.clone();
            off.enabled = false;
            let destination = format!("destination:{to}");
            if let Some(it) = self.plan.items.iter_mut().find(|i| i.id == destination) {
                it.todo
                    .push(format!("turn on {name} again once {to} is complete"));
            }
            self.plan.writes.push(Write::Route(Box::new(off), to));
        }
    }

    /// Which rule here each of the file's is: the one that says the same, and of
    /// what is left, those on the same thing with the nearest limits.
    fn pair(&self, theirs: &[AlarmRule]) -> Vec<Option<usize>> {
        let mine: Vec<AlarmRule> = self
            .here
            .rules
            .iter()
            .map(|r| alarm_rule(r, self.here, &self.names))
            .collect();
        let mut pairs: Vec<Option<usize>> = vec![None; theirs.len()];
        let mut used = BTreeSet::new();
        for (i, rule) in theirs.iter().enumerate() {
            let same = (0..mine.len())
                .find(|at| !used.contains(at) && differs(&mine[*at], rule).is_empty());
            if let Some(at) = same {
                pairs[i] = Some(at);
                used.insert(at);
            }
        }
        let mut near: Vec<(f64, usize, usize)> = Vec::new();
        for (i, rule) in theirs.iter().enumerate() {
            for (at, here) in mine.iter().enumerate() {
                if rule_identity(rule) == rule_identity(here) {
                    let apart =
                        (rule.limit_value.unwrap_or(0.0) - here.limit_value.unwrap_or(0.0)).abs();
                    near.push((apart, i, at));
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        for (_, i, at) in near {
            if pairs[i].is_none() && !used.contains(&at) {
                pairs[i] = Some(at);
                used.insert(at);
            }
        }
        pairs
    }

    fn rules(
        &mut self,
        rules: &[AlarmRule],
        tags: &BTreeMap<String, TagType>,
        devices: &BTreeSet<String>,
        tables: &BTreeMap<String, Reads>,
    ) {
        let moved: Vec<AlarmRule> = rules
            .iter()
            .map(|r| {
                let mut r = r.clone();
                r.tag = r.tag.map(|t| moved(&t, self.from, self.site));
                r
            })
            .collect();
        let pairs = self.pair(&moved);
        let mut taken: BTreeSet<String> = self.names.rules.iter().cloned().collect();
        for (theirs, pair) in moved.into_iter().zip(pairs) {
            let id = match pair {
                Some(at) => self.names.rules[at].clone(),
                None => {
                    let wanted = rule_identity(&theirs);
                    let id = (1..)
                        .map(|n| match n {
                            1 => wanted.clone(),
                            n => format!("{wanted} ({n})"),
                        })
                        .find(|id| !taken.contains(id))
                        .expect("a number that is not taken");
                    taken.insert(id.clone());
                    id
                }
            };
            let mut it = item(Part::AlarmRule, id, rule_name(&theirs));
            let stored = pair.map(|at| &self.here.rules[at]);
            if let Some(r) = stored {
                it.compared(differs(&alarm_rule(r, self.here, &self.names), &theirs));
            }
            let rule = Rule {
                id: stored.map_or(0, |r| r.id),
                kind: theirs.kind,
                tag: theirs.tag.clone(),
                connection_id: None,
                limit_value: theirs.limit_value,
                deadband: theirs.deadband,
                delay_s: theirs.delay_s,
                bit: theirs.bit,
                code_table_id: None,
                severity: theirs.severity,
                message: theirs.message.clone(),
                enabled: theirs.enabled,
                version: stored.map_or(1, |r| r.version),
            };
            let around = Around {
                tag: theirs.tag.as_ref().and_then(|t| tags.get(t)).copied(),
                device: theirs.device.as_ref().is_some_and(|d| devices.contains(d)),
                code_table: theirs
                    .code_table
                    .as_ref()
                    .is_some_and(|t| tables.contains_key(t)),
                no_data_twice: theirs.kind == Kind::NoData
                    && stored.is_none()
                    && self.here.rules.iter().any(|r| {
                        r.kind == Kind::NoData
                            && alarm_rule(r, self.here, &self.names).device == theirs.device
                    }),
            };
            let why = rule_problems(&rule, &around);
            if !why.is_empty() && it.status != Status::Same {
                it.refuse(why);
            }
            self.keep(
                it,
                Some(Write::AlarmRule {
                    rule,
                    device: theirs.device.clone(),
                    code_table: theirs.code_table.clone(),
                }),
            );
        }
    }
}

/// What `bundle` would do to what is `here`. With `chosen`, only those are
/// written, and what needs one that was not chosen and is not here is refused.
pub fn plan(
    bundle: &Bundle,
    here: &Here,
    site: &str,
    chosen: Option<&BTreeSet<String>>,
    as_new: &BTreeSet<String>,
) -> Plan {
    let mut p = Planner {
        here,
        names: Names::of(here),
        site,
        from: &bundle.site,
        chosen,
        as_new,
        plan: Plan::default(),
        devices: BTreeMap::new(),
    };
    let tables = p.code_tables(&bundle.code_tables);
    let devices = p.connections(&bundle.connections);
    let tags = p.lines(&bundle.lines, &bundle.connections);
    let destinations = p.destinations(&bundle.destinations);
    p.routes(&bundle.routes, &destinations);
    p.rules(&bundle.alarm_rules, &tags, &devices, &tables);
    p.plan
}
