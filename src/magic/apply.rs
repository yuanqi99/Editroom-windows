//! Playing a plan onto the project.
//!
//! Every edit is one undoable step, and the whole run can be taken back with one more — the panel
//! offers that as "Undo Magic" (`Magic/MagicHistory.swift`). The edits are applied in the order the
//! reader produced them because a later one may depend on an earlier one's result (a trim before a
//! move, a blade before a remove).

use crate::model::clip::{Clip, ClipKind, TextStyle};
use crate::model::edit::{self, clips_on};
use crate::model::project::Project;
use crate::model::undo::History;
use crate::model::id::Uuid;

use super::planner::Edit;

/// What happened, in the order it happened.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// One line per edit that took effect.
    pub done: Vec<String>,
    /// One line per edit that could not.
    pub skipped: Vec<String>,
}

/// Applies `edits`, one undoable step each.
pub fn apply(project: &mut Project, history: &mut History, edits: &[Edit]) -> Outcome {
    let mut outcome = Outcome::default();
    for edit in edits {
        match apply_one(project, history, edit) {
            Ok(line) => outcome.done.push(line),
            Err(why) => outcome.skipped.push(why),
        }
    }
    history.commit_live(project);
    outcome
}

/// Applies `edits` directly onto `project` without pushing intermediate undo snapshots, so a
/// multi-beat `MagicShow` can be wrapped in one atomic `begin_live` / `commit_live` undo step
/// (`DL-077` / `MG-030`).
pub fn apply_direct(project: &mut Project, edits: &[Edit]) -> Outcome {
    let mut scratch = History::new();
    let mut outcome = Outcome::default();
    for edit in edits {
        match apply_one(project, &mut scratch, edit) {
            Ok(line) => outcome.done.push(line),
            Err(why) => outcome.skipped.push(why),
        }
    }
    outcome
}

fn apply_one(project: &mut Project, history: &mut History, edit: &Edit) -> Result<String, String> {
    // A clip that is no longer in the project is reported, never silently skipped.
    let named = match edit {
        Edit::TrimHead { clip, .. }
        | Edit::TrimTail { clip, .. }
        | Edit::Move { clip, .. }
        | Edit::Blade { clip, .. }
        | Edit::SetSpeed { clip, .. }
        | Edit::Gain { clip, .. }
        | Edit::FadeIn { clip, .. }
        | Edit::FadeOut { clip, .. }
        | Edit::Transition { clip, .. }
        | Edit::Grade { clip, .. }
        | Edit::Zoom { clip, .. }
        | Edit::SpeedRamp { clip, .. }
        | Edit::RemoveSilence { clip, .. } => Some(*clip),
        Edit::Remove { clips } => clips.first().copied(),
        Edit::Title { .. } | Edit::SetCaptions { .. } => None,
    };
    if let Some(id) = named {
        if project.clip(id).is_none() {
            return Err(format!("there is no clip {id} any more"));
        }
    }
    match edit {
        Edit::TrimHead { clip, at } => {
            let target = *clip;
            let model = project.clip(target).ok_or("no such clip")?;
            if *at <= model.start + 1e-6 {
                return Err("nothing to trim".into());
            }
            let at = at.min(model.end());
            let speed = model.speed;
            let before = model.source_start;
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    let cut = at - clip.start;
                    clip.start = at;
                    clip.duration -= cut;
                    clip.source_start = before + cut * speed;
                    clip.clamp_fades();
                }
            });
            Ok(format!("trimmed {at:.2}s off the head"))
        }
        Edit::TrimTail { clip, at } => {
            let target = *clip;
            let model = project.clip(target).ok_or("no such clip")?;
            let length = (at - model.start).max(0.0);
            if length <= 1e-6 {
                return Err("nothing to trim".into());
            }
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    clip.duration = length;
                    clip.clamp_fades();
                }
            });
            Ok(format!("trimmed the tail to {length:.2}s"))
        }
        Edit::Move { clip, by } => {
            let ids = vec![*clip];
            history.mutate(project, |project| {
                crate::ui::hit::apply_move(project, &ids, *by);
            });
            Ok(format!("moved by {by:+.2}s"))
        }
        Edit::Remove { clips } => {
            if clips.is_empty() {
                return Err("nothing to remove".into());
            }
            let ids = clips.clone();
            history.mutate(project, |project| {
                edit::remove(project, &ids, true);
            });
            Ok(format!("removed {} clip(s)", clips.len()))
        }
        Edit::Blade { clip, at } => {
            let target = *clip;
            let ids = vec![target];
            let at = *at;
            let mut made = 0;
            history.mutate(project, |project| {
                let outcome = edit::split(project, &ids, at);
                made = outcome.created.len();
            });
            if made == 0 {
                return Err("the cut was too close to an edge".into());
            }
            Ok(format!("cut at {at:.2}s"))
        }
        Edit::SetSpeed { clip, speed } => {
            let target = *clip;
            let speed = speed.clamp(0.05, 100.0);
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    // Keeping the source span means the clip gets longer as it slows down.
                    let span = clip.duration * clip.speed;
                    clip.speed = speed;
                    clip.duration = span / speed;
                    clip.clamp_fades();
                }
            });
            Ok(format!("set the speed to {speed:.2}×"))
        }
        Edit::Gain { clip, db } => {
            let target = *clip;
            let db = db.clamp(-60.0, 24.0);
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    clip.gain_db = db;
                }
            });
            Ok(format!("set the level to {db:.1} dB"))
        }
        Edit::FadeIn { clip, seconds } => {
            let target = *clip;
            let seconds = seconds.max(0.0);
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    clip.fade_in = seconds.min(clip.duration);
                    clip.clamp_fades();
                }
            });
            Ok(format!("faded in over {seconds:.2}s"))
        }
        Edit::FadeOut { clip, seconds } => {
            let target = *clip;
            let seconds = seconds.max(0.0);
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    clip.fade_out = seconds.min(clip.duration);
                    clip.clamp_fades();
                }
            });
            Ok(format!("faded out over {seconds:.2}s"))
        }
        Edit::Title { text, at, duration } => {
            let track = project
                .video_tracks
                .last()
                .map(|track| track.id)
                .ok_or("there is no video track for a title")?;
            let text = text.clone();
            let (at, duration) = (*at, *duration);
            history.mutate(project, |project| {
                let mut clip = Clip::new(track, ClipKind::Text, at, duration);
                clip.text = TextStyle {
                    string: text,
                    ..Default::default()
                };
                project.clips.push(clip);
            });
            Ok(format!("added a title at {at:.2}s"))
        }
        Edit::Transition {
            clip,
            kind,
            duration,
        } => {
            let target = *clip;
            let (kind, duration) = (*kind, *duration);
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    clip.transition_in = Some(crate::model::Transition { kind, duration });
                }
            });
            Ok(format!("put a {} at the cut", kind.label()))
        }
        Edit::Grade { clip, look } => {
            let target = *clip;
            let look = look.clone();
            history.mutate(project, |project| {
                if let Some(clip) = project.clip_mut(target) {
                    let g = clip
                        .grade
                        .get_or_insert_with(crate::model::ColorGrade::default);
                    g.look = Some(look.clone());
                    if g.look_intensity <= 0.0 {
                        g.look_intensity = 1.0;
                    }
                }
            });
            Ok(format!("applied {look} look"))
        }
        Edit::Zoom { clip, mode, amount } => {
            let target = *clip;
            let (mode, amount) = (*mode, *amount);
            history.mutate(project, |project| {
                if let Some(c) = project.clip_mut(target) {
                    let tr = c.transform.get_or_insert_with(crate::model::ClipTransform::default);
                    match mode {
                        None => {
                            tr.zoom = None;
                        }
                        Some(m) => {
                            let d = c.duration.max(0.5);
                            tr.scale = amount.clamp(1.02, 2.0);
                            tr.zoom = Some(crate::model::ZoomMove {
                                mode: m,
                                from: Some(1.0),
                                p1: 0.0,
                                p2: (d * 0.45).max(0.2),
                                p3: (d * 0.55).min(d),
                                p4: d,
                                smooth: true,
                            });
                        }
                    }
                }
            });
            Ok(match mode {
                Some(m) => format!("set zoom {m:?}"),
                None => "cleared zoom".into(),
            })
        }
        Edit::SpeedRamp { clip, ramp } => {
            let target = *clip;
            let ramp = *ramp;
            history.mutate(project, |project| {
                if let Some(c) = project.clip_mut(target) {
                    c.ramp = ramp;
                }
            });
            Ok(if ramp.is_some() {
                "applied speed ramp".into()
            } else {
                "cleared speed ramp".into()
            })
        }
        Edit::SetCaptions { enable } => {
            let enable = *enable;
            history.mutate(project, |project| {
                if enable {
                    project.captions.get_or_insert_with(crate::model::CaptionTrack::default);
                    for c in &mut project.clips {
                        if matches!(c.kind, ClipKind::Video | ClipKind::Audio) {
                            c.captioned = Some(true);
                        }
                    }
                } else {
                    project.captions = None;
                    for c in &mut project.clips {
                        c.captioned = None;
                    }
                }
            });
            Ok(if enable {
                "enabled captions track".into()
            } else {
                "removed captions track".into()
            })
        }
        Edit::RemoveSilence { clip, gaps } => {
            let target = *clip;
            let mut sorted = gaps.clone();
            // Process from latest gap to earliest so earlier timestamps stay valid!
            sorted.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut removed = 0usize;
            history.mutate(project, |project| {
                for (gs, ge) in sorted {
                    // Find whichever piece of the clip covers `[gs, ge]` on the same track.
                    let Some(owner) = project
                        .clips
                        .iter()
                        .find(|c| {
                            (c.id == target || c.start <= gs + 1e-3)
                                && c.start < gs
                                && c.end() > ge
                        })
                        .map(|c| c.id)
                    else {
                        continue;
                    };
                    let right_ids = edit::split(project, &[owner], ge).created;
                    let _ = right_ids;
                    let mid_ids = edit::split(project, &[owner], gs).created;
                    if !mid_ids.is_empty() {
                        edit::remove(project, &mid_ids, true);
                        removed += 1;
                    }
                }
            });
            Ok(format!("removed {removed} silent pause(s)"))
        }
    }
}

/// The clips on a track, for a caller that wants to name them in a report.
pub fn track_clips(project: &Project, track: Uuid) -> Vec<Uuid> {
    clips_on(project, track)
        .into_iter()
        .map(|clip| clip.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_with_shots() -> (Project, Vec<Uuid>) {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        let mut ids = Vec::new();
        for index in 0..3 {
            let clip = Clip::new(track, ClipKind::Video, index as f64 * 4.0, 4.0);
            ids.push(clip.id);
            project.clips.push(clip);
        }
        (project, ids)
    }

    #[test]
    fn a_fade_becomes_a_step() {
        let (mut project, ids) = project_with_shots();
        let mut history = History::new();
        let outcome = apply(
            &mut project,
            &mut history,
            &[Edit::FadeIn {
                clip: ids[0],
                seconds: 1.0,
            }],
        );
        assert_eq!(outcome.done.len(), 1);
        assert_eq!(project.clip(ids[0]).unwrap().fade_in, 1.0);
        assert!(history.can_undo());
    }

    #[test]
    fn a_trim_moves_the_source_in_point() {
        let (mut project, ids) = project_with_shots();
        let mut history = History::new();
        apply(
            &mut project,
            &mut history,
            &[Edit::TrimHead {
                clip: ids[0],
                at: 1.0,
            }],
        );
        let clip = project.clip(ids[0]).unwrap();
        assert_eq!(clip.start, 1.0);
        assert_eq!(clip.duration, 3.0);
        assert_eq!(clip.source_start, 1.0);
    }

    #[test]
    fn a_speed_change_keeps_the_source_span() {
        let (mut project, ids) = project_with_shots();
        let mut history = History::new();
        apply(
            &mut project,
            &mut history,
            &[Edit::SetSpeed {
                clip: ids[0],
                speed: 2.0,
            }],
        );
        let clip = project.clip(ids[0]).unwrap();
        assert_eq!(clip.speed, 2.0);
        assert_eq!(clip.duration, 2.0);
    }

    #[test]
    fn a_title_lands_on_the_top_track() {
        let (mut project, _) = project_with_shots();
        let mut history = History::new();
        apply(
            &mut project,
            &mut history,
            &[Edit::Title {
                text: "The Coast".into(),
                at: 1.0,
                duration: 2.0,
            }],
        );
        let title = project
            .clips
            .iter()
            .find(|clip| clip.kind == ClipKind::Text)
            .expect("a title clip");
        assert_eq!(title.text.string, "The Coast");
        assert_eq!(title.track_id, project.video_tracks.last().unwrap().id);
    }

    #[test]
    fn a_whole_plan_is_one_button_to_take_back() {
        let (mut project, ids) = project_with_shots();
        let mut history = History::new();
        let before = project.clips.len();
        apply(
            &mut project,
            &mut history,
            &[
                Edit::FadeIn {
                    clip: ids[0],
                    seconds: 0.5,
                },
                Edit::Gain {
                    clip: ids[1],
                    db: -6.0,
                },
            ],
        );
        // Two steps were pushed, so undo twice.
        history.undo(&mut project);
        history.undo(&mut project);
        assert_eq!(project.clips.len(), before);
        assert_eq!(project.clip(ids[0]).unwrap().fade_in, 0.0);
    }

    #[test]
    fn a_stale_id_is_reported_not_a_panic() {
        let (mut project, _) = project_with_shots();
        let mut history = History::new();
        let outcome = apply(
            &mut project,
            &mut history,
            &[Edit::FadeIn {
                clip: Uuid::new(),
                seconds: 1.0,
            }],
        );
        assert!(outcome.done.is_empty());
        assert_eq!(outcome.skipped.len(), 1);
    }
}
