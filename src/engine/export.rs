//! Exporting the edit with ffmpeg.
//!
//! Editroom builds an `AVMutableComposition` and hands it to `AVAssetExportSession`
//! (`Engine/Exporter.swift`). Here the same edit becomes an ffmpeg command line: each clip is an
//! input trimmed to its source range, the picture clips are joined in timeline order, the sound
//! clips are mixed, and the result is encoded with the bitrate the design specifies.
//!
//! The numbers come from `docs/spec-engine.md` §3:
//!
//! - video bitrate = `width × height × min(fps, 60) × bpp`, `bpp` 0.2 (high) or 0.085 (web),
//!   × 0.62 for HEVC;
//! - audio 256 kbps (high) or 160 kbps (web), 48 kHz stereo;
//! - a loudness target is measured with `loudnorm`'s two-pass mode, which is the closest ffmpeg
//!   gets to the BS.1770 meter and limiter the Swift exporter runs itself.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::model::{ClipKind, Project};

/// How hard the encoder works. (`Exporter.swift:8`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    #[default]
    High,
    Web,
}

impl Quality {
    /// Bits per pixel per frame. (`Exporter.swift:73`.)
    fn bpp(self) -> f64 {
        match self {
            Quality::High => 0.2,
            Quality::Web => 0.085,
        }
    }

    /// The audio bitrate, in bits a second. (`Exporter.swift:520`.)
    fn audio_bitrate(self) -> u32 {
        match self {
            Quality::High => 256_000,
            Quality::Web => 160_000,
        }
    }
}

/// The picture codec. (`Exporter.swift:10`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Codec {
    #[default]
    H264,
    Hevc,
}

impl Codec {
    fn encoder(self) -> &'static str {
        match self {
            Codec::H264 => "libx264",
            Codec::Hevc => "libx265",
        }
    }

    /// HEVC gets 62% of the H.264 bitrate for the same look. (`Exporter.swift:77`.)
    fn bitrate_factor(self) -> f64 {
        match self {
            Codec::H264 => 1.0,
            Codec::Hevc => 0.62,
        }
    }
}

/// The shape an edit is exported in: the sequence's own, or one of the vertical crops.
/// (`docs/spec-engine.md` §3.6.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    #[default]
    Original,
    Vertical,
    Square,
    Portrait,
}

impl Shape {
    /// The picture's size for a sequence `width` × `height`, keeping the long side.
    pub fn size(self, width: i64, height: i64, height_limit: Option<u32>) -> (u32, u32) {
        let (w, h) = match self {
            Shape::Original => (width, height),
            Shape::Vertical => (1080, 1920),
            Shape::Square => (1080, 1080),
            Shape::Portrait => (1080, 1350),
        };
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        match height_limit {
            Some(limit) if limit > 0 && h != limit => {
                let scale = f64::from(limit) / f64::from(h);
                (
                    ((f64::from(w) * scale).round() as u32).max(2) & !1,
                    limit & !1,
                )
            }
            _ => (w & !1, h & !1),
        }
    }
}

/// What to write. (`Exporter.swift:12`-`20`.)
#[derive(Debug, Clone)]
pub struct Settings {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec: Codec,
    pub quality: Quality,
    /// A loudness target in LUFS; `None` keeps the mix as it is.
    pub loudness: Option<f64>,
    pub include_audio: bool,
    /// Export only this range, in timeline seconds; `None` writes the whole edit.
    pub range: Option<(f64, f64)>,
    /// The shape to crop to; `Original` keeps the sequence's own frame with letterboxing.
    pub shape: Shape,
    /// Where the crop's centre sits, 0…1 across and down. `(0.5, 0.5)` is the middle.
    /// (`Exporter.swift:22`, `reframe`.)
    pub reframe: (f64, f64),
    /// Burn the caption track into the picture, from the transcripts cached beside each clip's
    /// media. A clip only carries captions when it is marked `captioned`.
    pub captions: bool,
}

impl Settings {
    /// The defaults a project exports with: its own size and rate, H.264 at high quality.
    pub fn for_project(project: &Project, path: impl Into<PathBuf>) -> Settings {
        Settings {
            path: path.into(),
            width: project.width.max(1) as u32,
            height: project.height.max(1) as u32,
            fps: project.fps.max(1.0),
            codec: Codec::H264,
            quality: Quality::High,
            loudness: None,
            include_audio: true,
            range: None,
            shape: Shape::Original,
            reframe: (0.5, 0.5),
            captions: false,
        }
    }
}

/// What went wrong building or running the export.
#[derive(Debug)]
pub enum ExportError {
    /// There is nothing on the timeline to write.
    Empty,
    /// A file the edit needs is missing.
    Missing(String),
    Unavailable(String),
    Rejected(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::Empty => write!(f, "there is nothing on the timeline to export"),
            ExportError::Missing(path) => write!(f, "missing media: {path}"),
            ExportError::Unavailable(why) => write!(f, "cannot run ffmpeg: {why}"),
            ExportError::Rejected(why) => write!(f, "ffmpeg refused: {why}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// One clip as ffmpeg will see it: an input, and the filter chain that puts it in its place.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub path: PathBuf,
    /// Trimmed to this source range.
    pub source_start: f64,
    pub duration: f64,
    /// How fast the clip plays; 1 is normal.
    pub speed: f64,
    /// How loud the clip is, in dB.
    pub gain_db: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Whether this input contributes a picture.
    pub video: bool,
    /// The colour grade and levels applied to this picture, if any.
    pub grade: Option<crate::model::ColorGrade>,
    pub levels: Option<crate::model::LevelsAdjust>,
    /// The clip's own effects (hue/saturation, mask) and sound effects, already turned into
    /// filter chains by engine::effects.
    pub effects: String,
    pub sound_effects: String,
}

/// A ready-to-run export.
#[derive(Debug, Clone)]
pub struct Plan {
    pub args: Vec<String>,
    pub output: PathBuf,
    /// How long the file will be, in seconds.
    pub duration: f64,
    /// Files that must exist before ffmpeg runs, and are removed after: subtitle scripts.
    pub aux_files: Vec<(PathBuf, String)>,
}

impl Plan {
    /// The command line, for the log and for tests.
    pub fn command(&self) -> String {
        format!("ffmpeg {}", self.args.join(" "))
    }
}

/// The part of `clip` that falls inside `from`…`to`, as the source in-point and the length to play.
/// A clip that starts before the range begins plays from where the range cuts in.
fn clip_within(clip: &crate::model::Clip, from: f64, to: f64) -> (f64, f64) {
    let start = clip.start.max(from);
    let end = clip.end().min(to);
    let into = ((start - clip.start) * clip.speed.max(0.01)).max(0.0);
    (clip.source_start + into, (end - start).max(0.0))
}

/// Escapes a title for `drawtext`, which reads `'`, `:` and `%` as syntax.
fn drawtext_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\'' => out.push_str("'\\''"),
            ':' => out.push_str("\\:"),
            '%' => out.push_str("\\%"),
            '\\' => out.push_str("\\\\"),
            _ => out.push(character),
        }
    }
    out
}

/// The font a title is drawn with when it names none. Editroom falls back to the system font
/// (`TextStyle.font_name` empty means exactly that); this is Windows' own UI face, and the filter
/// needs the drive colon escaped.
fn default_font() -> &'static str {
    if cfg!(windows) {
        r"C\:/Windows/Fonts/msyh.ttc"
    } else {
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
    }
}

/// The `atempo` chain for a speed. One `atempo` only accepts 0.5…2, so a bigger change is made of
/// several in a row: 4× becomes 2× then 2×.
fn atempo_chain(speed: f64) -> String {
    let speed = speed.clamp(0.01, 100.0);
    if (speed - 1.0).abs() < 1e-6 {
        return String::new();
    }
    let mut left = speed;
    let mut parts: Vec<String> = Vec::new();
    while left > 2.0 + 1e-9 {
        parts.push("atempo=2.0".into());
        left /= 2.0;
    }
    while left < 0.5 - 1e-9 {
        parts.push("atempo=0.5".into());
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-6 {
        parts.push(format!("atempo={left:.6}"));
    }
    // A trailing comma, so the caller can splice it in unconditionally.
    format!("{},", parts.join(","))
}

/// Where ffmpeg lives: `EDITROOM_FFMPEG_DIR` when it names a folder with one, else the path.
fn ffmpeg() -> PathBuf {    if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
        let candidate = Path::new(&dir).join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })
}

/// Whether a clip contributes a picture of its own, as opposed to a title or a solid.
fn is_picture(clip: &crate::model::Clip) -> bool {
    matches!(clip.kind, ClipKind::Video | ClipKind::Image)
}

/// One picture as ffmpeg has to see it: the frame it fills, its colour, its effects and its own
/// timing — everything but where on the timeline it is dropped.
///
/// `alpha` switches the chain to an alpha plane: `format=yuva420p` goes on before the grade, and
/// the clip's effects become the ones that write alpha (the green screen's key, the mask's window)
/// rather than ones that paint over the picture. A clip with no effects comes out the same either
/// way, which is why the plain graph can stay exactly as it was.
fn picture_chain(
    input: &Input,
    index: usize,
    clip: &crate::model::Clip,
    geometry: &str,
    fps: f64,
    alpha: bool,
    // Whether the sequence is HDR, which decides if the source needs a tone map first.
    hdr: bool,
) -> String {
    let fade_out_start = (input.duration - input.fade_out).max(0.0);
    let mut chain = format!("[{index}:v]{geometry},setsar=1,fps={fps:.6}");
    if alpha {
        // The plane has to exist before anything writes into it.
        chain.push_str(",format=yuva420p");
    }
    // Colour first, on the full-resolution picture, then timing. HDR sources are tone mapped into
    // the sequence's space before the grade, its levels and any look (a built-in one or a .cube).
    let colour = crate::engine::grade::picture_chain(
        input.grade.as_ref(),
        input.levels.as_ref(),
        hdr,
        hdr,
    );
    if !colour.is_empty() {
        chain.push(',');
        chain.push_str(&colour);
    }
    // The clip's own effects come after the grade: a mask has to keep its black edges even if the
    // grade lifts the shadows.
    let effects = if alpha {
        crate::engine::effects::video_chain_alpha(clip)
    } else {
        crate::engine::effects::video_chain(clip)
    };
    if !effects.is_empty() {
        chain.push(',');
        chain.push_str(&effects);
    }
    if (input.speed - 1.0).abs() > 1e-6 {
        // Faster means fewer output frames for the same source: divide the timestamps.
        chain.push_str(&format!(",setpts=(PTS-STARTPTS)/{:.6}", input.speed));
    } else {
        chain.push_str(",setpts=PTS-STARTPTS");
    }
    chain.push_str(&format!(",trim=0:{:.6}", input.duration));
    if input.fade_in > 0.0 {
        chain.push_str(&format!(",fade=t=in:st=0:d={:.6}", input.fade_in));
    }
    if input.fade_out > 0.0 {
        chain.push_str(&format!(
            ",fade=t=out:st={fade_out_start:.6}:d={:.6}",
            input.fade_out
        ));
    }
    chain
}

/// Draws a clip's drop shadow from its own alpha: the silhouette blacked, scaled to `opacity`,
/// blurred, dropped down and to the right, and laid **under** the picture.
///
/// `source` is the label the picture ended on, `label` what this produces. Both copies come from one
/// `split`, so they keep the picture's own place on the timeline. The numbers are
/// [`crate::engine::effects::mask_shadow`]'s: a shadow needed the alpha plane to exist, which is why
/// this only runs on the alpha path.
fn add_shadow(
    graph: &mut Vec<String>,
    source: &str,
    label: &str,
    shadow: (f64, f64, f64),
    width: u32,
    height: u32,
) {
    let (opacity, blur, distance) = shadow;
    // `blur` and `distance` are points on a 1080-pixel frame. A Gaussian with sigma = blur / 2 has
    // about the visible spread of a blur of `blur`; the drop is rounded to the even pixels a 4:2:0
    // frame can pad by.
    let scale = f64::from(height.max(1)) / 1080.0;
    let sigma = (blur * scale * 0.5).max(0.1);
    let drop = ((distance * scale).round().max(0.0) as u32) & !1;
    graph.push(format!("[{source}]split[{label}fg][{label}cut]"));
    let mut shadowed = format!(
        "[{label}cut]format=rgba,colorchannelmixer=rr=0:gg=0:bb=0:aa={opacity:.4},\
gblur=sigma={sigma:.4},format=yuva420p"
    );
    if drop > 0 {
        // Padding shifts the silhouette down and right; the crop takes the frame back, so what left
        // the picture is cut off at its edge.
        shadowed.push_str(&format!(
            ",pad={}:{}:{drop}:{drop}:color=black@0.0,crop={width}:{height}:0:0",
            width + drop,
            height + drop
        ));
    }
    shadowed.push_str(&format!("[{label}drop]"));
    graph.push(shadowed);
    graph.push(format!("[{label}drop][{label}fg]overlay=0:0:format=auto[{label}]"));
}


/// Builds the ffmpeg command for `project`.
///
/// The picture clips are joined in timeline order, so gaps between them close up; that is what
/// "export the edit" means. Audio clips are mixed with their own gain, fades and delays, so a
/// soundtrack running under a shot keeps its place.
pub fn plan(project: &Project, settings: &Settings) -> Result<Plan, ExportError> {
    let (from, to) = settings.range.unwrap_or_else(|| project.play_range());
    let (from, to) = (from.min(to), from.max(to));
    if to - from <= 1e-6 {
        return Err(ExportError::Empty);
    }

    // The clips that fall inside the range: the bottom video track is the picture everything else
    // lies on, the tracks above it are drawn over that picture, and the audio is mixed separately.
    let in_range = |start: f64, end: f64| end > from + 1e-9 && start < to - 1e-9;
    let bottom = project.video_tracks.first().map(|track| track.id);

    let mut pictures: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| {
            matches!(clip.kind, ClipKind::Video | ClipKind::Image)
                && Some(clip.track_id) == bottom
                && in_range(clip.start, clip.end())
        })
        .collect();
    pictures.sort_by(|a, b| a.start.total_cmp(&b.start));

    // Titles and solids, and anything on a video track above the bottom one, are layers.
    let mut layers: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| {
            // Titles and solids are layers wherever they sit. A picture above the bottom track is
            // a layer too, once its input is collected before the graph is built.
            let track_index = project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id);
            let is_layer_kind = matches!(clip.kind, ClipKind::Text | ClipKind::Solid);
            let above_bottom = track_index.is_some_and(|index| index > 0);
            (is_layer_kind || above_bottom) && in_range(clip.start, clip.end())
        })
        .collect();
    // Layers are drawn bottom track first, then up, and in time order inside a track: that is the
    // order that makes an overlapping layer cover the one under it rather than the other way round.
    let rank = |clip: &crate::model::Clip| {
        project
            .video_tracks
            .iter()
            .position(|track| track.id == clip.track_id)
            .unwrap_or(0)
    };
    layers.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.start.total_cmp(&b.start)));

    let mut sounds: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| clip.kind == ClipKind::Audio && in_range(clip.start, clip.end()))
        .collect();
    sounds.sort_by(|a, b| a.start.total_cmp(&b.start));

    if pictures.is_empty() && sounds.is_empty() && layers.is_empty() {
        return Err(ExportError::Empty);
    }

    // Every input in one list, so the filter graph can name them by index. The bottom track's
    // pictures come first, then the sound, then the pictures that sit above them — appending the
    // upper ones last keeps the indices of the first two groups what they always were.
    let mut inputs: Vec<Input> = Vec::new();
    for clip in &pictures {
        let asset = clip
            .asset_id
            .and_then(|id| project.asset(id))
            .ok_or_else(|| ExportError::Missing(format!("clip {}", clip.id)))?;
        let path = PathBuf::from(asset.url());
        if !path.exists() {
            return Err(ExportError::Missing(path.display().to_string()));
        }
        // Trimmed to the export range: a clip that hangs past it keeps only the part inside, and
        // its source in-point moves with the trim.
        let (source_start, duration) = clip_within(clip, from, to);
        inputs.push(Input {
            path,
            source_start,
            duration,
            speed: clip.speed.max(0.01),
            gain_db: clip.gain_db,
            fade_in: clip.fade_in.min(duration),
            fade_out: clip.fade_out.min(duration),
            video: true,
            grade: clip.grade.clone(),
            levels: clip.levels,
            effects: crate::engine::effects::video_chain(clip),
            sound_effects: crate::engine::effects::audio_chain(clip),
        });
    }
    let picture_inputs = inputs.len();
    for clip in &sounds {
        let asset = clip
            .asset_id
            .and_then(|id| project.asset(id))
            .ok_or_else(|| ExportError::Missing(format!("clip {}", clip.id)))?;
        let path = PathBuf::from(asset.url());
        if !path.exists() {
            return Err(ExportError::Missing(path.display().to_string()));
        }
        let (source_start, duration) = clip_within(clip, from, to);
        inputs.push(Input {
            path,
            source_start,
            duration,
            speed: clip.speed.max(0.01),
            gain_db: clip.gain_db,
            fade_in: clip.fade_in.min(duration),
            fade_out: clip.fade_out.min(duration),
            video: false,
            grade: None,
            levels: None,
            effects: String::new(),
            sound_effects: crate::engine::effects::audio_chain(clip),
        });
    }
    let sound_inputs = inputs.len() - picture_inputs;

    // A picture on a track above the bottom one is an input as well, drawn over the base instead of
    // joined into it. It has to be collected here, with the others: the command line names every
    // file before the graph is built, and a layer whose input was added afterwards names a file the
    // command line never opened.
    let mut upper: Vec<(&crate::model::Clip, usize)> = Vec::new();
    for clip in layers.iter().filter(|clip| is_picture(clip)) {
        let Some(asset) = clip.asset_id.and_then(|id| project.asset(id)) else {
            continue;
        };
        let path = PathBuf::from(asset.url());
        if !path.exists() {
            continue;
        }
        let (source_start, duration) = clip_within(clip, from, to);
        upper.push((clip, inputs.len()));
        inputs.push(Input {
            path,
            source_start,
            duration,
            speed: clip.speed.max(0.01),
            gain_db: clip.gain_db,
            fade_in: clip.fade_in.min(duration),
            fade_out: clip.fade_out.min(duration),
            video: true,
            grade: clip.grade.clone(),
            levels: clip.levels,
            effects: crate::engine::effects::video_chain(clip),
            sound_effects: crate::engine::effects::audio_chain(clip),
        });
    }

    // Whether the picture needs an alpha plane at all. A green screen, a feathered or rounded mask
    // or a mask shadow can only land there; a mask on a clip that lies *over* another picture needs
    // one too, or the black outside its window would cover the track below instead of showing it.
    // Everything else keeps the plain graph, byte for byte.
    let alpha_for = |clip: &crate::model::Clip, overlay: bool| {
        crate::engine::effects::needs_alpha(clip)
            || (overlay && crate::engine::effects::mask_visible(clip))
    };
    let bottom_alpha = pictures.iter().any(|clip| alpha_for(clip, false));
    let alpha = bottom_alpha || upper.iter().any(|(clip, _)| alpha_for(clip, true));

    let width = settings.width & !1;
    let height = settings.height & !1;
    let fps = settings.fps.max(1.0);
    let video_bitrate =
        (f64::from(width) * f64::from(height) * fps.min(60.0) * settings.quality.bpp()
            * settings.codec.bitrate_factor())
        .round() as u64;

    let mut args: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into()];
    for input in &inputs {
        args.push("-ss".into());
        args.push(format!("{:.6}", input.source_start.max(0.0)));
        args.push("-t".into());
        // The clip plays duration seconds of timeline from duration * speed seconds of source.
        args.push(format!("{:.6}", (input.duration.max(0.0) * input.speed).max(0.0)));
        args.push("-i".into());
        args.push(input.path.to_string_lossy().into_owned());
    }

    // The graph: each picture normalised to the output frame, then joined; each sound delayed to
    // where it starts and faded, then mixed.
    let mut graph: Vec<String> = Vec::new();
    let mut aux_files: Vec<(PathBuf, String)> = Vec::new();
    // The picture is normalised to the output frame. The original shape keeps the whole frame and
    // letterboxes it; any other shape fills the frame and crops, with `reframe` choosing which part
    // of the picture survives. (`docs/spec-engine.md` §3.4.)
    let geometry = match settings.shape {
        Shape::Original => format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease:flags=lanczos,\
pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
        ),
        _ => {
            let (rx, ry) = (
                settings.reframe.0.clamp(0.0, 1.0),
                settings.reframe.1.clamp(0.0, 1.0),
            );
            format!(
                "scale={width}:{height}:force_original_aspect_ratio=increase:flags=lanczos,\
crop={width}:{height}:(iw-{width})*{rx:.6}:(ih-{height})*{ry:.6}"
            )
        }
    };
    let mut picture_labels: Vec<String> = Vec::new();
    for (index, clip) in pictures.iter().enumerate() {
        let input = &inputs[index];
        // Over a base built from overlays every picture carries the alpha plane, so that the
        // incoming clip's transition ramp and the overlays themselves have a plane to work on; an
        // opaque clip's alpha is simply 255 all through.
        let alpha_clip = bottom_alpha;
        let chain = picture_chain(input, index, clip, &geometry, fps, alpha_clip, project.is_hdr());
        let label = format!("v{index}");
        let shadow = clip
            .mask
            .as_ref()
            .and_then(crate::engine::effects::mask_shadow);
        match shadow {
            Some(shadow) if alpha_clip => {
                graph.push(format!("{chain}[s{index}]"));
                add_shadow(&mut graph, &format!("s{index}"), &label, shadow, width, height);
            }
            _ => graph.push(format!("{chain}[{label}]")),
        }
        picture_labels.push(label);
    }
    if !picture_labels.is_empty() {
        if bottom_alpha {
            // The base is a black canvas and every clip is dropped on it where it starts. That is
            // what lets a keyed or feathered clip show what is underneath instead of its screen or
            // its black border; `xfade`, which has no alpha plane to work with at all, gives way to
            // an alpha ramp on the incoming clip (a cross-fade either way).
            graph.push(format!(
                "color=c=black:s={width}x{height}:r={fps:.6}:d={total:.6}[vb0]",
                total = to - from
            ));
            let mut acc = "vb0".to_string();
            let mut cursor = 0.0_f64;
            let mut previous = 0.0_f64;
            for (index, clip) in pictures.iter().enumerate() {
                let played = inputs[index].duration;
                // A transition may not eat more than half of either clip.
                let transition = clip.transition_in.map_or(0.0, |transition| {
                    transition
                        .duration
                        .clamp(0.0, (previous * 0.5).min(played * 0.5))
                });
                let start = (cursor - transition).max(0.0);
                let end = start + played;
                let mut placed = picture_labels[index].clone();
                if transition > 1e-6 {
                    graph.push(format!(
                        "[{placed}]fade=t=in:st=0:d={transition:.6}:alpha=1[t{index}]"
                    ));
                    placed = format!("t{index}");
                }
                graph.push(format!(
                    "[{placed}]setpts=PTS+{start:.6}/TB[p{index}]"
                ));
                graph.push(format!(
                    "[{acc}][p{index}]overlay=0:0:eof_action=pass:enable='between(t,{start:.6},{end:.6})'[vb{}]",
                    index + 1
                ));
                acc = format!("vb{}", index + 1);
                cursor = start + played;
                previous = played;
            }
            graph.push(format!("[{acc}]null[vbase]"));
        } else {
            // Joining needs one input. Two or more are stitched: with a transition they cross-fade
            // over it, without one they meet at a cut.
            if picture_labels.len() == 1 {
                graph.push(format!("[{}]null[vbase]", picture_labels[0]));
            } else {
                let mut acc = picture_labels[0].clone();
                let mut acc_duration = pictures[0].duration;
                for (index, clip) in pictures.iter().enumerate().skip(1) {
                    let out = format!("x{index}");
                    let transition = clip.transition_in.map(|transition| {
                        // A transition may not eat more than half of either clip.
                        transition
                            .duration
                            .clamp(0.0, (acc_duration * 0.5).min(clip.duration * 0.5))
                    });
                    match transition {
                        Some(duration) if duration > 1e-6 => {
                            let kind = match clip.transition_in.map(|t| t.kind) {
                                Some(crate::model::TransitionKind::DipToBlack) => "fadeblack",
                                Some(crate::model::TransitionKind::Wipe) => "wipeleft",
                                _ => "fade",
                            };
                            let offset = (acc_duration - duration).max(0.0);
                            graph.push(format!(
                                "[{acc}][{}]xfade=transition={kind}:duration={duration:.6}:offset={offset:.6}[{out}]",
                                picture_labels[index]
                            ));
                            acc_duration = acc_duration + clip.duration - duration;
                        }
                        _ => {
                            graph.push(format!(
                                "[{acc}][{}]concat=n=2:v=1:a=0[{out}]",
                                picture_labels[index]
                            ));
                            acc_duration += clip.duration;
                        }
                    }
                    acc = out;
                }
                graph.push(format!("[{acc}]null[vbase]"));
            }
        }
    }

    // The layers over the picture: titles drawn with `drawtext`, and solids as flat colour. Each
    // one is a transparent canvas the length of the export, dropped on the base where its clip is.
    // This is the Windows answer to Editroom's composition layers (`CompositionBuilder.swift:74`).
    let mut top = if picture_labels.is_empty() {
        // Nothing underneath: a black canvas holds the layers' place.
        graph.push(format!(
            "color=c=black:s={width}x{height}:r={fps:.6}:d={total:.6}[vbase]",
            total = to - from
        ));
        "vbase".to_string()
    } else {
        "vbase".to_string()
    };
    for (index, clip) in layers.iter().enumerate() {
        let start = (clip.start - from).max(0.0);
        let end = (clip.end() - from).min(to - from);
        if end <= start {
            continue;
        }
        let label = format!("lay{index}");
        let layer = match clip.kind {
            ClipKind::Text => {
                let style = &clip.text;
                let size = (style.size / 1080.0 * f64::from(height)).max(1.0);
                let colour = format!(
                    "0x{:02X}{:02X}{:02X}@{:.3}",
                    (style.color.r * 255.0).round() as u8,
                    (style.color.g * 255.0).round() as u8,
                    (style.color.b * 255.0).round() as u8,
                    style.color.a.clamp(0.0, 1.0)
                );
                let (bx, by) = (
                    style.x.clamp(0.0, 1.0),
                    style.y.clamp(0.0, 1.0),
                );
                let mut draw = format!(
                    "color=c=black@0.0:s={width}x{height}:r={fps:.6}:d={:.6},format=yuva420p,\
drawtext=text='{text}':fontfile='{font}':fontsize={size:.2}:fontcolor={colour}:\
x=(w-text_w)*{bx:.6}:y=(h-text_h)*{by:.6}",
                    to - from,
                    text = drawtext_escape(&style.string),
                    font = default_font(),
                );
                if let Some(outline) = style.outline.filter(|outline| outline.on) {
                    draw.push_str(&format!(
                        ":borderw={:.1}:bordercolor=0x{:02X}{:02X}{:02X}",
                        outline.width / 1080.0 * f64::from(height),
                        (outline.color.r * 255.0) as u8,
                        (outline.color.g * 255.0) as u8,
                        (outline.color.b * 255.0) as u8
                    ));
                }
                draw
            }
            ClipKind::Solid => format!(
                "color=c=0x{:02X}{:02X}{:02X}@1.0:s={width}x{height}:r={fps:.6}:d={:.6}",
                (clip.color.r * 255.0).round() as u8,
                (clip.color.g * 255.0).round() as u8,
                (clip.color.b * 255.0).round() as u8,
                to - from
            ),
            // A picture on an upper track is drawn over the base where it sits. Its input was
            // collected with the others, before the command line was written.
            _ => {
                let Some((_, input_index)) = upper.iter().find(|(other, _)| other.id == clip.id)
                else {
                    continue;
                };
                let input_index = *input_index;
                let input = &inputs[input_index];
                // Its mask goes into alpha even when it is a plain rectangle: over another picture,
                // "black outside the window" would hide the track below rather than show it.
                let alpha_clip = alpha_for(clip, true);
                let chain = picture_chain(
                    input,
                    input_index,
                    clip,
                    &format!(
                        "scale={width}:{height}:force_original_aspect_ratio=decrease:flags=lanczos,\
pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
                    ),
                    fps,
                    alpha_clip,
                    project.is_hdr(),
                );
                let shadow = clip
                    .mask
                    .as_ref()
                    .and_then(crate::engine::effects::mask_shadow);
                let placed = match shadow {
                    Some(shadow) if alpha_clip => {
                        graph.push(format!("{chain}[s{index}]"));
                        add_shadow(&mut graph, &format!("s{index}"), &label, shadow, width, height);
                        label.clone()
                    }
                    _ => {
                        graph.push(format!("{chain}[{label}]"));
                        label.clone()
                    }
                };
                graph.push(format!(
                    "[{placed}]setpts=PTS+{start:.6}/TB[{label}at]"
                ));
                graph.push(format!(
                    "[{top}][{label}at]overlay=0:0:format=auto:eof_action=pass:enable='between(t,{start:.6},{end:.6})'[vtop{index}]"
                ));
                top = format!("vtop{index}");
                continue;
            }
        };
        graph.push(format!(
            "{layer},setpts=PTS-STARTPTS+{start:.6}/TB[{label}]"
        ));
        graph.push(format!(
            "[{top}][{label}]overlay=0:0:eof_action=pass:enable='between(t,{start:.6},{end:.6})'[vtop{index}]"
        ));
        top = format!("vtop{index}");
    }
    // Captions: each clip that carries them gets a subtitle file built from the transcript cached
    // beside its media, and they are burned in one after another. (Captions.swift, and
    // docs/spec-engine.md §6.)
    let mut caption_filters: Vec<String> = Vec::new();
    if settings.captions {
        let style = match &project.captions {
            Some(track) => crate::engine::captions::CaptionStyleLike {
                size: track.style.size,
                y: track.style.y,
                highlight: track.style.highlight,
                text: format!(
                    "#{:02X}{:02X}{:02X}",
                    (track.style.text_color.r * 255.0) as u8,
                    (track.style.text_color.g * 255.0) as u8,
                    (track.style.text_color.b * 255.0) as u8
                ),
                highlight_colour: [
                    (track.style.highlight_color.r * 255.0) as u8,
                    (track.style.highlight_color.g * 255.0) as u8,
                    (track.style.highlight_color.b * 255.0) as u8,
                ],
                outline: track.style.outline,
            },
            None => crate::engine::captions::CaptionStyleLike::default(),
        };
        let scale = f64::from(height) / 1080.0;
        let mut index = 0;
        for clip in project.clips.iter().filter(|clip| clip.captioned == Some(true)) {
            let Some(asset) = clip.asset_id.and_then(|id| project.asset(id)) else {
                continue;
            };
            let media = PathBuf::from(asset.url());
            let Some(transcript) = crate::engine::transcribe::load_cached(&media) else {
                continue;
            };
            if transcript.words.is_empty() {
                continue;
            }
            let (clip_start, duration) = clip_within(clip, from, to);
            let clip_end = clip_start + duration;
            let ass = crate::engine::captions::to_ass_at_speed(
                &transcript.words,
                clip.start - from,
                clip.end() - from,
                clip.source_start,
                clip.speed.max(0.01),
                scale,
                &style,
            );
            let path = settings
                .path
                .with_extension(format!("captions{index}.ass"));
            caption_filters.push(crate::engine::captions::burn_filter(&path));
            aux_files.push((path, ass));
            index += 1;
        }
    }

    if !picture_labels.is_empty() || !layers.is_empty() {
        // The alpha plane has done its work by the time the picture is finished: everything under
        // it has been composited, so the last step is the format the encoder writes. A project with
        // no use for alpha keeps the plain `null` it always had.
        let flatten = if alpha { "format=yuv420p" } else { "null" };
        if caption_filters.is_empty() {
            graph.push(format!("[{top}]{flatten}[v]"));
        } else {
            graph.push(format!(
                "[{top}]{flatten},{}[v]",
                caption_filters.join(",")
            ));
        }
    }

    let mut sound_labels: Vec<String> = Vec::new();
    for index in picture_inputs..picture_inputs + sound_inputs {
        let input = &inputs[index];
        let tempo = atempo_chain(input.speed);
        // tempo drops about 15 ms at its tail each time it is used (SoundTouch's flush), so the
        // chain is padded back to the exact length before it is trimmed.
        let chain = format!(
            "[{index}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
volume={:.3}dB,{tempo}apad=whole_dur={:.6},atrim=0:{:.6},asetpts=PTS-STARTPTS[a{index}]",
            input.gain_db,
            input.duration,
            input.duration
        );
        graph.push(chain);
        sound_labels.push(format!("a{index}"));
    }
    if settings.include_audio && !sound_labels.is_empty() {
        if sound_labels.len() == 1 {
            graph.push(format!("[{}]anull[mix]", sound_labels[0]));
        } else {
            let mixed: String = sound_labels
                .iter()
                .map(|label| format!("[{label}]"))
                .collect();
            graph.push(format!(
                "{mixed}amix=inputs={}:duration=longest:dropout_transition=0,alimiter=limit=0.95[mix]",
                sound_labels.len()
            ));
        }
        // The loudness target, applied to the mix. `loudnorm` in one pass is what ffmpeg offers
        // that is closest to the BS.1770 meter and limiter the Swift exporter runs itself; the
        // measurement afterwards says how close it got. (`docs/spec-engine.md` §3.5.)
        match settings.loudness {
            Some(target) => {
                let target = target.clamp(-40.0, -5.0);
                graph.push(format!(
                    "[mix]loudnorm=I={target:.1}:TP=-1.5:LRA=11[a]"
                ));
            }
            None => graph.push("[mix]anull[a]".into()),
        }
    }

    if !graph.is_empty() {
        args.push("-filter_complex".into());
        args.push(graph.join(";"));
    }

    if !picture_labels.is_empty() || !layers.is_empty() {
        args.push("-map".into());
        args.push("[v]".into());
    }
    if settings.include_audio && !sound_labels.is_empty() {
        args.push("-map".into());
        args.push("[a]".into());
    }

    if !picture_labels.is_empty() || !layers.is_empty() {
        args.push("-c:v".into());
        args.push(settings.codec.encoder().into());
        args.push("-b:v".into());
        args.push(video_bitrate.to_string());
        args.push("-maxrate".into());
        args.push((video_bitrate * 3 / 2).to_string());
        args.push("-bufsize".into());
        args.push((video_bitrate * 3).to_string());
        args.push("-pix_fmt".into());
        args.push("yuv420p".into());
        if settings.codec == Codec::H264 {
            args.push("-profile:v".into());
            args.push("high".into());
        }
    }
    if settings.include_audio && !sound_labels.is_empty() {
        args.push("-c:a".into());
        args.push("aac".into());
        args.push("-b:a".into());
        args.push(settings.quality.audio_bitrate().to_string());
        args.push("-ar".into());
        args.push("48000".into());
        args.push("-ac".into());
        args.push("2".into());
    }
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push(settings.path.to_string_lossy().into_owned());

    Ok(Plan {
        args,
        output: settings.path.clone(),
        duration: to - from,
        aux_files,
    })
}

/// What a file's sound measures, in the units a delivery spec talks about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// Integrated loudness, LUFS.
    pub lufs: f64,
    /// True peak, dBFS.
    pub true_peak: f64,
}

/// Measures a file's integrated loudness and true peak with ffmpeg's EBU R128 filter, which is the
/// BS.1770 meter the Swift exporter implements itself (`Engine/Loudness.swift:111`).
///
/// Used after an export to report what actually landed, the way the original does
/// (`docs/spec-engine.md` §3.5).
pub fn measure_loudness(path: &Path) -> Result<Loudness, ExportError> {
    let output = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "ebur128=peak=true:framelog=quiet",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|error| ExportError::Unavailable(error.to_string()))?;
    if !output.status.success() {
        return Err(ExportError::Rejected(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .last()
                .unwrap_or("")
                .to_owned(),
        ));
    }
    let text = String::from_utf8_lossy(&output.stderr);
    parse_ebur128(&text).ok_or_else(|| ExportError::Rejected("no loudness summary".into()))
}

/// Reads the `Summary:` block `ebur128` prints at the end of its log.
fn parse_ebur128(text: &str) -> Option<Loudness> {
    let mut lufs = None;
    let mut true_peak = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("I:") {
            lufs = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<f64>().ok());
        }
        if let Some(rest) = line.strip_prefix("Peak:") {
            true_peak = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<f64>().ok());
        }
    }
    Some(Loudness {
        lufs: lufs?,
        true_peak: true_peak.unwrap_or(f64::NEG_INFINITY),
    })
}

/// Runs an export, calling `on_progress` with 0…1 as ffmpeg reports its position.///
/// ffmpeg's progress goes to stderr as `time=HH:MM:SS.xx`, which is read line by line while the
/// process runs, so a long export can show how far along it is.
pub fn run(plan: &Plan, on_progress: impl FnMut(f64)) -> Result<(), ExportError> {
    let never = std::sync::atomic::AtomicBool::new(false);
    run_cancellable(plan, &never, on_progress)
}

/// Runs an export plan while polling `cancel`; if `cancel` turns true, kills ffmpeg immediately.
pub fn run_cancellable(
    plan: &Plan,
    cancel: &std::sync::atomic::AtomicBool,
    mut on_progress: impl FnMut(f64),
) -> Result<(), ExportError> {
    use std::sync::atomic::Ordering;
    for (path, contents) in &plan.aux_files {
        std::fs::write(path, contents)
            .map_err(|error| ExportError::Unavailable(error.to_string()))?;
    }
    let mut child = Command::new(ffmpeg())
        .args(&plan.args)
        .args(["-progress", "pipe:1", "-nostats"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ExportError::Unavailable(error.to_string()))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Some(stdout) = stdout {
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&plan.output);
                return Err(ExportError::Rejected("cancelled".to_owned()));
            }
            if let Some(rest) = line.strip_prefix("out_time_ms=") {
                if let Ok(micros) = rest.trim().parse::<f64>() {
                    let seconds = micros / 1_000_000.0;
                    let fraction = if plan.duration > 0.0 {
                        (seconds / plan.duration).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    on_progress(fraction);
                }
            }
        }
    }

    let status = child
        .wait()
        .map_err(|error| ExportError::Unavailable(error.to_string()))?;
    if status.success() {
        on_progress(1.0);
        return Ok(());
    }

    let mut why = String::new();
    if let Some(stderr) = stderr {
        use std::io::Read;
        let mut reader = std::io::BufReader::new(stderr);
        let mut text = String::new();
        let _ = reader.read_to_string(&mut text);
        why = text.lines().last().unwrap_or("").to_owned();
    }
    Err(ExportError::Rejected(if why.is_empty() {
        format!("exit status {status}")
    } else {
        why
    }))
}

/// Switches a planned software H.264/HEVC codec argument to NVIDIA NVENC hardware encoding.
pub fn enable_nvenc(plan: &mut Plan) {
    for arg in &mut plan.args {
        if arg == "libx264" {
            *arg = "h264_nvenc".to_owned();
        } else if arg == "libx265" {
            *arg = "hevc_nvenc".to_owned();
        }
    }
}

/// Exports the timeline's mixed audio track to a 48 kHz 16-bit stereo WAV file.
pub fn export_wav(project: &Project, output: &Path) -> Result<(), ExportError> {
    let settings = Settings::for_project(project, output);
    let mut plan = plan(project, &settings)?;
    let audio_map = plan
        .args
        .windows(2)
        .find(|w| w[0] == "-map" && (w[1] == "[aout]" || w[1].ends_with(":a") || w[1].ends_with(":a]")))
        .map(|w| w[1].clone())
        .ok_or_else(|| ExportError::Rejected("project has no audible audio track".to_owned()))?;
    if let Some(pos) = plan.args.iter().position(|a| a == "-map") {
        let mut keep = plan.args[..pos].to_vec();
        keep.extend([
            "-map".to_owned(),
            audio_map,
            "-vn".to_owned(),
            "-acodec".to_owned(),
            "pcm_s16le".to_owned(),
            "-ar".to_owned(),
            "48000".to_owned(),
            "-ac".to_owned(),
            "2".to_owned(),
            "-y".to_owned(),
            output.to_string_lossy().into_owned(),
        ]);
        plan.args = keep;
    }
    run(&plan, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, MediaAsset, MediaKind, Uuid};

    fn project_with_one_shot() -> (Project, PathBuf) {
        let mut project = Project::default();
        let path = PathBuf::from("C:/media/clip.mp4");
        let asset = MediaAsset {
            id: Uuid::new(),
            path: path.to_string_lossy().into_owned(),
            relative_path: None,
            playable_path: None,
            name: "clip".into(),
            kind: MediaKind::Video,
            duration: 4.0,
            width: 640,
            height: 360,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        };
        let track = project.video_tracks[0].id;
        let mut clip = Clip::new(track, ClipKind::Video, 0.0, 4.0);
        clip.asset_id = Some(asset.id);
        project.clips.push(clip);
        // The same file's sound, on a track of its own, so the graph has an audio branch too.
        let audio_track = project.audio_tracks[0].id;
        let mut sound = Clip::new(audio_track, ClipKind::Audio, 0.0, 4.0);
        sound.asset_id = Some(asset.id);
        project.clips.push(sound);
        project.assets.push(asset);
        (project, path)
    }

    #[test]
    fn the_bitrate_follows_the_design() {
        // 1920×1080 at 30 fps, bpp 0.2: 12 441 600 bits a second.
        let quality = Quality::High;
        let rate =
            (1920.0 * 1080.0 * 30.0 * quality.bpp() * Codec::H264.bitrate_factor()).round() as u64;
        assert_eq!(rate, 12_441_600);
        assert_eq!(Codec::Hevc.bitrate_factor(), 0.62);
        assert_eq!(Quality::Web.audio_bitrate(), 160_000);
    }

    #[test]
    fn shapes_come_out_even() {
        assert_eq!(Shape::Original.size(1921, 1081, None), (1920, 1080));
        assert_eq!(Shape::Vertical.size(1920, 1080, None), (1080, 1920));
        assert_eq!(Shape::Square.size(1920, 1080, Some(720)), (720, 720));
    }

    #[test]
    fn an_empty_timeline_is_not_exported() {
        let project = Project::default();
        let settings = Settings::for_project(&project, "out.mp4");
        assert!(matches!(plan(&project, &settings), Err(ExportError::Empty)));
    }

    #[test]
    fn a_missing_file_is_reported() {
        let (project, _) = project_with_one_shot();
        let settings = Settings::for_project(&project, "out.mp4");
        // The path in the fixture does not exist, so planning refuses it.
        assert!(matches!(plan(&project, &settings), Err(ExportError::Missing(_))));
    }

    #[test]
    fn the_command_names_the_filters_it_needs() {
        let (project, path) = project_with_one_shot();
        // Point the asset at this test binary, which exists and is not media — planning only
        // checks that the file is there.
        let here = std::env::current_exe().unwrap();
        let mut project = project;
        project.assets[0].path = here.to_string_lossy().into_owned();
        // A fade in, so the graph has one to build.
        project.clips[0].fade_in = 0.5;
        let settings = Settings::for_project(&project, "out.mp4");
        let plan = plan(&project, &settings).expect("a plan");
        let command = plan.command();
        assert!(command.contains("filter_complex"));
        assert!(command.contains("scale=1920:1080"));
        assert!(command.contains("fade=t=in"));
        assert!(command.contains("libx264"));
        assert!(command.contains("aac"));
        assert!(command.contains(&here.to_string_lossy().to_string()));
        let _ = path;
    }

    /// The shape a keyed overlay makes: a picture on the bottom track, a green-screen picture on the
    /// track above it, and the bottom picture's sound. Both assets point at this test binary, which
    /// exists, so planning gets as far as the graph.
    fn project_with_a_green_screen_overlay() -> Project {
        let here = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let mut project = Project::default();
        let asset = MediaAsset {
            id: Uuid::new(),
            path: here,
            relative_path: None,
            playable_path: None,
            name: "clip".into(),
            kind: MediaKind::Video,
            duration: 4.0,
            width: 640,
            height: 360,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        };
        let bottom = project.video_tracks[0].id;
        let mut under = Clip::new(bottom, ClipKind::Video, 0.0, 4.0);
        under.asset_id = Some(asset.id);
        project.clips.push(under);
        let above = project.video_tracks[1].id;
        let mut over = Clip::new(above, ClipKind::Video, 0.0, 2.0);
        over.asset_id = Some(asset.id);
        over.green_screen = Some(crate::model::ChromaKey {
            on: true,
            blue: false,
            threshold: 40.0,
            feather: 10.0,
        });
        project.clips.push(over);
        project.assets.push(asset);
        project
    }

    #[test]
    fn a_project_with_no_alpha_effects_keeps_the_plain_graph() {
        // The regression baseline, at the level of the command: a project that has no use for alpha
        // gets exactly the graph it always did — no plane, no overlay, no flattening.
        let (mut project, _) = project_with_one_shot();
        project.assets[0].path = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let settings = Settings::for_project(&project, "out.mp4");
        let command = plan(&project, &settings).expect("a plan").command();
        for absent in ["yuva420p", "colorkey", "geq", "gblur", "overlay", "format=yuv420p[v]"] {
            assert!(!command.contains(absent), "{absent} in {command}");
        }
        assert!(command.contains("[v0]null[vbase]"), "{command}");
        assert!(command.contains("[vbase]null[v]"), "{command}");
        assert!(command.contains("-pix_fmt yuv420p"), "{command}");
    }

    #[test]
    fn a_green_screen_is_composited_over_the_track_below() {
        let project = project_with_a_green_screen_overlay();
        let settings = Settings::for_project(&project, "out.mp4");
        let plan = plan(&project, &settings).expect("a plan");
        let command = plan.command();
        // The keying clip carries the plane and the key, and is laid over the picture with an
        // overlay that reads alpha; the flattened result is what the encoder gets.
        assert!(command.contains("format=yuva420p"), "{command}");
        assert!(command.contains("colorkey=color=green"), "{command}");
        assert!(
            command.contains("overlay=0:0:format=auto:eof_action=pass"),
            "{command}"
        );
        assert!(command.contains("format=yuv420p[v]"), "{command}");
        // Both pictures are opened before the graph names them: the upper track's clip used to be
        // added to the input list after the command line had already been written.
        assert_eq!(command.matches(" -i ").count(), 2, "{command}");
        // One input per file, and the graph names those two.
        assert!(!command.contains("[2:v]"), "{command}");
    }

    #[test]
    fn a_feathered_mask_builds_the_alpha_base() {
        // A bottom-track clip with a feathered mask: the track is laid on a black canvas with one
        // overlay per clip, so what the mask drops is transparent instead of painted black.
        let (mut project, _) = project_with_one_shot();
        project.assets[0].path = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut mask = crate::model::ClipMask::default();
        mask.feather = 30.0;
        project.clips[0].mask = Some(mask);
        let settings = Settings::for_project(&project, "out.mp4");
        let command = plan(&project, &settings).expect("a plan").command();
        assert!(command.contains("color=c=black"), "{command}");
        assert!(command.contains("geq=lum='p(X,Y)':a='"), "{command}");
        assert!(!command.contains("drawbox"), "{command}");
        assert!(command.contains("[vb0][p0]overlay"), "{command}");
        assert!(command.contains("format=yuv420p[v]"), "{command}");
    }

    #[test]
    fn a_mask_shadow_is_drawn_from_the_clips_own_alpha() {
        let (mut project, _) = project_with_one_shot();
        project.assets[0].path = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut mask = crate::model::ClipMask::default();
        mask.shadow = Some(60.0);
        project.clips[0].mask = Some(mask);
        let settings = Settings::for_project(&project, "out.mp4");
        let command = plan(&project, &settings).expect("a plan").command();
        assert!(command.contains("split[v0fg][v0cut]"), "{command}");
        assert!(
            command.contains("colorchannelmixer=rr=0:gg=0:bb=0:aa=0.4800"),
            "{command}"
        );
        assert!(command.contains("gblur=sigma="), "{command}");
        // 12.4 points on a 1080 frame at 1080: a drop of 12 pixels, padded and cropped back.
        assert!(command.contains("pad=1932:1092:12:12"), "{command}");
        assert!(command.contains("[v0drop][v0fg]overlay"), "{command}");
    }
}
