//! The viewer's picture, drawn straight into a [`Frame`] rather than through a canvas.
//!
//! A decoded frame arrives as RGBA bytes; `Frame::pixels_scaled` copies them into the window with
//! no allocation, no cache and no resampling beyond the one the GPU-less scaler does. That is the
//! path `docs/spec-cpui.md` §5.3 recommends for live preview, and the reason the viewer is a
//! `custom_area` instead of an `ui.image`.

use cpui::{Color, Font, Frame, Rect};

use crate::engine::Rgba;
use crate::theme::Palette;

/// The tag the viewer's area is registered under.
pub const TAG: u32 = 1;
/// How far the picture sits from the panel's edges.
pub const MARGIN: f32 = 18.0;
/// The corner radius the design gives the picture.
const RADIUS: f32 = 10.0;

/// What to draw in the viewer this frame.
pub struct Screen<'a> {
    pub palette: Palette,
    /// The frame at the playhead, if one could be decoded.
    pub picture: Option<&'a Rgba>,
    /// The title playing over the picture, drawn the way a text clip is.
    pub title: &'a str,
    /// Text for the middle of an empty viewer.
    pub empty: &'a str,
}

/// Paints the viewer into `rect`, which the layout has already narrowed to the panel.
pub fn draw(frame: &mut Frame<'_>, rect: Rect, screen: &Screen<'_>) {
    let p = screen.palette;
    // The viewer stays black in every theme, light included (`Theme.swift:111`).
    frame.rect(rect, Color::hex(0x000000));

    // The picture: the largest 16:9 inside the margins, centred.
    let stage = Rect::new(
        rect.x + MARGIN,
        rect.y + MARGIN,
        (rect.w - MARGIN * 2.0).max(0.0),
        (rect.h - MARGIN * 2.0).max(0.0),
    );
    let (pw, ph) = fit_16_9(stage.w, stage.h);
    let picture = Rect::new(
        stage.x + (stage.w - pw) * 0.5,
        stage.y + (stage.h - ph) * 0.5,
        pw,
        ph,
    );

    match screen.picture {
        Some(rgba) => {
            frame.pixels_scaled(picture, rgba.width, rgba.height, &rgba.pixels, rect);
        }
        None => {
            frame.rounded(picture, RADIUS, Color::hex(0x0E0E0E));
            let font = Font::ui(12.0);
            let width = frame.measure(font, screen.empty);
            frame.text(
                font,
                (
                    picture.x + (picture.w - width) * 0.5,
                    picture.y + picture.h * 0.5,
                ),
                screen.empty,
                Color::hex(0x4A4A48),
                rect,
            );
        }
    }

    // The title, in the picture's own frame, as a text clip draws it: 110 points against a
    // 1080-pixel-high frame, white, centred at the clip's own x and y.
    if !screen.title.is_empty() {
        let size = (110.0 / 1080.0 * picture.h).max(9.0);
        let font = Font::ui(size).weight(cpui::FontWeight::BOLD);
        let width = frame.measure(font, screen.title);
        frame.text(
            font,
            (
                picture.x + (picture.w - width) * 0.5,
                picture.y + picture.h * 0.5 + size * 0.35,
            ),
            screen.title,
            Color::hex(0xFFFFFF),
            rect,
        );
    }

    let _ = p;
}

/// The largest 16:9 box that fits inside `wide` × `high`.
pub fn fit_16_9(wide: f32, high: f32) -> (f32, f32) {
    if wide <= 0.0 || high <= 0.0 {
        return (0.0, 0.0);
    }
    if wide / high > 16.0 / 9.0 {
        (high * 16.0 / 9.0, high)
    } else {
        (wide, wide * 9.0 / 16.0)
    }
}
