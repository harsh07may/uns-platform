//! KPI folding: the top layer. A window's emissions go in, one number a
//! dashboard will show comes out — or nothing, when the window gives no basis
//! for a number. A KPI that quietly reads zero is worse than no KPI.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{AttrId, Kpi, KpiInput, KpiKind, ShiftCalendar, Value};
use crate::rule::Emission;
use crate::transform::Quality;
use crate::window::{window_span, WindowKey};

/// One KPI's running state for one window. Serializable so a restart resumes
/// a shift rather than resetting it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowAccum {
    sums: Vec<i64>,
    overflowed: bool,
    events: Vec<(DateTime<Utc>, i64)>,
    track: Option<StateTrack>,
    in_state_ms: i64,
    worst: Option<Quality>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StateTrack {
    last_ts: DateTime<Utc>,
    in_state: bool,
}

/// A finished KPI. `ts` is the end of its window, never the event that
/// happened to close it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KpiValue {
    pub value: Value,
    pub unit: Option<String>,
    pub quality: Quality,
    pub ts: DateTime<Utc>,
}

fn note(acc: &mut WindowAccum, q: Quality) {
    acc.worst = Some(acc.worst.map_or(q, |w| w.max(q)));
}

/// Fold one emission into the window.
///
/// Only emissions of an event this KPI reads count, and only `Good` ones
/// contribute to the number. A `Stale` or `Bad` one is left out of the number
/// but still taints the window's quality, because the number is then built
/// from less than happened.
pub fn fold(acc: &mut WindowAccum, kpi: &Kpi, e: &Emission) {
    if acc.sums.len() < kpi.inputs.len() {
        acc.sums.resize(kpi.inputs.len(), 0);
    }
    for (i, input) in kpi.inputs.iter().enumerate() {
        let KpiInput::Event(name) = input else {
            continue;
        };
        if *name != e.event {
            continue;
        }
        note(acc, e.quality);
        if e.quality != Quality::Good {
            continue;
        }
        match acc.sums[i].checked_add(e.delta) {
            Some(n) => acc.sums[i] = n,
            None => acc.overflowed = true,
        }
        if kpi.kind == KpiKind::CycleTime && i == 0 && e.delta > 0 {
            acc.events.push((e.ts, e.delta));
        }
    }
}

/// Fold one attribute sample, for the kinds that measure the time an
/// attribute held a value (`TimeInState`, and the availability of `Oee`).
///
/// The first usable sample only seeds the state: what the attribute held
/// before it is not known to this window.
pub fn fold_attr(
    acc: &mut WindowAccum,
    kpi: &Kpi,
    attr: AttrId,
    value: &Value,
    ts: DateTime<Utc>,
    quality: Quality,
) {
    if !matches!(kpi.kind, KpiKind::TimeInState | KpiKind::Oee) {
        return;
    }
    let Some(KpiInput::Attr {
        attr: wanted,
        equals: Some(equals),
    }) = kpi.inputs.first()
    else {
        return;
    };
    if *wanted != attr {
        return;
    }
    note(acc, quality);
    if quality != Quality::Good || *value == Value::Null {
        return;
    }
    if let Some(t) = &acc.track {
        // An out-of-order sample cannot be placed against a clock that has
        // already moved on.
        if ts < t.last_ts {
            return;
        }
        if t.in_state {
            acc.in_state_ms = acc
                .in_state_ms
                .saturating_add((ts - t.last_ts).num_milliseconds());
        }
    }
    acc.track = Some(StateTrack {
        last_ts: ts,
        in_state: value == equals,
    });
}

/// The KPI for a sealed window, or `None` when the window gives no basis for a
/// number. `None` is never a zero in disguise: where zero is the true answer
/// it is returned as zero.
pub fn finish(
    acc: &WindowAccum,
    kpi: &Kpi,
    window: &WindowKey,
    cal: &ShiftCalendar,
) -> Option<KpiValue> {
    if acc.overflowed {
        return None;
    }
    let (start, end) = window_span(cal, window)?;
    let len_s = (end - start).num_milliseconds() as f64 / 1000.0;
    if len_s <= 0.0 {
        return None;
    }
    let sum = |i: usize| acc.sums.get(i).copied().unwrap_or(0);

    let value = match kpi.kind {
        KpiKind::Count => Value::Int(sum(0)),
        KpiKind::Ratio => {
            let den = sum(1);
            if den == 0 {
                return None;
            }
            Value::Real(sum(0) as f64 / den as f64)
        }
        KpiKind::Rate => Value::Real(sum(0) as f64 / (len_s / 3600.0)),
        KpiKind::TimeInState => Value::Real(in_state_s(acc, end)?),
        KpiKind::CycleTime => Value::Real(median_cycle_s(acc)?),
        KpiKind::Oee => {
            let ideal = kpi
                .ideal_cycle_time_s
                .filter(|t| t.is_finite() && *t > 0.0)?;
            let avail_s = in_state_s(acc, end)?;
            let (made, rejected) = (sum(1), sum(2));
            if rejected > made || made < 0 {
                return None;
            }
            if made == 0 {
                Value::Real(0.0)
            } else {
                if avail_s <= 0.0 {
                    return None;
                }
                let availability = avail_s / len_s;
                let performance = ideal * made as f64 / avail_s;
                let quality = (made - rejected) as f64 / made as f64;
                let oee = availability * performance * quality;
                // Deliberately not clamped, and quality is left alone:
                // an OEE above 1 is impossible, and hiding it under a
                // plausible 100% would be a quiet lie. Say so where it can
                // be found.
                if oee > 1.0 {
                    tracing::warn!(
                        kpi = kpi.id.0,
                        path = %kpi.path,
                        window = ?window,
                        oee,
                        "oee above 1.0: more units were counted than the ideal cycle time \
                         allows in the available time; an outage's counter increment has \
                         probably landed in this window, or the ideal cycle time is wrong"
                    );
                }
                Value::Real(oee)
            }
        }
    };
    Some(KpiValue {
        value,
        unit: kpi.unit.clone(),
        quality: acc.worst.unwrap_or(Quality::Good),
        ts: end,
    })
}

/// Seconds the attribute held its value, the last state held to the window
/// end. `None` if it was never observed.
fn in_state_s(acc: &WindowAccum, end: DateTime<Utc>) -> Option<f64> {
    let t = acc.track.as_ref()?;
    let mut ms = acc.in_state_ms;
    if t.in_state && end > t.last_ts {
        ms = ms.saturating_add((end - t.last_ts).num_milliseconds());
    }
    Some(ms as f64 / 1000.0)
}

/// Median of the per-unit interval between successive events. An interval
/// closed by an emission of `delta` units is that many cycles. The median
/// rather than the mean, so one long stop does not become the cycle time.
fn median_cycle_s(acc: &WindowAccum) -> Option<f64> {
    if acc.events.len() < 2 {
        return None;
    }
    let mut events = acc.events.clone();
    events.sort_by_key(|(ts, _)| *ts);
    let mut intervals: Vec<f64> = events
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).num_milliseconds() as f64 / 1000.0 / w[1].1 as f64)
        .collect();
    intervals.sort_by(f64::total_cmp);
    let n = intervals.len();
    Some(if n % 2 == 1 {
        intervals[n / 2]
    } else {
        (intervals[n / 2 - 1] + intervals[n / 2]) / 2.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{KpiId, Tz};
    use crate::window::window_for;
    use chrono::{NaiveTime, TimeZone};

    /// Two windows a day: 00:00-01:00 (one hour) and 01:00-24:00 (23 hours).
    fn cal() -> ShiftCalendar {
        ShiftCalendar {
            tz: Tz::UTC,
            starts: vec![
                NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
                NaiveTime::from_hms_opt(1, 0, 0).unwrap(),
            ],
        }
    }

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 5, h, m, s).unwrap()
    }

    fn short_window() -> WindowKey {
        window_for(&cal(), at(0, 10, 0))
    }

    fn long_window() -> WindowKey {
        window_for(&cal(), at(5, 0, 0))
    }

    fn ev(name: &str) -> KpiInput {
        KpiInput::Event(name.into())
    }

    fn state(attr: u32, equals: &str) -> KpiInput {
        KpiInput::Attr {
            attr: AttrId(attr),
            equals: Some(Value::Text(equals.into())),
        }
    }

    fn kpi(kind: KpiKind, inputs: Vec<KpiInput>, ideal: Option<f64>) -> Kpi {
        Kpi {
            id: KpiId(1),
            path: "r/kpi/k".into(),
            kind,
            inputs,
            unit: Some("u".into()),
            ideal_cycle_time_s: ideal,
        }
    }

    fn em(event: &str, delta: i64, ts: DateTime<Utc>, quality: Quality) -> Emission {
        Emission {
            event: event.into(),
            delta,
            ts,
            quality,
        }
    }

    fn good(event: &str, delta: i64, ts: DateTime<Utc>) -> Emission {
        em(event, delta, ts, Quality::Good)
    }

    fn run(k: &Kpi, window: &WindowKey, emissions: &[Emission]) -> Option<KpiValue> {
        let mut acc = WindowAccum::default();
        for e in emissions {
            fold(&mut acc, k, e);
        }
        finish(&acc, k, window, &cal())
    }

    fn val(v: Option<KpiValue>) -> Value {
        v.expect("a value").value
    }

    fn real(v: Option<KpiValue>) -> f64 {
        match val(v) {
            Value::Real(r) => r,
            other => panic!("expected a real, got {other:?}"),
        }
    }

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    /// `n` good events spread over the short window.
    fn events(name: &str, n: i64) -> Vec<Emission> {
        (0..n)
            .map(|i| good(name, 1, at(0, 0, 0) + chrono::Duration::seconds(i)))
            .collect()
    }

    // ---- count -----------------------------------------------------------

    #[test]
    fn count_counts_its_event() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let v = run(
            &k,
            &short_window(),
            &[
                good("a", 2, at(0, 1, 0)),
                good("b", 9, at(0, 2, 0)),
                good("a", 1, at(0, 3, 0)),
                good("a", 4, at(0, 4, 0)),
            ],
        );
        assert_eq!(val(v), Value::Int(7));
    }

    #[test]
    fn count_of_a_window_with_no_events_is_a_true_zero() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let v = run(&k, &short_window(), &[]).unwrap();
        assert_eq!(v.value, Value::Int(0));
        assert_eq!(v.quality, Quality::Good);
    }

    #[test]
    fn count_carries_its_unit() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let v = run(&k, &short_window(), &[good("a", 1, at(0, 1, 0))]).unwrap();
        assert_eq!(v.unit.as_deref(), Some("u"));
    }

    // ---- ratio -----------------------------------------------------------

    #[test]
    fn ratio_of_two_counts_is_a_fraction_and_is_none_when_the_denominator_is_zero() {
        let k = kpi(KpiKind::Ratio, vec![ev("n"), ev("d")], None);
        let mut es = events("n", 1);
        es.extend(events("d", 4));
        approx(real(run(&k, &short_window(), &es)), 0.25);

        // Numerator seen, denominator never: no answer, not 0 and not inf.
        assert_eq!(run(&k, &short_window(), &events("n", 3)), None);
        assert_eq!(run(&k, &short_window(), &[]), None);
    }

    #[test]
    fn ratio_with_a_denominator_of_one_is_the_numerator() {
        let k = kpi(KpiKind::Ratio, vec![ev("n"), ev("d")], None);
        let mut es = events("n", 1);
        es.extend(events("d", 1));
        approx(real(run(&k, &short_window(), &es)), 1.0);
    }

    #[test]
    fn ratio_with_a_zero_numerator_and_a_real_denominator_is_a_true_zero() {
        let k = kpi(KpiKind::Ratio, vec![ev("n"), ev("d")], None);
        approx(real(run(&k, &short_window(), &events("d", 2))), 0.0);
    }

    // ---- rate ------------------------------------------------------------

    #[test]
    fn rate_is_per_hour_over_the_window_elapsed() {
        let k = kpi(KpiKind::Rate, vec![ev("a")], None);
        approx(real(run(&k, &short_window(), &events("a", 6))), 6.0);
        // 46 events over the 23 hour window is 2 an hour, not 46.
        let es: Vec<_> = (0..46).map(|i| good("a", 1, at(2, 0, i))).collect();
        approx(real(run(&k, &long_window(), &es)), 2.0);
    }

    // ---- time in state ---------------------------------------------------

    fn feed(acc: &mut WindowAccum, k: &Kpi, attr: u32, v: &str, ts: DateTime<Utc>, q: Quality) {
        fold_attr(acc, k, AttrId(attr), &Value::Text(v.into()), ts, q);
    }

    #[test]
    fn time_in_state_sums_the_time_an_attribute_held_a_value() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "run", at(0, 0, 0), Quality::Good);
        feed(&mut acc, &k, 1, "stop", at(0, 20, 0), Quality::Good);
        // another attribute entirely: must not move the clock
        feed(&mut acc, &k, 2, "run", at(0, 25, 0), Quality::Good);
        feed(&mut acc, &k, 1, "run", at(0, 30, 0), Quality::Good);
        // 20 min, then 30 min held to the window end.
        let v = finish(&acc, &k, &short_window(), &cal());
        approx(real(v), 3000.0);
    }

    #[test]
    fn time_in_state_is_zero_when_the_attribute_was_seen_but_never_held_the_value() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "stop", at(0, 0, 0), Quality::Good);
        approx(real(finish(&acc, &k, &short_window(), &cal())), 0.0);
    }

    #[test]
    fn time_in_state_is_none_when_the_attribute_was_never_seen() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let acc = WindowAccum::default();
        assert_eq!(finish(&acc, &k, &short_window(), &cal()), None);
    }

    #[test]
    fn time_in_state_ignores_a_stale_sample_and_flags_the_window() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "run", at(0, 0, 0), Quality::Good);
        // A stale "stop" must not end the run.
        feed(&mut acc, &k, 1, "stop", at(0, 30, 0), Quality::Stale);
        let v = finish(&acc, &k, &short_window(), &cal()).unwrap();
        assert_eq!(v.quality, Quality::Stale);
        approx(real(Some(v)), 3600.0);
    }

    #[test]
    fn an_out_of_order_attribute_sample_does_not_rewind_the_clock() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "stop", at(0, 10, 0), Quality::Good);
        feed(&mut acc, &k, 1, "run", at(0, 40, 0), Quality::Good);
        // arrives late, stamped before the last one: must be dropped, not
        // allowed to reset the held state to "stop" or move the clock back.
        feed(&mut acc, &k, 1, "stop", at(0, 20, 0), Quality::Good);
        approx(real(finish(&acc, &k, &short_window(), &cal())), 1200.0);
    }

    #[test]
    fn a_null_attribute_sample_does_not_end_the_state() {
        let k = kpi(KpiKind::TimeInState, vec![state(1, "run")], None);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "run", at(0, 0, 0), Quality::Good);
        fold_attr(
            &mut acc,
            &k,
            AttrId(1),
            &Value::Null,
            at(0, 30, 0),
            Quality::Good,
        );
        approx(real(finish(&acc, &k, &short_window(), &cal())), 3600.0);
    }

    #[test]
    fn a_count_that_overflows_is_none_not_a_wrapped_or_clamped_number() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let es = [good("a", i64::MAX, at(0, 1, 0)), good("a", 1, at(0, 2, 0))];
        assert_eq!(run(&k, &short_window(), &es), None);
    }

    // ---- cycle time ------------------------------------------------------

    fn cyc(secs: &[u32]) -> Vec<Emission> {
        secs.iter()
            .map(|s| good("c", 1, at(0, 0, 0) + chrono::Duration::seconds(*s as i64)))
            .collect()
    }

    #[test]
    fn cycle_time_is_the_median_interval_between_its_event() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        // intervals 10, 20, 10: median 10 (the mean would be 13.3)
        approx(real(run(&k, &short_window(), &cyc(&[0, 10, 30, 40]))), 10.0);
    }

    #[test]
    fn cycle_time_of_an_even_interval_count_is_the_mean_of_the_middle_two() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        // intervals 10, 30
        approx(real(run(&k, &short_window(), &cyc(&[0, 10, 40]))), 20.0);
        // intervals 10, 20, 30, 100
        approx(
            real(run(&k, &short_window(), &cyc(&[0, 10, 30, 60, 160]))),
            25.0,
        );
    }

    #[test]
    fn cycle_time_with_exactly_two_events_is_their_interval() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        approx(real(run(&k, &short_window(), &cyc(&[5, 35]))), 30.0);
    }

    #[test]
    fn cycle_time_with_fewer_than_two_events_is_none() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        assert_eq!(run(&k, &short_window(), &cyc(&[5])), None);
        assert_eq!(run(&k, &short_window(), &[]), None);
    }

    #[test]
    fn cycle_time_does_not_depend_on_arrival_order() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        approx(real(run(&k, &short_window(), &cyc(&[40, 0, 30, 10]))), 10.0);
    }

    #[test]
    fn cycle_time_splits_an_interval_across_a_counter_jump() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        let es = [good("c", 1, at(0, 0, 0)), good("c", 3, at(0, 1, 0))];
        approx(real(run(&k, &short_window(), &es)), 20.0);
    }

    #[test]
    fn cycle_time_ignores_a_zero_delta_emission() {
        // A delta of 0 would divide an interval by zero and give infinity.
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        let mut es = cyc(&[0, 10]);
        es.push(good("c", 0, at(0, 0, 20)));
        approx(real(run(&k, &short_window(), &es)), 10.0);
    }

    #[test]
    fn cycle_time_ignores_other_events() {
        let k = kpi(KpiKind::CycleTime, vec![ev("c")], None);
        let mut es = cyc(&[0, 10]);
        es.push(good("other", 1, at(0, 0, 5)));
        approx(real(run(&k, &short_window(), &es)), 10.0);
    }

    // ---- oee -------------------------------------------------------------

    fn oee_kpi(ideal: Option<f64>) -> Kpi {
        kpi(
            KpiKind::Oee,
            vec![state(1, "run"), ev("made"), ev("rej")],
            ideal,
        )
    }

    /// Run for `up_secs` from the window start, then stop; with `made` units
    /// produced and `rej` rejected.
    fn oee(ideal: Option<f64>, up_secs: i64, made: i64, rej: i64) -> Option<KpiValue> {
        let k = oee_kpi(ideal);
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "run", at(0, 0, 0), Quality::Good);
        feed(
            &mut acc,
            &k,
            1,
            "stop",
            at(0, 0, 0) + chrono::Duration::seconds(up_secs),
            Quality::Good,
        );
        if made > 0 {
            fold(&mut acc, &k, &good("made", made, at(0, 5, 0)));
        }
        if rej > 0 {
            fold(&mut acc, &k, &good("rej", rej, at(0, 6, 0)));
        }
        finish(&acc, &k, &short_window(), &cal())
    }

    #[test]
    fn oee_multiplies_availability_performance_and_quality() {
        // A = 1800/3600 = .5; P = 10*90/1800 = .5; Q = 81/90 = .9
        approx(real(oee(Some(10.0), 1800, 90, 9)), 0.5 * 0.5 * 0.9);
    }

    #[test]
    fn oee_with_every_factor_exactly_one_is_one() {
        // A = 1; P = 10*360/3600 = 1; Q = 1
        approx(real(oee(Some(10.0), 3600, 360, 0)), 1.0);
    }

    #[test]
    fn oee_with_only_availability_exactly_one() {
        // A = 1; P = 10*180/3600 = .5; Q = .8
        approx(real(oee(Some(10.0), 3600, 180, 36)), 0.4);
    }

    #[test]
    fn oee_with_only_performance_exactly_one() {
        // A = .5; P = 10*180/1800 = 1; Q = .5
        approx(real(oee(Some(10.0), 1800, 180, 90)), 0.25);
    }

    #[test]
    fn oee_with_only_quality_exactly_one() {
        // A = .5; P = 10*90/1800 = .5; Q = 1
        approx(real(oee(Some(10.0), 1800, 90, 0)), 0.25);
    }

    #[test]
    fn oee_above_one_is_reported_uncapped() {
        // A = .5; P = 10*720/1800 = 4; Q = 1; product 2. The excess is deliberate: an
        // OEE over 100% means a wrong ideal cycle time or an outage's counter
        // increment landing in this window, and clamping it would hide that
        // behind a plausible-looking number.
        let v = real(oee(Some(10.0), 1800, 720, 0));
        assert!(v > 1.0);
        approx(v, 2.0);
    }

    #[test]
    fn oee_with_quality_exactly_zero_is_a_true_zero() {
        // every unit rejected
        approx(real(oee(Some(10.0), 1800, 90, 90)), 0.0);
    }

    #[test]
    fn oee_of_a_line_that_was_up_and_made_nothing_is_a_true_zero() {
        approx(real(oee(Some(10.0), 1800, 0, 0)), 0.0);
    }

    #[test]
    fn oee_of_a_line_that_was_never_up_and_made_nothing_is_a_true_zero() {
        approx(real(oee(Some(10.0), 0, 0, 0)), 0.0);
    }

    #[test]
    fn oee_is_none_when_units_were_made_with_no_available_time() {
        // performance would divide by zero available time
        assert_eq!(oee(Some(10.0), 0, 5, 0), None);
    }

    #[test]
    fn oee_is_none_when_more_were_rejected_than_made() {
        assert_eq!(oee(Some(10.0), 1800, 5, 6), None);
    }

    #[test]
    fn oee_is_none_when_availability_was_never_observed() {
        let k = oee_kpi(Some(10.0));
        let mut acc = WindowAccum::default();
        fold(&mut acc, &k, &good("made", 5, at(0, 5, 0)));
        assert_eq!(finish(&acc, &k, &short_window(), &cal()), None);
    }

    #[test]
    fn oee_is_none_for_a_negative_produced_count() {
        // rejected (-6) is not greater than made (-5), so only the sign check
        // refuses this.
        let k = oee_kpi(Some(10.0));
        let mut acc = WindowAccum::default();
        feed(&mut acc, &k, 1, "run", at(0, 0, 0), Quality::Good);
        fold(&mut acc, &k, &good("made", -5, at(0, 5, 0)));
        fold(&mut acc, &k, &good("rej", -6, at(0, 6, 0)));
        assert_eq!(finish(&acc, &k, &short_window(), &cal()), None);
    }

    #[test]
    fn oee_requires_an_ideal_cycle_time_and_returns_none_without_one() {
        assert_eq!(oee(None, 1800, 90, 9), None);
        assert!(oee(Some(10.0), 1800, 90, 9).is_some());
        // a non-positive or non-finite ideal is not a number to divide by
        assert_eq!(oee(Some(0.0), 1800, 90, 9), None);
        assert_eq!(oee(Some(-1.0), 1800, 90, 9), None);
        assert_eq!(oee(Some(f64::NAN), 1800, 90, 9), None);
        assert_eq!(oee(Some(f64::INFINITY), 1800, 90, 9), None);
    }

    // ---- one input -------------------------------------------------------

    #[test]
    fn a_window_with_exactly_one_input_still_folds_where_it_can() {
        let c = kpi(KpiKind::Count, vec![ev("a")], None);
        assert_eq!(
            val(run(&c, &short_window(), &events("a", 1))),
            Value::Int(1)
        );
        let r = kpi(KpiKind::Rate, vec![ev("a")], None);
        approx(real(run(&r, &short_window(), &events("a", 1))), 1.0);
        let t = kpi(KpiKind::CycleTime, vec![ev("a")], None);
        assert_eq!(run(&t, &short_window(), &events("a", 1)), None);
    }

    // ---- quality ---------------------------------------------------------

    #[test]
    fn a_window_with_a_stale_input_carries_stale_quality() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let es = [
            good("a", 1, at(0, 1, 0)),
            em("a", 5, at(0, 2, 0), Quality::Stale),
        ];
        let v = run(&k, &short_window(), &es).unwrap();
        // the stale increment is excluded from the number...
        assert_eq!(v.value, Value::Int(1));
        // ...but the number is flagged as built from an incomplete window.
        assert_eq!(v.quality, Quality::Stale);
    }

    #[test]
    fn an_all_good_window_is_good() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let v = run(&k, &short_window(), &events("a", 2)).unwrap();
        assert_eq!(v.quality, Quality::Good);
    }

    #[test]
    fn the_worst_quality_wins_and_bad_is_excluded_too() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let es = [
            em("a", 1, at(0, 1, 0), Quality::Stale),
            em("a", 7, at(0, 2, 0), Quality::Bad),
            em("a", 1, at(0, 3, 0), Quality::Stale),
        ];
        let v = run(&k, &short_window(), &es).unwrap();
        assert_eq!(v.quality, Quality::Bad);
        assert_eq!(v.value, Value::Int(0));
    }

    #[test]
    fn a_stale_event_this_kpi_does_not_read_does_not_taint_it() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let es = [
            good("a", 1, at(0, 1, 0)),
            em("other", 1, at(0, 2, 0), Quality::Stale),
        ];
        let v = run(&k, &short_window(), &es).unwrap();
        assert_eq!(v.quality, Quality::Good);
    }

    #[test]
    fn a_stale_denominator_does_not_become_a_zero_denominator_answer() {
        // Only a stale denominator: excluded, so there is no basis.
        let k = kpi(KpiKind::Ratio, vec![ev("n"), ev("d")], None);
        let mut es = events("n", 2);
        es.push(em("d", 4, at(0, 3, 0), Quality::Stale));
        assert_eq!(run(&k, &short_window(), &es), None);
    }

    // ---- ts, window ------------------------------------------------------

    #[test]
    fn a_finished_kpis_ts_is_its_window_end_not_the_triggering_event() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let (_, end) = window_span(&cal(), &short_window()).unwrap();
        let v = run(&k, &short_window(), &[good("a", 1, at(0, 17, 0))]).unwrap();
        assert_eq!(v.ts, end);
        assert_eq!(v.ts, at(1, 0, 0));
        let (_, end) = window_span(&cal(), &long_window()).unwrap();
        let v = run(&k, &long_window(), &[good("a", 1, at(5, 0, 0))]).unwrap();
        assert_eq!(v.ts, end);
    }

    #[test]
    fn a_window_key_the_calendar_does_not_know_yields_none() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let mut key = short_window();
        key.seq_in_day = 9;
        assert_eq!(run(&k, &key, &events("a", 1)), None);
    }

    // ---- checkpoint ------------------------------------------------------

    #[test]
    fn an_accumulator_survives_a_checkpoint_round_trip() {
        let k = kpi(KpiKind::Count, vec![ev("a")], None);
        let mut acc = WindowAccum::default();
        fold(&mut acc, &k, &em("a", 3, at(0, 1, 0), Quality::Good));
        fold(&mut acc, &k, &em("a", 1, at(0, 2, 0), Quality::Stale));
        let json = serde_json::to_string(&acc).unwrap();
        let back: WindowAccum = serde_json::from_str(&json).unwrap();
        assert_eq!(back, acc);
        let v = finish(&back, &k, &short_window(), &cal()).unwrap();
        assert_eq!(v.value, Value::Int(3));
        assert_eq!(v.quality, Quality::Stale);
    }
}
