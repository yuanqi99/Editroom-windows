//! Undo and redo: whole-project snapshots, exactly as Editroom does it.
//!
//! There is no `UndoManager`. Every change pushes a copy of the project onto a stack of at most 200
//! (`EditorModel.swift:945`), and a drag is folded into a single step: the project is snapshotted
//! when the gesture starts, and the step is committed when the pointer is released or 0.8 s pass
//! without another change. (`EditorModel.swift:975`-`1018`.)

use std::time::{Duration, Instant};

use super::project::Project;

/// How many steps are kept. (`EditorModel.swift:952`.)
pub const LIMIT: usize = 200;
/// How long a drag may pause before it counts as its own step. (`EditorModel.swift:1008`.)
pub const LIVE_COMMIT: Duration = Duration::from_millis(800);

/// The undo history of one project.
pub struct History {
    past: Vec<Project>,
    future: Vec<Project>,
    /// The project as it was when the current drag began, if it is dragging.
    live: Option<Project>,
    /// When the live step last changed, for the 0.8 s commit.
    live_changed: Option<Instant>,
}

impl History {
    pub fn new() -> History {
        History {
            past: Vec::new(),
            future: Vec::new(),
            live: None,
            live_changed: None,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty() || self.live.is_some()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo_depth(&self) -> usize {
        self.past.len()
    }

    /// Runs `change` as one undoable step. The project is snapshotted first, then normalised, the
    /// way every edit in Swift ends in `Project.sanitize()`.
    pub fn mutate<R>(&mut self, project: &mut Project, change: impl FnOnce(&mut Project) -> R) -> R {
        // A change while a drag is live ends the drag: its step is already on the stack.
        self.live = None;
        self.live_changed = None;
        self.past.push(project.clone());
        if self.past.len() > LIMIT {
            self.past.remove(0);
        }
        self.future.clear();
        let result = change(project);
        project.sanitize();
        result
    }

    /// Marks the start of a drag. Later changes fold into one step until [`commit_live`].
    /// Repeated calls during the same drag keep the first snapshot.
    pub fn begin_live(&mut self, project: &Project) {
        if self.live.is_none() {
            self.live = Some(project.clone());
        }
        self.live_changed = Some(Instant::now());
    }

    /// Ends the drag, folding everything since [`begin_live`] into one undoable step.
    pub fn commit_live(&mut self, project: &mut Project) {
        if let Some(snapshot) = self.live.take() {
            if snapshot != *project {
                self.past.push(snapshot);
                // `commitLive` does not trim to the limit, unlike `mutate`; the next `mutate`
                // trims. That asymmetry is Editroom's (`EditorModel.swift:1008`).
                self.future.clear();
            }
        }
        self.live_changed = None;
        project.sanitize();
    }

    /// Commits a drag that has been idle for [`LIVE_COMMIT`]. Call once per frame.
    pub fn tick(&mut self, project: &mut Project) {
        if self.live.is_some()
            && self
                .live_changed
                .is_some_and(|at| at.elapsed() >= LIVE_COMMIT)
        {
            self.commit_live(project);
        }
    }

    /// Folds the last step into the one before it, so a run of small edits undoes at once.
    /// (`EditorModel.swift:961`.)
    pub fn amend_last(&mut self, _project: &mut Project) {
        if let Some(last) = self.past.pop() {
            // The last snapshot becomes "how it was before the previous step", which is what the
            // caller wants when it changes a value repeatedly from the same baseline.
            if let Some(previous) = self.past.last_mut() {
                *previous = last;
            } else {
                self.past.push(last);
            }
        }
    }

    pub fn undo(&mut self, project: &mut Project) -> bool {
        self.live = None;
        let Some(previous) = self.past.pop() else {
            return false;
        };
        self.future.push(std::mem::replace(project, previous));
        true
    }

    pub fn redo(&mut self, project: &mut Project) -> bool {
        let Some(next) = self.future.pop() else {
            return false;
        };
        self.past.push(std::mem::replace(project, next));
        true
    }

    /// Forgets the history, as opening another project does.
    pub fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
        self.live = None;
        self.live_changed = None;
    }
}

impl Default for History {
    fn default() -> Self {
        History::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::{Clip, ClipKind};

    fn with_a_clip() -> Project {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        project.clips.push(Clip::new(track, ClipKind::Video, 0.0, 4.0));
        project
    }

    #[test]
    fn a_change_undoes_and_redoes() {
        let mut project = with_a_clip();
        let mut history = History::new();
        history.mutate(&mut project, |p| p.clips[0].start = 2.0);
        assert_eq!(project.clips[0].start, 2.0);
        assert!(history.can_undo());
        assert!(history.undo(&mut project));
        assert_eq!(project.clips[0].start, 0.0);
        assert!(history.redo(&mut project));
        assert_eq!(project.clips[0].start, 2.0);
    }

    #[test]
    fn a_drag_is_one_step() {
        let mut project = with_a_clip();
        let mut history = History::new();
        history.begin_live(&project);
        for step in 1..=10 {
            project.clips[0].start = step as f64 * 0.1;
            history.begin_live(&project);
        }
        history.commit_live(&mut project);
        assert_eq!(history.undo_depth(), 1);
        assert!(history.undo(&mut project));
        assert_eq!(project.clips[0].start, 0.0);
    }

    #[test]
    fn the_stack_stops_at_the_limit() {
        let mut project = with_a_clip();
        let mut history = History::new();
        for i in 0..LIMIT + 20 {
            history.mutate(&mut project, |p| p.clips[0].start = i as f64);
        }
        assert_eq!(history.undo_depth(), LIMIT);
    }

    #[test]
    fn a_drag_that_changes_nothing_adds_no_step() {
        let mut project = with_a_clip();
        let mut history = History::new();
        history.begin_live(&project);
        history.commit_live(&mut project);
        assert_eq!(history.undo_depth(), 0);
    }
}
