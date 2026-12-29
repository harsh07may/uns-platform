//! Event rules: unlike a transform, a rule remembers the last value it saw and
//! emits when something happened. The PLCs keep no part or reject counters, so
//! every count is derived here from signal edges.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{Rule, RuleKind, Value};
use crate::transform::{Quality, Sample};

/// What a rule remembers between samples. Serializable so a restart does not
/// lose the value the next edge is measured against.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuleState {
    pub last: Option<Value>,
}

/// Something that happened. `delta` is 1 for an edge or crossing, and the
/// increment for a counter.
#[derive(Debug, Clone, PartialEq)]
pub struct Emission {
    pub event: String,
    pub delta: i64,
    pub ts: DateTime<Utc>,
    pub quality: Quality,
}

/// Feed one sample through a rule.
///
/// A `Bad` sample is ignored entirely: its value is `null`, which is neither
/// false nor a counter reading, and letting it replace `last` would make the
/// next good sample look like an edge that never occurred. The first sample
/// only seeds `last`; there is nothing yet to compare it with.
pub fn evaluate(rule: &Rule, state: &mut RuleState, sample: &Sample) -> Vec<Emission> {
    if sample.quality == Quality::Bad || sample.value == Value::Null {
        return Vec::new();
    }
    let previous = state.last.replace(sample.value.clone());
    let Some(previous) = previous else {
        return Vec::new();
    };

    let delta = match (&rule.kind, &previous, &sample.value) {
        (RuleKind::RisingEdge, Value::Bool(false), Value::Bool(true))
        | (RuleKind::FallingEdge, Value::Bool(true), Value::Bool(false)) => Some(1),
        (RuleKind::Threshold { above }, prev, now) => match (as_f64(prev), as_f64(now)) {
            (Some(p), Some(n)) if p <= *above && n > *above => Some(1),
            _ => None,
        },
        // A step backwards, or forwards by more than `max_step`, is a reset:
        // no count, and `last` is already reseeded above. No rollover width is
        // guessed — a wrong guess is invisible, a missed count is not.
        (RuleKind::CounterDelta { max_step }, Value::Int(p), Value::Int(n)) => {
            n.checked_sub(*p).filter(|d| *d > 0 && d <= max_step)
        }
        _ => None,
    };

    delta
        .map(|delta| Emission {
            event: rule.event.clone(),
            delta,
            ts: sample.ts,
            quality: sample.quality,
        })
        .into_iter()
        .collect()
}

fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Real(r) => Some(*r),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AttrId, RuleId, SourceId};
    use chrono::TimeZone;

    fn rule(kind: RuleKind) -> Rule {
        Rule {
            id: RuleId(1),
            attr: AttrId(1),
            kind,
            event: "thing_happened".into(),
        }
    }

    fn sample(value: Value, quality: Quality, secs: i64) -> Sample {
        Sample {
            attr: AttrId(1),
            source: SourceId("s".into()),
            value,
            quality,
            ts: Utc.timestamp_opt(1_700_000_000 + secs, 0).unwrap(),
            read_at: Utc.timestamp_opt(1_700_000_000 + secs, 0).unwrap(),
        }
    }

    fn good(value: Value, secs: i64) -> Sample {
        sample(value, Quality::Good, secs)
    }

    /// Feed good samples in order, collecting every delta emitted.
    fn run(rule: &Rule, values: Vec<Value>) -> Vec<i64> {
        let mut state = RuleState::default();
        values
            .into_iter()
            .enumerate()
            .flat_map(|(i, v)| evaluate(rule, &mut state, &good(v, i as i64)))
            .map(|e| e.delta)
            .collect()
    }

    fn b(v: bool) -> Value {
        Value::Bool(v)
    }

    #[test]
    fn rising_edge_fires_on_false_to_true_only() {
        let r = rule(RuleKind::RisingEdge);
        // first sample only seeds; F->T fires; T->T, T->F do not; F->F no; F->T fires.
        let fired = run(
            &r,
            vec![
                b(true),
                b(false),
                b(true),
                b(true),
                b(false),
                b(false),
                b(true),
            ],
        );
        assert_eq!(fired, vec![1, 1]);

        let f = rule(RuleKind::FallingEdge);
        let fired = run(&f, vec![b(false), b(true), b(false), b(false), b(true)]);
        assert_eq!(fired, vec![1]);

        let mut state = RuleState::default();
        evaluate(&r, &mut state, &good(b(false), 0));
        let out = evaluate(&r, &mut state, &good(b(true), 5));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].event, "thing_happened");
        assert_eq!(out[0].ts, good(b(true), 5).ts);
        assert_eq!(out[0].quality, Quality::Good);
    }

    #[test]
    fn threshold_fires_on_crossing_not_on_every_sample_above_it() {
        let r = rule(RuleKind::Threshold { above: 10.0 });
        let v = |x: f64| Value::Real(x);
        let fired = run(&r, vec![v(5.0), v(11.0), v(12.0), v(13.0), v(9.0), v(10.5)]);
        assert_eq!(fired, vec![1, 1]);
    }

    #[test]
    fn counter_delta_emits_the_increment() {
        let r = rule(RuleKind::CounterDelta { max_step: 100 });
        let i = Value::Int;
        // first sample seeds; 0 increment emits nothing.
        let fired = run(&r, vec![i(10), i(13), i(13), i(14)]);
        assert_eq!(fired, vec![3, 1]);
    }

    #[test]
    fn a_counter_reset_to_zero_emits_nothing_and_reseeds() {
        let r = rule(RuleKind::CounterDelta { max_step: 100 });
        let i = Value::Int;
        // 500 -> 0 is a reset; counting resumes from 0, not from 500.
        let mut state = RuleState::default();
        let mut out = Vec::new();
        for (n, v) in [i(500), i(0)].into_iter().enumerate() {
            out.extend(evaluate(&r, &mut state, &good(v, n as i64)));
        }
        assert!(out.is_empty());
        assert_eq!(state.last, Some(Value::Int(0)));
        assert_eq!(run(&r, vec![i(500), i(0), i(2)]), vec![2]);
    }

    #[test]
    fn a_counter_step_above_max_step_is_treated_as_a_reset() {
        let r = rule(RuleKind::CounterDelta { max_step: 100 });
        let i = Value::Int;
        let mut state = RuleState::default();
        evaluate(&r, &mut state, &good(i(10), 0));
        let out = evaluate(&r, &mut state, &good(i(10_000), 1));
        assert!(out.is_empty());
        assert_eq!(state.last, Some(Value::Int(10_000)));
        // exactly max_step is still a count.
        assert_eq!(run(&r, vec![i(10), i(110)]), vec![100]);
        assert_eq!(run(&r, vec![i(10), i(111)]), Vec::<i64>::new());
    }

    #[test]
    fn a_bad_sample_neither_fires_an_edge_nor_advances_a_counter() {
        // Edge: F, bad(null), T must still be one edge, and bad must not read as false.
        let r = rule(RuleKind::RisingEdge);
        let mut state = RuleState::default();
        evaluate(&r, &mut state, &good(b(true), 0));
        assert!(evaluate(&r, &mut state, &sample(Value::Null, Quality::Bad, 1)).is_empty());
        assert_eq!(state.last, Some(Value::Bool(true)));
        // true -> bad -> true: had null counted as false this would fire.
        assert!(evaluate(&r, &mut state, &good(b(true), 2)).is_empty());

        // Counter: bad must not overwrite last, so the next good delta is measured from 10.
        let c = rule(RuleKind::CounterDelta { max_step: 100 });
        let mut state = RuleState::default();
        evaluate(&c, &mut state, &good(Value::Int(10), 0));
        assert!(evaluate(&c, &mut state, &sample(Value::Null, Quality::Bad, 1)).is_empty());
        assert_eq!(state.last, Some(Value::Int(10)));
        let out = evaluate(&c, &mut state, &good(Value::Int(12), 2));
        assert_eq!(out.iter().map(|e| e.delta).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn a_bad_sample_with_a_non_null_value_is_still_ignored() {
        // Quality is the primary condition: a Bad sample must be ignored even
        // if it carries a plausible value, not only when the value is null.
        let r = rule(RuleKind::RisingEdge);
        let mut state = RuleState::default();
        evaluate(&r, &mut state, &good(b(true), 0));
        assert!(evaluate(&r, &mut state, &sample(b(false), Quality::Bad, 1)).is_empty());
        assert_eq!(state.last, Some(Value::Bool(true)));
        // had the bad false been taken, this true would be a rising edge.
        assert!(evaluate(&r, &mut state, &good(b(true), 2)).is_empty());

        let c = rule(RuleKind::CounterDelta { max_step: 100 });
        let mut state = RuleState::default();
        evaluate(&c, &mut state, &good(Value::Int(10), 0));
        assert!(evaluate(&c, &mut state, &sample(Value::Int(0), Quality::Bad, 1)).is_empty());
        assert_eq!(state.last, Some(Value::Int(10)));
        let out = evaluate(&c, &mut state, &good(Value::Int(12), 2));
        assert_eq!(out.iter().map(|e| e.delta).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn a_good_or_stale_null_is_ignored_and_does_not_overwrite_last() {
        // The Null half of the guard, independent of quality: a null carries
        // nothing to compare, and storing it would leave the next real value
        // with a Null previous, silently missing a genuine edge or count.
        for quality in [Quality::Good, Quality::Stale] {
            let r = rule(RuleKind::RisingEdge);
            let mut state = RuleState::default();
            evaluate(&r, &mut state, &good(b(false), 0));
            assert!(evaluate(&r, &mut state, &sample(Value::Null, quality, 1)).is_empty());
            assert_eq!(state.last, Some(Value::Bool(false)), "{quality:?}");
            assert_eq!(evaluate(&r, &mut state, &good(b(true), 2)).len(), 1);

            let c = rule(RuleKind::CounterDelta { max_step: 100 });
            let mut state = RuleState::default();
            evaluate(&c, &mut state, &good(Value::Int(10), 0));
            assert!(evaluate(&c, &mut state, &sample(Value::Null, quality, 1)).is_empty());
            assert_eq!(state.last, Some(Value::Int(10)), "{quality:?}");
            let out = evaluate(&c, &mut state, &good(Value::Int(12), 2));
            assert_eq!(out.iter().map(|e| e.delta).collect::<Vec<_>>(), vec![2]);
        }
    }

    #[test]
    fn threshold_equality_is_not_above_and_not_a_crossing_from_above() {
        let r = rule(RuleKind::Threshold { above: 10.0 });
        let v = Value::Real;
        let eps = 1e-9;
        // Sitting exactly on the threshold is not above it.
        assert_eq!(run(&r, vec![v(9.0), v(10.0)]), Vec::<i64>::new());
        // Starting on the threshold and rising past it is a crossing.
        assert_eq!(run(&r, vec![v(10.0), v(10.0 + eps)]), vec![1]);
        // Having touched it from below, the next step above still fires once.
        assert_eq!(run(&r, vec![v(9.0), v(10.0), v(10.0 + eps)]), vec![1]);
    }

    #[test]
    fn rule_state_survives_a_serde_round_trip() {
        for last in [
            None,
            Some(Value::Bool(true)),
            Some(Value::Int(42)),
            Some(Value::Real(1.5)),
        ] {
            let s = RuleState { last };
            let json = serde_json::to_string(&s).unwrap();
            let back: RuleState = serde_json::from_str(&json).unwrap();
            assert_eq!(back, s, "{json}");
        }
    }
}
