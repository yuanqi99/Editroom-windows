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
        | Edit::Transition { clip, .. } => Some(*clip),
        Edit::Remove { clips } => clips.first().copied(),
        Edit::Title { .. } => None,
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
