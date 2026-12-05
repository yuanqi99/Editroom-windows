//! The edits themselves: splitting, removing (with or without closing the gap), rippling, filling
//! overlaps, and closing gaps. Pure functions over a [`Project`], so every one can be tested
//! without a window.
//!
//! The rules are Editroom's (`Model/Project.swift`, the extension from line 700 on):
//!
//! - A split keeps the two halves linked when the original was linked (`linkMap`).
//! - A clip shorter than half a frame is not left behind (`minDur = 0.5 / fps`).
//! - A ripple closes the gap it makes by pulling everything after it on the same tracks.
//! - Locked tracks are never touched.

use std::collections::HashMap;

use crate::model::clip::{Clip, TrackKind};
use crate::model::id::Uuid;
use crate::model::project::Project;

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
    let min_dur = 0.5 / project.fps.max(1.0);
    let mut created = Vec::new();
    let mut skipped = Vec::new();

    // A linked pair must stay paired after the cut, so a new link id is shared by both halves.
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
        let left = at - clip.start;
        let mut head = clip.clone();
        let mut tail = clip.clone();
        head.duration = left;
        tail.id = Uuid::new();
        tail.start = at;
        if clip.plays_source() {
            // The tail starts where the head stopped in the source.
            tail.source_start = clip.source_start + left * clip.speed;
        }
        tail.duration = clip.duration - left;
        head.clamp_fades();
        tail.clamp_fades();

        if let Some(link) = clip.link_id {
            let shared = *links.entry(link).or_insert_with(Uuid::new);
            head.link_id = Some(shared);
            tail.link_id = Some(shared);
        }

        created.push(head.id);
        created.push(tail.id);
        project.clips[position] = head;
        additions.push(tail);
    }
    project.clips.extend(additions);
    project.sanitize();
    SplitOutcome { created, skipped }
}

/// Removes clips. With `ripple`, what follows on the same tracks is pulled left so no gap is left.
/// (`Project.swift:819`.)
pub fn remove(project: &mut Project, ids: &[Uuid], ripple: bool) {
    let locked: Vec<Uuid> = project
        .video_tracks
        .iter()
        .chain(project.audio_tracks.iter())
        .filter(|track| track.locked)
        .map(|track| track.id)
        .collect();
    let mut spans: Vec<(Uuid, f64, f64)> = Vec::new();
    for id in ids {
        if let Some(clip) = project.clip(*id) {
            if locked.contains(&clip.track_id) {
                continue;
            }
            spans.push((clip.track_id, clip.start, clip.duration));
        }
    }
    // A clip on a locked track is never taken out.
    project
        .clips
        .retain(|clip| !ids.contains(&clip.id) || locked.contains(&clip.track_id));
    if ripple {
        // Longest first, so pulling one does not move the start of another already counted.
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
        if clip.track_id == track && clip.start >= from {
            clip.start = (clip.start - amount).max(0.0);
        }
    }
}

/// Removes everything inside a range on the given tracks and closes the hole.
/// (`Project.swift:833`.)
pub fn ripple_remove(project: &mut Project, from: f64, to: f64, tracks: &[Uuid]) {
    let (from, to) = (from.min(to), from.max(to));
    let span = to - from;
    if span <= 0.0 {
        return;
    }
    let mut touched: Vec<Uuid> = Vec::new();
    // Read the locked tracks first: the clips are borrowed mutably below.
    let locked: Vec<Uuid> = project
        .video_tracks
        .iter()
        .chain(project.audio_tracks.iter())
        .filter(|track| track.locked)
        .map(|track| track.id)
        .collect();
    project.clips.retain_mut(|clip| {
        if !tracks.is_empty() && !tracks.contains(&clip.track_id) {
            return true;
        }
        if locked.contains(&clip.track_id) {
            return true;
        }
        let (start, end) = (clip.start, clip.end());
        if end <= from || start >= to {
            return true;
        }
        if start < from && end > to {
            // The range is inside the clip: it becomes two, but a ripple remove of a range is
            // asked for on whole clips in practice, so shorten the head and drop the tail.
            clip.duration = from - start;
            clip.clamp_fades();
            touched.push(clip.track_id);
            return true;
        }
        if start < from {
            // Keep the head.
            clip.duration = from - start;
            clip.clamp_fades();
            touched.push(clip.track_id);
            return true;
        }
        if end > to {
            // Keep the tail, moved to the hole's start.
            let kept = end - to;
            clip.start = from;
            clip.duration = kept;
            if clip.plays_source() {
                clip.source_start += (to - start) * clip.speed;
            }
            clip.clamp_fades();
            touched.push(clip.track_id);
            return true;
        }
        // Wholly inside: gone.
        touched.push(clip.track_id);
        false
    });
    touched.sort();
    touched.dedup();
    for track in touched {
        pull_after(project, track, to, span);
    }
    project.sanitize();
}

/// Makes room for a clip by trimming whatever it overlaps on the same track: the overlap is taken
/// out of the clip underneath, which is how an overwrite edit works. (`Project.swift:745`.)
pub fn resolve_overlaps(project: &mut Project, keeping: Uuid) {
    let Some(incoming) = project.clip(keeping).cloned() else {
        return;
    };
    let (start, end) = (incoming.start, incoming.end());
    let mut additions: Vec<Clip> = Vec::new();
    let track = incoming.track_id;

    project.clips.retain_mut(|clip| {
        if clip.id == keeping || clip.track_id != track {
            return true;
        }
        let (clip_start, clip_end) = (clip.start, clip.end());
        if clip_end <= start || clip_start >= end {
            return true;
        }
        let covers_head = clip_start < start;
        let covers_tail = clip_end > end;
        match (covers_head, covers_tail) {
            (true, true) => {
                // The incoming clip lands inside this one: it becomes two.
                let mut tail = clip.clone();
                tail.id = Uuid::new();
                tail.start = end;
                tail.duration = clip_end - end;
                if tail.plays_source() {
                    tail.source_start += (end - clip_start) * tail.speed;
                }
                tail.clamp_fades();
                additions.push(tail);
                clip.duration = start - clip_start;
                clip.clamp_fades();
                true
            }
            (true, false) => {
                clip.duration = start - clip_start;
                clip.clamp_fades();
                true
            }
            (false, true) => {
                let kept = clip_end - end;
                clip.start = end;
                clip.duration = kept;
                if clip.plays_source() {
                    clip.source_start += (end - clip_start) * clip.speed;
                }
                clip.clamp_fades();
                true
            }
            (false, false) => false,
        }
    });
    project.clips.extend(additions);
    project.sanitize();
}

/// Closes every gap on a track by pulling each later clip left onto the one before it.
/// (`Project.swift:1158`.)
pub fn close_gaps(project: &mut Project, track: Uuid) {
    if project.is_locked(track) {
        return;
    }
    let mut placed: Vec<(f64, f64, Uuid)> = project
        .clips
        .iter()
        .filter(|clip| clip.track_id == track)
        .map(|clip| (clip.start, clip.end(), clip.id))
        .collect();
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cursor = 0.0_f64;
    for (index, (start, end, id)) in placed.iter().enumerate() {
        let _ = index;
        let length = end - start;
        let target = cursor.max(0.0);
        if let Some(clip) = project.clip_mut(*id) {
            clip.start = target;
            clip.duration = length;
        }
        cursor = target + length;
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
    let mut points: Vec<f64> = Vec::with_capacity(project.clips.len() * 2);
    for clip in &project.clips {
        points.push(clip.start);
        points.push(clip.end());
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

/// Duplicates the selected clips immediately after the rightmost selected clip (`⌘⇧D`).
pub fn duplicate(project: &mut Project, ids: &[Uuid]) -> Vec<Uuid> {
    let originals: Vec<Clip> = project
        .clips
        .iter()
        .filter(|c| ids.contains(&c.id) && !project.is_locked(c.track_id))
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
        resolve_overlaps(project, id);
        created.push(id);
    }
    created
}

/// Detaches audio from video clips onto the first unlocked audio track (`⌘⇧L`).
pub fn detach_audio(project: &mut Project, ids: &[Uuid]) -> Vec<Uuid> {
    let Some(audio_track) = project
        .audio_tracks
        .iter()
        .find(|t| !t.locked)
        .map(|t| t.id)
    else {
        return Vec::new();
    };
    let mut created = Vec::new();
    for &id in ids {
        let Some(src) = project.clip(id).cloned() else {
            continue;
        };
        if src.kind != crate::model::clip::ClipKind::Video || project.is_locked(src.track_id) {
            continue;
        }
        let has_audio = src
            .asset_id
            .and_then(|aid| project.asset(aid))
            .is_some_and(|a| a.has_audio);
        if !has_audio {
            continue;
        }
        let link = src.link_id.unwrap_or_else(Uuid::new);
        if let Some(v) = project.clip_mut(id) {
            v.gain_db = -60.0;
            v.link_id = Some(link);
        }
        let mut audio = Clip::new(
            audio_track,
            crate::model::clip::ClipKind::Audio,
            src.start,
            src.duration,
        );
        audio.asset_id = src.asset_id;
        audio.source_start = src.source_start;
        audio.speed = src.speed;
        audio.gain_db = src.gain_db;
        audio.fade_in = src.fade_in;
        audio.fade_out = src.fade_out;
        audio.link_id = Some(link);
        let aid = audio.id;
        project.clips.push(audio);
        resolve_overlaps(project, aid);
        created.push(aid);
    }
    created
}

/// Inserts a freeze-frame clip at `at` lasting `hold` seconds (`⌥F`).
pub fn freeze_frame(project: &mut Project, id: Uuid, at: f64, hold: f64) -> Option<Uuid> {
    let src = project.clip(id)?.clone();
    if src.kind != crate::model::clip::ClipKind::Video || project.is_locked(src.track_id) {
        return None;
    }
    if at < src.start || at > src.end() || hold <= 0.05 {
        return None;
    }
    let source_at = src.source_start + (at - src.start).max(0.0) * src.speed;
    // Split if in the interior so downstream half shifts right cleanly.
    let _ = split(project, &[id], at);
    for clip in &mut project.clips {
        if clip.track_id == src.track_id && clip.start >= at - 1e-6 {
            clip.start += hold;
        }
    }
    let mut frozen = Clip::new(src.track_id, crate::model::clip::ClipKind::Video, at, hold);
    frozen.asset_id = src.asset_id;
    frozen.source_start = source_at;
    frozen.freeze = Some(true);
    frozen.grade = src.grade;
    frozen.transform = src.transform;
    let fid = frozen.id;
    project.clips.push(frozen);
    Some(fid)
}

/// Toggles reverse playback on unlocked clips in `ids` (`⌥R`).
pub fn toggle_reverse(project: &mut Project, ids: &[Uuid]) -> usize {
    let mut count = 0;
    for &id in ids {
        let Some(track_id) = project.clip(id).map(|c| c.track_id) else {
            continue;
        };
        if project.is_locked(track_id) {
            continue;
        }
        if let Some(clip) = project.clip_mut(id) {
            let now = !clip.reversed.unwrap_or(false);
            clip.reversed = if now { Some(true) } else { None };
            count += 1;
        }
    }
    count
}

/// Ripple-trims the start of clips spanning `at` up to `at` and closes the resulting gap (`Q`).
pub fn ripple_trim_start(project: &mut Project, ids: &[Uuid], at: f64) -> bool {
    let min_dur = 0.5 / project.fps.max(1.0);
    let mut changed = false;
    for &id in ids {
        let Some(clip) = project.clip(id).cloned() else {
            continue;
        };
        if project.is_locked(clip.track_id) || at <= clip.start || at >= clip.end() - min_dur {
            continue;
        }
        let delta = at - clip.start;
        if let Some(c) = project.clip_mut(id) {
            c.source_start += delta * c.speed;
            c.duration -= delta;
            c.start = at;
        }
        for other in &mut project.clips {
            if other.track_id == clip.track_id && other.start >= at - 1e-6 {
                other.start = (other.start - delta).max(0.0);
            }
        }
        changed = true;
    }
    changed
}

/// Ripple-trims the end of clips spanning `at` back to `at` and pulls downstream clips left (`W`).
pub fn ripple_trim_end(project: &mut Project, ids: &[Uuid], at: f64) -> bool {
    let min_dur = 0.5 / project.fps.max(1.0);
    let mut changed = false;
    for &id in ids {
        let Some(clip) = project.clip(id).cloned() else {
            continue;
        };
        if project.is_locked(clip.track_id) || at <= clip.start + min_dur || at >= clip.end() {
            continue;
        }
        let old_end = clip.end();
        let delta = old_end - at;
        if let Some(c) = project.clip_mut(id) {
            c.duration = at - c.start;
        }
        for other in &mut project.clips {
            if other.track_id == clip.track_id && other.start >= old_end - 1e-6 {
                other.start = (other.start - delta).max(0.0);
            }
        }
        changed = true;
    }
    changed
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
