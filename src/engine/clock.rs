//! The playhead: where it is, whether it is moving, and where it stops.
//!
//! Editroom drives playback from a display-link clock and asks the viewer for the frame at the
//! current time (`Engine/PlaybackEngine.swift`). This is that clock without the video: the time
//! only moves when [`Clock::tick`] is called with how long the last frame took, so a test can play
//! a whole edit in a microsecond and the window can ask for a repaint whenever it likes.

use crate::model::{Project, Seconds};

/// How the playhead moves.
#[derive(Debug, Clone)]
pub struct Clock {
    /// Where the playhead is, in timeline seconds.
    time: Seconds,
    playing: bool,
    /// Playback shuttle rate: 1.0 normal, 2.0/4.0 fast-forward, -1.0/-2.0/-4.0 reverse (`J`/`K`/`L`).
    rate: f64,
    /// Play from the in point to the out point and no further, or from end back to start.
    pub looped: bool,
    /// Where playback began, for looping back to.
    start_of_pass: Seconds,
    /// Frames per second of the sequence, for stepping and for rounding the time.
    fps: f64,
}

impl Clock {
    pub fn new(fps: f64) -> Clock {
        Clock {
            time: 0.0,
            playing: false,
            rate: 1.0,
            looped: false,
            start_of_pass: 0.0,
            fps: if fps > 0.0 { fps } else { 30.0 },
        }
    }

    pub fn time(&self) -> Seconds {
        self.time
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// J key: reverse shuttle (-1x -> -2x -> -4x).
    pub fn shuttle_reverse(&mut self) {
        self.rate = if self.playing && self.rate < 0.0 {
            (self.rate * 2.0).max(-4.0)
        } else {
            -1.0
        };
        self.playing = true;
        self.start_of_pass = self.time;
    }

    /// L key: forward shuttle (+1x -> +2x -> +4x).
    pub fn shuttle_forward(&mut self) {
        self.rate = if self.playing && self.rate > 0.0 {
            (self.rate * 2.0).min(4.0)
        } else {
            1.0
        };
        self.playing = true;
        self.start_of_pass = self.time;
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }

    pub fn set_fps(&mut self, fps: f64) {
        if fps > 0.0 {
            self.fps = fps;
        }
    }

    /// Moves the playhead, snapping it to the nearest frame as the timeline does.
    pub fn seek(&mut self, time: Seconds) {
        self.time = (time * self.fps).round() / self.fps;
        self.start_of_pass = self.time;
    }

    /// Starts playing from where the playhead is.
    pub fn play(&mut self) {
        self.rate = 1.0;
        self.playing = true;
        self.start_of_pass = self.time;
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.rate = 1.0;
    }

    pub fn toggle(&mut self) {
        if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    /// One step of `frames`, forwards or backwards.
    pub fn step(&mut self, frames: i32) {
        self.playing = false;
        self.seek(self.time + f64::from(frames) / self.fps);
    }

    /// Advances the playhead by `elapsed` seconds. Returns whether the quantized frame changed,
    /// so the caller knows whether to ask for another frame.
    ///
    /// Keeps sub-frame progress continuously so small ticks (e.g. 60 Hz display ticks on a
    /// 24/25/30 fps timeline) accumulate smoothly instead of flooring back to the same frame.
    ///
    /// `range` is where playback may run: the in and out points, or the whole edit.
    pub fn tick(&mut self, elapsed: Seconds, range: (Seconds, Seconds)) -> bool {
        if !self.playing {
            return false;
        }
        let (from, to) = range;
        if to <= from {
            self.playing = false;
            return false;
        }
        let prev_frame = (self.time * self.fps + 1e-9).floor() as i64;
        let step = elapsed.max(0.0) * self.rate;
        let next = self.time + step;
        if step >= 0.0 {
            if next < to {
                self.time = next;
                let next_frame = (self.time * self.fps + 1e-9).floor() as i64;
                return next_frame != prev_frame;
            }
            if self.looped {
                // Back to the start of the pass, keeping the overshoot so a loop does not drift.
                let span = (to - from).max(1e-6);
                let overshoot = (next - to) % span;
                self.time = from + overshoot;
                self.start_of_pass = from;
                true
            } else {
                self.time = to;
                self.playing = false;
                self.rate = 1.0;
                true
            }
        } else if next > from {
            self.time = next;
            let next_frame = (self.time * self.fps + 1e-9).floor() as i64;
            next_frame != prev_frame
        } else if self.looped {
            let span = (to - from).max(1e-6);
            let overshoot = (from - next) % span;
            self.time = to - overshoot;
            self.start_of_pass = to;
            true
        } else {
            self.time = from;
            self.playing = false;
            self.rate = 1.0;
            true
        }
    }

    /// Plays the range the project exports: the in and out points when both are set, else the whole
    /// edit. (`Project.swift:614`.)
    pub fn range(project: &Project) -> (Seconds, Seconds) {
        project.play_range()
    }

    /// The timecode shown beside the viewer: `HH:MM:SS:FF`.
    pub fn timecode(&self, time: Seconds) -> String {
        timecode(time, self.fps)
    }
}

impl Default for Clock {
    fn default() -> Self {
        Clock::new(30.0)
    }
}

/// Formats `time` as `HH:MM:SS:FF` at `fps`. (`Project.swift:1224`, `Timecode`.)
pub fn timecode(time: Seconds, fps: f64) -> String {
    let fps = if fps > 0.0 { fps } else { 30.0 };
    let total = time.max(0.0);
    let frames = (total * fps).round() as i64;
    let per_second = fps.round() as i64;
    let per_second = if per_second > 0 { per_second } else { 30 };
    let seconds = frames / per_second;
    let frame = frames % per_second;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60,
        frame
    )
}

/// Formats `time` as `M:SS` or `H:MM:SS`, which is the other style the inspector offers.
/// (`Project.swift:1240`.)
pub fn simple_time(time: Seconds) -> String {
    let total = time.max(0.0).round() as i64;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Parses a user-entered timecode (`HH:MM:SS:FF`, `MM:SS:FF`, `MM:SS`, or decimal seconds) into
/// seconds at `fps`. (`Project.swift:1255`, `Timecode.parse`.)
pub fn parse_timecode(input: &str, fps: f64) -> Option<Seconds> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let fps = if fps > 0.0 { fps } else { 30.0 };
    if !trimmed.contains(':') && !trimmed.contains(';') {
        let secs = trimmed.trim_end_matches('s').parse::<f64>().ok()?;
        return (secs.is_finite() && secs >= 0.0).then_some(secs);
    }
    let parts: Vec<&str> = trimmed.split([':', ';']).collect();
    match parts.len() {
        2 => {
            let m: f64 = parts[0].trim().parse().ok()?;
            let s: f64 = parts[1].trim().parse().ok()?;
            if m < 0.0 || s < 0.0 {
                return None;
            }
            Some(m * 60.0 + s)
        }
        3 => {
            let a: f64 = parts[0].trim().parse().ok()?;
            let b: f64 = parts[1].trim().parse().ok()?;
            let c: f64 = parts[2].trim().parse().ok()?;
            if a < 0.0 || b < 0.0 || c < 0.0 {
                return None;
            }
            // Treat `MM:SS:FF` when the last part is integer frames < fps, else `HH:MM:SS`.
            if !parts[2].contains('.') && c < fps.ceil() {
                Some(a * 60.0 + b + c / fps)
            } else {
                Some(a * 3600.0 + b * 60.0 + c)
            }
        }
        4 => {
            let h: f64 = parts[0].trim().parse().ok()?;
            let m: f64 = parts[1].trim().parse().ok()?;
            let s: f64 = parts[2].trim().parse().ok()?;
            let f: f64 = parts[3].trim().parse().ok()?;
            if h < 0.0 || m < 0.0 || s < 0.0 || f < 0.0 {
                return None;
            }
            Some(h * 3600.0 + m * 60.0 + s + f / fps)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_stops_at_the_end() {
        let mut clock = Clock::new(30.0);
        clock.play();
        for _ in 0..100 {
            clock.tick(0.1, (0.0, 2.0));
        }
        assert_eq!(clock.time(), 2.0);
        assert!(!clock.is_playing());
    }

    #[test]
    fn a_loop_wraps_round() {
        let mut clock = Clock::new(30.0);
        clock.looped = true;
        clock.play();
        let mut changes = 0;
        for _ in 0..30 {
            if clock.tick(0.1, (0.0, 1.0)) {
                changes += 1;
            }
        }
        assert!(changes > 0);
        assert!(clock.time() < 1.0);
        assert!(clock.is_playing());
    }

    #[test]
    fn stepping_is_one_frame_and_pauses() {
        let mut clock = Clock::new(25.0);
        clock.play();
        clock.step(1);
        assert!(!clock.is_playing());
        assert_eq!(clock.time(), 1.0 / 25.0);
        clock.step(-1);
        assert_eq!(clock.time(), 0.0);
    }

    #[test]
    fn timecodes_and_simple_times() {
        assert_eq!(timecode(0.0, 30.0), "00:00:00:00");
        assert_eq!(timecode(84.5, 30.0), "00:01:24:15");
        assert_eq!(timecode(3661.0, 30.0), "01:01:01:00");
        assert_eq!(simple_time(84.5), "1:25");
        assert_eq!(simple_time(3661.0), "1:01:01");
    }

    #[test]
    fn small_60hz_ticks_advance_all_frame_rates() {
        for fps in [24.0, 25.0, 30.0, 60.0] {
            let mut clock = Clock::new(fps);
            clock.play();
            let mut frame_changes = 0;
            for _ in 0..60 {
                if clock.tick(1.0 / 60.0, (0.0, 10.0)) {
                    frame_changes += 1;
                }
            }
            assert!(
                (clock.time() - 1.0).abs() < 1e-6,
                "{fps} fps drifted to {}",
                clock.time()
            );
            assert!(
                frame_changes >= (fps as i32 - 1),
                "{fps} fps only saw {frame_changes} frame changes"
            );
        }
    }

    #[test]
    fn loop_with_nonzero_in_point_stays_in_range() {
        let mut clock = Clock::new(30.0);
        clock.looped = true;
        clock.seek(2.5);
        clock.play();
        clock.tick(0.7, (2.0, 3.0));
        assert!(
            clock.time() >= 2.0 && clock.time() < 3.0,
            "loop landed outside [2, 3): {}",
            clock.time()
        );
    }
}
