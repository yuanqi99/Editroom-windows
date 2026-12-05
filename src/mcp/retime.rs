//! The arithmetic behind the tools that change how a clip plays, and the small encoders the tools
//! that hand back a picture need.
//!
//! Two things live here, and both are ports of code the macOS app already has:
//!
//! - **Speed.** A clip's *footage* and its *length on the timeline* are two different things: at 2×
//!   speed four seconds of file play in two. Everything about changing speed is "keep the footage,
//!   let the length follow" (`Model/Project.swift:870`, `Model/SpeedRamp.swift:144`). The ramp
//!   maths — the speed at a point in the footage, how long a stretch of footage takes to play, and
//!   which footage a moment of the timeline lands on — is `Model/SpeedRamp.swift` line for line,
//!   including the Simpson's rule the ramps are integrated with.
//! - **A PNG.** `get_frame` decodes one picture with `engine::frame_at` and has to put it in a file;
//!   this build has no image codec of its own and `frame_at` hands back raw RGBA, so [`png_bytes`]
//!   writes a PNG around those bytes — stored (uncompressed) deflate blocks, which every reader
//!   accepts and which needs no dependency `Cargo.toml` does not already have.
//!
//! Nothing here touches a [`Project`] through the tool table: it is all plain functions over the
//! model, so every rule can be tested without a project file or a pipe.

use std::path::Path;

use crate::model::{Clip, ClipKind, Project, Seconds, SpeedRamp, Uuid};

/// The built-in colour looks, in the order the inspector offers them (`ColorGrade.swift:126`).
pub const LOOKS: [&str; 8] = [
    "Warm film",
    "Golden hour",
    "Film print",
    "Teal and orange",
    "Pastel",
    "Bleach bypass",
    "Mono",
    "Cool night",
];

/// Looks the menu no longer offers but that old projects still use, so they are still read
/// (`ColorGrade.swift:138`).
pub const RETIRED_LOOKS: [&str; 1] = ["Faded"];

/// A look's name as the project stores it: the built-in spelling for a built-in look, the path for
/// a `.cube` file, or `None` for "no look".
pub fn look_name(wanted: &str) -> Option<String> {
    let wanted = wanted.trim();
    if wanted.eq_ignore_ascii_case("none") {
        return Some(String::new());
    }
    let built_in = LOOKS
        .iter()
        .chain(RETIRED_LOOKS.iter())
        .find(|name| name.eq_ignore_ascii_case(wanted));
    if let Some(name) = built_in {
        return Some((*name).to_owned());
    }
    if wanted.to_lowercase().ends_with(".cube") && Path::new(wanted).is_file() {
        return Some(wanted.to_owned());
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Speed

/// The speed a ramp plays at, `s` seconds into the footage, with `mid` the clip's own speed.
/// (`SpeedRamp.swift:17`.)
pub fn ramp_speed(ramp: &SpeedRamp, s: f64, mid: f64) -> f64 {
    if s < ramp.in_to {
        if s <= ramp.in_from {
            return ramp.start_speed;
        }
        let u = (s - ramp.in_from) / (ramp.in_to - ramp.in_from).max(1e-12);
        return blend(ramp.start_speed, mid, u);
    }
    if s > ramp.out_from {
        if s >= ramp.out_to {
            return ramp.end_speed;
        }
        let u = (s - ramp.out_from) / (ramp.out_to - ramp.out_from).max(1e-12);
        return blend(mid, ramp.end_speed, u);
    }
    mid
}

/// Two speeds eased into each other in log speed, so 100%→400% feels like 400%→100%.
fn blend(a: f64, b: f64, u: f64) -> f64 {
    let e = u * u * (3.0 - 2.0 * u);
    let (a, b) = (a.max(1e-6), b.max(1e-6));
    (a.ln() + (b.ln() - a.ln()) * e).exp()
}

/// Timeline seconds to play footage from `s0` to `s1` (`SpeedRamp.swift:44`).
pub fn ramp_span(ramp: &SpeedRamp, s0: f64, s1: f64, mid: f64) -> f64 {
    if s1 < s0 {
        return -ramp_span(ramp, s1, s0, mid);
    }
    let marks = [ramp.in_from, ramp.in_to, ramp.out_from, ramp.out_to, s1];
    let mut total = 0.0;
    let mut a = s0;
    for mark in marks {
        if mark > a {
            let b = mark.min(s1);
            total += ramp_piece(ramp, a, b, mid);
            a = b;
            if a >= s1 {
                break;
            }
        }
    }
    total
}

/// One stretch with no ramp mark inside it: exact when the speed is constant, else Simpson's rule.
/// (`SpeedRamp.swift:58`.)
fn ramp_piece(ramp: &SpeedRamp, a: f64, b: f64, mid: f64) -> f64 {
    if b <= a {
        return 0.0;
    }
    let va = ramp_speed(ramp, a, mid);
    let vb = ramp_speed(ramp, b, mid);
    let vm = ramp_speed(ramp, (a + b) / 2.0, mid);
    if (va - vb).abs() < 1e-12 && (va - vm).abs() < 1e-12 {
        return (b - a) / va.max(1e-6);
    }
    let n = 24;
    let h = (b - a) / n as f64;
    let mut sum = 1.0 / va.max(1e-6) + 1.0 / vb.max(1e-6);
    for step in 1..n {
        let weight = if step % 2 == 0 { 2.0 } else { 4.0 };
        sum += weight / ramp_speed(ramp, a + step as f64 * h, mid).max(1e-6);
    }
    sum * h / 3.0
}

/// The footage reached after playing `dt` timeline seconds from `s0` (`SpeedRamp.swift:70`).
pub fn ramp_source(ramp: &SpeedRamp, s0: f64, dt: f64, mid: f64) -> f64 {
    if dt.abs() < 1e-12 {
        return s0;
    }
    let forward = dt > 0.0;
    let mut left = dt.abs();
    let mut a = s0;
    let mut stops: Vec<f64> = [ramp.in_from, ramp.in_to, ramp.out_from, ramp.out_to]
        .into_iter()
        .filter(|mark| if forward { *mark > s0 } else { *mark < s0 })
        .collect();
    stops.sort_by(|left, right| {
        if forward {
            left.total_cmp(right)
        } else {
            right.total_cmp(left)
        }
    });
    for stop in stops {
        let time = ramp_span(ramp, a, stop, mid).abs();
        if time >= left {
            return ramp_solve(ramp, a, stop, left, mid);
        }
        left -= time;
        a = stop;
    }
    // Past every mark, the speed is constant.
    let speed = ramp_speed(ramp, if forward { a + 1e-9 } else { a - 1e-9 }, mid);
    a + if forward { 1.0 } else { -1.0 } * left * speed
}

/// Within one stretch: the point `time` timeline seconds from `a` toward `b` (`SpeedRamp.swift:88`).
fn ramp_solve(ramp: &SpeedRamp, a: f64, b: f64, time: f64, mid: f64) -> f64 {
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if ramp_span(ramp, a, a + (b - a) * middle, mid).abs() < time {
            low = middle;
        } else {
            high = middle;
        }
    }
    a + (b - a) * (low + high) / 2.0
}

/// Whether the clip's speed changes across it (`SpeedRamp.swift:146`).
pub fn is_ramped(clip: &Clip) -> bool {
    clip.ramp.is_some() && clip.plays_source()
}

/// The footage showing at timeline time `t`, before or after the clip too (`SpeedRamp.swift:155`).
pub fn source_time(clip: &Clip, t: Seconds) -> Seconds {
    if clip.is_freeze() {
        return clip.source_start;
    }
    match (clip.ramp, clip.plays_source()) {
        (Some(ramp), true) => ramp_source(&ramp, clip.source_start, t - clip.start, clip.speed),
        _ => clip.source_start + (t - clip.start) * clip.speed,
    }
}

/// The footage the clip covers (`SpeedRamp.swift:161`).
pub fn source_length(clip: &Clip) -> Seconds {
    if is_ramped(clip) {
        source_time(clip, clip.end()) - clip.source_start
    } else {
        clip.duration * clip.speed
    }
}

/// Timeline seconds to play footage from `s0` to `s1` (`SpeedRamp.swift:167`).
pub fn timeline_span(clip: &Clip, from: Seconds, to: Seconds) -> Seconds {
    match (clip.ramp, clip.plays_source()) {
        (Some(ramp), true) => ramp_span(&ramp, from, to, clip.speed),
        _ => (to - from) / clip.speed.max(1e-9),
    }
}

/// A ramp drawn over a clip's footage `s0…s1` (`SpeedRamp.swift:111`): the four points are
/// fractions across the footage, `start` and `end` the speeds outside the ramp, `mid` the clip's
/// own speed. `None` when the ramp has no length at either end.
pub fn drawn_ramp(
    s0: Seconds,
    s1: Seconds,
    points: (f64, f64, f64, f64),
    start: f64,
    end: f64,
    mid: f64,
) -> Option<SpeedRamp> {
    let length = s1 - s0;
    let (p1, p2, p3, p4) = points;
    let has_in = p2 - p1 > 0.001;
    let has_out = p4 - p3 > 0.001;
    if !(has_in || has_out) || length <= 0.0 {
        return None;
    }
    let at = |fraction: f64| s0 + length * fraction.clamp(0.0, 1.0);
    let in_from = if has_in { at(p1) } else { s0 };
    let in_to = if has_in { at(p2) } else { s0 };
    let out_from = if has_out { in_to.max(at(p3)) } else { s1 };
    let out_to = if has_out { in_to.max(at(p4)) } else { s1 };
    Some(SpeedRamp {
        in_from,
        in_to,
        out_from,
        out_to,
        start_speed: if has_in { start } else { mid },
        end_speed: if has_out { end } else { mid },
    })
}

/// The same curve measured from the other end of a file `length` long (`SpeedRamp.swift:103`), which
/// is what reversing a clip does to its ramp.
pub fn mirrored_ramp(ramp: &SpeedRamp, length: Seconds) -> SpeedRamp {
    SpeedRamp {
        in_from: length - ramp.out_to,
        in_to: length - ramp.out_from,
        out_from: length - ramp.in_to,
        out_to: length - ramp.in_from,
        start_speed: ramp.end_speed,
        end_speed: ramp.start_speed,
    }
}

/// Changes how a clip plays, keeping the same footage: its length follows (`SpeedRamp.swift:179`).
fn retime_clip(project: &Project, clip: &Clip, change: &impl Fn(&mut Clip)) -> Clip {
    let mut edited = clip.clone();
    if !edited.plays_source() {
        change(&mut edited);
        return edited;
    }
    let s0 = edited.source_start;
    let length = source_length(&edited);
    change(&mut edited);
    let minimum = 1.0 / project.fps.max(1.0);
    edited.duration = project.snap_frame(timeline_span(&edited, s0, s0 + length)).max(minimum);
    edited.clamp_fades();
    edited
}

/// Retimes the named clips, each keeping its footage; whatever follows on the track slides by
/// however much they grew or shrank, so clips that were butted together stay butted together.
///
/// This is the same rule `set_clip_properties` has always used for a speed change
/// (`Project.swift:847`, `MCPTools.swift:357`): the edit is local, and the track closes up around it.
pub fn retime(project: &mut Project, ids: &[Uuid], change: impl Fn(&mut Clip)) {
    let fps = project.fps.max(1.0);
    let mut tracks: Vec<Uuid> = project.video_tracks.iter().map(|track| track.id).collect();
    tracks.extend(project.audio_tracks.iter().map(|track| track.id));
    for track in tracks {
        let mut order: Vec<usize> = (0..project.clips.len())
            .filter(|index| project.clips[*index].track_id == track)
            .collect();
        order.sort_by(|left, right| project.clips[*left].start.total_cmp(&project.clips[*right].start));
        if !order
            .iter()
            .any(|index| ids.contains(&project.clips[*index].id) && project.clips[*index].plays_source())
        {
            continue;
        }
        // Retime the named clips first, remembering where each one used to end and by how much it
        // changed, so everything after it can slide by the same amount.
        let mut shifts: Vec<(f64, f64)> = Vec::new();
        for index in &order {
            if !ids.contains(&project.clips[*index].id) || !project.clips[*index].plays_source() {
                continue;
            }
            let before_end = project.clips[*index].end();
            let current = project.clips[*index].clone();
            project.clips[*index] = retime_clip(project, &current, &change);
            // Never past the end of its footage (a ramp left behind could have reached it).
            if !is_ramped(&project.clips[*index]) {
                let edited = project.clips[*index].clone();
                if let Some(limit) = source_limit(project, &edited) {
                    if edited.source_start + source_length(&edited) > limit + 1e-6 {
                        let span = project.snap_frame(timeline_span(&edited, edited.source_start, limit));
                        project.clips[*index].duration = span.max(1.0 / fps);
                    }
                }
            }
            let after_end = project.clips[*index].end();
            if (after_end - before_end).abs() > 1e-9 {
                shifts.push((before_end, after_end - before_end));
            }
        }
        if shifts.is_empty() {
            continue;
        }
        for index in order {
            if ids.contains(&project.clips[index].id) {
                continue;
            }
            let start = project.clips[index].start;
            let delta: f64 = shifts
                .iter()
                .filter(|(end, _)| start >= *end - 1e-9)
                .map(|(_, delta)| *delta)
                .sum();
            if delta.abs() > 1e-9 {
                project.clips[index].start = (start + delta).max(0.0);
            }
        }
    }
}

/// How much file there is to play (`Project.swift:604`).
pub fn source_limit(project: &Project, clip: &Clip) -> Option<Seconds> {
    if !clip.plays_source() {
        return None;
    }
    clip.asset_id.and_then(|id| project.asset(id)).map(|asset| asset.duration)
}

// ---------------------------------------------------------------------------------------------
// One frame

/// The clip on screen at `time`: the picture on the highest video track showing something then.
/// Titles and solids are layers over a picture rather than a picture of their own, so they are
/// passed over — this build renders one file's frame, not a composite.
pub fn picture_at(project: &Project, time: Seconds) -> Option<&Clip> {
    let mut found: Option<&Clip> = None;
    for track in &project.video_tracks {
        if track.hidden {
            continue;
        }
        for clip in project.clips.iter().filter(|clip| {
            clip.track_id == track.id
                && matches!(clip.kind, ClipKind::Video | ClipKind::Image)
                && clip.start <= time + 1e-9
                && clip.end() > time + 1e-9
        }) {
            // A higher track covers a lower one, so the last match wins.
            found = Some(clip);
        }
    }
    found
}

/// Where in its file the clip is at timeline time `time`, for `engine::frame_at`.
pub fn frame_source_time(project: &Project, clip: &Clip, time: Seconds) -> Seconds {
    if clip.is_freeze() {
        return clip.source_start;
    }
    let mut source = source_time(clip, time);
    if clip.plays_backwards() {
        if let Some(length) = clip
            .asset_id
            .and_then(|id| project.asset(id))
            .map(|asset| asset.duration)
        {
            source = (length - source - 0.001).max(0.0);
        }
    }
    source.max(0.0)
}

// ---------------------------------------------------------------------------------------------
// A PNG around raw pixels

/// A PNG file of `width` × `height` RGBA bytes, one picture, eight bits a channel.
///
/// The pixels go in stored (uncompressed) deflate blocks: bigger than a compressed file, but this is
/// one frame an agent looks at, and it needs no encoder dependency to write.
pub fn png_bytes(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let width = width.max(1);
    let height = height.max(1);
    let stride = width as usize * 4;
    // Each row: a filter byte (0, none) and then the pixels.
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in 0..height as usize {
        raw.push(0);
        let from = row * stride;
        let to = (from + stride).min(rgba.len());
        let copied = if to > from {
            raw.extend_from_slice(&rgba[from..to]);
            to - from
        } else {
            0
        };
        if copied < stride {
            raw.resize(raw.len() + (stride - copied), 0);
        }
    }

    // The zlib stream: header, then stored blocks, then the Adler-32 of the raw data.
    let mut zlib = vec![0x78, 0x01];
    let mut offset = 0;
    loop {
        let length = (raw.len() - offset).min(65_535);
        let last = offset + length >= raw.len();
        zlib.push(if last { 1 } else { 0 });
        zlib.extend_from_slice(&(length as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(length as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + length]);
        offset += length;
        if last {
            break;
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // Bit depth 8, colour type 6 (RGBA), deflate, adaptive filtering, no interlacing.
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &header);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

/// One PNG chunk: its length, its name, its data, and the CRC of the name and data.
fn png_chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(data);
    let mut checked = name.to_vec();
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32(&checked).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (1_u32, 0_u32);
    for byte in bytes {
        low = (low + u32::from(*byte)) % 65_521;
        high = (high + low) % 65_521;
    }
    (high << 16) | low
}

/// A blob of bytes as base64, for an MCP `image` content block.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let b = [
            group[0],
            group.get(1).copied().unwrap_or(0),
            group.get(2).copied().unwrap_or(0),
        ];
        let packed = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for place in 0..4 {
            if place <= group.len() {
                let index = (packed >> (18 - 6 * place)) & 0x3F;
                out.push(char::from(ALPHABET[index as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClipKind, Uuid};

    fn clip(kind: ClipKind, start: f64, duration: f64, speed: f64) -> Clip {
        let mut clip = Clip::new(Uuid::new(), kind, start, duration);
        clip.speed = speed;
        clip
    }

    /// A clip on a track of `project`, which is what an edit finds.
    fn clip_on(project: &Project, kind: ClipKind, start: f64, duration: f64, speed: f64) -> Clip {
        let mut clip = clip(kind, start, duration, speed);
        clip.track_id = project.video_tracks[0].id;
        clip
    }

    #[test]
    fn a_plain_clip_keeps_its_footage_when_it_is_retimed() {
        let project = Project::default();
        let clip = clip(ClipKind::Video, 0.0, 4.0, 1.0);
        assert_eq!(source_length(&clip), 4.0);
        // Twice as fast: the same four seconds of file play in two.
        let faster = retime_clip(&project, &clip, &|edited| edited.speed = 2.0);
        assert_eq!(faster.speed, 2.0);
        assert_eq!(faster.duration, 2.0);
        assert_eq!(source_length(&faster), 4.0);
        // Half speed: twice as long.
        let slower = retime_clip(&project, &clip, &|edited| edited.speed = 0.5);
        assert_eq!(slower.duration, 8.0);
    }

    #[test]
    fn footage_and_timeline_agree_in_both_directions() {
        let clip = clip(ClipKind::Video, 1.0, 3.0, 2.0);
        assert_eq!(source_time(&clip, 1.0), 0.0);
        assert_eq!(source_time(&clip, 2.5), 3.0);
        assert_eq!(timeline_span(&clip, 0.0, 3.0), 1.5);
    }

    #[test]
    fn a_freeze_clip_stays_on_its_one_frame() {
        let mut frozen = clip(ClipKind::Video, 2.0, 2.0, 1.0);
        frozen.freeze = Some(true);
        frozen.source_start = 1.5;
        assert_eq!(source_time(&frozen, 2.0), 1.5);
        assert_eq!(source_time(&frozen, 3.5), 1.5);
    }

    #[test]
    fn a_ramp_from_one_speed_to_another_costs_the_time_it_should() {
        // Footage 0…4: half speed at the head, easing to normal by 1 s, normal through the middle,
        // then easing from normal to 3× across the last second.
        let ramp = drawn_ramp(0.0, 4.0, (0.0, 0.25, 0.75, 1.0), 0.5, 3.0, 1.0).expect("a ramp");
        assert_eq!(ramp.start_speed, 0.5);
        assert_eq!(ramp.end_speed, 3.0);
        // Slower at the head, the clip's own speed in the middle, faster at the tail.
        assert!((ramp_speed(&ramp, 0.0, 1.0) - 0.5).abs() < 1e-9);
        assert!((ramp_speed(&ramp, 2.0, 1.0) - 1.0).abs() < 1e-9);
        assert!((ramp_speed(&ramp, 4.0, 1.0) - 3.0).abs() < 1e-9);
        // Playing all four seconds takes longer than a constant 3× would (1.33 s) and less than the
        // slowest constant speed would (8 s).
        let span = ramp_span(&ramp, 0.0, 4.0, 1.0);
        assert!(span > 4.0 / 3.0, "{span}");
        assert!(span < 8.0, "{span}");
        // Footage and timeline are inverses of each other.
        let landed = ramp_source(&ramp, 0.0, span, 1.0);
        assert!((landed - 4.0).abs() < 0.05, "{landed}");
    }

    #[test]
    fn a_ramped_clip_finds_the_footage_it_plays() {
        let mut ramped = clip(ClipKind::Video, 0.0, 0.0, 1.0);
        ramped.duration = 2.0;
        ramped.ramp = drawn_ramp(0.0, 4.0, (0.0, 0.25, 0.75, 1.0), 0.5, 2.0, 1.0);
        assert!(ramped.ramp.is_some(), "the ramp should straddle the footage");
        // Back and forth: playing to the end and finding the source time are inverses.
        let end = source_time(&ramped, ramped.end());
        assert!(end > 0.0, "{end}");
        let back = timeline_span(&ramped, 0.0, end);
        assert!((back - ramped.duration).abs() < 0.05, "{back} vs {}", ramped.duration);
    }

    #[test]
    fn retiming_slides_what_follows_but_never_overlaps_it() {
        let mut project = Project::default();
        let first = clip_on(&project, ClipKind::Video, 0.0, 4.0, 1.0);
        let second = clip_on(&project, ClipKind::Video, 4.0, 2.0, 1.0);
        let (first_id, second_id) = (first.id, second.id);
        project.clips.push(first);
        project.clips.push(second);
        retime(&mut project, &[first_id], |edited| edited.speed = 2.0);
        assert_eq!(project.clip(first_id).unwrap().duration, 2.0);
        // The clip that was butted up against it slides over to stay butted up.
        assert_eq!(project.clip(second_id).unwrap().start, 2.0);
        // Slowing it down again puts the second clip back.
        retime(&mut project, &[first_id], |edited| edited.speed = 1.0);
        assert_eq!(project.clip(second_id).unwrap().start, 4.0);
    }

    #[test]
    fn retiming_a_linked_pair_moves_only_its_own_track() {
        let mut project = Project::default();
        let video_track = project.video_tracks[0].id;
        let audio_track = project.audio_tracks[0].id;
        let picture = clip_on(&project, ClipKind::Video, 0.0, 4.0, 1.0);
        let mut sound = clip_on(&project, ClipKind::Audio, 0.0, 4.0, 1.0);
        sound.track_id = audio_track;
        let next_sound = {
            let mut next = clip_on(&project, ClipKind::Audio, 4.0, 1.0, 1.0);
            next.track_id = audio_track;
            next
        };
        let next_sound_id = next_sound.id;
        let ids = vec![picture.id, sound.id];
        project.clips.push(picture);
        project.clips.push(sound);
        project.clips.push(next_sound);
        retime(&mut project, &ids, |edited| edited.speed = 2.0);
        for id in &ids {
            assert_eq!(project.clip(*id).unwrap().duration, 2.0, "{id}");
        }
        // The sound that followed slides on its own track.
        assert_eq!(project.clip(next_sound_id).unwrap().start, 2.0);
        let _ = video_track;
    }

    #[test]
    fn a_mirrored_ramp_is_the_same_curve_the_other_way_round() {
        let ramp = SpeedRamp {
            in_from: 1.0,
            in_to: 2.0,
            out_from: 6.0,
            out_to: 7.0,
            start_speed: 0.5,
            end_speed: 4.0,
        };
        let back = mirrored_ramp(&ramp, 8.0);
        assert_eq!(back.in_from, 1.0);
        assert_eq!(back.in_to, 2.0);
        assert_eq!(back.out_from, 6.0);
        assert_eq!(back.out_to, 7.0);
        assert_eq!(back.start_speed, 4.0);
        assert_eq!(back.end_speed, 0.5);
    }

    #[test]
    fn looks_are_named_the_way_they_are_spelled() {
        assert_eq!(look_name("Mono").as_deref(), Some("Mono"));
        assert_eq!(look_name("mono").as_deref(), Some("Mono"));
        assert_eq!(look_name("Faded").as_deref(), Some("Faded"));
        assert_eq!(look_name("none").as_deref(), Some(""));
        assert_eq!(look_name("Bleached bananas"), None);
        assert_eq!(LOOKS.len(), 8);
    }

    #[test]
    fn the_picture_on_screen_is_the_highest_track_showing_one() {
        let mut project = Project::default();
        let bottom = project.video_tracks[0].id;
        let top = project.video_tracks[1].id;
        let under = clip(ClipKind::Video, 0.0, 4.0, 1.0);
        let over = clip(ClipKind::Video, 2.0, 1.0, 1.0);
        let (under_id, over_id) = (under.id, over.id);
        let mut under = under;
        under.track_id = bottom;
        let mut over = over;
        over.track_id = top;
        project.clips.push(under);
        project.clips.push(over);
        assert_eq!(picture_at(&project, 1.0).map(|clip| clip.id), Some(under_id));
        assert_eq!(picture_at(&project, 2.5).map(|clip| clip.id), Some(over_id));
        assert_eq!(picture_at(&project, 5.0).map(|clip| clip.id), None);
        // A hidden track shows nothing.
        project.video_tracks[1].hidden = true;
        assert_eq!(picture_at(&project, 2.5).map(|clip| clip.id), Some(under_id));
    }

    #[test]
    fn a_frame_is_where_its_source_says_it_is() {
        let project = Project::default();
        let track = project.video_tracks[0].id;
        let mut shot = Clip::new(track, ClipKind::Video, 1.0, 2.0);
        shot.speed = 2.0;
        shot.source_start = 1.0;
        let time = frame_source_time(&project, &shot, 1.5);
        assert!((time - 2.0).abs() < 1e-9, "{time}");
        // A freeze holds the frame it was made from.
        let mut frozen = shot.clone();
        frozen.freeze = Some(true);
        assert_eq!(frame_source_time(&project, &frozen, 1.9), 1.0);
    }

    #[test]
    fn a_png_is_a_png() {
        let pixels: Vec<u8> = (0..2 * 3 * 4).map(|byte| (byte * 7) as u8).collect();
        let png = png_bytes(2, 3, &pixels);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "not a PNG signature");
        assert!(png.ends_with(&[0xAE, 0x42, 0x60, 0x82]), "no IEND");
        // cpui's own decoder reads it: the size is the one asked for.
        let bitmap = cpui::Bitmap::from_png(&png).expect("a readable PNG");
        assert_eq!(bitmap.size(), (2, 3));
        // Bigger than a stored-block maximum, so the IDAT is more than one block.
        let huge = png_bytes(200, 100, &vec![128_u8; 200 * 100 * 4]);
        assert_eq!(cpui::Bitmap::from_png(&huge).expect("a readable PNG").size(), (200, 100));
    }

    #[test]
    fn base64_matches_the_known_encoding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
