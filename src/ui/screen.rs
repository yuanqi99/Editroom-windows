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
    pub outline_color: Color,
    pub outline_width: f32,
    pub shadow: bool,
    pub shadow_color: Color,
    pub shadow_opacity: f32,
    pub shadow_offset: f32,
    pub alpha: f32,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub selected: bool,
}

/// Interactive mask overlay drawn on the Viewer when a selected clip has `mask.on` (`PreviewView.swift:240`).
#[derive(Debug, Clone, Copy)]
pub struct MaskOverlay {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Live caption subtitle overlay matching `project.captions.style`.
pub struct CaptionOverlay<'a> {
    pub text: &'a str,
    pub size: f32,
    pub y: f32,
    pub outline: bool,
    pub lit_word: Option<usize>,
    pub text_color: Color,
    pub highlight_color: Color,
}

/// What to draw in the viewer this frame.
pub struct Screen<'a> {
    pub palette: Palette,
    /// Sequence aspect ratio (`project.width / project.height`, e.g. 16/9, 9/16, 1/1).
    pub aspect: f32,
    /// The frame at the playhead, if one could be decoded.
    pub picture: Option<&'a Rgba>,
    /// Active `ClipKind::Solid` color when a solid clip is the top picture layer.
    pub solid_color: Option<Color>,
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
    /// Optional Viewer magnification multiplier (`1.0` = Fit/Fill default, `0.5` = 50%, `2.0` = 200%).
    pub zoom: f32,
    /// Live fade darkness overlay (0.0 = opaque picture, 1.0 = faded to black).
    pub fade_black: f32,
    /// Optional wipe transition curtain progress (`0.0..=1.0`, `A2`: distinguishes Wipe from Dissolve/DipToBlack).
    pub wipe_progress: Option<f32>,
    /// Active subtitle/caption overlay at playhead, if any.
    pub caption: Option<CaptionOverlay<'a>>,
    /// All active title clips playing over the picture (sorted bottom-to-top by track rank).
    pub titles: &'a [TitleOverlay<'a>],
    /// Optional on-viewer interactive mask handles when the selected clip has `mask.on`.
    pub mask_overlay: Option<MaskOverlay>,
    /// Optional top-left translucent pill shown during Media Library hover-scrub or edge trim
    /// (e.g. `"Ridge walk · 00:00:04:12"` or `"In · 00:00:02:10"`, `PreviewView.swift:425`).
    pub source_pill: Option<&'a str>,
    /// Text for the middle of an empty viewer.
    pub empty: &'a str,
    pub empty_sub: &'a str,
}

/// Computes the centered sequence canvas rectangle inside the viewer stage for `aspect`.
/// Shared by `draw()` and Viewer pointer hit-testing so title selection & dragging align 1:1.
pub fn picture_rect(rect: Rect, aspect: f32) -> Rect {
    let stage = Rect::new(
        rect.x + MARGIN,
        rect.y + MARGIN,
        (rect.w - MARGIN * 2.0).max(0.0),
        (rect.h - MARGIN * 2.0).max(0.0),
    );
    let aspect = if aspect.is_finite() && aspect > 0.05 {
        aspect
    } else {
        16.0 / 9.0
    };
    let (pw, ph) = fit_aspect(stage.w, stage.h, aspect);
    Rect::new(
        stage.x + (stage.w - pw) * 0.5,
        stage.y + (stage.h - ph) * 0.5,
        pw,
        ph,
    )
}

/// Paints the viewer into `rect`, which the layout has already narrowed to the panel.
pub fn draw(frame: &mut Frame<'_>, rect: Rect, screen: &Screen<'_>) {
    let p = screen.palette;
    // Match Editroom's `PreviewView.swift:147`: stage uses app background; the sequence canvas is black.
    frame.rect(rect, p.bg_c());

    let picture = picture_rect(rect, screen.aspect);

    // Black canvas inside the sequence aspect-ratio frame.
    frame.rounded(picture, RADIUS, Color::hex(0x000000));

    let zoom = if screen.zoom.is_finite() && screen.zoom > 0.05 {
        screen.zoom.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let s = (if screen.scale > 0.01 {
        screen.scale.clamp(0.1, 4.0)
    } else {
        1.0
    }) * zoom;

    match screen.picture {
        Some(rgba) => {
            // Preserve the decoded frame's native aspect ratio inside `picture`.
            // `screen.fill == false` ("Fit"): letterbox/pillarbox without cropping;
            // `screen.fill == true` ("Fill"): cover-fill the entire sequence aspect frame (e.g. 9:16 / 3:4).
            let aspect = if rgba.height > 0 {
                rgba.width as f32 / rgba.height as f32
            } else {
                16.0 / 9.0
            };
            let pic_aspect = picture.w / picture.h.max(1.0);
            let (base_w, base_h) = if screen.fill {
                if pic_aspect > aspect {
                    (picture.w, picture.w / aspect.max(1e-4))
                } else {
                    (picture.h * aspect, picture.h)
                }
            } else if pic_aspect > aspect {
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
            if let Some(solid) = screen.solid_color {
                let draw_w = picture.w * s;
                let draw_h = picture.h * s;
                let transformed = Rect::new(
                    picture.x + (picture.w - draw_w) * 0.5 + screen.offset_x * picture.w,
                    picture.y + (picture.h - draw_h) * 0.5 + screen.offset_y * picture.h,
                    draw_w,
                    draw_h,
                );
                frame.within(picture, |frame| {
                    frame.rect(transformed, solid);
                });
            } else if let Some(look) = screen.clip_look {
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
    // Horizontal Wipe transition preview curtain (`A2`: sweeps left-to-right across the frame).
    if let Some(wp) = screen.wipe_progress {
        let p_clamped = wp.clamp(0.0, 1.0);
        let split_x = picture.x + picture.w * p_clamped;
        let remain_w = (picture.x + picture.w - split_x).max(0.0);
        if remain_w > 1.0 {
            frame.rect(Rect::new(split_x, picture.y, remain_w, picture.h), Color::hex(0x000000));
            frame.rect(Rect::new(split_x - 1.0, picture.y, 2.0, picture.h), p.accent_c().alpha(0.75));
        }
    }

    // All active title clips stacked bottom-to-top, with live size, bold, multiline centering,
    // real outline/shadow color & width, fade alpha, anchor & transform.
    for title in screen.titles {
        if title.text.is_empty() || title.alpha <= 0.01 {
            continue;
        }
        let ts = if title.scale > 0.05 { title.scale } else { 1.0 };
        let size = (title.size / 1080.0 * picture.h * ts).clamp(8.0, picture.h * 0.8);
        let mut font = Font::ui(size);
        if title.bold {
            font = font.weight(cpui::FontWeight::BOLD);
        }
        let lines: Vec<&str> = title.text.lines().collect();
        let line_h = size * 1.18;
        let total_h = (lines.len().max(1) as f32) * line_h;
        let max_w = lines
            .iter()
            .map(|ln| frame.measure(font, ln))
            .fold(0.0_f32, f32::max)
            .max(24.0);
        let ax = title.anchor_x.clamp(0.0, 1.0);
        let ay = title.anchor_y.clamp(0.0, 1.0);
        let cx = picture.x + picture.w * ax + title.offset_x * picture.w;
        let top_y = picture.y + picture.h * ay - total_h * 0.5 + title.offset_y * picture.h;
        let fade_a = title.alpha.clamp(0.0, 1.0);

        for (li, line) in lines.iter().enumerate() {
            let lw = frame.measure(font, line);
            let tx = cx - lw * 0.5;
            let ty = top_y + (li as f32) * line_h;
            if title.shadow && title.shadow_opacity > 0.01 {
                let so = (title.shadow_offset / 1080.0 * picture.h * ts).clamp(1.0, 24.0);
                frame.text(
                    font,
                    (tx, ty + so),
                    line,
                    title.shadow_color.alpha((title.shadow_opacity * fade_a).clamp(0.0, 1.0)),
                    picture,
                );
            }
            if title.outline {
                let stroke = (title.outline_width / 1080.0 * picture.h * ts * 0.5).clamp(1.0, 6.0);
                let outline_c = title.outline_color.alpha(fade_a);
                for (ox, oy) in [
                    (-stroke, 0.0),
                    (stroke, 0.0),
                    (0.0, -stroke),
                    (0.0, stroke),
                    (-stroke, -stroke),
                    (stroke, stroke),
                    (-stroke, stroke),
                    (stroke, -stroke),
                ] {
                    frame.text(font, (tx + ox, ty + oy), line, outline_c, picture);
                }
            }
            frame.text(font, (tx, ty), line, title.color.alpha(fade_a), picture);
        }
        // Draw interactive selection frame & 4 corner scale handles when this title clip is selected.
        if title.selected {
            let pad_x = 10.0;
            let pad_y = 6.0;
            let bx = cx - max_w * 0.5 - pad_x;
            let by = top_y - pad_y;
            let bw = max_w + pad_x * 2.0;
            let bh = total_h + pad_y * 2.0;
            let accent = p.accent_c();
            frame.rect(Rect::new(bx, by, bw, 1.5), accent);
            frame.rect(Rect::new(bx, by + bh - 1.5, bw, 1.5), accent);
            frame.rect(Rect::new(bx, by, 1.5, bh), accent);
            frame.rect(Rect::new(bx + bw - 1.5, by, 1.5, bh), accent);
            let white = Color::hex(0xFFFFFF);
            for (hx, hy) in [
                (bx - 3.5, by - 3.5),
                (bx + bw - 3.5, by - 3.5),
                (bx - 3.5, by + bh - 3.5),
                (bx + bw - 3.5, by + bh - 3.5),
            ] {
                frame.rounded(Rect::new(hx, hy, 7.0, 7.0), 2.0, white);
            }
        }
    }

    // Interactive on-viewer Mask handles (`PreviewView.swift:240-352`).
    if let Some(m) = screen.mask_overlay {
        let mw = (m.w.clamp(0.05, 1.0)) * picture.w;
        let mh = (m.h.clamp(0.05, 1.0)) * picture.h;
        let mcx = picture.x + m.x.clamp(0.0, 1.0) * picture.w;
        let mcy = picture.y + m.y.clamp(0.0, 1.0) * picture.h;
        let mx = mcx - mw * 0.5;
        let my = mcy - mh * 0.5;
        let is_square = (mw - mh).abs() <= 4.0;
        let line_col = if is_square {
            Color::hex(0xF5D042)
        } else {
            Color::hex(0xFFFFFF).alpha(0.88)
        };
        // Dashed border around mask window
        let step = 8.0;
        let mut x = mx;
        while x < mx + mw {
            let seg = (mx + mw - x).min(4.5);
            frame.rect(Rect::new(x, my, seg, 1.5), line_col);
            frame.rect(Rect::new(x, my + mh - 1.5, seg, 1.5), line_col);
            x += step;
        }
        let mut y = my;
        while y < my + mh {
            let seg = (my + mh - y).min(4.5);
            frame.rect(Rect::new(mx, y, 1.5, seg), line_col);
            frame.rect(Rect::new(mx + mw - 1.5, y, 1.5, seg), line_col);
            y += step;
        }
        // 4 edge resize handles + center move ring
        let handle_col = Color::hex(0xFFFFFF);
        for (hx, hy) in [
            (mcx, my),
            (mcx, my + mh),
            (mx, mcy),
            (mx + mw, mcy),
        ] {
            frame.rounded(Rect::new(hx - 4.0, hy - 4.0, 8.0, 8.0), 2.0, p.accent_c());
            frame.rounded(Rect::new(hx - 2.5, hy - 2.5, 5.0, 5.0), 1.5, handle_col);
        }
        frame.rounded(Rect::new(mcx - 6.0, mcy - 6.0, 12.0, 12.0), 6.0, p.accent_c().alpha(0.85));
        frame.rounded(Rect::new(mcx - 3.5, mcy - 3.5, 7.0, 7.0), 3.5, handle_col);
    }

    // Top-left Source Preview / Trim timecode pill (`PreviewView.swift:425-461`).
    if let Some(pill_text) = screen.source_pill
        && !pill_text.is_empty()
    {
        let pfont = Font::ui(11.5).weight(cpui::FontWeight::SEMIBOLD);
        let tw = frame.measure(pfont, pill_text);
        let pr = Rect::new(picture.x + 10.0, picture.y + 10.0, tw + 18.0, 24.0);
        frame.rounded(pr, 6.0, Color::hex(0x0A0A0D).alpha(0.78));
        frame.text(pfont, (pr.x + 9.0, pr.y + 5.0), pill_text, Color::hex(0xF4F4F2), picture);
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
        if let Some(lit) = cap.lit_word {
            let mut cursor_x = tx;
            let space_w = frame.measure(font, " ");
            for (i, word) in cap.text.split_whitespace().enumerate() {
                let col = if i == lit {
                    cap.highlight_color
                } else {
                    cap.text_color
                };
                frame.text(font, (cursor_x, ty), word, col, picture);
                cursor_x += frame.measure(font, word) + space_w;
            }
        } else {
            frame.text(font, (tx, ty), cap.text, cap.text_color, picture);
        }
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

/// The largest box with `aspect` (`width / height`) that fits inside `wide` × `high`.
pub fn fit_aspect(wide: f32, high: f32, aspect: f32) -> (f32, f32) {
    if wide <= 0.0 || high <= 0.0 || aspect <= 0.0 {
        return (0.0, 0.0);
    }
    if wide / high > aspect {
        (high * aspect, high)
    } else {
        (wide, wide / aspect)
    }
}

/// The largest 16:9 box that fits inside `wide` × `high`.
pub fn fit_16_9(wide: f32, high: f32) -> (f32, f32) {
    fit_aspect(wide, high, 16.0 / 9.0)
}
