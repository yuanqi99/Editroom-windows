#![allow(unused_imports)]
//! Re-exports the modules' own items for callers that only need one name.
//! The project and the things it holds, as plain data: what a `.room` file contains, what the
//! timeline edits, and how an edit is undone.

pub mod clip;
pub mod edit;
pub mod file;
pub mod id;
pub mod project;
pub mod undo;

pub use clip::{
    AxisMove, ChromaKey, Clip, ClipKind, ClipMask, ClipTransform, ColorGrade, FadeCurve, HueRange,
    HueSaturation, HueShift, LevelsAdjust, Rgba, ReverseSource, Seconds, SpeedRamp, TextOutline,
    TextShadow, TextStyle, TrackKind, Transition, TransitionKind, VoiceIsolation, WheelPoint,
    ZoomMode, ZoomMove, db_to_linear, linear_to_db,
};
pub use id::Uuid;
pub use project::{
    CaptionFix, CaptionStyle, CaptionTrack, MagicEntry, Marker, MarkerTint, MediaAsset, MediaFolder,
    MediaKind, Project, SavedDocument, Track,
};
pub use undo::History;
