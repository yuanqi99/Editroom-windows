//! A clip's colour grade, as ffmpeg filters.
//!
//! Swift bakes the whole grade into one 32³ colour cube and hands it to `CIColorCube`
//! (`Model/ColorGrade.swift:317-324`, applied at `Engine/TimelineCompositor.swift:363-368`).
//! ffmpeg can take a cube too, but only from a file (`lut3d`), so a grade built out of the sliders
//! is translated into the filters that do the same arithmetic per pixel. Every constant below is
//! copied from the Swift, with its line given.
//!
//! | step of `GradeRecipe.apply` (`ColorGrade.swift:100-121`) | filter |
//! |---|---|
//! | `gain = pow(2, exposure)` (103) | `lutrgb` scale |
//! | `temperature`/`tint` added (105-106) | `lutrgb` offset |
//! | three wheels and three levels, weighted by luma (109-112) | `colorbalance` |
//! | `(c - 0.5) * k + 0.5` (113-114) | `lutrgb` scale and offset |
//! | `fade` (115-117) | `lutrgb` scale and offset |
//! | `luma + (c - luma) * s` (118-120) | `eq=saturation` |
//!
//! The order of the chain is `GradeRecipe.apply`'s own, and the two tables go grade first: the
//! compositor applies the grade's cube (`TimelineCompositor.swift:363-368`) and then the Hue/
//! Saturation-plus-Levels cube (`:369-374`), and `ClipEffects.swift:31-32` says the same in words
//! ("applied after its grade").
//!
//! Units, all from `ColorGrade.swift`:
//! - `exposure` is **stops**, −2…2 (`:8`): the gain is `pow(2, exposure)` (`:103`).
//! - `contrast` is −50…50 (`:10`), not −1…1: `k = 1 + contrast / 50 * 0.6` (`:113`), so the
//!   slider's ends are ×0.4 and ×1.6 about mid-grey.
//! - `saturation` is −100…100 (`:12`): `s = 1 + saturation / 100` (`:119`), so −100 is grey and
//!   +100 is twice the distance from luma.
//! - `temperature` is −50…50 (`:15`) and `tint` is −50…50 (`:17`); they are added as
//!   `temperature / 50 * 0.12` to red and away from blue, and `tint / 50 * 0.1` away from green
//!   (`:105-106`).
//! - `shadows_level`/`midtones_level`/`highlights_level` are −100…100 (`:23-26`) and become
//!   `clamp(level) / 100 * 0.2` added to all three channels of their range (`:68`, used at
//!   `:350-352`).
//!
//! Two more things live here, because both are colour and both belong in the same place in the
//! exporter's picture chain:
//!
//! - **HDR → SDR** ([`hdr_to_sdr`]). A HDR project's source is HLG or PQ; an SDR deliverable needs
//!   it tone-mapped down. The conversion goes *before* the grade, on the full-resolution picture
//!   right after `scale`/`pad`, so the sliders work on the picture as it will be delivered.
//! - **`.cube` looks** ([`lut_chain`]). `ColorGrade.look` is normally the name of one of the
//!   built-in looks, which are rebuilt here as filters; when it names a `.cube` file instead, or
//!   one of the LUTs this crate ships, the look is a `lut3d` at the look's own place in the chain
//!   — inside [`filter_chain`], blended by `look_intensity` the same way a built-in look is.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use crate::model::{ColorGrade, LevelsAdjust, WheelPoint};

/// The ffmpeg filter chain that applies a grade to one picture stream.
/// Empty when the grade changes nothing.
///
/// The look goes first and the sliders on top of it, the way `GradeBaker.cube` blends them
/// (`ColorGrade.swift:361-365`: the looked colour, then `user.apply`). `off` is the eye in the
/// Grade panel: `GradeBaker` refuses to bake anything for it (`ColorGrade.swift:339`), so nothing
/// is emitted here either.
pub fn filter_chain(grade: &ColorGrade) -> String {
    if grade.off || grade.is_neutral() {
        return String::new();
    }
    let user = Recipe {
        exposure: grade.exposure,
        contrast: grade.contrast,
        saturation: grade.saturation,
        temperature: grade.temperature,
        tint: grade.tint,
        shadows: offsets(grade.shadows, grade.shadows_level),
        midtones: offsets(grade.midtones, grade.midtones_level),
        highlights: offsets(grade.highlights, grade.highlights_level),
        ..Recipe::default()
    };
    let adjustments = recipe_chain(&user);
    let Some(look) = grade.look.as_deref().and_then(look_filters) else {
        return adjustments;
    };
    // `GradeBaker` clamps it the same way (`ColorGrade.swift:353`). Note the one thing that is not
    // Swift's: `ColorGrade`'s derived `Default` leaves `look_intensity` at 0 where Swift's own
    // initialiser has 1.0, so a look set on a default-built grade is muted. Decoded projects always
    // carry the field (`clip.rs:590`).
    let mix = grade.look_intensity.clamp(0.0, 1.0);
    if mix <= 0.0 {
        return adjustments;
    }
    if mix >= 1.0 {
        return join(&[look, adjustments]);
    }
    // `ColorGrade.swift:363` mixes the looked colour back toward the original by `lookIntensity`,
    // a plain lerp: the looked picture at `mix` over the untouched one.
    let blend = format!("blend=all_mode=normal:all_opacity={}", num(mix));
    let tail = if adjustments.is_empty() {
        String::new()
    } else {
        format!(",{adjustments}")
    };
    format!("split[gbase][glook];[glook]{look}[glooked];[gbase][glooked]{blend}{tail}")
}

/// The same for the levels adjustment, which the inspector shows separately.
///
/// `ClipEffects.swift:48-52`: `lo = black / 255`, `hi = max(lo + 1/255, white / 255)`,
/// `power = 1 / gamma`, and each channel becomes `pow(clamp((v - lo) / (hi - lo)), power)`.
/// `gamma()` is `midtones` clamped to 0.01…9.99 (`Project.swift:353`).
pub fn levels_chain(levels: &LevelsAdjust) -> String {
    if !levels.on || levels.is_neutral() {
        return String::new();
    }
    let lo = (levels.black / 255.0).clamp(0.0, 1.0);
    let hi = (levels.white / 255.0).clamp(0.0, 1.0).max(lo + 1.0 / 255.0);
    let span = hi - lo;
    let power = 1.0 / levels.gamma();
    let ramp = if (power - 1.0).abs() < 1e-9 {
        format!(
            "min(1\\,max(0\\,(val/255-{})/{}))*255",
            fine(lo),
            fine(span)
        )
    } else {
        format!(
            "pow(min(1\\,max(0\\,(val/255-{})/{}))\\,{})*255",
            fine(lo),
            fine(span),
            num(power)
        )
    };
    // Commas inside a filter option have to be escaped, or the graph parser reads them as the end
    // of the filter; `\,` is the escape.
    format!("lutrgb=r={ramp}:g={ramp}:b={ramp}")
}

/// Both, in the order the compositor applies them.
pub fn full_chain(grade: Option<&ColorGrade>, levels: Option<&LevelsAdjust>) -> String {
    let grade = grade.map(filter_chain).unwrap_or_default();
    let levels = levels.map(levels_chain).unwrap_or_default();
    join(&[grade, levels])
}

/// Everything the exporter's picture chain needs before the clip's own effects: the HDR
/// conversion first, then the grade.
///
/// This is the one call the exporter makes. Its place is exactly where `full_chain` stands today —
/// after `scale`/`pad`/`setsar`/`fps`, before `effects` — because the tone map has to run on the
/// full-resolution picture and the sliders have to run on the picture that will be delivered.
/// Handing over an HDR source while the project is SDR is the only case that adds anything.
pub fn picture_chain(
    grade: Option<&ColorGrade>,
    levels: Option<&LevelsAdjust>,
    src_is_hdr: bool,
    target_is_hdr: bool,
) -> String {
    join(&[
        hdr_to_sdr(src_is_hdr, target_is_hdr),
        full_chain(grade, levels),
    ])
}

// ---- HDR ------------------------------------------------------------------------------------

/// One way of getting an HDR picture down to SDR, in the order this file prefers them.
///
/// `zscale` is the good one: it decodes the transfer function into linear light, `tonemap=hable`
/// rolls the highlights off instead of clipping them, and the second `zscale` lands the result in
/// Rec. 709 so the encoder tags the file `color_transfer=bt709`. The two below it are stopgaps for
/// ffmpeg builds without libzimg; [`tone_path`] finds out which of them a machine can actually run
/// by running them, because a build can list a filter it cannot use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TonePath {
    /// `zscale` → `tonemap=hable` → `zscale` → `format=yuv420p`.
    Zscale,
    /// `colorspace` on its own: primaries and transfer come out right, highlights clip.
    Colorspace,
    /// `tonemap` on its own: the curve runs but nothing decodes to linear light first, so the
    /// picture comes out darker than it should. Only reached when the other two are missing.
    Tonemap,
    /// Nothing this file can use, so the picture goes out as it is.
    None,
}

impl TonePath {
    /// Every path that emits something, best first.
    pub const ALL: [TonePath; 3] = [TonePath::Zscale, TonePath::Colorspace, TonePath::Tonemap];

    /// The filters this path adds, or `""` for [`TonePath::None`].
    pub fn chain(self) -> &'static str {
        match self {
            // HLG and PQ both decode through `linear`; `npl=100` is the SDR white the tone mapper
            // aims at. This is the chain `docs/spec-engine.md` names for the conversion.
            TonePath::Zscale => concat!(
                "zscale=t=linear:npl=100,tonemap=hable,",
                "zscale=p=bt709:t=bt709:m=bt709:r=tv,format=yuv420p"
            ),
            TonePath::Colorspace => "colorspace=all=bt709:iall=bt2020:fast=0,format=yuv420p",
            TonePath::Tonemap => "format=gbrpf32le,tonemap=hable,format=yuv420p",
            TonePath::None => "",
        }
    }

    /// What this path does and does not do, for the ribbon's log line.
    pub fn note(self) -> &'static str {
        match self {
            TonePath::Zscale => "HDR to SDR through zscale and a Hable tone map",
            TonePath::Colorspace => {
                "no zscale in this ffmpeg: colorspace converts the primaries but cannot roll \
                 highlights off, so they clip"
            }
            TonePath::Tonemap => {
                "no zscale or colorspace in this ffmpeg: tonemap alone cannot decode the transfer \
                 curve, so the picture comes out dark"
            }
            TonePath::None => {
                "no zscale, colorspace or tonemap in this ffmpeg: the HDR picture goes out \
                 unchanged"
            }
        }
    }
}

/// The HDR step of the picture chain, or `""` when no conversion is needed.
///
/// `src_is_hdr` is what the source file is; `target_is_hdr` is what the export is
/// (`Project::is_hdr()`). An SDR source needs nothing, and a HDR delivery keeps its HDR, so the
/// only case with an answer is a HDR source going to an SDR file.
///
/// Never returns a chain ffmpeg would refuse: [`tone_path`] only offers a filter it has just run.
pub fn hdr_to_sdr(src_is_hdr: bool, target_is_hdr: bool) -> String {
    hdr_to_sdr_with(tone_path(), src_is_hdr, target_is_hdr)
}

/// [`hdr_to_sdr`] with the path chosen by the caller, so a test can pin one down.
pub fn hdr_to_sdr_with(path: TonePath, src_is_hdr: bool, target_is_hdr: bool) -> String {
    if !src_is_hdr || target_is_hdr {
        return String::new();
    }
    path.chain().to_string()
}

/// Which conversion this machine's ffmpeg can run, measured once per process.
///
/// The filter list is not enough: a build can register `zscale` without a working libzimg, and
/// zimg itself refuses a graph it has no path through. So each candidate is run, in order, over a
/// tiny HDR frame, and the first one that comes back clean wins. Nothing is probed until an export
/// actually has a HDR source going to an SDR file.
pub fn tone_path() -> TonePath {
    static PROBED: OnceLock<TonePath> = OnceLock::new();
    *PROBED.get_or_init(|| {
        let found = TonePath::ALL
            .into_iter()
            .find(|path| chain_runs(path.chain()));
        if let Some(path) = found {
            return path;
        }
        eprintln!("editroom: {}", TonePath::None.note());
        TonePath::None
    })
}

/// A grey frame wearing BT.2020/HLG tags: `setparams` only relabels, so building the probe needs
/// no part of the machinery being probed.
const PROBE_SOURCE: &str = "color=c=0x808080:s=8x8:d=0.04:r=1";
const PROBE_TAGS: &str = concat!(
    "format=yuv420p10le,",
    "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc"
);

/// Whether ffmpeg takes this chain all the way to a decoded frame.
fn chain_runs(chain: &str) -> bool {
    if chain.is_empty() {
        return false;
    }
    let probe = format!("{PROBE_TAGS},{chain}");
    Command::new(ffmpeg_bin())
        .args([
            "-hide_banner",
            "-loglevel",
            "quiet",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            PROBE_SOURCE,
            "-vf",
            &probe,
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

/// Where ffmpeg lives, the rule `frame.rs` uses.
fn ffmpeg_bin() -> PathBuf {
    if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
        let candidate = Path::new(&dir).join(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    })
}

/// Swift's `GradeRecipe` (`ColorGrade.swift:86-98`) narrowed to what ffmpeg filters can do, in the
/// same units: stops, −50…50 contrast, −100…100 saturation, and channel offsets in 0…1. `gamma` is
/// the one field Swift has no equivalent for, because only the `LookMath` looks use one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Recipe {
    exposure: f64,
    contrast: f64,
    saturation: f64,
    temperature: f64,
    tint: f64,
    shadows: [f64; 3],
    midtones: [f64; 3],
    highlights: [f64; 3],
    lift: [f64; 3],
    fade: f64,
    gamma: f64,
}

impl Default for Recipe {
    fn default() -> Self {
        Recipe {
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            tint: 0.0,
            shadows: [0.0; 3],
            midtones: [0.0; 3],
            highlights: [0.0; 3],
            lift: [0.0; 3],
            fade: 0.0,
            gamma: 1.0,
        }
    }
}

/// The RGB offset one wheel position adds, weighted into its tonal range later.
///
/// `WheelPoint.offset` (`ColorGrade.swift:76-82`), copied: `m = min(1, hypot(x, y)) * 0.22`, and
/// the angle `atan2(y, x)` split three ways — `cos(a)`, `cos(a - ⅔π)`, `cos(a + ⅔π)` — so red
/// sits at 0°, green at 120°, blue at 240° (the circle described at `:18`). The range's own level
/// is then added to all three channels, exactly as `GradeBaker` builds it (`:350-352`,
/// `plus(grade.shadows.offset, ColorGrade.levelOffset(grade.shadowsLevel))`).
fn offsets(point: WheelPoint, level: f64) -> [f64; 3] {
    let m = point.x.hypot(point.y).min(1.0) * 0.22;
    let level = level.clamp(-100.0, 100.0) / 100.0 * 0.2;
    if m <= 0.0 {
        return [level; 3];
    }
    let angle = point.y.atan2(point.x);
    let third = 2.0 * std::f64::consts::PI / 3.0;
    [
        angle.cos() * m + level,
        (angle - third).cos() * m + level,
        (angle + third).cos() * m + level,
    ]
}

/// The filters for one recipe, in `GradeRecipe.apply`'s order (`ColorGrade.swift:100-121`).
fn recipe_chain(recipe: &Recipe) -> String {
    join(&[
        scale_and_offset(recipe),
        balance(recipe),
        contrast_and_fade(recipe),
        saturation(recipe),
    ])
}

/// Gain, temperature, tint and lift: one affine map per channel, so one 8-bit lookup table.
///
/// `ColorGrade.swift:103-106` (`gain`, then the two tints) and `:110-112` (`lift`, which is added
/// unweighted alongside the wheels). An `LookMath` look's `pow(clamp(c), gamma)` (`:214`, `:248`)
/// rides in the same table: it sits straight after the look's own warm offset.
fn scale_and_offset(recipe: &Recipe) -> String {
    let gain = 2f64.powf(recipe.exposure);
    let t = recipe.temperature / 50.0 * 0.12;
    let ti = recipe.tint / 50.0 * 0.1;
    let r = channel(gain, t + recipe.lift[0], recipe.gamma);
    let g = channel(gain, -ti + recipe.lift[1], recipe.gamma);
    let b = channel(gain, -t + recipe.lift[2], recipe.gamma);
    if r == "val" && g == "val" && b == "val" {
        return String::new();
    }
    format!("lutrgb=r={r}:g={g}:b={b}")
}

/// One channel of [`scale_and_offset`], as a `lutrgb` expression over `val` (0…255).
fn channel(gain: f64, offset: f64, gamma: f64) -> String {
    let (gain_done, offset_done) = ((gain - 1.0).abs() < 1e-9, offset.abs() < 5e-5);
    if (gamma - 1.0).abs() < 1e-9 {
        let scale = if gain_done {
            "val".to_string()
        } else {
            format!("val*{}", num(gain))
        };
        return if offset_done {
            scale
        } else {
            format!("{scale}{}", signed(offset * 255.0))
        };
    }
    // `LookMath` clamps before its power, so a negative base never reaches `pow`.
    format!(
        "pow(min(1\\,max(0\\,val/255*{}{}))\\,{})*255",
        num(gain),
        signed(offset),
        num(gamma)
    )
}

/// `+6.1200` or `-6.1200`, so an expression reads as arithmetic rather than `+-`.
fn signed(value: f64) -> String {
    if value < 0.0 {
        format!("-{}", num(-value))
    } else {
        format!("+{}", num(value))
    }
}

/// The three wheels and the three levels, weighted by luma the way `GradeRecipe.apply` does it:
/// shadows as `1 - l`, midtones as `4l(1 - l)`, highlights as `l` (`ColorGrade.swift:107-112`).
///
/// `colorbalance` is the filter with that shape. Its parameters are −1…1 and `vf_colorbalance.c`
/// scales them by `scale = 0.7`, so a parameter of 1 moves a channel by 0.7 where its range's
/// weight peaks; dividing Swift's 0…1 offset by that lands the same size of shift. The weighting
/// curve itself is the filter's own (peaked per range) rather than Swift's triangular one, so the
/// middle of a range agrees and its edges fall off sooner.
fn balance(recipe: &Recipe) -> String {
    const SCALE: f64 = 0.7;
    let mut params: Vec<String> = Vec::new();
    for (names, values) in [
        (["rs", "gs", "bs"], recipe.shadows),
        (["rm", "gm", "bm"], recipe.midtones),
        (["rh", "gh", "bh"], recipe.highlights),
    ] {
        for (name, value) in names.iter().zip(values) {
            let param = (value / SCALE).clamp(-1.0, 1.0);
            if param.abs() >= 5e-5 {
                params.push(format!("{name}={}", num(param)));
            }
        }
    }
    if params.is_empty() {
        String::new()
    } else {
        format!("colorbalance={}", params.join(":"))
    }
}

/// Contrast about mid-grey, then the fade toward white — both per channel, so one table.
///
/// `k = 1 + contrast / 50 * 0.6` (`ColorGrade.swift:113`), `(c - 0.5) * k + 0.5` (`:114`), and
/// `c * (1 - fade) + fade` (`:115-117`), composed into a single expression so the 8-bit table only
/// rounds once.
fn contrast_and_fade(recipe: &Recipe) -> String {
    let k = 1.0 + recipe.contrast / 50.0 * 0.6;
    let fade = recipe.fade.clamp(0.0, 1.0);
    if (k - 1.0).abs() < 1e-9 && fade < 1e-9 {
        return String::new();
    }
    let ramp = if fade < 1e-9 {
        format!("((val/255-0.5)*{}+0.5)*255", num(k))
    } else {
        format!(
            "(((val/255-0.5)*{}+0.5)*(1-{})+{})*255",
            num(k),
            num(fade),
            num(fade)
        )
    };
    format!("lutrgb=r={ramp}:g={ramp}:b={ramp}")
}

/// `s = 1 + saturation / 100` (`ColorGrade.swift:119`), `luma + (c - luma) * s` (`:118-120`).
/// `eq`'s saturation scales the chroma of each pixel, which is the same arithmetic around its own
/// luma.
fn saturation(recipe: &Recipe) -> String {
    let s = 1.0 + recipe.saturation / 100.0;
    if (s - 1.0).abs() < 1e-9 {
        String::new()
    } else {
        format!("eq=saturation={}", num(s))
    }
}

/// The filters for a look: a `.cube` when the name points at one, otherwise one of the built-in
/// recipes from `BuiltInLook.all` (`ColorGrade.swift:126-140`).
///
/// A name that is not a built-in is read as a `.cube` path the way Swift does at `:344-347`. A
/// `.cube` that is not on disk falls back to the built-in look of the same name, so a project that
/// says `Mono.cube` still comes out grey; with no such look either, the look is dropped and the
/// rest of the grade stands.
fn look_filters(look: &str) -> Option<String> {
    if let Some(chain) = lut_chain(look) {
        return Some(chain);
    }
    let name = cube_stem(look).unwrap_or(look);
    let recipe = look_recipe(name)?;
    let chain = recipe_chain(&recipe);
    (!chain.is_empty()).then_some(chain)
}

// ---- .cube looks ----------------------------------------------------------------------------

/// The `.cube` files that ship with the editor, keyed by the name a look calls them by.
///
/// The text is compiled in (`include_str!`), so an installed editor needs no `assets/` folder;
/// `lut3d` can only read a path, so [`lut_dir`] writes the three out once, on first use. The files
/// in `assets/luts/` are the same bytes, for anyone who wants to look at them or hand them to
/// ffmpeg on the command line — a test keeps the two from drifting.
const BUNDLED_LUTS: &[(&str, &str)] = &[
    (
        "warm-print",
        include_str!("../../assets/luts/warm-print.cube"),
    ),
    (
        "mono-noir",
        include_str!("../../assets/luts/mono-noir.cube"),
    ),
    (
        "teal-orange",
        include_str!("../../assets/luts/teal-orange.cube"),
    ),
];

/// The `lut3d` filter for a look that names a `.cube`, or `None` when it names no such thing.
///
/// `ColorGrade.look` is a look's name (`ColorGrade.swift:127-140`); anything ending in `.cube` is
/// a path (`:344-347`). Both forms are read here: a path that is really on disk is used as it is,
/// and a name matching one of [`BUNDLED_LUTS`] is served from the copy in the binary, so a project
/// does not have to carry its looks around. The path is escaped for ffmpeg's filter parser — its
/// own quoting rules treat a Windows `\` and `:` as syntax, so an unescaped `D:\…` breaks the
/// graph.
pub fn lut_chain(look: &str) -> Option<String> {
    let stem = cube_stem(look)?;
    // A quote cannot be quoted; no sane path has one.
    if look.contains('\'') {
        return None;
    }
    let path = match Path::new(look.trim()) {
        path if path.is_file() => path.to_path_buf(),
        _ => bundled_lut(stem)?,
    };
    Some(format!(
        "lut3d=file={}:interp=trilinear",
        option_value(&path.to_string_lossy())
    ))
}

/// `warm-print.cube`, `Warm Print.cube` and `looks/warm-print.cube` as `warm print`.
fn cube_stem(look: &str) -> Option<&str> {
    let trimmed = look.trim();
    let cut = trimmed.len().checked_sub(".cube".len())?;
    if !trimmed.is_char_boundary(cut) || !trimmed[cut..].eq_ignore_ascii_case(".cube") {
        return None;
    }
    let stem = trimmed[..cut].rsplit(['/', '\\']).next().unwrap_or("");
    (!stem.is_empty()).then_some(stem)
}

/// A name with its case, spaces and underscores flattened, so a look can spell a bundled LUT
/// however it likes.
fn lut_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        key.push(match ch {
            '_' | ' ' => '-',
            other => other.to_ascii_lowercase(),
        });
    }
    key
}

/// The bundled LUT a name points at, written into the run directory.
fn bundled_lut(name: &str) -> Option<PathBuf> {
    let key = lut_key(name);
    let (name, text) = BUNDLED_LUTS.iter().find(|(lut, _)| *lut == key)?;
    let path = lut_dir()?.join(format!("{name}.cube"));
    // Rewrite only when it is not already the right size, which is every run but the first.
    let size = std::fs::metadata(&path).map(|meta| meta.len()).ok();
    if size != Some(text.len() as u64) {
        std::fs::write(&path, text).ok()?;
    }
    path.is_file().then_some(path)
}

/// The directory the bundled LUTs are unpacked into, made once per process.
fn lut_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join("editroom-luts-v1");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir)
    })
    .as_deref()
}

/// One filter option value, quoted the way ffmpeg's filter parser reads it.
///
/// Inside `'…'` the parser takes everything literally except `'` itself, but it handles the
/// quoting *after* the escaping pass, so a `\` still has to be doubled and a `:` — which would end
/// the option — still has to be escaped. Both are what a Windows path is made of.
fn option_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\\' || ch == ':' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('\'');
    out
}

/// The built-in looks, `BuiltInLook.all` (`ColorGrade.swift:126-135`) plus the retired one
/// (`:138-140`), as recipes.
///
/// The five that are written as `GradeRecipe(...)` are copied field for field. The four built from
/// `LookMath` cannot be: they are per-hue bands and S-curves, which no ffmpeg filter expresses
/// exactly, so each keeps the parts that carry its look — the tints, the power, the fade — and
/// takes its contrast and saturation from those functions' local strength:
///
/// - `LookMath.contrast(c, k)` (`:156-158`) is an S-curve whose slope at mid-grey is `1 + k`, and
///   this file's contrast gives `1 + contrast / 50 * 0.6`, so `contrast = k * 50 / 0.6`.
/// - `LookMath.saturate(c, s)` (`:160`) multiplies the distance from luma by `s`, and this file's
///   saturation is that same multiplier, so `saturation = (s - 1) * 100`.
///
/// Film print keeps its warm offset, its 0.9273 power, its shadow and highlight tints, its
/// contrast, saturation and fade, but not the four `hueBand` shifts (`:215-221`).
fn look_recipe(look: &str) -> Option<Recipe> {
    let recipe = match look {
        // `:127` — Git: contrast 8, saturation −8, temperature 18, lift (0.02, 0, −0.02), fade 0.03.
        "Warm film" => Recipe {
            contrast: 8.0,
            saturation: -8.0,
            temperature: 18.0,
            lift: [0.02, 0.0, -0.02],
            fade: 0.03,
            ..Recipe::default()
        },
        // `:128` → `LookMath.goldenHour` (`:233-237`): split tints, contrast 0.08, saturate 1.08.
        "Golden hour" => Recipe {
            shadows: [-0.012, 0.0, 0.03],
            highlights: [0.085, 0.04, -0.06],
            contrast: 0.08 * 50.0 / 0.6,
            saturation: (1.08 - 1.0) * 100.0,
            ..Recipe::default()
        },
        // `:129` → `LookMath.filmPrint` (`:211-230`), the settings at `:227-230`.
        "Film print" => Recipe {
            lift: [0.1260, 0.0872, 0.1130],
            gamma: 0.9273,
            shadows: [-0.2338, -0.1982, -0.2908],
            highlights: [-0.1016, -0.0275, -0.0710],
            contrast: 0.1846 * 50.0 / 0.6,
            saturation: (0.8248 - 1.0) * 100.0,
            fade: 0.035,
            ..Recipe::default()
        },
        // `:130` — contrast 12, saturation 10, shadows (−0.05, 0.01, 0.05), highlights
        // (0.06, 0.01, −0.05).
        "Teal and orange" => Recipe {
            contrast: 12.0,
            saturation: 10.0,
            shadows: [-0.05, 0.01, 0.05],
            highlights: [0.06, 0.01, -0.05],
            ..Recipe::default()
        },
        // `:131` → `LookMath.pastel` (`:247-253`): power 0.8, contrast −0.36, fade 0.14, split
        // tints, saturate 0.8.
        "Pastel" => Recipe {
            gamma: 0.8,
            contrast: -0.36 * 50.0 / 0.6,
            fade: 0.14,
            shadows: [0.03, 0.0, 0.05],
            highlights: [0.01, 0.0, 0.012],
            saturation: (0.8 - 1.0) * 100.0,
            ..Recipe::default()
        },
        // `:132` → `LookMath.bleachBypass` (`:240-244`): saturate 0.42, contrast 0.42, then
        // (−0.01, 0, 0.008). Swift saturates before it contrasts; this file always contrasts first,
        // which is the one departure.
        "Bleach bypass" => Recipe {
            lift: [-0.01, 0.0, 0.008],
            contrast: 0.42 * 50.0 / 0.6,
            saturation: (0.42 - 1.0) * 100.0,
            ..Recipe::default()
        },
        // `:133` — contrast 14, saturation −100.
        "Mono" => Recipe {
            contrast: 14.0,
            saturation: -100.0,
            ..Recipe::default()
        },
        // `:134` — exposure −0.25, contrast 6, saturation −15, temperature −22.
        "Cool night" => Recipe {
            exposure: -0.25,
            contrast: 6.0,
            saturation: -15.0,
            temperature: -22.0,
            ..Recipe::default()
        },
        // `:139` — no longer offered, still read: contrast −18, saturation −20, fade 0.07.
        "Faded" => Recipe {
            contrast: -18.0,
            saturation: -20.0,
            fade: 0.07,
            ..Recipe::default()
        },
        _ => return None,
    };
    Some(recipe)
}

/// A number as ffmpeg reads it: four places, never an exponent, and never `-0.0000`.
fn num(value: f64) -> String {
    format!("{:.4}", if value.abs() < 5e-5 { 0.0 } else { value })
}

/// Six places for the levels' table, where 1/255 is a meaningful step.
fn fine(value: f64) -> String {
    format!("{:.6}", if value.abs() < 5e-7 { 0.0 } else { value })
}

/// The non-empty filters in order, comma-separated.
fn join(parts: &[String]) -> String {
    let mut out = String::new();
    for part in parts.iter().filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn wheel(x: f64, y: f64) -> WheelPoint {
        WheelPoint { x, y }
    }

    /// Everything the inspector's Colour panel can move, so the chain has one of each step.
    fn rich() -> ColorGrade {
        let mut grade = ColorGrade::default();
        grade.exposure = 0.5;
        grade.contrast = 20.0;
        grade.saturation = 40.0;
        grade.temperature = 10.0;
        grade.tint = -6.0;
        grade.shadows = wheel(0.4, -0.2);
        grade.midtones = wheel(-0.1, 0.3);
        grade.highlights = wheel(0.2, 0.2);
        grade.shadows_level = 20.0;
        grade.midtones_level = -10.0;
        grade.highlights_level = 15.0;
        grade
    }

    fn levels() -> LevelsAdjust {
        LevelsAdjust {
            on: true,
            black: 16.0,
            white: 235.0,
            midtones: Some(1.2),
        }
    }

    #[test]
    fn a_switched_off_grade_gives_nothing() {
        let mut grade = rich();
        assert!(!filter_chain(&grade).is_empty());
        grade.off = true;
        assert_eq!(filter_chain(&grade), "");
        assert_eq!(
            full_chain(Some(&grade), Some(&levels())),
            levels_chain(&levels())
        );
    }

    #[test]
    fn a_flat_grade_gives_nothing() {
        let grade = ColorGrade::default();
        assert_eq!(filter_chain(&grade), "");
        assert_eq!(full_chain(Some(&grade), None), "");
        assert_eq!(full_chain(None, None), "");
    }

    #[test]
    fn the_wheel_copies_the_swift_formula() {
        // (1, 0) is m = 0.22 at 0°: red gets the whole 0.22, green and blue the cos(±120°) = −0.5
        // share of it. `colorbalance` takes 1/0.7 of that to make the same size of shift.
        let mut grade = ColorGrade::default();
        grade.shadows = wheel(1.0, 0.0);
        let chain = filter_chain(&grade);
        assert!(chain.starts_with("colorbalance="), "{chain}");
        for expected in ["rs=0.3143", "gs=-0.1571", "bs=-0.1571"] {
            assert!(chain.contains(expected), "{expected} missing from {chain}");
        }
        // The three cosines of one angle add to 3/2 in square, and `m` is capped at 0.22 however
        // far out the point is dragged.
        for point in [(9.0, 9.0), (-0.3, 0.7), (0.25, -0.4)] {
            let far = offsets(wheel(point.0, point.1), 0.0);
            let m = point.0.hypot(point.1).min(1.0) * 0.22;
            let norm = far.iter().map(|value| value * value).sum::<f64>().sqrt();
            assert!(
                (norm - (1.5f64).sqrt() * m).abs() < 1e-9,
                "{point:?} gave {far:?}"
            );
            assert!(
                far.iter().all(|value| value.abs() <= m + 1e-9),
                "{point:?} gave {far:?}"
            );
        }
        // Dead centre adds nothing, so a wheel alone leaves the grade flat.
        grade.shadows = wheel(0.0, 0.0);
        assert_eq!(filter_chain(&grade), "");
    }

    #[test]
    fn a_level_moves_all_three_channels() {
        // ±100 is ±0.2 on every channel (`ColorGrade.swift:68`), so +100 is 0.2 / 0.7 = 0.2857.
        let mut grade = ColorGrade::default();
        grade.shadows_level = 100.0;
        assert_eq!(
            filter_chain(&grade),
            "colorbalance=rs=0.2857:gs=0.2857:bs=0.2857"
        );
    }

    #[test]
    fn exposure_is_in_stops() {
        // `gain = pow(2, exposure)` (`ColorGrade.swift:103`), so one stop doubles.
        let mut grade = ColorGrade::default();
        grade.exposure = 1.0;
        assert_eq!(
            filter_chain(&grade),
            "lutrgb=r=val*2.0000:g=val*2.0000:b=val*2.0000"
        );
        grade.exposure = -1.5;
        assert!(filter_chain(&grade).contains("val*0.3536"));
    }

    #[test]
    fn contrast_and_saturation_use_the_swift_units() {
        // contrast is −50…50 → k = 1 + 25/50 * 0.6 = 1.3; saturation is −100…100 → s = 1.5.
        let mut grade = ColorGrade::default();
        grade.contrast = 25.0;
        grade.saturation = 50.0;
        let chain = filter_chain(&grade);
        assert!(
            chain.contains("lutrgb=r=((val/255-0.5)*1.3000+0.5)*255"),
            "{chain}"
        );
        assert!(chain.ends_with("eq=saturation=1.5000"), "{chain}");
        // Mono has to reach exactly zero colour.
        grade = ColorGrade::default();
        grade.look = Some("Mono".into());
        // `ColorGrade`'s derived `Default` leaves this at 0 where Swift's own initialiser has 1.0.
        grade.look_intensity = 1.0;
        assert_eq!(
            filter_chain(&grade),
            "lutrgb=r=((val/255-0.5)*1.1680+0.5)*255:g=((val/255-0.5)*1.1680+0.5)*255:b=((val/255-0.5)*1.1680+0.5)*255,eq=saturation=0.0000"
        );
    }

    #[test]
    fn the_levels_build_the_ramp_swift_builds() {
        let chain = levels_chain(&levels());
        // lo = 16/255 = 0.062745, hi = 235/255 = 0.921569, span = 0.858824, power = 1/1.2.
        assert!(chain.contains("(val/255-0.062745)/0.858824"), "{chain}");
        assert!(chain.contains("pow("), "{chain}");
        assert!(chain.contains("0.8333"), "{chain}");
        assert!(chain.starts_with("lutrgb="), "{chain}");
        // Every channel gets the same ramp, so a grey stays grey.
        let ramp = chain.trim_start_matches("lutrgb=");
        let (r, rest) = ramp.split_once(":g=").expect("r and g");
        let (g, b) = rest.split_once(":b=").expect("g and b");
        assert_eq!(r.trim_start_matches("r="), g);
        assert_eq!(g, b);
    }

    #[test]
    fn switched_off_levels_give_nothing() {
        let mut levels = levels();
        levels.on = false;
        assert_eq!(levels_chain(&levels), "");
        assert_eq!(levels_chain(&LevelsAdjust::default()), "");
    }

    #[test]
    fn the_grade_comes_before_the_levels() {
        // `TimelineCompositor.swift:363-374`: the grade's cube, then the adjust cube.
        let chain = full_chain(Some(&rich()), Some(&levels()));
        let grade_at = chain.find("colorbalance").expect("grade");
        let levels_at = chain.find("pow(").expect("levels");
        assert!(grade_at < levels_at, "{chain}");
        // And the grade's own steps keep `GradeRecipe.apply`'s order.
        let gain_at = chain.find("lutrgb=r=val*").expect("gain");
        let contrast_at = chain.find("(val/255-0.5)").expect("contrast");
        let saturation_at = chain.find("eq=saturation=").expect("saturation");
        assert!(gain_at < grade_at && grade_at < contrast_at && contrast_at < saturation_at);
    }

    #[test]
    fn a_look_is_rebuilt_from_its_swift_recipe() {
        // Warm film: contrast 8, saturation −8, temperature 18, lift (0.02, 0, −0.02), fade 0.03.
        let mut grade = ColorGrade::default();
        grade.look = Some("Warm film".into());
        grade.look_intensity = 1.0;
        let chain = filter_chain(&grade);
        // temperature 18 → 18/50 * 0.12 = 0.0432 added to red and taken from blue; the 0.02 lift
        // goes the same way, so red is +0.0632 (16.116 of 255) and blue −0.0632.
        assert!(chain.contains("r=val+16.1160"), "{chain}");
        assert!(chain.contains("b=val-16.1160"), "{chain}");
        assert!(chain.contains(":g=val:"), "{chain}");
        // contrast 8 → k = 1.096, saturation −8 → s = 0.92, fade 0.03 carried into the same table.
        assert!(
            chain.contains("((val/255-0.5)*1.0960+0.5)*(1-0.0300)+0.0300"),
            "{chain}"
        );
        assert!(chain.ends_with("eq=saturation=0.9200"), "{chain}");
    }

    #[test]
    fn half_a_look_intensity_blends_it_with_the_original() {
        let mut grade = ColorGrade::default();
        grade.look = Some("Mono".into());
        grade.look_intensity = 0.5;
        let chain = filter_chain(&grade);
        assert!(chain.starts_with("split[gbase][glook];[glook]"), "{chain}");
        assert!(
            chain.contains("blend=all_mode=normal:all_opacity=0.5000"),
            "{chain}"
        );
        // Intensity zero is the same as no look at all.
        grade.look_intensity = 0.0;
        assert_eq!(filter_chain(&grade), "");
    }

    #[test]
    fn a_look_with_no_file_behind_it_is_dropped() {
        let mut grade = rich();
        let plain = filter_chain(&grade);
        grade.look = Some("looks/not-here.cube".into());
        assert_eq!(filter_chain(&grade), plain);
        grade.look = Some("No such look".into());
        assert_eq!(filter_chain(&grade), plain);
    }

    /// `1e-5` or `1E+9` anywhere: what `{}` would print where `{:.4}` has to.
    fn has_exponent(text: &str) -> bool {
        let bytes = text.as_bytes();
        (1..bytes.len())
            .any(|index| matches!(bytes[index], b'e' | b'E') && bytes[index - 1].is_ascii_digit())
    }

    #[test]
    fn no_number_arrives_as_an_exponent() {
        let mut grade = rich();
        grade.exposure = -2.0;
        grade.temperature = -50.0;
        grade.look = Some("Pastel".into());
        grade.look_intensity = 0.25;
        let chain = full_chain(Some(&grade), Some(&levels()));
        assert!(!has_exponent(&chain), "{chain}");
        // Bit depths and gains land on four places, never on `-0.0000`.
        assert!(!chain.contains("-0.0000"), "{chain}");
        assert!(!chain.contains("+-"), "{chain}");
    }

    // ---- ffmpeg -----------------------------------------------------------------------------

    /// Where ffmpeg lives, the same rule `frame.rs` uses.
    fn ffmpeg() -> PathBuf {
        if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
            let candidate = Path::new(&dir).join(if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            });
            if candidate.exists() {
                return candidate;
            }
        }
        PathBuf::from(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        })
    }

    fn have_ffmpeg() -> bool {
        Command::new(ffmpeg())
            .arg("-version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    /// The test pattern the brief renders, its colour bars on top and its grey steps below.
    const TESTCARD: &str = "testsrc2=size=320x180:duration=0.1:rate=10";

    /// One frame of `source`, through `chain`, as raw rgb24 — or `None` when ffmpeg cannot be run
    /// or refused the graph.
    fn frame(source: &str, chain: &str) -> Option<Vec<u8>> {
        let mut args: Vec<String> = [
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            source,
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
        if !chain.is_empty() {
            args.push("-vf".into());
            args.push(chain.into());
        }
        args.extend(
            ["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"].map(String::from),
        );
        let out = Command::new(ffmpeg()).args(&args).output().ok()?;
        if !out.status.success() {
            eprintln!(
                "ffmpeg refused {chain}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            return None;
        }
        Some(out.stdout)
    }

    fn mean(pixels: &[u8]) -> [f64; 3] {
        let mut sum = [0.0; 3];
        for pixel in pixels.chunks_exact(3) {
            for channel in 0..3 {
                sum[channel] += f64::from(pixel[channel]);
            }
        }
        let count = (pixels.len() / 3).max(1) as f64;
        [sum[0] / count, sum[1] / count, sum[2] / count]
    }

    /// How far apart the two pictures are, as a fraction of the channels that moved by more than
    /// eight levels — noise from an untouched picture stays well under that.
    fn moved(a: &[u8], b: &[u8]) -> f64 {
        let total = a.len().min(b.len()).max(1) as f64;
        let moved = a
            .iter()
            .zip(b)
            .filter(|(one, other)| (i64::from(**one) - i64::from(**other)).abs() > 8)
            .count() as f64;
        moved / total
    }

    /// The mean distance of each pixel from its own brightest channel: 0 for a grey picture.
    fn colourfulness(pixels: &[u8]) -> f64 {
        let mut sum = 0.0;
        for pixel in pixels.chunks_exact(3) {
            let high = pixel.iter().copied().max().unwrap_or(0);
            let low = pixel.iter().copied().min().unwrap_or(0);
            sum += f64::from(high - low);
        }
        sum / (pixels.len() / 3).max(1) as f64
    }

    /// The biggest single-channel change between two pictures.
    fn largest(a: &[u8], b: &[u8]) -> i64 {
        a.iter()
            .zip(b)
            .map(|(one, other)| (i64::from(*one) - i64::from(*other)).abs())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn ffmpeg_actually_grades_the_picture() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the real chain goes unchecked");
            return;
        }
        let chain = full_chain(Some(&rich()), Some(&levels()));
        assert!(!chain.is_empty());
        eprintln!("grade chain: {chain}");

        let plain = frame(TESTCARD, "").expect("the test pattern on its own");
        let graded = frame(TESTCARD, &chain).expect("the graded test pattern");
        assert_eq!(
            plain.len(),
            graded.len(),
            "the chain changed the picture's size"
        );

        // Not the original: a good part of the card moved, and some of it by a lot. The card's
        // bars sit at 0, 127 and 255, where a grade has little or nothing to move, so the share
        // that changes is smaller than the share that would change in a photograph.
        let moved = moved(&plain, &graded);
        assert!(
            moved > 0.05,
            "only {:.1}% of the channels moved: {chain}",
            moved * 100.0
        );
        let largest = largest(&plain, &graded);
        assert!(
            largest >= 24,
            "the biggest change was only {largest} levels: {chain}"
        );

        // ...and not black or blown out either, nor left at exactly the colours it started with.
        let before = mean(&plain);
        let after = mean(&graded);
        for channel in 0..3 {
            assert!(
                after[channel] > 8.0 && after[channel] < 250.0,
                "channel {channel} averages {:.1} (was {:.1})",
                after[channel],
                before[channel]
            );
        }
        let shifted = (0..3)
            .filter(|c| (after[*c] - before[*c]).abs() > 0.5)
            .count();
        assert!(shifted >= 2, "{before:?} became {after:?}");

        // Leave the frame behind for a look at it.
        let out = std::env::temp_dir().join("editroom-grade");
        std::fs::create_dir_all(&out).expect("a place to write the frame");
        let png = out.join("graded.png");
        let status = Command::new(ffmpeg())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                TESTCARD,
                "-vf",
                &chain,
                "-frames:v",
                "1",
            ])
            .arg(&png)
            .status()
            .expect("ffmpeg writes the frame");
        assert!(status.success(), "could not write {}", png.display());
        let written = std::fs::metadata(&png).expect("the frame is there").len();
        assert!(written > 1000, "the frame is only {written} bytes");
        eprintln!("graded frame: {}", png.display());
    }

    #[test]
    fn ffmpeg_lands_where_the_swift_arithmetic_lands() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the numbers go unchecked");
            return;
        }
        // A flat mid-grey through exposure 0.5, contrast 20 and levels 16/235/1.2, added up the way
        // `GradeRecipe.apply` adds them:
        //   gain:     128 * 2^0.5                     = 181.0
        //   contrast: (181/255 - 0.5) * 1.24 + 0.5    = 0.7601 -> 193.9
        //   levels:   ((193.9/255 - 0.0627) / 0.8588)^(1/1.2) * 255 = 214
        let mut grade = ColorGrade::default();
        grade.exposure = 0.5;
        grade.contrast = 20.0;
        let chain = full_chain(Some(&grade), Some(&levels()));
        let flat = frame("color=c=0x808080:size=16x16:duration=0.04:rate=10", &chain)
            .expect("a flat grey through the chain");
        let after = mean(&flat);
        for channel in 0..3 {
            assert!(
                (after[channel] - 214.0).abs() <= 4.0,
                "channel {channel} came out {:.1}, not 214: {chain}",
                after[channel]
            );
        }
    }

    #[test]
    fn ffmpeg_takes_the_colour_out_for_mono() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the look goes unchecked");
            return;
        }
        let mut grade = ColorGrade::default();
        grade.look = Some("Mono".into());
        grade.look_intensity = 1.0;
        let chain = filter_chain(&grade);
        assert!(!chain.is_empty());
        let plain = frame(TESTCARD, "").expect("the test pattern on its own");
        let mono = frame(TESTCARD, &chain).expect("the test pattern in mono");
        let before = colourfulness(&plain);
        let after = colourfulness(&mono);
        assert!(
            before > 100.0,
            "the test pattern is meant to be colourful, got {before:.1}"
        );
        assert!(
            after < 8.0,
            "mono still has {after:.1} of colour in it: {chain}"
        );
    }

    // ---- HDR --------------------------------------------------------------------------------

    #[test]
    fn the_hdr_step_only_runs_when_a_hdr_source_meets_an_sdr_delivery() {
        for path in TonePath::ALL {
            assert_eq!(hdr_to_sdr_with(path, false, false), "", "{path:?}");
            assert_eq!(hdr_to_sdr_with(path, false, true), "", "{path:?}");
            assert_eq!(hdr_to_sdr_with(path, true, true), "", "{path:?}");
            assert!(!hdr_to_sdr_with(path, true, false).is_empty(), "{path:?}");
        }
        // `None` is the one path that never says anything.
        for (src, target) in [(true, false), (false, false), (true, true)] {
            assert_eq!(hdr_to_sdr_with(TonePath::None, src, target), "");
        }
    }

    #[test]
    fn the_zscale_chain_is_the_one_the_brief_names() {
        assert_eq!(
            hdr_to_sdr_with(TonePath::Zscale, true, false),
            "zscale=t=linear:npl=100,tonemap=hable,\
             zscale=p=bt709:t=bt709:m=bt709:r=tv,format=yuv420p"
        );
        // The other two are their own chains, none of them empty, and none of them pretends to be
        // the good one.
        assert!(TonePath::Colorspace.chain().starts_with("colorspace="));
        assert!(TonePath::Tonemap.chain().ends_with(",format=yuv420p"));
        assert_ne!(TonePath::Zscale.chain(), TonePath::Colorspace.chain());
        assert_ne!(TonePath::Colorspace.chain(), TonePath::Tonemap.chain());
        assert_ne!(TonePath::Tonemap.chain(), TonePath::Zscale.chain());
        assert_eq!(TonePath::None.chain(), "");
        // Each says what it does, so the export log can say it too.
        for path in [TonePath::Zscale, TonePath::Colorspace, TonePath::Tonemap] {
            assert!(!path.note().is_empty(), "{path:?}");
        }
    }

    #[test]
    fn the_hdr_step_comes_before_the_grade() {
        let grade = rich();
        let plain = full_chain(Some(&grade), Some(&levels()));
        // Nothing to convert: the chain is the grade's own, character for character.
        assert_eq!(
            picture_chain(Some(&grade), Some(&levels()), false, false),
            plain
        );
        assert_eq!(
            picture_chain(Some(&grade), Some(&levels()), true, true),
            plain
        );
        assert_eq!(picture_chain(None, None, false, false), "");
        if tone_path() == TonePath::None {
            eprintln!("no HDR filters on this machine, so the ordering goes unchecked");
            return;
        }
        let chain = picture_chain(Some(&grade), Some(&levels()), true, false);
        let hdr_at = chain
            .find("tonemap")
            .or_else(|| chain.find("colorspace"))
            .expect("the HDR step");
        let grade_at = chain.find("colorbalance").expect("the grade");
        assert!(hdr_at < grade_at, "{chain}");
        assert!(
            chain.starts_with("zscale=") || chain.starts_with("colorspace="),
            "{chain}"
        );
    }

    /// A short stable name for a chain, so two tests never share a temporary file.
    fn tag(text: &str) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in text.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// Where ffprobe lives, the same rule as ffmpeg's.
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
        PathBuf::from(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        })
    }

    /// An HDR clip to convert: the test card encoded as HLG.
    ///
    /// The real thing is an SDR picture carried up to HLG by `zscale`, so its white sits at the
    /// 100-nit reference level a camera would put it at and the conversion has something honest
    /// to undo. A build without zscale cannot write that, so the fixture falls back to relabelling
    /// the picture as HLG with `setparams` — which is a real shape of HDR file too. FFV1 keeps it
    /// lossless, so nothing but the filters under test moves a pixel.
    fn hlg_clip() -> Option<&'static Path> {
        static CLIP: OnceLock<Option<PathBuf>> = OnceLock::new();
        CLIP.get_or_init(|| {
            let path = std::env::temp_dir().join("editroom-hlg-fixture.mkv");
            let proper = concat!(
                "format=yuv420p,",
                "zscale=pin=bt709:tin=bt709:min=bt709:p=bt2020:t=arib-std-b67:m=bt2020nc:r=tv:npl=100,",
                "format=yuv420p10le"
            );
            let tagged = concat!(
                "format=yuv420p10le,",
                "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc"
            );
            let encode = |filter: &str| {
                Command::new(ffmpeg())
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-nostdin",
                        "-y",
                        "-f",
                        "lavfi",
                        "-i",
                        TESTCARD,
                        "-vf",
                        filter,
                        "-c:v",
                        "ffv1",
                        "-pix_fmt",
                        "yuv420p10le",
                    ])
                    .arg(&path)
                    .status()
                    .map(|status| status.success())
                    .unwrap_or(false)
            };
            (encode(proper) || encode(tagged)).then_some(path)
        })
        .as_deref()
    }

    /// One frame of a file, through a chain, as raw rgb24.
    fn frame_from(path: &Path, chain: &str) -> Option<Vec<u8>> {
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostdin".into(),
            "-i".into(),
            path.to_string_lossy().into_owned(),
        ];
        if !chain.is_empty() {
            args.push("-vf".into());
            args.push(chain.into());
        }
        args.extend(
            ["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"].map(String::from),
        );
        let out = Command::new(ffmpeg()).args(&args).output().ok()?;
        out.status.success().then_some(out.stdout)
    }

    /// The `color_transfer` ffprobe reads back from a file re-encoded through `chain`.
    fn transfer_of(path: &Path, chain: &str) -> Option<String> {
        let out = std::env::temp_dir().join(format!("editroom-hlg-{}.mkv", tag(chain)));
        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostdin".into(),
            "-y".into(),
            "-i".into(),
            path.to_string_lossy().into_owned(),
        ];
        if !chain.is_empty() {
            args.push("-vf".into());
            args.push(chain.into());
        }
        args.extend(["-c:v", "ffv1", "-pix_fmt", "yuv420p"].map(String::from));
        args.push(out.to_string_lossy().into_owned());
        let status = Command::new(ffmpeg()).args(&args).status().ok()?;
        if !status.success() {
            return None;
        }
        let probe = Command::new(ffprobe())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-show_entries",
                "stream=color_transfer",
                "-of",
                "default=nw=1:nk=1",
            ])
            .arg(&out)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&probe.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    #[test]
    fn the_machine_picks_a_path_it_can_actually_run() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the probe goes unchecked");
            return;
        }
        let path = tone_path();
        // ffmpeg is here, so at least one of the three has to work.
        assert_ne!(path, TonePath::None, "ffmpeg took none of the three chains");
        assert!(chain_runs(path.chain()), "{path:?}");
        assert_eq!(hdr_to_sdr(true, false), path.chain());
        assert_eq!(hdr_to_sdr(true, true), "");
        // It is measured once, so asking again is the same answer.
        assert_eq!(tone_path(), path);
    }

    #[test]
    fn ffmpeg_tone_maps_a_hlg_clip_into_rec709() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the HDR pass goes unchecked");
            return;
        }
        let Some(clip) = hlg_clip() else {
            eprintln!("could not build the HLG fixture");
            return;
        };
        // The fixture really is HDR, or nothing below means anything.
        assert_eq!(
            transfer_of(clip, "").as_deref(),
            Some("arib-std-b67"),
            "the fixture did not keep its HLG tags"
        );

        let plain = frame_from(clip, "").expect("the HLG clip on its own");
        let converted = frame_from(clip, &hdr_to_sdr_with(TonePath::Zscale, true, false))
            .expect("the HLG clip through the conversion");
        assert_eq!(
            plain.len(),
            converted.len(),
            "the conversion resized the picture"
        );

        let before = mean(&plain);
        let after = mean(&converted);
        // It is a different picture...
        assert!(
            moved(&plain, &converted) > 0.2,
            "only {:.1}% of the picture moved",
            moved(&plain, &converted) * 100.0
        );
        // ...and neither crushed nor blown out: reading HLG straight as Rec. 709 leaves the test
        // card around 100/255, and a conversion that failed to tone map would sit near 0 or 255.
        for channel in 0..3 {
            assert!(
                after[channel] > 40.0 && after[channel] < 240.0,
                "channel {channel} averages {:.1} (was {:.1})",
                after[channel],
                before[channel]
            );
        }

        // The file that comes out is tagged Rec. 709, which is the whole point.
        assert_eq!(
            transfer_of(clip, &hdr_to_sdr_with(TonePath::Zscale, true, false)).as_deref(),
            Some("bt709")
        );

        // Leave the frame behind for a look at it.
        let out = std::env::temp_dir().join("editroom-hdr");
        std::fs::create_dir_all(&out).expect("a place to write the frame");
        for (name, chain) in [
            ("hlg-as-is.png", String::new()),
            (
                "hlg-to-sdr.png",
                hdr_to_sdr_with(TonePath::Zscale, true, false),
            ),
        ] {
            let mut args = vec![
                "-hide_banner".to_string(),
                "-loglevel".into(),
                "error".into(),
                "-nostdin".into(),
                "-y".into(),
                "-i".into(),
                clip.to_string_lossy().into_owned(),
            ];
            if !chain.is_empty() {
                args.push("-vf".into());
                args.push(chain);
            }
            args.extend(["-frames:v", "1"].map(String::from));
            args.push(out.join(name).to_string_lossy().into_owned());
            let status = Command::new(ffmpeg()).args(&args).status();
            assert_eq!(status.map(|s| s.success()).unwrap_or(false), true);
        }
        eprintln!("HDR frames: {}", out.display());
    }

    #[test]
    fn every_tone_path_runs_in_ffmpeg_without_being_refused() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the fallbacks go unchecked");
            return;
        }
        let Some(clip) = hlg_clip() else {
            eprintln!("could not build the HLG fixture");
            return;
        };
        for path in TonePath::ALL {
            // A fallback is allowed to look worse; it is not allowed to fail or to come out black.
            let picture = frame_from(clip, path.chain());
            let Some(picture) = picture else {
                eprintln!("{path:?} is not available in this build: {}", path.note());
                continue;
            };
            let mean = mean(&picture);
            assert!(
                mean.iter().any(|channel| *channel > 12.0),
                "{path:?} came out black: {mean:?}"
            );
        }
    }

    // ---- .cube looks ------------------------------------------------------------------------

    #[test]
    fn a_bundled_lut_is_found_however_it_is_spelled() {
        let direct = lut_chain("warm-print.cube").expect("warm-print.cube");
        assert!(direct.starts_with("lut3d=file='"), "{direct}");
        assert!(direct.ends_with(".cube':interp=trilinear"), "{direct}");
        // Same LUT through the other spellings a project might use.
        for other in ["Warm Print.cube", " warm-print.CUBE ", "warm_print.cube"] {
            assert_eq!(
                lut_chain(other).as_deref(),
                Some(direct.as_str()),
                "{other}"
            );
        }
        // A path that is really on disk is used where it lies rather than unpacked again; either
        // way the filter names the same LUT.
        let from_disk = lut_chain("assets/luts/warm-print.cube").expect("the file in the repo");
        assert!(from_disk.contains("warm-print.cube"), "{from_disk}");
        assert!(from_disk.starts_with("lut3d=file='"), "{from_disk}");
        // And a name that is not one of the three is not a LUT at all.
        for other in ["Mono", "Mono.cube", "no-such-look.cube", "warm-print"] {
            assert_eq!(lut_chain(other), None, "{other}");
        }
        // The three really are three different filters.
        let chains: Vec<String> = ["warm-print", "mono-noir", "teal-orange"]
            .iter()
            .filter_map(|name| lut_chain(&format!("{name}.cube")))
            .collect();
        assert_eq!(chains.len(), 3);
        for (index, chain) in chains.iter().enumerate() {
            assert!(!chains[..index].contains(chain), "{chain} is listed twice");
        }
    }

    #[test]
    fn a_lut_path_survives_ffmpegs_parser() {
        // A backslash or a colon left as it is would end or split the option, and ffmpeg would
        // refuse the whole graph — `D:\…` has both. Everything a path is made of has to come back
        // escaped, and the value has to stay quoted.
        let escaped = option_value(r"D:\剪辑软件\editroom-cpui\assets\luts\warm-print.cube");
        assert_eq!(
            escaped,
            r"'D\:\\剪辑软件\\editroom-cpui\\assets\\luts\\warm-print.cube'"
        );
        // A plain relative path has nothing to escape and still gets its quotes.
        assert_eq!(
            option_value("luts/warm-print.cube"),
            "'luts/warm-print.cube'"
        );
    }

    #[test]
    fn the_bundled_luts_are_the_files_in_the_repository() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("luts");
        for (name, text) in BUNDLED_LUTS {
            let path = dir.join(format!("{name}.cube"));
            let on_disk = std::fs::read_to_string(&path)
                .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
            assert_eq!(
                &on_disk, text,
                "{name} drifted from the file in assets/luts"
            );
        }
    }

    #[test]
    fn every_cube_is_a_full_17_cube_of_sane_numbers() {
        for (name, text) in BUNDLED_LUTS {
            let mut size = None;
            let mut rows = 0usize;
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
                    size = rest.trim().parse::<usize>().ok();
                    continue;
                }
                if !line.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') {
                    continue; // TITLE, DOMAIN_MIN, DOMAIN_MAX
                }
                let values: Vec<f64> = line
                    .split_whitespace()
                    .filter_map(|value| value.parse().ok())
                    .collect();
                assert_eq!(values.len(), 3, "{name}: {line}");
                for value in &values {
                    assert!((0.0..=1.0).contains(value), "{name}: {value} in {line}");
                }
                rows += 1;
            }
            let size = size.unwrap_or_else(|| panic!("{name} has no LUT_3D_SIZE"));
            assert_eq!(rows, size * size * size, "{name} is not a {size} cube");
        }
    }

    #[test]
    fn a_cube_that_is_not_there_falls_back_to_the_built_in_look() {
        // `Mono.cube` names no file, so the look is the built-in `Mono`.
        let mut by_file = ColorGrade::default();
        by_file.look = Some("Mono.cube".into());
        by_file.look_intensity = 1.0;
        let mut by_name = ColorGrade::default();
        by_name.look = Some("Mono".into());
        by_name.look_intensity = 1.0;
        assert_eq!(filter_chain(&by_file), filter_chain(&by_name));
        assert!(!filter_chain(&by_file).is_empty());
        // A `.cube` that is neither on disk nor bundled, and names no look either, is dropped.
        let mut orphans = rich();
        let plain = filter_chain(&orphans);
        orphans.look = Some("looks/not-here.cube".into());
        assert_eq!(filter_chain(&orphans), plain);
    }

    #[test]
    fn look_intensity_blends_a_lut_the_way_it_blends_a_built_in_look() {
        let mut grade = ColorGrade::default();
        grade.look = Some("teal-orange.cube".into());
        grade.look_intensity = 1.0;
        let whole = filter_chain(&grade);
        assert!(whole.starts_with("lut3d=file="), "{whole}");
        assert!(whole.ends_with("interp=trilinear"), "{whole}");

        grade.look_intensity = 0.5;
        let half = filter_chain(&grade);
        assert!(half.starts_with("split[gbase][glook];[glook]"), "{half}");
        assert!(
            half.contains("blend=all_mode=normal:all_opacity=0.5000"),
            "{half}"
        );
        assert!(half.contains("lut3d=file="), "{half}");

        // Zero is the same as no look at all.
        grade.look_intensity = 0.0;
        assert_eq!(filter_chain(&grade), "");
        // And a LUT with slides on top keeps the sliders after it.
        let mut with_sliders = ColorGrade::default();
        with_sliders.look = Some("teal-orange.cube".into());
        with_sliders.look_intensity = 1.0;
        with_sliders.contrast = 20.0;
        let chain = filter_chain(&with_sliders);
        let lut_at = chain.find("lut3d=").expect("the lut");
        let contrast_at = chain.find("(val/255-0.5)").expect("the sliders");
        assert!(lut_at < contrast_at, "{chain}");
    }

    #[test]
    fn ffmpeg_runs_the_bundled_luts_and_they_change_the_picture() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the LUTs go unchecked");
            return;
        }
        let plain = frame(TESTCARD, "").expect("the test pattern on its own");
        let before = mean(&plain);
        let colour = colourfulness(&plain);
        assert!(colour > 100.0, "the test pattern is meant to be colourful");

        let mut frames = Vec::new();
        for name in ["warm-print", "mono-noir", "teal-orange"] {
            let chain = lut_chain(&format!("{name}.cube")).expect(name);
            let graded = frame(TESTCARD, &chain).expect("the test pattern through the LUT");
            assert_eq!(graded.len(), plain.len(), "{name} resized the picture");
            let shift = moved(&plain, &graded);
            assert!(
                shift > 0.05,
                "{name} moved only {:.1}% of the picture: {chain}",
                shift * 100.0
            );
            let after = mean(&graded);
            for channel in 0..3 {
                assert!(
                    after[channel] > 8.0 && after[channel] < 250.0,
                    "{name} channel {channel} averages {:.1}",
                    after[channel]
                );
            }
            frames.push((name, graded));
        }

        // Mono noir is the black-and-white one.
        let mono = colourfulness(&frames[1].1);
        assert!(mono < 8.0, "mono noir still has {mono:.1} of colour");

        // Warm print is warm: red gains on blue.
        let warm = mean(&frames[0].1);
        assert!(
            warm[0] - warm[2] > before[0] - before[2],
            "warm print left red at {:.1} and blue at {:.1} (was {:.1} / {:.1})",
            warm[0],
            warm[2],
            before[0],
            before[2]
        );

        // Teal and orange pulls the two ends apart: shadows go blue, highlights go warm.
        let split = mean(&frames[2].1);
        assert!(
            (split[2] - before[2]).abs() > 1.0 || (split[0] - before[0]).abs() > 1.0,
            "teal and orange left the picture at {split:?} (was {before:?})"
        );

        let out = std::env::temp_dir().join("editroom-luts");
        std::fs::create_dir_all(&out).expect("a place to write the frames");
        for (name, _) in &frames {
            let chain = lut_chain(&format!("{name}.cube")).expect(name);
            let status = Command::new(ffmpeg())
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    TESTCARD,
                    "-vf",
                    &chain,
                    "-frames:v",
                    "1",
                ])
                .arg(out.join(format!("{name}.png")))
                .status();
            assert_eq!(status.map(|s| s.success()).unwrap_or(false), true);
        }
        eprintln!("LUT frames: {}", out.display());
    }
}
