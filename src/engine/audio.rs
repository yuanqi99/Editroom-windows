//! Persistent real-time multi-track PCM audio mixer on Windows (zero `unsafe`, zero extra crates).
//!
//! Replaces kill/respawn `ffplay` with a continuous 48 kHz stereo `f32le` software mixer thread
//! feeding a single persistent `ffplay -f f32le -ar 48000 -ac 2 -i pipe:0` output sink:
//! - Changing Mute, Solo, Track Gain, Clip Gain, Fades, or crossing clip boundaries updates the
//!   live `MixSnapshot` lock-free of process restarts (zero dropouts/clicks, `EN-004`).
//! - Evaluates 4 fade curves (`FadeCurve::apply`), track auto-ducking (`duck_under`/`duck_db`),
//!   speed, and reverse playback per sample (`EN-012`).
//! - Tracks exact mixed sample count (`clock_time()`) and real live stereo peak levels (`live_peak()`)
//!   for tight A/V sync (`EN-001` / `EN-002` / `EN-036`).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::model::{Clip, ClipKind, FadeCurve, Project, Seconds, Uuid};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const CHUNK_FRAMES: usize = 480; // 10 ms low-latency chunks at 48 kHz
const WINDOW_SECS: f64 = 45.0; // Sliding decode window for very long files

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

/// Decoded stereo 48 kHz PCM window covering `[start_sec, start_sec + frames/48000)`.
struct PcmWindow {
    start_sec: f64,
    /// Interleaved L/R samples (`len == frames * 2`).
    samples: Vec<f32>,
}

impl PcmWindow {
    fn duration(&self) -> f64 {
        (self.samples.len() / CHANNELS) as f64 / f64::from(SAMPLE_RATE)
    }

    fn covers(&self, src_t: f64) -> bool {
        src_t >= self.start_sec - 0.05 && src_t < self.start_sec + self.duration() - 0.05
    }

    /// Samples interpolated `(left, right)` at `src_t` seconds into the source file.
    #[inline]
    fn sample_at(&self, src_t: f64) -> (f32, f32) {
        let local = src_t - self.start_sec;
        if local < 0.0 {
            return (0.0, 0.0);
        }
        let pos = local * f64::from(SAMPLE_RATE);
        let idx = pos as usize;
        let frames = self.samples.len() / CHANNELS;
        if idx >= frames {
            return (0.0, 0.0);
        }
        let frac = (pos - idx as f64) as f32;
        let i0 = idx * 2;
        let i1 = ((idx + 1).min(frames - 1)) * 2;
        let l = self.samples[i0] * (1.0 - frac) + self.samples[i1] * frac;
        let r = self.samples[i0 + 1] * (1.0 - frac) + self.samples[i1 + 1] * frac;
        (l, r)
    }
}

/// Lightweight per-clip mixing description pushed from the UI thread every frame.
#[derive(Clone)]
struct MixClip {
    path: PathBuf,
    start: f64,
    duration: f64,
    source_start: f64,
    asset_duration: f64,
    speed: f64,
    ramp: Option<crate::model::SpeedRamp>,
    reversed: bool,
    gain_linear: f32,
    fade_in: f64,
    fade_out: f64,
    in_curve: FadeCurve,
    out_curve: FadeCurve,
    /// Intervals `(start_s, end_s, linear_mult)` on the timeline where this clip ducks under speech.
    duck_intervals: Vec<(f64, f64, f32)>,
    /// Voice isolation denoise strength (0 = off, 1..=100 = active `afftdn`).
    voice_iso_pct: u8,
}

impl MixClip {
    #[inline]
    fn fade_gain(&self, t: f64) -> f32 {
        let mut g = 1.0_f64;
        if self.fade_in > 1e-4 {
            g = g.min(self.in_curve.apply(((t - self.start) / self.fade_in).clamp(0.0, 1.0)));
        }
        if self.fade_out > 1e-4 {
            g = g.min(
                self.out_curve
                    .apply(((self.start + self.duration - t) / self.fade_out).clamp(0.0, 1.0)),
            );
        }
        g.clamp(0.0, 1.0) as f32
    }

    #[inline]
    fn duck_gain(&self, t: f64) -> f32 {
        // Smooth 0.15s attack / 0.50s release envelope matching Editroom `Loudness.swift:31-78`.
        const ATTACK: f64 = 0.15;
        const RELEASE: f64 = 0.50;
        let mut mult = 1.0_f32;
        for &(a, b, m) in &self.duck_intervals {
            if t >= a - ATTACK && t <= b + RELEASE {
                let k = if t < a {
                    ((t - (a - ATTACK)) / ATTACK).clamp(0.0, 1.0)
                } else if t > b {
                    1.0 - ((t - b) / RELEASE).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let smooth = (k * k * (3.0 - 2.0 * k)) as f32;
                let env = 1.0 - (1.0 - m) * smooth;
                mult = mult.min(env);
            }
        }
        mult
    }

    #[inline]
    fn source_time(&self, t: f64) -> f64 {
        let local = (t - self.start).max(0.0);
        let pos = if let Some(ramp) = self.ramp {
            crate::mcp::retime::ramp_source(&ramp, self.source_start, local, self.speed)
        } else {
            self.source_start + local * self.speed
        };
        if self.reversed && self.asset_duration > 0.0 {
            (self.asset_duration - pos).max(0.0)
        } else {
            pos.max(0.0)
        }
    }
}

struct MixSnapshot {
    clips: Vec<MixClip>,
    rate: f64,
}

type PcmCache = Arc<Mutex<HashMap<(PathBuf, u8), Arc<PcmWindow>>>>;
type PendingSet = Arc<Mutex<HashSet<(PathBuf, u8)>>>;

/// Decodes a window of `[start_sec, start_sec + window_len)` into 48 kHz stereo `f32` PCM,
/// applying live `afftdn` voice isolation when `voice_iso_pct > 0`.
fn decode_pcm_window(
    path: &Path,
    start_sec: f64,
    window_len: f64,
    voice_iso_pct: u8,
) -> Option<PcmWindow> {
    if !path.exists() {
        return None;
    }
    let mut cmd = Command::new(ffmpeg());
    cmd.args(["-nostdin", "-v", "error"]);
    if start_sec > 0.01 {
        cmd.args(["-ss", &format!("{start_sec:.3}")]);
    }
    cmd.arg("-i").arg(path);
    if voice_iso_pct > 0 {
        let nr = (6.0 + (voice_iso_pct as f64 / 100.0) * 18.0).clamp(6.0, 24.0);
        cmd.args(["-af", &format!("afftdn=nr={nr:.1}:nf=-25")]);
    }
    cmd.args([
        "-t",
        &format!("{window_len:.3}"),
        "-vn",
        "-f",
        "f32le",
        "-ar",
        &SAMPLE_RATE.to_string(),
        "-ac",
        "2",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if output.stdout.len() < 8 {
        return None;
    }
    let sample_count = output.stdout.len() / 4;
    let mut samples = Vec::with_capacity(sample_count);
    for chunk in output.stdout.chunks_exact(4) {
        samples.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(PcmWindow { start_sec, samples })
}

struct ActiveStream {
    stop: Arc<AtomicBool>,
    /// Shared live clip list & shuttle rate updated smoothly without restarting `ffplay`.
    snapshot: Arc<Mutex<MixSnapshot>>,
    /// Current playhead time encoded as `f64::to_bits()` written by the mixer thread.
    clock_bits: Arc<AtomicU64>,
    /// Packed live stereo peak `(left_u16 | right_u16 << 16)` in 0..=65535.
    peak_packed: Arc<AtomicU64>,
    /// Requested seek target (`f64::to_bits()`, or `u64::MAX` for none).
    seek_bits: Arc<AtomicU64>,
    player: Arc<Mutex<Option<Child>>>,
}

/// Real-time multi-track timeline audio mixer.
pub struct AudioPlayer {
    cache: PcmCache,
    pending: PendingSet,
    stream: Option<ActiveStream>,
    last_scrub: Option<(Instant, f64)>,
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioPlayer {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(Mutex::new(HashMap::new())),
            pending: Arc::new(Mutex::new(HashSet::new())),
            stream: None,
            last_scrub: None,
        }
    }

    /// Plays a short 80 ms zero-click stereo PCM audio scrub burst at `time` when the user
    /// drags the playhead or steps a frame while paused (`AudioScrubber.swift:9-169`).
    pub fn scrub_burst(&mut self, project: &Project, time: Seconds) {
        if self.stream.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some((prev_at, prev_t)) = self.last_scrub {
            if now.duration_since(prev_at) < Duration::from_millis(75)
                || (time - prev_t).abs() < 0.015
            {
                return;
            }
        }
        let clips = build_mix_clips(project);
        let active: Vec<MixClip> = clips
            .into_iter()
            .filter(|c| time >= c.start && time < c.start + c.duration)
            .collect();
        if active.is_empty() {
            return;
        }
        for clip in &active {
            let src_t = clip.source_time(time);
            self.ensure_window(&clip.path, clip.voice_iso_pct, src_t, clip.asset_duration);
        }
        let windows: Vec<(MixClip, Arc<PcmWindow>)> = {
            let Ok(guard) = self.cache.lock() else {
                return;
            };
            active
                .into_iter()
                .filter_map(|c| {
                    let win = guard.get(&(c.path.clone(), c.voice_iso_pct))?.clone();
                    Some((c, win))
                })
                .collect()
        };
        if windows.is_empty() {
            return;
        }
        self.last_scrub = Some((now, time));
        // 80 ms burst = 3840 stereo frames at 48 kHz with 3 ms fade-in & 5 ms fade-out ramps.
        const BURST_FRAMES: usize = 3840;
        const FADE_IN_F: f32 = 144.0;
        const FADE_OUT_F: f32 = 240.0;
        let mut bytes = Vec::with_capacity(BURST_FRAMES * CHANNELS * 4);
        let mut peak = 0.0_f32;
        for f in 0..BURST_FRAMES {
            let t = time + f as f64 / f64::from(SAMPLE_RATE);
            let mut sum_l = 0.0_f32;
            let mut sum_r = 0.0_f32;
            for (clip, win) in &windows {
                if t < clip.start || t >= clip.start + clip.duration {
                    continue;
                }
                let src_t = clip.source_time(t);
                let (sl, sr) = win.sample_at(src_t);
                let env = clip.gain_linear * clip.fade_gain(t) * clip.duck_gain(t);
                sum_l += sl * env;
                sum_r += sr * env;
            }
            let ramp_in = ((f as f32) / FADE_IN_F).clamp(0.0, 1.0);
            let ramp_out = (((BURST_FRAMES - 1 - f) as f32) / FADE_OUT_F).clamp(0.0, 1.0);
            let win_env = ramp_in.min(ramp_out);
            let out_l = (sum_l * win_env).tanh();
            let out_r = (sum_r * win_env).tanh();
            peak = peak.max(out_l.abs()).max(out_r.abs());
            bytes.extend_from_slice(&out_l.to_le_bytes());
            bytes.extend_from_slice(&out_r.to_le_bytes());
        }
        if peak < 0.002 {
            return;
        }
        std::thread::spawn(move || {
            let mut cmd = Command::new(ffplay());
            cmd.args([
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "quiet",
                "-f",
                "f32le",
                "-ar",
                &SAMPLE_RATE.to_string(),
                "-ac",
                "2",
                "-i",
                "pipe:0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            if let Ok(mut child) = cmd.spawn() {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(&bytes);
                }
                let _ = child.wait();
            }
        });
    }

    /// Stops playback immediately and shuts down the persistent `ffplay` sink.
    pub fn stop(&mut self) {
        if let Some(active) = self.stream.take() {
            active.stop.store(true, Ordering::Release);
            if let Ok(mut guard) = active.player.lock()
                && let Some(mut child) = guard.take()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// Sample-accurate audio clock position while playing, if active (`EN-001`).
    pub fn clock_time(&self) -> Option<f64> {
        let s = self.stream.as_ref()?;
        let bits = s.clock_bits.load(Ordering::Acquire);
        if bits == u64::MAX {
            None
        } else {
            Some(f64::from_bits(bits))
        }
    }

    /// Live mixed stereo peak `(L, R)` in `0.0..=1.0` directly from the audio mixer (`EN-036`).
    pub fn live_peak(&self) -> Option<(f32, f32)> {
        let s = self.stream.as_ref()?;
        let packed = s.peak_packed.load(Ordering::Acquire);
        let l = (packed & 0xFFFF) as f32 / 65535.0;
        let r = ((packed >> 16) & 0xFFFF) as f32 / 65535.0;
        Some((l, r))
    }

    /// Synchronizes the real-time multi-track mixer with the project, playhead, and shuttle rate.
    pub fn sync(&mut self, project: &Project, time: Seconds, playing: bool) {
        self.sync_with_rate(project, time, playing, 1.0);
    }

    /// Synchronizes the mixer with an explicit playback rate (supports J/K/L shuttle).
    pub fn sync_with_rate(&mut self, project: &Project, time: Seconds, playing: bool, rate: f64) {
        if !playing || rate.abs() < 1e-4 {
            self.stop();
            return;
        }
        let clips = build_mix_clips(project);
        // Trigger background PCM decoding for any clip near the playhead.
        for clip in &clips {
            if time + 8.0 >= clip.start && time - 2.0 <= clip.start + clip.duration {
                let src_t = clip.source_time(time.clamp(clip.start, clip.start + clip.duration));
                self.ensure_window(&clip.path, clip.voice_iso_pct, src_t, clip.asset_duration);
            }
        }

        if let Some(active) = &self.stream {
            if let Ok(mut snap) = active.snapshot.lock() {
                snap.clips = clips;
                snap.rate = rate;
            }
            // Only jump the mixer's sample cursor if the user explicitly scrubbed/seeked (>180ms jump).
            let mixer_t = f64::from_bits(active.clock_bits.load(Ordering::Acquire));
            if mixer_t.is_finite() && (time - mixer_t).abs() > 0.18 {
                active.seek_bits.store(time.to_bits(), Ordering::Release);
            }
            // If `ffplay` died unexpectedly, restart cleanly.
            let dead = active
                .player
                .lock()
                .ok()
                .and_then(|mut g| g.as_mut().map(|c| matches!(c.try_wait(), Ok(Some(_)))))
                .unwrap_or(true);
            if !dead {
                return;
            }
            self.stop();
        }

        // Spawn one persistent `ffplay` raw PCM output sink + Rust mixer thread.
        let mut cmd = Command::new(ffplay());
        cmd.args([
            "-nodisp",
            "-autoexit",
            "-loglevel",
            "quiet",
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-f",
            "f32le",
            "-ar",
            &SAMPLE_RATE.to_string(),
            "-ac",
            "2",
            "-i",
            "pipe:0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let Ok(mut child) = cmd.spawn() else {
            return;
        };
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            return;
        };

        let stop = Arc::new(AtomicBool::new(false));
        let snapshot = Arc::new(Mutex::new(MixSnapshot {
            clips: build_mix_clips(project),
            rate,
        }));
        let clock_bits = Arc::new(AtomicU64::new(time.to_bits()));
        let peak_packed = Arc::new(AtomicU64::new(0));
        let seek_bits = Arc::new(AtomicU64::new(u64::MAX));
        let player = Arc::new(Mutex::new(Some(child)));

        let t_stop = stop.clone();
        let t_snap = snapshot.clone();
        let t_cache = self.cache.clone();
        let t_clock = clock_bits.clone();
        let t_peak = peak_packed.clone();
        let t_seek = seek_bits.clone();

        std::thread::spawn(move || {
            let mut cursor_t = time;
            let mut mix_buf = vec![0.0_f32; CHUNK_FRAMES * CHANNELS];
            let mut byte_buf = vec![0_u8; CHUNK_FRAMES * CHANNELS * 4];
            let chunk_dur = Duration::from_secs_f64(CHUNK_FRAMES as f64 / f64::from(SAMPLE_RATE));
            let mut next_deadline = Instant::now();

            while !t_stop.load(Ordering::Acquire) {
                let pending_seek = t_seek.swap(u64::MAX, Ordering::AcqRel);
                if pending_seek != u64::MAX {
                    cursor_t = f64::from_bits(pending_seek).max(0.0);
                    next_deadline = Instant::now();
                }

                let (clips, cur_rate) = match t_snap.lock() {
                    Ok(g) => (g.clips.clone(), g.rate),
                    Err(_) => break,
                };
                mix_buf.fill(0.0);

                let dt_per_frame = cur_rate / f64::from(SAMPLE_RATE);
                let chunk_start = cursor_t;
                let chunk_end = (cursor_t + dt_per_frame * CHUNK_FRAMES as f64).max(chunk_start);
                let chunk_lo = chunk_start.min(chunk_end);
                let chunk_hi = chunk_start.max(chunk_end);

                // Grab references to cached PCM windows for clips active in this 20ms block.
                let active_windows: Vec<(MixClip, Arc<PcmWindow>)> = {
                    let guard = t_cache.lock().ok();
                    clips
                        .into_iter()
                        .filter(|c| chunk_hi >= c.start && chunk_lo <= c.start + c.duration)
                        .filter_map(|c| {
                            let win = guard.as_ref()?.get(&(c.path.clone(), c.voice_iso_pct))?.clone();
                            Some((c, win))
                        })
                        .collect()
                };

                let mut pk_l = 0.0_f32;
                let mut pk_r = 0.0_f32;
                for frame in 0..CHUNK_FRAMES {
                    let t = cursor_t + frame as f64 * dt_per_frame;
                    let mut sum_l = 0.0_f32;
                    let mut sum_r = 0.0_f32;
                    for (clip, win) in &active_windows {
                        if t < clip.start || t >= clip.start + clip.duration {
                            continue;
                        }
                        let src_t = clip.source_time(t);
                        let (sl, sr) = win.sample_at(src_t);
                        let env = clip.gain_linear * clip.fade_gain(t) * clip.duck_gain(t);
                        sum_l += sl * env;
                        sum_r += sr * env;
                    }
                    // Gentle soft limiter prevents harsh digital clipping on dense mixes.
                    let out_l = sum_l.tanh();
                    let out_r = sum_r.tanh();
                    pk_l = pk_l.max(out_l.abs());
                    pk_r = pk_r.max(out_r.abs());
                    mix_buf[frame * 2] = out_l;
                    mix_buf[frame * 2 + 1] = out_r;
                }

                for (i, &sample) in mix_buf.iter().enumerate() {
                    let bytes = sample.to_le_bytes();
                    byte_buf[i * 4..i * 4 + 4].copy_from_slice(&bytes);
                }
                if stdin.write_all(&byte_buf).is_err() {
                    break;
                }

                cursor_t = (cursor_t + CHUNK_FRAMES as f64 * dt_per_frame).max(0.0);
                t_clock.store(cursor_t.to_bits(), Ordering::Release);
                let pl = (pk_l.clamp(0.0, 1.0) * 65535.0) as u64;
                let pr = (pk_r.clamp(0.0, 1.0) * 65535.0) as u64;
                t_peak.store(pl | (pr << 16), Ordering::Release);

                next_deadline += chunk_dur;
                let now = Instant::now();
                if next_deadline > now {
                    std::thread::sleep(next_deadline - now);
                } else if now.duration_since(next_deadline) > Duration::from_millis(200) {
                    next_deadline = now;
                }
            }
        });

        self.stream = Some(ActiveStream {
            stop,
            snapshot,
            clock_bits,
            peak_packed,
            seek_bits,
            player,
        });
    }

    /// Ensures a decoded 48 kHz PCM window covering `src_t` is loaded in memory (async, non-blocking).
    fn ensure_window(&self, path: &Path, voice_iso_pct: u8, src_t: f64, asset_duration: f64) {
        if !path.exists() {
            return;
        }
        let key = (path.to_path_buf(), voice_iso_pct);
        let need_decode = self
            .cache
            .lock()
            .ok()
            .is_none_or(|c| c.get(&key).is_none_or(|w| !w.covers(src_t)));
        if !need_decode {
            return;
        }
        let inserted = self
            .pending
            .lock()
            .ok()
            .is_some_and(|mut p| p.insert(key.clone()));
        if !inserted {
            return;
        }
        let cache = self.cache.clone();
        let pending = self.pending.clone();
        // Decode full file if <= 5 minutes; otherwise decode a sliding 45s window starting slightly before `src_t`.
        let (win_start, win_len) = if asset_duration <= 300.0 && asset_duration > 0.0 {
            (0.0, asset_duration + 1.0)
        } else {
            ((src_t - 3.0).max(0.0), WINDOW_SECS)
        };
        std::thread::spawn(move || {
            if let Some(win) = decode_pcm_window(&key.0, win_start, win_len, key.1) {
                if let Ok(mut guard) = cache.lock() {
                    guard.insert(key.clone(), Arc::new(win));
                }
            }
            if let Ok(mut guard) = pending.lock() {
                guard.remove(&key);
            }
        });
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_mix_clips(project: &Project) -> Vec<MixClip> {
    let any_solo = project.any_solo();
    let mut out = Vec::new();
    for clip in &project.clips {
        if !matches!(clip.kind, ClipKind::Audio | ClipKind::Video) {
            continue;
        }
        if clip.kind == ClipKind::Video && crate::model::edit::video_audio_separated(project, clip) {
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
        let duck_intervals: Vec<(f64, f64, f32)> = track
            .duck_under
            .map(|voice_tid| {
                let mult = crate::model::clip::db_to_linear(track.duck_db) as f32;
                project
                    .clips
                    .iter()
                    .filter(|c| c.track_id == voice_tid)
                    .map(|c| (c.start, c.end(), mult))
                    .collect()
            })
            .unwrap_or_default();
        out.push(MixClip {
            path: PathBuf::from(asset.url()),
            start: clip.start,
            duration: clip.duration,
            source_start: clip.source_start,
            asset_duration: asset.duration,
            speed: clip.speed.max(0.05),
            ramp: clip.ramp,
            reversed: clip.reversed.unwrap_or(false),
            gain_linear: crate::model::clip::db_to_linear(total_gain) as f32,
            fade_in: clip.fade_in,
            fade_out: clip.fade_out,
            in_curve: clip.in_curve(),
            out_curve: clip.out_curve(),
            duck_intervals,
            voice_iso_pct: clip
                .voice_isolation
                .filter(|v| v.on)
                .map(|v| (v.amount.clamp(0.0, 100.0) / 5.0).round() as u8 * 5)
                .unwrap_or(0),
        });
    }
    out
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
        if clip.kind == ClipKind::Video && crate::model::edit::video_audio_separated(project, clip) {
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
