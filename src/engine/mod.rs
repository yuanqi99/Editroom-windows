#![allow(unused_imports)]
//! Re-exports the modules' own items for callers that only need one name.
//! The parts that touch media: probing what a file is, and (later) decoding frames, drawing
//! waveforms, mixing audio and exporting.
//!
//! Everything here shells out to FFmpeg, which is what the editor ships on Windows instead of
//! AVFoundation. `docs/spec-engine.md` §9 maps each macOS capability to its FFmpeg equivalent.

pub mod audio;
pub mod beats;
pub mod captions;
pub mod clock;
pub mod effects;
pub mod export;
pub mod fcpxml;
pub mod frame;
pub mod grade;
pub mod media_worker;
pub mod peaks;
pub mod probe;
pub mod ramp;
pub mod scene_tags;
pub mod strip;
pub mod transcribe;

pub use clock::{Clock, simple_time, timecode};
pub use export::{
    Codec, ExportError, Loudness, Plan, Quality, Settings, Shape, measure_loudness, plan,
    run as run_export,
};
pub use frame::{MediaError, Rgba, fit, frame_at, thumbnail, waveform};
pub use probe::{MediaInfo, ProbeError, display_name, is_media, media_in, probe};
