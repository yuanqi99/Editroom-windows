//! A clip's effects, as ffmpeg filters.
//!
//! Swift draws these on the picture with Core Image: a chroma-key cube, a rounded-rectangle mask
//! and one colour cube carrying Hue/Saturation then Levels (`Engine/ClipEffects.swift`), in the
//! order `TimelineCompositor.compose` applies them (`TimelineCompositor.swift:345-386`):
//!
//! ```text
//! green screen → mask → wipe → transform → grade → hue/saturation (+levels) → shadow → opacity
//! ```
//!
//! ffmpeg has no colour-cube filter that takes data (only `lut3d`, which reads a file), no alpha in
//! this export graph, and no rounded-rectangle generator. Each effect therefore lands as the closest
//! filter there is, and what does not survive is said so per effect below rather than approximated
//! silently.
//!
//! | effect | Swift | here | how close |
//! |---|---|---|---|
//! | Hue/Saturation, master | HSL over a 32³ cube (`ClipEffects.swift:70-91`) | `huesaturation=colors=a` + `lutrgb` | hue exact, saturation close, lightness close |
//! | Hue/Saturation, six bands | same cube, per-hue weight ±15° full / ±45° zero (`:76-85`) | one `huesaturation` per band | window is ffmpeg's hard one, not the taper; see `band_filters` |
//! | Levels | same cube, after the shifts (`:47-53`) | `grade::levels_chain` — not here | exact; the caller owns it |
//! | Green screen | 48³ key cube, premultiplied alpha (`:120-172`) | **nothing** | no alpha in the graph; see `key_chain` |
//! | Mask | rounded rect, feather, rotation, invert, shadow (`:180-240`) | `drawbox` bands | rectangle and keep-outside only; see `drawbox_chain` |
//! | Drop shadow | alpha mask, blur, offset (`:242-268`) | **nothing** | needs alpha; see `drawbox_chain` |
//! | Voice isolation | voice/rest stems (`AudioEnhancer.swift:8-15`) | `afftdn` | denoise, not source separation |
//!
//! Everything here is a `-vf`/`-af` fragment: no labels, no inputs, no format changes. The one
//! invariant is that a clip with no effects (or with them switched off) gets the empty string, so a
//! caller can splice the result in unconditionally:
//!
//! ```ignore
//! let chain = engine::effects::video_chain(clip);   // "" or "huesaturation=…,drawbox=…"
//! if !chain.is_empty() { filter.push(','); filter.push_str(&chain); }
//! ```

use crate::model::{
    ChromaKey, Clip, ClipKind, ClipMask, HueRange, HueSaturation, HueShift, VoiceIsolation,
};

/// A slider this close to zero does nothing: below what `num` can write, so a move smaller than
/// the printed resolution never becomes a filter that reads as `0.0000`.
const ZERO: f64 = 5e-5;

/// The picture filters for one clip's effects, in the order this exporter can apply them.
/// Empty when the clip has none: [`hue_chain`] then [`mask_chain`].
///
/// Swift's order is green screen, mask, transform, grade, Hue/Saturation
/// (`TimelineCompositor.swift:345-374`). The mask is emitted **last** here, which reads as a
/// departure and is not one where it matters: everything else in this file is a per-pixel colour
/// operation, and a mask is a per-pixel spatial cut, so the two commute over the area the mask
/// keeps. The one thing that does not commute is the area it drops: Swift leaves it transparent,
/// this graph has no alpha and paints it black, and a colour operation after that paint would move
/// the black too (a master lightness of +10 turns the border into `25,25,25`). Painting the mask
/// last keeps the border black whatever the sliders say.
///
/// The grade is deliberately not part of this. `grade::full_chain` — which carries the Levels half
/// too, where Swift's levels live (`ClipEffects.swift:47-53`) — is per-pixel as well, so a caller
/// splices it either before this chain or between the two halves; before is closer to the
/// compositor and leaves the border alone.
pub fn video_chain(clip: &Clip) -> String {
    join(&[hue_chain(clip), mask_chain(clip)])
}

/// Hue/Saturation, whose colours the compositor builds into a cube after the grade
/// (`TimelineCompositor.swift:369-374`).
///
/// Only footage gets it: `ClipEffects.adjustTable` is called for `.video` and `.image` alone
/// (`TimelineCompositor.swift:74-76`), so a solid or a title never shifts hue.
pub fn hue_chain(clip: &Clip) -> String {
    if !draws_footage_effects(clip.kind) {
        return String::new();
    }
    adjust_chain(clip.hue_saturation.as_ref())
}

/// The mask, drawn over the picture — and the green screen before it, which is always nothing
/// (see `key_chain`).
///
/// Only clips with a picture of their own take these; titles and sound get none in Swift either
/// (`TimelineCompositor.swift:69-73`: video, images and solids have effects, text and audio do not).
pub fn mask_chain(clip: &Clip) -> String {
    if !draws_picture_effects(clip.kind) {
        return String::new();
    }
    join(&[
        key_chain(clip.green_screen.as_ref()),
        mask_filters(clip.mask.as_ref()),
    ])
}

/// The sound filters for one clip's effects (voice isolation today).
///
/// Empty when the clip has no sound or the effect is off. `CompositionBuilder.swift:299-308` puts
/// voice isolation on the clip's own audio, which a video clip carries as much as an audio one.
pub fn audio_chain(clip: &Clip) -> String {
    if !matches!(clip.kind, ClipKind::Video | ClipKind::Audio) {
        return String::new();
    }
    voice_chain(clip.voice_isolation.as_ref())
}

/// Whether a clip of this kind has a picture the effects can be drawn on
/// (`TimelineCompositor.swift:69`).
fn draws_picture_effects(kind: ClipKind) -> bool {
    matches!(kind, ClipKind::Video | ClipKind::Image | ClipKind::Solid)
}

/// Whether a clip of this kind is footage, which is what Hue/Saturation is built for
/// (`TimelineCompositor.swift:74`).
fn draws_footage_effects(kind: ClipKind) -> bool {
    matches!(kind, ClipKind::Video | ClipKind::Image)
}

// ---- Green screen -------------------------------------------------------------------------

/// The green screen, skipped: **this file never emits a keying filter**, and here is why.
///
/// `chromakey` (what the mapping would be, [`chroma_key_filters`]) does not paint the screen's
/// colour away; it writes **alpha** and premultiplies the picture by it, exactly as Swift's cube
/// does (`ClipEffects.swift:158-161`: `out.r * alpha`, `out.a = alpha`). Nothing downstream of a
/// clip in this exporter can show that alpha:
///
/// - `src/engine/export.rs:437-462` builds each clip's picture chain and ends it at a label that
///   goes straight into `concat` or `xfade` (`:488-501`), neither of which carries alpha;
/// - the only alpha host in the graph is the *layer* canvas (`export.rs:545`, `yuva420p`) for
///   titles and solids, and a clip's picture is never one of those;
/// - the encoder is told `-pix_fmt yuv420p` (`export.rs:748`), so any alpha that did survive would
///   be dropped at the end anyway.
///
/// Dropping alpha from a premultiplied picture is not "no keying", it is a smear: the screen turns
/// black and what was kept is darkened by its own coverage, over the whole clip. A blank chain
/// leaves the picture as it was, which is the honest result of "this exporter cannot composite".
fn key_chain(_key: Option<&ChromaKey>) -> String {
    String::new()
}

/// The ffmpeg filter `key_chain` would use once a graph has alpha to put it in.
///
/// `ClipEffects.table` (`ClipEffects.swift:134-172`) keys on how far the screen's channel is above
/// the other two: `amount = screen - max(other, other)`, gone by `smoothstep(low, low + width,
/// amount)`, with `low = 0.32 * (1 - threshold / 100) + 0.02` and `width = 0.01 + feather / 100 *
/// 0.3` (`:139-140`). `chromakey` measures a distance from the key colour instead, so the two
/// sliders only share the direction of the knob: threshold 0 is similarity 0 and threshold 100 is
/// similarity 1. The straight `threshold / 100` here is the mapping this port fixes; a curve that
/// copied Swift's `0.32 * (1 - t) + 0.02` would key far less at the same slider position, because
/// a channel's lead over two others and a colour distance are not the same measurement.
///
/// Not called from [`video_chain`]: see `key_chain`.
pub fn chroma_key_filters(key: &ChromaKey) -> String {
    if !key.on {
        return String::new();
    }
    let colour = if key.blue { "blue" } else { "green" };
    let similarity = (key.threshold / 100.0).clamp(0.0, 1.0);
    let blend = (key.feather / 100.0).clamp(0.0, 1.0);
    format!(
        "chromakey=color={colour}:similarity={}:blend={}",
        num(similarity),
        num(blend)
    )
}

// ---- Mask ---------------------------------------------------------------------------------

fn mask_filters(mask: Option<&ClipMask>) -> String {
    let Some(mask) = mask else {
        return String::new();
    };
    if !mask.on {
        return String::new();
    }
    drawbox_chain(mask)
}

/// The mask, as the one thing a picture graph without alpha can do with it: black left where the
/// mask says "not shown".
///
/// Swift hands `CIBlendWithMask` a white shape on black and an **empty** background
/// (`ClipEffects.swift:187-191`), so what is outside the shape becomes transparent and the layers
/// underneath show through. A clip in this exporter has no layers underneath — the compositor's own
/// fallback is black (`TimelineCompositor.swift:397`), and the export's base is black too — so
/// transparent-outside and black-outside look the same in the finished file, and only the second
/// one can be written without alpha. That is what the bands here do.
///
/// What is kept exactly:
/// - `x`, `y`, `width`, `height`: the rectangle, in frame fractions. `y` counts from the top, which
///   is what `mask.y = 0` means after Swift's CI flip (`cy = (1 - mask.y) * height`,
///   `ClipEffects.swift:206`).
/// - `keepOutside`: the same rectangle blacked instead of its surroundings.
/// - the frame's own edge, which needs no work: the bands stop at `0`/`iw`/`ih`.
///
/// What is **not** reproduced, and why:
/// - `corners` (0…100, 100 = a circle): ffmpeg has no rounded-rectangle fill. The rectangle stays
///   square, so a full-circle mask comes out as the square around it.
/// - `feather` (points on a 1080 frame): softening an edge needs a per-pixel mask. `geq` could build
///   one, but only into an alpha channel (dropped), or by blacking luma alone (which would leave
///   the chroma of "outside" in place, so a black border would come out tinted). The edge is
///   therefore hard.
/// - `rotation` (degrees): a rotated rectangle is not a `drawbox`. The mask is applied as its
///   axis-aligned bounding rectangle, so the same `width`/`height` show, unrotated.
/// - `shadow` (`ClipMask.shadow`, and `Clip.drop_shadow` with it): a shadow is drawn *from* the
///   picture's alpha (`ClipEffects.swift:242-268`), which this graph does not have. Nothing is
///   emitted, rather than a shadow of the full frame.
///
/// Nothing here changes the frame's size or pixel format, so it cannot upset what follows it in a
/// clip's chain.
fn drawbox_chain(mask: &ClipMask) -> String {
    let width = mask.width.clamp(0.0, 1.0);
    let height = mask.height.clamp(0.0, 1.0);
    let left = (mask.x - width / 2.0).clamp(0.0, 1.0);
    let right = (mask.x + width / 2.0).clamp(0.0, 1.0);
    let top = (mask.y - height / 2.0).clamp(0.0, 1.0);
    let bottom = (mask.y + height / 2.0).clamp(0.0, 1.0);
    if mask.keep_outside {
        // Keep what is outside: black the window itself, one box.
        return box_filter(left, top, right, bottom).unwrap_or_default();
    }
    let parts: Vec<String> = [
        (0.0, 0.0, 1.0, top),      // above it
        (0.0, bottom, 1.0, 1.0),   // below it
        (0.0, top, left, bottom),  // to its left
        (right, top, 1.0, bottom), // to its right
    ]
    .into_iter()
    .filter_map(|(x0, y0, x1, y1)| box_filter(x0, y0, x1, y1))
    .collect();
    join(&parts)
}

/// One `drawbox` covering the fractional rectangle `(x0, y0)`…`(x1, y1)`, filled black, or `None`
/// when that rectangle has no area.
fn box_filter(x0: f64, y0: f64, x1: f64, y1: f64) -> Option<String> {
    if x1 - x0 < 1e-6 || y1 - y0 < 1e-6 {
        return None;
    }
    Some(format!(
        "drawbox=x={}:y={}:w={}:h={}:c=black:t=fill",
        edge(x0, "iw"),
        edge(y0, "ih"),
        span(x0, x1, "iw"),
        span(y0, y1, "ih"),
    ))
}

/// Where a band starts, as `drawbox` reads it: `0` at the frame's edge, otherwise a fraction of it.
fn edge(at: f64, size: &str) -> String {
    if at <= 1e-6 {
        "0".to_owned()
    } else {
        format!("{}*{size}", num(at))
    }
}

/// How long a band is: `iw` when it spans the frame, else the fraction, written so that a band that
/// ends at the frame's edge is `iw-0.8*iw` rather than `0.2*iw` — the same value, and both exact.
fn span(from: f64, to: f64, size: &str) -> String {
    if from <= 1e-6 {
        if to >= 1.0 - 1e-6 {
            size.to_owned()
        } else {
            format!("{}*{size}", num(to))
        }
    } else if to >= 1.0 - 1e-6 {
        format!("{size}-{}*{size}", num(from))
    } else {
        format!("{}*{size}", num(to - from))
    }
}

// ---- Hue/Saturation -----------------------------------------------------------------------

/// The Hue/Saturation shifts, master first, then the six bands in `Range.allCases` order
/// (`ClipEffects.swift:73`).
///
/// Swift sums every band's contribution and applies the sum once, in HSL (`:70-91`). ffmpeg has no
/// per-pixel HSL detour that takes a hue window, so the master and each band go through
/// `huesaturation` one after another; the difference is that overlapping bands compound instead of
/// adding up (a colour sitting between Yellows and Greens gets both shifts applied in turn rather
/// than their sum applied once). For the usual case — one or two bands moved, or only master — the
/// two agree.
fn adjust_chain(hue_saturation: Option<&HueSaturation>) -> String {
    let Some(hue_saturation) = hue_saturation else {
        return String::new();
    };
    if !hue_saturation.on || hue_saturation.is_neutral() {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::with_capacity(7);
    parts.push(master_filters(hue_saturation.shift(HueRange::Master)));
    for range in HueRange::ALL {
        if range != HueRange::Master {
            parts.push(band_filters(range, hue_saturation.shift(range)));
        }
    }
    join(&parts)
}

/// The master shift: every colour, no window.
///
/// Measured against `huesaturation` on a 360-column hue ramp (ffmpeg 8.1.1, half-saturated
/// colours):
///
/// | what | ffmpeg | Swift (`ClipEffects.swift:86-90`) | delta |
/// |---|---|---|---|
/// | hue, 90° | 90.0° on every hue | `h + 90` | **exact** |
/// | saturation, −50 | s 0.50 → 0.27 | `s * 0.50` = 0.25 | +0.02 |
/// | saturation, +50 | s 0.50 → 0.81 | `s + (1 - s) * 0.5` = 0.75 | +0.06 |
/// | saturation, −100 | s → 0 | `s * 0` = 0 | exact |
/// | saturation, +100 | s → 1 | `s + (1 - s)` = 1 | exact |
///
/// So the filter's saturation is a lerp toward grey/full like Swift's, a little stronger going up
/// (it works in HSV, where the same number is a bigger step at lightness 0.5). Hue, the slider that
/// is easy to get wrong — `hue=h=90` lands 89…114° depending on the hue and drags saturation with
/// it — is exact.
///
/// Lightness has no HSL equivalent in ffmpeg, so it is an RGB lerp toward white (up) or black
/// (down): `val * (1 - dl) + 255 * dl`, or `val * (1 + dl)`. That is exact for a fully saturated
/// colour and for a grey at any lightness; between the two it holds the hue and moves lightness
/// slightly less than Swift, whose HSL value also keeps saturation where the RGB lerp gives a
/// little of it up.
fn master_filters(shift: HueShift) -> String {
    if shift.is_zero() {
        return String::new();
    }
    let hue = shift.hue.clamp(-180.0, 180.0);
    let saturation = (shift.saturation / 100.0).clamp(-1.0, 1.0);
    let lightness = (shift.lightness / 100.0).clamp(-1.0, 1.0);
    let mut parts: Vec<String> = Vec::with_capacity(2);
    if hue.abs() > ZERO || saturation.abs() > ZERO {
        parts.push(format!(
            "huesaturation=colors=a:hue={}:saturation={}:strength=100",
            num(hue),
            num(saturation)
        ));
    }
    if lightness.abs() > ZERO {
        parts.push(lightness_table(lightness));
    }
    join(&parts)
}

/// One band's shift, as a single `huesaturation` limited to that band's colours.
///
/// The window is the filter's own, and it is **not** Swift's taper: measured on the same ramp, a
/// shift on `colors=r` reaches every hue from about 300° to 55° at full strength and nothing beyond
/// 60°, where Swift weighs the band 1 within ±15° of its centre, 0 from ±45°, and fades linearly
/// between (`ClipEffects.swift:76-84`). Two consequences, both visible:
/// - colours up to 60° away from a band's centre take the shift, where Swift would barely move
///   those 45° out;
/// - there is no fade at the band's edge, so the boundary is a step.
///
/// Inside the window the shift is the master's (hue exact, saturation a lerp), and `strength=100` is
/// what makes it the full amount — the option defaults to 1, at which a 30° shift lands as about
/// 16°.
///
/// `lightness` becomes `intensity`, since a band has no other knob. Measured at `intensity=+0.5` on
/// a half-saturated colour: HSL lightness 0.50 → 0.688 (Swift's own formula would say 0.75), and
/// saturation 0.50 → 1.00, so a band's lightness lands softer and more colourful than Core Image's.
/// The direction and the rough size are right; the saturation coupling is not Swift's.
fn band_filters(range: HueRange, shift: HueShift) -> String {
    if shift.is_zero() {
        return String::new();
    }
    let Some(colour) = band_colour(range) else {
        return String::new();
    };
    let hue = shift.hue.clamp(-180.0, 180.0);
    let saturation = (shift.saturation / 100.0).clamp(-1.0, 1.0);
    let intensity = (shift.lightness / 100.0).clamp(-1.0, 1.0);
    let mut options: Vec<String> = Vec::with_capacity(5);
    options.push(format!("colors={colour}"));
    if hue.abs() > ZERO {
        options.push(format!("hue={}", num(hue)));
    }
    if saturation.abs() > ZERO {
        options.push(format!("saturation={}", num(saturation)));
    }
    if intensity.abs() > ZERO {
        options.push(format!("intensity={}", num(intensity)));
    }
    options.push("strength=100".to_owned());
    format!("huesaturation={}", options.join(":"))
}

/// A band's letter in `huesaturation`'s `colors` option, which names the same six colours
/// `Range.hue` puts at 0°, 60°, 120°, 180°, 240° and 300° (`clip.rs:349-359`).
fn band_colour(range: HueRange) -> Option<&'static str> {
    match range {
        HueRange::Master => None,
        HueRange::Reds => Some("r"),
        HueRange::Yellows => Some("y"),
        HueRange::Greens => Some("g"),
        HueRange::Cyans => Some("c"),
        HueRange::Blues => Some("b"),
        HueRange::Magentas => Some("m"),
    }
}

/// A lightness value (−1…1) as one per-channel table: toward white above zero, toward black below.
fn lightness_table(lightness: f64) -> String {
    let expression = if lightness > 0.0 {
        // val * (1 - dl) + 255 * dl: white takes the top of the range.
        format!("val*{}{}", num(1.0 - lightness), signed(lightness * 255.0))
    } else {
        // val * (1 + dl): black takes the bottom.
        format!("val*{}", num(1.0 + lightness))
    };
    format!("lutrgb=r={expression}:g={expression}:b={expression}")
}

// ---- Voice isolation ----------------------------------------------------------------------

/// Voice isolation, as noise reduction.
///
/// Swift splits the clip's sound into a voice stem and the rest and mixes them back
/// (`AudioEnhancer.swift:8-15`, `CompositionBuilder.swift:299-308`) — a source separation ffmpeg
/// cannot do in a filter. Of the two denoisers this machine has, `arnndn` needs a model file it does
/// not have, so `afftdn` it is (`docs/spec-engine.md` §9.1): a stationary-noise FFT denoiser, which
/// is the closest thing to "take the room out from under the voice".
///
/// `amount` 0…100 maps to `nr` 0…30 dB (`afftdn`'s range is 0.01…97, default 12) and the noise floor
/// is pinned at −25 dB. `amount` 0 is off and emits nothing, which is also what Swift's bottom of the
/// slider amounts to.
fn voice_chain(voice: Option<&VoiceIsolation>) -> String {
    let Some(voice) = voice else {
        return String::new();
    };
    if !voice.on {
        return String::new();
    }
    let amount = voice.amount.clamp(0.0, 100.0);
    if amount < 1e-6 {
        return String::new();
    }
    let reduction = (amount * 0.3).clamp(0.01, 97.0);
    format!("afftdn=nr={}:nf=-25", num(reduction))
}

// ---- Formatting ---------------------------------------------------------------------------

/// A number as ffmpeg reads it: four places, never an exponent, and never `-0.0000`.
fn num(value: f64) -> String {
    format!("{:.4}", if value.abs() < ZERO { 0.0 } else { value })
}

/// `+6.1200` or `-6.1200`, so an expression reads as arithmetic rather than `+-`.
fn signed(value: f64) -> String {
    if value < 0.0 {
        format!("-{}", num(-value))
    } else {
        format!("+{}", num(value))
    }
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
    use crate::model::Uuid;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn clip(kind: ClipKind) -> Clip {
        Clip::new(Uuid::new(), kind, 0.0, 4.0)
    }

    fn shift(hue: f64, saturation: f64, lightness: f64) -> HueShift {
        HueShift {
            hue,
            saturation,
            lightness,
        }
    }

    /// A hue/saturation with one band set, the way `set_effects` writes it.
    fn with_band(band: &str, shift: HueShift) -> HueSaturation {
        let mut hue_saturation = HueSaturation::default();
        let mut shifts = BTreeMap::new();
        shifts.insert(band.to_owned(), shift);
        hue_saturation.shifts = shifts;
        hue_saturation
    }

    #[test]
    fn a_clip_with_no_effects_gives_nothing() {
        for kind in [
            ClipKind::Video,
            ClipKind::Audio,
            ClipKind::Image,
            ClipKind::Solid,
            ClipKind::Text,
        ] {
            let clip = clip(kind);
            assert_eq!(video_chain(&clip), "", "{kind:?}");
            assert_eq!(hue_chain(&clip), "", "{kind:?}");
            assert_eq!(mask_chain(&clip), "", "{kind:?}");
            assert_eq!(audio_chain(&clip), "", "{kind:?}");
        }
    }

    #[test]
    fn switched_off_effects_give_nothing() {
        let mut clip = clip(ClipKind::Video);
        let mut hue_saturation = with_band("reds", shift(20.0, 0.0, 0.0));
        hue_saturation.on = false;
        clip.hue_saturation = Some(hue_saturation);
        let mut mask = ClipMask::default();
        mask.on = false;
        clip.mask = Some(mask);
        clip.green_screen = Some(ChromaKey {
            on: false,
            blue: false,
            threshold: 40.0,
            feather: 10.0,
        });
        clip.voice_isolation = Some(VoiceIsolation {
            on: false,
            amount: 100.0,
        });
        assert_eq!(video_chain(&clip), "");
        assert_eq!(audio_chain(&clip), "");
    }

    #[test]
    fn a_neutral_hue_saturation_gives_nothing() {
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(HueSaturation::default());
        assert_eq!(hue_chain(&clip), "");
        // Every band present and every one of them zero is still nothing.
        let mut hue_saturation = HueSaturation::default();
        for band in [
            "master",
            "reds",
            "yellows",
            "greens",
            "cyans",
            "blues",
            "magentas",
        ] {
            hue_saturation
                .shifts
                .insert(band.to_owned(), HueShift::default());
        }
        assert!(hue_saturation.is_neutral());
        clip.hue_saturation = Some(hue_saturation);
        assert_eq!(hue_chain(&clip), "");
    }

    #[test]
    fn the_master_hue_is_a_degree_shift() {
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(with_band("master", shift(90.0, 0.0, 0.0)));
        assert_eq!(
            hue_chain(&clip),
            "huesaturation=colors=a:hue=90.0000:saturation=0.0000:strength=100"
        );
        // Past the slider's ends it is clamped, not passed on as a wilder rotation.
        clip.hue_saturation = Some(with_band("master", shift(-400.0, 0.0, 0.0)));
        assert!(hue_chain(&clip).contains("hue=-180.0000"));
    }

    #[test]
    fn the_master_saturation_is_a_lerp_toward_grey_and_full() {
        // −100 reaches grey exactly; +50 is a half step toward full.
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(with_band("master", shift(0.0, -100.0, 0.0)));
        assert!(hue_chain(&clip).contains("saturation=-1.0000"));
        clip.hue_saturation = Some(with_band("master", shift(0.0, 50.0, 0.0)));
        assert!(hue_chain(&clip).contains("saturation=0.5000"));
        // Both sliders in one filter rather than two, as Swift applies them together.
        assert_eq!(hue_chain(&clip).matches("huesaturation").count(), 1);
    }

    #[test]
    fn the_master_lightness_lerps_toward_white_and_black() {
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(with_band("master", shift(0.0, 0.0, 25.0)));
        // dl = 0.25: val * 0.75 + 63.75, the same table on all three channels so greys stay grey.
        assert_eq!(
            hue_chain(&clip),
            "lutrgb=r=val*0.7500+63.7500:g=val*0.7500+63.7500:b=val*0.7500+63.7500"
        );
        clip.hue_saturation = Some(with_band("master", shift(0.0, 0.0, -25.0)));
        assert_eq!(
            hue_chain(&clip),
            "lutrgb=r=val*0.7500:g=val*0.7500:b=val*0.7500"
        );
    }

    #[test]
    fn each_band_gets_its_letter() {
        for (band, letter) in [
            ("reds", "r"),
            ("yellows", "y"),
            ("greens", "g"),
            ("cyans", "c"),
            ("blues", "b"),
            ("magentas", "m"),
        ] {
            let mut clip = clip(ClipKind::Video);
            clip.hue_saturation = Some(with_band(band, shift(20.0, 0.0, 0.0)));
            let chain = hue_chain(&clip);
            assert_eq!(
                chain,
                format!("huesaturation=colors={letter}:hue=20.0000:strength=100"),
                "{band}"
            );
            // The amount has to be asked for: the option defaults to 1, a fiftieth of the shift.
            assert!(chain.contains("strength=100"), "{band}: {chain}");
        }
    }

    #[test]
    fn a_band_carries_its_three_sliders() {
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(with_band("greens", shift(-10.0, 40.0, 15.0)));
        assert_eq!(
            hue_chain(&clip),
            "huesaturation=colors=g:hue=-10.0000:saturation=0.4000:intensity=0.1500:strength=100"
        );
    }

    #[test]
    fn the_master_comes_before_the_bands() {
        let mut clip = clip(ClipKind::Video);
        let mut hue_saturation = HueSaturation::default();
        hue_saturation
            .shifts
            .insert("master".to_owned(), shift(10.0, 0.0, 0.0));
        hue_saturation
            .shifts
            .insert("blues".to_owned(), shift(-20.0, 0.0, 0.0));
        hue_saturation
            .shifts
            .insert("reds".to_owned(), shift(-5.0, 0.0, 0.0));
        clip.hue_saturation = Some(hue_saturation);
        let chain = hue_chain(&clip);
        let master = chain.find("colors=a:").expect("master");
        let reds = chain.find("colors=r:").expect("reds");
        let blues = chain.find("colors=b:").expect("blues");
        // `Range.allCases` order: master first, then reds … magentas, not the map's own order.
        assert!(master < reds && reds < blues, "{chain}");
    }

    #[test]
    fn only_footage_shifts_hue() {
        // `ClipEffects.adjustTable` is handed `.video`/`.image` only (`TimelineCompositor.swift:74`).
        let hue_saturation = with_band("master", shift(30.0, 0.0, 0.0));
        for kind in [ClipKind::Video, ClipKind::Image] {
            let mut clip = clip(kind);
            clip.hue_saturation = Some(hue_saturation.clone());
            assert!(!hue_chain(&clip).is_empty(), "{kind:?}");
            assert_eq!(video_chain(&clip), hue_chain(&clip), "{kind:?}");
        }
        for kind in [ClipKind::Solid, ClipKind::Text, ClipKind::Audio] {
            let mut clip = clip(kind);
            clip.hue_saturation = Some(hue_saturation.clone());
            assert_eq!(hue_chain(&clip), "", "{kind:?}");
            assert_eq!(video_chain(&clip), "", "{kind:?}");
        }
    }

    #[test]
    fn the_green_screen_is_skipped_not_smeared() {
        // The export's picture chain has no alpha (`export.rs:437-462`, `:748`), so a keying filter
        // would premultiply the clip and the encoder would throw the alpha away: the whole picture
        // darkens and the screen goes black. Nothing is emitted instead.
        let mut clip = clip(ClipKind::Video);
        clip.green_screen = Some(ChromaKey {
            on: true,
            blue: false,
            threshold: 40.0,
            feather: 10.0,
        });
        assert_eq!(video_chain(&clip), "");
        assert_eq!(mask_chain(&clip), "");
        assert!(!video_chain(&clip).contains("chromakey"));
    }

    #[test]
    fn the_key_mapping_is_kept_for_a_graph_that_has_alpha() {
        // threshold and feather are 0…100; `chromakey` wants 0…1.
        let key = ChromaKey {
            on: true,
            blue: false,
            threshold: 40.0,
            feather: 10.0,
        };
        assert_eq!(
            chroma_key_filters(&key),
            "chromakey=color=green:similarity=0.4000:blend=0.1000"
        );
        let blue = ChromaKey {
            on: true,
            blue: true,
            threshold: 75.0,
            feather: 0.0,
        };
        assert_eq!(
            chroma_key_filters(&blue),
            "chromakey=color=blue:similarity=0.7500:blend=0.0000"
        );
        let mut off = key;
        off.on = false;
        assert_eq!(chroma_key_filters(&off), "");
    }

    #[test]
    fn a_mask_blacks_around_its_rectangle() {
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask::default()); // 0.6 × 0.6, centred
        let chain = video_chain(&clip);
        assert_eq!(
            chain,
            "drawbox=x=0:y=0:w=iw:h=0.2000*ih:c=black:t=fill,\
             drawbox=x=0:y=0.8000*ih:w=iw:h=ih-0.8000*ih:c=black:t=fill,\
             drawbox=x=0:y=0.2000*ih:w=0.2000*iw:h=0.6000*ih:c=black:t=fill,\
             drawbox=x=0.8000*iw:y=0.2000*ih:w=iw-0.8000*iw:h=0.6000*ih:c=black:t=fill"
        );
        // Four filled boxes, black, and nothing that changes the frame's size or format.
        assert_eq!(chain.matches("t=fill").count(), 4);
        for absent in ["crop", "pad", "format=", "geq", "alpha"] {
            assert!(!chain.contains(absent), "{absent} in {chain}");
        }
    }

    #[test]
    fn a_mask_at_the_frames_edge_needs_fewer_bands() {
        // Half the frame, the left half: only the band to its right is left over.
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask {
            x: 0.25,
            y: 0.5,
            width: 0.5,
            height: 1.0,
            ..ClipMask::default()
        });
        assert_eq!(
            video_chain(&clip),
            "drawbox=x=0.5000*iw:y=0:w=iw-0.5000*iw:h=ih:c=black:t=fill"
        );
        // A mask that covers the frame is no mask at all.
        clip.mask = Some(ClipMask {
            x: 0.5,
            y: 0.5,
            width: 1.0,
            height: 1.0,
            ..ClipMask::default()
        });
        assert_eq!(video_chain(&clip), "");
    }

    #[test]
    fn keeping_the_outside_blacks_the_window_instead() {
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask {
            keep_outside: true,
            ..ClipMask::default()
        });
        assert_eq!(
            video_chain(&clip),
            "drawbox=x=0.2000*iw:y=0.2000*ih:w=0.6000*iw:h=0.6000*ih:c=black:t=fill"
        );
        // Zero-sized: nothing to black, so nothing is drawn.
        clip.mask = Some(ClipMask {
            keep_outside: true,
            width: 0.0,
            ..ClipMask::default()
        });
        assert_eq!(video_chain(&clip), "");
    }

    #[test]
    fn what_drawbox_cannot_do_is_left_out_rather_than_faked() {
        // corners, feather and rotation have no `drawbox` equivalent: the rectangle stands, and
        // none of the three leaks into a filter that would not do what its name says.
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask {
            corners: 100.0,
            feather: 40.0,
            rotation: 45.0,
            shadow: Some(60.0),
            ..ClipMask::default()
        });
        let chain = video_chain(&clip);
        assert_eq!(chain.matches("drawbox").count(), 4);
        for absent in ["geq", "gblur", "rotate", "alpha", "pad", "crop"] {
            assert!(!chain.contains(absent), "{absent} in {chain}");
        }
    }

    #[test]
    fn solids_and_images_take_a_mask_but_not_a_hue_shift() {
        // `TimelineCompositor.swift:69-76`: the mask is for video, images and solids; the adjust
        // cube is for footage alone.
        for kind in [ClipKind::Video, ClipKind::Image, ClipKind::Solid] {
            let mut clip = clip(kind);
            clip.mask = Some(ClipMask::default());
            clip.hue_saturation = Some(with_band("master", shift(10.0, 0.0, 0.0)));
            let chain = video_chain(&clip);
            assert!(chain.contains("drawbox"), "{kind:?}");
            assert_eq!(
                chain.contains("huesaturation"),
                kind != ClipKind::Solid,
                "{kind:?}"
            );
        }
        // A title has neither.
        let mut title = clip(ClipKind::Text);
        title.mask = Some(ClipMask::default());
        title.hue_saturation = Some(with_band("master", shift(10.0, 0.0, 0.0)));
        assert_eq!(video_chain(&title), "");
    }

    #[test]
    fn the_mask_is_painted_over_the_colour() {
        // Swift masks first and shifts colour after (`TimelineCompositor.swift:345-374`); over what
        // the mask keeps the two commute, and painting the mask last is what keeps the border black
        // when a lightness slider lifts every black.
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask::default());
        clip.hue_saturation = Some(with_band("master", shift(10.0, 0.0, 25.0)));
        let chain = video_chain(&clip);
        let hue = chain.find("huesaturation").expect("hue");
        let mask = chain.find("drawbox").expect("mask");
        assert!(hue < mask, "{chain}");
        // The two halves a caller can put a grade between.
        assert_eq!(video_chain(&clip), join(&[hue_chain(&clip), mask_chain(&clip)]));
        assert!(mask_chain(&clip).contains("drawbox"));
        assert!(!mask_chain(&clip).contains("huesaturation"));
        assert!(hue_chain(&clip).contains("huesaturation"));
        assert!(!hue_chain(&clip).contains("drawbox"));
    }

    #[test]
    fn voice_isolation_maps_its_amount_to_noise_reduction() {
        let mut clip = clip(ClipKind::Audio);
        // The default amount is everything.
        clip.voice_isolation = Some(VoiceIsolation {
            on: true,
            amount: 100.0,
        });
        assert_eq!(audio_chain(&clip), "afftdn=nr=30.0000:nf=-25");
        clip.voice_isolation = Some(VoiceIsolation {
            on: true,
            amount: 50.0,
        });
        assert_eq!(audio_chain(&clip), "afftdn=nr=15.0000:nf=-25");
        // Zero is off.
        clip.voice_isolation = Some(VoiceIsolation {
            on: true,
            amount: 0.0,
        });
        assert_eq!(audio_chain(&clip), "");
        // Past the top of the slider it stays inside `afftdn`'s own range.
        clip.voice_isolation = Some(VoiceIsolation {
            on: true,
            amount: 500.0,
        });
        assert_eq!(audio_chain(&clip), "afftdn=nr=30.0000:nf=-25");
    }

    #[test]
    fn a_video_clips_own_sound_isolates_and_a_titles_does_not() {
        let voice = VoiceIsolation {
            on: true,
            amount: 80.0,
        };
        for kind in [ClipKind::Video, ClipKind::Audio] {
            let mut clip = clip(kind);
            clip.voice_isolation = Some(voice);
            assert_eq!(audio_chain(&clip), "afftdn=nr=24.0000:nf=-25", "{kind:?}");
        }
        for kind in [ClipKind::Image, ClipKind::Solid, ClipKind::Text] {
            let mut clip = clip(kind);
            clip.voice_isolation = Some(voice);
            assert_eq!(audio_chain(&clip), "", "{kind:?}");
        }
    }

    #[test]
    fn nothing_arrives_as_an_exponent_or_a_negative_zero() {
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(HueSaturation {
            on: true,
            shifts: [
                ("master".to_owned(), shift(-180.0, -100.0, -100.0)),
                ("reds".to_owned(), shift(180.0, 100.0, 100.0)),
                ("magentas".to_owned(), shift(0.00001, 0.00001, 0.00001)),
            ]
            .into_iter()
            .collect(),
        });
        clip.mask = Some(ClipMask::default());
        let chain = video_chain(&clip);
        let bytes = chain.as_bytes();
        assert!(
            !(1..bytes.len())
                .any(|index| matches!(bytes[index], b'e' | b'E') && bytes[index - 1].is_ascii_digit()),
            "{chain}"
        );
        assert!(!chain.contains("-0.0000"), "{chain}");
        assert!(!chain.contains("+-"), "{chain}");
        // A shift below the printed resolution is left out rather than written as zero.
        assert!(!chain.contains("hue=0.0000:"), "{chain}");
        assert!(!chain.contains("saturation=0.0000:"), "{chain}");
    }

    // ---- ffmpeg -----------------------------------------------------------------------------

    /// Where ffmpeg lives, the same rule `frame.rs` and `grade.rs` use.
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

    /// The brief's test pattern: colour bars on top, grey steps below.
    const TESTCARD: &str = "testsrc2=size=320x180:duration=0.1:rate=10";

    /// One frame of `source` through `chain`, as raw rgb24, or `None` when ffmpeg cannot run or
    /// refused the graph.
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

    /// The mean of each channel, 0…255.
    fn mean(pixels: &[u8]) -> [f64; 3] {        let mut sum = [0.0; 3];
        for pixel in pixels.chunks_exact(3) {
            for channel in 0..3 {
                sum[channel] += f64::from(pixel[channel]);
            }
        }
        let count = (pixels.len() / 3).max(1) as f64;
        [sum[0] / count, sum[1] / count, sum[2] / count]
    }

    /// The hue of a pixel in degrees, 0…360.
    fn hue_of(r: u8, g: u8, b: u8) -> f64 {
        let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
        let high = r.max(g).max(b);
        let low = r.min(g).min(b);
        if high - low < 1e-9 {
            return 0.0;
        }
        let d = high - low;
        let hue = if high == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if high == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        hue * 60.0
    }

    /// How much of the picture moved by more than eight levels.
    fn moved(a: &[u8], b: &[u8]) -> f64 {
        let total = a.len().min(b.len()).max(1) as f64;
        let moved = a
            .iter()
            .zip(b)
            .filter(|(one, other)| (i64::from(**one) - i64::from(**other)).abs() > 8)
            .count() as f64;
        moved / total
    }

    /// A flat colour through `chain`, as its one pixel.
    fn flat(colour: &str, chain: &str) -> [u8; 3] {
        let source = format!("color=c={colour}:size=16x16:duration=0.04:rate=10");
        let pixels = frame(&source, chain).expect("a flat colour through the chain");
        [pixels[0], pixels[1], pixels[2]]
    }

    /// One frame as the encoder sees it — raw `yuv420p`, luma first — which is the format
    /// `export.rs:748` asks for.
    fn frame_yuv(source: &str, chain: &str) -> Option<Vec<u8>> {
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
            ["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"].map(String::from),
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

    #[test]
    fn ffmpeg_actually_shifts_the_hue_and_the_saturation() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the real chain goes unchecked");
            return;
        }
        // The brief's example: a 90° turn with the saturation at twice the distance from grey.
        let mut clip = clip(ClipKind::Video);
        clip.hue_saturation = Some(with_band("master", shift(90.0, 100.0, 0.0)));
        let chain = video_chain(&clip);
        assert!(!chain.is_empty());
        eprintln!("hue chain: {chain}");

        let plain = frame(TESTCARD, "").expect("the test pattern on its own");
        let shifted = frame(TESTCARD, &chain).expect("the shifted test pattern");
        assert_eq!(
            plain.len(),
            shifted.len(),
            "the chain changed the frame's size"
        );

        // Not the original: most of the card moved.
        let moved = moved(&plain, &shifted);
        assert!(
            moved > 0.5,
            "only {:.1}% of the channels moved: {chain}",
            moved * 100.0
        );

        // Not black and not blown out either.
        let after = mean(&shifted);
        for channel in 0..3 {
            assert!(
                after[channel] > 12.0 && after[channel] < 250.0,
                "channel {channel} averages {:.1}: {chain}",
                after[channel]
            );
        }

        // A red bar turned by the master's 90° lands on the green side of the wheel; a blue bar
        // near 330°.
        let red = flat("0xFF0000", &chain);
        let red_hue = hue_of(red[0], red[1], red[2]);
        assert!(
            (red_hue - 90.0).abs() < 12.0,
            "red came out at {red_hue:.0}°: {red:?}"
        );
        let blue = flat("0x0000FF", &chain);
        let blue_hue = hue_of(blue[0], blue[1], blue[2]);
        assert!(
            (blue_hue - 330.0).abs() < 12.0,
            "blue came out at {blue_hue:.0}°: {blue:?}"
        );

        // Leave the frame behind for a look at it.
        let out = std::env::temp_dir().join("editroom-effects");
        std::fs::create_dir_all(&out).expect("a place to write the frame");
        let png = out.join("hue-and-saturation.png");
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
        eprintln!("shifted frame: {}", png.display());
    }

    #[test]
    fn ffmpeg_draws_the_mask_as_black_around_the_window() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the mask goes unchecked");
            return;
        }
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask::default());
        let chain = video_chain(&clip);
        let plain = frame(TESTCARD, "").expect("the test pattern on its own");
        let masked = frame(TESTCARD, &chain).expect("the masked test pattern");
        assert_eq!(
            plain.len(),
            masked.len(),
            "the mask changed the frame's size"
        );

        // The corners are black; the window in the middle is the picture, unchanged.
        let (w, h) = (320usize, 180usize);
        let at = |x: usize, y: usize, pixels: &[u8]| {
            let i = (y * w + x) * 3;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        for (x, y) in [(2, 2), (w - 3, 2), (2, h - 3), (w - 3, h - 3), (w / 2, 2)] {
            let corner = at(x, y, &masked);
            assert!(
                corner.iter().all(|value| *value < 24),
                "({x},{y}) is {corner:?}, not black: {chain}"
            );
        }
        for (x, y) in [(w / 2, h / 2), (70, 40), (250, 140)] {
            assert_eq!(
                at(x, y, &masked),
                at(x, y, &plain),
                "the window at ({x},{y}) changed: {chain}"
            );
        }

        // Leave the frame behind for a look at it.
        let out = std::env::temp_dir().join("editroom-effects");
        std::fs::create_dir_all(&out).expect("a place to write the frame");
        let png = out.join("masked.png");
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
        eprintln!("masked frame: {}", png.display());
    }

    #[test]
    fn ffmpeg_keeps_the_border_black_in_the_format_the_exporter_writes() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the yuv pass goes unchecked");
            return;
        }
        // `drawbox=c=black` has to land on the *black of this frame's range*, not on some grey that
        // only looked black in rgb: the export encodes `yuv420p` (`export.rs:748`), where studio
        // black is Y = 16 and a full-range frame is Y = 0. Either is fine; 32 is not.
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask::default());
        let chain = video_chain(&clip);
        let (w, h) = (320usize, 180usize);
        let plain = frame_yuv(TESTCARD, "").expect("the test pattern as yuv420p");
        let masked = frame_yuv(TESTCARD, &chain).expect("the masked test pattern as yuv420p");
        assert_eq!(plain.len(), masked.len(), "the mask changed the format");
        let luma = |x: usize, y: usize, pixels: &[u8]| pixels[y * w + x];
        for (x, y) in [(2, 2), (w - 3, 2), (2, h - 3), (w - 3, h - 3)] {
            let value = luma(x, y, &masked);
            assert!(value < 20, "({x},{y}) has Y={value}, not black: {chain}");
        }
        assert_eq!(
            luma(w / 2, h / 2, &masked),
            luma(w / 2, h / 2, &plain),
            "the window's picture changed: {chain}"
        );
    }

    #[test]
    fn ffmpeg_takes_the_whole_chain_at_once() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the joined chain goes unchecked");
            return;
        }
        // A mask, a band and the master in one string: the pieces parse together, in order, and the
        // picture comes out whole — no filter in it needs alpha or a second stream.
        let mut clip = clip(ClipKind::Video);
        clip.mask = Some(ClipMask::default());
        clip.hue_saturation = Some(HueSaturation {
            on: true,
            shifts: [
                ("master".to_owned(), shift(30.0, 20.0, 10.0)),
                ("reds".to_owned(), shift(20.0, 30.0, 15.0)),
                ("blues".to_owned(), shift(-15.0, -40.0, -10.0)),
            ]
            .into_iter()
            .collect(),
        });
        let chain = video_chain(&clip);
        eprintln!("whole chain: {chain}");
        let pixels = frame(TESTCARD, &chain).expect("the whole chain runs");
        assert_eq!(pixels.len(), 320 * 180 * 3);
        let after = mean(&pixels);
        for channel in 0..3 {
            assert!(
                after[channel] > 5.0 && after[channel] < 252.0,
                "channel {channel} averages {:.1}: {chain}",
                after[channel]
            );
        }
        // The border stays black even though the master lightness lifts every black by 25.5 — the
        // mask is painted after it.
        assert!(pixels[0] < 24 && pixels[1] < 24 && pixels[2] < 24, "{chain}");
    }

    #[test]
    fn ffmpeg_takes_the_sound_chain() {
        if !have_ffmpeg() {
            eprintln!("no ffmpeg on this machine, so the sound chain goes unchecked");
            return;
        }
        let mut clip = clip(ClipKind::Audio);
        clip.voice_isolation = Some(VoiceIsolation {
            on: true,
            amount: 60.0,
        });
        let chain = audio_chain(&clip);
        assert_eq!(chain, "afftdn=nr=18.0000:nf=-25");
        let out = Command::new(ffmpeg())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=duration=0.5:amplitude=0.2",
                "-af",
                &chain,
                "-f",
                "null",
                "-",
            ])
            .output()
            .expect("ffmpeg runs the sound chain");
        assert!(
            out.status.success(),
            "ffmpeg refused {chain}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
