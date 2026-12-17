//! The model: the configuration shapes the whole engine is driven by, and the
//! validation that stops an unusable one from being deployed.
//!
//! Nothing in here knows what a plant makes. An attribute is a UNS path, a raw
//! topic, a semantic type and a transform; a rule and a KPI reference
//! attributes by id, never by raw topic, so re-mapping a tag changes one row.
//! Every asset name, event name and threshold lives in the model, which is why
//! `testdata/models/` holds two fixtures that share no vocabulary and run on
//! one binary.
//!
//! # Topic conventions
//!
//! `root` is the model's subtree, with no trailing slash. An attribute's `path`
//! is its full retained topic and carries a `state` segment
//! (`<root>/…/state/<name>`); a KPI's carries a `kpi` segment
//! (`<root>/…/kpi/<name>`). Keeping the two namespaces disjoint means a state
//! value and a KPI can never contend for one retained topic. Events have no
//! path of their own: they publish under `<root>/events/<event>`.
//!
//! Evaluation lives elsewhere — transforms, rules, windows and KPIs each have
//! their own module, and each imports these types rather than restating them.
//!
//! # The schema beside these types
//!
//! `schemas/model.schema.json` publishes the shape of a model file, for a UI,
//! a CLI or anything else outside the engine that authors one. Unlike the wire
//! contracts, these types are **not** generated from it: `cargo typify` renders
//! a union as `Variant0(i64) … VariantN` and cannot produce
//! `BTreeMap<i64, String>`, [`Tz`], `Vec<NaiveTime>`, the newtype ids or the
//! `Default` on [`Transform::None`], so generating them would cost the engine
//! its API and its parse errors. The two are held together instead by
//! `tests/model_schema.rs`, which fails if a variant exists on one side and not
//! the other — including at compile time, for a variant added here.
//!
//! The schema governs shape only. [`validate`] enforces what no JSON Schema
//! can: that ids are unique, that every path sits under the root, that a
//! `raw_topic` names the attribute's own gateway and source, and that a KPI's
//! inputs are the right kinds in the right order. A file the schema accepts may
//! still be refused here, and the error says why.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::NaiveTime;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use chrono_tz::Tz;

/// The segment separating an asset path from an attribute name.
const STATE_SEGMENT: &str = "/state/";
/// The segment separating an asset path from a KPI name.
const KPI_SEGMENT: &str = "/kpi/";

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("database: {0}")]
    Database(#[from] tokio_postgres::Error),
    /// Every problem `validate` found, not just the first, so an operator fixes
    /// a model once rather than once per deploy cycle.
    #[error("model {revision} is not valid:\n  - {}", problems.join("\n  - "))]
    Invalid {
        revision: String,
        problems: Vec<String>,
    },
    /// A stored row the types cannot represent. Plan 3's control API writes
    /// these same tables, so this is reachable without a hand-edited database.
    #[error("stored model {revision}: {detail}")]
    Corrupt { revision: String, detail: String },
    /// A write to a revision that is already stored, whatever state it is in.
    /// A revision's meaning must not change: every stored sample carries the
    /// revision that produced it, and rewriting one makes all of them
    /// unattributable.
    #[error(
        "revision {revision} is already stored as a {state}; a revision's meaning \
         must not change, so write a new revision instead"
    )]
    RevisionExists { revision: String, state: String },
    #[error("revision {revision} is not stored")]
    NoSuchRevision { revision: String },
    /// Both the lifecycle's one-way doors. A retired revision may be activated
    /// again -- that is a rollback, and the model has not changed -- but
    /// nothing may be deleted once samples have been stored against it.
    #[error("revision {revision} is {state}, and only a {wanted} revision can be {action}")]
    WrongState {
        revision: String,
        state: String,
        wanted: &'static str,
        action: &'static str,
    },
    /// Two activations of one line raced and this one lost on
    /// `models_one_active_per_root`. Reported rather than retried: the loser
    /// cannot know whether the winner is what the operator meant.
    #[error("another revision of {root} was activated first")]
    LostTheActiveSlot { root: String },
}

// --- identifiers -----------------------------------------------------------

/// The gateway that publishes a source's tags. Gateway health is keyed on it,
/// so an offline gateway marks every attribute it sources stale.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GatewayId(pub String);

/// One OPC UA server behind a gateway. The watermark is per source, because a
/// source is the smallest thing that can fall behind on its own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SourceId(pub String);

/// An attribute's identity within a model revision. Rules and KPIs reference
/// this rather than a raw topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttrId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RuleId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KpiId(pub u32);

// --- values and transforms -------------------------------------------------

/// A modelled value, after its transform.
///
/// `Null` is what a `bad` sample carries: the raw contract pairs `quality: bad`
/// with a null value, and it must never become a zero.
///
/// Serialized untagged, so a model file writes `true`, `3`, `1.5`, `"auto"` or
/// `null` and reads back the variant the JSON literal implies. Integer literals
/// stay integers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Real(f64),
    Text(String),
    Null,
}

/// What a raw value is put through before it becomes a modelled one.
///
/// Evaluation lives in `transform.rs`, which imports this type rather than
/// restating it: `Attribute` holds one, so a second definition would not be the
/// one the engine runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "spec", rename_all = "snake_case")]
pub enum Transform {
    /// Carry the raw value through unchanged.
    #[default]
    None,
    /// `value * factor + offset`. Numeric attributes only.
    Scale { factor: f64, offset: f64 },
    /// A declared unit conversion, named at both ends so the model records what
    /// was converted rather than only the arithmetic. Numeric attributes only.
    Unit { from: String, to: String },
    /// A code to the state name it means. Integral attributes only; an
    /// unmapped code is an error, not a silent passthrough.
    EnumToText(BTreeMap<i64, String>),
    /// One bit of a status word as a named state. Integral attributes only.
    BitToState { bit: u8, on: String, off: String },
}

// --- attributes ------------------------------------------------------------

/// An attribute's semantic type, as the *source* reports it and before its
/// transform runs — so an integer status word read through `EnumToText` is
/// `Integer` here, and publishes text.
///
/// `samples` records no declared type, so this is what decides how a stored row
/// is read back on a replay. Reading a boolean wrongly is silent, which is why
/// it comes from the model and not from the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttrKind {
    Boolean,
    Integer,
    Real,
    Text,
}

impl AttrKind {
    /// The name this kind goes by in a model file, which is also the name it is
    /// stored under.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Real => "real",
            Self::Text => "text",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribute {
    pub id: AttrId,
    /// The full retained UNS topic, `<root>/…/state/<name>`.
    pub path: String,
    /// The raw topic this is derived from, `raw/<gateway>/<source>/<node-id>`.
    pub raw_topic: String,
    pub gateway: String,
    pub source: String,
    pub kind: AttrKind,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub unit: Option<String>,
}

impl Attribute {
    pub fn gateway_id(&self) -> GatewayId {
        GatewayId(self.gateway.clone())
    }

    pub fn source_id(&self) -> SourceId {
        SourceId(self.source.clone())
    }
}

// --- rules -----------------------------------------------------------------

/// What turns a value change into an event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "spec", rename_all = "snake_case")]
pub enum RuleKind {
    /// False to true.
    RisingEdge,
    /// True to false.
    FallingEdge,
    /// Crossing `above` upwards — on the crossing, not on every sample beyond
    /// it.
    Threshold { above: f64 },
    /// The increment of a monotonic counter. A step larger than `max_step`, or
    /// a step backwards, is a reset rather than a count: a restarted PLC whose
    /// counter returns to zero must not add a shift's worth of parts.
    CounterDelta { max_step: i64 },
}

impl RuleKind {
    /// The name this kind goes by in a model file.
    pub fn name(&self) -> &'static str {
        match self {
            RuleKind::RisingEdge => "rising_edge",
            RuleKind::FallingEdge => "falling_edge",
            RuleKind::Threshold { .. } => "threshold",
            RuleKind::CounterDelta { .. } => "counter_delta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: RuleId,
    pub attr: AttrId,
    pub kind: RuleKind,
    /// The event name this rule emits. Several rules may emit one event — three
    /// counters feeding one `part_sorted` is the ordinary case.
    pub event: String,
}

// --- KPIs ------------------------------------------------------------------

/// The six KPI kinds. Six parameterised kinds rather than an expression
/// language: an expression language is a plan of its own, and nothing in the
/// MVP needs one.
///
/// Each kind fixes what its `inputs` are, in order, which is what `validate`
/// enforces:
///
/// - `Count` — one input: what to count.
/// - `Ratio` — two inputs: numerator, then denominator.
/// - `Rate` — one input, counted per hour of window elapsed.
/// - `TimeInState` — one attribute input with `equals` set: the state whose
///   time is summed.
/// - `CycleTime` — one event input, whose successive intervals are summarised.
/// - `Oee` — three inputs, in order: the attribute input whose `equals` marks
///   available time, the event counting units produced, and the event counting
///   units rejected. Also requires `ideal_cycle_time_s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiKind {
    Count,
    Ratio,
    Rate,
    TimeInState,
    CycleTime,
    Oee,
}

impl KpiKind {
    /// The name this kind goes by in a model file, which is also the name it is
    /// stored under.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Ratio => "ratio",
            Self::Rate => "rate",
            Self::TimeInState => "time_in_state",
            Self::CycleTime => "cycle_time",
            Self::Oee => "oee",
        }
    }
}

/// What a KPI folds over: events a rule emitted, an attribute's value, or both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "spec", rename_all = "snake_case")]
pub enum KpiInput {
    Event(String),
    Attr {
        attr: AttrId,
        /// The value the attribute must hold to contribute. `None` means any
        /// value.
        #[serde(default)]
        equals: Option<Value>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kpi {
    pub id: KpiId,
    /// The full retained UNS topic, `<root>/…/kpi/<name>`.
    pub path: String,
    pub kind: KpiKind,
    pub inputs: Vec<KpiInput>,
    #[serde(default)]
    pub unit: Option<String>,
    /// Required by `Oee` and defaulted by nothing. The ideal cycle time is a
    /// number to be measured on the plant; defaulting it would make every OEE
    /// a fabrication.
    #[serde(default)]
    pub ideal_cycle_time_s: Option<f64>,
}

// --- shifts ----------------------------------------------------------------

/// A model's shift calendar: an IANA timezone and the local times shifts start.
///
/// An empty `starts` is the default single 24-hour shift from 00:00, so a model
/// works with nobody authoring a calendar. Windows are keyed on the shift and
/// its local date, which leaves DST to the timezone database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShiftCalendar {
    pub tz: Tz,
    #[serde(default)]
    pub starts: Vec<NaiveTime>,
}

impl Default for ShiftCalendar {
    /// UTC, one 24-hour shift from 00:00 — a model that authored no calendar.
    fn default() -> Self {
        Self {
            tz: Tz::UTC,
            starts: Vec::new(),
        }
    }
}

// --- the model -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    /// The revision every value this model publishes carries as its lineage.
    pub revision: String,
    /// The model's subtree, with no trailing slash.
    pub root: String,
    pub attributes: Vec<Attribute>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub kpis: Vec<Kpi>,
    #[serde(default)]
    pub shifts: ShiftCalendar,
    /// How long after a window's event-time end this model *closes* it
    /// (computes and publishes it) when no source is contributing, in seconds.
    /// Closing is not sealing: a closed window keeps its accumulator and late
    /// data reopens it, until the engine's lateness horizon. The name predates
    /// that distinction and is kept, because renaming the column is a schema
    /// change for a word a comment can disambiguate. `None` takes the engine's default
    /// ([`crate::window::DEFAULT_FALLBACK`]). Per model because a line sampled
    /// once a minute and one sampled ten times a second do not want one
    /// horizon, and it is the floor on how stale a displayed KPI can be.
    #[serde(default)]
    pub sealing_fallback_s: Option<f64>,
}

/// The longest sealing fallback a model may ask for: a day. Anything past it
/// is a unit mistake, and a window held open that long is a KPI nobody sees.
pub const MAX_SEALING_FALLBACK_S: f64 = 86_400.0;

/// The most shift starts one calendar may hold. `WindowKey::seq_in_day` is a
/// `u8`, so a local date can number at most 256 windows (0 through 255); the
/// 257th would collide with the first and two windows would silently share one
/// key.
pub const MAX_SHIFT_STARTS: usize = 256;

impl Model {
    /// Parses a model from JSON. Unknown fields are rejected, so a misspelled
    /// key fails here rather than being silently ignored.
    pub fn from_json(json: &str) -> Result<Self, ModelError> {
        Ok(serde_json::from_str(json)?)
    }

    pub fn attribute(&self, id: AttrId) -> Option<&Attribute> {
        self.attributes.iter().find(|a| a.id == id)
    }
}

// --- validation ------------------------------------------------------------

/// Checks a model for everything that would make it unusable, and reports all
/// of it.
///
/// Returning every problem is the point: an operator fixing one error per
/// deploy cycle is the experience this avoids. Problems are returned in a
/// stable order — the model's own order — so two runs over one model read the
/// same.
pub fn validate(model: &Model) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();

    if model.revision.trim().is_empty() {
        problems.push("revision must not be empty".to_string());
    }
    check_root(&model.root, &mut problems);
    check_attributes(model, &mut problems);
    check_rules(model, &mut problems);
    check_kpis(model, &mut problems);
    check_shifts(&model.shifts, &mut problems);
    check_sealing_fallback(model.sealing_fallback_s, &mut problems);

    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

fn check_root(root: &str, problems: &mut Vec<String>) {
    if root.is_empty() {
        problems.push("root must not be empty".to_string());
    } else if root.starts_with('/') || root.ends_with('/') {
        problems.push(format!("root {root:?} must not start or end with '/'"));
    }
}

fn check_attributes(model: &Model, problems: &mut Vec<String>) {
    let mut seen_ids = HashSet::new();
    let mut seen_paths = HashSet::new();

    for a in &model.attributes {
        let id = a.id.0;
        if !seen_ids.insert(a.id) {
            problems.push(format!("attribute id {id} is used more than once"));
        }
        // Two attributes on one UNS path means two values fighting over one
        // retained topic: whichever published last wins, and a subscriber
        // cannot tell which tag it is reading.
        if !seen_paths.insert(a.path.as_str()) {
            problems.push(format!(
                "attribute {id}: path {} is already used by another attribute",
                a.path
            ));
        }
        check_subtree_path(
            &a.path,
            &model.root,
            STATE_SEGMENT,
            &format!("attribute {id}"),
            problems,
        );

        // A gateway cannot be configured to collect for an id the gateway
        // config schema will not accept, so a model naming one can never be
        // fed: the engine would run it and wait for readings for ever. Both
        // shipped fixtures did exactly this -- `gw-lab-1` and `gw-water-1`,
        // rejected by `^[a-z0-9_]+$` in gateway-config.schema.json -- and
        // nothing caught it, because validation here never compared the two
        // contracts. Keep this pattern in step with that schema's.
        check_id(&a.gateway, id, "gateway", problems);
        check_id(&a.source, id, "source", problems);
        // The gateway and source fields are what health marks stale; a
        // raw_topic naming different ones would mark the wrong attributes.
        let expected = format!("raw/{}/{}/", a.gateway, a.source);
        if !a.raw_topic.starts_with(&expected) {
            problems.push(format!(
                "attribute {id}: raw_topic {} does not begin {expected:?}, which its gateway and source require",
                a.raw_topic
            ));
        }
        check_transform(a, problems);
    }
}

/// A transform that cannot apply to its attribute's kind is a misconfiguration
/// worth catching once, at seed time, rather than on every sample.
fn check_transform(a: &Attribute, problems: &mut Vec<String>) {
    let id = a.id.0;
    let numeric = matches!(a.kind, AttrKind::Integer | AttrKind::Real);
    let integral = matches!(a.kind, AttrKind::Integer);
    let kind = a.kind.as_str();

    match &a.transform {
        Transform::None => {}
        Transform::Scale { factor, offset } => {
            if !numeric {
                problems.push(format!(
                    "attribute {id}: a scale transform needs a numeric kind, not {kind}"
                ));
            }
            if !factor.is_finite() || !offset.is_finite() {
                problems.push(format!(
                    "attribute {id}: scale factor and offset must be finite"
                ));
            }
        }
        Transform::Unit { from, to } => {
            if !numeric {
                problems.push(format!(
                    "attribute {id}: a unit transform needs a numeric kind, not {kind}"
                ));
            }
            if from.is_empty() || to.is_empty() {
                problems.push(format!(
                    "attribute {id}: unit transform needs both from and to"
                ));
            }
        }
        Transform::EnumToText(codes) => {
            if !integral {
                problems.push(format!(
                    "attribute {id}: an enum_to_text transform needs an integer kind, not {kind}"
                ));
            }
            if codes.is_empty() {
                problems.push(format!("attribute {id}: enum_to_text maps no codes"));
            }
        }
        Transform::BitToState { on, off, .. } => {
            if !integral {
                problems.push(format!(
                    "attribute {id}: a bit_to_state transform needs an integer kind, not {kind}"
                ));
            }
            if on.is_empty() || off.is_empty() {
                problems.push(format!(
                    "attribute {id}: bit_to_state needs both on and off"
                ));
            }
        }
    }
}

fn check_rules(model: &Model, problems: &mut Vec<String>) {
    let mut seen_ids = HashSet::new();

    for r in &model.rules {
        let id = r.id.0;
        // A warning and not a problem: the engine's value type has no unsigned
        // variant, and the model records only that an attribute is an integer,
        // so there is no telling a signed tag from an unsigned one. Rejecting
        // would refuse a valid model whose UInt64 never nears i64::MAX.
        if matches!(r.kind, RuleKind::CounterDelta { .. }) {
            tracing::warn!(
                rule = id,
                "counter_delta counts an integer attribute exactly only up to i64::MAX; \
                 if its tag is an unsigned 64-bit counter that can exceed that, those \
                 readings are dropped and counted on unrepresentable_values_total"
            );
        }
        if !seen_ids.insert(r.id) {
            problems.push(format!("rule id {id} is used more than once"));
        }
        // A dangling reference is a rule that silently never fires.
        if model.attribute(r.attr).is_none() {
            problems.push(format!(
                "rule {id}: attribute {} does not exist in this model",
                r.attr.0
            ));
        }
        if r.event.is_empty() {
            problems.push(format!("rule {id}: event must not be empty"));
        }
        // A rule that cannot read its attribute's kind loads cleanly and then
        // never emits: the same silent zero as a dangling reference.
        if let Some(a) = model.attribute(r.attr) {
            let (needs, ok) = match &r.kind {
                RuleKind::RisingEdge | RuleKind::FallingEdge => {
                    ("boolean", a.kind == AttrKind::Boolean)
                }
                RuleKind::CounterDelta { .. } => ("integer", a.kind == AttrKind::Integer),
                RuleKind::Threshold { .. } => (
                    "integer or real",
                    matches!(a.kind, AttrKind::Integer | AttrKind::Real),
                ),
            };
            if !ok {
                problems.push(format!(
                    "rule {id}: {} needs a {needs} attribute, but attribute {} is {}",
                    r.kind.name(),
                    r.attr.0,
                    a.kind.as_str()
                ));
            }
        }
        match &r.kind {
            RuleKind::Threshold { above } if !above.is_finite() => {
                problems.push(format!("rule {id}: threshold above must be finite"));
            }
            RuleKind::CounterDelta { max_step } if *max_step <= 0 => {
                problems.push(format!(
                    "rule {id}: counter_delta max_step must be positive, not {max_step}"
                ));
            }
            _ => {}
        }
    }
}

fn check_kpis(model: &Model, problems: &mut Vec<String>) {
    let mut seen_ids = HashSet::new();
    let mut seen_paths = HashSet::new();
    // Every event a KPI can fold over is one some rule in this model emits:
    // nothing else ever reaches the evaluator. An input naming an event no
    // rule emits is the same silent failure as a dangling attribute — the KPI
    // publishes a number every window and the number is always zero, for the
    // life of the deployment — so it is caught in the same place.
    let emitted: HashSet<&str> = model.rules.iter().map(|r| r.event.as_str()).collect();

    for k in &model.kpis {
        let id = k.id.0;
        if !seen_ids.insert(k.id) {
            problems.push(format!("kpi id {id} is used more than once"));
        }
        if !seen_paths.insert(k.path.as_str()) {
            problems.push(format!(
                "kpi {id}: path {} is already used by another kpi",
                k.path
            ));
        }
        check_subtree_path(
            &k.path,
            &model.root,
            KPI_SEGMENT,
            &format!("kpi {id}"),
            problems,
        );

        for input in &k.inputs {
            match input {
                KpiInput::Attr { attr, .. } if model.attribute(*attr).is_none() => {
                    problems.push(format!(
                        "kpi {id}: attribute {} does not exist in this model",
                        attr.0
                    ));
                }
                KpiInput::Event(event) if !emitted.contains(event.as_str()) => {
                    problems.push(format!(
                        "kpi {id}: no rule in this model emits the event {event:?}, \
                         so this input would fold to zero in every window"
                    ));
                }
                _ => {}
            }
        }
        check_kpi_inputs(k, problems);

        match (k.kind, k.ideal_cycle_time_s) {
            // The ideal cycle time is still something to be measured on the
            // plant. Defaulting it would publish a fabricated number under a
            // name an operator trusts.
            (KpiKind::Oee, None) => problems.push(format!(
                "kpi {id}: an oee kpi requires ideal_cycle_time_s, which has no default"
            )),
            (_, Some(t)) if !t.is_finite() || t <= 0.0 => problems.push(format!(
                "kpi {id}: ideal_cycle_time_s must be a positive number of seconds, not {t}"
            )),
            _ => {}
        }
    }
}

/// Each kind fixes what its inputs are; a KPI whose inputs do not match cannot
/// be computed, and saying so here beats a window that quietly yields nothing.
fn check_kpi_inputs(k: &Kpi, problems: &mut Vec<String>) {
    let id = k.id.0;
    let (wanted, shape) = match k.kind {
        KpiKind::Count => (1, "what to count"),
        KpiKind::Ratio => (2, "a numerator then a denominator"),
        KpiKind::Rate => (1, "what to count per hour"),
        KpiKind::TimeInState => (1, "the attribute state whose time is summed"),
        KpiKind::CycleTime => (1, "the event whose intervals are measured"),
        KpiKind::Oee => (
            3,
            "an attribute state for availability, then the produced and rejected events",
        ),
    };
    if k.inputs.len() != wanted {
        problems.push(format!(
            "kpi {id}: a {} kpi takes {wanted} input(s) — {shape} — not {}",
            k.kind.as_str(),
            k.inputs.len()
        ));
        return;
    }

    // Both of these measure the time an attribute held a value, so they need
    // to know which value: without `equals` there is nothing to sum.
    if matches!(k.kind, KpiKind::TimeInState | KpiKind::Oee) {
        match &k.inputs[0] {
            KpiInput::Attr {
                equals: Some(_), ..
            } => {}
            KpiInput::Attr { equals: None, .. } => problems.push(format!(
                "kpi {id}: the first input must name the value it measures, with equals"
            )),
            KpiInput::Event(e) => problems.push(format!(
                "kpi {id}: the first input must be an attribute state, not the event {e:?}"
            )),
        }
    }
    if k.kind == KpiKind::CycleTime {
        if let KpiInput::Attr { attr, .. } = &k.inputs[0] {
            problems.push(format!(
                "kpi {id}: a cycle_time kpi measures the interval between events, not attribute {}",
                attr.0
            ));
        }
    }

    // These kinds are fed by emissions and nothing else: `kpi::fold` skips a
    // non-event input and `kpi::fold_attr` returns at once for these kinds, so
    // an attribute here accumulates nothing and `finish` publishes a confident
    // zero for as long as the engine runs. Arity alone was satisfied, so
    // nothing refused it. "A KPI that quietly reads zero is worse than no KPI"
    // is this module's own rule; it needs validation to hold it up.
    //
    // Oee is the same defect one input along: only input 0 was checked, so an
    // attribute in position 1 or 2 left `made` at zero, which `finish` cannot
    // tell from a true zero -- it publishes 0.0 rather than None.
    let event_only: &[usize] = match k.kind {
        KpiKind::Count | KpiKind::Rate => &[0],
        KpiKind::Ratio => &[0, 1],
        KpiKind::Oee => &[1, 2],
        KpiKind::TimeInState | KpiKind::CycleTime => &[],
    };
    for &at in event_only {
        if let KpiInput::Attr { attr, .. } = &k.inputs[at] {
            problems.push(format!(
                "kpi {id}: input {at} of a {} kpi must be an event, not attribute {} — \
                 an attribute there accumulates nothing and the kpi publishes zero for ever",
                k.kind.as_str(),
                attr.0
            ));
        }
    }
}

/// Every UNS topic this model publishes: one per attribute (its retained state
/// topic), one per distinct event name its rules emit, and one per KPI.
///
/// Used to refuse two models that would publish to the same topic. It is
/// derived the same way the publisher derives its topics — an attribute's
/// `path`, `<root>/events/<event>`, a KPI's `path` — so the two cannot drift
/// apart without this function being wrong in the same direction.
pub fn published_paths(model: &Model) -> Vec<String> {
    let root = model.root.trim_end_matches('/');
    let mut paths: Vec<String> = model.attributes.iter().map(|a| a.path.clone()).collect();
    let mut events: Vec<&str> = model.rules.iter().map(|r| r.event.as_str()).collect();
    events.sort_unstable();
    events.dedup();
    paths.extend(events.into_iter().map(|e| format!("{root}/events/{e}")));
    paths.extend(model.kpis.iter().map(|k| k.path.clone()));
    paths
}

/// A gateway or source id, held to the same pattern as the gateway config
/// schema's `^[a-z0-9_]+$`. A model may only name ids a gateway could actually
/// be configured with; anything else describes a feed that cannot exist.
fn check_id(value: &str, attr_id: u32, what: &str, problems: &mut Vec<String>) {
    if value.is_empty() {
        problems.push(format!("attribute {attr_id}: {what} must not be empty"));
    } else if !value
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        problems.push(format!(
            "attribute {attr_id}: {what} {value:?} is not a name a gateway can be configured \
             with -- lowercase letters, digits and underscores only, as the gateway config \
             schema requires -- so no gateway could ever feed this attribute"
        ));
    }
}

fn check_subtree_path(
    path: &str,
    root: &str,
    segment: &str,
    what: &str,
    problems: &mut Vec<String>,
) {
    let prefix = format!("{root}/");
    if !path.starts_with(&prefix) {
        problems.push(format!("{what}: path {path} is not under the root {root}"));
    }
    match path.rfind(segment) {
        Some(at) if at + segment.len() < path.len() => {}
        _ => problems.push(format!(
            "{what}: path {path} must carry a {segment:?} segment followed by a name"
        )),
    }
}

fn check_sealing_fallback(fallback: Option<f64>, problems: &mut Vec<String>) {
    if let Some(s) = fallback {
        // `is_finite` is what rejects NaN: every comparison with it is false.
        if !s.is_finite() || s <= 0.0 || s > MAX_SEALING_FALLBACK_S {
            problems.push(format!(
                "sealing_fallback_s must be a positive number of seconds no greater than \
                 {MAX_SEALING_FALLBACK_S}, not {s}"
            ));
        }
    }
}

fn check_shifts(shifts: &ShiftCalendar, problems: &mut Vec<String>) {
    // The cap is on configured starts. A fall-back can make a start inside the
    // repeated hour begin two windows on one date, so a calendar at the cap
    // can still overflow on that one date; `window::key_of` saturates rather
    // than wrapping for that case, and no real calendar comes near it.
    if shifts.starts.len() > MAX_SHIFT_STARTS {
        problems.push(format!(
            "shifts: {} starts is more than the {MAX_SHIFT_STARTS} a window key can number",
            shifts.starts.len()
        ));
    }
    let mut seen = HashMap::new();
    for (i, start) in shifts.starts.iter().enumerate() {
        if let Some(first) = seen.insert(*start, i) {
            // Two shifts starting at one local time would key one window twice.
            problems.push(format!(
                "shifts: start {start} appears at both position {first} and {i}"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Value` is untagged, so what a model file writes decides the variant.
    /// An integer literal must not land in `Real`, where a counter above 2^53
    /// would lose digits.
    #[test]
    fn a_json_literal_chooses_its_value_variant() {
        let cases = [
            ("true", Value::Bool(true)),
            ("7", Value::Int(7)),
            ("1.5", Value::Real(1.5)),
            ("\"auto\"", Value::Text("auto".to_string())),
            ("null", Value::Null),
            ("9007199254740993", Value::Int(9007199254740993)),
        ];
        for (json, want) in cases {
            let got: Value = serde_json::from_str(json).expect(json);
            assert_eq!(got, want, "{json} should read as {want:?}");
        }
    }

    /// The database stores these as text, by the same name the model file uses.
    /// A rename on one side and not the other would make every stored row
    /// unreadable, so the mapping has one source.
    #[test]
    fn kind_names_match_their_serialized_form() {
        for kind in [
            KpiKind::Count,
            KpiKind::Ratio,
            KpiKind::Rate,
            KpiKind::TimeInState,
            KpiKind::CycleTime,
            KpiKind::Oee,
        ] {
            let json = serde_json::to_string(&kind).expect("serialize");
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
        for kind in [
            AttrKind::Boolean,
            AttrKind::Integer,
            AttrKind::Real,
            AttrKind::Text,
        ] {
            let json = serde_json::to_string(&kind).expect("serialize");
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    /// A misspelled key must fail the seed rather than be silently ignored.
    #[test]
    fn an_unknown_field_is_rejected() {
        let json = r#"{
            "revision": "r", "root": "a/b", "attributes": [], "mistake": 1
        }"#;
        let err = Model::from_json(json).expect_err("unknown fields are rejected");
        assert!(
            err.to_string().contains("mistake"),
            "the offending key must be named: {err}"
        );
    }
}
