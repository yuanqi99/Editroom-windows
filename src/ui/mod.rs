//! The editor's panels. Each is a canvas that paints one region of the window, so that every pixel
//! matches Editroom's own drawing.

pub mod dialogs;
pub mod hit;
pub mod icons;
pub mod inspector;
pub mod library;
pub mod preview;
pub mod screen;
pub mod splitter;
pub mod timeline;
pub mod title_bar;

use cpui::{Color, Font, Painter, Rect};

use crate::theme::Palette;

/// `Theme.label(_:)` (`Theme.swift:205`): small spaced-out section labels, 10 pt semibold.
pub fn label_font() -> Font {
    Font::ui(10.0).weight(cpui::FontWeight::SEMIBOLD)
}

/// The body size Editroom uses for its lists and fields.
pub fn body_font() -> Font {
    Font::ui(12.0)
}

/// `Theme.mono(_:_:)` (`Theme.swift:210`): timecode, levels, resolution.
pub fn mono_font(size: f32) -> Font {
    Font::mono(size).weight(cpui::FontWeight::MEDIUM)
}

/// Paints `text` with its baseline at `y`, returning the x it ends at.
pub fn text_at(p: &mut Painter<'_>, font: Font, x: f32, baseline: f32, text: &str, color: Color) -> f32 {
    let w = p.measure(font, text);
    p.text(font, (x, baseline), text, color);
    x + w
}

/// The middle of a 1 pt hairline, on the pixel grid.
pub fn hairline_rect(width: f32, height: f32) -> Rect {
    Rect::new(0.0, 0.0, width, height)
}

/// Draws a rounded outline, used for the selected media tile and the focused field.
pub fn stroke_rounded(p: &mut Painter<'_>, rect: Rect, radius: f32, width: f32, color: Color) {
    let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
    // Four edges with the corners left to the circles, as the canvas has no stroke primitive.
    p.rect(Rect::new(x + radius, y, w - radius * 2.0, width), color);
    p.rect(Rect::new(x + radius, y + h - width, w - radius * 2.0, width), color);
    p.rect(Rect::new(x, y + radius, width, h - radius * 2.0), color);
    p.rect(Rect::new(x + w - width, y + radius, width, h - radius * 2.0), color);
}

/// The palette a panel draws with, passed down so each panel stays a free function.
pub type P = Palette;
