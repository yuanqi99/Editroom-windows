//! Getting pixels out of a media file: one frame at a time for the viewer, small pictures for the
//! media panel and the timeline's strips, and peaks for the waveforms.
//!
//! Every one of these asks ffmpeg for raw bytes rather than a picture format, so nothing has to be
//! decoded twice and the result goes straight into a cpui bitmap. `docs/spec-engine.md` §9 has the
//! filter graphs the exporter uses.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use crate::model::Seconds;

/// Where ffmpeg lives: the one beside ffprobe when `EDITROOM_FFMPEG_DIR` names a folder, else the
/// one on the path.
fn ffmpeg() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
        let candidate = Path::new(&dir).join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
        if candidate.exists() {
            return candidate;
        }
    }
    std::path::PathBuf::from(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })
}

/// What went wrong asking ffmpeg for pixels.
#[derive(Debug)]
pub enum MediaError {
    Unavailable(String),
    Rejected(String),
    /// The bytes were not the size a frame should be.
    Short {
        expected: usize,
        got: usize,
    },
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaError::Unavailable(why) => write!(f, "cannot run ffmpeg: {why}"),
            MediaError::Rejected(why) => write!(f, "ffmpeg refused: {why}"),
            MediaError::Short { expected, got } => {
                write!(f, "expected {expected} bytes of pixels, got {got}")
            }
        }
    }
}

impl std::error::Error for MediaError {}

/// A decoded picture: RGBA, row by row, ready for `Bitmap::from_rgba`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }
}

/// Runs ffmpeg and collects its standard output.
fn run(args: &[String]) -> Result<Vec<u8>, MediaError> {
    let output = Command::new(ffmpeg())
        .args(args)
        .output()
        .map_err(|error| MediaError::Unavailable(error.to_string()))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // `-frames:v 1` after the end of a file exits 0 with no output, so only a real failure
        // lands here.
        return Err(MediaError::Rejected(if why.is_empty() {
            format!("exit status {}", output.status)
        } else {
            why.lines().last().unwrap_or(&why).to_owned()
        }));
    }
    Ok(output.stdout)
}

/// Decodes the frame at `time` seconds, scaled to fit inside `max_width` × `max_height` without
/// changing its shape. `max_width` of 0 means no limit.
///
/// The viewer asks for one of these per playhead move; at 1920 pixels on the long side it takes a
/// few milliseconds, which is what makes scrubbing feel immediate. (`docs/spec-engine.md` §1.)
pub fn frame_at(
    path: &Path,
    time: Seconds,
    max_width: u32,
    max_height: u32,
) -> Result<Rgba, MediaError> {
    frame_at_filtered(path, time, max_width, max_height, None)
}

/// Decodes the frame at `time` seconds with an optional extra FFmpeg video filter chain (such as
/// color grading or LUT) applied before scaling, so the preview matches the exporter.
pub fn frame_at_filtered(
    path: &Path,
    time: Seconds,
    max_width: u32,
    max_height: u32,
    extra_vf: Option<&str>,
) -> Result<Rgba, MediaError> {
    let (width, height) = probe_size(path).unwrap_or((max_width, max_height));
    let (width, height) = fit(width, height, max_width, max_height);
    let scale = format!("scale={width}:{height}:flags=bilinear");
    let vf = match extra_vf.filter(|s| !s.is_empty()) {
        Some(extra) => format!("{extra},{scale}"),
        None => scale,
    };
    let output = run(&[
        "-v".into(),
        "error".into(),
        "-ss".into(),
        format!("{time:.6}"),
        "-i".into(),
        path.to_string_lossy().into_owned(),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        vf,
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "-".into(),
    ])?;
    let expected = width as usize * height as usize * 4;
    if output.len() < expected {
        return Err(MediaError::Short {
            expected,
            got: output.len(),
        });
    }
    Ok(Rgba {
        width,
        height,
        pixels: output[..expected].to_vec(),
    })
}

/// A persistent ffmpeg rawvideo pipe for smooth continuous playback without respawning ffmpeg
/// on every frame.
pub struct FrameStream {
    path: PathBuf,
    extra_vf: Option<String>,
    width: u32,
    height: u32,
    fps: f64,
    next_time: Seconds,
    child: Child,
    stdout: ChildStdout,
}

impl FrameStream {
    /// Opens a streaming decoder starting at `start_time` at `fps` frames per second.
    pub fn open(
        path: &Path,
        start_time: Seconds,
        fps: f64,
        max_width: u32,
        max_height: u32,
        extra_vf: Option<&str>,
    ) -> Result<Self, MediaError> {
        let (width, height) = probe_size(path).unwrap_or((max_width, max_height));
        let (width, height) = fit(width, height, max_width, max_height);
        let fps = if fps > 0.0 { fps } else { 30.0 };
        let scale = format!("fps={fps:.4},scale={width}:{height}:flags=bilinear");
        let vf = match extra_vf.filter(|s| !s.is_empty()) {
            Some(extra) => format!("{extra},{scale}"),
            None => scale,
        };
        let mut child = Command::new(ffmpeg())
            .args([
                "-v",
                "error",
                "-ss",
                &format!("{start_time:.6}"),
                "-i",
                &path.to_string_lossy(),
                "-vf",
                &vf,
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| MediaError::Unavailable(error.to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| MediaError::Unavailable("no stdout pipe".to_owned()))?;
        Ok(Self {
            path: path.to_path_buf(),
            extra_vf: extra_vf.map(str::to_owned),
            width,
            height,
            fps,
            next_time: start_time,
            child,
            stdout,
        })
    }

    /// Whether this stream can serve `time` for `(path, extra_vf)` by reading forward.
    pub fn matches(&self, path: &Path, extra_vf: Option<&str>, time: Seconds) -> bool {
        self.path == path
            && self.extra_vf.as_deref() == extra_vf
            && time >= self.next_time - (0.5 / self.fps)
            && time <= self.next_time + 0.5
    }

    /// Reads forward until reaching `target_time` and returns that frame.
    pub fn read_at(&mut self, target_time: Seconds) -> Result<Rgba, MediaError> {
        let frame_bytes = self.width as usize * self.height as usize * 4;
        let mut buf = vec![0u8; frame_bytes];
        let step = 1.0 / self.fps;
        loop {
            self.stdout
                .read_exact(&mut buf)
                .map_err(|error| MediaError::Rejected(error.to_string()))?;
            let frame_time = self.next_time;
            self.next_time += step;
            if frame_time + step * 0.5 >= target_time {
                return Ok(Rgba {
                    width: self.width,
                    height: self.height,
                    pixels: buf,
                });
            }
        }
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Fits `width` × `height` inside a box, keeping the shape.
pub fn fit(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (max_width.max(1), max_height.max(1));
    }
    let by_width = if max_width == 0 {
        f64::INFINITY
    } else {
        max_width as f64 / width as f64
    };
    let by_height = if max_height == 0 {
        f64::INFINITY
    } else {
        max_height as f64 / height as f64
    };
    let scale = by_width.min(by_height).min(1.0);
    if !scale.is_finite() {
        return (width, height);
    }
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// The picture's size, cached per path so repeated frame decodes never respawn ffprobe.
pub fn probe_size(path: &Path) -> Option<(u32, u32)> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<(u32, u32)>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(path) {
            return *hit;
        }
    }
    let size = crate::engine::probe::probe(path)
        .ok()
        .and_then(|info| {
            (info.width > 0 && info.height > 0).then_some((info.width as u32, info.height as u32))
        });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(path.to_path_buf(), size);
    }
    size
}

/// A small picture for the media panel: 0.1 s in (falling back to 0 s for stills/short clips).
pub fn thumbnail(path: &Path, width: u32, height: u32) -> Result<Rgba, MediaError> {
    frame_at(path, 0.1, width, height).or_else(|_| frame_at(path, 0.0, width, height))
}

/// One peak per `buckets` slice of the whole file, each 0…1, for the timeline's waveforms.
///
/// This is the same shape Editroom's `AudioScrubber` builds (200 peaks a second,
/// `docs/spec-engine.md` §4): the audio is downsampled to mono, then the loudest sample in each
/// slice is kept.
pub fn waveform(path: &Path, buckets: usize, start: Seconds, length: Seconds) -> Vec<f32> {
    if buckets == 0 {
        return Vec::new();
    }
    // 8 kHz mono is plenty to see a waveform's shape, and keeps the read small.
    let rate = 8000_u32;
    let output = run(&[
        "-v".into(),
        "error".into(),
        "-ss".into(),
        format!("{start:.6}"),
        "-t".into(),
        format!("{length:.6}"),
        "-i".into(),
        path.to_string_lossy().into_owned(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        rate.to_string(),
        "-f".into(),
        "s16le".into(),
        "-".into(),
    ]);
    let Ok(bytes) = output else {
        return Vec::new();
    };
    let samples: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if samples.is_empty() {
        return Vec::new();
    }
    let per_bucket = (samples.len() / buckets).max(1);
    let mut peaks = Vec::with_capacity(buckets);
    for bucket in 0..buckets {
        let from = bucket * per_bucket;
        let to = (from + per_bucket).min(samples.len());
        if from >= to {
            peaks.push(0.0);
            continue;
        }
        let peak = samples[from..to]
            .iter()
            .map(|sample| (sample.unsigned_abs() as f32) / 32768.0)
            .fold(0.0_f32, f32::max);
        peaks.push(peak);
    }
    peaks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_keeps_the_shape() {
        assert_eq!(fit(3840, 2160, 1920, 1920), (1920, 1080));
        assert_eq!(fit(1080, 1920, 1920, 1920), (1080, 1920));
        assert_eq!(fit(640, 360, 0, 0), (640, 360));
        // Never scaled up.
        assert_eq!(fit(320, 180, 1920, 1920), (320, 180));
    }
}
