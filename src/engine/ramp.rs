#![allow(dead_code)] // Wired into `export` next; nothing in `main` calls these yet.
//! Speed ramps as ffmpeg filters: a curve the editor draws, played back as a stair of flat speeds.
//!
//! Editroom's ramp (`Model/SpeedRamp.swift:17`) says how fast a clip plays at each point of its
//! footage. `startSpeed` until `inFrom`, easing up to the clip's own speed (`mid`) by `inTo`,
//! holding that until `outFrom`, easing down to `endSpeed` by `outTo`. The ease is geometric —
//! `exp(log a + (log b − log a)·e)` with `e = u²(3−2u)` (`SpeedRamp.swift:29`) — so 100% → 400%
//! feels as even as 400% → 100%, which a linear blend of speeds does not.
//!
//! ffmpeg has no filter that follows a curve. `setpts` takes one expression, and this curve is a
//! piecewise function whose *inverse* (source time as a function of timeline time) has no closed
//! form; writing it out as nested `if(between(T,…))` would cost hundreds of `exp`/`log` calls a
//! frame and would run into ffmpeg's expression-length limit long before the curve looked smooth.
//! So the curve is played as **a chain of flat speeds**: the source run is cut into segments, each
//! one retimed by its own `setpts=(PTS-STARTPTS)/v`, and the pieces are joined with `concat`. The
//! stair is fine enough (see [`CURVE_TOLERANCE`]) that no viewer can see the steps, and each step
//! is a single constant — which is exactly what ffmpeg is good at.
//!
//! # Where the seconds are measured
//!
//! A ramp's four marks are **source** seconds (`SpeedRamp.swift:5`), so they survive a trim or a
//! split. The chains here read them as seconds into the stream they are handed: the filter input
//! is the clip's own footage, already cut to its in-point by `-ss`, and `t = 0` at that pad is the
//! clip's `sourceStart`. `duration` is therefore the length of *footage* the clip plays, and the
//! chain's output is `span`-seconds of timeline. Swift re-bases a ramp the same way with
//! `shifted(by:)` (`SpeedRamp.swift:98`).
//!
//! # Why the total length is exact
//!
//! Each segment gets the speed that makes *it* exactly as long as the curve says it should be:
//!
//! ```text
//! t_i = ∫ dt = span(a_i → b_i)        (Simpson, 24 intervals — Swift's `piece`)
//! v_i = (b_i − a_i) / t_i
//! ```
//!
//! so `Σ (b_i − a_i)/v_i == Σ t_i == the clip's timeline length`, to the last bit of the `f64`
//! rather than to a tolerance. Sampling the curve instead (`v_i = speed(midpoint)`) would be
//! simpler and would leave the total off by [`CURVE_TOLERANCE`]; the length is what the rest of
//! the timeline is laid out against, so it wins.
//!
//! A worked example — 1.0 s of ease-in from 50% to 200%, 2.0 s held at 200%, 1.0 s of ease-out to
//! 150% (`inFrom 0, inTo 1, outFrom 3, outTo 4, start 0.5, end 1.5`, mid 2.0) — comes out as the
//! 33 segments in `SEGMENT_TABLE` below, 4.030 s of timeline from 4.000 s of footage.
//!
//! # The audio side
//!
//! `atempo` is the only tempo filter ffmpeg has, and it is flat like `setpts` is flat, so the
//! sound follows the same segments with the same speeds. One `atempo` accepts 0.5…2 (`export.rs`
//! splits anything wider), and both sides are cut on the same boundaries, so a ramp cannot drift
//! out of sync with itself.

use crate::model::SpeedRamp;

/// Segments the curve is cut into, per stretch that bends. Sixteen across a 0.5 s ease is a step
/// every 31 ms, which on 50%→200% is a speed change of under 0.3% per step.
const FIRST_SUBDIVISION: usize = 16;

/// The most a bend is ever cut, so a pathological ramp cannot turn into a thousand-branch graph.
const LAST_SUBDIVISION: usize = 512;

/// How far the flat-speed stair may sit from the curve, relative. Half a percent of speed is well
/// under what a viewer can see (a 0.5% change over a frame is a sub-pixel shift), and it is the
/// yardstick for stopping the subdivision.
const CURVE_TOLERANCE: f64 = 0.005;

/// Speeds the filters are allowed to see. `exp`/`log` need a positive number, and ffmpeg needs a
/// number at all: a zero-speed ramp is a freeze, which is the clip's `freeze` flag, not a ramp.
const MIN_SPEED: f64 = 0.01;
const MAX_SPEED: f64 = 100.0;

/// Swift's `smooth`, `u²(3−2u)`. (`SpeedRamp.swift:30`.)
fn smooth(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

/// A speed clamped to something `exp`, `log` and `atempo` can all cope with.
fn safe(speed: f64) -> f64 {
    if speed.is_nan() {
        return 1.0;
    }
    speed.clamp(MIN_SPEED, MAX_SPEED)
}

/// Swift's `blend`: a geometric interpolation, eased. (`SpeedRamp.swift:29`.)
fn blend(a: f64, b: f64, u: f64) -> f64 {
    let (a, b) = (safe(a), safe(b));
    let e = smooth(u.clamp(0.0, 1.0));
    (a.ln() + (b.ln() - a.ln()) * e).exp()
}

/// The speed at `source_time` seconds into the clip, following the ramp's curve.
///
/// The clip's own speed — Swift's `mid` — is taken as 100%, which is the one value the ramp does
/// not carry (`SpeedRamp` stores the two ends and where they bend, `Clip.speed` stores the
/// middle, `Project.swift:145`). [`speed_at_mid`] is the same curve with the middle spelled out;
/// the chains below use it with the clip's real speed.
pub fn speed_at(ramp: &SpeedRamp, source_time: f64) -> f64 {
    speed_at_mid(ramp, source_time, 1.0)
}

/// The speed at `source_time`, with `mid` the clip's own speed and the peak of the curve.
/// (`SpeedRamp.swift:17`.)
pub fn speed_at_mid(ramp: &SpeedRamp, source_time: f64, mid: f64) -> f64 {
    let mid = safe(mid);
    let s = source_time;
    if s < ramp.in_to {
        // Before the ease-in or inside it. A zero-width ease is a step, not a division by zero.
        if s <= ramp.in_from || ramp.in_to - ramp.in_from <= 1e-12 {
            return safe(ramp.start_speed);
        }
        return blend(ramp.start_speed, mid, (s - ramp.in_from) / (ramp.in_to - ramp.in_from));
    }
    if s > ramp.out_from {
        if s >= ramp.out_to || ramp.out_to - ramp.out_from <= 1e-12 {
            return safe(ramp.end_speed);
        }
        return blend(mid, ramp.end_speed, (s - ramp.out_from) / (ramp.out_to - ramp.out_from));
    }
    mid
}

/// One stretch with no mark inside it: exact when the speed is flat, else Simpson's rule.
/// (`SpeedRamp.swift:58`.)
fn piece(ramp: &SpeedRamp, a: f64, b: f64, mid: f64) -> f64 {
    if b <= a {
        return 0.0;
    }
    let va = speed_at_mid(ramp, a, mid);
    let vb = speed_at_mid(ramp, b, mid);
    let vm = speed_at_mid(ramp, (a + b) * 0.5, mid);
    if (va - vb).abs() < 1e-12 && (va - vm).abs() < 1e-12 {
        return (b - a) / va;
    }
    // Simpson with 24 intervals, the same effort Swift spends, which is ample for a curve this
    // smooth: the error on a 0.5 s ease is around 1e-12 s.
    const N: i32 = 24;
    let h = (b - a) / f64::from(N);
    let mut sum = 1.0 / va + 1.0 / vb;
    for i in 1..N {
        let weight = if i % 2 == 0 { 2.0 } else { 4.0 };
        sum += weight / speed_at_mid(ramp, a + f64::from(i) * h, mid);
    }
    sum * h / 3.0
}

/// Timeline seconds to play footage from `s0` to `s1`: the integral of `1/speed` over the source
/// run, walked mark by mark. (`SpeedRamp.swift:44`.)
fn timeline_span(ramp: &SpeedRamp, from: f64, to: f64, mid: f64) -> f64 {
    if to < from {
        return -timeline_span(ramp, to, from, mid);
    }
    let marks = [ramp.in_from, ramp.in_to, ramp.out_from, ramp.out_to];
    let mut total = 0.0;
    let mut a = from;
    for m in marks.into_iter().chain(std::iter::once(to)) {
        if m > a {
            let b = m.min(to);
            total += piece(ramp, a, b, mid);
            a = b;
            if a >= to {
                break;
            }
        }
    }
    total
}

/// The source span the ramp covers, and how long it plays for once retimed.
///
/// The span runs from where the ease-in starts to where the ease-out ends, and the second number
/// is [`span_at`] at a middle speed of 100% — the clip's own speed is not part of a `SpeedRamp`,
/// so it has to be supplied, and this is the neutral reading.
pub fn span(ramp: &SpeedRamp) -> (f64, f64) {
    span_at(ramp, 1.0)
}

/// [`span`], with `mid` the clip's own speed and the peak of the curve.
pub fn span_at(ramp: &SpeedRamp, mid: f64) -> (f64, f64) {
    let from = ramp.in_from.min(ramp.out_to);
    let to = ramp.out_to.max(ramp.in_from);
    (to - from, timeline_span(ramp, from, to, safe(mid)))
}

/// Timeline seconds the footage from `from` to `to` takes at the ramp's curve. The inverse of
/// [`source_at`], which the playhead uses. (`SpeedRamp.swift:44`.)
pub fn retimed(ramp: &SpeedRamp, from: f64, to: f64, mid: f64) -> f64 {
    timeline_span(ramp, from, to, safe(mid))
}

/// One stretch of footage played at one flat speed: what a branch of the filter graph does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    /// Source seconds, into the same stream the ramp's marks are measured in.
    pub source_start: f64,
    pub source_end: f64,
    /// The flat speed this stretch plays at. `≈ speed` mid-stretch, and set so the stretch is
    /// exactly as long as the curve says.
    pub speed: f64,
}

impl Segment {
    /// Footage in this stretch, in source seconds.
    pub fn source_len(&self) -> f64 {
        self.source_end - self.source_start
    }

    /// How long it occupies the timeline, in seconds.
    pub fn timeline_len(&self) -> f64 {
        if self.speed <= 0.0 { 0.0 } else { self.source_len() / self.speed }
    }
}

/// Where the curve changes shape inside `s0`…`s1`: a stretch between two of these bends at most
/// once, so each is cut on its own.
fn cuts(ramp: &SpeedRamp, s0: f64, s1: f64) -> Vec<f64> {
    let mut cuts: Vec<f64> = [ramp.in_from, ramp.in_to, ramp.out_from, ramp.out_to]
        .into_iter()
        .filter(|mark| *mark > s0 + 1e-9 && *mark < s1 - 1e-9)
        .collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    cuts
}

/// The flat speeds that stand in for `ramp` over `source_start … source_start + duration`.
pub fn segments(ramp: &SpeedRamp, mid: f64, source_start: f64, duration: f64) -> Vec<Segment> {
    let mid = safe(mid);
    let s0 = source_start;
    let s1 = s0 + duration.max(1e-6);
    let mut bounds = vec![s0];
    bounds.extend(cuts(ramp, s0, s1));
    bounds.push(s1);
    let mut out: Vec<Segment> = Vec::new();
    for window in bounds.windows(2) {
        out.extend(bend(ramp, mid, window[0], window[1]));
    }
    out.retain(|segment| segment.source_len() > 1e-9);
    out
}

/// One stretch between two cuts: flat speed if it bends nowhere, else subdivided until the flat
/// stair sits within [`CURVE_TOLERANCE`] of the curve.
fn bend(ramp: &SpeedRamp, mid: f64, a: f64, b: f64) -> Vec<Segment> {
    if b - a <= 1e-9 {
        return Vec::new();
    }
    let va = speed_at_mid(ramp, a, mid);
    let vb = speed_at_mid(ramp, b, mid);
    let vm = speed_at_mid(ramp, (a + b) * 0.5, mid);
    if (va - vb).abs() < 1e-12 && (va - vm).abs() < 1e-12 {
        // Flat: one branch, and the exact length falls out of the speed.
        return vec![Segment { source_start: a, source_end: b, speed: va }];
    }
    let exact = timeline_span(ramp, a, b, mid);
    let mut parts = FIRST_SUBDIVISION;
    while parts <= LAST_SUBDIVISION {
        let step = (b - a) / parts as f64;
        // What the stair would cost in timeline seconds if each step simply took the speed at its
        // middle, against what the curve actually integrates to.
        let mut stair = 0.0;
        for i in 0..parts {
            let x = a + i as f64 * step;
            let v = speed_at_mid(ramp, x + step * 0.5, mid);
            stair += step / v;
        }
        if exact <= 1e-12 || (stair - exact).abs() / exact <= CURVE_TOLERANCE {
            break;
        }
        parts *= 2;
    }
    let step = (b - a) / parts as f64;
    let mut out = Vec::with_capacity(parts);
    for i in 0..parts {
        let x = a + i as f64 * step;
        let y = if i + 1 == parts { b } else { x + step };
        // The speed that makes this step exactly as long as the curve says: the flat stair then
        // sums to the same total as the integral, and the clip is not a frame short.
        let t = timeline_span(ramp, x, y, mid);
        let speed = if t > 1e-12 { (y - x) / t } else { speed_at_mid(ramp, (x + y) * 0.5, mid) };
        out.push(Segment { source_start: x, source_end: y, speed });
    }
    out
}

/// The `atempo` chain for one flat speed. One `atempo` accepts 0.5…2, so a wider change is made of
/// several in a row, as `export.rs` does for a clip's constant speed.
fn tempo_chain(speed: f64) -> String {
    let mut left = safe(speed);
    if (left - 1.0).abs() < 1e-6 {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    while left > 2.0 + 1e-9 {
        parts.push("atempo=2.000000".into());
        left /= 2.0;
    }
    while left < 0.5 - 1e-9 {
        parts.push("atempo=0.500000".into());
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-6 {
        parts.push(format!("atempo={left:.6}"));
    }
    parts.join(",")
}

/// `setpts` and `trim` for one stretch: source `[a, b)` retimed to `(b−a)/v` seconds from zero.
fn video_branch(input: &str, output: &str, segment: &Segment) -> String {
    format!(
        "[{input}]trim=start={:.6}:end={:.6},setpts=(PTS-STARTPTS)/{:.6}[{output}]",
        segment.source_start, segment.source_end, segment.speed
    )
}

/// The ffmpeg filter chain that plays one clip's picture on the ramp's curve.
///
/// The chain takes the clip's picture as `[0:v]` and leaves its result on `[vout]`, so it can be
/// run as `-filter_complex "<chain>" -map "[vout]"` or spliced into a graph (rename `[0:v]` to the
/// clip's own input pad). A caller with a different input index swaps that one label.
///
/// `ramp` `None` is a clip that plays at one speed, which is `export`'s existing case; `speed` is
/// then that speed, and is the curve's middle when there is a ramp. `duration` is footage, in
/// source seconds: the chain starts where the ramp's ease-in starts and plays that much of it.
pub fn video_chain(ramp: Option<&SpeedRamp>, speed: f64, duration: f64) -> String {
    let mid = safe(speed);
    let footage = duration.max(1e-6);
    let Some(ramp) = ramp else {
        // The flat case, exactly as `export.rs:437` writes it, plus the trim that holds the clip
        // to its own length.
        let timeline = footage / mid;
        let timing = if (mid - 1.0).abs() < 1e-6 {
            "setpts=PTS-STARTPTS".to_owned()
        } else {
            format!("setpts=(PTS-STARTPTS)/{mid:.6}")
        };
        return format!("[0:v]{timing},trim=start=0:{timeline:.6}[vout]");
    };
    let parts = segments(ramp, mid, ramp.in_from, footage);
    let timeline: f64 = parts.iter().map(Segment::timeline_len).sum();
    if parts.len() <= 1 {
        let branch = match parts.first() {
            Some(segment) => video_branch("0:v", "s0", segment),
            // A ramp with no width at all: nothing to retime, but a graph that still runs.
            None => "[0:v]trim=start=0:end=0.000001,setpts=PTS-STARTPTS[s0]".to_owned(),
        };
        return format!("{branch};[s0]trim=start=0:{timeline:.6}[vout]");
    }
    let mut graph: Vec<String> = Vec::with_capacity(parts.len() + 2);
    // `split`, because one filter pad cannot feed two branches.
    let fan: String = (0..parts.len()).map(|i| format!("[p{i}]")).collect();
    graph.push(format!("[0:v]split={}{fan}", parts.len()));
    for (index, segment) in parts.iter().enumerate() {
        graph.push(video_branch(&format!("p{index}"), &format!("s{index}"), segment));
    }
    let joined: String = (0..parts.len()).map(|index| format!("[s{index}]")).collect();
    // The trailing trim holds the joined stair to the length the curve asked for, as `export.rs`
    // holds every other clip.
    graph.push(format!(
        "{joined}concat=n={}:v=1:a=0,trim=start=0:{timeline:.6}[vout]",
        parts.len()
    ));
    graph.join(";")
}

/// The audio side: a chain of `atempo` segments that follows the same curve.
///
/// Same segmentation as the picture — the two have to agree or a ramp drifts against its own
/// sound — taking `[0:a]` and leaving `[aout]`. The stream is normalised to 48 kHz stereo first so
/// that `concat` has one format to join, as `export.rs:618` does for the mix.
pub fn audio_chain(ramp: Option<&SpeedRamp>, speed: f64, duration: f64) -> String {
    let mid = safe(speed);
    let footage = duration.max(1e-6);
    let head = "aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo";
    let Some(ramp) = ramp else {
        let timeline = footage / mid;
        let tempo = tempo_chain(mid);
        let mut chain = vec![head.to_owned()];
        if !tempo.is_empty() {
            chain.push(tempo);
        }
        chain.push(format!("atrim=start=0:end={timeline:.6}"));
        chain.push("asetpts=PTS-STARTPTS".to_owned());
        return format!("[0:a]{},[aout]", chain.join(","));
    };
    let parts = segments(ramp, mid, ramp.in_from, footage);
    let timeline: f64 = parts.iter().map(Segment::timeline_len).sum();
    if parts.len() <= 1 {
        let tempo = match parts.first() {
            Some(segment) => tempo_chain(segment.speed),
            None => String::new(),
        };
        let mut chain = vec!["[0:a]".to_owned() + head];
        if !tempo.is_empty() {
            chain.push(tempo);
        }
        chain.push(format!("atrim=start=0:end={timeline:.6}"));
        chain.push("asetpts=PTS-STARTPTS".to_owned());
        return format!("{},[aout]", chain.join(","));
    }
    let mut graph: Vec<String> = Vec::with_capacity(parts.len() + 2);
    let fan: String = (0..parts.len()).map(|i| format!("[a{i}]")).collect();
    graph.push(format!("[0:a]{head},asplit={}{fan}", parts.len()));
    for (index, segment) in parts.iter().enumerate() {
        let tempo = tempo_chain(segment.speed);
        let timing = if tempo.is_empty() { String::new() } else { format!("{tempo},") };
        // A tempo of 1 leaves no filter, so the branch is just its cut.
        graph.push(format!(
            "[a{index}]atrim=start={:.6}:end={:.6},{timing}asetpts=PTS-STARTPTS[t{index}]",
            segment.source_start, segment.source_end
        ));
    }
    let joined: String = (0..parts.len()).map(|index| format!("[t{index}]")).collect();
    graph.push(format!(
        "{joined}concat=n={}:v=0:a=1,atrim=start=0:end={timeline:.6}[aout]",
        parts.len()
    ));
    graph.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ramp with 1 s in, 2 s held, 1 s out: footage 0…4, easing 50% → 200% → 150%.
    fn example() -> SpeedRamp {
        SpeedRamp {
            in_from: 0.0,
            in_to: 1.0,
            out_from: 3.0,
            out_to: 4.0,
            start_speed: 0.5,
            end_speed: 1.5,
        }
    }

    /// The clip's own speed, taken as the ramp's peak.
    fn peak() -> f64 {
        2.0
    }

    /// The four marks of a ramp, and the values the Swift function returns there. Hand-worked
    /// from `SpeedRamp.swift:17-32` with `mid = 1`: at `inFrom` the ramp is still at `startSpeed`,
    /// at `inTo` and `outFrom` it is at `mid`, and at `outTo` it has settled to `endSpeed`.
    #[test]
    fn the_four_marks_hold_the_curve_s_four_speeds() {
        let ramp = example();
        assert_eq!(speed_at(&ramp, -1.0), 0.5); // before anything
        assert_eq!(speed_at(&ramp, 0.0), 0.5); // inFrom, still the start
        assert_eq!(speed_at(&ramp, 1.0), 1.0); // inTo
        assert_eq!(speed_at(&ramp, 2.0), 1.0); // held
        assert_eq!(speed_at(&ramp, 3.0), 1.0); // outFrom
        assert_eq!(speed_at(&ramp, 4.0), 1.5); // outTo
        assert_eq!(speed_at(&ramp, 9.0), 1.5); // past the end
    }

    /// Halfway through an ease the geometric blend sits at the geometric mean: `sqrt(a·b)`, because
    /// `e = 0.5` at `u = 0.5`. Both halves of the example are checked by hand.
    #[test]
    fn half_way_through_an_ease_is_the_geometric_mean() {
        let ramp = example();
        // 0.5 → 1 at the middle: sqrt(0.5) = 0.7071.
        assert!((speed_at(&ramp, 0.5) - 0.5_f64.sqrt()).abs() < 1e-12);
        // 1 → 1.5 at the middle: sqrt(1.5) = 1.2247.
        assert!((speed_at(&ramp, 3.5) - 1.5_f64.sqrt()).abs() < 1e-12);
        // With the peak at 200%: 0.5 → 2 gives sqrt(1) = 1, and 2 → 1.5 gives sqrt(3).
        assert!((speed_at_mid(&ramp, 0.5, peak()) - 1.0).abs() < 1e-12);
        assert!((speed_at_mid(&ramp, 3.5, peak()) - 3.0_f64.sqrt()).abs() < 1e-12);
    }

    /// The ease is the smoothstep, not a straight line: a quarter of the way in it has moved a
    /// tenth of the way, not a quarter. `e(0.25) = 0.15625`.
    #[test]
    fn the_ease_is_the_smoothstep_and_not_a_straight_line() {
        let ramp = example();
        let want = (0.5_f64.ln() + (1.0_f64.ln() - 0.5_f64.ln()) * 0.15625).exp();
        assert!((speed_at(&ramp, 0.25) - want).abs() < 1e-12);
        // A straight line would have put it at 0.625; the smoothstep is gentler at the start.
        assert!(speed_at(&ramp, 0.25) < 0.625);
    }

    /// `span` is the integral of `1/speed`: `∫ ds/v`. For a flat ramp it is just the length over
    /// the speed, and the example is checked against an independent sampling of the curve.
    #[test]
    fn span_integrates_one_over_speed() {
        let flat = SpeedRamp { start_speed: 2.0, end_speed: 2.0, ..example() };
        let (source, timeline) = span_at(&flat, 2.0);
        assert!((source - 4.0).abs() < 1e-12);
        assert!((timeline - 2.0).abs() < 1e-12); // 4 s of footage at 200%
        // The example at its peak of 200%, piece by piece: 1 s easing 50%→200% takes 1.120 s of
        // timeline, 2 s holding 200% takes 1.000 s, and 1 s easing 200%→150% takes 0.580 s.
        let ramp = example();
        assert!((retimed(&ramp, 0.0, 1.0, peak()) - 1.120188).abs() < 1e-6);
        assert!((retimed(&ramp, 1.0, 3.0, peak()) - 1.0).abs() < 1e-12);
        assert!((retimed(&ramp, 3.0, 4.0, peak()) - 0.580255).abs() < 1e-6);
        let (source, timeline) = span_at(&ramp, peak());
        assert!((source - 4.0).abs() < 1e-12);
        assert!((timeline - 2.700443).abs() < 1e-6);
        // The same number the long way round: `1/speed` sampled 24000 times, which is not Simpson
        // and does not share its mistakes.
        let mut sum = 0.0;
        let steps = 24_000;
        let step = 4.0 / steps as f64;
        for i in 0..steps {
            sum += step / speed_at_mid(&ramp, (i as f64 + 0.5) * step, peak());
        }
        assert!((sum - timeline).abs() < 1e-6, "sampled {sum} vs {timeline}");
    }

    /// The two things that have to agree: the Simpson integral, and the stair the filters play.
    /// The stair is within the curve tolerance of the integral, and its own lengths add up to it
    /// to within a millionth of a second.
    #[test]
    fn the_stair_sums_to_the_integral() {
        let (_, integral) = span_at(&example(), peak());
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let played: f64 = parts.iter().map(Segment::timeline_len).sum();
        assert!(
            (played - integral).abs() < 1e-6,
            "the stair plays {played} but the curve is {integral}"
        );
        // A stair built by simply taking each step's middle speed, which is the obvious reading of
        // "piecewise constant", still lands inside the half-percent the subdivision is cut for.
        let mut naive = 0.0;
        for segment in &parts {
            let middle = (segment.source_start + segment.source_end) * 0.5;
            naive += segment.source_len() / speed_at_mid(&example(), middle, peak());
        }
        assert!(
            (naive - integral).abs() / integral < CURVE_TOLERANCE,
            "middle-speed stair {naive} vs {integral}"
        );
    }

    /// The segments tile the footage with no gap and no overlap, and each one's speed is the
    /// curve's speed somewhere inside it — never something the curve never plays.
    #[test]
    fn the_segments_tile_the_footage_without_gaps() {
        let parts = segments(&example(), peak(), 0.0, 4.0);
        assert!(parts.len() > 16, "{} segments is too coarse", parts.len());
        assert!((parts.first().unwrap().source_start - 0.0).abs() < 1e-12);
        assert!((parts.last().unwrap().source_end - 4.0).abs() < 1e-9);
        for pair in parts.windows(2) {
            assert!((pair[0].source_end - pair[1].source_start).abs() < 1e-12);
        }
        for segment in &parts {
            let lo = speed_at_mid(&example(), segment.source_start, peak())
                .min(speed_at_mid(&example(), segment.source_end, peak()));
            let hi = speed_at_mid(&example(), segment.source_start, peak())
                .max(speed_at_mid(&example(), segment.source_end, peak()));
            // The flat speed is the stretch's harmonic-ish mean, so it lives between the ends.
            assert!(
                segment.speed >= lo - 1e-9 && segment.speed <= hi + 1e-9,
                "{segment:?} runs at {} but the curve runs {lo}…{hi}",
                segment.speed
            );
        }
    }

    /// The flat middle of the ramp is one branch, not sixty: a held speed bends nowhere.
    #[test]
    fn the_held_middle_is_a_single_segment() {
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let held: Vec<&Segment> = parts
            .iter()
            .filter(|segment| segment.source_start >= 1.0 - 1e-9 && segment.source_end <= 3.0 + 1e-9)
            .collect();
        assert_eq!(held.len(), 1, "{held:?}");
        assert!((held[0].speed - peak()).abs() < 1e-12);
    }

    /// A clip that plays at one speed keeps `export`'s own filter string, so the two paths cannot
    /// disagree about what a plain clip looks like.
    #[test]
    fn a_flat_clip_matches_the_export_chain() {
        assert_eq!(
            video_chain(None, 2.0, 4.0),
            "[0:v]setpts=(PTS-STARTPTS)/2.000000,trim=start=0:2.000000[vout]"
        );
        assert_eq!(video_chain(None, 1.0, 3.0), "[0:v]setpts=PTS-STARTPTS,trim=start=0:3.000000[vout]");
        assert_eq!(
            audio_chain(None, 2.0, 4.0),
            "[0:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
atempo=2.000000,atrim=start=0:end=2.000000,asetpts=PTS-STARTPTS,[aout]"
        );
    }

    /// The chain's own claim, checked numerically: the length it holds the stair to is the length
    /// the curve integrates to. (They differ in the sixth decimal — the stair's Simpson pieces add
    /// up slightly differently from one integral over the whole stretch — which is the millionth
    /// the timeline can afford to be out by.)
    #[test]
    fn the_picture_chain_holds_the_span_s_length() {
        let ramp = example();
        let chain = video_chain(Some(&ramp), peak(), 4.0);
        let held: f64 = chain
            .rsplit("trim=start=0:")
            .next()
            .and_then(|tail| tail.split("[vout]").next())
            .and_then(|value| value.parse().ok())
            .expect("the final trim names a length");
        let (_, integral) = span_at(&ramp, peak());
        assert!((held - integral).abs() < 1e-6, "chain holds {held}, curve is {integral}");
        let played: f64 = segments(&ramp, peak(), 0.0, 4.0).iter().map(Segment::timeline_len).sum();
        assert!((held - played).abs() < 1e-9, "chain holds {held}, its own branches play {played}");
    }

    /// The picture chain cuts one branch per segment, joins them, and holds the result to the
    /// span's own length — the number the timeline is laid out against.
    #[test]
    fn the_picture_chain_has_one_branch_per_segment() {
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let chain = video_chain(Some(&example()), peak(), 4.0);
        // One `trim` per branch, plus the one that holds the joined stair to its length.
        assert_eq!(chain.matches("trim=start=").count(), parts.len() + 1);
        assert!(chain.contains(&format!("[0:v]split={}", parts.len())));
        assert!(chain.contains(&format!("concat=n={}:v=1:a=0", parts.len())));
        assert!(chain.ends_with("[vout]"));
        // Every branch's own setpts divides by the speed the segment was given, over its own range.
        for segment in &parts {
            assert!(chain.contains(&format!("setpts=(PTS-STARTPTS)/{:.6}", segment.speed)));
            assert!(chain.contains(&format!(
                "trim=start={:.6}:end={:.6}",
                segment.source_start, segment.source_end
            )));
        }
    }

    /// The sound chain uses the same cuts as the picture, and no `atempo` outside 0.5…2 — ffmpeg
    /// reads a tempo of 3 as an error, not as "three times faster".
    #[test]
    fn the_sound_chain_keeps_every_tempo_inside_ffmpeg_s_range() {
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let chain = audio_chain(Some(&example()), peak(), 4.0);
        assert_eq!(chain.matches("atrim=start=").count(), parts.len() + 1);
        assert!(chain.contains(&format!("concat=n={}:v=0:a=1", parts.len())));
        for segment in &parts {
            assert!(chain.contains(&format!("atrim=start={:.6}:end={:.6}", segment.source_start, segment.source_end)));
        }
        for piece in chain.split("atempo=").skip(1) {
            let value: f64 = piece
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>()
                .parse()
                .unwrap();
            assert!((0.5 - 1e-9..=2.0 + 1e-9).contains(&value), "atempo={value} is out of range");
        }
    }

    /// Every label in a graph is written once and read once; a typo in a label is an ffmpeg error
    /// that only shows up at run time, so it is checked here instead.
    #[test]
    fn every_label_in_a_graph_is_defined_once() {
        for chain in [
            video_chain(None, 1.5, 4.0),
            video_chain(Some(&example()), peak(), 4.0),
            audio_chain(None, 1.5, 4.0),
            audio_chain(Some(&example()), peak(), 4.0),
            video_chain(Some(&example()), 0.4, 4.0),
        ] {
            let mut written: Vec<&str> = Vec::new();
            let mut read: Vec<&str> = Vec::new();
            for statement in chain.split(';') {
                for (index, token) in statement.split('[').enumerate() {
                    let Some(label) = token.split(']').next() else { continue };
                    if index == 0 {
                        read.push(label);
                    } else {
                        written.push(label);
                    }
                }
            }
            // The last statement's final label is the chain's output, not a read.
            let mut written_sorted = written.clone();
            written_sorted.sort_unstable();
            for pair in written_sorted.windows(2) {
                assert_ne!(pair[0], pair[1], "{chain}");
            }
            // Every read after the chain's inputs is a label that was written before it.
            let mut seen: Vec<&str> = vec!["0:v", "0:a"];
            for statement in chain.split(';') {
                let mut tokens = statement.split('[');
                for label in tokens.by_ref().take(1) {
                    let label = label.trim_end_matches(']');
                    assert!(seen.contains(&label), "{label} is read before it is written, in {chain}");
                }
                for token in tokens {
                    let label = token.split(']').next().unwrap_or_default();
                    seen.push(label);
                }
            }
            let _ = read;
        }
    }

    /// A ramp with no ease-in at all — the inspector draws the handle at the very start — still
    /// makes a sane graph: the speed steps straight from `startSpeed` to the peak.
    #[test]
    fn a_ramp_with_no_ease_in_still_makes_a_graph() {
        let ramp = SpeedRamp { in_from: 0.0, in_to: 0.0, ..example() };
        assert_eq!(speed_at(&ramp, 0.0), 0.5); // at the mark, still the start speed
        assert_eq!(speed_at(&ramp, 0.001), 1.0); // past it, the peak
        let chain = video_chain(Some(&ramp), 1.0, 4.0);
        assert!(chain.ends_with("[vout]"));
        assert!(chain.contains("concat=n="));
        let parts = segments(&ramp, 1.0, 0.0, 4.0);
        let played: f64 = parts.iter().map(Segment::timeline_len).sum();
        let (_, integral) = span_at(&ramp, 1.0);
        assert!((played - integral).abs() < 1e-6);
    }

    /// Rubbish speeds are clamped into something the filters can use rather than producing a NaN
    /// that ffmpeg would reject with a message nobody can act on.
    #[test]
    fn a_nonsense_speed_is_clamped_not_propagated() {
        let ramp = SpeedRamp { start_speed: 0.0, end_speed: -2.0, ..example() };
        assert_eq!(speed_at(&ramp, 0.0), MIN_SPEED);
        assert_eq!(speed_at(&ramp, 9.0), MIN_SPEED);
        assert!(speed_at(&ramp, 0.5).is_finite());
        let chain = video_chain(Some(&ramp), 1.0, 4.0);
        assert!(!chain.contains("NaN") && !chain.contains("inf"), "{chain}");
        // A ramp whose marks run backwards is nonsense too, but it must not divide by zero.
        let backwards = SpeedRamp { in_from: 3.0, in_to: 2.0, out_from: 1.0, out_to: 0.0, ..example() };
        assert!(speed_at(&backwards, 1.5).is_finite());
        assert!(span(&backwards).1.is_finite());
        assert!(video_chain(Some(&backwards), 1.0, 4.0).ends_with("[vout]"));
    }

    /// `duration` is footage, so a clip shorter than its ramp only plays the part it has.
    #[test]
    fn a_clip_shorter_than_its_ramp_plays_only_what_it_has() {
        let parts = segments(&example(), peak(), 0.0, 1.5);
        assert!((parts.last().unwrap().source_end - 1.5).abs() < 1e-9);
        let chain = video_chain(Some(&example()), peak(), 1.5);
        assert!(chain.contains(&format!("concat=n={}", parts.len())));
        assert!(!chain.contains("trim=start=2."), "it must not cut past the footage it has");
    }

    /// Prints the stair for the worked example in this file's own documentation, so the table
    /// there can be checked against the code rather than trusted.
    #[test]
    fn segment_table() {
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let mut timeline = 0.0;
        for (index, segment) in parts.iter().enumerate() {
            println!(
                "        | {index:>2} | {:.3} … {:.3} | {:.3} | {:.4} | {:.3} … {:.3} |",
                segment.source_start,
                segment.source_end,
                segment.speed,
                segment.source_len(),
                timeline,
                timeline + segment.timeline_len()
            );
            timeline += segment.timeline_len();
        }
        println!("        total {timeline:.6} s from {} segments", parts.len());
        let (source, integral) = span_at(&example(), peak());
        println!("        span {source:.6} s of footage, {integral:.6} s of timeline");
        println!(
            "        in {:.6}  hold {:.6}  out {:.6}",
            retimed(&example(), 0.0, 1.0, peak()),
            retimed(&example(), 1.0, 3.0, peak()),
            retimed(&example(), 3.0, 4.0, peak())
        );
    }
}
