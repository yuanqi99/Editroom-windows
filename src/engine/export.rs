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
    /// Whether this input is a still image (`ClipKind::Image`), requiring `-loop 1` in FFmpeg.
    pub is_image: bool,
    /// The colour grade and levels applied to this picture, if any.
    pub grade: Option<crate::model::ColorGrade>,
    pub levels: Option<crate::model::LevelsAdjust>,
    /// The clip's own effects (hue/saturation, mask) and sound effects, already turned into
    /// filter chains by engine::effects.
    pub effects: String,
    pub sound_effects: String,
    /// Offset on the exported timeline (seconds relative to export `from`), for audio `adelay`
    /// and gap-preserving video placement.
    pub timeline_offset: f64,
    /// Fade curve names for FFmpeg `afade`/`fade`.
    pub fade_in_curve: crate::model::FadeCurve,
    pub fade_out_curve: crate::model::FadeCurve,
    /// Reverse playback (`clip.reversed`) and freeze-frame hold (`clip.is_freeze()`).
    pub reversed: bool,
    pub freeze: bool,
    /// Whether the source media file itself is HDR (PQ/HLG/BT.2020), for HDR->SDR tone mapping (`EN-051`).
    pub src_hdr: bool,
    /// Optional picture transform (scale + normalized x/y offset + optional ZoomMove/AxisMove).
    pub transform: Option<crate::model::ClipTransform>,
    /// Optional four-point speed ramp in source seconds (`EN-049`).
    pub ramp: Option<crate::model::SpeedRamp>,
    /// Export-relative `(start_s, end_s, duck_db)` intervals where this audio track ducks under speech.
    pub duck_intervals: Vec<(f64, f64, f64)>,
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
/// For reversed clips (`source_start` counted from asset tail), maps back to the forward file span
/// that will then be reversed by `reverse` / `areverse`.
fn clip_within(
    project: &Project,
    clip: &crate::model::Clip,
    from: f64,
    to: f64,
) -> (f64, f64) {
    let start = clip.start.max(from);
    let end = clip.end().min(to);
    let duration = (end - start).max(0.0);
    let speed = clip.speed.max(0.01);
    let into = ((start - clip.start) * speed).max(0.0);
    if clip.reversed.unwrap_or(false)
        && let Some(asset) = clip.asset_id.and_then(|id| project.asset(id))
        && asset.duration > 0.0
    {
        let span = duration * speed;
        let forward_end = (asset.duration - (clip.source_start + into)).clamp(0.0, asset.duration);
        let forward_start = (forward_end - span).max(0.0);
        return (forward_start, duration);
    }
    (clip.source_start + into, duration)
}

/// Maps `FadeCurve` to FFmpeg `afade` curve name.
fn afade_curve(curve: crate::model::FadeCurve) -> &'static str {
    match curve {
        crate::model::FadeCurve::Linear => "tri",
        crate::model::FadeCurve::EaseIn => "qsin",
        crate::model::FadeCurve::EaseOut => "esin",
        crate::model::FadeCurve::Smooth => "hsin",
    }
}

/// Builds an FFmpeg zoom/pan filter for a non-identity `ClipTransform` on a `width×height` frame.
/// Supports both static transforms (`scale+pad+crop`) and animated `ZoomMove` (`zoompan`, `EN-047`).
fn transform_filter(
    transform: crate::model::ClipTransform,
    width: u32,
    height: u32,
    fps: f64,
    alpha: bool,
) -> String {
    if transform.is_identity() {
        return String::new();
    }
    if transform.zoom.is_some() || transform.x_move.is_some() || transform.y_move.is_some() {
        let ramp_expr = |mode: crate::model::ZoomMode,
                         p1: f64,
                         p2: f64,
                         p3: f64,
                         p4: f64,
                         from_v: f64,
                         to_v: f64,
                         smooth: bool|
         -> String {
            let delta = to_v - from_v;
            let ease = |u: String| {
                if smooth {
                    format!("(({u})*({u})*(3-2*({u})))")
                } else {
                    u
                }
            };
            match mode {
                crate::model::ZoomMode::ZoomIn => {
                    let d = (p2 - p1).max(0.01);
                    let k = ease(format!("(it-{p1:.4})/{d:.4}"));
                    format!("if(lte(it,{p1:.4}),{from_v:.4},if(gte(it,{p2:.4}),{to_v:.4},{from_v:.4}+{delta:.4}*{k}))")
                }
                crate::model::ZoomMode::ZoomOut => {
                    let d = (p4 - p3).max(0.01);
                    let k = ease(format!("(it-{p3:.4})/{d:.4}"));
                    format!("if(lte(it,{p3:.4}),{to_v:.4},if(gte(it,{p4:.4}),{from_v:.4},{to_v:.4}-{delta:.4}*{k}))")
                }
                crate::model::ZoomMode::InOut => {
                    let d1 = (p2 - p1).max(0.01);
                    let d2 = (p4 - p3).max(0.01);
                    let k1 = ease(format!("(it-{p1:.4})/{d1:.4}"));
                    let k2 = ease(format!("(it-{p3:.4})/{d2:.4}"));
                    format!(
                        "if(lte(it,{p1:.4}),{from_v:.4},if(lt(it,{p2:.4}),{from_v:.4}+{delta:.4}*{k1},if(lte(it,{p3:.4}),{to_v:.4},if(lt(it,{p4:.4}),{to_v:.4}-{delta:.4}*{k2},{from_v:.4}))))"
                    )
                }
            }
        };
        let z_expr = if let Some(z) = transform.zoom {
            let from_s = z.from.unwrap_or(1.0).clamp(1.0, 10.0);
            let to_s = transform.scale.clamp(1.0, 10.0);
            ramp_expr(z.mode, z.p1, z.p2, z.p3, z.p4, from_s, to_s, z.smooth)
        } else {
            format!("{:.4}", transform.scale.clamp(1.05, 10.0))
        };
        let cx_expr = if let Some(xm) = transform.x_move {
            let from_cx = (0.5 - xm.from).clamp(0.0, 1.0);
            let to_cx = (0.5 - transform.x).clamp(0.0, 1.0);
            ramp_expr(xm.mode, xm.p1, xm.p2, xm.p3, xm.p4, from_cx, to_cx, xm.smooth)
        } else {
            format!("{:.4}", (0.5 - transform.x).clamp(0.0, 1.0))
        };
        let cy_expr = if let Some(ym) = transform.y_move {
            let from_cy = (0.5 - ym.from).clamp(0.0, 1.0);
            let to_cy = (0.5 - transform.y).clamp(0.0, 1.0);
            ramp_expr(ym.mode, ym.p1, ym.p2, ym.p3, ym.p4, from_cy, to_cy, ym.smooth)
        } else {
            format!("{:.4}", (0.5 - transform.y).clamp(0.0, 1.0))
        };
        return format!(
            "zoompan=z='{z_expr}':x='(iw-iw/zoom)*({cx_expr})':y='(ih-ih/zoom)*({cy_expr})':d=1:s={width}x{height}:fps={fps:.4}"
        );
    }
    let s = transform.scale.clamp(0.05, 10.0);
    let sw = (((f64::from(width) * s).round() as i64).max(2) & !1) as i64;
    let sh = (((f64::from(height) * s).round() as i64).max(2) & !1) as i64;
    let w = i64::from(width);
    let h = i64::from(height);
    let dx = (transform.x * f64::from(width)).round() as i64;
    let dy = (transform.y * f64::from(height)).round() as i64;
    let pad_color = if alpha { "black@0.0" } else { "black" };
    let margin_x = dx.abs() + (w - sw).max(0) + 2;
    let margin_y = dy.abs() + (h - sh).max(0) + 2;
    let pw = ((sw + margin_x * 2) + 1) & !1;
    let ph = ((sh + margin_y * 2) + 1) & !1;
    let place_x = (pw - sw) / 2 + dx;
    let place_y = (ph - sh) / 2 + dy;
    let crop_x = (pw - w) / 2;
    let crop_y = (ph - h) / 2;
    format!(
        "scale={sw}:{sh}:flags=lanczos,pad={pw}:{ph}:{place_x}:{place_y}:color={pad_color},crop={w}:{h}:{crop_x}:{crop_y}"
    )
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
/// Resolves a title's `font_name` and `bold` weight to a real Windows/Linux font path for FFmpeg `drawtext`.
fn font_file_for(font_name: &str, bold: bool) -> String {
    if cfg!(windows) {
        let lower = font_name.trim().to_ascii_lowercase();
        let file = match (lower.as_str(), bold) {
            ("simhei" | "黑体", _) => "simhei.ttf",
            ("simsun" | "宋体", _) => "simsun.ttc",
            ("kaiti" | "楷体", _) => "simkai.ttf",
            ("arial", true) => "arialbd.ttf",
            ("arial", false) => "arial.ttf",
            ("georgia", true) => "georgiab.ttf",
            ("georgia", false) => "georgia.ttf",
            ("consolas", true) => "consolab.ttf",
            ("consolas", false) => "consola.ttf",
            ("impact", _) => "impact.ttf",
            (_, true) => "msyhbd.ttc",
            (_, false) => "msyh.ttc",
        };
        let full = std::path::Path::new(r"C:\Windows\Fonts").join(file);
        if full.exists() {
            return format!("C\\:/Windows/Fonts/{file}");
        }
        r"C\:/Windows/Fonts/msyh.ttc".to_owned()
    } else if bold {
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".to_owned()
    } else {
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".to_owned()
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
    width: u32,
    height: u32,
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
    // Colour first, on the full-resolution picture, then effects, transform, and timing.
    let colour = crate::engine::grade::picture_chain(
        input.grade.as_ref(),
        input.levels.as_ref(),
        input.src_hdr,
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
    if let Some(t) = input.transform {
        let tf = transform_filter(t, width, height, fps, alpha);
        if !tf.is_empty() {
            chain.push(',');
            chain.push_str(&tf);
        }
    }
    if input.freeze {
        chain.push_str(&format!(
            ",trim=start_frame=0:end_frame=1,tpad=stop_mode=clone:stop_duration={:.6},setpts=PTS-STARTPTS,trim=0:{:.6}",
            input.duration, input.duration
        ));
    } else if let Some(ramp) = input.ramp {
        // Multi-segment speed ramp curve (`EN-049`), rebased to this input's `-ss` start.
        let shifted = crate::model::SpeedRamp {
            in_from: (ramp.in_from - input.source_start).max(0.0),
            in_to: (ramp.in_to - input.source_start).max(0.0),
            out_from: (ramp.out_from - input.source_start).max(0.0),
            out_to: (ramp.out_to - input.source_start).max(0.0),
            ..ramp
        };
        let footage = crate::mcp::retime::source_length(clip).max(input.duration * input.speed).max(0.05);
        let segs = crate::engine::ramp::segments(&shifted, input.speed, 0.0, footage);
        if segs.len() > 1 {
            let pre = format!("rvp{index}");
            let fan: String = (0..segs.len()).map(|i| format!("[rv{index}_{i}]")).collect();
            let mut sub = vec![format!("{chain}[{pre}];[{pre}]split={}{fan}", segs.len())];
            for (i, seg) in segs.iter().enumerate() {
                let sp = seg.speed.clamp(0.05, 100.0);
                sub.push(format!(
                    "[rv{index}_{i}]trim=start={:.6}:end={:.6},setpts=(PTS-STARTPTS)/{sp:.6}[rvs{index}_{i}]",
                    seg.source_start, seg.source_end
                ));
            }
            let joined: String = (0..segs.len()).map(|i| format!("[rvs{index}_{i}]")).collect();
            sub.push(format!(
                "{joined}concat=n={}:v=1:a=0,fps={fps:.6},trim=0:{:.6},setpts=PTS-STARTPTS",
                segs.len(),
                input.duration
            ));
            chain = sub.join(";");
        } else {
            let sp = segs.first().map(|s| s.speed).unwrap_or(input.speed).clamp(0.05, 100.0);
            chain.push_str(&format!(",setpts=(PTS-STARTPTS)/{sp:.6},trim=0:{:.6}", input.duration));
        }
        if input.reversed {
            chain.push_str(",reverse,setpts=PTS-STARTPTS");
        }
    } else {
        if (input.speed - 1.0).abs() > 1e-6 {
            // Faster means fewer output frames for the same source: divide the timestamps.
            chain.push_str(&format!(",setpts=(PTS-STARTPTS)/{:.6}", input.speed));
        } else {
            chain.push_str(",setpts=PTS-STARTPTS");
        }
        chain.push_str(&format!(",trim=0:{:.6}", input.duration));
        if input.reversed {
            chain.push_str(",reverse,setpts=PTS-STARTPTS");
        }
    }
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

    // The clips that fall inside the range: skip hidden video tracks (`EN-047`) and muted/non-solo
    // audio tracks (`EN-046`).
    let in_range = |start: f64, end: f64| end > from + 1e-9 && start < to - 1e-9;
    let is_track_visible = |track_id: crate::model::Uuid| {
        project
            .track(track_id)
            .is_none_or(|track| !track.hidden)
    };
    let bottom = project
        .video_tracks
        .iter()
        .find(|track| !track.hidden)
        .map(|track| track.id);

    let mut pictures: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| {
            matches!(clip.kind, ClipKind::Video | ClipKind::Image)
                && Some(clip.track_id) == bottom
                && is_track_visible(clip.track_id)
                && in_range(clip.start, clip.end())
        })
        .collect();
    pictures.sort_by(|a, b| a.start.total_cmp(&b.start));

    // Titles and solids, and anything on a visible video track above the bottom one, are layers.
    let mut layers: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| {
            if !is_track_visible(clip.track_id) {
                return false;
            }
            let track_index = project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id);
            let is_layer_kind = matches!(clip.kind, ClipKind::Text | ClipKind::Solid);
            let above_bottom = Some(clip.track_id) != bottom && track_index.is_some();
            (is_layer_kind || above_bottom) && in_range(clip.start, clip.end())
        })
        .collect();
    let rank = |clip: &crate::model::Clip| {
        project
            .video_tracks
            .iter()
            .position(|track| track.id == clip.track_id)
            .unwrap_or(0)
    };
    layers.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.start.total_cmp(&b.start)));

    let any_solo = project.any_solo();
    let mut sounds: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|clip| {
            if !in_range(clip.start, clip.end()) {
                return false;
            }
            if clip.kind == ClipKind::Audio {
                return project
                    .track(clip.track_id)
                    .is_none_or(|track| track.is_audible(any_solo));
            }
            // Also include embedded audio from un-detached Video clips (`audio.rs:524-545`),
            // matching live playback so non-separated videos never export silently.
            if clip.kind == ClipKind::Video
                && !clip.is_freeze()
                && !crate::model::edit::video_audio_separated(project, clip)
                && clip
                    .asset_id
                    .and_then(|id| project.asset(id))
                    .is_some_and(|a| a.has_audio)
            {
                return !any_solo
                    && project
                        .track(clip.track_id)
                        .is_none_or(|track| !track.hidden && !track.muted);
            }
            false
        })
        .collect();
    sounds.sort_by(|a, b| a.start.total_cmp(&b.start));

    if pictures.is_empty() && sounds.is_empty() && layers.is_empty() {
        return Err(ExportError::Empty);
    }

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
        let (source_start, duration) = clip_within(project, clip, from, to);
        let src_hdr = crate::engine::probe::is_hdr(&path);
        inputs.push(Input {
            path,
            source_start,
            duration,
            speed: clip.speed.max(0.01),
            gain_db: clip.gain_db,
            fade_in: clip.fade_in.min(duration),
            fade_out: clip.fade_out.min(duration),
            video: true,
            is_image: clip.kind == ClipKind::Image,
            grade: clip.grade.clone(),
            levels: clip.levels,
            effects: crate::engine::effects::video_chain(clip),
            sound_effects: crate::engine::effects::audio_chain(clip),
            timeline_offset: (clip.start - from).max(0.0),
            fade_in_curve: clip.in_curve(),
            fade_out_curve: clip.out_curve(),
            reversed: clip.reversed.unwrap_or(false),
            freeze: clip.is_freeze(),
            src_hdr,
            transform: clip.transform,
            ramp: clip.ramp,
            duck_intervals: Vec::new(),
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
        let (source_start, duration) = clip_within(project, clip, from, to);
        let track_gain = project
            .track(clip.track_id)
            .map(|t| t.gain_db)
            .unwrap_or(0.0);
        let duck_intervals: Vec<(f64, f64, f64)> = project
            .track(clip.track_id)
            .and_then(|t| t.duck_under.map(|voice_tid| (voice_tid, t.duck_db)))
            .map(|(voice_tid, duck_db)| {
                project
                    .clips
                    .iter()
                    .filter(|c| c.track_id == voice_tid && in_range(c.start, c.end()))
                    .map(|c| ((c.start - from).max(0.0), (c.end() - from).min(to - from), duck_db))
                    .filter(|(a, b, _)| b > a)
                    .collect()
            })
            .unwrap_or_default();
        // Automatic equal-power audio crossfade when this audio clip (or its linked video clip)
        // participates in an incoming or outgoing transition (`Exporter.swift:audioCrossfade`).
        let mut eff_fade_in = clip.fade_in.min(duration);
        let mut eff_fade_out = clip.fade_out.min(duration);
        let mut eff_in_curve = clip.in_curve();
        let mut eff_out_curve = clip.out_curve();
        let trans_in_dur = clip
            .transition_in
            .map(|t| t.duration)
            .or_else(|| {
                let lid = clip.link_id?;
                project
                    .clips
                    .iter()
                    .find(|v| v.id != clip.id && v.link_id == Some(lid))
                    .and_then(|v| v.transition_in.map(|t| t.duration))
            })
            .unwrap_or(0.0);
        if trans_in_dur > 0.05 && eff_fade_in < trans_in_dur * 0.5 {
            eff_fade_in = (trans_in_dur * 0.5).min(duration * 0.5);
            eff_in_curve = crate::model::FadeCurve::Smooth;
        }
        // Check if the abutting next clip on the same track (or its linked video) has a transition_in.
        let clip_end = clip.end();
        let next_trans_dur = project
            .clips
            .iter()
            .filter(|other| {
                other.id != clip.id
                    && other.track_id == clip.track_id
                    && (other.start - clip_end).abs() < 0.08
            })
            .filter_map(|other| {
                other.transition_in.map(|t| t.duration).or_else(|| {
                    let lid = other.link_id?;
                    project
                        .clips
                        .iter()
                        .find(|v| v.id != other.id && v.link_id == Some(lid))
                        .and_then(|v| v.transition_in.map(|t| t.duration))
                })
            })
            .fold(0.0_f64, f64::max);
        if next_trans_dur > 0.05 && eff_fade_out < next_trans_dur * 0.5 {
            eff_fade_out = (next_trans_dur * 0.5).min(duration * 0.5);
            eff_out_curve = crate::model::FadeCurve::Smooth;
        }
        inputs.push(Input {
            path,
            source_start,
            duration,
            speed: clip.speed.max(0.01),
            gain_db: clip.gain_db + track_gain,
            fade_in: eff_fade_in,
            fade_out: eff_fade_out,
            video: false,
            is_image: false,
            grade: None,
            levels: None,
            effects: String::new(),
            sound_effects: crate::engine::effects::audio_chain(clip),
            timeline_offset: (clip.start - from).max(0.0),
            fade_in_curve: eff_in_curve,
            fade_out_curve: eff_out_curve,
            reversed: clip.reversed.unwrap_or(false),
            freeze: false,
            src_hdr: false,
            transform: None,
            ramp: clip.ramp,
            duck_intervals,
        });
    }
    let sound_inputs = inputs.len() - picture_inputs;

    let mut upper: Vec<(&crate::model::Clip, usize)> = Vec::new();
    for clip in layers.iter().filter(|clip| is_picture(clip)) {
        let Some(asset) = clip.asset_id.and_then(|id| project.asset(id)) else {
            continue;
        };
        let path = PathBuf::from(asset.url());
        if !path.exists() {
            continue;
        }
        let (source_start, duration) = clip_within(project, clip, from, to);
        let src_hdr = crate::engine::probe::is_hdr(&path);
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
            is_image: clip.kind == ClipKind::Image,
            grade: clip.grade.clone(),
            levels: clip.levels,
            effects: crate::engine::effects::video_chain(clip),
            sound_effects: crate::engine::effects::audio_chain(clip),
            timeline_offset: (clip.start - from).max(0.0),
            fade_in_curve: clip.in_curve(),
            fade_out_curve: clip.out_curve(),
            reversed: clip.reversed.unwrap_or(false),
            freeze: clip.is_freeze(),
            src_hdr,
            transform: clip.transform,
            ramp: clip.ramp,
            duck_intervals: Vec::new(),
        });
    }

    // Whether the picture needs an alpha plane at all. A green screen, a feathered or rounded mask
    // or a mask shadow can only land there; a mask on a clip that lies *over* another picture needs
    // one too, or the black outside its window would cover the track below instead of showing it.
    // Everything else keeps the plain graph, byte for byte.
    let alpha_for = |clip: &crate::model::Clip, overlay: bool| {
        crate::engine::effects::needs_alpha(clip)
            || clip.drop_shadow.is_some_and(|s| s.on && s.opacity > 1e-4)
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
        if input.is_image {
            args.push("-loop".into());
            args.push("1".into());
            args.push("-t".into());
            args.push(format!("{:.6}", input.duration.max(0.05)));
        } else {
            args.push("-ss".into());
            args.push(format!("{:.6}", input.source_start.max(0.0)));
            args.push("-t".into());
            // The clip plays duration seconds of timeline from duration * speed seconds of source.
            args.push(format!("{:.6}", (input.duration.max(0.0) * input.speed).max(0.0)));
        }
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
        let chain = picture_chain(
            input,
            index,
            clip,
            &geometry,
            width,
            height,
            fps,
            alpha_clip,
            project.is_hdr(),
        );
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
        let has_v1_gaps = {
            let mut expect = 0.0_f64;
            let mut gap = false;
            for index in 0..pictures.len() {
                let start = inputs[index].timeline_offset;
                if start > expect + 0.02 {
                    gap = true;
                    break;
                }
                expect = expect.max(start + inputs[index].duration);
            }
            gap
        };
        if bottom_alpha || has_v1_gaps {
            graph.push(format!(
                "color=c=black:s={width}x{height}:r={fps:.6}:d={total:.6}[vb0]",
                total = to - from
            ));
            let mut acc = "vb0".to_string();
            let mut previous = 0.0_f64;
            for (index, clip) in pictures.iter().enumerate() {
                let played = inputs[index].duration;
                let transition = clip.transition_in.map_or(0.0, |transition| {
                    transition
                        .duration
                        .clamp(0.0, (previous * 0.5).min(played * 0.5))
                });
                let start = inputs[index].timeline_offset;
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
                let tr = clip.transform.unwrap_or_default();
                let t_scale = if tr.scale > 0.0 { tr.scale } else { 1.0 };
                let size = (style.size * t_scale / 1080.0 * f64::from(height)).max(1.0);
                let colour = format!(
                    "0x{:02X}{:02X}{:02X}@{:.3}",
                    (style.color.r * 255.0).round() as u8,
                    (style.color.g * 255.0).round() as u8,
                    (style.color.b * 255.0).round() as u8,
                    style.color.a.clamp(0.0, 1.0)
                );
                let (bx, by) = (
                    (style.x + tr.x).clamp(0.0, 1.0),
                    (style.y + tr.y).clamp(0.0, 1.0),
                );
                let mut draw = format!(
                    "color=c=black@0.0:s={width}x{height}:r={fps:.6}:d={:.6},format=yuva420p,\
drawtext=text='{text}':fontfile='{font}':fontsize={size:.2}:fontcolor={colour}:\
x=(w-text_w)*{bx:.6}:y=(h-text_h)*{by:.6}",
                    to - from,
                    text = drawtext_escape(&style.string),
                    font = font_file_for(&style.font_name, style.bold),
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
                if let Some(sh) = style.shadow.filter(|s| s.on) {
                    let dist = (sh.distance / 1080.0 * f64::from(height)).round().max(1.0);
                    draw.push_str(&format!(
                        ":shadowcolor=0x{:02X}{:02X}{:02X}@{:.3}:shadowx={dist:.0}:shadowy={dist:.0}",
                        (sh.color.r * 255.0) as u8,
                        (sh.color.g * 255.0) as u8,
                        (sh.color.b * 255.0) as u8,
                        sh.opacity.clamp(0.0, 1.0),
                    ));
                }
                draw
            }
            ClipKind::Solid => {
                let mut solid = format!(
                    "color=c=0x{:02X}{:02X}{:02X}@{:.3}:s={width}x{height}:r={fps:.6}:d={:.6},format=yuva420p",
                    (clip.color.r * 255.0).round() as u8,
                    (clip.color.g * 255.0).round() as u8,
                    (clip.color.b * 255.0).round() as u8,
                    clip.color.a.clamp(0.0, 1.0),
                    to - from
                );
                if let Some(t) = clip.transform {
                    let tf = transform_filter(t, width, height, fps, true);
                    if !tf.is_empty() {
                        solid.push(',');
                        solid.push_str(&tf);
                    }
                }
                solid
            }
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
                    width,
                    height,
                    fps,
                    alpha_clip,
                    project.is_hdr(),
                );
                let shadow = clip
                    .mask
                    .as_ref()
                    .and_then(crate::engine::effects::mask_shadow)
                    .or_else(|| {
                        clip.drop_shadow
                            .filter(|s| s.on && s.opacity > 1e-4)
                            .map(|s| (s.opacity.clamp(0.0, 1.0), s.blur.max(0.0), s.distance.max(0.0)))
                    });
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
        let mut layer_chain = layer;
        let lay_dur = (end - start).max(0.01);
        if clip.fade_in > 1e-4 {
            let fi = clip.fade_in.min(lay_dur);
            layer_chain.push_str(&format!(",fade=t=in:st=0:d={fi:.6}:alpha=1"));
        }
        if clip.fade_out > 1e-4 {
            let fo = clip.fade_out.min(lay_dur);
            let st = (lay_dur - fo).max(0.0);
            layer_chain.push_str(&format!(",fade=t=out:st={st:.6}:d={fo:.6}:alpha=1"));
        }
        graph.push(format!(
            "{layer_chain},setpts=PTS-STARTPTS+{start:.6}/TB[{label}]"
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
                outline_colour: [
                    (track.style.outline_color.r * 255.0) as u8,
                    (track.style.outline_color.g * 255.0) as u8,
                    (track.style.outline_color.b * 255.0) as u8,
                ],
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
            let mut blocks = crate::engine::captions::blocks_with_fixes(
                &transcript.words,
                project.caption_fixes_for(asset.id),
                clip.start,
                clip.end(),
                clip.source_start,
                clip.speed,
            );
            blocks.retain(|block| block.end > from && block.start < to);
            for block in &mut blocks {
                block.start = block.start.max(from) - from;
                block.end = block.end.min(to) - from;
                for word in &mut block.words {
                    word.start = word.start.clamp(from, to) - from;
                    word.end = word.end.clamp(from, to) - from;
                }
            }
            if blocks.is_empty() {
                continue;
            }
            let ass = crate::engine::captions::ass_for_blocks(&blocks, scale, &style);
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
        let mut extras = String::new();
        if input.reversed {
            extras.push_str(",areverse");
        }
        if !input.sound_effects.is_empty() {
            extras.push(',');
            extras.push_str(&input.sound_effects);
        }
        if input.fade_in > 1e-4 {
            extras.push_str(&format!(
                ",afade=t=in:st=0:d={:.6}:curve={}",
                input.fade_in,
                afade_curve(input.fade_in_curve)
            ));
        }
        if input.fade_out > 1e-4 {
            let fade_out_start = (input.duration - input.fade_out).max(0.0);
            extras.push_str(&format!(
                ",afade=t=out:st={fade_out_start:.6}:d={:.6}:curve={}",
                input.fade_out,
                afade_curve(input.fade_out_curve)
            ));
        }
        if input.timeline_offset > 1e-4 {
            let delay_ms = (input.timeline_offset * 1000.0).round() as u64;
            extras.push_str(&format!(",adelay={delay_ms}|{delay_ms}"));
        }
        // Track auto-ducking under speech track (`MD-038` / `EN-046`).
        for &(ds, de, duck_db) in &input.duck_intervals {
            extras.push_str(&format!(
                ",volume=volume={duck_db:.2}dB:enable='between(t,{ds:.4},{de:.4})'"
            ));
        }
        let chain = if let Some(ramp) = input.ramp {
            let shifted = crate::model::SpeedRamp {
                in_from: (ramp.in_from - input.source_start).max(0.0),
                in_to: (ramp.in_to - input.source_start).max(0.0),
                out_from: (ramp.out_from - input.source_start).max(0.0),
                out_to: (ramp.out_to - input.source_start).max(0.0),
                ..ramp
            };
            let footage = (input.duration * input.speed).max(0.05);
            let segs = crate::engine::ramp::segments(&shifted, input.speed, 0.0, footage);
            if segs.len() > 1 {
                let fan: String = (0..segs.len()).map(|i| format!("[ra{index}_{i}]")).collect();
                let mut sub = vec![format!(
                    "[{index}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={:.3}dB,asplit={}{fan}",
                    input.gain_db,
                    segs.len()
                )];
                for (i, seg) in segs.iter().enumerate() {
                    let tp = atempo_chain(seg.speed);
                    let tl = seg.timeline_len().max(0.001);
                    sub.push(format!(
                        "[ra{index}_{i}]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,{tp}apad=whole_dur={tl:.6},atrim=0:{tl:.6},asetpts=PTS-STARTPTS[ras{index}_{i}]",
                        seg.source_start, seg.source_end
                    ));
                }
                let joined: String = (0..segs.len()).map(|i| format!("[ras{index}_{i}]")).collect();
                sub.push(format!(
                    "{joined}concat=n={}:v=0:a=1,apad=whole_dur={:.6},atrim=0:{:.6},asetpts=PTS-STARTPTS{extras}[a{index}]",
                    segs.len(),
                    input.duration,
                    input.duration
                ));
                sub.join(";")
            } else {
                format!(
                    "[{index}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
volume={:.3}dB,{tempo}apad=whole_dur={:.6},atrim=0:{:.6},asetpts=PTS-STARTPTS{extras}[a{index}]",
                    input.gain_db,
                    input.duration,
                    input.duration
                )
            }
        } else {
            format!(
                "[{index}:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,\
volume={:.3}dB,{tempo}apad=whole_dur={:.6},atrim=0:{:.6},asetpts=PTS-STARTPTS{extras}[a{index}]",
                input.gain_db,
                input.duration,
                input.duration
            )
        };
        graph.push(chain);
        sound_labels.push(format!("a{index}"));
    }
    if settings.include_audio && !sound_labels.is_empty() {
        if sound_labels.len() == 1 {
            graph.push(format!("[{}]alimiter=limit=0.95[mix]", sound_labels[0]));
        } else {
            let mixed: String = sound_labels
                .iter()
                .map(|label| format!("[{label}]"))
                .collect();
            graph.push(format!(
                "{mixed}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.95[mix]",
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
        if project.is_hdr() && settings.codec == Codec::Hevc {
            args.push("yuv420p10le".into());
            args.push("-profile:v".into());
            args.push("main10".into());
            args.push("-color_primaries".into());
            args.push("bt2020".into());
            args.push("-color_trc".into());
            args.push("arib-std-b67".into());
            args.push("-colorspace".into());
            args.push("bt2020nc".into());
        } else {
            args.push("yuv420p".into());
            if settings.codec == Codec::H264 {
                args.push("-profile:v".into());
                args.push("high".into());
            }
            args.push("-color_primaries".into());
            args.push("bt709".into());
            args.push("-color_trc".into());
            args.push("bt709".into());
            args.push("-colorspace".into());
            args.push("bt709".into());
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

/// Runs Pass 1 of EBU R128 linear loudness normalization when the filtergraph contains a
/// `[mix]loudnorm=I=<target>:TP=-1.5:LRA=11[a]` node, returning updated Pass-2 args with
/// `measured_I / measured_TP / measured_LRA / measured_thresh / offset / linear=true`.
/// Falls back cleanly to the original 1-pass args if cancelled or if the audio is silent.
fn refine_two_pass_loudnorm(
    args: &[String],
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<String> {
    use std::sync::atomic::Ordering;
    if cancel.load(Ordering::Acquire) {
        return args.to_vec();
    }
    let Some(fc_pos) = args.iter().position(|a| a == "-filter_complex") else {
        return args.to_vec();
    };
    let Some(graph) = args.get(fc_pos + 1) else {
        return args.to_vec();
    };
    let Some(ln_start) = graph.find("[mix]loudnorm=I=") else {
        return args.to_vec();
    };
    let Some(ln_rel_end) = graph[ln_start..].find("[a]") else {
        return args.to_vec();
    };
    let ln_end = ln_start + ln_rel_end + 3;
    let orig_node = &graph[ln_start..ln_end];
    let pass1_node = format!(
        "{}:print_format=json[a]",
        &orig_node[..orig_node.len() - 3]
    );
    let pass1_graph = format!(
        "{}{}{}",
        &graph[..ln_start],
        pass1_node,
        &graph[ln_end..]
    );

    // Collect only the `-y` / input arguments up to `-filter_complex`, plus pass1 graph + null sink.
    let mut pass1_args: Vec<String> = args[..fc_pos].to_vec();
    pass1_args.push("-filter_complex".into());
    pass1_args.push(pass1_graph);
    pass1_args.push("-map".into());
    pass1_args.push("[a]".into());
    pass1_args.push("-vn".into());
    pass1_args.push("-f".into());
    pass1_args.push("null".into());
    pass1_args.push("-".into());

    let Ok(output) = Command::new(ffmpeg())
        .args(&pass1_args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
    else {
        return args.to_vec();
    };
    if !output.status.success() || cancel.load(Ordering::Acquire) {
        return args.to_vec();
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let Some(j_start) = stderr.rfind('{') else {
        return args.to_vec();
    };
    let Some(j_rel_end) = stderr[j_start..].find('}') else {
        return args.to_vec();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&stderr[j_start..=j_start + j_rel_end])
    else {
        return args.to_vec();
    };
    let parse_f = |k: &str| -> Option<f64> {
        let f = match val.get(k)? {
            serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
            serde_json::Value::Number(n) => n.as_f64()?,
            _ => return None,
        };
        f.is_finite().then_some(f)
    };
    let (Some(mi), Some(mtp), Some(mlra), Some(mth), Some(off)) = (
        parse_f("input_i"),
        parse_f("input_tp"),
        parse_f("input_lra"),
        parse_f("input_thresh"),
        parse_f("target_offset"),
    ) else {
        return args.to_vec();
    };
    let pass2_node = format!(
        "{}:measured_I={mi:.2}:measured_TP={mtp:.2}:measured_LRA={mlra:.2}:measured_thresh={mth:.2}:offset={off:.2}:linear=true[a]",
        &orig_node[..orig_node.len() - 3]
    );
    let mut out = args.to_vec();
    out[fc_pos + 1] = format!("{}{}{}", &graph[..ln_start], pass2_node, &graph[ln_end..]);
    out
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
    let cleanup_aux = |files: &[(PathBuf, String)]| {
        for (path, _) in files {
            let _ = std::fs::remove_file(path);
        }
    };
    let effective_args = refine_two_pass_loudnorm(&plan.args, cancel);
    let mut child = match Command::new(ffmpeg())
        .args(&effective_args)
        .args(["-progress", "pipe:1", "-nostats"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(error) => {
            cleanup_aux(&plan.aux_files);
            return Err(ExportError::Unavailable(error.to_string()));
        }
    };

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
                cleanup_aux(&plan.aux_files);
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
    cleanup_aux(&plan.aux_files);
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

/// Exports the timeline's mixed audio track to a 48 kHz 24-bit stereo WAV file.
pub fn export_wav(project: &Project, output: &Path) -> Result<(), ExportError> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    export_wav_cancellable(project, output, None, None, &cancel, |_| {})
}

/// Cancellable 48 kHz 24-bit stereo WAV export supporting In/Out range, loudness target, and progress.
pub fn export_wav_cancellable(
    project: &Project,
    output: &Path,
    range: Option<(f64, f64)>,
    loudness: Option<f64>,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: impl FnMut(f64),
) -> Result<(), ExportError> {
    let mut settings = Settings::for_project(project, output);
    settings.range = range;
    settings.loudness = loudness;
    settings.captions = false;
    let mut plan = plan(project, &settings)?;
    let audio_map = plan
        .args
        .windows(2)
        .find(|w| {
            w[0] == "-map"
                && (w[1] == "[a]" || w[1] == "[aout]" || w[1].ends_with(":a") || w[1].ends_with(":a]"))
        })
        .map(|w| w[1].clone())
        .ok_or_else(|| ExportError::Rejected("project has no audible audio track".to_owned()))?;
    if let Some(pos) = plan.args.iter().position(|a| a == "-map") {
        let mut keep = plan.args[..pos].to_vec();
        keep.extend([
            "-map".to_owned(),
            audio_map,
            "-vn".to_owned(),
            "-acodec".to_owned(),
            "pcm_s24le".to_owned(),
            "-ar".to_owned(),
            "48000".to_owned(),
            "-ac".to_owned(),
            "2".to_owned(),
            "-y".to_owned(),
            output.to_string_lossy().into_owned(),
        ]);
        plan.args = keep;
    }
    run_cancellable(&plan, cancel, on_progress)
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
    fn the_export_uses_the_saved_caption_correction() {
        let (mut project, _) = project_with_one_shot();
        let fixture = std::env::temp_dir().join(format!("caption-edits-{}.mp4", Uuid::new()));
        std::fs::write(&fixture, []).unwrap(); // Planning checks existence only.
        project.assets[0].path = fixture.to_string_lossy().into_owned();
        project.clips[1].captioned = Some(true);
        let transcript = crate::engine::transcribe::Transcript {
            language: "en".to_owned(),
            words: vec![crate::engine::transcribe::Word {
                start: 0.0,
                end: 0.5,
                text: "misheard".to_owned(),
            }],
        };
        crate::engine::transcribe::save_cached(&fixture, &transcript).unwrap();
        project.caption_fixes = Some(vec![(
            project.assets[0].id,
            vec![crate::model::project::CaptionFix {
                start: 0.0,
                text: "corrected".to_owned(),
                merged: None,
            }],
        )]);
        let mut settings = Settings::for_project(&project, "out.mp4");
        settings.captions = true;
        let result = plan(&project, &settings);
        std::fs::remove_file(crate::engine::transcribe::cache_path(&fixture)).unwrap();
        std::fs::remove_file(fixture).unwrap();
        let plan = result.unwrap();
        let (_, subtitles) = &plan.aux_files[0];
        assert!(subtitles.contains("corrected"), "{subtitles}");
        assert!(!subtitles.contains("misheard"), "{subtitles}");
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
