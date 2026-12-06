//! The timeline's clips and everything a clip can carry: text styles, fades, transitions, masks,
//! colour, transforms, speed ramps. Field for field from `Model/Project.swift`, with the JSON key
//! names Swift's `Codable` writes — including the ones a naive `camelCase` rename gets wrong
//! (`trackID`, `gainDB`, `linkID`, `assetID`, `inFrom` …), so every field names its key.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::id::Uuid;

/// Seconds. Swift keeps every time as a `Double`, and `Project.snapFrame` rounds with
/// `(t * fps).rounded() / fps`, so a `Duration` would only get in the way. (`Project.swift:553`.)
pub type Seconds = f64;

/// A colour with 0…1 components. (`Project.swift:6`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Rgba {
        Rgba { r, g, b, a }
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Rgba::WHITE
    }
}

/// What a clip is. (`Project.swift:44`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    Video,
    Audio,
    Image,
    Solid,
    Text,
}

impl ClipKind {
    /// The track a clip of this kind belongs on. (`Project.swift:46`.)
    pub fn track_kind(self) -> TrackKind {
        match self {
            ClipKind::Audio => TrackKind::Audio,
            _ => TrackKind::Video,
        }
    }

    /// Whether the clip plays a source file. (`Project.swift:47`.)
    pub fn uses_source(self) -> bool {
        matches!(self, ClipKind::Video | ClipKind::Audio)
    }
}

/// Which kind of track. (`Project.swift:12`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
}

/// The title on a text clip. (`Project.swift:50`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    #[serde(default = "text_default")]
    pub string: String,
    /// Empty means the system font.
    #[serde(rename = "fontName", default = "helvetica")]
    pub font_name: String,
    #[serde(default = "yes")]
    pub bold: bool,
    /// Point size on a 1080-pixel-tall frame.
    #[serde(default = "text_size")]
    pub size: f64,
    #[serde(default = "white")]
    pub color: Rgba,
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<TextOutline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<TextShadow>,
}

fn text_default() -> String {
    "Text".to_owned()
}
fn helvetica() -> String {
    "Helvetica".to_owned()
}
fn yes() -> bool {
    true
}
fn text_size() -> f64 {
    110.0
}
fn white() -> Rgba {
    Rgba::WHITE
}
fn half() -> f64 {
    0.5
}
pub(crate) fn one() -> f64 {
    1.0
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            string: text_default(),
            font_name: helvetica(),
            bold: true,
            size: text_size(),
            color: Rgba::WHITE,
            x: 0.5,
            y: 0.5,
            outline: None,
            shadow: None,
        }
    }
}

/// (`Project.swift:70`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextOutline {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "black")]
    pub color: Rgba,
    #[serde(default = "six")]
    pub width: f64,
}

fn black() -> Rgba {
    Rgba::BLACK
}
fn six() -> f64 {
    6.0
}

/// (`Project.swift:78`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextShadow {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "black")]
    pub color: Rgba,
    #[serde(default = "point_six")]
    pub opacity: f64,
    #[serde(default = "fourteen")]
    pub blur: f64,
    #[serde(default = "five")]
    pub distance: f64,
}

fn point_six() -> f64 {
    0.6
}
fn fourteen() -> f64 {
    14.0
}
fn five() -> f64 {
    5.0
}

/// How a fade eases. (`Project.swift:86`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FadeCurve {
    Linear,
    EaseIn,
    EaseOut,
    Smooth,
}

impl FadeCurve {
    /// The name the inspector shows, which is not the raw value. (`Project.swift:89`.)
    pub fn label(self) -> &'static str {
        match self {
            FadeCurve::Linear => "Linear",
            FadeCurve::EaseIn => "Exponential",
            FadeCurve::EaseOut => "Logarithmic",
            FadeCurve::Smooth => "S-Curve",
        }
    }

    /// (`Project.swift:99`.)
    pub fn apply(self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        match self {
            FadeCurve::Linear => x,
            FadeCurve::EaseIn => x * x * x,
            FadeCurve::EaseOut => 1.0 - (1.0 - x).powi(3),
            FadeCurve::Smooth => x * x * (3.0 - 2.0 * x),
        }
    }
}

/// (`Project.swift:241`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionKind {
    Dissolve,
    DipToBlack,
    Wipe,
}

impl TransitionKind {
    pub fn label(self) -> &'static str {
        match self {
            TransitionKind::Dissolve => "Dissolve",
            TransitionKind::DipToBlack => "Dip to Black",
            TransitionKind::Wipe => "Wipe",
        }
    }
}

/// (`Project.swift:253`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    #[serde(default = "dissolve")]
    pub kind: TransitionKind,
    /// Seconds, possibly shortened by the clip's length.
    #[serde(default = "half_second")]
    pub duration: f64,
}

fn dissolve() -> TransitionKind {
    TransitionKind::Dissolve
}
fn half_second() -> f64 {
    0.5
}

impl Default for Transition {
    fn default() -> Self {
        Transition {
            kind: TransitionKind::Dissolve,
            duration: 0.5,
        }
    }
}

/// The source of a reversed copy, written by older versions. (`Project.swift:279`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReverseSource {
    #[serde(rename = "assetID")]
    pub asset_id: Uuid,
    #[serde(rename = "sourceStart")]
    pub source_start: Seconds,
}

/// A rectangular mask over the picture. (`Project.swift:288`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClipMask {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "half")]
    pub x: f64,
    #[serde(default = "half")]
    pub y: f64,
    #[serde(default = "point_six")]
    pub width: f64,
    #[serde(default = "point_six")]
    pub height: f64,
    /// Degrees clockwise.
    #[serde(default)]
    pub rotation: f64,
    /// Feathering, in points on a 1080-pixel frame.
    #[serde(default)]
    pub feather: f64,
    /// 0…100, where 100 is a full circle.
    #[serde(default)]
    pub corners: f64,
    #[serde(rename = "keepOutside", default)]
    pub keep_outside: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<f64>,
}

impl Default for ClipMask {
    fn default() -> Self {
        ClipMask {
            on: true,
            x: 0.5,
            y: 0.5,
            width: 0.6,
            height: 0.6,
            rotation: 0.0,
            feather: 0.0,
            corners: 0.0,
            keep_outside: false,
            shadow: None,
        }
    }
}

/// A band of hues the colour controls work on. (`Project.swift:312`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HueRange {
    Master,
    Reds,
    Yellows,
    Greens,
    Cyans,
    Blues,
    Magentas,
}

impl HueRange {
    pub const ALL: [HueRange; 7] = [
        HueRange::Master,
        HueRange::Reds,
        HueRange::Yellows,
        HueRange::Greens,
        HueRange::Cyans,
        HueRange::Blues,
        HueRange::Magentas,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HueRange::Master => "Master",
            HueRange::Reds => "Reds",
            HueRange::Yellows => "Yellows",
            HueRange::Greens => "Greens",
            HueRange::Cyans => "Cyans",
            HueRange::Blues => "Blues",
            HueRange::Magentas => "Magentas",
        }
    }

    /// Where the band sits on the colour wheel, in degrees; master has no place. (`Project.swift:322`.)
    pub fn hue(self) -> Option<f64> {
        match self {
            HueRange::Master => None,
            HueRange::Reds => Some(0.0),
            HueRange::Yellows => Some(60.0),
            HueRange::Greens => Some(120.0),
            HueRange::Cyans => Some(180.0),
            HueRange::Blues => Some(240.0),
            HueRange::Magentas => Some(300.0),
        }
    }
}

/// (`Project.swift:328`.)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct HueShift {
    /// Degrees, −180…180.
    #[serde(default)]
    pub hue: f64,
    /// −100…100.
    #[serde(default)]
    pub saturation: f64,
    /// −100…100.
    #[serde(default)]
    pub lightness: f64,
}

impl HueShift {
    pub fn is_zero(self) -> bool {
        self.hue == 0.0 && self.saturation == 0.0 && self.lightness == 0.0
    }
}

/// (`Project.swift:311`.) The shifts are an object keyed by band name, because `Range` is
/// `CodingKeyRepresentable` in Swift; a `BTreeMap` of the raw names serialises the same way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HueSaturation {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default)]
    pub shifts: BTreeMap<String, HueShift>,
}

impl Default for HueSaturation {
    fn default() -> Self {
        HueSaturation {
            on: true,
            shifts: BTreeMap::new(),
        }
    }
}

impl HueSaturation {
    pub fn shift(&self, range: HueRange) -> HueShift {
        let key = match serde_json::to_value(range) {
            Ok(serde_json::Value::String(key)) => key,
            _ => return HueShift::default(),
        };
        self.shifts.get(&key).copied().unwrap_or_default()
    }

    pub fn is_neutral(&self) -> bool {
        self.shifts.values().all(|shift| shift.is_zero())
    }
}

/// (`Project.swift:346`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LevelsAdjust {
    #[serde(default = "yes")]
    pub on: bool,
    /// 0…255.
    #[serde(default)]
    pub black: f64,
    #[serde(default = "two_fifty_five")]
    pub white: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midtones: Option<f64>,
}

fn two_fifty_five() -> f64 {
    255.0
}

impl Default for LevelsAdjust {
    fn default() -> Self {
        LevelsAdjust {
            on: true,
            black: 0.0,
            white: 255.0,
            midtones: None,
        }
    }
}

impl LevelsAdjust {
    /// `midtones` read as a gamma, kept inside 0.01…9.99. (`Project.swift:353`.)
    pub fn gamma(self) -> f64 {
        (self.midtones.unwrap_or(1.0)).clamp(0.01, 9.99)
    }

    pub fn is_neutral(self) -> bool {
        self.black == 0.0 && self.white == 255.0 && self.midtones.is_none()
    }
}

/// (`Project.swift:379`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceIsolation {
    #[serde(default = "yes")]
    pub on: bool,
    /// 0…100.
    #[serde(default = "hundred")]
    pub amount: f64,
}

fn hundred() -> f64 {
    100.0
}

/// (`Project.swift:389`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChromaKey {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default)]
    pub blue: bool,
    /// 0…100.
    #[serde(default = "forty")]
    pub threshold: f64,
    /// 0…100.
    #[serde(default = "ten")]
    pub feather: f64,
}

fn forty() -> f64 {
    40.0
}
fn ten() -> f64 {
    10.0
}

/// How a zoom move travels. (`ZoomMove.swift`.) The raw values are not the case names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZoomMode {
    #[serde(rename = "in")]
    ZoomIn,
    #[serde(rename = "inOut")]
    InOut,
    #[serde(rename = "out")]
    ZoomOut,
}

/// A four-point zoom. (`ZoomMove.swift:14`.) The points are seconds from the clip's start.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoomMove {
    pub mode: ZoomMode,
    /// Absent in older files; `None` means the move starts from the clip's own scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    pub p1: f64,
    pub p2: f64,
    pub p3: f64,
    pub p4: f64,
    #[serde(default)]
    pub smooth: bool,
}

/// A four-point pan along one axis. (`ZoomMove.swift:97`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AxisMove {
    pub mode: ZoomMode,
    pub from: f64,
    pub p1: f64,
    pub p2: f64,
    pub p3: f64,
    pub p4: f64,
    #[serde(default)]
    pub smooth: bool,
}

/// (`Project.swift:397`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClipTransform {
    /// 1 = fit the frame.
    #[serde(default = "one")]
    pub scale: f64,
    /// A fraction of the frame's width, positive to the right.
    #[serde(default)]
    pub x: f64,
    /// Positive downwards.
    #[serde(default)]
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<ZoomMove>,
    #[serde(rename = "xMove", default, skip_serializing_if = "Option::is_none")]
    pub x_move: Option<AxisMove>,
    #[serde(rename = "yMove", default, skip_serializing_if = "Option::is_none")]
    pub y_move: Option<AxisMove>,
}

impl Default for ClipTransform {
    fn default() -> Self {
        Self {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            zoom: None,
            x_move: None,
            y_move: None,
        }
    }
}

impl ClipTransform {
    pub const SCALE_RANGE: std::ops::RangeInclusive<f64> = 0.05..=10.0;

    pub fn is_identity(self) -> bool {
        self == ClipTransform::default()
    }

    pub fn is_animated(self) -> bool {
        self.zoom.is_some() || self.x_move.is_some() || self.y_move.is_some()
    }

    /// Shifts animated move points when a clip's head is trimmed by `delta` seconds.
    pub fn shift(&mut self, delta: f64, duration: f64) {
        if delta.abs() <= 1e-9 {
            return;
        }
        if let Some(z) = self.zoom.as_mut() {
            z.p1 -= delta;
            z.p2 -= delta;
            z.p3 -= delta;
            z.p4 -= delta;
        }
        if let Some(xm) = self.x_move.as_mut() {
            xm.p1 -= delta;
            xm.p2 -= delta;
            xm.p3 -= delta;
            xm.p4 -= delta;
        }
        if let Some(ym) = self.y_move.as_mut() {
            ym.p1 -= delta;
            ym.p2 -= delta;
            ym.p3 -= delta;
            ym.p4 -= delta;
        }
        self.fit(duration);
    }

    /// Keeps animated move points ordered inside `0..=duration` (`ZoomMove.swift`).
    pub fn fit(&mut self, duration: f64) {
        let dur = duration.max(0.01);
        let clamp4 = |p1: &mut f64, p2: &mut f64, p3: &mut f64, p4: &mut f64| {
            *p1 = p1.clamp(0.0, dur);
            *p2 = p2.clamp(*p1, dur);
            *p3 = p3.clamp(*p2, dur);
            *p4 = p4.clamp(*p3, dur);
        };
        if let Some(z) = self.zoom.as_mut() {
            clamp4(&mut z.p1, &mut z.p2, &mut z.p3, &mut z.p4);
        }
        if let Some(xm) = self.x_move.as_mut() {
            clamp4(&mut xm.p1, &mut xm.p2, &mut xm.p3, &mut xm.p4);
        }
        if let Some(ym) = self.y_move.as_mut() {
            clamp4(&mut ym.p1, &mut ym.p2, &mut ym.p3, &mut ym.p4);
        }
    }

    /// Evaluates `(scale, x, y)` at `local_t` seconds from the clip's start (`ZoomMove.swift`).
    pub fn at(self, local_t: f64) -> (f64, f64, f64) {
        let ease = |u: f64, smooth: bool| {
            let u = u.clamp(0.0, 1.0);
            if smooth { u * u * (3.0 - 2.0 * u) } else { u }
        };
        let eval_curve = |mode: ZoomMode, p1: f64, p2: f64, p3: f64, p4: f64, smooth: bool| -> f64 {
            match mode {
                ZoomMode::ZoomIn => {
                    if local_t <= p1 { 0.0 }
                    else if local_t >= p2 || (p2 - p1).abs() < 1e-6 { 1.0 }
                    else { ease((local_t - p1) / (p2 - p1), smooth) }
                }
                ZoomMode::ZoomOut => {
                    if local_t <= p3 { 1.0 }
                    else if local_t >= p4 || (p4 - p3).abs() < 1e-6 { 0.0 }
                    else { 1.0 - ease((local_t - p3) / (p4 - p3), smooth) }
                }
                ZoomMode::InOut => {
                    if local_t <= p1 { 0.0 }
                    else if local_t < p2 && (p2 - p1).abs() >= 1e-6 {
                        ease((local_t - p1) / (p2 - p1), smooth)
                    } else if local_t <= p3 {
                        1.0
                    } else if local_t < p4 && (p4 - p3).abs() >= 1e-6 {
                        1.0 - ease((local_t - p3) / (p4 - p3), smooth)
                    } else {
                        0.0
                    }
                }
            }
        };
        let base_scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let scale = if let Some(z) = self.zoom {
            let from = z.from.unwrap_or(1.0).clamp(0.05, 10.0);
            let k = eval_curve(z.mode, z.p1, z.p2, z.p3, z.p4, z.smooth);
            from + (base_scale - from) * k
        } else {
            base_scale
        };
        let x = if let Some(xm) = self.x_move {
            let k = eval_curve(xm.mode, xm.p1, xm.p2, xm.p3, xm.p4, xm.smooth);
            xm.from + (self.x - xm.from) * k
        } else {
            self.x
        };
        let y = if let Some(ym) = self.y_move {
            let k = eval_curve(ym.mode, ym.p1, ym.p2, ym.p3, ym.p4, ym.smooth);
            ym.from + (self.y - ym.from) * k
        } else {
            self.y
        };
        (scale, x, y)
    }
}

/// A four-point speed curve, in source seconds. (`SpeedRamp.swift:7`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeedRamp {
    #[serde(rename = "inFrom")]
    pub in_from: f64,
    #[serde(rename = "inTo")]
    pub in_to: f64,
    #[serde(rename = "outFrom")]
    pub out_from: f64,
    #[serde(rename = "outTo")]
    pub out_to: f64,
    #[serde(rename = "startSpeed")]
    pub start_speed: f64,
    #[serde(rename = "endSpeed")]
    pub end_speed: f64,
}

/// A point on a colour wheel. (`ColorGrade.swift:70`.)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WheelPoint {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

/// The colour grade. (`ColorGrade.swift:4`.) Its decoder fills in what older files lack, which is
/// what `#[serde(default)]` on each field does here.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ColorGrade {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    #[serde(rename = "lookIntensity", default = "one")]
    pub look_intensity: f64,
    #[serde(default)]
    pub exposure: f64,
    #[serde(default)]
    pub contrast: f64,
    #[serde(default)]
    pub saturation: f64,
    #[serde(default)]
    pub temperature: f64,
    #[serde(default)]
    pub tint: f64,
    #[serde(default)]
    pub shadows: WheelPoint,
    #[serde(default)]
    pub midtones: WheelPoint,
    #[serde(default)]
    pub highlights: WheelPoint,
    #[serde(rename = "shadowsLevel", default)]
    pub shadows_level: f64,
    #[serde(rename = "midtonesLevel", default)]
    pub midtones_level: f64,
    #[serde(rename = "highlightsLevel", default)]
    pub highlights_level: f64,
    #[serde(default)]
    pub off: bool,
}

impl ColorGrade {
    /// Whether the grade changes nothing. (`ColorGrade.swift:32`.)
    pub fn is_neutral(&self) -> bool {
        self.look.is_none()
            && self.exposure == 0.0
            && self.contrast == 0.0
            && self.saturation == 0.0
            && self.temperature == 0.0
            && self.tint == 0.0
            && self.shadows == WheelPoint::default()
            && self.midtones == WheelPoint::default()
            && self.highlights == WheelPoint::default()
            && self.shadows_level == 0.0
            && self.midtones_level == 0.0
            && self.highlights_level == 0.0
    }
}

/// A clip on the timeline. (`Project.swift:145`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    #[serde(default = "Uuid::new")]
    pub id: Uuid,
    #[serde(rename = "trackID")]
    pub track_id: Uuid,
    pub kind: ClipKind,
    #[serde(rename = "assetID", default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<Uuid>,
    pub start: Seconds,
    pub duration: Seconds,
    /// Where in the source the clip starts.
    #[serde(rename = "sourceStart", default)]
    pub source_start: Seconds,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(rename = "fadeIn", default)]
    pub fade_in: Seconds,
    #[serde(rename = "fadeOut", default)]
    pub fade_out: Seconds,
    #[serde(rename = "fadeInCurve", default, skip_serializing_if = "Option::is_none")]
    pub fade_in_curve: Option<FadeCurve>,
    #[serde(rename = "fadeOutCurve", default, skip_serializing_if = "Option::is_none")]
    pub fade_out_curve: Option<FadeCurve>,
    #[serde(rename = "gainDB", default)]
    pub gain_db: f64,
    /// Ties a video clip to its detached audio.
    #[serde(rename = "linkID", default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<Uuid>,
    /// The video's source sound has its own clip and stays separate after unlinking.
    #[serde(rename = "audioSeparated", default, skip_serializing_if = "Option::is_none")]
    pub audio_separated: Option<bool>,
    /// The fill of a solid clip.
    #[serde(default = "clip_colour")]
    pub color: Rgba,
    /// Always written: Swift decodes it with `decode`, not `decodeIfPresent`. (`Project.swift:161`.)
    #[serde(default)]
    pub text: TextStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<ColorGrade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<ClipTransform>,
    #[serde(rename = "transitionIn", default, skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<Transition>,
    /// `true` for a freeze frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeze: Option<bool>,
    #[serde(rename = "reversedFrom", default, skip_serializing_if = "Option::is_none")]
    pub reversed_from: Option<ReverseSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ramp: Option<SpeedRamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captioned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<ClipMask>,
    #[serde(rename = "greenScreen", default, skip_serializing_if = "Option::is_none")]
    pub green_screen: Option<ChromaKey>,
    #[serde(rename = "dropShadow", default, skip_serializing_if = "Option::is_none")]
    pub drop_shadow: Option<TextShadow>,
    #[serde(rename = "hueSaturation", default, skip_serializing_if = "Option::is_none")]
    pub hue_saturation: Option<HueSaturation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<LevelsAdjust>,
    #[serde(rename = "voiceIsolation", default, skip_serializing_if = "Option::is_none")]
    pub voice_isolation: Option<VoiceIsolation>,
}

fn clip_colour() -> Rgba {
    Rgba::new(0.16, 0.16, 0.2, 1.0)
}

impl Clip {
    /// A clip with the defaults Swift's memberwise initialiser would give it.
    pub fn new(track_id: Uuid, kind: ClipKind, start: Seconds, duration: Seconds) -> Clip {
        Clip {
            id: Uuid::new(),
            track_id,
            kind,
            asset_id: None,
            start,
            duration,
            source_start: 0.0,
            speed: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            fade_in_curve: None,
            fade_out_curve: None,
            gain_db: 0.0,
            link_id: None,
            audio_separated: None,
            color: clip_colour(),
            text: TextStyle::default(),
            grade: None,
            transform: None,
            transition_in: None,
            freeze: None,
            reversed_from: None,
            reversed: None,
            ramp: None,
            captioned: None,
            mask: None,
            green_screen: None,
            drop_shadow: None,
            hue_saturation: None,
            levels: None,
            voice_isolation: None,
        }
    }

    /// Where the clip ends on the timeline. (`Project.swift:198`.)
    pub fn end(&self) -> Seconds {
        self.start + self.duration
    }

    /// (`Project.swift:188`.)
    pub fn is_freeze(&self) -> bool {
        self.freeze == Some(true)
    }

    /// (`Project.swift:189`.)
    pub fn plays_backwards(&self) -> bool {
        self.reversed == Some(true)
    }

    /// (`Project.swift:191`.)
    pub fn is_reversed(&self) -> bool {
        self.reversed_from.is_some() || self.plays_backwards()
    }

    /// (`Project.swift:193`.)
    pub fn plays_source(&self) -> bool {
        self.kind.uses_source() && !self.is_freeze()
    }

    /// (`Project.swift:196`.)
    pub fn is_transformable(&self) -> bool {
        matches!(self.kind, ClipKind::Video | ClipKind::Image | ClipKind::Solid)
    }

    pub fn in_curve(&self) -> FadeCurve {
        self.fade_in_curve.unwrap_or(FadeCurve::Linear)
    }

    pub fn out_curve(&self) -> FadeCurve {
        self.fade_out_curve.unwrap_or(FadeCurve::Linear)
    }

    /// How loud this clip is `t` seconds into the timeline, from its fades alone.
    /// (`Project.swift:201`.)
    pub fn fade_gain(&self, t: Seconds) -> f64 {
        let mut gain = 1.0_f64;
        if self.fade_in > 1e-9 {
            gain = gain.min(self.in_curve().apply((t - self.start) / self.fade_in));
        }
        if self.fade_out > 1e-9 {
            gain = gain.min(self.out_curve().apply((self.end() - t) / self.fade_out));
        }
        gain.clamp(0.0, 1.0)
    }

    /// Keeps the fades inside the clip. (`Project.swift:210`.)
    pub fn clamp_fades(&mut self) {
        self.fade_in = self.fade_in.clamp(0.0, self.duration);
        self.fade_out = self.fade_out.clamp(0.0, self.duration - self.fade_in);
    }
}

/// Decibel gain to a linear multiplier; at or below −59.5 dB is silence. (`Project.swift:1286`.)
pub fn db_to_linear(db: f64) -> f64 {
    if db <= -59.5 {
        return 0.0;
    }
    10_f64.powf(db / 20.0)
}

/// Linear multiplier to decibels. The inverse of [`db_to_linear`].
pub fn linear_to_db(gain: f64) -> f64 {
    if gain <= 0.0 {
        return -60.0;
    }
    20.0 * gain.log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_swift_ones() {
        let clip = Clip::new(Uuid::new(), ClipKind::Video, 0.0, 4.0);
        let json = serde_json::to_value(&clip).unwrap();
        let object = json.as_object().unwrap();
        // The three that a naive camelCase rename gets wrong, and the one that must always be there.
        assert!(object.contains_key("trackID"));
        assert!(object.contains_key("gainDB"));
        assert!(object.contains_key("text"));
        assert!(!object.contains_key("gainDb"));
        assert!(!object.contains_key("trackId"));
        // Unset optionals are left out, as Swift leaves the keys out.
        assert!(!object.contains_key("assetID"));
        assert!(!object.contains_key("linkID"));
    }

    #[test]
    fn fades_curve_both_ways() {
        let mut clip = Clip::new(Uuid::new(), ClipKind::Audio, 2.0, 4.0);
        clip.fade_in = 1.0;
        clip.fade_out = 2.0;
        assert_eq!(clip.fade_gain(2.0), 0.0);
        assert_eq!(clip.fade_gain(3.0), 1.0);
        assert!((clip.fade_gain(5.0) - 0.5).abs() < 1e-9);
        clip.clamp_fades();
        assert_eq!(clip.fade_out, 2.0);
    }

    #[test]
    fn decibels_round_trip() {
        assert!((db_to_linear(-6.0) - 0.5011872336272722).abs() < 1e-12);
        assert_eq!(db_to_linear(-60.0), 0.0);
        assert!((linear_to_db(db_to_linear(-12.0)) - -12.0).abs() < 1e-9);
    }
}
