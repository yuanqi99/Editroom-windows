//! What a media file is, read from ffprobe: the duration, the picture's size and rate, and whether
//! there is sound. This is the Windows counterpart of `Engine/MediaStore.swift`, which asks
//! AVFoundation the same questions.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::model::{MediaAsset, MediaKind, Seconds, Uuid};

/// What went wrong probing a file.
#[derive(Debug)]
pub enum ProbeError {
    /// ffprobe is not on the path, or could not be started.
    Unavailable(String),
    /// ffprobe ran but refused the file.
    Rejected(String),
    /// ffprobe's JSON did not have what a media file needs.
    Malformed(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeError::Unavailable(why) => write!(f, "cannot run ffprobe: {why}"),
            ProbeError::Rejected(why) => write!(f, "ffprobe rejected the file: {why}"),
            ProbeError::Malformed(why) => write!(f, "unexpected ffprobe output: {why}"),
        }
    }
}

impl std::error::Error for ProbeError {}

/// The streams a file has, before it becomes a project asset.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    pub duration: Seconds,
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    pub has_audio: bool,
}

impl MediaInfo {
    /// The asset this file becomes when it is imported.
    pub fn to_asset(&self) -> MediaAsset {
        MediaAsset {
            id: Uuid::new(),
            path: self.path.to_string_lossy().into_owned(),
            relative_path: None,
            playable_path: None,
            name: self.name.clone(),
            kind: self.kind,
            duration: self.duration,
            width: self.width,
            height: self.height,
            fps: self.fps,
            has_audio: self.has_audio,
            bookmark: None,
        }
    }
}

/// Detects whether the video stream in `path` uses an HDR transfer curve (PQ / HLG) (`EN-051`).
pub fn is_hdr(path: &Path) -> bool {
    let Ok(output) = Command::new(ffprobe())
        .args([
            "-v",
            "quiet",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=color_transfer,color_primaries",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
    text.contains("smpte2084") || text.contains("arib-std-b67") || text.contains("bt2020")
}

/// Probes `path` with ffprobe.
pub fn probe(path: &Path) -> Result<MediaInfo, ProbeError> {
    let output = Command::new(ffprobe())
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .map_err(|error| ProbeError::Unavailable(error.to_string()))?;

    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(ProbeError::Rejected(if why.is_empty() {
            format!("exit status {}", output.status)
        } else {
            why
        }));
    }

    let json: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| ProbeError::Malformed(error.to_string()))?;
    parse_probe(path, &json)
}

/// Where ffprobe lives: the one beside ffmpeg when `EDITROOM_FFMPEG_DIR` names a folder, else the
/// one on the path.
fn ffprobe() -> PathBuf {
    if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
        let candidate = Path::new(&dir).join(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" })
}

/// Turns ffprobe's report into what the project needs. Split out so it can be tested without a file.
pub fn parse_probe(path: &Path, json: &Value) -> Result<MediaInfo, ProbeError> {
    let streams = json
        .get("streams")
        .and_then(Value::as_array)
        .ok_or_else(|| ProbeError::Malformed("no streams".into()))?;

    let video = streams
        .iter()
        .find(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("video"));
    let has_audio = streams
        .iter()
        .any(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("audio"));

    // The format's duration is the whole file's; a stream's is a fallback.
    let duration = json
        .get("format")
        .and_then(|format| format.get("duration"))
        .and_then(|value| value.as_str())
        .and_then(|text| text.parse::<f64>().ok())
        .or_else(|| {
            streams
                .iter()
                .filter_map(|stream| {
                    stream
                        .get("duration")
                        .and_then(Value::as_str)
                        .and_then(|text| text.parse::<f64>().ok())
                })
                .fold(None, |best: Option<f64>, next| {
                    Some(best.map_or(next, |best| best.max(next)))
                })
        })
        .unwrap_or(0.0);

    let raw_width = video
        .and_then(|stream| stream.get("width"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let raw_height = video
        .and_then(|stream| stream.get("height"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    // Honour display-matrix / tag rotation (±90°/±270° portrait phone footage) so probe
    // dimensions match FFmpeg's auto-rotated output (`MediaStore.swift:354-382`).
    let rotation = video.map(stream_rotation_degrees).unwrap_or(0);
    let (width, height) = if rotation.abs() % 180 == 90 {
        (raw_height, raw_width)
    } else {
        (raw_width, raw_height)
    };
    let fps = video
        .and_then(|stream| stream.get("avg_frame_rate").or_else(|| stream.get("r_frame_rate")))
        .and_then(Value::as_str)
        .and_then(parse_rate)
        .unwrap_or(0.0);

    // An image is a video stream with no duration and one frame.
    let kind = if video.is_none() {
        MediaKind::Audio
    } else if duration <= 0.0 || is_still(path) {
        MediaKind::Image
    } else {
        MediaKind::Video
    };

    Ok(MediaInfo {
        path: path.to_path_buf(),
        name: display_name(path),
        kind,
        duration,
        width,
        height,
        fps,
        has_audio,
    })
}

/// Extracts clockwise/counter-clockwise rotation degrees from ffprobe `side_data_list` or `tags.rotate`.
fn stream_rotation_degrees(stream: &Value) -> i64 {
    if let Some(sides) = stream.get("side_data_list").and_then(Value::as_array) {
        for sd in sides {
            if let Some(rot) = sd.get("rotation") {
                if let Some(n) = rot.as_i64() {
                    return n;
                }
                if let Some(f) = rot.as_f64() {
                    return f.round() as i64;
                }
                if let Some(s) = rot.as_str()
                    && let Ok(f) = s.trim().parse::<f64>()
                {
                    return f.round() as i64;
                }
            }
        }
    }
    if let Some(rot) = stream.get("tags").and_then(|t| t.get("rotate")) {
        if let Some(n) = rot.as_i64() {
            return n;
        }
        if let Some(s) = rot.as_str()
            && let Ok(f) = s.trim().parse::<f64>()
        {
            return f.round() as i64;
        }
    }
    0
}

/// Cached `is_hdr` check per file path so live preview tone-mapping never spawns ffprobe per frame.
pub fn is_hdr_cached(path: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = map.lock()
        && let Some(&cached) = g.get(path)
    {
        return cached;
    }
    let val = is_hdr(path);
    if let Ok(mut g) = map.lock() {
        g.insert(path.to_path_buf(), val);
    }
    val
}

/// `30000/1001` to `29.97`.
fn parse_rate(text: &str) -> Option<f64> {
    let (num, den) = text.split_once('/')?;
    let num: f64 = num.parse().ok()?;
    let den: f64 = den.parse().ok()?;
    (den > 0.0).then(|| num / den)
}

/// The name the media panel shows: the file's, without its extension.
pub fn display_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Extensions the editor opens as stills.
const STILLS: [&str; 10] = [
    "png", "jpg", "jpeg", "heic", "heif", "tif", "tiff", "bmp", "gif", "webp",
];

fn is_still(path: &Path) -> bool {
    path.extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|extension| STILLS.contains(&extension.as_str()))
}

/// Every media file in a folder, in name order, the way the media panel lists an import.
pub fn media_in(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_media(path))
        .collect();
    found.sort();
    found
}

/// Whether the editor knows what to do with a file, by extension. (`MediaFolders.swift:51`.)
pub fn is_media(path: &Path) -> bool {
    let Some(extension) = path.extension() else {
        return false;
    };
    let extension = extension.to_string_lossy().to_ascii_lowercase();
    const TYPES: [&str; 26] = [
        "mp4", "mov", "m4v", "avi", "mkv", "webm", "flv", "wmv", "mts", "m2ts", "ts", "mxf", "ogv",
        "ogg", "opus", "flac", "mp3", "m4a", "aac", "wav", "aif", "aiff", "3gp", "mpg", "mpeg",
        "png",
    ];
    TYPES.contains(&extension.as_str())
        || STILLS.contains(&extension.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_video_with_sound() {
        let report = json!({
            "streams": [
                {"codec_type": "video", "width": 3840, "height": 2160, "avg_frame_rate": "30000/1001"},
                {"codec_type": "audio"}
            ],
            "format": {"duration": "66.4"}
        });
        let info = parse_probe(Path::new("/footage/Ridge walk.mov"), &report).unwrap();
        assert_eq!(info.kind, MediaKind::Video);
        assert_eq!(info.name, "Ridge walk");
        assert_eq!((info.width, info.height), (3840, 2160));
        assert!((info.fps - 29.97).abs() < 0.01);
        assert!(info.has_audio);
        assert!((info.duration - 66.4).abs() < 1e-9);
    }

    #[test]
    fn an_audio_file() {
        let report = json!({
            "streams": [{"codec_type": "audio", "duration": "192.5"}],
            "format": {}
        });
        let info = parse_probe(Path::new("/music/Score v2.wav"), &report).unwrap();
        assert_eq!(info.kind, MediaKind::Audio);
        assert!((info.duration - 192.5).abs() < 1e-9);
        assert_eq!((info.width, info.height), (0, 0));
    }

    #[test]
    fn a_still_is_an_image_even_though_it_probes_as_video() {
        let report = json!({
            "streams": [{"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "25/1"}],
            "format": {"duration": "0.04"}
        });
        let info = parse_probe(Path::new("/stills/board.png"), &report).unwrap();
        assert_eq!(info.kind, MediaKind::Image);
    }

    #[test]
    fn the_media_list_is_by_extension() {
        assert!(is_media(Path::new("a.mkv")));
        assert!(is_media(Path::new("a.heic")));
        assert!(!is_media(Path::new("a.txt")));
        assert!(!is_media(Path::new("noextension")));
    }
}
