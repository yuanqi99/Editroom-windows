//! Playing a plan onto the timeline, one step at a time, the way Editroom's swarm does.
//!
//! The original builds a cut by animating it: clips drop in, trims slide, a title fades up, and the
//! whole thing takes a couple of seconds so you can watch the edit being made
//! (`Magic/MagicShow.swift`, `MagicPlan.swift`). The animation is not decoration — it is how you
//! see what the machine decided before you decide to keep it.
//!
//! This is the clock for that: a plan becomes a list of beats, and the caller asks which beat is
//! due each frame. What a beat looks like is the panel's business; this only says *when*.

use std::time::{Duration, Instant};

use super::planner::{Edit, Plan};

/// How long one edit takes to play, and the pause between edits.
pub const BEAT: Duration = Duration::from_millis(260);
pub const GAP: Duration = Duration::from_millis(60);

/// One edit, and when it starts playing.
#[derive(Debug, Clone)]
pub struct Beat {
    /// The index of the edit in the plan.
    pub index: usize,
    /// The beat's own name, for the status line ("Fade in", "Add a title").
    pub label: &'static str,
    /// How far into the show this beat begins.
    pub at: Duration,
    /// How long it runs.
    pub length: Duration,
}

/// A plan being played onto the project.
#[derive(Debug, Clone)]
pub struct Show {
    beats: Vec<Beat>,
    /// When the show started; `None` until the first frame.
    started: Option<Instant>,
    /// How many beats have been applied.
    applied: usize,
    /// What the reader understood and ignored, for the status line.
    pub understood: Vec<String>,
    pub ignored: Vec<String>,
    /// The edits themselves, so the caller can apply the one a beat names.
    pub edits: Vec<Edit>,
}

impl Show {
    /// Lays out `plan` as beats. A plan with no edits is finished before it starts.
    pub fn new(plan: &Plan) -> Show {
        let mut beats = Vec::with_capacity(plan.edits.len());
        let mut at = Duration::ZERO;
        for (index, edit) in plan.edits.iter().enumerate() {
            beats.push(Beat {
                index,
                label: edit.label(),
                at,
                length: BEAT,
            });
            at += BEAT + GAP;
        }
        Show {
            beats,
            started: None,
            applied: 0,
            understood: plan.understood.clone(),
            ignored: plan.ignored.clone(),
            edits: plan.edits.clone(),
        }
    }

    pub fn beats(&self) -> &[Beat] {
        &self.beats
    }

    /// How many beats there are.
    pub fn len(&self) -> usize {
        self.beats.len()
    }

    pub fn is_empty(&self) -> bool {
        self.beats.is_empty()
    }

    /// Whether there is anything left to play.
    pub fn is_running(&self) -> bool {
        self.applied < self.beats.len()
    }

    /// How far through the show, 0…1.
    pub fn progress(&self, now: Instant) -> f32 {
        if self.beats.is_empty() {
            return 1.0;
        }
        let Some(started) = self.started else {
            return 0.0;
        };
        let total = self.total();
        if total.is_zero() {
            return 1.0;
        }
        (now.duration_since(started).as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// How long the whole show takes.
    pub fn total(&self) -> Duration {
        self.beats
            .last()
            .map(|beat| beat.at + beat.length)
            .unwrap_or(Duration::ZERO)
    }

    /// The beat playing right now, if any.
    pub fn current(&self, now: Instant) -> Option<&Beat> {
        let started = self.started?;
        let elapsed = now.duration_since(started);
        self.beats
            .iter()
            .find(|beat| elapsed >= beat.at && elapsed < beat.at + beat.length + GAP)
    }

    /// Which edits are due, starting the clock on the first call.
    ///
    /// The caller applies each returned index to the project — one undoable step each — so a show
    /// that is interrupted half way leaves exactly the edits that had played.
    pub fn tick(&mut self, now: Instant) -> Vec<usize> {
        let started = *self.started.get_or_insert(now);
        let elapsed = now.duration_since(started);
        let mut due = Vec::new();
        while self.applied < self.beats.len() && elapsed >= self.beats[self.applied].at {
            due.push(self.beats[self.applied].index);
            self.applied += 1;
        }
        due
    }

    /// Applies whatever is left at once, for a caller that will not wait: `--print` in a script, or
    /// a test that wants the end state.
    pub fn finish(&mut self) -> Vec<usize> {
        let mut rest = Vec::new();
        while self.applied < self.beats.len() {
            rest.push(self.beats[self.applied].index);
            self.applied += 1;
        }
        rest
    }

    /// What the status line says: the beat playing, or that the show is done.
    pub fn status(&self, now: Instant) -> String {
        if !self.is_running() {
            return "Done".to_owned();
        }
        match self.current(now) {
            Some(beat) => beat.label.to_owned(),
            None => "Editing".to_owned(),
        }
    }
}

/// The edits in `plan`, for a caller that wants them without the timing.
pub fn edits(plan: &Plan) -> Vec<&Edit> {
    plan.edits.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::id::Uuid;

    fn plan_of(n: usize) -> Plan {
        let clip = Uuid::new();
        Plan {
            edits: (0..n)
                .map(|index| Edit::FadeIn {
                    clip,
                    seconds: index as f64 * 0.1,
                })
                .collect(),
            understood: vec!["a fade".into()],
            ignored: Vec::new(),
        }
    }

    #[test]
    fn beats_are_laid_out_in_order() {
        let show = Show::new(&plan_of(3));
        assert_eq!(show.len(), 3);
        assert_eq!(show.beats()[0].at, Duration::ZERO);
        assert_eq!(show.beats()[1].at, BEAT + GAP);
        assert_eq!(show.total(), BEAT * 3 + GAP * 2);
    }

    #[test]
    fn the_first_tick_applies_the_first_beat_at_once() {
        // The first beat is due at zero, so the picture starts changing on the very frame the show
        // begins rather than after one beat of nothing.
        let mut show = Show::new(&plan_of(2));
        let now = Instant::now();
        assert_eq!(show.tick(now), vec![0]);
        assert!(show.is_running());
    }

    #[test]
    fn beats_become_due_as_time_passes() {
        let mut show = Show::new(&plan_of(3));
        let start = Instant::now();
        // The first beat is due at zero.
        assert_eq!(show.tick(start), vec![0]);
        let due = show.tick(start + BEAT + GAP + Duration::from_millis(1));
        assert_eq!(due, vec![1]);
        let due = show.tick(start + (BEAT + GAP) * 3);
        assert_eq!(due, vec![2]);
        assert!(!show.is_running());
        assert_eq!(show.status(start + (BEAT + GAP) * 3), "Done");
    }

    #[test]
    fn a_slow_frame_applies_everything_it_missed() {
        let mut show = Show::new(&plan_of(4));
        let start = Instant::now();
        // The clock starts on the first call, so the second one is the slow frame.
        assert_eq!(show.tick(start), vec![0]);
        let due = show.tick(start + Duration::from_secs(5));
        assert_eq!(due, vec![1, 2, 3]);
    }

    #[test]
    fn finishing_takes_the_rest() {
        let mut show = Show::new(&plan_of(3));
        let start = Instant::now();
        show.tick(start);
        assert_eq!(show.finish(), vec![1, 2]);
        assert!(!show.is_running());
    }

    #[test]
    fn an_empty_plan_is_done_at_once() {
        let mut show = Show::new(&plan_of(0));
        assert!(show.is_empty());
        assert!(!show.is_running());
        assert!(show.tick(Instant::now()).is_empty());
        assert_eq!(show.progress(Instant::now()), 1.0);
    }

    #[test]
    fn progress_runs_from_zero_to_one() {
        let mut show = Show::new(&plan_of(2));
        let start = Instant::now();
        show.tick(start);
        let middle = show.progress(start + show.total() / 2);
        assert!(middle > 0.3 && middle < 0.7, "{middle}");
        assert_eq!(show.progress(start + show.total() * 2), 1.0);
    }
}
