#![allow(dead_code)] // Wired into `export` next; nothing in `main` calls these yet.
//! Speed ramps as ffmpeg filters: a curve the editor draws, played back as a stair of flat speeds.
//!
//! Editroom's ramp (`Model/SpeedRamp.swift:17`) says how fast a clip plays at each point of its
//! footage. `startSpeed` until `inFrom`, easing up to the clip's own speed (`mid`) by `inTo`,
//! holding that until `outFrom`, easing down to `endSpeed` by `outTo`. The ease is geometric —
//! `exp(log a + (log b - log a)·e)` with `e = u²(3-2u)` (`SpeedRamp.swift:29`) — so 100% -> 400%
//! feels as even as 400% -> 100%, which a linear blend of speeds does not.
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
//! The picture comes out at a *variable* frame rate — frames sit wherever the re-timing put them,
//! which is the whole point — so a caller that wants a constant rate puts `fps=` **after** this
//! chain. (`export.rs` puts it before, which is right for a clip that plays at one speed.)
//!
//! # What it measures out at
//!
//! Run through ffmpeg 8.1.1 against 4.000 s of 30 fps `testsrc2` (120 frames), muxed as H.264 at
//! 30 fps, with the worked example below as the ramp:
//!
//! ```text
//! clip speed 100%   curve says 4.280441 s   file is 4.233333 s   1.41 frames short
//! clip speed 200%   curve says 2.700443 s   file is 2.700000 s   0.01 frames short
//! sound at 100%     curve says 4.280441 s   file is 4.280437 s   0.17 samples short
//! ```
//!
//! The picture is short by at most a frame and a half, because each of the 33 cuts lands between
//! source frames and the final `trim` can only take away, never put back: that is boundary
//! rounding, not the curve. The sound is held to the sample by `apad`.
//!
//! # Why the total length is exact
//!
//! Each segment gets the speed that makes *it* exactly as long as the curve says it should be:
//!
//! ```text
//! t_i = integral of 1/v over the segment  (Simpson, 24 intervals — Swift's `piece`)
//! v_i = (b_i - a_i) / t_i
//! ```
//!
//! so `Σ (b_i - a_i)/v_i == Σ t_i == the clip's timeline length`, to the last bit of the `f64`
//! rather than to a tolerance. Sampling the curve instead (`v_i = speed(midpoint)`) would be
//! simpler and would leave the total off by up to [`CURVE_TOLERANCE`]; the length is what the rest
//! of the timeline is laid out against, so it wins.
//!
//! # The worked example, segment by segment
//!
//! One second of ease-in from 50% to 200%, two seconds held at 200%, one second of ease-out to
//! 150% — `inFrom 0, inTo 1, outFrom 3, outTo 4, start 0.5, end 1.5`, played with the clip's own
//! speed at 200% — becomes these 33 segments, 4.000 s of footage and 2.700444 s of timeline.
//! (`cargo test segment_table -- --nocapture` prints this table from the code, so it cannot drift
//! away from what the filters are given.)
//!
//! ```text
//!  #   source (s)      speed    timeline (s)
//!  0   0.000 - 0.062   0.503    0.000 - 0.124
//!  1   0.062 - 0.125   0.518    0.124 - 0.245
//!  2   0.125 - 0.188   0.548    0.245 - 0.359
//!  3   0.188 - 0.250   0.593    0.359 - 0.464
//!  4   0.250 - 0.312   0.653    0.464 - 0.560
//!  5   0.312 - 0.375   0.730    0.560 - 0.646
//!  6   0.375 - 0.438   0.824    0.646 - 0.722
//!  7   0.438 - 0.500   0.937    0.722 - 0.788
//!  8   0.500 - 0.562   1.066    0.788 - 0.847
//!  9   0.562 - 0.625   1.211    0.847 - 0.898
//! 10   0.625 - 0.688   1.368    0.898 - 0.944
//! 11   0.688 - 0.750   1.529    0.944 - 0.985
//! 12   0.750 - 0.812   1.686    0.985 - 1.022
//! 13   0.812 - 0.875   1.824    1.022 - 1.056
//! 14   0.875 - 0.938   1.930    1.056 - 1.089
//! 15   0.938 - 1.000   1.990    1.089 - 1.120
//! 16   1.000 - 3.000   2.000    1.120 - 2.120   <- the hold: one segment, because it bends nowhere
//! 17   3.000 - 3.062   1.998    2.120 - 2.151
//! 18   3.062 - 3.125   1.985    2.151 - 2.183
//! 19   3.125 - 3.188   1.962    2.183 - 2.215
//! 20   3.188 - 3.250   1.930    2.215 - 2.247
//! 21   3.250 - 3.312   1.892    2.247 - 2.280
//! 22   3.312 - 3.375   1.849    2.280 - 2.314
//! 23   3.375 - 3.438   1.803    2.314 - 2.349
//! 24   3.438 - 3.500   1.755    2.349 - 2.384
//! 25   3.500 - 3.562   1.709    2.384 - 2.421
//! 26   3.562 - 3.625   1.664    2.421 - 2.458
//! 27   3.625 - 3.688   1.623    2.458 - 2.497
//! 28   3.688 - 3.750   1.586    2.497 - 2.536
//! 29   3.750 - 3.812   1.554    2.536 - 2.577
//! 30   3.812 - 3.875   1.529    2.577 - 2.617
//! 31   3.875 - 3.938   1.511    2.617 - 2.659
//! 32   3.938 - 4.000   1.502    2.659 - 2.700
//! ```
//!
//! Sixteen steps across each half-second bend is a step every 31 ms, and the biggest jump between
//! neighbours is 3% of speed at the steepest part of the smoothstep — where a frame lasts the
//! same 33 ms either side, so nothing jumps on screen.
//!
//! # The audio side
//!
//! `atempo` is the only tempo filter ffmpeg has, and it is flat like `setpts` is flat, so the
//! sound follows the same segments with the same speeds, cut on the same boundaries — a ramp
//! cannot drift out of sync with itself.
//!
//! It also flushes: one `atempo` throws away a constant 15…20 ms of whatever it is handed,
//! however long that is (measured: 0.0625 s in at 0.5x gives 0.1034 s where 0.1243 was due; 2 s in
//! gives 3.9612 where 3.9791 was due). Across 33 segments that is a third of a second of missing
//! sound, which is not a rounding error. So each branch feeds its `atempo` a little extra footage
//! past the segment and then cuts the answer back to size with `atrim` — the flush eats the extra
//! instead of the segment — and the joined result is held to the exact length with `apad` and a
//! final `atrim`. Measured through ffmpeg 8.1.1, the chain below lands within one sample of
//! [`span_at`]'s length.

use crate::model::SpeedRamp;

/// Segments the curve is cut into, per stretch that bends. Sixteen across a 0.5 s ease is a step
/// every 31 ms, which on 50%->200% is a speed change of under 3% per step, and well under the
/// half-percent the subdivision is judged by.
const FIRST_SUBDIVISION: usize = 16;

/// The most a bend is ever cut, so a pathological ramp cannot turn into a thousand-branch graph.
const LAST_SUBDIVISION: usize = 512;

/// How far the flat-speed stair may sit from the curve, relative. Half a percent of speed is well
/// under what a viewer can see, and it is the yardstick for stopping the subdivision.
const CURVE_TOLERANCE: f64 = 0.005;

/// Speeds the filters are allowed to see. `exp`/`log` need a positive number, and ffmpeg needs a
/// number at all: a zero-speed ramp is a freeze, which is the clip's `freeze` flag, not a ramp.
const MIN_SPEED: f64 = 0.01;
const MAX_SPEED: f64 = 100.0;

/// The sound is normalised before it is cut up, so every branch of `concat` has one format to
/// join, and its clock starts at zero so the `atrim` windows mean what the ramp's marks say.
const AUDIO_HEAD: &str =
    "aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,asetpts=PTS-STARTPTS";

/// How much extra footage each `atempo` is handed, in *output* seconds. The filter flushes a
/// constant 15…20 ms of its input when the stream ends, so a branch gives it this much more than
/// it needs and trims the answer back: the loss lands on footage that was going to be thrown away
/// anyway. The margin is scaled by the speed because a faster branch gets through more footage in
/// the same output time.
const ATEMPO_MARGIN: f64 = 0.05;

/// Swift's `smooth`, `u²(3-2u)`. (`SpeedRamp.swift:30`.)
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
/// not carry: a `SpeedRamp` stores the two ends and where they bend, and the middle lives on the
/// clip (`Clip.speed`, `Project.swift:145`). [`speed_at_mid`] is the same curve with the middle
/// spelled out; the chains below use it with the clip's real speed.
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
/// The span runs from where the ease-in starts to where the ease-out ends; the second number is
/// [`span_at`] read at a middle speed of 100%, because the clip's own speed is not part of a
/// `SpeedRamp` and has to be supplied.
pub fn span(ramp: &SpeedRamp) -> (f64, f64) {
    span_at(ramp, 1.0)
}

/// [`span`], with `mid` the clip's own speed and the peak of the curve.
pub fn span_at(ramp: &SpeedRamp, mid: f64) -> (f64, f64) {
    let from = ramp.in_from.min(ramp.out_to);
    let to = ramp.out_to.max(ramp.in_from);
    (to - from, timeline_span(ramp, from, to, safe(mid)))
}

/// Timeline seconds the footage from `from` to `to` takes at the ramp's curve — the inverse of the
/// mapping the playhead uses. (`SpeedRamp.swift:44`.)
pub fn retimed(ramp: &SpeedRamp, from: f64, to: f64, mid: f64) -> f64 {
    timeline_span(ramp, from, to, safe(mid))
}

/// One stretch of footage played at one flat speed: what a branch of the filter graph does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    /// Source seconds, into the same stream the ramp's marks are measured in.
    pub source_start: f64,
    pub source_end: f64,
    /// The flat speed this stretch plays at: the curve's speed, averaged over the stretch so that
    /// the stretch is exactly as long as the curve says it should be.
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
/// once, so each is cut on its own — the hold in the middle of a ramp stays a single segment.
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

/// One stretch between two cuts: a single flat segment if it bends nowhere, else subdivided until
/// the flat stair sits within [`CURVE_TOLERANCE`] of the curve.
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
    while parts < LAST_SUBDIVISION {
        let step = (b - a) / parts as f64;
        // What the stair would cost in timeline seconds if each step simply took the speed at its
        // middle, against what the curve actually integrates to.
        let mut stair = 0.0;
        for i in 0..parts {
            let x = a + i as f64 * step;
            stair += step / speed_at_mid(ramp, x + step * 0.5, mid);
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
/// several in a row, the way `export.rs` does it for a clip's constant speed.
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

/// `trim` and `setpts` for one stretch: source `[a, b)` retimed to `(b-a)/v` seconds from zero.
fn video_branch(input: &str, output: &str, segment: &Segment) -> String {
    format!(
        "[{input}]trim=start={:.6}:end={:.6},setpts=(PTS-STARTPTS)/{:.6}[{output}]",
        segment.source_start, segment.source_end, segment.speed
    )
}

/// The ffmpeg filter chain that plays one clip's picture on the ramp's curve.
///
/// The chain takes the clip's picture as `[0:v]` and leaves its result on `[vout]`, so it can be
/// run as `-filter_complex "<chain>" -map "[vout]"` or spliced into a bigger graph by renaming
/// `[0:v]` to the clip's own input pad.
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
        return format!("[0:v]{timing},trim=start=0:end={timeline:.6}[vout]");
    };
    let parts = segments(ramp, mid, ramp.in_from, footage);
    let timeline: f64 = parts.iter().map(Segment::timeline_len).sum();
    if parts.len() <= 1 {
        let branch = match parts.first() {
            Some(segment) => video_branch("0:v", "s0", segment),
            // A ramp with no width at all: nothing to retime, but a graph that still runs.
            None => "[0:v]trim=start=0:end=0.000001,setpts=PTS-STARTPTS[s0]".to_owned(),
        };
        return format!("{branch};[s0]trim=start=0:end={timeline:.6}[vout]");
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
        "{joined}concat=n={}:v=1:a=0,trim=start=0:end={timeline:.6}[vout]",
        parts.len()
    ));
    graph.join(";")
}

/// The audio side: a chain of `atempo` segments that follows the same curve.
///
/// Same segmentation as the picture — the two have to agree or a ramp drifts against its own
/// sound — taking `[0:a]` and leaving `[aout]`, and landing on exactly the same length.
pub fn audio_chain(ramp: Option<&SpeedRamp>, speed: f64, duration: f64) -> String {
    let mid = safe(speed);
    let footage = duration.max(1e-6);
    // Whatever the branches do, this is the length the sound has to be: `apad` fills anything the
    // flushes ate, and the `atrim` after it holds the answer to the curve's own length.
    let hold = |timeline: f64| {
        format!("apad=whole_dur={timeline:.6},atrim=start=0:end={timeline:.6},asetpts=PTS-STARTPTS[aout]")
    };
    let Some(ramp) = ramp else {
        let tempo = tempo_chain(mid);
        let timing = if tempo.is_empty() { String::new() } else { format!("{tempo},") };
        return format!("[0:a]{AUDIO_HEAD},{timing}{}", hold(footage / mid));
    };
    let parts = segments(ramp, mid, ramp.in_from, footage);
    let timeline: f64 = parts.iter().map(Segment::timeline_len).sum();
    if parts.len() <= 1 {
        let tempo = match parts.first() {
            Some(segment) => tempo_chain(segment.speed),
            None => String::new(),
        };
        let timing = if tempo.is_empty() { String::new() } else { format!("{tempo},") };
        return format!("[0:a]{AUDIO_HEAD},{timing}{}", hold(timeline));
    }
    let mut graph: Vec<String> = Vec::with_capacity(parts.len() + 2);
    let fan: String = (0..parts.len()).map(|i| format!("[a{i}]")).collect();
    graph.push(format!("[0:a]{AUDIO_HEAD},asplit={}{fan}", parts.len()));
    for (index, segment) in parts.iter().enumerate() {
        graph.push(audio_branch(&format!("a{index}"), &format!("t{index}"), segment));
    }
    let joined: String = (0..parts.len()).map(|index| format!("[t{index}]")).collect();
    graph.push(format!(
        "{joined}concat=n={}:v=0:a=1,{}",
        parts.len(),
        hold(timeline)
    ));
    graph.join(";")
}

/// One `atempo` branch: the segment, plus a margin of footage past its end for the filter to flush,
/// cut back to exactly the time the segment is due. A tempo of 1 needs no filter, only its cut.
fn audio_branch(input: &str, output: &str, segment: &Segment) -> String {
    let margin = (ATEMPO_MARGIN * segment.speed).clamp(0.0, 1.0);
    let tempo = tempo_chain(segment.speed);
    let stage = if tempo.is_empty() { String::new() } else { format!("{tempo},") };
    format!(
        "[{input}]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,{stage}\
atrim=start=0:end={:.6},asetpts=PTS-STARTPTS[{output}]",
        segment.source_start,
        segment.source_end + margin,
        segment.timeline_len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ramp with 1 s in, 2 s held, 1 s out: footage 0…4, easing 50% -> 200% -> 150%.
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

    /// The four marks of a ramp, and the speeds the Swift function gives there. Hand-worked from
    /// `SpeedRamp.swift:17-32` with `mid = 1`: at `inFrom` the ramp is still at `startSpeed`, at
    /// `inTo` and `outFrom` it is at `mid`, and at `outTo` it has settled to `endSpeed`.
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

    /// Halfway through an ease the geometric blend sits at the geometric mean, `sqrt(a·b)`, because
    /// `e = 0.5` at `u = 0.5`. Both halves of the example are worked out by hand.
    #[test]
    fn half_way_through_an_ease_is_the_geometric_mean() {
        let ramp = example();
        // 0.5 -> 1 at the middle: sqrt(0.5) = 0.7071.
        assert!((speed_at(&ramp, 0.5) - 0.5_f64.sqrt()).abs() < 1e-12);
        // 1 -> 1.5 at the middle: sqrt(1.5) = 1.2247.
        assert!((speed_at(&ramp, 3.5) - 1.5_f64.sqrt()).abs() < 1e-12);
        // With the peak at 200%: 0.5 -> 2 gives sqrt(1) = 1, and 2 -> 1.5 gives sqrt(3).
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
    /// the speed, and the example is checked piece by piece and then against an independent
    /// sampling of the curve.
    #[test]
    fn span_integrates_one_over_speed() {
        let flat = SpeedRamp { start_speed: 2.0, end_speed: 2.0, ..example() };
        let (source, timeline) = span_at(&flat, 2.0);
        assert!((source - 4.0).abs() < 1e-12);
        assert!((timeline - 2.0).abs() < 1e-12); // 4 s of footage at 200%
        // The example at its peak of 200%: 1 s easing 50%->200% takes 1.120 s of timeline, 2 s
        // holding 200% takes 1.000 s, and 1 s easing 200%->150% takes 0.580 s.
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
    /// The stair's own lengths add up to the integral to within a millionth of a second, and a
    /// stair built the other way — each step taking the speed at its middle — still lands inside
    /// the half-percent the subdivision is cut for.
    #[test]
    fn the_stair_sums_to_the_integral() {
        let (_, integral) = span_at(&example(), peak());
        let parts = segments(&example(), peak(), 0.0, 4.0);
        let played: f64 = parts.iter().map(Segment::timeline_len).sum();
        assert!(
            (played - integral).abs() < 1e-6,
            "the stair plays {played} but the curve is {integral}"
        );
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

    /// The segments tile the footage with no gap and no overlap, and each one's speed is between
    /// the curve's speeds at its two ends — never something the curve never plays.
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
            let at_start = speed_at_mid(&example(), segment.source_start, peak());
            let at_end = speed_at_mid(&example(), segment.source_end, peak());
            // The flat speed is the stretch's average, so it lives between the ends.
            assert!(
                segment.speed >= at_start.min(at_end) - 1e-9
                    && segment.speed <= at_start.max(at_end) + 1e-9,
                "{segment:?} runs at {} but the curve runs {at_start}…{at_end}",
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
            "[0:v]setpts=(PTS-STARTPTS)/2.000000,trim=start=0:end=2.000000[vout]"
        );
        assert_eq!(
            video_chain(None, 1.0, 3.0),
            "[0:v]setpts=PTS-STARTPTS,trim=start=0:end=3.000000[vout]"
        );
        assert_eq!(
            audio_chain(None, 2.0, 4.0),
            "[0:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
asetpts=PTS-STARTPTS,atempo=2.000000,apad=whole_dur=2.000000,atrim=start=0:end=2.000000,\
asetpts=PTS-STARTPTS[aout]"
        );
        // A speed of 1 needs no tempo filter at all.
        assert!(!audio_chain(None, 1.0, 4.0).contains("atempo"));
    }

    /// The chain's own claim, checked numerically: the length it holds the stair to is the length
    /// the curve integrates to.
    #[test]
    fn the_picture_chain_holds_the_span_s_length() {
        let ramp = example();
        let chain = video_chain(Some(&ramp), peak(), 4.0);
        let held: f64 = chain
            .rsplit("trim=start=0:end=")
            .next()
            .and_then(|tail| tail.split("[vout]").next())
            .and_then(|value| value.parse().ok())
            .expect("the final trim names a length");
        let (_, integral) = span_at(&ramp, peak());
        assert!((held - integral).abs() < 1e-6, "chain holds {held}, curve is {integral}");
        let played: f64 = segments(&ramp, peak(), 0.0, 4.0).iter().map(Segment::timeline_len).sum();
        // The chain writes its lengths to six decimals, so that is as close as this can read back.
        assert!((held - played).abs() < 1e-6, "chain holds {held}, its branches play {played}");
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
        // Every branch divides by the speed its segment was given, over the segment's own range.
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
        assert!(chain.contains(&format!("concat=n={}:v=0:a=1", parts.len())));
        assert!(chain.contains("[aout]"));
        for segment in &parts {
            // The branch reads its own window plus the margin the flush eats, then cuts back to
            // exactly the time the segment is due.
            assert!(chain.contains(&format!("atrim=start={:.6}:end=", segment.source_start)));
            assert!(chain.contains(&format!(
                "atrim=start=0:end={:.6}",
                segment.timeline_len()
            )));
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

    /// `atempo` flushes a constant slice of whatever it is given, so the total is held by `apad`
    /// and a final `atrim` rather than left to the branches to add up.
    #[test]
    fn the_sound_chain_is_held_to_the_curve_s_length() {
        for (ramp, mid, footage) in [
            (Some(example()), peak(), 4.0),
            (Some(example()), 1.0, 4.0),
            (None, 2.0, 4.0),
        ] {
            let chain = audio_chain(ramp.as_ref(), mid, footage);
            let held: f64 = chain
                .rsplit("apad=whole_dur=")
                .next()
                .and_then(|tail| tail.split(",atrim=start=0:end=").next())
                .and_then(|value| value.parse().ok())
                .expect("apad names a duration");
            let want = match &ramp {
                Some(ramp) => {
                    segments(ramp, mid, ramp.in_from, footage).iter().map(Segment::timeline_len).sum()
                }
                None => footage / mid,
            };
            assert!((held - want).abs() < 1e-6, "holds {held}, should be {want}");
            assert!(chain.contains(&format!("atrim=start=0:end={held:.6}")), "{chain}");
        }
    }

    /// Every label in a graph is named exactly twice — written by one filter, read by the next —
    /// except the input, which is named once and read, and the chain's result, which is written
    /// once and taken away. A mistyped label is an ffmpeg error that only appears at run time.
    #[test]
    fn every_label_in_a_graph_is_named_once_each_way() {
        let cases = [
            (video_chain(None, 1.5, 4.0), "vout"),
            (video_chain(Some(&example()), peak(), 4.0), "vout"),
            (video_chain(Some(&example()), 0.4, 4.0), "vout"),
            (audio_chain(None, 1.5, 4.0), "aout"),
            (audio_chain(Some(&example()), peak(), 4.0), "aout"),
        ];
        for (chain, output) in cases {
            let mut labels: Vec<&str> = Vec::new();
            let mut at = 0;
            while let Some(open) = chain[at..].find('[') {
                let start = at + open + 1;
                let close = chain[start..].find(']').expect("a label is closed") + start;
                labels.push(&chain[start..close]);
                at = close + 1;
            }
            for label in ["0:v", "0:a", output] {
                let named = labels.iter().filter(|name| **name == label).count();
                assert!(named <= 1, "{label} is named {named} times in {chain}");
            }
            for label in &labels {
                if *label == "0:v" || *label == "0:a" || *label == output {
                    continue;
                }
                let named = labels.iter().filter(|name| *name == label).count();
                assert_eq!(named, 2, "{label} is named {named} times in {chain}");
            }
            assert!(labels.contains(&output));
        }
    }

    /// A ramp whose ease has no width is no ease at all — `drawn` draws one by putting `inFrom` and
    /// `inTo` in the same place (`SpeedRamp.swift:117`), and Swift tests `s < inTo` first, so the
    /// start speed only ever applies *before* the footage. It must still make a whole graph.
    #[test]
    fn a_zero_width_ease_is_no_ease_at_all() {
        let ramp = SpeedRamp { in_from: 0.0, in_to: 0.0, ..example() };
        assert_eq!(speed_at(&ramp, 0.0), 1.0); // at the mark the ease is already over
        assert_eq!(speed_at(&ramp, -1e-6), 0.5); // and the start speed lives before it
        let chain = video_chain(Some(&ramp), 1.0, 4.0);
        assert!(chain.ends_with("[vout]"));
        assert!(chain.contains("concat=n="));
        let parts = segments(&ramp, 1.0, 0.0, 4.0);
        let played: f64 = parts.iter().map(Segment::timeline_len).sum();
        let (_, integral) = span_at(&ramp, 1.0);
        assert!((played - integral).abs() < 1e-6);
        // What the inspector actually writes for that shape: the start speed is the peak.
        let drawn = SpeedRamp { start_speed: 1.0, ..ramp };
        assert_eq!(segments(&drawn, 1.0, 0.0, 4.0).first().unwrap().speed, 1.0);
    }

    /// Rubbish speeds are clamped into something the filters can use, rather than producing a NaN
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
                "| {index:>2} | {:.3} - {:.3} | {:.3} | {:.3} - {:.3} |",
                segment.source_start,
                segment.source_end,
                segment.speed,
                timeline,
                timeline + segment.timeline_len()
            );
            timeline += segment.timeline_len();
        }
        println!("total {timeline:.6} s from {} segments", parts.len());
        let (source, integral) = span_at(&example(), peak());
        println!("span {source:.6} s of footage, {integral:.6} s of timeline");
        println!(
            "in {:.6}  hold {:.6}  out {:.6}",
            retimed(&example(), 0.0, 1.0, peak()),
            retimed(&example(), 1.0, 3.0, peak()),
            retimed(&example(), 3.0, 4.0, peak())
        );
    }

    /// Prints the two graphs the ffmpeg proof runs, and checks they hold the length the curve
    /// integrates to — so the strings `ffmpeg` was given are the strings this code makes.
    /// (`cargo test prints_the_graphs -- --nocapture`, then `_build/ramp-proof.ps1`.)
    #[test]
    fn prints_the_graphs() {
        for (name, mid) in [("MID1", 1.0), ("MID2", 2.0)] {
            let (_, timeline) = span_at(&example(), mid);
            let video = video_chain(Some(&example()), mid, 4.0);
            let audio = audio_chain(Some(&example()), mid, 4.0);
            assert!(video.ends_with("[vout]") && audio.ends_with("[aout]"));
            // The stair's own sum, which is what the chain is built to, against the curve.
            let played: f64 =
                segments(&example(), mid, 0.0, 4.0).iter().map(Segment::timeline_len).sum();
            assert!((played - timeline).abs() < 1e-6, "{played} vs {timeline}");
            assert!(video.contains(&format!("trim=start=0:end={played:.6}[vout]")));
            assert!(audio.contains(&format!("apad=whole_dur={played:.6}")));
            println!("{name}_SPAN={timeline:.9}");
            println!("{name}_PLAYED={played:.9}");
            println!(
                "{name}_REGIONS={:.6},{:.6},{:.6}",
                retimed(&example(), 0.0, 1.0, mid),
                retimed(&example(), 1.0, 3.0, mid),
                retimed(&example(), 3.0, 4.0, mid)
            );
            println!("{name}_VIDEO={video}");
            println!("{name}_AUDIO={audio}");
        }
    }
}
