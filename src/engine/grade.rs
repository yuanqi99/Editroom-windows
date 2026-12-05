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

use std::path::Path;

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

/// The filters for a look: the built-in ones are fixed recipes in `BuiltInLook.all`
/// (`ColorGrade.swift:126-140`), not LUT files, so they need no file at all. A name that is not one
/// of those is read as a `.cube` path the way Swift does at `:344-347`; with no such file there to
/// read, the look is dropped and the rest of the grade stands.
fn look_filters(look: &str) -> Option<String> {
    if let Some(recipe) = look_recipe(look) {
        let chain = recipe_chain(&recipe);
        return (!chain.is_empty()).then_some(chain);
    }
    // Trilinear, like `CubeLUT.sample` (`ColorGrade.swift:291-312`) rather than the usual
    // tetrahedral, so the file reads the same way it did under Core Image.
    let path = Path::new(look);
    if !look.ends_with(".cube") || look.contains('\'') || !path.is_file() {
        return None;
    }
    // Single quotes keep the `:` of a Windows path from ending the option.
    Some(format!("lut3d=file='{look}':interp=trilinear"))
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
}
