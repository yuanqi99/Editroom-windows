//! The edits themselves: splitting, removing (with or without closing the gap), rippling, filling
//! overlaps, and closing gaps. Pure functions over a [`Project`], so every one can be tested
//! without a window.
//!
//! The rules are Editroom's (`Model/Project.swift`, the extension from line 700 on):
//!
//! - A linked split preserves the left group and makes a new right group (`linkMap`).
//! - A clip shorter than half a frame is not left behind (`minDur = 0.5 / fps`).
//! - A ripple closes the gap it makes by pulling everything after it on the same tracks.
//! - Locked tracks are never touched.

use std::collections::{HashMap, HashSet};

use crate::mcp::retime;
use crate::model::clip::{Clip, ClipKind, TrackKind};
use crate::model::id::Uuid;
use crate::model::project::{MediaAsset, MediaKind, Project, Track};

/// Selected clips and their partners, with locked tracks excluded.
pub fn linked_unlocked(project: &Project, ids: &[Uuid]) -> Vec<Uuid> {
    let links: HashSet<_> = project.clips.iter()
        .filter(|clip| ids.contains(&clip.id) && !project.is_locked(clip.track_id))
        .filter_map(|clip| clip.link_id)
        .collect();
    project.clips.iter()
        .filter(|clip| !project.is_locked(clip.track_id))
        .filter(|clip| ids.contains(&clip.id) || clip.link_id.is_some_and(|link| links.contains(&link)))
        .map(|clip| clip.id)
        .collect()
}

/// True for pairs created here and for older projects whose linked audio is already a clip.
pub fn video_audio_separated(project: &Project, clip: &Clip) -> bool {
    clip.kind == ClipKind::Video && (clip.audio_separated.unwrap_or(false)
        || clip.link_id.is_some_and(|link| project.clips.iter().any(|partner| {
            partner.kind == ClipKind::Audio && partner.link_id == Some(link)
                && partner.asset_id == clip.asset_id
        })))
}

/// Gets an empty unlocked track, or adds a track above the existing ones.
pub fn free_or_new_track(project: &mut Project, kind: TrackKind, start: f64, duration: f64) -> Uuid {
    let tracks = match kind {
        TrackKind::Video => &mut project.video_tracks,
        TrackKind::Audio => &mut project.audio_tracks,
    };
    if let Some(track) = tracks.iter().filter(|track| !track.locked).find(|track| {
        !project.clips.iter().any(|clip| clip.track_id == track.id
            && clip.start < start + duration - 1e-6 && clip.end() > start + 1e-6)
    }) {
        return track.id;
    }
    let track = Track::new(kind);
    let id = track.id;
    tracks.push(track);
    id
}

/// Inserts the asset, including a linked audio clip if its video file contains sound.
pub fn insert_asset(project: &mut Project, asset: &MediaAsset, time: f64) -> Vec<Uuid> {
    let fps = project.fps.max(1.0);
    let start = project.snap_frame(time.max(0.0));
    let duration = if asset.kind == MediaKind::Image || asset.duration <= 0.0 {
        5.0
    } else {
        ((asset.duration * fps + 1e-6).floor() / fps).max(1.0 / fps)
    };
    let kind = match asset.kind {
        MediaKind::Video => ClipKind::Video,
        MediaKind::Audio => ClipKind::Audio,
        MediaKind::Image => ClipKind::Image,
    };
    let track = free_or_new_track(project, kind.track_kind(), start, duration);
    insert_asset_on_track(project, asset, track, start, 0.0, duration)
}

pub fn insert_asset_on_track(project: &mut Project, asset: &MediaAsset, track: Uuid, start: f64,
    source_start: f64, duration: f64) -> Vec<Uuid>
{
    let kind = match asset.kind {
        MediaKind::Video => ClipKind::Video,
        MediaKind::Audio => ClipKind::Audio,
        MediaKind::Image => ClipKind::Image,
    };
    let expected_track_kind = if kind == ClipKind::Audio {
        TrackKind::Audio
    } else {
        TrackKind::Video
    };
    let track_matches = match expected_track_kind {
        TrackKind::Video => project.video_tracks.iter().any(|t| t.id == track && !t.locked),
        TrackKind::Audio => project.audio_tracks.iter().any(|t| t.id == track && !t.locked),
    };
    let track = if track_matches {
        track
    } else if project.is_locked(track)
        && project.track(track).is_some_and(|t| t.kind == expected_track_kind)
    {
        return Vec::new();
    } else {
        free_or_new_track(project, expected_track_kind, start, duration)
    };
    let mut clip = Clip::new(track, kind, start, duration);
    clip.asset_id = Some(asset.id);
    clip.source_start = source_start;
    let mut inserted = vec![clip.id];
    if kind == ClipKind::Video && asset.has_audio {
        let audio_track = free_or_new_track(project, TrackKind::Audio, start, duration);
        let mut sound = Clip::new(audio_track, ClipKind::Audio, start, duration);
        let link = Uuid::new();
        clip.link_id = Some(link);
        clip.audio_separated = Some(true);
        sound.asset_id = Some(asset.id);
        sound.source_start = source_start;
        sound.link_id = Some(link);
        inserted.push(sound.id);
        project.clips.push(sound);
    }
    project.clips.push(clip);
    resolve_overlaps_for(project, &inserted);
    inserted
}

fn trim_to(clip: &mut Clip, start: f64, end: f64) {
    let old_start = clip.start;
    if clip.plays_source() && start != clip.start {
        clip.source_start = retime::source_time(clip, start).max(0.0);
    }
    clip.start = start;
    clip.duration = (end - start).max(0.0);
    clip.clamp_fades();
    if let Some(tr) = clip.transform.as_mut() {
        tr.shift(start - old_start, clip.duration);
    }
}

/// Applies common edge changes to the unlocked group, constrained by all their footage.
pub fn trim_deltas(project: &mut Project, ids: &[Uuid], head: f64, tail: f64) -> bool {
    let targets = linked_unlocked(project, ids);
    let (head, tail) = limit_trim(project, &targets, head, tail);
    if head.abs() <= 1e-9 && tail.abs() <= 1e-9 {
        return false;
    }
    for id in targets {
        if let Some(clip) = project.clip_mut(id) {
            trim_to(clip, clip.start + head, clip.end() + tail);
        }
    }
    true
}

/// Reports the edge deltas that can be committed, without editing the project.
pub fn trim_offsets(project: &Project, ids: &[Uuid], head: f64, tail: f64) -> (f64, f64) {
    limit_trim(project, &linked_unlocked(project, ids), head, tail)
}

fn limit_trim(project: &Project, targets: &[Uuid], head: f64, tail: f64) -> (f64, f64) {
    if targets.is_empty() || !head.is_finite() || !tail.is_finite() {
        return (0.0, 0.0);
    }
    let shortest = 1.0 / project.fps.max(1.0);
    let mut head_min = f64::NEG_INFINITY;
    let mut tail_max = f64::INFINITY;
    let mut minimum_change = f64::NEG_INFINITY;
    for clip in project.clips.iter().filter(|clip| targets.contains(&clip.id)) {
        head_min = head_min.max(-clip.start);
        minimum_change = minimum_change.max(shortest.min(clip.duration) - clip.duration);
        if clip.plays_source() {
            head_min = head_min.max(-retime::timeline_span(clip, 0.0, clip.source_start));
            if let Some(limit) = retime::source_limit(project, clip).filter(|limit| *limit > 0.0) {
                let available = retime::timeline_span(clip, clip.source_start, limit);
                tail_max = tail_max.min((available - clip.duration).max(0.0));
            }
        }
    }
    let mut new_head = head.max(head_min);
    let mut new_tail = tail.min(tail_max);
    if new_tail - new_head < minimum_change {
        if tail.abs() <= 1e-9 {
            new_head = new_tail - minimum_change;
        } else if head.abs() <= 1e-9 {
            new_tail = new_head + minimum_change;
        } else {
            return (0.0, 0.0);
        }
    }
    (new_head, new_tail)
}

/// What a split did.
pub struct SplitOutcome {
    /// The clips the split made, left and right.
    pub created: Vec<Uuid>,
    /// Clips the split could not happen to, because the cut was too close to an edge.
    pub skipped: Vec<Uuid>,
}

/// Splits every named clip at `at` seconds, if the cut leaves at least half a frame on each side.
/// (`Project.swift:794`.)
pub fn split(project: &mut Project, ids: &[Uuid], at: f64) -> SplitOutcome {
    let targets = linked_unlocked(project, ids);
    split_targets(project, &targets, at)
}

fn split_targets(project: &mut Project, ids: &[Uuid], at: f64) -> SplitOutcome {
    let min_dur = 0.5 / project.fps.max(1.0);
    let mut created = Vec::new();
    let mut skipped = Vec::new();

    // The left pieces keep their link. Each group shares a new link on the right.
    let mut links: HashMap<Uuid, Uuid> = HashMap::new();

    let mut additions: Vec<Clip> = Vec::new();
    for id in ids {
        let Some(position) = project.clips.iter().position(|clip| clip.id == *id) else {
            continue;
        };
        let clip = project.clips[position].clone();
        if at <= clip.start + min_dur || at >= clip.end() - min_dur {
            skipped.push(clip.id);
            continue;
        }
        let mut head = clip.clone();
        let mut tail = clip.clone();
        tail.id = Uuid::new();
        head.fade_out = 0.0;
        tail.fade_in = 0.0;
        tail.transition_in = None;
        trim_to(&mut head, clip.start, at);
        trim_to(&mut tail, at, clip.end());

        if let Some(link) = clip.link_id {
            let shared = *links.entry(link).or_insert_with(Uuid::new);
            tail.link_id = Some(shared);
        }

        created.push(head.id);
        created.push(tail.id);
        project.clips[position] = head;
        additions.push(tail);
    }
    project.clips.extend(additions);
    SplitOutcome { created, skipped }
}

/// Removes clips. With `ripple`, what follows on the same tracks is pulled left so no gap is left.
/// (`Project.swift:819`.)
pub fn remove(project: &mut Project, ids: &[Uuid], ripple: bool) {
    let targets = linked_unlocked(project, ids);
    let mut spans: Vec<(Uuid, f64, f64)> = Vec::new();
    for id in &targets {
        if let Some(clip) = project.clip(*id) {
            spans.push((clip.track_id, clip.end(), clip.duration));
        }
    }
    project.clips.retain(|clip| !targets.contains(&clip.id));
    if ripple {
        // Rightmost first, so pulling one does not move the start of another already counted.
        spans.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (track, start, duration) in spans {
            pull_after(project, track, start, duration);
        }
    }
    project.sanitize();
}

/// Pulls everything on `track` that begins at or after `from` left by `amount`.
fn pull_after(project: &mut Project, track: Uuid, from: f64, amount: f64) {
    for clip in &mut project.clips {
        if clip.track_id == track && clip.start >= from - 1e-6 {
            clip.start = (clip.start - amount).max(0.0);
        }
    }
}

/// Removes everything inside a range on the given tracks and closes the hole.
/// (`Project.swift:833`.)
pub fn ripple_remove(project: &mut Project, from: f64, to: f64, tracks: &[Uuid]) {
    let (from, to) = (from.min(to), from.max(to));
    let span = to - from;
    if span < 0.5 / project.fps.max(1.0) {
        return;
    }
    let targets: HashSet<_> = project
        .video_tracks
        .iter()
        .chain(project.audio_tracks.iter())
        .filter(|track| !track.locked && (tracks.is_empty() || tracks.contains(&track.id)))
        .map(|track| track.id)
        .collect();
    for edge in [from, to] {
        let ids: Vec<_> = project.clips.iter()
            .filter(|clip| targets.contains(&clip.track_id) && clip.start < edge && clip.end() > edge)
            .map(|clip| clip.id)
            .collect();
        split_targets(project, &ids, edge);
    }
    let eps = 0.5 / project.fps.max(1.0);
    project.clips.retain(|clip| {
        !targets.contains(&clip.track_id) || clip.start < from - eps || clip.end() > to + eps
    });
    for clip in project.clips.iter_mut()
        .filter(|clip| targets.contains(&clip.track_id) && clip.start >= to - eps)
    {
        clip.start = (clip.start - span).max(0.0);
    }
    project.sanitize();
}

/// Makes room for a clip by trimming whatever it overlaps on the same track: the overlap is taken
/// out of the clip underneath, which is how an overwrite edit works. (`Project.swift:745`.)
pub fn resolve_overlaps(project: &mut Project, keeping: Uuid) {
    resolve_overlaps_for(project, &[keeping]);
}

/// Overwrites clips under this group, keeping the whole incoming selection intact.
pub fn resolve_overlaps_for(project: &mut Project, keeping: &[Uuid]) {
    let eps = 1e-6;
    let spans: Vec<_> = project.clips.iter()
        .filter(|clip| keeping.contains(&clip.id) && !project.is_locked(clip.track_id))
        .map(|clip| (clip.track_id, clip.start, clip.end()))
        .collect();
    let mut rights: HashMap<(Uuid, i64, i64), Vec<Uuid>> = HashMap::new();

    for (track, start, end) in spans {
        let mut additions = Vec::new();
        project.clips.retain_mut(|clip| {
            let (clip_start, clip_end) = (clip.start, clip.end());
            if keeping.contains(&clip.id) || clip.track_id != track
                || clip_end <= start + eps || clip_start >= end - eps
            {
                return true;
            }
            let covers_head = clip_start < start - eps;
            let covers_tail = clip_end > end + eps;
            if covers_head && covers_tail {
                let mut tail = clip.clone();
                tail.id = Uuid::new();
                if let Some(link) = tail.link_id.take() {
                    let key = (link, (start * 1000.0).round() as i64, (end * 1000.0).round() as i64);
                    rights.entry(key).or_default().push(tail.id);
                }
                tail.fade_in = 0.0;
                tail.transition_in = None;
                trim_to(&mut tail, end, clip_end);
                additions.push(tail);
                clip.fade_out = 0.0;
            }
            if covers_head {
                trim_to(clip, clip_start, start);
            } else if covers_tail {
                trim_to(clip, end, clip_end);
            }
            covers_head || covers_tail
        });
        project.clips.extend(additions);
    }

    for parts in rights.values() {
        let kinds = parts.iter().filter_map(|id| project.clip(*id).map(|c| c.kind));
        let paired = kinds.clone().any(|kind| kind == ClipKind::Audio)
            && kinds.clone().any(|kind| kind == ClipKind::Video);
        if paired {
            let link = Uuid::new();
            for clip in project.clips.iter_mut().filter(|clip| parts.contains(&clip.id)) {
                clip.link_id = Some(link);
            }
        }
    }
    project.sanitize();
}

/// Closes every gap on a track by pulling each later clip (and its linked unlocked partners)
/// left onto the one before it while keeping linked A/V sync intact (`Project.swift:1158`).
pub fn close_gaps(project: &mut Project, track: Uuid) {
    if project.is_locked(track) {
        return;
    }
    let mut placed: Vec<(f64, Uuid)> = project
        .clips
        .iter()
        .filter(|clip| clip.track_id == track)
        .map(|clip| (clip.start, clip.id))
        .collect();
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = 0.0_f64;
    let mut moved_ids: HashSet<Uuid> = HashSet::new();
    for (_, id) in placed {
        let Some((start, end)) = project.clip(id).map(|c| (c.start, c.end())) else {
            continue;
        };
        let length = end - start;
        let gap = (start - cursor).max(0.0);
        if gap > 1e-6 && !moved_ids.contains(&id) {
            let group = linked_unlocked(project, &[id]);
            // Ensure no linked partner would go negative or overlap an earlier clip on its own track.
            let mut safe_shift = gap;
            for &gid in &group {
                if let Some(c) = project.clip(gid) {
                    safe_shift = safe_shift.min(c.start);
                    let prev_end = project
                        .clips
                        .iter()
                        .filter(|other| {
                            other.track_id == c.track_id
                                && !group.contains(&other.id)
                                && other.end() <= c.start + 1e-6
                        })
                        .map(|other| other.end())
                        .fold(0.0_f64, f64::max);
                    safe_shift = safe_shift.min((c.start - prev_end).max(0.0));
                }
            }
            if safe_shift > 1e-6 {
                for &gid in &group {
                    if let Some(c) = project.clip_mut(gid) {
                        c.start = (c.start - safe_shift).max(0.0);
                    }
                    moved_ids.insert(gid);
                }
            }
        }
        if let Some(c) = project.clip(id) {
            cursor = c.end().max(cursor + length);
        }
    }
    project.sanitize();
}

/// Closes gaps on every unlocked track.
pub fn close_all_gaps(project: &mut Project) {
    let tracks: Vec<Uuid> = project
        .video_tracks
        .iter()
        .chain(project.audio_tracks.iter())
        .filter(|track| !track.locked)
        .map(|track| track.id)
        .collect();
    for track in tracks {
        close_gaps(project, track);
    }
}

/// Where the next edit point after `time` is, on either side. The edit points are every clip's
/// start and end, plus the playhead's own frame grid. (`Project.swift:650`.)
pub fn edit_points(project: &Project) -> Vec<f64> {
    let mut points: Vec<f64> = Vec::with_capacity(project.clips.len() * 2 + 8);
    for clip in &project.clips {
        points.push(clip.start);
        points.push(clip.end());
    }
    for marker in project.marker_list() {
        points.push(marker.time);
    }
    if let Some(t) = project.in_point {
        points.push(t);
    }
    if let Some(t) = project.out_point {
        points.push(t);
    }
    points.push(0.0);
    points.push(project.duration());
    points.sort_by(f64::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    points
}

/// The nearest edit point in `direction` (+1 or −1), or the current time when there is none.
pub fn jump_to_edit(project: &Project, time: f64, forward: bool) -> f64 {
    let points = edit_points(project);
    if forward {
        points
            .into_iter()
            .find(|point| *point > time + 1e-9)
            .unwrap_or(time)
    } else {
        points
            .into_iter()
            .rev()
            .find(|point| *point < time - 1e-9)
            .unwrap_or(time)
    }
}

/// Every clip on a track, in time order.
pub fn clips_on(project: &Project, track: Uuid) -> Vec<&Clip> {
    let mut clips: Vec<&Clip> = project
        .clips
        .iter()
        .filter(|clip| clip.track_id == track)
        .collect();
    clips.sort_by(|a, b| a.start.total_cmp(&b.start));
    clips
}

/// The tracks of one kind, top to bottom.
pub fn tracks_of(project: &Project, kind: TrackKind) -> Vec<Uuid> {
    match kind {
        TrackKind::Video => project.video_tracks.iter().map(|track| track.id).collect(),
        TrackKind::Audio => project.audio_tracks.iter().map(|track| track.id).collect(),
    }
}

/// Adds a 0.5 s Cross Dissolve transition to every unlocked clip in `ids` (`⌘D`).
pub fn add_dissolve(project: &mut Project, ids: &[Uuid]) -> usize {
    let mut count = 0;
    for id in ids {
        let Some(track_id) = project.clip(*id).map(|c| c.track_id) else {
            continue;
        };
        if project.is_locked(track_id) {
            continue;
        }
        if let Some(clip) = project.clip_mut(*id) {
            let dur = (clip.duration * 0.5).min(0.5).max(0.1);
            clip.transition_in = Some(crate::model::clip::Transition {
                kind: crate::model::clip::TransitionKind::Dissolve,
                duration: dur,
            });
            count += 1;
        }
    }
    count
}

/// Duplicates the selected clips (including linked unlocked partners) immediately after the
/// rightmost selected clip (`⌘⇧D`).
pub fn duplicate(project: &mut Project, ids: &[Uuid]) -> Vec<Uuid> {
    let targets = linked_unlocked(project, ids);
    let originals: Vec<Clip> = project
        .clips
        .iter()
        .filter(|c| targets.contains(&c.id) && !project.is_locked(c.track_id))
        .cloned()
        .collect();
    if originals.is_empty() {
        return Vec::new();
    }
    let min_start = originals
        .iter()
        .map(|c| c.start)
        .fold(f64::INFINITY, f64::min);
    let max_end = originals
        .iter()
        .map(|c| c.end())
        .fold(0.0_f64, f64::max);
    let shift = max_end - min_start;

    let mut link_map: HashMap<Uuid, Uuid> = HashMap::new();
    let mut created = Vec::with_capacity(originals.len());
    for mut copy in originals {
        copy.id = Uuid::new();
        copy.start += shift;
        if let Some(old_link) = copy.link_id {
            let new_link = *link_map.entry(old_link).or_insert_with(Uuid::new);
            copy.link_id = Some(new_link);
        }
        let id = copy.id;
        project.clips.push(copy);
        created.push(id);
    }
    resolve_overlaps_for(project, &created);
    created
}

/// Pastes copied clips at `at` seconds: remaps `link_id` so copies are never tied to originals,
/// falls back to an unlocked/new track if the original track is gone or locked (e.g. cross-tab
/// paste), overwrites cleanly in one batch, and returns `(created_ids, rightmost_end)`.
pub fn paste_clips(project: &mut Project, copies: &[Clip], at: f64) -> (Vec<Uuid>, f64) {
    if copies.is_empty() {
        return (Vec::new(), at);
    }
    let min_start = copies
        .iter()
        .map(|c| c.start)
        .fold(f64::INFINITY, f64::min);
    let mut link_map: HashMap<Uuid, Uuid> = HashMap::new();
    let mut created = Vec::with_capacity(copies.len());
    let mut max_end = at;
    for orig in copies {
        let mut clip = orig.clone();
        clip.id = Uuid::new();
        clip.start = (at + (clip.start - min_start)).max(0.0);
        if let Some(old_link) = clip.link_id {
            let new_link = *link_map.entry(old_link).or_insert_with(Uuid::new);
            clip.link_id = Some(new_link);
        }
        let track_kind = if clip.kind == ClipKind::Audio {
            TrackKind::Audio
        } else {
            TrackKind::Video
        };
        let track_ok = project
            .track(clip.track_id)
            .is_some_and(|t| t.kind == track_kind && !t.locked);
        if !track_ok {
            clip.track_id = free_or_new_track(project, track_kind, clip.start, clip.duration);
        }
        max_end = max_end.max(clip.end());
        let id = clip.id;
        project.clips.push(clip);
        created.push(id);
    }
    resolve_overlaps_for(project, &created);
    (created, max_end)
}

/// Unlinks a picture and sound. A legacy video with embedded sound gets a standalone audio clip.
pub fn detach_audio(project: &mut Project, ids: &[Uuid]) -> Vec<Uuid> {
    let mut changed = Vec::new();
    for &id in ids {
        if changed.contains(&id) {
            continue;
        }
        let Some(src) = project.clip(id).cloned() else {
            continue;
        };
        if project.is_locked(src.track_id) {
            continue;
        }
        let members = linked_unlocked(project, &[id]);
        if members.len() > 1 {
            for member in members {
                if let Some(clip) = project.clip_mut(member) {
                    if clip.kind == ClipKind::Video {
                        clip.audio_separated = Some(true);
                    }
                    clip.link_id = None;
                }
                changed.push(member);
            }
            continue;
        }
        if src.kind != ClipKind::Video || video_audio_separated(project, &src) || src.is_freeze() {
            continue;
        }
        let has_audio = src
            .asset_id
            .and_then(|aid| project.asset(aid))
            .is_some_and(|a| a.has_audio);
        if !has_audio {
            continue;
        }
        if let Some(v) = project.clip_mut(id) {
            v.audio_separated = Some(true);
            v.link_id = None;
        }
        let audio_track = free_or_new_track(project, TrackKind::Audio, src.start, src.duration);
        let mut audio = src;
        audio.id = Uuid::new();
        audio.track_id = audio_track;
        audio.kind = ClipKind::Audio;
        audio.audio_separated = None;
        audio.grade = None;
        audio.transform = None;
        audio.link_id = None;
        let aid = audio.id;
        project.clips.push(audio);
        changed.extend([id, aid]);
    }
    changed
}

/// Inserts a freeze-frame clip at `at` lasting `hold` seconds (`⌥F`).
pub fn freeze_frame(project: &mut Project, id: Uuid, at: f64, hold: f64) -> Option<Uuid> {
    let src = project.clip(id)?.clone();
    if src.kind != crate::model::clip::ClipKind::Video
        || src.is_freeze()
        || project.is_locked(src.track_id)
    {
        return None;
    }
    if at < src.start || at > src.end() || hold <= 0.05 {
        return None;
    }
    let source_at = retime::frame_source_time(project, &src, at);
    // Split if in the interior so downstream half shifts right cleanly.
    let group = linked_unlocked(project, &[id]);
    let tracks: HashSet<_> = project.clips.iter().filter(|clip| group.contains(&clip.id))
        .map(|clip| clip.track_id).collect();
    let _ = split_targets(project, &group, at);
    let downstream: Vec<_> = project.clips.iter()
        .filter(|clip| tracks.contains(&clip.track_id) && clip.start >= at - 1e-6)
        .map(|clip| clip.id).collect();
    let mut shifting = linked_unlocked(project, &downstream);
    for clip in project.clips.iter_mut().filter(|clip| shifting.contains(&clip.id)) {
        clip.start += hold;
    }
    let mut frozen = Clip::new(src.track_id, crate::model::clip::ClipKind::Video, at, hold);
    frozen.asset_id = src.asset_id;
    frozen.source_start = source_at;
    frozen.freeze = Some(true);
    frozen.grade = src.grade;
    frozen.transform = src.transform;
    let fid = frozen.id;
    project.clips.push(frozen);
    shifting.push(fid);
    resolve_overlaps_for(project, &shifting);
    Some(fid)
}

/// Toggles reverse playback on unlocked clips in `ids` (`⌥R`).
pub fn toggle_reverse(project: &mut Project, ids: &[Uuid]) -> usize {
    let mut count = 0;
    let mut handled = HashSet::new();
    for &id in ids {
        let Some(primary) = project.clip(id) else {
            continue;
        };
        if !primary.plays_source() || project.is_locked(primary.track_id) || handled.contains(&id) {
            continue;
        }
        let backwards = !primary.plays_backwards();
        let restore_legacy = primary.reversed_from.is_some();
        for member in linked_unlocked(project, &[id]) {
            if !handled.insert(member) {
                continue;
            }
            let Some(current) = project.clip(member).cloned().filter(Clip::plays_source) else {
                continue;
            };
            if restore_legacy {
                if let Some(original) = current.reversed_from
                    && let Some(clip) = project.clip_mut(member)
                {
                    clip.asset_id = Some(original.asset_id);
                    clip.source_start = original.source_start;
                    clip.reversed_from = None;
                    clip.reversed = None;
                    count += 1;
                }
                continue;
            }
            if current.reversed_from.is_some() || current.plays_backwards() == backwards {
                continue;
            }
            let Some(length) = retime::source_limit(project, &current).filter(|length| *length > 0.0) else {
                continue;
            };
            if let Some(clip) = project.clip_mut(member) {
                clip.source_start = (length - (current.source_start + retime::source_length(&current))).max(0.0);
                clip.ramp = current.ramp.map(|ramp| retime::mirrored_ramp(&ramp, length));
                clip.reversed = backwards.then_some(true);
                count += 1;
            }
        }
    }
    count
}

/// Keeps footage duration, shifting what follows on the selected tracks as needed.
pub fn set_speed(project: &mut Project, ids: &[Uuid], speed: f64) {
    if !speed.is_finite() {
        return;
    }
    let targets = linked_unlocked(project, ids);
    retime::retime(project, &targets, |clip| clip.speed = speed.clamp(0.05, 100.0));
}

pub fn reset_playback(project: &mut Project, id: Uuid) {
    let targets = linked_unlocked(project, &[id]);
    retime::retime(project, &targets, |clip| {
        clip.speed = 1.0;
        clip.ramp = None;
    });
    for clip in project.clips.iter_mut().filter(|clip| targets.contains(&clip.id)) {
        clip.gain_db = 0.0;
    }
}

/// Ripple-trims the start of clips spanning `at` up to `at` and closes the resulting gap (`Q`).
pub fn ripple_trim_start(project: &mut Project, ids: &[Uuid], at: f64) -> bool {
    let Some((from, to, tracks)) = ripple_trim_range(project, ids, at, true) else {
        return false;
    };
    ripple_remove(project, from, to, &tracks);
    true
}

/// Ripple-trims the end of clips spanning `at` back to `at` and pulls downstream clips left (`W`).
pub fn ripple_trim_end(project: &mut Project, ids: &[Uuid], at: f64) -> bool {
    let Some((from, to, tracks)) = ripple_trim_range(project, ids, at, false) else {
        return false;
    };
    ripple_remove(project, from, to, &tracks);
    true
}

/// The nearest edit to the playhead on the selected tracks, or on all tracks without a selection.
pub fn ripple_trim_range(project: &Project, ids: &[Uuid], at: f64, head: bool)
    -> Option<(f64, f64, Vec<Uuid>)>
{
    let under: Vec<_> = project.clips.iter().filter(|clip| {
        clip.start < at && clip.end() > at && !project.is_locked(clip.track_id)
    }).collect();
    let selected: Vec<_> = under.iter().filter(|clip| ids.contains(&clip.id)).map(|clip| clip.id).collect();
    let tracks: Vec<_> = if selected.is_empty() {
        project.video_tracks.iter().chain(&project.audio_tracks)
            .filter(|track| !track.locked).map(|track| track.id).collect()
    } else {
        let linked = linked_unlocked(project, &selected);
        project.clips.iter().filter(|clip| linked.contains(&clip.id)).map(|clip| clip.track_id).collect()
    };
    let edges = under.iter().filter(|clip| tracks.contains(&clip.track_id));
    let (from, to) = if head {
        (edges.map(|clip| clip.start).max_by(f64::total_cmp)?, at)
    } else {
        (at, edges.map(|clip| clip.end()).min_by(f64::total_cmp)?)
    };
    (to - from >= 0.5 / project.fps.max(1.0)).then_some((from, to, tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::ClipKind;

    fn project_with_two_clips() -> (Project, Uuid, Uuid, Uuid) {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        let a = Clip::new(track, ClipKind::Video, 0.0, 4.0);
        let b = Clip::new(track, ClipKind::Video, 6.0, 3.0);
        let (id_a, id_b) = (a.id, b.id);
        project.clips.push(a);
        project.clips.push(b);
        (project, track, id_a, id_b)
    }

    fn project_with_linked_pair() -> (Project, Uuid, Uuid, Uuid) {
        let (mut project, _, video, _) = project_with_two_clips();
        let link = Uuid::new();
        let asset_id = Uuid::new();
        let picture = project.clip_mut(video).unwrap();
        picture.link_id = Some(link);
        picture.asset_id = Some(asset_id);
        picture.source_start = 1.0;
        picture.fade_in = 0.5;
        picture.fade_out = 0.75;
        project.assets.push(crate::model::project::MediaAsset {
            id: asset_id,
            path: "source.mp4".into(),
            kind: crate::model::project::MediaKind::Video,
            name: "source.mp4".into(),
            duration: 12.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            relative_path: None,
            playable_path: None,
            bookmark: None,
        });
        let track = project.audio_tracks[0].id;
        let mut sound = Clip::new(track, ClipKind::Audio, 0.0, 4.0);
        sound.link_id = Some(link);
        sound.asset_id = Some(asset_id);
        sound.source_start = 1.0;
        let audio = sound.id;
        project.clips.push(sound);
        (project, video, audio, link)
    }

    #[test]
    fn a_linked_split_keeps_the_original_group_on_the_left() {
        let (mut project, picture, audio, original) = project_with_linked_pair();
        let result = split(&mut project, &[picture, audio], 2.0);
        let head = project.clip(picture).unwrap();
        let right = project.clip(result.created[1]).unwrap();
        assert_eq!(head.link_id, Some(original));
        assert_eq!(project.clip(audio).unwrap().link_id, Some(original));
        assert_ne!(right.link_id, Some(original));
        assert_eq!(right.link_id, project.clip(result.created[3]).unwrap().link_id);
        assert_eq!((head.fade_in, head.fade_out), (0.5, 0.0));
        assert_eq!((right.fade_in, right.fade_out, right.source_start), (0.0, 0.75, 3.0));
    }

    #[test]
    fn a_blade_on_a_locked_track_leaves_both_members_alone() {
        let (mut project, picture, _, _) = project_with_linked_pair();
        project.video_tracks[0].locked = true;
        let before = project.clone();
        let result = split(&mut project, &[picture], 2.0);
        assert!(result.created.is_empty());
        assert_eq!(project, before);
    }

    #[test]
    fn deleting_one_linked_clip_deletes_its_unlocked_partner() {
        let (mut project, picture, audio, _) = project_with_linked_pair();
        remove(&mut project, &[picture], false);
        assert!(project.clip(picture).is_none());
        assert!(project.clip(audio).is_none());
    }

    #[test]
    fn reversing_a_trimmed_pair_preserves_the_original_footage() {
        let (mut project, picture, audio, _) = project_with_linked_pair();
        assert_eq!(toggle_reverse(&mut project, &[picture]), 2);
        for id in [picture, audio] {
            let clip = project.clip(id).unwrap();
            assert!(clip.plays_backwards());
            assert_eq!(clip.source_start, 7.0);
        }
        assert_eq!(toggle_reverse(&mut project, &[audio]), 2);
        for id in [picture, audio] {
            let clip = project.clip(id).unwrap();
            assert!(!clip.plays_backwards());
            assert_eq!(clip.source_start, 1.0);
        }
    }

    #[test]
    fn detaching_a_linked_pair_keeps_exactly_two_clips() {
        let (mut project, picture, audio, _) = project_with_linked_pair();
        let before = project.clips.len();
        detach_audio(&mut project, &[audio]);
        assert_eq!(project.clips.len(), before);
        assert!(project.clip(picture).unwrap().link_id.is_none());
        assert!(project.clip(audio).unwrap().link_id.is_none());
    }

    #[test]
    fn ripple_trim_without_selection_removes_time_across_the_tracks() {
        let (mut project, picture, audio, _) = project_with_linked_pair();
        assert!(ripple_trim_start(&mut project, &[], 2.0));
        assert!(project.clip(picture).is_none());
        assert!(project.clip(audio).is_none());
        let carried: Vec<_> = project.clips.iter().filter(|clip| clip.start == 0.0).collect();
        assert_eq!(carried.len(), 2);
        assert!(carried.iter().all(|clip| clip.source_start == 3.0 && clip.duration == 2.0));
        assert_eq!(carried[0].link_id, carried[1].link_id);
    }

    #[test]
    fn a_split_makes_two_and_keeps_the_shape() {
        let (mut project, _track, id, _) = project_with_two_clips();
        let outcome = split(&mut project, &[id], 1.5);
        assert_eq!(outcome.created.len(), 2);
        let mut clips: Vec<(f64, f64)> = project
            .clips
            .iter()
            .filter(|clip| clip.start < 5.0)
            .map(|clip| (clip.start, clip.duration))
            .collect();
        clips.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(clips, vec![(0.0, 1.5), (1.5, 2.5)]);
    }

    #[test]
    fn a_split_too_close_to_the_edge_is_skipped() {
        let (mut project, _track, id, _) = project_with_two_clips();
        let outcome = split(&mut project, &[id], 0.001);
        assert_eq!(outcome.skipped, vec![id]);
        assert_eq!(project.clips.len(), 2);
    }

    #[test]
    fn removing_with_a_ripple_closes_the_gap() {
        let (mut project, track, _id_a, id_b) = project_with_two_clips();
        remove(&mut project, &[id_b], true);
        assert_eq!(project.clips.len(), 1);
        let remaining = clips_on(&project, track);
        assert_eq!(remaining[0].start, 0.0);
    }

    #[test]
    fn removing_without_a_ripple_leaves_the_gap() {
        let (mut project, _track, _id_a, id_b) = project_with_two_clips();
        remove(&mut project, &[id_b], false);
        assert_eq!(project.clips.len(), 1);
    }

    #[test]
    fn closing_gaps_stacks_the_clips() {
        let (mut project, track, _id_a, _id_b) = project_with_two_clips();
        let before = project.clips.len();
        close_gaps(&mut project, track);
        let clips = clips_on(&project, track);
        assert_eq!(clips.len(), before);
        assert_eq!(clips[0].start, 0.0);
        assert_eq!(clips[1].start, 4.0);
    }

    #[test]
    fn an_overwrite_trims_the_clip_underneath() {
        let (mut project, _track, id_a, _id_b) = project_with_two_clips();
        // A clip landing 2 s into the first one, and running 3 s.
        let track = project.video_tracks[0].id;
        let incoming = Clip::new(track, ClipKind::Video, 2.0, 3.0);
        let id = incoming.id;
        project.clips.push(incoming);
        resolve_overlaps(&mut project, id);
        let first = project.clip(id_a).unwrap();
        assert_eq!(first.duration, 2.0);
        assert_eq!(project.clip(id).unwrap().duration, 3.0);
    }

    #[test]
    fn an_overwrite_inside_a_clip_splits_it() {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        let long = Clip::new(track, ClipKind::Video, 0.0, 10.0);
        let long_id = long.id;
        project.clips.push(long);
        let incoming = Clip::new(track, ClipKind::Video, 3.0, 2.0);
        let id = incoming.id;
        project.clips.push(incoming);
        resolve_overlaps(&mut project, id);
        let on_track = clips_on(&project, track);
        assert_eq!(on_track.len(), 3);
        let starts: Vec<f64> = on_track.iter().map(|clip| clip.start).collect();
        assert_eq!(starts, vec![0.0, 3.0, 5.0]);
        assert_eq!(project.clip(long_id).unwrap().duration, 3.0);
    }

    #[test]
    fn a_locked_track_is_left_alone() {
        let (mut project, track, id_a, _) = project_with_two_clips();
        if let Some(track) = project.video_tracks.get_mut(0) {
            track.locked = true;
        }
        remove(&mut project, &[id_a], true);
        assert!(project.clip(id_a).is_some());
        close_gaps(&mut project, track);
        assert_eq!(project.clip(id_a).unwrap().start, 0.0);
    }

    #[test]
    fn jumping_finds_the_next_edit() {
        let (project, _track, _a, _b) = project_with_two_clips();
        assert_eq!(jump_to_edit(&project, 1.0, true), 4.0);
        assert_eq!(jump_to_edit(&project, 5.0, false), 4.0);
        assert_eq!(jump_to_edit(&project, 0.0, false), 0.0);
    }
}
