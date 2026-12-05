//! Drawing a frame into memory instead of a window, so the interface can be checked against the
//! design pixel for pixel — on a build server, in a test, or while a window is in the way.
//!
//! `--shot <path>` renders the editor at its design size at 2× and writes a PNG through ffmpeg.

use std::process::Command;

use cpui::{Context, Offscreen, Snapshot, Theme};

use crate::app::EditroomApp;

/// Renders one frame of `app` at `width` × `height` logical pixels, at `scale`.
pub fn render(app: &mut EditroomApp, width: f32, height: f32, scale: f32, theme: Theme) -> Snapshot {
    let mut target = Offscreen::new(width, height, scale).expect("an offscreen target");
    let mut context = Context::new(theme);
    context.frame(&mut target, app);
    let snapshot = target.snapshot();
    Snapshot {
        pixels: snapshot.pixels.clone(),
        width: snapshot.width,
        height: snapshot.height,
    }
}

/// Writes `snapshot` as a PNG. The pixels go out as raw RGBA and ffmpeg does the encoding, which
/// keeps the dependency list to what the app already ships with.
pub fn write_png(snapshot: &Snapshot, path: &str) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity(snapshot.pixels.len() * 4);
    for pixel in &snapshot.pixels {
        // The canvas keeps its pixels as b | g << 8 | r << 16 | a << 24, little-endian.
        raw.push(((pixel >> 16) & 0xFF) as u8);
        raw.push(((pixel >> 8) & 0xFF) as u8);
        raw.push((pixel & 0xFF) as u8);
        raw.push(((pixel >> 24) & 0xFF) as u8);
    }
    let raw_path = format!("{path}.raw");
    std::fs::write(&raw_path, &raw)?;
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{}x{}", snapshot.width, snapshot.height),
            "-i",
            &raw_path,
            path,
        ])
        .status()?;
    let _ = std::fs::remove_file(&raw_path);
    if !status.success() {
        return Err(std::io::Error::other("ffmpeg could not write the PNG"));
    }
    Ok(())
}
