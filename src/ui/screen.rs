//! The viewer's picture, drawn straight into a [`Frame`] rather than through a canvas.
//!
//! A decoded frame arrives as RGBA bytes; `Frame::pixels_scaled` copies them into the window with
//! no allocation, no cache and no resampling beyond the one the GPU-less scaler does. That is the
//! path `docs/spec-cpui.md` §5.3 recommends for live preview, and the reason the viewer is a
//! `custom_area` instead of an `ui.image`.

use cpui::{Color, Font, Frame, Rect};

use crate::engine::Rgba;
use crate::theme::Palette;
use crate::ui::library::ThumbLook;

/// The tag the viewer's area is registered under.
pub const TAG: u32 = 1;
/// How far the picture sits from the panel's edges.
pub const MARGIN: f32 = 18.0;
/// The corner radius the design gives the picture.
const RADIUS: f32 = 10.0;

/// Live title overlay rendered in the viewer, matching the active Text clip's style & transform.
pub struct TitleOverlay<'a> {
    pub text: &'a str,
    pub size: f32,
    pub bold: bool,
    pub color: Color,
    pub outline: bool,
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

/// Live caption subtitle overlay matching `project.captions.style`.
pub struct CaptionOverlay<'a> {
    pub text: &'a str,
    pub size: f32,
    pub y: f32,
    pub outline: bool,
}

/// What to draw in the viewer this frame.
pub struct Screen<'a> {
    pub palette: Palette,
    /// The frame at the playhead, if one could be decoded.
    pub picture: Option<&'a Rgba>,
    /// Name of the video clip at the playhead when no decoded frame is available (e.g. sample/offline).
    pub clip_label: Option<&'a str>,
    /// Visual palette for sample/stand-in clips.
    pub clip_look: Option<ThumbLook>,
    /// Live clip transform (scale 1.0 = 100%, offsets as fractions of frame width/height).
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    /// True = Fill stage, False = Fit 16:9 inside margins.
    pub fill: bool,
    /// Live fade darkness overlay (0.0 = opaque picture, 1.0 = faded to black).
    pub fade_black: f32,
    /// Active subtitle/caption overlay at playhead, if any.
    pub caption: Option<CaptionOverlay<'a>>,
    /// The active title clip playing over the picture, with its live style & transform.
    pub title: Option<TitleOverlay<'a>>,
    /// Text for the middle of an empty viewer.
    pub empty: &'a str,
    pub empty_sub: &'a str,
}

/// Paints the viewer into `rect`, which the layout has already narrowed to the panel.
pub fn draw(frame: &mut Frame<'_>, rect: Rect, screen: &Screen<'_>) {
    let p = screen.palette;
    // Match Editroom's `PreviewView.swift:147`: stage uses app background; the 16:9 picture frame is black.
    frame.rect(rect, p.bg_c());

    let picture = if screen.fill {
        rect
    } else {
        let stage = Rect::new(
            rect.x + MARGIN,
            rect.y + MARGIN,
            (rect.w - MARGIN * 2.0).max(0.0),
            (rect.h - MARGIN * 2.0).max(0.0),
        );
        let (pw, ph) = fit_16_9(stage.w, stage.h);
        Rect::new(
            stage.x + (stage.w - pw) * 0.5,
            stage.y + (stage.h - ph) * 0.5,
            pw,
            ph,
        )
    };

    // Black canvas inside the 16:9 picture frame.
    frame.rounded(picture, RADIUS, Color::hex(0x000000));

    let s = if screen.scale > 0.01 {
        screen.scale.clamp(0.1, 4.0)
    } else {
        1.0
    };

    match screen.picture {
        Some(rgba) => {
            // Preserve the decoded frame's native aspect ratio (e.g. 9:16 vertical videos) inside `picture`.
            let aspect = if rgba.height > 0 {
                rgba.width as f32 / rgba.height as f32
            } else {
                16.0 / 9.0
            };
            let (base_w, base_h) = if picture.w / picture.h.max(1.0) > aspect {
                (picture.h * aspect, picture.h)
            } else {
                (picture.w, picture.w / aspect.max(1e-4))
            };
            let draw_w = base_w * s;
            let draw_h = base_h * s;
            let transformed = Rect::new(
                picture.x + (picture.w - draw_w) * 0.5 + screen.offset_x * picture.w,
                picture.y + (picture.h - draw_h) * 0.5 + screen.offset_y * picture.h,
                draw_w,
                draw_h,
            );
            frame.pixels_scaled(transformed, rgba.width, rgba.height, &rgba.pixels, picture);
        }
        None => {
            if let Some(look) = screen.clip_look {
                draw_standin(frame, picture, look, screen.clip_label.unwrap_or(""));
            } else {
                draw_empty_prompt(frame, picture, screen.empty, screen.empty_sub, p);
            }
        }
    }

    if screen.fade_black > 0.01 {
        frame.rect(
            picture,
            Color::hex(0x000000).alpha(screen.fade_black.clamp(0.0, 1.0)),
        );
    }

    // The title, in the picture's own frame, using its live font size, bold, color, outline, and transform.
    if let Some(title) = &screen.title
        && !title.text.is_empty()
    {
        let ts = if title.scale > 0.05 { title.scale } else { 1.0 };
        let size = (title.size / 1080.0 * picture.h * ts).clamp(8.0, picture.h * 0.8);
        let mut font = Font::ui(size);
        if title.bold {
            font = font.weight(cpui::FontWeight::BOLD);
        }
        let width = frame.measure(font, title.text);
        let tx = picture.x + (picture.w - width) * 0.5 + title.offset_x * picture.w;
        let ty = picture.y + (picture.h - size) * 0.5 + title.offset_y * picture.h;
        if title.outline {
            let stroke = (size * 0.06).clamp(1.0, 3.0);
            let outline_c = Color::hex(0x000000);
            for (ox, oy) in [
                (-stroke, 0.0),
                (stroke, 0.0),
                (0.0, -stroke),
                (0.0, stroke),
                (-stroke, -stroke),
                (stroke, stroke),
            ] {
                frame.text(font, (tx + ox, ty + oy), title.text, outline_c, picture);
            }
        }
        frame.text(font, (tx, ty), title.text, title.color, picture);
    }

    // Live caption subtitle preview driven by `project.captions.style`.
    if let Some(cap) = &screen.caption
        && !cap.text.is_empty()
    {
        let size = (cap.size / 1080.0 * picture.h).clamp(10.0, picture.h * 0.25);
        let font = Font::ui(size).weight(cpui::FontWeight::SEMIBOLD);
        let tw = frame.measure(font, cap.text);
        let box_h = size + 10.0;
        let cy = picture.y + picture.h * cap.y.clamp(0.1, 0.95) - box_h * 0.5;
        let box_rect = Rect::new(
            picture.x + (picture.w - tw - 18.0) * 0.5,
            cy,
            tw + 18.0,
            box_h,
        );
        frame.rounded(box_rect, 6.0, Color::hex(0x000000).alpha(0.65));
        let tx = box_rect.x + 9.0;
        let ty = box_rect.y + 4.0;
        if cap.outline {
            let outline_c = Color::hex(0x000000);
            for (ox, oy) in [(-1.2, 0.0), (1.2, 0.0), (0.0, -1.2), (0.0, 1.2)] {
                frame.text(font, (tx + ox, ty + oy), cap.text, outline_c, picture);
            }
        }
        frame.text(font, (tx, ty), cap.text, Color::hex(0xFFFFFF), picture);
    }

    // Subtle 1 pt border around the picture frame (`PreviewView.swift`).
    let edge = p.ink_at(0.08);
    frame.rect(Rect::new(picture.x, picture.y, picture.w, 1.0), edge);
    frame.rect(
        Rect::new(picture.x, picture.y + picture.h - 1.0, picture.w, 1.0),
        edge,
    );
    frame.rect(Rect::new(picture.x, picture.y, 1.0, picture.h), edge);
    frame.rect(
        Rect::new(picture.x + picture.w - 1.0, picture.y, 1.0, picture.h),
        edge,
    );
}

/// Procedural stand-in picture for built-in sample clips or offline media.
fn draw_standin(frame: &mut Frame<'_>, r: Rect, look: ThumbLook, label: &str) {
    let (top, mid, bot) = match look {
        ThumbLook::Mountains => (
            Color::hex(0x526577),
            Color::hex(0x8FA3B0),
            Color::hex(0x1E262E),
        ),
        ThumbLook::Warm => (
            Color::hex(0xA47652),
            Color::hex(0xD6A77A),
            Color::hex(0x3B281B),
        ),
        ThumbLook::Portrait => (
            Color::hex(0x2D3844),
            Color::hex(0x4E5F70),
            Color::hex(0x192028),
        ),
        ThumbLook::Wave => (
            Color::hex(0x181B1E),
            Color::hex(0x23282D),
            Color::hex(0x121416),
        ),
    };

    let bands = 16;
    for i in 0..bands {
        let t0 = i as f32 / bands as f32;
        let t1 = (i + 1) as f32 / bands as f32;
        let c = if t0 < 0.55 {
            top.mix(mid, t0 / 0.55)
        } else {
            mid.mix(bot, (t0 - 0.55) / 0.45)
        };
        frame.rect(
            Rect::new(r.x, r.y + r.h * t0, r.w, r.h * (t1 - t0) + 1.0),
            c,
        );
    }

    if !label.is_empty() {
        let font = Font::ui(11.0).weight(cpui::FontWeight::MEDIUM);
        let tw = frame.measure(font, label);
        let pill = Rect::new(r.x + 12.0, r.y + r.h - 32.0, tw + 16.0, 20.0);
        frame.rounded(pill, 6.0, Color::hex(0x000000).alpha(0.55));
        frame.text(
            font,
            (pill.x + 8.0, pill.y + 3.5),
            label,
            Color::hex(0xEAEAE6).alpha(0.85),
            r,
        );
    }
}

/// Empty-stage prompt matching Editroom's `EmptyViewerPrompt`.
fn draw_empty_prompt(frame: &mut Frame<'_>, r: Rect, headline: &str, sub: &str, p: Palette) {
    let title_font = Font::ui(13.0).weight(cpui::FontWeight::MEDIUM);
    let sub_font = Font::ui(11.0);
    let tw = frame.measure(title_font, headline);
    let sw = frame.measure(sub_font, sub);
    let cy = r.y + r.h * 0.5;
    frame.text(
        title_font,
        (r.x + (r.w - tw) * 0.5, cy - 16.0),
        headline,
        p.text_dim_c(),
        r,
    );
    frame.text(
        sub_font,
        (r.x + (r.w - sw) * 0.5, cy + 6.0),
        sub,
        p.text_faint_c(),
        r,
    );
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
