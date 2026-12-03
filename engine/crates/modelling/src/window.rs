//! Event-time windows, and the watermark that decides when one of them may be
//! sealed.
//!
//! A window closes on *event time*, never on wall clock. When the broker is
//! down the gateway buffers to local disk and replays on reconnect, so an hour
//! of hour-old timestamps can arrive in minutes; a window that sealed on wall
//! clock would already have published a KPI computed without them, and the
//! production they describe would be lost silently. So a window is sealed when
//! a watermark — the oldest event time among the sources that are still
//! contributing — has passed its end.
//!
//! Which sources are "still contributing" is the whole difficulty. Raw
//! publishing is change-of-value, so a boolean tag that has not changed for an
//! hour looks exactly like a dead source, and a watermark taken as the minimum
//! over every source a model names would never advance at all. Three signals
//! answer it, and `sealable` needs all three:
//!
//! 1. `connected` on `_meta/<gw>/health` — a hard signal, fed in through
//!    [`note_source_state`]. A source the gateway says is gone holds nothing.
//! 2. A per-source idle timeout, derived from the source's configured sampling
//!    interval by [`idle_timeout_for`]. A connected source that has published
//!    nothing for several of its own sampling intervals stops holding its
//!    window open.
//! 3. A bounded wall-clock fallback, [`DEFAULT_FALLBACK`]. On a line where
//!    *nothing* is contributing, a window seals this long after its event-time
//!    end, so a quiet plant still publishes its shift.
//!
//! One [`Watermark`] belongs to one model: every source in `per_source` and
//! every gateway in `draining` is a contributor to that model's windows, which
//! is why `sealable` needs no list of them.
//!
//! Over all of it sits the clamp in [`advance`]: a PLC with an unsynchronised
//! clock can stamp a reading hours into the future, and if that advanced the
//! watermark every open window would seal at once and a shift's KPIs would be
//! computed from a fraction of the shift. Event time is therefore never
//! allowed past wall clock, and the occurrence is counted.

use std::collections::{HashMap, HashSet};

use chrono::{
    DateTime, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone,
    Timelike, Utc,
};
use serde::{Deserialize, Serialize};

use crate::model::{GatewayId, ShiftCalendar, SourceId};
use crate::rule::Emission;

/// How long after a window's event-time end a model with nothing contributing
/// seals it anyway.
///
/// Per model, not global: a line sampled once a minute and a line sampled ten
/// times a second do not want one horizon. There is nowhere in the model
/// schema to author it yet, so it is threaded in as `sealable`'s `fallback`
/// argument and this is the value a caller with nothing configured passes.
/// Sixty seconds is late enough that a busy model's windows seal on event time
/// (the path that counts), and short enough that a quiet shift's KPI is not an
/// hour stale.
pub const DEFAULT_FALLBACK: Duration = Duration::seconds(60);

/// The floor under [`idle_timeout_for`]. A source may ask its server for the
/// fastest sampling it can manage, which the gateway config spells as an
/// interval of 0; three times nothing would idle a source out between two of
/// its own samples.
pub const MIN_IDLE_TIMEOUT: Duration = Duration::seconds(10);

/// How many of its own sampling intervals a source may go quiet for before it
/// stops holding its window open. Three leaves room for one lost publish.
const IDLE_INTERVALS: i32 = 3;

/// One shift of one local day: the unit a KPI is computed over.
///
/// `shift` is the shift's local start time, which is the only name a
/// [`ShiftCalendar`] gives a shift. `local_date` is the date the shift started
/// on in the model's timezone, so a night shift running past midnight is one
/// window and not two.
///
/// `seq_in_day` is the shift's position among the windows that begin on that
/// local date, in order: 0 for the first of the day, 1 for the second. It is
/// not merely redundant with `shift`, which is why it is here — when a
/// fall-back takes the clock back over a shift boundary, that one local time
/// starts two windows on one date, and without `seq_in_day` the second would
/// land on top of the first.
///
/// `Eq + Hash` so a map of open windows can be keyed on it, and
/// `Serialize`/`Deserialize` so that map can be checkpointed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowKey {
    pub shift: String,
    pub local_date: NaiveDate,
    pub seq_in_day: u8,
}

/// How far event time has got, per source, and which gateways are still
/// replaying a backlog.
///
/// One of these belongs to one model. It is the engine's whole memory of how
/// far event time has got, so every field is serializable and a restart
/// resumes from the event time each source had reached rather than from
/// nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watermark {
    /// The newest event time seen from each source, never past wall clock and
    /// never going backwards.
    pub per_source: HashMap<SourceId, DateTime<Utc>>,
    /// Gateways whose `buffer_depth` was last reported non-zero: they are
    /// replaying buffered samples, so event time inside an open window is
    /// still on its way.
    pub draining: HashSet<GatewayId>,
    /// Sources `_meta/<gw>/health` last reported as not connected. Kept apart
    /// from `per_source` so that a source which comes back holds its window
    /// again from the event time it had reached.
    #[serde(default)]
    pub disconnected: HashSet<SourceId>,
    /// `future_timestamps_total`: samples whose event time was ahead of wall
    /// clock and were clamped. Non-zero means a PLC clock needs attention;
    /// this is the same risk `clock_skew_ms` on `_meta/<gw>/health` reports.
    #[serde(default)]
    pub future_timestamps_total: u64,
}

/// The window an event time falls in.
///
/// Total by construction: an empty `starts` is one 24-hour shift from 00:00,
/// so every calendar has at least one shift start on every local date and
/// every instant is inside some window.
pub fn window_for(cal: &ShiftCalendar, ts: DateTime<Utc>) -> WindowKey {
    // The search runs backwards from the day after the one `ts` falls in, so
    // the first start it finds at or before `ts` is the latest such start.
    // Tomorrow is included because a start the spring-forward gap pushed later
    // can resolve to an instant on the following local date. The local
    // conversion only has to seed the search within a day of the right date:
    // it is the span searched, not the seed, that makes this correct.
    let on = ts.with_timezone(&cal.tz).date_naive();
    for back in 0..=3 {
        let date = on + Duration::days(1 - back);
        let starts = shift_starts(cal, date);
        if let Some((seq, start)) = starts.iter().enumerate().rev().find(|(_, s)| s.at <= ts) {
            return key_of(start, date, seq);
        }
    }
    // Unreachable: a shift starting on `on - 2` days begins more than a day
    // before any instant whose local date is `on`. Keyed rather than panicked,
    // so a calendar nobody anticipated degrades instead of stopping the
    // engine.
    let date = on - Duration::days(2);
    let starts = shift_starts(cal, date);
    key_of(&starts[0], date, 0)
}

/// The window an emission belongs to, which is the window its *event* time
/// falls in — the whole point of a watermark is that this is not the window
/// that happens to be open when the emission is handled.
pub fn window_for_emission(cal: &ShiftCalendar, emission: &Emission) -> WindowKey {
    window_for(cal, emission.ts)
}

/// The half-open UTC interval `[start, end)` a key covers, or `None` if the
/// key names no window in this calendar — a key written under a model revision
/// whose shifts have since been re-authored, for instance.
pub fn window_span(cal: &ShiftCalendar, key: &WindowKey) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let starts = shift_starts(cal, key.local_date);
    let seq = key.seq_in_day as usize;
    let start = starts.get(seq)?;
    if shift_name(start.local) != key.shift {
        return None;
    }
    let end = match starts.get(seq + 1) {
        Some(next) => next.at,
        // The next window begins on the next local date, which always has at
        // least one start.
        None => {
            shift_starts(cal, key.local_date + Duration::days(1))
                .first()?
                .at
        }
    };
    Some((start.at, end))
}

/// Record a sample's event time against its source.
///
/// Two rules, and both matter more than they look:
///
/// - Event time is clamped to `now`. A skewed PLC clock must not be able to
///   seal every open window at once, so a timestamp from the future is
///   recorded as the present and counted on `future_timestamps_total`.
/// - A source's watermark never goes backwards. A replay arrives
///   oldest-first; letting an old timestamp rewind a source would reopen
///   progress the engine had already made and make sealing non-monotonic.
pub fn advance(w: &mut Watermark, src: &SourceId, ts: DateTime<Utc>, now: DateTime<Utc>) {
    let ts = if ts > now {
        w.future_timestamps_total += 1;
        now
    } else {
        ts
    };
    let at = w.per_source.entry(src.clone()).or_insert(ts);
    if ts > *at {
        *at = ts;
    }
}

/// Record a gateway's `buffer_depth` from `_meta/<gw>/metrics`, which the
/// gateway publishes every ten seconds and which is non-zero exactly while it
/// is replaying a backlog.
pub fn note_buffer_depth(w: &mut Watermark, gw: &GatewayId, depth: u64) {
    if depth == 0 {
        w.draining.remove(gw);
    } else {
        w.draining.insert(gw.clone());
    }
}

/// Record a source's `connected` flag from `_meta/<gw>/health`.
///
/// This is deliberately the only thing that changes a source's connected
/// state: the health topic is retained and authoritative, and a sample
/// arriving is not taken as a contradiction of it.
pub fn note_source_state(w: &mut Watermark, src: &SourceId, connected: bool) {
    if connected {
        w.disconnected.remove(src);
    } else {
        w.disconnected.insert(src.clone());
    }
}

/// The idle timeout for a source whose tags are sampled every
/// `sampling_interval` — [`IDLE_INTERVALS`] of them, and never less than
/// [`MIN_IDLE_TIMEOUT`].
///
/// `sealable` takes one timeout for the model because the watermark it reads is
/// the model's; a caller with sources on different intervals derives each one
/// here and passes the longest, which is the only choice that cannot drop a
/// slow source's data.
pub fn idle_timeout_for(sampling_interval: Duration) -> Duration {
    (sampling_interval * IDLE_INTERVALS).max(MIN_IDLE_TIMEOUT)
}

/// Whether the window `key` names may be sealed and its KPIs published.
///
/// `idle_after` is how long a connected source may publish nothing before it
/// stops holding the window open ([`idle_timeout_for`]); `fallback` is the
/// wall-clock horizon used when nothing at all is contributing
/// ([`DEFAULT_FALLBACK`]).
pub fn sealable(
    w: &Watermark,
    key: &WindowKey,
    cal: &ShiftCalendar,
    now: DateTime<Utc>,
    idle_after: Duration,
    fallback: Duration,
) -> bool {
    // A gateway replaying its buffer is about to deliver event time that may
    // fall inside this window — this is the one-hour drill, 3.6 million
    // messages of hour-old timestamps. Nothing is sealable until it has
    // drained, whatever the rest of the model says.
    if !w.draining.is_empty() {
        return false;
    }
    let Some((_, end)) = window_span(cal, key) else {
        return false;
    };
    let contributing = w
        .per_source
        .iter()
        .filter(|(src, _)| !w.disconnected.contains(*src))
        .filter(|(_, at)| now - **at <= idle_after)
        .map(|(_, at)| *at)
        .min();
    match contributing {
        // Event time has passed the window's end on every source that is still
        // feeding it.
        Some(watermark) => watermark >= end,
        // Nothing is contributing: a line that is quiet, or down, or whose
        // tags simply have not changed. Seal on the bounded wall-clock
        // horizon rather than never.
        None => now - end >= fallback,
    }
}

/// One shift start, as a local time and the instant it happened.
#[derive(Debug, Clone, Copy)]
struct Start {
    local: NaiveTime,
    at: DateTime<Utc>,
}

fn key_of(start: &Start, date: NaiveDate, seq: usize) -> WindowKey {
    // A local date holding 256 shift starts would need one every five
    // minutes, and `seq_in_day` is a `u8`. Truncating it would be the worst
    // of the three outcomes, because two windows would silently collide on
    // one key; so this fails loudly where a test can see it and saturates
    // rather than wrapping in a release build. The cap itself belongs in
    // `model::validate`, which is where a calendar is rejected.
    let seq_in_day = match u8::try_from(seq) {
        Ok(seq_in_day) => seq_in_day,
        Err(_) => {
            debug_assert!(
                false,
                "{date} has more shift starts than a window key can number"
            );
            u8::MAX
        }
    };
    WindowKey {
        shift: shift_name(start.local),
        local_date: date,
        seq_in_day,
    }
}

/// A shift's name: its local start time, to the second only when it has one,
/// so the everyday `06:00` stays readable while `06:00:30` cannot collide
/// with it.
fn shift_name(local: NaiveTime) -> String {
    if local.second() == 0 {
        local.format("%H:%M").to_string()
    } else {
        local.format("%H:%M:%S").to_string()
    }
}

/// Every shift start configured for `date`, in the order they happened.
///
/// Resolution is left to the timezone database rather than to arithmetic on
/// offsets, which is what makes the two awkward days work:
///
/// - A local time a fall-back repeats starts two windows, the earlier instant
///   first, so the repeated hour is a window of its own.
/// - A local time a spring-forward skipped never happens, so its shift starts
///   when the clock has gone past it. Sorting by instant then means a start
///   inside the gap can follow one configured after it; the windows stay
///   contiguous and non-overlapping, which is what a KPI needs.
fn shift_starts(cal: &ShiftCalendar, date: NaiveDate) -> Vec<Start> {
    // An empty `starts` is one 24-hour shift from 00:00 — the default both
    // shipped fixtures use.
    let default = [NaiveTime::MIN];
    let configured: &[NaiveTime] = if cal.starts.is_empty() {
        &default
    } else {
        &cal.starts
    };

    let mut out = Vec::with_capacity(configured.len());
    for &local in configured {
        let at = date.and_time(local);
        match cal.tz.from_local_datetime(&at) {
            LocalResult::Single(dt) => out.push(Start {
                local,
                at: dt.to_utc(),
            }),
            LocalResult::Ambiguous(first, second) => {
                out.push(Start {
                    local,
                    at: first.to_utc(),
                });
                out.push(Start {
                    local,
                    at: second.to_utc(),
                });
            }
            LocalResult::None => out.push(Start {
                local,
                at: after_gap(cal, at),
            }),
        }
    }
    out.sort_by_key(|s| s.at);
    out
}

/// The instant a shift starts whose configured local time a spring-forward
/// skipped: the clock reads it in the offset it was quoted in, which is the
/// one in force before the jump.
fn after_gap(cal: &ShiftCalendar, local: NaiveDateTime) -> DateTime<Utc> {
    // A day back is safely before the transition whichever side of it `local`
    // is read as, and a day is longer than any offset, so this is the offset
    // the author of the calendar meant.
    let before = cal
        .tz
        .offset_from_utc_datetime(&(local - Duration::days(1)));
    let seconds = i64::from(before.fix().local_minus_utc());
    Utc.from_utc_datetime(&(local - Duration::seconds(seconds)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Tz;
    use crate::transform::Quality;
    use chrono::TimeZone;

    fn cal(tz: Tz, starts: &[(u32, u32)]) -> ShiftCalendar {
        ShiftCalendar {
            tz,
            starts: starts
                .iter()
                .map(|(h, m)| NaiveTime::from_hms_opt(*h, *m, 0).expect("a valid local time"))
                .collect(),
        }
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn src(name: &str) -> SourceId {
        SourceId(name.to_string())
    }

    fn gw(name: &str) -> GatewayId {
        GatewayId(name.to_string())
    }

    fn fields(key: &WindowKey) -> (&str, NaiveDate, u8) {
        (key.shift.as_str(), key.local_date, key.seq_in_day)
    }

    /// The default calendar — no starts at all, so one 24-hour shift from
    /// 00:00 — over 2026-06-15 in Chicago, and the UTC instant that window
    /// ends: midnight local on the 16th, which is 05:00Z in CDT.
    fn quiet_day() -> (ShiftCalendar, WindowKey, DateTime<Utc>) {
        let c = cal(Tz::America__Chicago, &[]);
        let key = window_for(&c, utc(2026, 6, 15, 12, 0));
        (c, key, utc(2026, 6, 16, 5, 0))
    }

    #[test]
    fn a_window_key_is_the_shift_and_its_local_date() {
        // The default both shipped fixtures use: an empty `starts`, meaning one
        // 24-hour shift from 00:00.
        let day = cal(Tz::America__Chicago, &[]);
        // 03:00Z on the 15th is 22:00 on the 14th in Chicago, so this belongs
        // to the 14th's window and not the 15th's.
        let k = window_for(&day, utc(2026, 6, 15, 3, 0));
        assert_eq!(fields(&k), ("00:00", date(2026, 6, 14), 0));

        let three = cal(Tz::America__Chicago, &[(6, 0), (14, 0), (22, 0)]);
        // 20:00Z is 15:00 CDT: the shift that started at 14:00, second of three.
        let k = window_for(&three, utc(2026, 6, 15, 20, 0));
        assert_eq!(fields(&k), ("14:00", date(2026, 6, 15), 1));
        // 08:00Z is 03:00 CDT: still the night shift that started the evening
        // before, which is keyed on the date it started.
        let k = window_for(&three, utc(2026, 6, 15, 8, 0));
        assert_eq!(fields(&k), ("22:00", date(2026, 6, 14), 2));
    }

    #[test]
    fn a_dst_fall_back_hour_yields_two_distinct_window_keys() {
        // America/Chicago falls back on 2026-11-01: 02:00 CDT becomes 01:00
        // CST, so local 01:30 happens twice, an hour apart.
        let c = cal(Tz::America__Chicago, &[(1, 30)]);
        let first = window_for(&c, utc(2026, 11, 1, 6, 35)); // 01:35 CDT
        let second = window_for(&c, utc(2026, 11, 1, 7, 35)); // 01:35 CST

        assert_ne!(first, second, "the repeated hour must not reuse one key");
        assert_eq!(fields(&first), ("01:30", date(2026, 11, 1), 0));
        assert_eq!(fields(&second), ("01:30", date(2026, 11, 1), 1));

        // And they key a map separately, which is how a shift's KPIs are held.
        let mut windows = HashMap::new();
        windows.insert(first, "first pass");
        windows.insert(second, "second pass");
        assert_eq!(windows.len(), 2);
    }

    #[test]
    fn the_repeated_hour_is_a_window_an_hour_long() {
        let c = cal(Tz::America__Chicago, &[(1, 30)]);
        let first = window_for(&c, utc(2026, 11, 1, 6, 35));
        let second = window_for(&c, utc(2026, 11, 1, 7, 35));
        // The first pass over 01:30 runs until the clock goes back to it.
        assert_eq!(
            window_span(&c, &first),
            Some((utc(2026, 11, 1, 6, 30), utc(2026, 11, 1, 7, 30)))
        );
        // The second runs the usual 24 hours, to 01:30 CST on the 2nd.
        assert_eq!(
            window_span(&c, &second),
            Some((utc(2026, 11, 1, 7, 30), utc(2026, 11, 2, 7, 30)))
        );
    }

    #[test]
    fn a_default_calendars_window_spans_the_local_day() {
        let (c, key, end) = quiet_day();
        assert_eq!(window_span(&c, &key), Some((utc(2026, 6, 15, 5, 0), end)));
    }

    #[test]
    fn a_window_ends_where_the_next_one_starts_not_24_hours_later() {
        // The day Chicago springs forward is 23 hours long, so the default
        // single-shift window over it is too.
        let day = cal(Tz::America__Chicago, &[]);
        let key = window_for(&day, utc(2026, 3, 8, 12, 0));
        assert_eq!(fields(&key), ("00:00", date(2026, 3, 8), 0));
        assert_eq!(
            window_span(&day, &key),
            // 00:00 CST on the 8th to 00:00 CDT on the 9th.
            Some((utc(2026, 3, 8, 6, 0), utc(2026, 3, 9, 5, 0)))
        );

        // And the last shift of a day ends when the next day's first shift
        // starts, which is not a day after it began.
        let three = cal(Tz::America__Chicago, &[(6, 0), (14, 0), (22, 0)]);
        let night = window_for(&three, utc(2026, 6, 16, 4, 0)); // 23:00 CDT
        assert_eq!(fields(&night), ("22:00", date(2026, 6, 15), 2));
        assert_eq!(
            window_span(&three, &night),
            Some((utc(2026, 6, 16, 3, 0), utc(2026, 6, 16, 11, 0))),
            "the 22:00 shift is eight hours, not twenty-four"
        );
    }

    #[test]
    fn a_key_the_calendar_no_longer_names_cannot_be_sealed() {
        let c = cal(Tz::America__Chicago, &[(6, 0)]);
        // A key checkpointed under a revision whose shifts have since been
        // re-authored: 22:00 is not a shift this calendar has.
        let stale = WindowKey {
            shift: "22:00".to_string(),
            local_date: date(2026, 6, 15),
            seq_in_day: 0,
        };
        assert_eq!(window_span(&c, &stale), None);
        // A sequence number past the day's shifts is just as unplaceable.
        let beyond = WindowKey {
            shift: "06:00".to_string(),
            local_date: date(2026, 6, 15),
            seq_in_day: 3,
        };
        assert_eq!(window_span(&c, &beyond), None);

        // A window the engine cannot place is not sealed, even though both the
        // watermark and the wall-clock fallback are days past anything the key
        // could have meant.
        let now = utc(2026, 6, 20, 0, 0);
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), now, now);
        assert!(!sealable(
            &w,
            &stale,
            &c,
            now,
            Duration::seconds(60),
            DEFAULT_FALLBACK
        ));
        assert!(!sealable(
            &w,
            &beyond,
            &c,
            now,
            Duration::seconds(60),
            DEFAULT_FALLBACK
        ));
    }

    #[test]
    fn every_instant_falls_in_the_span_of_its_own_window() {
        // Across both 2026 transitions, with a shift boundary inside the
        // repeated hour and another inside the hour the spring forward skips.
        let c = cal(Tz::America__Chicago, &[(1, 30), (2, 30), (9, 0), (17, 0)]);
        for (day, month) in [(8u32, 3u32), (1, 11)] {
            let mut ts = utc(2026, month, day, 0, 0) - Duration::hours(12);
            let stop = ts + Duration::hours(48);
            while ts < stop {
                assert_in_its_own_window(&c, ts);
                ts += Duration::minutes(10);
            }
        }
        // And in timezones far enough from UTC that the local date and the UTC
        // date differ for most of the day, one of them at a quarter hour.
        for tz in [Tz::Pacific__Kiritimati, Tz::Pacific__Chatham] {
            let c = cal(tz, &[(6, 0), (14, 0), (22, 0)]);
            let mut ts = utc(2026, 6, 15, 0, 0);
            let stop = ts + Duration::hours(72);
            while ts < stop {
                assert_in_its_own_window(&c, ts);
                ts += Duration::minutes(37);
            }
        }
    }

    fn assert_in_its_own_window(cal: &ShiftCalendar, ts: DateTime<Utc>) {
        let key = window_for(cal, ts);
        let (start, end) = window_span(cal, &key).expect("a window it just keyed");
        assert!(
            start <= ts && ts < end,
            "{ts} keyed {key:?}, which spans {start}..{end}"
        );
    }

    #[test]
    fn an_emission_is_windowed_by_its_event_time_not_its_arrival() {
        let c = cal(Tz::America__Chicago, &[]);
        let emission = Emission {
            event: "thing_happened".to_string(),
            delta: 1,
            ts: utc(2026, 6, 15, 4, 0),
            quality: Quality::Good,
        };
        // 04:00Z is 23:00 on the 14th in Chicago: a replay handled on the 15th
        // still belongs to the 14th.
        assert_eq!(
            fields(&window_for_emission(&c, &emission)),
            ("00:00", date(2026, 6, 14), 0)
        );
        assert_ne!(
            window_for_emission(&c, &emission),
            window_for(&c, utc(2026, 6, 15, 12, 0))
        );
    }

    #[test]
    fn the_watermark_never_exceeds_wall_clock() {
        let now = utc(2026, 6, 15, 12, 0);
        let mut w = Watermark::default();

        // A PLC whose clock is an hour ahead of the world.
        advance(&mut w, &src("skewed"), now + Duration::hours(1), now);
        assert_eq!(
            w.per_source[&src("skewed")],
            now,
            "a future event time is recorded as now"
        );
        assert_eq!(w.future_timestamps_total, 1);

        // And an ordinary event time is recorded as it stands, so the clamp
        // cannot be satisfied by recording `now` for everything.
        advance(&mut w, &src("steady"), now - Duration::minutes(5), now);
        assert_eq!(
            w.per_source[&src("steady")],
            now - Duration::minutes(5),
            "an event time at or before now is left alone"
        );
        assert_eq!(
            w.future_timestamps_total, 1,
            "nothing about the second sample was in the future"
        );
    }

    #[test]
    fn an_event_time_exactly_at_wall_clock_is_not_in_the_future() {
        let now = utc(2026, 6, 15, 12, 0);
        let mut w = Watermark::default();

        // A gateway whose clock agrees with ours to the millisecond. The
        // counter is the clock-skew alert, so a sample on the tick must not
        // raise it.
        advance(&mut w, &src("on_the_tick"), now, now);
        assert_eq!(w.per_source[&src("on_the_tick")], now);
        assert_eq!(
            w.future_timestamps_total, 0,
            "an event time equal to wall clock is not ahead of it"
        );

        // A millisecond past it is ahead of it.
        advance(
            &mut w,
            &src("on_the_tick"),
            now + Duration::milliseconds(1),
            now,
        );
        assert_eq!(w.future_timestamps_total, 1);
        assert_eq!(
            w.per_source[&src("on_the_tick")],
            now,
            "and is clamped back"
        );
    }

    #[test]
    fn a_replayed_older_timestamp_does_not_rewind_a_source() {
        let now = utc(2026, 6, 15, 12, 0);
        let mut w = Watermark::default();
        advance(&mut w, &src("s"), now - Duration::minutes(1), now);
        advance(&mut w, &src("s"), now - Duration::hours(2), now);
        assert_eq!(w.per_source[&src("s")], now - Duration::minutes(1));
    }

    #[test]
    fn a_disconnected_source_stops_holding_the_watermark_back() {
        let (c, key, end) = quiet_day();
        // Five seconds past the window's end: far short of the 60s wall-clock
        // fallback, so nothing here can seal on wall clock alone.
        let now = end + Duration::seconds(5);
        let idle = Duration::seconds(60);
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), end + Duration::seconds(1), now);
        // Behind the window's end, and published a second ago, so the idle
        // timeout does not touch it either.
        advance(&mut w, &src("behind"), end - Duration::seconds(1), now);

        assert!(
            !sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "a connected source that is still publishing holds its window open"
        );
        note_source_state(&mut w, &src("behind"), false);
        assert!(
            sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "health says the source is gone, so it holds nothing back"
        );
        // The hard signal works in both directions: a source that comes back
        // holds its window again.
        note_source_state(&mut w, &src("behind"), true);
        assert!(!sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK));
    }

    #[test]
    fn an_idle_but_connected_source_stops_holding_it_after_the_timeout() {
        let (c, key, end) = quiet_day();
        let now = end + Duration::seconds(10);
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), end + Duration::seconds(1), now);
        // A boolean tag that last changed 90 seconds ago, and before the
        // window closed. It never disconnected.
        advance(&mut w, &src("unchanging"), end - Duration::seconds(80), now);

        assert!(
            !sealable(&w, &key, &c, now, Duration::seconds(120), DEFAULT_FALLBACK),
            "90s quiet is within a 120s idle timeout, so it still counts"
        );
        assert!(
            sealable(&w, &key, &c, now, Duration::seconds(60), DEFAULT_FALLBACK),
            "90s quiet is past a 60s idle timeout, so it stops holding on"
        );
        assert!(
            !w.disconnected.contains(&src("unchanging")),
            "the idle path must not be the health path in disguise"
        );
    }

    #[test]
    fn a_watermark_exactly_at_the_windows_end_seals_it() {
        let (c, key, end) = quiet_day();
        // Five seconds past the end, so the 60s wall-clock fallback cannot be
        // what seals anything here.
        let now = end + Duration::seconds(5);
        let idle = Duration::seconds(60);
        let mut w = Watermark::default();

        advance(&mut w, &src("chatty"), end - Duration::milliseconds(1), now);
        assert!(
            !sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "a millisecond of the window has not been accounted for yet"
        );
        advance(&mut w, &src("chatty"), end, now);
        assert!(
            sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "a window is half-open, so event time at its end is past every \
             instant inside it"
        );
    }

    #[test]
    fn a_source_quiet_for_exactly_the_idle_timeout_still_holds_on() {
        let (c, key, end) = quiet_day();
        let now = end + Duration::seconds(10);
        let idle = Duration::seconds(60);
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), end + Duration::seconds(1), now);
        // Behind the window's end, and quiet for exactly the timeout.
        advance(&mut w, &src("borderline"), now - idle, now);

        assert!(
            !sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "quiet for exactly the timeout is not yet quiet for longer than it"
        );
        // One millisecond more silence, and nothing else changed: the same
        // watermarks, the same timeout, still connected, still well inside the
        // wall-clock fallback.
        let later = now + Duration::milliseconds(1);
        assert!(
            sealable(&w, &key, &c, later, idle, DEFAULT_FALLBACK),
            "a millisecond past the timeout it stops holding its window open"
        );
    }

    #[test]
    fn a_gateway_reporting_buffer_depth_blocks_sealing_of_its_windows() {
        let (c, key, end) = quiet_day();
        let now = end + Duration::seconds(5);
        let idle = Duration::seconds(60);
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), end + Duration::seconds(1), now);

        assert!(
            sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "event time is past the end and nothing is draining"
        );
        // The one-hour drill: a gateway replaying its local buffer.
        note_buffer_depth(&mut w, &gw("gw-1"), 3_600_000);
        assert!(
            !sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "an hour of buffered event time has not arrived yet"
        );
        note_buffer_depth(&mut w, &gw("gw-1"), 0);
        assert!(
            sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK),
            "the gateway has drained"
        );
    }

    #[test]
    fn a_quiet_model_seals_on_the_wall_clock_fallback_after_60s() {
        let (c, key, end) = quiet_day();
        let idle = Duration::seconds(300);
        assert_eq!(DEFAULT_FALLBACK, Duration::seconds(60));
        let mut w = Watermark::default();
        // One source, quiet for two hours: its last event time is before the
        // window's end and far outside the idle timeout.
        let quiet_since = end - Duration::hours(2);
        advance(&mut w, &src("gone_quiet"), quiet_since, quiet_since);

        assert!(
            !sealable(
                &w,
                &key,
                &c,
                end + Duration::seconds(59),
                idle,
                DEFAULT_FALLBACK
            ),
            "59s after the window ended is inside the horizon"
        );
        assert!(
            sealable(
                &w,
                &key,
                &c,
                end + Duration::seconds(60),
                idle,
                DEFAULT_FALLBACK
            ),
            "60s after the window ended a quiet model seals it"
        );

        // A source still publishing, still behind: the fallback is for a quiet
        // line, not an override of event time.
        let now = end + Duration::seconds(60);
        advance(
            &mut w,
            &src("still_behind"),
            end - Duration::seconds(10),
            now,
        );
        assert!(!sealable(&w, &key, &c, now, idle, DEFAULT_FALLBACK));
    }

    #[test]
    fn an_idle_timeout_is_three_sampling_intervals_above_a_floor() {
        assert_eq!(
            idle_timeout_for(Duration::seconds(30)),
            Duration::seconds(90)
        );
        // A source sampled as fast as its server can go reports 0; three times
        // nothing would idle out between two samples.
        assert_eq!(idle_timeout_for(Duration::zero()), MIN_IDLE_TIMEOUT);
        assert_eq!(idle_timeout_for(Duration::seconds(1)), MIN_IDLE_TIMEOUT);
    }

    #[test]
    fn a_window_key_and_a_watermark_survive_a_checkpoint_round_trip() {
        let (_, key, end) = quiet_day();
        let mut w = Watermark::default();
        advance(&mut w, &src("chatty"), end, end);
        note_source_state(&mut w, &src("behind"), false);
        note_buffer_depth(&mut w, &gw("gw-1"), 12);
        advance(&mut w, &src("skewed"), end + Duration::hours(1), end);

        let key_json = serde_json::to_string(&key).expect("a serializable key");
        assert_eq!(
            serde_json::from_str::<WindowKey>(&key_json).expect("a key back"),
            key
        );
        let w_json = serde_json::to_string(&w).expect("a serializable watermark");
        assert_eq!(
            serde_json::from_str::<Watermark>(&w_json).expect("a watermark back"),
            w
        );
    }
}
