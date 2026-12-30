//! Everything there is to know at one moment, and what follows from it: which
//! alarms begin, end and are announced.
//!
//! It touches neither the broker nor the database, and is handed the clock.
//! What it returns has to be stored before the message that caused it is
//! acknowledged, and it goes on from there as if it had been.
//!
//! # Two clocks
//!
//! `ts` is the device's clock. It orders the values of one tag and dates its
//! alarms. `read_at` is this side's: when the runtime read the value. Only that
//! one says whether a value is late, because a device's clock may be hours off.
//!
//! # Late values
//!
//! A value handled more than [`LATE`] after it was read is late. Its alarms go
//! into the history and nobody is told, because what they say may long be over.
//! One that is still on when its tag is up to date is announced then, once.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use contracts::health::{Health, HealthStatus};
use serde_json::Value;

use crate::rule::{self, CodeTable, Kind, Rule, Severity};

type Time = DateTime<Utc>;

/// Between a value being read and being handled here. More is late.
pub const LATE: Duration = Duration::seconds(60);
/// A tag, or a service, that has been quiet this long has nothing on its way.
pub const QUIET: Duration = Duration::seconds(30);
/// How long a device or a service must have been gone before it is an alarm.
pub const GONE: Duration = Duration::seconds(60);
/// After a connection to the broker, how long until what is waiting there is
/// taken to have arrived.
const SETTLE: Duration = Duration::seconds(5);

/// Who publishes the tree. While it is gone no tag is up to date.
const ENGINE: &str = "modelling";
/// The services an install always has, and what is wrong when one is gone.
const SERVICES: [(&str, &str); 3] = [
    (
        ENGINE,
        "The modelling service is not running: values are not updated",
    ),
    (
        "historian",
        "The historian is not running: history is not being stored",
    ),
    (
        "egress",
        "The sending service is not running: nothing is sent to other systems",
    ),
];

/// What an alarm is about. There is at most one open alarm for each.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Rule { rule: i64, code: i64 },
    Device(i64),
    Service(String),
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Rule { rule, code } => write!(f, "rule/{rule}/{code}"),
            Key::Device(id) => write!(f, "device/{id}"),
            Key::Service(id) => write!(f, "service/{id}"),
        }
    }
}

impl FromStr for Key {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        let number = |s: &str| s.parse().map_err(|_| ());
        let parts: Vec<&str> = s.splitn(3, '/').collect();
        match parts.as_slice() {
            ["rule", rule, code] => Ok(Key::Rule {
                rule: number(rule)?,
                code: number(code)?,
            }),
            ["device", id] => Ok(Key::Device(number(id)?)),
            ["service", id] => Ok(Key::Service(id.to_string())),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub value: Value,
    pub good: bool,
    pub unit: Option<String>,
    pub ts: Time,
    pub seq: i64,
    pub read_at: Option<Time>,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Device {
    pub id: i64,
    pub runtime: String,
    pub key: String,
    pub name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    Tag,
    Device,
    Service,
}

impl About {
    pub fn as_str(self) -> &'static str {
        match self {
            About::Tag => "tag",
            About::Device => "device",
            About::Service => "service",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alarm {
    pub rule: Option<i64>,
    pub about: About,
    /// The tag, the device's name or the service.
    pub subject: String,
    pub device: Option<i64>,
    pub severity: Severity,
    pub message: String,
    pub value: Option<Value>,
    pub unit: Option<String>,
    pub began_at: Time,
    pub late: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// It is wrong, and not yet for long enough.
    Pending {
        key: Key,
        pending: Pending,
    },
    NotPending(Key),
    Began(Key, Alarm),
    Announce(Key),
    /// `why` is absent when it is simply over.
    Ended {
        key: Key,
        at: Time,
        why: Option<String>,
    },
    /// The newest value of a tag that has been dealt with. It is stored with
    /// what that value changed, so that a message delivered again is known.
    Handled {
        tag: String,
        ts: Time,
        seq: i64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub since: Time,
    /// When this side first knew.
    pub known: Time,
    pub value: Option<Value>,
}

/// What the tables hold, for a start.
#[derive(Debug, Default)]
pub struct Stored {
    /// Whether each open alarm has been announced.
    pub open: Vec<(Key, bool)>,
    pub pending: Vec<(Key, Pending)>,
    pub handled: Vec<(String, Time, i64)>,
}

#[derive(Debug, Default)]
struct Tag {
    handled: Option<(Time, i64)>,
    /// The last good value.
    last: Option<Reading>,
    /// Whether that is what the tag is now. Not while it is stale or bad.
    known: bool,
    /// Whether it was stale or bad just before.
    gap: bool,
    /// Whether it arrived soon after it was read.
    live: bool,
    arrived: Time,
    /// The broker's own copy, given to us beside a queue that may still hold
    /// what came before it.
    standing: Option<(Reading, Time)>,
}

impl Tag {
    fn up_to_date(&self, now: Time) -> bool {
        self.known && (self.live || now - self.arrived >= QUIET)
    }
}

#[derive(Debug)]
struct Service {
    health: Option<Health>,
    arrived: Time,
    standing: Option<(Health, Time)>,
}

#[derive(Debug, Default)]
pub struct Watch {
    rules: BTreeMap<i64, Rule>,
    codes: HashMap<i64, CodeTable>,
    by_tag: HashMap<String, Vec<i64>>,
    devices: BTreeMap<i64, Device>,
    tags: HashMap<String, Tag>,
    services: BTreeMap<String, Service>,
    open: BTreeMap<Key, bool>,
    pending: BTreeMap<Key, Pending>,
    /// Since when we are connected to the broker.
    connected: Option<Time>,
}

/// One look at a tag that has a value.
struct Look<'a> {
    at: Time,
    known: Time,
    live: bool,
    /// Whether nobody knows what it was just before.
    unseen: bool,
    why: Option<&'a str>,
}

impl Watch {
    pub fn new(stored: Stored) -> Self {
        let mut watch = Watch {
            open: stored.open.into_iter().collect(),
            // Whether a service is there is heard again soon enough; that it was
            // not when all of them stopped says nothing.
            pending: stored
                .pending
                .into_iter()
                .filter(|(key, _)| !matches!(key, Key::Service(_)))
                .collect(),
            ..Self::default()
        };
        for (tag, ts, seq) in stored.handled {
            watch.tags.entry(tag).or_default().handled = Some((ts, seq));
        }
        watch
    }

    pub fn connected(&mut self, now: Time) {
        self.connected = Some(now);
    }

    /// Time passed in which nobody could be heard: the computer slept, or its
    /// clock was put forward.
    pub fn slept(&mut self, now: Time) {
        if self.connected.is_some() {
            self.connected = Some(now);
        }
    }

    pub fn disconnected(&mut self) {
        self.connected = None;
    }

    // --- what there is to watch -------------------------------------------

    /// The rules and devices as they are now, the whole of both.
    pub fn configure(
        &mut self,
        rules: Vec<Rule>,
        codes: Vec<CodeTable>,
        devices: Vec<Device>,
        now: Time,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        let before = std::mem::take(&mut self.rules);
        let codes_before = std::mem::take(&mut self.codes);
        self.rules = rules.into_iter().map(|r| (r.id, r)).collect();
        self.codes = codes.into_iter().map(|c| (c.id, c)).collect();
        self.by_tag.clear();
        for r in self.rules.values().filter(|r| r.enabled) {
            if let Some(tag) = &r.tag {
                self.by_tag.entry(tag.clone()).or_default().push(r.id);
            }
        }
        self.devices = devices.into_iter().map(|d| (d.id, d)).collect();

        for (key, why) in self.no_longer_watched(&before) {
            self.end(key, now, Some(&why), &mut out);
        }

        // One that is new or was changed is tried on the value there is.
        let changed: Vec<Rule> = self
            .rules
            .values()
            .filter(|r| r.enabled && r.tag.is_some())
            .filter(|r| {
                let codes = r.code_table_id;
                before.get(&r.id) != Some(r)
                    || codes.is_some_and(|id| codes_before.get(&id) != self.codes.get(&id))
            })
            .cloned()
            .collect();
        for r in changed {
            let was_there = before.contains_key(&r.id);
            if let Some(old) = before.get(&r.id) {
                self.end_what_says_otherwise(old, &codes_before, &r, now, &mut out);
            }
            let look = Look {
                at: now,
                known: now,
                live: true,
                unseen: false,
                why: was_there.then_some("the rule was changed"),
            };
            self.judge(&r, look, &mut out);
        }
        out
    }

    /// An alarm says what the rule said when it began. When it would say
    /// something else now it is a new one, so that whoever is to hear of that
    /// does.
    fn end_what_says_otherwise(
        &mut self,
        old: &Rule,
        codes_before: &HashMap<i64, CodeTable>,
        new: &Rule,
        now: Time,
        out: &mut Vec<Change>,
    ) {
        let tag = new.tag.as_deref().unwrap_or_default();
        // One that would not begin again now stays as it is.
        if !self.tags.get(tag).is_some_and(|t| t.known) {
            return;
        }
        let says = |r: &Rule, codes: &HashMap<i64, CodeTable>, code: i64| {
            let table = r.code_table_id.and_then(|id| codes.get(&id));
            let message = rule::message(r, table, code, &rule::tag_name(tag));
            (message, rule::severity(r, table, code))
        };
        for key in self.keys_of(|id| id == new.id) {
            let Key::Rule { code, .. } = key else {
                continue;
            };
            let differs = says(old, codes_before, code) != says(new, &self.codes, code);
            if differs && self.open.contains_key(&key) {
                self.end(key, now, Some("the rule was changed"), out);
            }
        }
    }

    /// The open and pending alarms nothing asks for any more, and why.
    fn no_longer_watched(&self, before: &BTreeMap<i64, Rule>) -> Vec<(Key, String)> {
        let device = |id: &i64| match self.devices.get(id) {
            None => Some("the device was deleted"),
            Some(d) if !d.enabled => Some("the device was turned off"),
            Some(_) => None,
        };
        self.open
            .keys()
            .chain(self.pending.keys())
            .filter_map(|key| {
                let why = match key {
                    Key::Rule { rule, .. } => match self.rules.get(rule) {
                        None => Some("the rule was deleted"),
                        Some(r) if !r.enabled => Some("the rule was turned off"),
                        Some(r) if before.get(rule).is_some_and(|b| b.tag != r.tag) => {
                            Some("the rule was changed")
                        }
                        Some(r) => r.connection_id.as_ref().and_then(device),
                    },
                    Key::Device(id) => device(id),
                    Key::Service(id) => {
                        let ours = SERVICES.iter().any(|(s, _)| s == id);
                        (!ours && !self.reads_devices(id)).then_some("no device uses it any more")
                    }
                };
                Some((key.clone(), why?.to_string()))
            })
            .collect()
    }

    fn reads_devices(&self, runtime: &str) -> bool {
        self.devices
            .values()
            .any(|d| d.enabled && d.runtime == runtime)
    }

    // --- values ------------------------------------------------------------

    /// A value as it was published.
    pub fn value(&mut self, tag: &str, r: Reading, now: Time) -> Vec<Change> {
        let t = self.tags.entry(tag.to_string()).or_default();
        let order = (r.ts, r.seq);
        // Again, or from before. The newest one is still of use after a
        // start, when only that it was dealt with is known.
        if t.handled
            .is_some_and(|h| order < h || (order == h && t.last.is_some()))
        {
            return Vec::new();
        }
        t.handled = Some(order);
        t.arrived = now;
        t.live = r.read_at.is_some_and(|at| now - at <= LATE);
        t.known = r.good;
        let gap = std::mem::replace(&mut t.gap, !r.good);
        if t.standing.as_ref().is_some_and(|(s, _)| s.ts <= r.ts) {
            t.standing = None;
        }
        if !r.good {
            return Vec::new();
        }
        let (at, live) = (r.ts, t.live);
        let known = r.read_at.unwrap_or(now);
        t.last = Some(r);

        let mut out = Vec::new();
        for id in self.by_tag.get(tag).cloned().unwrap_or_default() {
            let rule = self.rules[&id].clone();
            let look = Look {
                at,
                known,
                live,
                // What comes late has every change in it, also those of a time
                // when nobody here knew the value.
                unseen: gap && live,
                why: None,
            };
            self.judge(&rule, look, &mut out);
        }
        if !out.is_empty() {
            out.push(Change::Handled {
                tag: tag.to_string(),
                ts: order.0,
                seq: order.1,
            });
        }
        out
    }

    /// The broker's copy of a tag, handed over with a subscription. `queued`
    /// says that the broker kept a queue for us, which may hold older ones that
    /// have to come first.
    pub fn standing(&mut self, tag: &str, r: Reading, queued: bool, now: Time) -> Vec<Change> {
        let t = self.tags.entry(tag.to_string()).or_default();
        if queued && t.handled != Some((r.ts, r.seq)) {
            t.standing = Some((r, now));
            return Vec::new();
        }
        self.value(tag, r, now)
    }

    /// Nothing publishes this tag any more.
    pub fn cleared(&mut self, tag: &str, now: Time) -> Vec<Change> {
        self.tags.remove(tag);
        let mut out = Vec::new();
        let rules = self.by_tag.get(tag).cloned().unwrap_or_default();
        for key in self.keys_of(|r| rules.contains(&r)) {
            self.end(key, now, Some("the tag is gone"), &mut out);
        }
        out
    }

    fn keys_of(&self, rule: impl Fn(i64) -> bool) -> Vec<Key> {
        self.open
            .keys()
            .chain(self.pending.keys())
            .filter(|key| matches!(key, Key::Rule { rule: id, .. } if rule(*id)))
            .cloned()
            .collect()
    }

    /// Tries a rule on the value its tag has.
    fn judge(&mut self, r: &Rule, look: Look, out: &mut Vec<Change>) {
        let Some(tag) = r.tag.as_deref() else { return };
        let Some(t) = self.tags.get(tag).filter(|t| t.known) else {
            return;
        };
        let Some(last) = t.last.clone() else { return };
        let codes_of = |keys: Vec<&Key>| -> BTreeSet<i64> {
            let ours = |key: &&Key| matches!(key, Key::Rule { rule, .. } if *rule == r.id);
            keys.into_iter()
                .filter(ours)
                .map(|key| match key {
                    Key::Rule { code, .. } => *code,
                    _ => 0,
                })
                .collect()
        };
        let open = codes_of(self.open.keys().collect());
        let pending = codes_of(self.pending.keys().collect());
        let table = r.code_table_id.and_then(|id| self.codes.get(&id));
        let wrong = rule::wrong(r, table, &last.value, &open);
        let delay = Duration::seconds(r.delay_s.max(0));
        let key = |code: &i64| Key::Rule {
            rule: r.id,
            code: *code,
        };

        // What is over goes first: a code word that changes from one code to
        // another ends one alarm and begins the next.
        for code in open.difference(&wrong) {
            self.end(key(code), look.at, look.why, out);
        }
        for code in pending.difference(&wrong) {
            let Some(p) = self.pending.get(&key(code)).cloned() else {
                continue;
            };
            // Values come when they change, so it was wrong until now.
            if look.why.is_none() && !look.unseen && look.at - p.since >= delay {
                self.begin(r, *code, p, !look.live, out);
                if look.live {
                    self.announce(key(code), out);
                }
            }
            self.end(key(code), look.at, look.why, out);
        }
        for code in &wrong {
            let key = key(code);
            if self.open.contains_key(&key) {
                if look.live {
                    self.announce(key, out);
                }
                continue;
            }
            let first = Pending {
                since: look.at,
                known: look.known,
                value: Some(last.value.clone()),
            };
            let p = self.pending.get(&key).cloned().unwrap_or(first);
            if look.at - p.since >= delay {
                self.begin(r, *code, p, !look.live, out);
                if look.live {
                    self.announce(key, out);
                }
            } else if !self.pending.contains_key(&key) {
                self.wait(key, p, out);
            }
        }
    }

    // --- health ------------------------------------------------------------

    /// What a service says about itself and the devices it reads. A message
    /// the broker held back for us counts for the time it was sent at.
    ///
    /// That a service is gone may be the broker's word for it, which was written
    /// when that service connected. So it is gone since it was last heard, or as
    /// of now when it never was, and not since a time when nobody could be heard.
    pub fn health(&mut self, service: &str, mut h: Health, now: Time) -> Vec<Change> {
        let known = self.services.get(service);
        let before = known.and_then(|s| s.health.as_ref()).map(|h| h.ts);
        if h.status == HealthStatus::Offline {
            h.ts = before
                .map_or(now, |ts| ts.max(h.ts))
                .max(self.connected.unwrap_or(now));
        }
        if before.is_some_and(|ts| h.ts < ts) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.is_watched(service) {
            let gone = (h.status == HealthStatus::Offline).then_some(h.ts);
            self.look_at_service(service, gone, h.ts, now, &mut out);
        }
        if h.status == HealthStatus::Online {
            self.look_at_devices(service, &h, now, &mut out);
        }
        self.services.insert(
            service.to_string(),
            Service {
                health: Some(h),
                arrived: now,
                standing: None,
            },
        );
        out
    }

    /// The broker's copy of a health message. See [`Watch::standing`].
    pub fn standing_health(
        &mut self,
        service: &str,
        h: Health,
        queued: bool,
        now: Time,
    ) -> Vec<Change> {
        if !queued {
            return self.health(service, h, now);
        }
        let s = self.services.entry(service.to_string()).or_insert(Service {
            health: None,
            arrived: now,
            standing: None,
        });
        s.standing = Some((h, now));
        Vec::new()
    }

    fn is_watched(&self, service: &str) -> bool {
        SERVICES.iter().any(|(s, _)| *s == service) || self.reads_devices(service)
    }

    /// `gone` is since when, if it is.
    fn look_at_service(
        &mut self,
        id: &str,
        gone: Option<Time>,
        at: Time,
        now: Time,
        out: &mut Vec<Change>,
    ) {
        let key = Key::Service(id.to_string());
        let message = SERVICES
            .iter()
            .find(|(s, _)| *s == id)
            .map(|(_, m)| m.to_string())
            .unwrap_or_else(|| format!("The service that reads the devices ({id}) is not running: their values are not updated"));
        let alarm = |since| Alarm {
            rule: None,
            about: About::Service,
            subject: id.to_string(),
            device: None,
            severity: Severity::Critical,
            message: message.clone(),
            value: None,
            unit: None,
            began_at: since,
            late: now - at > LATE,
        };
        self.state(key, gone, at, GONE, now, alarm, out);
    }

    fn look_at_devices(&mut self, runtime: &str, h: &Health, now: Time, out: &mut Vec<Change>) {
        let devices: Vec<Device> = self
            .devices
            .values()
            .filter(|d| d.enabled && d.runtime == runtime)
            .cloned()
            .collect();
        for d in devices {
            // One it does not speak of has not been given to it yet, or has
            // nothing to read.
            let Some(source) = h.sources.get(d.key.as_str()) else {
                continue;
            };
            let about = |rule, severity, message, began_at| Alarm {
                rule,
                about: About::Device,
                subject: d.name.clone(),
                device: Some(d.id),
                severity,
                message,
                value: None,
                unit: None,
                began_at,
                late: now - h.ts > LATE,
            };
            let error = source.error.as_ref().map(|e| rule::away(e));
            let message = match error {
                Some(why) => format!("{} is not connected: {why}", d.name),
                None => format!("{} is not connected", d.name),
            };
            let gone = (!source.connected).then_some(source.since);
            // Connected since then; not connected as of now.
            let at = if source.connected { source.since } else { h.ts };
            self.state(
                Key::Device(d.id),
                gone,
                at,
                GONE,
                now,
                |since| about(None, Severity::Critical, message.clone(), since),
                out,
            );
            if !source.connected {
                continue;
            }
            let silent: Vec<Rule> = self
                .rules
                .values()
                .filter(|r| r.enabled && r.kind == Kind::NoData && r.connection_id == Some(d.id))
                .cloned()
                .collect();
            for r in silent {
                let last = source
                    .last_value
                    .map_or(source.since, |v| v.max(source.since));
                let limit = Duration::seconds(r.delay_s);
                let is_silent = h.ts - last >= limit;
                self.state(
                    Key::Rule {
                        rule: r.id,
                        code: 0,
                    },
                    is_silent.then_some(last),
                    if is_silent { h.ts } else { last },
                    limit,
                    now,
                    |since| {
                        let message = rule::message(&r, None, 0, &d.name);
                        about(Some(r.id), r.severity, message, since)
                    },
                    out,
                );
            }
        }
    }

    /// One thing that is wrong since `gone`, or is not, as of `at`.
    #[allow(clippy::too_many_arguments)]
    fn state(
        &mut self,
        key: Key,
        gone: Option<Time>,
        at: Time,
        limit: Duration,
        now: Time,
        alarm: impl Fn(Time) -> Alarm,
        out: &mut Vec<Change>,
    ) {
        let live = now - at <= LATE;
        let pending = self.pending.get(&key).cloned();
        let since = gone.or(pending.as_ref().map(|p| p.since));
        let Some(since) = since.filter(|_| !self.open.contains_key(&key)) else {
            match gone {
                None => self.end(key, at, None, out),
                Some(_) if live => self.announce(key, out),
                Some(_) => {}
            }
            return;
        };
        if at - since >= limit {
            self.open_up(key.clone(), alarm(since), out);
            if live {
                self.announce(key.clone(), out);
            }
        } else if gone.is_some() && pending.is_none() {
            let p = Pending {
                since,
                known: now,
                value: None,
            };
            self.wait(key.clone(), p, out);
        }
        if gone.is_none() {
            self.end(key, at, None, out);
        }
    }

    // --- time --------------------------------------------------------------

    /// What follows from nothing having arrived. Called about once a second,
    /// and only when everything that did arrive has been dealt with.
    pub fn tick(&mut self, now: Time) -> Vec<Change> {
        let Some(connected) = self.connected.filter(|at| now - *at >= SETTLE) else {
            return Vec::new();
        };
        let mut out = Vec::new();

        let waited: Vec<String> = self
            .tags
            .iter()
            .filter(|(_, t)| {
                t.standing
                    .as_ref()
                    .is_some_and(|(_, at)| now - *at.max(&t.arrived) >= QUIET)
            })
            .map(|(tag, _)| tag.clone())
            .collect();
        for tag in waited {
            let standing = self.tags.get_mut(&tag).and_then(|t| t.standing.take());
            if let Some((r, _)) = standing {
                out.extend(self.value(&tag, r, now));
            }
        }
        let waited: Vec<String> = self
            .services
            .iter()
            .filter(|(_, s)| {
                s.standing
                    .as_ref()
                    .is_some_and(|(_, at)| now - *at.max(&s.arrived) >= QUIET)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in waited {
            let standing = self.services.get_mut(&id).and_then(|s| s.standing.take());
            if let Some((h, _)) = standing {
                out.extend(self.health(&id, h, now));
            }
        }

        self.silent_services(connected, now, &mut out);
        // The devices of a runtime that is gone, and every tag while the
        // engine is, are not known; what is known about them stays.
        if self.is_gone(ENGINE) {
            return out;
        }
        self.held_long_enough(now, &mut out);
        self.still_on(now, &mut out);
        out
    }

    fn is_gone(&self, service: &str) -> bool {
        let key = Key::Service(service.to_string());
        let says_so = self.services.get(service).and_then(|s| s.health.as_ref());
        self.open.contains_key(&key) || says_so.is_some_and(|h| h.status == HealthStatus::Offline)
    }

    /// Services that said they were going, or stopped saying anything.
    fn silent_services(&mut self, connected: Time, now: Time, out: &mut Vec<Change>) {
        let runtimes = self.devices.values().filter(|d| d.enabled);
        let mut ids: BTreeSet<String> = runtimes.map(|d| d.runtime.clone()).collect();
        let ours = |id: &&String| SERVICES.iter().any(|(s, _)| s == *id);
        ids.extend(self.services.keys().filter(ours).cloned());
        for id in ids {
            let s = self.services.get(&id);
            let health = s.and_then(|s| s.health.as_ref());
            let gone = match health {
                Some(h) if h.status == HealthStatus::Offline => Some(h.ts),
                _ => {
                    let heard = s.map_or(connected, |s| s.arrived.max(connected));
                    (now - heard >= GONE).then_some(health.map_or(heard, |h| h.ts))
                }
            };
            if gone.is_some() {
                self.look_at_service(&id, gone, now, now, out);
            }
        }
    }

    /// Alarms with a delay whose value has not changed since.
    fn held_long_enough(&mut self, now: Time, out: &mut Vec<Change>) {
        let waiting: Vec<(Key, Pending)> = self
            .pending
            .iter()
            .map(|(key, p)| (key.clone(), p.clone()))
            .collect();
        for (key, p) in waiting {
            let Key::Rule { rule, code } = key else {
                continue;
            };
            let Some(r) = self.rules.get(&rule).cloned() else {
                continue;
            };
            if now - p.known >= Duration::seconds(r.delay_s) && self.tag_is_current(&r, now) {
                self.begin(&r, code, p, false, out);
                self.announce(key, out);
            }
        }
    }

    /// Alarms that arrived late and are not over.
    fn still_on(&mut self, now: Time, out: &mut Vec<Change>) {
        let quiet: Vec<Key> = self
            .open
            .iter()
            .filter(|(_, announced)| !**announced)
            .map(|(key, _)| key.clone())
            .collect();
        for key in quiet {
            let Key::Rule { rule, .. } = key else {
                continue;
            };
            let Some(r) = self.rules.get(&rule).cloned() else {
                continue;
            };
            if self.tag_is_current(&r, now) {
                self.announce(key, out);
            }
        }
    }

    fn tag_is_current(&self, r: &Rule, now: Time) -> bool {
        let tag = r.tag.as_deref().and_then(|tag| self.tags.get(tag));
        tag.is_some_and(|t| t.up_to_date(now))
    }

    // --- the changes -------------------------------------------------------

    fn wait(&mut self, key: Key, pending: Pending, out: &mut Vec<Change>) {
        self.pending.insert(key.clone(), pending.clone());
        out.push(Change::Pending { key, pending });
    }

    fn begin(&mut self, r: &Rule, code: i64, p: Pending, late: bool, out: &mut Vec<Change>) {
        let Some(tag) = r.tag.clone() else { return };
        let table = r.code_table_id.and_then(|id| self.codes.get(&id));
        let last = self.tags.get(&tag).and_then(|t| t.last.as_ref());
        let alarm = Alarm {
            rule: Some(r.id),
            about: About::Tag,
            device: None,
            severity: rule::severity(r, table, code),
            message: rule::message(r, table, code, &rule::tag_name(&tag)),
            unit: last.and_then(|l| l.unit.clone()),
            value: p.value,
            began_at: p.since,
            late,
            subject: tag,
        };
        self.open_up(Key::Rule { rule: r.id, code }, alarm, out);
    }

    fn open_up(&mut self, key: Key, alarm: Alarm, out: &mut Vec<Change>) {
        if self.pending.remove(&key).is_some() {
            out.push(Change::NotPending(key.clone()));
        }
        self.open.insert(key.clone(), false);
        out.push(Change::Began(key, alarm));
    }

    fn announce(&mut self, key: Key, out: &mut Vec<Change>) {
        if let Some(announced) = self.open.get_mut(&key).filter(|announced| !**announced) {
            *announced = true;
            out.push(Change::Announce(key));
        }
    }

    /// Ends an alarm, or the wait for one.
    fn end(&mut self, key: Key, at: Time, why: Option<&str>, out: &mut Vec<Change>) {
        if self.pending.remove(&key).is_some() {
            out.push(Change::NotPending(key.clone()));
        }
        if self.open.remove(&key).is_some() {
            out.push(Change::Ended {
                key,
                at,
                why: why.map(str::to_string),
            });
        }
    }
}
