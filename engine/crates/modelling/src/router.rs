//! The router: every cross-module seam of the engine in one place, as a pure
//! function of the messages it is fed and the clock it is handed.
//!
//! Nothing here touches a broker or a database. The service feeds it raw
//! messages, gateway health, gateway metrics and replayed rows, and publishes
//! what comes back, which is what lets almost all of the engine be tested with
//! no infrastructure at all.
//!
//! It owns the things no single module could:
//!
//! - the **windows map**, and so which window a sample belongs to, by its
//!   *event* time and not by which window happens to be open;
//! - the **state a window begins in**, carried across a boundary, so a window
//!   that opens mid-state counts from its start;
//! - **closing and sealing**, which are different events. A window *closes*
//!   when it is computed and published (the watermark passed its end, or the
//!   quiet fallback). Its accumulator is kept, and late data *reopens* it: it
//!   is recomputed and republished with a new `seq`. It is *sealed* only at
//!   [`Config::lateness_horizon`], when the accumulator is discarded to bound
//!   memory and later data is counted and dropped. A republish goes through the
//!   same gate as a close, so a draining gateway yields one revision, not one
//!   per message. A retained KPI topic holds the newest window, so reopening an
//!   older one than the newest published is dropped by the publisher's
//!   drop-if-older, as designed;
//! - the **draining signal** and how long a reading of it is believed;
//! - **replay**: one leg per source, each from its own watermark, with
//!   publishing suppressed.

//!
//! # Replay: one `from`, a per-source watermark
//!
//! `replay` takes a single `from`, and a [`Watermark`] is a map. The minimum
//! re-reads the faster sources' rows into rule and window state that already
//! holds them (a counter reading older than the rule's last reads as a reset,
//! and the newer one that follows then counts all over again). The maximum
//! loses the slower sources' rows outright. This takes neither: one
//! [`ReplayLeg`] per source, each from the watermark that source had reached.
//! A source the checkpoint never saw takes the oldest watermark, since nothing
//! of it was ever folded; and each model skips any row at or before its own
//! watermark for the source, so a leg read for one model cannot feed another
//! what it already folded.
//!
//! What it costs: one query per source rather than one in all, so a model with
//! many sources reads the same `samples` range several times over. Two
//! behaviours are inherent to a watermark in event time and are documented
//! here rather than left to be discovered:
//!
//! - The watermark is exclusive. A checkpoint that falls between two topics of
//!   one source stamped with the same instant loses the later one.
//! - A row that reaches `samples` with an event time older than the watermark
//!   (a late arrival the historian stored after the checkpoint was taken) is
//!   never read, because the leg starts after it.
//!
//! Replay also does not seal: a window is sealed and published only once
//! publishing is on, so replayed data is never dropped as late and nothing
//! already announced is announced again. What the replay rebuilt and the engine
//! missed sealing while it was down is sealed by the first tick afterwards.
//! A row for a window the checkpoint says was already sealed cannot be folded
//! into a number nobody has the rest of; it is counted as late, as it would be
//! live.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Duration, Utc};
use contracts::health::{Health, HealthStatus};
use contracts::metrics::Metrics as GatewayMetrics;
use serde_json::Value as Json;

use crate::broker::SERVICE;
use crate::checkpoint::Checkpoint;
use crate::kpi::{self, WindowAccum};
use crate::metrics::{Id, Metrics};
use crate::model::{
    published_paths, AttrId, AttrKind, Attribute, GatewayId, Kpi, KpiId, KpiInput, Model, RuleId,
    SourceId, Value,
};
use crate::publish::{self, Message, Publisher, Unmapped};
use crate::replay::{row_to_sample, StoredRow};
use crate::rule::{self, Emission, RuleState};
use crate::stale::{self, StaleState};
use crate::transform::{self, Quality, Sample};
use crate::window::{
    self, advance, note_buffer_depth, note_source_state, sealable, window_for, window_span,
    Watermark, WindowKey,
};

/// What the router needs that a model does not carry.
#[derive(Debug, Clone)]
pub struct Config {
    /// How long a connected source may publish nothing before it stops holding
    /// a window open. The model carries no sampling interval, so this is
    /// [`window::idle_timeout_for`] of a one-minute interval: raw publishing is
    /// change-of-value, and a source can be quiet for minutes without being
    /// gone. A source that is gone says so through `connected` on its
    /// gateway's health, which does not wait for this.
    ///
    /// The 60 s interval is a guess, not a measurement: nothing in the model
    /// says how fast its sources are sampled. A source that dies without its
    /// gateway noticing holds windows open this long.
    pub idle_after: Duration,
    /// How long a non-zero `buffer_depth` is believed without being refreshed.
    /// A gateway reports every ten seconds, so three missed reports means it is
    /// no longer reporting. Without a bound a gateway that reported a backlog
    /// and then died would block every window of its models for good, with
    /// nothing in the log.
    pub drain_stale_after: Duration,
    /// The sealing fallback for a model that sets none. It decides when a
    /// window *closes*: is computed and published.
    pub default_fallback: Duration,
    /// How long after a window's end its accumulator is kept. Closing and
    /// sealing are different events. A closed window keeps its accumulator, and
    /// a sample that arrives for it reopens it: refold, recompute, republish
    /// with a new `seq`, so a revision is visible and not silent. Only past this
    /// horizon is the accumulator discarded and later data counted and dropped,
    /// and that is all the horizon is for: it bounds memory. It must be longer
    /// than the longest outage worth recovering from; 26 hours is a shift of
    /// margin over the day a gateway might be buffering.
    pub lateness_horizon: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            idle_after: window::idle_timeout_for(Duration::seconds(60)),
            drain_stale_after: Duration::seconds(30),
            default_fallback: window::DEFAULT_FALLBACK,
            lateness_horizon: Duration::hours(26),
        }
    }
}

/// One source's share of the start-up replay.
///
/// `replay` takes a single `from`, but a watermark is a per-source map. The
/// minimum would re-read the faster sources' rows into rule and window state
/// that already holds them, and double-count; the maximum would lose the
/// slower sources' rows outright. So there is one leg per source, each from
/// the watermark that source had reached, reading only that source's topics.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayLeg {
    pub model: String,
    pub source: SourceId,
    pub from: DateTime<Utc>,
    pub topics: Vec<String>,
}

/// How much of what happened during a restart is published after it. Beyond
/// that the oldest goes, which leaves every topic its newest value.
const HELD_LIMIT: usize = 100_000;

/// What becomes of a state or an event.
#[derive(Clone, Copy, PartialEq)]
enum Say {
    Now,
    /// After the replay, with everything else and in its order: the engine
    /// was away when it happened, and nobody has been told.
    InOrder,
    /// After the replay, and only the newest state. Of what came before,
    /// nothing says whether it was ever announced, and it may be months of it.
    Newest,
}

struct HeldState {
    value: Value,
    quality: Quality,
    ts: DateTime<Utc>,
    read_at: DateTime<Utc>,
}

enum Held {
    State(AttrId, HeldState),
    Event {
        attr: AttrId,
        emission: Emission,
        read_at: DateTime<Utc>,
    },
}

/// Everything one model remembers.
struct ModelState {
    model: Model,
    /// The model's KPIs, shared so a sample can walk them while the windows
    /// they accumulate into are being mutated.
    kpis: Arc<Vec<Kpi>>,
    fallback: Duration,
    /// See [`Config::lateness_horizon`].
    horizon: Duration,
    gateways: HashSet<GatewayId>,
    stale: StaleState,
    watermark: Watermark,
    /// When each gateway's depth was last heard, or assumed.
    depth_at: HashMap<GatewayId, DateTime<Utc>>,
    publisher: Publisher,
    rules: HashMap<RuleId, RuleState>,
    rules_by_attr: HashMap<AttrId, Vec<usize>>,
    /// One accumulator per KPI, per open window.
    windows: HashMap<WindowKey, HashMap<KpiId, WindowAccum>>,
    /// Windows already computed and published. Their accumulators are kept
    /// until the lateness horizon, so late data can reopen them.
    closed: HashSet<WindowKey>,
    /// Closed windows that have taken data since, to be republished.
    dirty: HashSet<WindowKey>,
    /// Everything before this instant has been closed. Closing is monotone in
    /// window order, so one instant describes the whole closed prefix. A sample
    /// before it whose window has no accumulator was sealed, and is dropped.
    closed_until: Option<DateTime<Utc>>,
    /// The latest value of each attribute and when it was stamped: what a
    /// window that opens later begins in.
    carry: HashMap<AttrId, (Value, DateTime<Utc>)>,
    /// What the checkpoint this model restored from had already folded, per
    /// source. A replay leg for another model's older watermark must not
    /// re-feed these rows.
    replay_floor: HashMap<SourceId, DateTime<Utc>>,
    /// The newest `(event time, seq)` the replay folded per attribute. The
    /// broker's persistent session may deliver the same messages again once
    /// the live stream starts; a counter rule would count them twice, because
    /// an older reading reads as a reset and re-seeds the rule.
    replayed_until: HashMap<AttrId, (DateTime<Utc>, i64)>,
    /// The latest state seen while publishing was off, published once it is
    /// on, so a change that happened during a replay reaches the retained
    /// topic instead of waiting for the next change.
    pending_state: HashMap<AttrId, HeldState>,
    /// What happened while the engine was away, in order.
    held: VecDeque<Held>,
    /// Whether a retained reading is said again even when it is what was last
    /// published. True after a connection, when the broker may have lost the
    /// tree. False after [`Router::adopt`], which asks for every retained
    /// reading on behalf of the lines it added.
    repeat_retained: bool,
}

impl ModelState {
    fn new(model: Model, restored: Option<&Checkpoint>, config: &Config) -> Self {
        let fallback = model
            .sealing_fallback_s
            .and_then(|s| Duration::try_milliseconds((s * 1000.0) as i64))
            .filter(|d| *d > Duration::zero())
            .unwrap_or(config.default_fallback);
        let gateways = model.attributes.iter().map(|a| a.gateway_id()).collect();
        let stale = StaleState::new(&model.attributes);
        let mut rules_by_attr: HashMap<AttrId, Vec<usize>> = HashMap::new();
        for (i, r) in model.rules.iter().enumerate() {
            rules_by_attr.entry(r.attr).or_default().push(i);
        }

        let mut state = ModelState {
            horizon: config.lateness_horizon,
            kpis: Arc::new(model.kpis.clone()),
            model,
            fallback,
            gateways,
            stale,
            watermark: Watermark::default(),
            depth_at: HashMap::new(),
            publisher: Publisher::default(),
            rules: HashMap::new(),
            rules_by_attr,
            windows: HashMap::new(),
            closed: HashSet::new(),
            dirty: HashSet::new(),
            closed_until: None,
            carry: HashMap::new(),
            replay_floor: HashMap::new(),
            replayed_until: HashMap::new(),
            pending_state: HashMap::new(),
            held: VecDeque::new(),
            repeat_retained: true,
        };
        if let Some(cp) = restored {
            state.restore(cp);
        }
        state
    }

    fn restore(&mut self, cp: &Checkpoint) {
        self.watermark = cp.watermark.clone();
        // Neither of these survives a restart, because the thing they describe
        // does not. A gateway that was draining when the checkpoint was taken
        // is not necessarily draining now, and the engine re-asks (every
        // gateway is held until it reports), where a restored flag would block
        // sealing until something cleared it. Health is retained, so the
        // disconnected set is corrected the moment the engine subscribes.
        self.watermark.draining.clear();
        self.watermark.disconnected.clear();
        self.replay_floor = cp.watermark.per_source.clone();
        self.publisher = cp.publisher();
        self.rules = cp.rules.clone();
        self.windows = cp.windows.clone();

        // The window a restart opens in is whatever the plant was doing before
        // it, and the last published value is the only memory of that.
        for a in &self.model.attributes {
            if let (Some(v), Some(ts)) = (cp.last_value.get(&a.path), cp.last_ts.get(&a.path)) {
                if *v != Value::Null {
                    self.carry.insert(a.id, (v.clone(), *ts));
                }
            }
        }

        // What was published is what was sealed: a KPI is published exactly
        // once, when its window seals, and `last_window` remembers the newest.
        self.closed_until = cp
            .last_window
            .values()
            .filter_map(|w| window_span(&self.model.shifts, w))
            .map(|(_, end)| end)
            .max();
        self.dirty = cp.reopened.clone();
        // A restored window that ends before that was closed, and may reopen.
        if let Some(until) = self.closed_until {
            for key in self.windows.keys() {
                if window_span(&self.model.shifts, key).is_some_and(|(_, end)| end <= until) {
                    self.closed.insert(key.clone());
                }
            }
        }
    }

    fn attr(&self, id: AttrId) -> Option<&Attribute> {
        self.model.attribute(id)
    }

    /// The replay legs this model's restored checkpoint calls for.
    fn legs(&self) -> Vec<ReplayLeg> {
        let Some(oldest) = self.replay_floor.values().min().copied() else {
            return Vec::new();
        };
        let mut by_source: HashMap<&str, Vec<String>> = HashMap::new();
        for a in &self.model.attributes {
            let topics = by_source.entry(a.source.as_str()).or_default();
            if !topics.contains(&a.raw_topic) {
                topics.push(a.raw_topic.clone());
            }
        }
        let mut legs: Vec<ReplayLeg> = by_source
            .into_iter()
            .map(|(source, topics)| {
                let source = SourceId(source.to_string());
                ReplayLeg {
                    model: self.model.revision.clone(),
                    // A source the checkpoint never saw was never folded, so
                    // re-reading it cannot double-count; the oldest watermark
                    // bounds how far back that goes.
                    from: self.replay_floor.get(&source).copied().unwrap_or(oldest),
                    source,
                    topics,
                }
            })
            .collect();
        legs.sort_by(|a, b| a.source.cmp(&b.source));
        legs
    }

    /// Opens the window `key` if it is not open, seeding every state-measuring
    /// KPI with what its attribute was doing when the window began.
    fn ensure_window(&mut self, key: &WindowKey) {
        self.open_window(key, false);
    }

    /// Opens `key` if it is not open. With `only_seeded` it opens it only if
    /// some KPI begins the window in a carried-in state, and keeps only those
    /// KPIs' accumulators: a window with no samples and no state carried into
    /// it has no basis for a number. Returns whether the window exists.
    fn open_window(&mut self, key: &WindowKey, only_seeded: bool) -> bool {
        if self.windows.contains_key(key) {
            return true;
        }
        let start = window_span(&self.model.shifts, key).map(|(s, _)| s);
        let kpis = Arc::clone(&self.kpis);
        let mut accums = HashMap::with_capacity(kpis.len());
        let mut seeded = false;
        for k in kpis.iter() {
            let mut acc = WindowAccum::default();
            if let (Some(start), Some(KpiInput::Attr { attr, .. })) = (start, k.inputs.first()) {
                // Only a value stamped before the window began says what it
                // began in. One stamped inside it, from a sample that arrived
                // out of order, says nothing about the start.
                if let Some((v, at)) = self.carry.get(attr) {
                    if *at < start {
                        kpi::fold_attr(&mut acc, k, *attr, v, start, Quality::Good);
                        seeded = true;
                        accums.insert(k.id, acc);
                        continue;
                    }
                }
            }
            if !only_seeded {
                accums.insert(k.id, acc);
            }
        }
        if only_seeded && !seeded {
            return false;
        }
        self.windows.insert(key.clone(), accums);
        true
    }

    /// Opens the windows between the last one known and `now` that begin in a
    /// carried-in state. Raw publishing is change-of-value, so a state that
    /// holds for a whole shift produces no sample in it; without this a pump
    /// that ran all shift would publish no uptime at all. A window nothing was
    /// carried into stays unopened.
    fn materialize(&mut self, now: DateTime<Utc>) {
        const MAX_PER_TICK: usize = 400;
        let cal = &self.model.shifts;
        let known = self
            .windows
            .keys()
            .filter_map(|k| window_span(cal, k))
            .map(|(_, end)| end)
            .chain(self.closed_until)
            .max();
        let Some(mut at) = known else { return };
        for _ in 0..MAX_PER_TICK {
            if at > now {
                return;
            }
            let key = window_for(&self.model.shifts, at);
            let Some((start, end)) = window_span(&self.model.shifts, &key) else {
                return;
            };
            if start > now {
                return;
            }
            self.open_window(&key, true);
            at = end;
        }
    }

    /// Folds one sample through state, rules and windows. `emit` is false for
    /// a replay, which rebuilds state and publishes nothing.
    fn ingest(
        &mut self,
        attr_id: AttrId,
        sample: &Sample,
        seq: i64,
        mode: Mode,
        now: DateTime<Utc>,
        metrics: &Metrics,
    ) -> Vec<Message> {
        let Some(attr) = self.attr(attr_id).cloned() else {
            return Vec::new();
        };
        let say = match mode {
            Mode::Live { publishing: true } | Mode::Retained { publishing: true } => Say::Now,
            // Read from where this source's checkpoint ended.
            Mode::Replay if self.replay_floor.contains_key(&attr.source_id()) => Say::InOrder,
            _ => Say::Newest,
        };
        let mut out = Vec::new();

        // A retained delivery is the broker saying what the topic holds now,
        // handed over when a subscription is made. On a reconnect it arrives
        // ahead of the persistent session's backlog and is the newest reading
        // there is, so letting it into the rules or the watermark would make
        // every reading of the backlog "older than the newest seen" and the
        // whole of an outage's data would be skipped. It says what the state
        // is, and that is all it is used for: drop-if-older keeps it off a
        // newer value, and the backlog, which carries the true sequence, is
        // what the rules, windows and watermark are fed.
        if matches!(mode, Mode::Retained { .. }) {
            let ts = sample.ts.min(now);
            let published = &self.publisher;
            if !self.repeat_retained
                && published.last_ts.get(&attr.path) == Some(&ts)
                && published.last_value.get(&attr.path) == Some(&sample.value)
            {
                return out;
            }
            // A live reading is evidence that its gateway is there. This is
            // not: the broker holds it however long the gateway has been gone.
            let quality = match sample.quality {
                Quality::Good => self.stale.quality(&attr),
                worse => worse,
            };
            let sample = Sample {
                ts,
                quality,
                ..sample.clone()
            };
            let rev = self.model.revision.clone();
            self.publish_state(&attr, &sample, say, &rev, metrics, &mut out);
            return out;
        }

        // The overlap between a replay and the live stream, read once.
        if matches!(mode, Mode::Live { .. }) {
            if let Some(until) = self.replayed_until.get(&attr_id) {
                if (sample.ts, seq) <= *until {
                    metrics.inc(Id::DuplicatesDropped);
                    return out;
                }
            }
        }

        let before = self.watermark.future_timestamps_total;
        advance(&mut self.watermark, &attr.source_id(), sample.ts, now);
        metrics.add(
            Id::FutureTimestamps,
            self.watermark.future_timestamps_total - before,
        );

        // Event time is never allowed past wall clock, for the window and the
        // published stamp as much as for the watermark.
        let ts = sample.ts.min(now);
        let sample = Sample {
            ts,
            ..sample.clone()
        };
        let rev = self.model.revision.clone();

        let key = window_for(&self.model.shifts, ts);
        // Sealed: closed, and its accumulator already discarded at the
        // lateness horizon. A closed window that is still held is not late: it
        // reopens below.
        //
        // Sealed is a matter of age, the same test the horizon sweep uses to
        // discard accumulators, and not of whether an accumulator is missing:
        // a window nothing was ever recorded in (no sample, no state carried
        // in -- a source with no history before an outage) has none either, and
        // is still within the horizon, so late data opens it.
        let span = window_span(&self.model.shifts, &key);
        let sealed = !self.windows.contains_key(&key)
            && span.is_some_and(|(_, end)| now - end >= self.horizon);
        if sealed {
            // Nothing is left to fold into, and a number computed from the
            // late sample alone would be wrong. It is counted, and the state
            // still gets its chance: drop-if-older keeps an old value off a
            // newer retained one, and keeps a genuinely newer one that merely
            // arrived late.
            metrics.inc(Id::LateDropped);
            self.publish_state(&attr, &sample, say, &rev, metrics, &mut out);
            return out;
        }

        self.publish_state(&attr, &sample, say, &rev, metrics, &mut out);

        self.ensure_window(&key);
        if span.is_some_and(|(_, end)| self.closed_until.is_some_and(|u| end <= u)) {
            // A window behind the closed frontier has been published, or
            // passed over: either way what it now takes is a revision.
            self.closed.insert(key.clone());
        }
        if self.closed.contains(&key) {
            // Data for a window already published: it is recomputed and
            // republished by the next tick, with a new `seq`.
            self.dirty.insert(key.clone());
        }
        // A reading older than the newest this attribute has produced cannot
        // go through a rule: the rule's last value has moved on.
        let out_of_order = self.carry.get(&attr_id).is_some_and(|(_, at)| ts < *at);
        if out_of_order {
            metrics.inc(Id::OutOfOrder);
        }

        // Window state first, from the carried value, then the sample.
        let kpis = Arc::clone(&self.kpis);
        if let Some(accums) = self.windows.get_mut(&key) {
            for k in kpis.iter() {
                if let Some(acc) = accums.get_mut(&k.id) {
                    kpi::fold_attr(acc, k, attr_id, &sample.value, ts, sample.quality);
                }
            }
        }

        for ri in self
            .rules_by_attr
            .get(&attr_id)
            .filter(|_| !out_of_order)
            .cloned()
            .unwrap_or_default()
        {
            let rule = self.model.rules[ri].clone();
            let state = self.rules.entry(rule.id).or_default();
            for e in rule::evaluate(&rule, state, &sample) {
                match say {
                    Say::Now => out.push(publish::event_message(
                        &mut self.publisher,
                        &self.model.root,
                        &e,
                        sample.read_at,
                        &attr.raw_topic,
                        &rev,
                    )),
                    Say::InOrder => self.hold(
                        Held::Event {
                            attr: attr_id,
                            emission: e.clone(),
                            read_at: sample.read_at,
                        },
                        metrics,
                    ),
                    Say::Newest => {}
                }
                let ekey = window::window_for_emission(&self.model.shifts, &e);
                self.ensure_window(&ekey);
                if let Some(accums) = self.windows.get_mut(&ekey) {
                    for k in kpis.iter() {
                        if let Some(acc) = accums.get_mut(&k.id) {
                            kpi::fold(acc, k, &e);
                        }
                    }
                }
            }
        }

        // Only now, so a window that opened for this sample was seeded with
        // what came before it.
        if sample.quality != Quality::Bad && sample.value != Value::Null {
            let newer = self.carry.get(&attr_id).is_none_or(|(_, at)| ts >= *at);
            if newer {
                self.carry.insert(attr_id, (sample.value.clone(), ts));
            }
        }
        out
    }

    fn publish_state(
        &mut self,
        attr: &Attribute,
        sample: &Sample,
        say: Say,
        rev: &str,
        metrics: &Metrics,
        out: &mut Vec<Message>,
    ) {
        if say == Say::Now {
            out.extend(publish::state_message(
                &mut self.publisher,
                attr,
                &sample.value,
                sample.quality,
                sample.ts,
                Some(sample.read_at),
                rev,
            ));
            return;
        }
        let state = || HeldState {
            value: sample.value.clone(),
            quality: sample.quality,
            ts: sample.ts,
            read_at: sample.read_at,
        };
        if say == Say::InOrder {
            self.hold(Held::State(attr.id, state()), metrics);
        }
        let newest = self.pending_state.get(&attr.id);
        if newest.is_none_or(|n| sample.ts >= n.ts) {
            self.pending_state.insert(attr.id, state());
        }
    }

    fn hold(&mut self, what: Held, metrics: &Metrics) {
        self.held.push_back(what);
        if self.held.len() > HELD_LIMIT {
            self.held.pop_front();
            metrics.inc(Id::ReplayUnpublished);
        }
    }

    /// What was held while publishing was off: first what happened, in order,
    /// and then the newest state of each attribute that is not among it.
    fn release(&mut self) -> Vec<Message> {
        let rev = self.model.revision.clone();
        let mut out = Vec::new();
        for held in std::mem::take(&mut self.held) {
            match held {
                Held::State(id, state) => {
                    let newest = self.pending_state.get(&id);
                    if newest.is_some_and(|n| n.ts <= state.ts) {
                        self.pending_state.remove(&id);
                    }
                    out.extend(self.release_state(id, state, &rev));
                }
                Held::Event {
                    attr,
                    emission,
                    read_at,
                } => {
                    let Some(source) = self.attr(attr).map(|a| a.raw_topic.clone()) else {
                        continue;
                    };
                    out.push(publish::event_message(
                        &mut self.publisher,
                        &self.model.root,
                        &emission,
                        read_at,
                        &source,
                        &rev,
                    ));
                }
            }
        }
        let mut pending: Vec<_> = self.pending_state.drain().collect();
        pending.sort_by_key(|(id, _)| *id);
        for (id, state) in pending {
            out.extend(self.release_state(id, state, &rev));
        }
        out
    }

    fn release_state(&mut self, id: AttrId, state: HeldState, rev: &str) -> Option<Message> {
        let attr = self.attr(id).cloned()?;
        publish::state_message(
            &mut self.publisher,
            &attr,
            &state.value,
            state.quality,
            state.ts,
            Some(state.read_at),
            rev,
        )
    }

    /// Holds this model's windows open until each of its gateways has said
    /// how much it still has buffered.
    fn hold_until_reported(&mut self, now: DateTime<Utc>) {
        for gw in self.gateways.clone() {
            self.watermark.draining.insert(gw.clone());
            self.depth_at.insert(gw, now);
        }
    }

    /// The model's draining set with every reading nobody has refreshed
    /// removed, which stops it blocking.
    fn expire_drain_readings(&mut self, now: DateTime<Utc>, stale_after: Duration) {
        let expired: Vec<GatewayId> = self
            .watermark
            .draining
            .iter()
            .filter(|gw| {
                self.depth_at
                    .get(*gw)
                    .is_none_or(|at| now - *at >= stale_after)
            })
            .cloned()
            .collect();
        for gw in expired {
            tracing::warn!(
                model = %self.model.revision,
                gateway = %gw.0,
                "no buffer_depth report from a gateway last seen draining; \
                 it no longer holds this model's windows"
            );
            note_buffer_depth(&mut self.watermark, &gw, 0);
        }
    }

    /// Closes every window that may be closed and republishes every reopened
    /// one; discards accumulators past the lateness horizon.
    fn seal(&mut self, now: DateTime<Utc>, config: &Config, metrics: &Metrics) -> Vec<Message> {
        self.expire_drain_readings(now, config.drain_stale_after);
        self.materialize(now);

        let mut due: Vec<(DateTime<Utc>, DateTime<Utc>, WindowKey)> = Vec::new();
        let mut orphans = Vec::new();
        for key in self.windows.keys() {
            // Open, or closed and reopened by late data. A closed window that
            // is untouched has nothing new to say.
            if self.closed.contains(key) && !self.dirty.contains(key) {
                continue;
            }
            match window_span(&self.model.shifts, key) {
                Some((start, end)) => due.push((start, end, key.clone())),
                None => orphans.push(key.clone()),
            }
        }
        // A window the calendar no longer describes can never close, and would
        // sit in memory and in every checkpoint for good.
        for key in orphans {
            tracing::error!(model = %self.model.revision, window = ?key,
                "an open window names no window in this model's calendar; dropped");
            self.windows.remove(&key);
        }
        due.sort_by_key(|(start, _, _)| *start);

        let mut out = Vec::new();
        for (_, end, key) in due {
            if !sealable(
                &self.watermark,
                &key,
                &self.model.shifts,
                now,
                config.idle_after,
                self.fallback,
            ) {
                continue;
            }
            let Some(accums) = self.windows.get(&key) else {
                continue;
            };
            for k in self.kpis.iter() {
                let Some(acc) = accums.get(&k.id) else {
                    continue;
                };
                if let Some(v) = kpi::finish(acc, k, &key, &self.model.shifts) {
                    out.extend(publish::kpi_message(
                        &mut self.publisher,
                        k,
                        &v,
                        &key,
                        &self.model.revision,
                    ));
                }
            }
            if self.closed.insert(key.clone()) {
                metrics.inc(Id::WindowsClosed);
            } else {
                metrics.inc(Id::WindowsReopened);
            }
            self.dirty.remove(&key);
            self.closed_until = Some(self.closed_until.map_or(end, |s| s.max(end)));
        }

        // Seal: past the horizon, the accumulator goes and later data is
        // counted and dropped.
        let horizon = config.lateness_horizon;
        let cal = &self.model.shifts;
        let sealed: Vec<WindowKey> = self
            .closed
            .iter()
            .filter(|k| !self.dirty.contains(*k))
            .filter(|k| window_span(cal, k).is_none_or(|(_, end)| now - end >= horizon))
            .cloned()
            .collect();
        for key in sealed {
            self.windows.remove(&key);
            self.closed.remove(&key);
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Live {
        publishing: bool,
    },
    /// A retained message delivered at subscription: state only.
    Retained {
        publishing: bool,
    },
    Replay,
}

pub struct Router {
    models: Vec<ModelState>,
    /// Raw topic to the `(model, attribute)` pairs it feeds. Most of `raw/#`
    /// maps to nothing, so this is the first and cheapest thing every message
    /// meets.
    by_raw: HashMap<String, Vec<(usize, usize)>>,
    config: Config,
    metrics: Arc<Metrics>,
    publishing: bool,
    unmapped: Unmapped,
}

impl Router {
    pub fn new(
        models: Vec<Model>,
        mut restored: HashMap<String, Checkpoint>,
        config: Config,
        metrics: Arc<Metrics>,
    ) -> Self {
        let models: Vec<ModelState> = models
            .into_iter()
            .map(|m| {
                let cp = restored.remove(&m.revision);
                ModelState::new(m, cp.as_ref(), &config)
            })
            .collect();
        Self {
            by_raw: index(&models),
            models,
            config,
            metrics,
            publishing: false,
            unmapped: Unmapped::default(),
        }
    }

    /// Makes `models` the whole set this router runs, while it runs.
    ///
    /// A revision never changes once it is stored, so one that is already here
    /// is left exactly as it is. One that is new starts clean: nothing is
    /// replayed into it and no window is carried over, because a changed
    /// mapping has nothing to carry. Its current values come from the retained
    /// readings, which the caller asks the broker for by subscribing again.
    ///
    /// What does carry over is each topic's `seq`. History tells two rows for
    /// one instant apart by it, so a revision that began again would have
    /// its first rows dropped as duplicates. `seqs` is what is known from
    /// stored checkpoints; a line running until now knows better, and wins.
    ///
    /// Returns an empty retained message for each topic nothing publishes any
    /// more, which removes it from the broker. Left there, its last value
    /// would go on looking like a live one.
    pub fn adopt(
        &mut self,
        models: Vec<Model>,
        mut seqs: HashMap<String, i64>,
        now: DateTime<Utc>,
    ) -> Vec<Message> {
        let mut leaving: HashMap<String, ModelState> = std::mem::take(&mut self.models)
            .into_iter()
            .map(|m| (m.model.revision.clone(), m))
            .collect();
        let mut kept: HashMap<String, ModelState> = models
            .iter()
            .filter_map(|m| leaving.remove_entry(&m.revision))
            .collect();
        for (topic, seq) in leaving.values().flat_map(|m| &m.publisher.seq) {
            let known = seqs.entry(topic.clone()).or_insert(*seq);
            *known = (*known).max(*seq);
        }

        self.models = models
            .into_iter()
            .map(|model| {
                if let Some(mut m) = kept.remove(&model.revision) {
                    m.repeat_retained = false;
                    return m;
                }
                let paths = published_paths(&model);
                let mut m = ModelState::new(model, None, &self.config);
                m.publisher.seq = paths
                    .into_iter()
                    .filter_map(|p| seqs.get(&p).map(|seq| (p, *seq)))
                    .collect();
                m.hold_until_reported(now);
                m
            })
            .collect();
        self.by_raw = index(&self.models);

        let published: HashSet<&str> = self.models.iter().flat_map(retained_paths).collect();
        let mut gone: Vec<&str> = leaving
            .values()
            .flat_map(retained_paths)
            .filter(|p| !published.contains(p))
            .collect();
        gone.sort_unstable();
        gone.into_iter()
            .map(|topic| Message {
                topic: topic.to_string(),
                payload: Vec::new(),
                retain: true,
            })
            .collect()
    }

    pub fn model_count(&self) -> usize {
        self.models.len()
    }

    /// The revisions this router is running, in load order. `model_count` says
    /// how many there are; this says which, which is what a caller needs to
    /// tell "the model I expected is running" from "something is running".
    pub fn revisions(&self) -> Vec<&str> {
        self.models
            .iter()
            .map(|m| m.model.revision.as_str())
            .collect()
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    /// Whether the router may produce messages. Off while a replay runs.
    pub fn set_publishing(&mut self, on: bool) {
        self.publishing = on;
    }

    /// One leg per source, each from its own watermark. Empty when nothing was
    /// restored: a first start has no gap to recover, and reading 90 days of
    /// history on a fresh install would be a surprise, not a recovery.
    pub fn replay_legs(&self) -> Vec<ReplayLeg> {
        self.models.iter().flat_map(|m| m.legs()).collect()
    }

    // --- the live stream ---------------------------------------------------

    pub fn on_raw(&mut self, topic: &str, payload: &[u8], now: DateTime<Utc>) -> Vec<Message> {
        self.raw_in(topic, payload, now, false)
    }

    /// A raw message the broker flagged as retained: what the topic held when
    /// the subscription was made, not something that just happened. It updates
    /// the published state and nothing else; see `ingest`.
    pub fn on_raw_retained(
        &mut self,
        topic: &str,
        payload: &[u8],
        now: DateTime<Utc>,
    ) -> Vec<Message> {
        self.raw_in(topic, payload, now, true)
    }

    fn raw_in(
        &mut self,
        topic: &str,
        payload: &[u8],
        now: DateTime<Utc>,
        retained: bool,
    ) -> Vec<Message> {
        let Some(targets) = self.by_raw.get(topic).cloned() else {
            self.metrics.inc(Id::RawUnmapped);
            self.unmapped.note(Instant::now());
            return Vec::new();
        };
        self.metrics.inc(Id::RawMapped);
        let row = match decode_raw(topic, payload) {
            Ok(row) => row,
            Err(why) => {
                self.metrics.inc(Id::DecodeErrors);
                tracing::warn!(topic, error = %why, "raw message did not decode; dropped");
                return Vec::new();
            }
        };
        let mode = if retained {
            Mode::Retained {
                publishing: self.publishing,
            }
        } else {
            Mode::Live {
                publishing: self.publishing,
            }
        };
        let mut out = Vec::new();
        for (mi, ai) in targets {
            out.extend(self.route(mi, ai, &row, mode, now));
        }
        out
    }

    /// One replayed row. Publishes nothing, and takes no publication `seq`:
    /// what is to be published waits for [`Router::flush_replayed`].
    pub fn on_replay_row(&mut self, row: &StoredRow, now: DateTime<Utc>) -> Vec<Message> {
        let Some(targets) = self.by_raw.get(&row.topic).cloned() else {
            return Vec::new();
        };
        self.metrics.inc(Id::ReplayedRows);
        for (mi, ai) in targets {
            let m = &self.models[mi];
            // Another model's leg may start earlier than this model's
            // watermark; rows this model has already folded are not its to
            // take again. The query is exclusive of its `from`, so this is too.
            let src = m.model.attributes[ai].source_id();
            if m.replay_floor.get(&src).is_some_and(|f| row.time <= *f) {
                continue;
            }
            self.route(mi, ai, row, Mode::Replay, now);
        }
        Vec::new()
    }

    /// The one place a row, however it arrived, becomes a sample and is handed
    /// to its model. Live messages are read as the historian would have
    /// stored them, so a live sample and a replayed one are the same sample.
    fn route(
        &mut self,
        mi: usize,
        ai: usize,
        row: &StoredRow,
        mode: Mode,
        now: DateTime<Utc>,
    ) -> Vec<Message> {
        let m = &mut self.models[mi];
        let attr = m.model.attributes[ai].clone();
        if matches!(mode, Mode::Replay) {
            // Recorded for every row read, folded or not, so a redelivery of
            // a row the replay refused is refused again.
            let seen = m
                .replayed_until
                .entry(attr.id)
                .or_insert((row.time, row.seq));
            if (row.time, row.seq) > *seen {
                *seen = (row.time, row.seq);
            }
        }
        let mut sample = row_to_sample(row, &attr);

        // A reading the value type cannot hold: a null that is not a fault, or
        // an integer attribute read back as something that is not an `i64` --
        // an unsigned 64-bit counter above `i64::MAX` is stored as its exact
        // digits and comes back as text. It cannot be counted, and what must
        // not happen is that it fails silently.
        let unrepresentable = sample.quality != Quality::Bad
            && (sample.value == Value::Null
                || (attr.kind == AttrKind::Integer && matches!(sample.value, Value::Text(_))));
        if unrepresentable && has_a_value(row) {
            self.metrics.inc(Id::Unrepresentable);
            return Vec::new();
        }

        // A reading's quality is the one it was published with, and not the
        // gateway's state when it arrives. `offline` on a gateway's health
        // means its connection to the broker dropped, which a broker outage or
        // restart does to every client at once: the last will fires, and the
        // gateway, still collecting, buffers and then drains readings taken
        // while its source was connected. Judged by the will, a whole outage's
        // data came out stale, and a KPI counts only good readings. A reading
        // arriving at all is evidence the gateway is publishing, and the
        // evidence that would say so earlier (the `online` health, with the
        // source's `connected` and `since`) is published on a ten-second
        // timer and arrives after the drain has begun, so it cannot decide the
        // quality at ingest. What a dead gateway still gets is the republish:
        // `on_health` marks its attributes stale and republishes them, and a
        // gateway that is dead sends no readings for this to matter to.
        //
        // One case is left uncovered, and not by the gateway: a source
        // reported `connected: false` while its gateway is still online.
        // `on_health` marks that source's attributes stale and republishes
        // them, but if the readings it buffered then drain in, nothing stamps
        // them. The gateway does not: `isGood` in gateway/internal/raw/raw.go
        // says raw quality `stale` is the engine's to set, and nothing under
        // gateway/internal/ writes `RawEnvelopeQualityStale` at all. The
        // ingest below takes the quality the reading carries, which is `good`,
        // so the republished state goes back to `good` with it. No test covers
        // this, here or end to end.
        match transform::apply(&attr.transform, &sample.value) {
            Ok(v) => sample.value = v,
            Err(e) => {
                self.metrics.inc(Id::TransformErrors);
                tracing::warn!(attr = attr.id.0, error = %e, "transform failed; sample dropped");
                return Vec::new();
            }
        }

        let out = m.ingest(attr.id, &sample, row.seq, mode, now, &self.metrics);
        self.metrics.add(Id::Published, out.len() as u64);
        out
    }

    pub fn on_health(
        &mut self,
        gateway: &str,
        payload: &[u8],
        _now: DateTime<Utc>,
    ) -> Vec<Message> {
        // The engine publishes its own health and is subscribed to everyone's.
        if gateway == SERVICE {
            return Vec::new();
        }
        let health: Health = match serde_json::from_slice(payload) {
            Ok(h) => h,
            Err(e) => {
                self.metrics.inc(Id::DecodeErrors);
                tracing::warn!(gateway, error = %e, "health message did not decode; dropped");
                return Vec::new();
            }
        };
        let gw = GatewayId(gateway.to_string());
        let publishing = self.publishing;
        let mut out = Vec::new();
        for m in &mut self.models {
            if !m.gateways.contains(&gw) {
                continue;
            }
            let changed = stale::on_health(&mut m.stale, &gw, &health);

            // A source the gateway says is gone or no longer speaks of, or every
            // source of a gateway that is gone, cannot be waited for.
            let offline = health.status == HealthStatus::Offline;
            let sources: HashSet<SourceId> = m
                .model
                .attributes
                .iter()
                .filter(|a| a.gateway_id() == gw)
                .map(|a| a.source_id())
                .collect();
            for src in sources {
                let connected = !offline && health.sources.get(&src.0).is_some_and(|s| s.connected);
                note_source_state(&mut m.watermark, &src, connected);
            }

            // Republish what changed: the last value, its original event time,
            // and only the quality different.
            if !publishing {
                continue;
            }
            for id in changed {
                let Some(attr) = m.attr(id).cloned() else {
                    continue;
                };
                let (Some(v), Some(ts)) = (
                    m.publisher.last_value.get(&attr.path).cloned(),
                    m.publisher.last_ts.get(&attr.path).copied(),
                ) else {
                    continue;
                };
                let q = m.stale.quality(&attr);
                let read_at = m.publisher.last_read.get(&attr.path).copied();
                out.extend(publish::state_message(
                    &mut m.publisher,
                    &attr,
                    &v,
                    q,
                    ts,
                    read_at,
                    &m.model.revision,
                ));
            }
        }
        self.metrics.add(Id::Published, out.len() as u64);
        out
    }

    pub fn on_metrics(&mut self, gateway: &str, payload: &[u8], now: DateTime<Utc>) {
        if gateway == SERVICE {
            return;
        }
        let report: GatewayMetrics = match serde_json::from_slice(payload) {
            Ok(r) => r,
            Err(e) => {
                self.metrics.inc(Id::DecodeErrors);
                tracing::warn!(gateway, error = %e, "metrics message did not decode; dropped");
                return;
            }
        };
        // A report that says nothing about the backlog says nothing about
        // whether it has drained, so it changes nothing.
        let Some(depth) = report.values.get("buffer_depth").copied() else {
            return;
        };
        if !depth.is_finite() || depth < 0.0 {
            return;
        }
        let gw = GatewayId(gateway.to_string());
        for m in &mut self.models {
            // Only this model's gateways. `sealable` blocks on any draining
            // gateway in the watermark, which is right only if the watermark
            // holds this model's alone.
            if m.gateways.contains(&gw) {
                note_buffer_depth(&mut m.watermark, &gw, depth as u64);
                m.depth_at.insert(gw.clone(), now);
            }
        }
    }

    /// A new broker connection. For up to ten seconds the engine cannot tell a
    /// draining gateway from a quiet one, since depth is published on an
    /// interval, so every gateway is held until it has spoken.
    pub fn on_connected(&mut self, now: DateTime<Utc>) {
        for m in &mut self.models {
            m.repeat_retained = true;
            m.hold_until_reported(now);
        }
    }

    /// Seals every window that may be sealed and returns its KPIs. Does
    /// nothing while publishing is off: a replay does not seal, which is how
    /// the lateness horizon stays off through it.
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<Message> {
        if !self.publishing {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut open = 0u64;
        let (mut draining, mut dirty) = (0u64, 0u64);
        for m in &mut self.models {
            out.extend(m.seal(now, &self.config, &self.metrics));
            open += m.windows.len() as u64;
            draining += m.watermark.draining.len() as u64;
            dirty += m.dirty.len() as u64;
        }
        self.metrics.set(Id::OpenWindows, open);
        self.metrics.set(Id::DrainingGateways, draining);
        self.metrics.set(Id::DirtyWindows, dirty);
        self.metrics.add(Id::Published, out.len() as u64);
        out
    }

    /// Publishes what happened while publishing was off. Call it once, after
    /// publishing is on.
    pub fn flush_replayed(&mut self) -> Vec<Message> {
        if !self.publishing {
            return Vec::new();
        }
        let mut out = Vec::new();
        for m in &mut self.models {
            out.extend(m.release());
        }
        self.metrics.add(Id::Published, out.len() as u64);
        out
    }

    /// One checkpoint per model, under its revision.
    pub fn checkpoints(&self, now: DateTime<Utc>) -> Vec<(String, Checkpoint)> {
        self.models
            .iter()
            .map(|m| {
                (
                    m.model.revision.clone(),
                    Checkpoint::capture(
                        m.watermark.clone(),
                        m.windows.clone(),
                        m.rules.clone(),
                        &m.publisher,
                        now,
                    )
                    .with_reopened(m.dirty.clone()),
                )
            })
            .collect()
    }

    /// What was counted and not yet reported. Unmapped topics are reported on
    /// an interval, so without this the last interval's count is lost exactly
    /// when unmapped traffic stops, which is what a shutdown is.
    pub fn shutdown(&mut self) -> Option<u64> {
        let n = std::mem::take(&mut self.unmapped.count);
        if n > 0 {
            tracing::info!(
                swallowed = n,
                "raw topics mapped to no attribute (at shutdown)"
            );
            Some(n)
        } else {
            None
        }
    }
}

/// Which model and attribute each raw topic feeds.
fn index(models: &[ModelState]) -> HashMap<String, Vec<(usize, usize)>> {
    let mut by_raw: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (mi, m) in models.iter().enumerate() {
        for (ai, a) in m.model.attributes.iter().enumerate() {
            by_raw
                .entry(a.raw_topic.clone())
                .or_default()
                .push((mi, ai));
        }
    }
    by_raw
}

/// The topics this model leaves a retained message on. Not its events, which
/// are not retained.
fn retained_paths(m: &ModelState) -> impl Iterator<Item = &str> {
    let states = m.model.attributes.iter().map(|a| a.path.as_str());
    states.chain(m.model.kpis.iter().map(|k| k.path.as_str()))
}

/// Whether the wire carried a value at all.
fn has_a_value(row: &StoredRow) -> bool {
    row.num.is_some() || row.num_i64.is_some() || row.txt.is_some()
}

/// A raw envelope read as the historian stores one, so that a live sample and
/// a replayed one come out of `row_to_sample` as the same sample.
///
/// `samples` records no declared type and a live message carries one, so this
/// is where the declared type is spent: it decides whether a number is
/// integral, and so whether it is kept exactly. Reading an integral value
/// through a double is the failure ADR 0001 exists to prevent.
fn decode_raw(topic: &str, payload: &[u8]) -> Result<StoredRow, String> {
    let doc: Json = serde_json::from_slice(payload).map_err(|e| e.to_string())?;
    let field = |name: &str| doc.get(name).ok_or_else(|| format!("{name} is missing"));

    let time = field("ts")?
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .ok_or("ts is not an RFC 3339 date-time")?
        .with_timezone(&Utc);
    let read_at = doc
        .get("gw_ts")
        .and_then(Json::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or(time, |t| t.with_timezone(&Utc));
    let quality = match field("quality")?.as_str() {
        Some("good") => 0,
        Some("stale") => 1,
        Some("bad") => 2,
        _ => return Err("quality is not one of good, stale, bad".into()),
    };
    let declared = field("type")?.as_str().ok_or("type is not a string")?;
    let seq = field("seq")?.as_i64().ok_or("seq is not an integer")?;

    let integral = matches!(
        declared,
        "SByte" | "Byte" | "Int16" | "UInt16" | "Int32" | "UInt32" | "Int64" | "UInt64"
    );
    let (num, num_i64, txt) = match field("value")? {
        Json::Null => (None, None, None),
        Json::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), None, None),
        Json::String(s) => (None, None, Some(s.clone())),
        Json::Number(n) if integral => match n.as_i64() {
            Some(i) => (n.as_f64(), Some(i), None),
            // Above i64::MAX: the exact digits, as the historian stores them.
            None => (n.as_f64(), None, Some(n.to_string())),
        },
        Json::Number(n) => (n.as_f64(), None, None),
        _ => (None, None, None),
    };

    Ok(StoredRow {
        topic: topic.to_string(),
        time,
        num,
        num_i64,
        txt,
        quality,
        seq,
        read_at,
    })
}
