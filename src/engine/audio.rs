//! Timeline audio playback on Windows via `ffplay` + `ffmpeg` live multi-track mixing.
//!
//! Keeps zero `unsafe` code and zero extra native dependencies:
//! - Single audible clip at playhead: launches `ffplay` directly with `-af volume/atempo`.
//! - Multiple overlapping audible clips (e.g. V1 dialogue + A2 music): spawns `ffmpeg` with
//!   `amix` outputting stereo `f32le` PCM piped straight into `ffplay -i pipe:0`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use crate::model::{Clip, ClipKind, Project, Seconds, Uuid};

fn tool(name: &str) -> PathBuf {
    let bin = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
        let candidate = Path::new(&dir).join(&bin);
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(bin)
}

/// Locates `ffplay`: inside `EDITROOM_FFMPEG_DIR` when set, else on `PATH`.
pub fn ffplay() -> PathBuf {
    tool("ffplay")
}

fn ffmpeg() -> PathBuf {
    tool("ffmpeg")
}

/// Fingerprint of the currently playing set of clips + gains + speeds + effects.
type MixSignature = Vec<(Uuid, i32, i32, bool, i32)>;

/// Active audio stream(s) being played.
struct ActiveAudio {
    sig: MixSignature,
    started_at: Instant,
    timeline_origin: Seconds,
    mixer: Option<Child>,
    player: Child,
}

/// Plays single- or multi-track timeline audio and stops cleanly on pause, seek, or drop.
pub struct AudioPlayer {
    active: Option<ActiveAudio>,
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioPlayer {
    pub fn new() -> Self {
        Self { active: None }
    }

    /// Stops any currently playing audio immediately.
    pub fn stop(&mut self) {
        if let Some(mut active) = self.active.take() {
            let _ = active.player.kill();
            let _ = active.player.wait();
            if let Some(mut mixer) = active.mixer {
                let _ = mixer.kill();
                let _ = mixer.wait();
            }
        }
    }

    /// Synchronizes audio playback with the editor's current playhead and playing state.
    pub fn sync(&mut self, project: &Project, time: Seconds, playing: bool) {
        if !playing {
            self.stop();
            return;
        }

        let audible = audible_clips_at(project, time);
        if audible.is_empty() {
            self.stop();
            return;
        }

        let sig: MixSignature = audible
            .iter()
            .map(|(clip, _, gain)| {
                let iso = clip
                    .voice_isolation
                    .as_ref()
                    .filter(|v| v.on)
                    .map(|v| v.amount.round() as i32)
                    .unwrap_or(0);
                (
                    clip.id,
                    (*gain * 10.0).round() as i32,
                    (clip.speed * 100.0).round() as i32,
                    clip.reversed.unwrap_or(false),
                    iso,
                )
            })
            .collect();

        if let Some(active) = self.active.as_mut() {
            let exited = matches!(active.player.try_wait(), Ok(Some(_)));
            let expected_time =
                active.timeline_origin + active.started_at.elapsed().as_secs_f64();
            let drift = (time - expected_time).abs();
            if !exited && active.sig == sig && drift < 0.35 {
                return;
            }
        }

        self.stop();

        if audible.len() == 1 {
            let (clip, ref path, total_gain_db) = audible[0];
            if !path.exists() {
                return;
            }
            let source_offset =
                clip.source_start + (time - clip.start).max(0.0) * clip.speed.max(0.05);
            let remaining_timeline = (clip.end() - time).max(0.0);
            if remaining_timeline <= 0.02 {
                return;
            }
            let remaining_source = remaining_timeline * clip.speed.max(0.05);

            let mut cmd = Command::new(ffplay());
            cmd.args([
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "quiet",
                "-vn",
                "-ss",
                &format!("{source_offset:.4}"),
                "-t",
                &format!("{remaining_source:.4}"),
            ]);
            if let Some(af) = clip_audio_filter(clip, total_gain_db) {
                cmd.args(["-af", &af]);
            }
            cmd.arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());

            if let Ok(player) = cmd.spawn() {
                self.active = Some(ActiveAudio {
                    sig,
                    started_at: Instant::now(),
                    timeline_origin: time,
                    mixer: None,
                    player,
                });
            }
            return;
        }

        // Multi-track live mix via ffmpeg -> pipe -> ffplay.
        let mut ff = Command::new(ffmpeg());
        ff.args(["-nostdin", "-v", "error"]);
        let mut filter_parts = Vec::new();
        let mut mix_inputs = Vec::new();
        let mut valid = 0usize;

        for (clip, path, total_gain_db) in &audible {
            if !path.exists() {
                continue;
            }
            let source_offset =
                clip.source_start + (time - clip.start).max(0.0) * clip.speed.max(0.05);
            let remaining_timeline = (clip.end() - time).max(0.0);
            if remaining_timeline <= 0.02 {
                continue;
            }
            let remaining_source = remaining_timeline * clip.speed.max(0.05);
            ff.args([
                "-ss",
                &format!("{source_offset:.4}"),
                "-t",
                &format!("{remaining_source:.4}"),
                "-i",
                &path.to_string_lossy(),
            ]);
            let chain = match clip_audio_filter(clip, *total_gain_db) {
                Some(af) => format!("[{valid}:a]{af}[a{valid}]"),
                None => format!("[{valid}:a]anull[a{valid}]"),
            };
            filter_parts.push(chain);
            mix_inputs.push(format!("[a{valid}]"));
            valid += 1;
        }

        if valid == 0 {
            return;
        }
        let filter_complex = format!(
            "{};{}amix=inputs={valid}:duration=longest:normalize=0[out]",
            filter_parts.join(";"),
            mix_inputs.join("")
        );
        ff.args([
            "-filter_complex",
            &filter_complex,
            "-map",
            "[out]",
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        if let Ok(mut mixer) = ff.spawn() {
            if let Some(pcm_out) = mixer.stdout.take() {
                let player = Command::new(ffplay())
                    .args([
                        "-nodisp",
                        "-autoexit",
                        "-loglevel",
                        "quiet",
                        "-f",
                        "f32le",
                        "-ar",
                        "48000",
                        "-ac",
                        "2",
                        "-i",
                        "pipe:0",
                    ])
                    .stdin(Stdio::from(pcm_out))
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                if let Ok(player) = player {
                    self.active = Some(ActiveAudio {
                        sig,
                        started_at: Instant::now(),
                        timeline_origin: time,
                        mixer: Some(mixer),
                        player,
                    });
                } else {
                    let _ = mixer.kill();
                    let _ = mixer.wait();
                }
            }
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Returns all audible clips overlapping `time`, respecting track mute/solo and clip/track gain.
pub fn audible_clips_at(project: &Project, time: Seconds) -> Vec<(&Clip, PathBuf, f64)> {
    let any_solo = project.any_solo();
    let mut out = Vec::new();
    for clip in &project.clips {
        if time < clip.start || time >= clip.end() {
            continue;
        }
        if !matches!(clip.kind, ClipKind::Audio | ClipKind::Video) {
            continue;
        }
        let Some(track) = project.track(clip.track_id) else {
            continue;
        };
        if !track.is_audible(any_solo) {
            continue;
        }
        let total_gain = clip.gain_db + track.gain_db;
        if total_gain <= -59.5 {
            continue;
        }
        let Some(asset) = clip.asset_id.and_then(|id| project.asset(id)) else {
            continue;
        };
        if !asset.has_audio {
            continue;
        }
        out.push((clip, PathBuf::from(asset.url()), total_gain));
    }
    out
}

/// Convenience helper returning the first audible clip at `time`, if any.
pub fn audible_clip_at(project: &Project, time: Seconds) -> Option<(&Clip, PathBuf, f64)> {
    audible_clips_at(project, time).into_iter().next()
}

/// Builds a full clip audio filter chain including gain, speed, reverse, and voice isolation.
pub fn clip_audio_filter(clip: &Clip, gain_db: f64) -> Option<String> {
    let mut parts = Vec::new();
    if clip.reversed.unwrap_or(false) {
        parts.push("areverse".to_owned());
    }
    if let Some(iso) = clip.voice_isolation.as_ref()
        && iso.on
        && iso.amount > 1.0
    {
        let nr = (iso.amount * 0.28).clamp(3.0, 28.0);
        parts.push(format!("afftdn=nr={nr:.1}:nf=-40"));
    }
    if let Some(base) = audio_filter_chain(gain_db, clip.speed) {
        parts.push(base);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

/// Builds an FFmpeg/ffplay `-af` filter string for clip gain and playback speed.
pub fn audio_filter_chain(gain_db: f64, speed: f64) -> Option<String> {
    let mut parts = Vec::new();
    if (gain_db).abs() > 0.05 {
        parts.push(format!("volume={gain_db:.2}dB"));
    }
    if (speed - 1.0).abs() > 0.01 && speed > 0.05 {
        let mut s = speed;
        while s > 2.0 {
            parts.push("atempo=2.0".to_owned());
            s /= 2.0;
        }
        while s < 0.5 {
            parts.push("atempo=0.5".to_owned());
            s /= 0.5;
        }
        parts.push(format!("atempo={s:.4}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_filter_chain_handles_gain_and_extreme_speeds() {
        assert_eq!(audio_filter_chain(0.0, 1.0), None);
        assert_eq!(
            audio_filter_chain(-6.0, 1.0).as_deref(),
            Some("volume=-6.00dB")
        );
        let fast = audio_filter_chain(3.0, 4.0).expect("filter");
        assert!(fast.contains("volume=3.00dB"));
        assert!(fast.contains("atempo=2.0"));
        let slow = audio_filter_chain(0.0, 0.25).expect("filter");
        assert!(slow.contains("atempo=0.5"));
    }
}
