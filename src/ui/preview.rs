//! The viewer: the picture, and the transport under it. (`UI/PreviewView.swift`,
//! `UI/ViewerScreen.swift`, drawn to `design/redesign-mock.png`.)
//!
//! The stage fits a 16:9 picture inside an 18-point margin and centres it; under it a 64-point
//! transport carries the timecode on the left, five buttons around the middle, and the loop, the
//! output meters, the zoom menu and full screen on the right.

use cpui::{Color, Font, Painter, Rect, Sizing, Ui};

use crate::theme::Palette;
use crate::ui::icons::{self, LineIcon};
use crate::ui::library::{disc, fill_under, put, round_outline};
use crate::ui::mono_font;

/// The row of buttons and readouts under the picture.
pub const TRANSPORT_HEIGHT: f32 = 64.0;
/// The picture's margin inside the panel.
pub const MARGIN: f32 = 18.0;
/// The play button: a white disc inside a ring of `Theme.transport`.
const PLAY_R: f32 = 22.75;
const PLAY_RING: f32 = 27.5;
/// How far the four step buttons sit from the middle, and their glyph size.
const STEP_X: f32 = 52.0;
const END_X: f32 = 95.0;
const GLYPH: f32 = 15.0;

#[derive(Clone, Copy)]
pub struct Preview<'a> {
    pub palette: Palette,
    pub lang: crate::i18n::Lang,
    /// The timecode at the playhead, "00:00:12:06".
    pub timecode: &'a str,
    /// The sequence's length, "00:01:24:15".
    pub duration: &'a str,
    pub playing: bool,
    /// Current shuttle rate (1.0 normal; e.g. -2.0, -4.0, 2.0, 4.0 during JKL shuttle).
    pub rate: f64,
    pub looped: bool,
    /// "Fit", "Fill", …
    pub fit: &'a str,
    /// Active sequence aspect ratio label, e.g. "16:9", "9:16", "3:4", "1:1".
    pub aspect: &'a str,
    /// Active sequence dimensions `(width, height)` for highlighting the active preset.
    pub dims: (i64, i64),
    /// Live stereo output meter levels (0.0…1.0).
    pub meters: (f32, f32),
    /// Draw the stand-in picture (a ridge line at dusk) rather than the empty-stage prompt. There
    /// is no decode path yet, so `--shot` uses this to show where the picture lands.
    pub picture: bool,
    /// The title burned over the stand-in picture.
    pub title: &'a str,
}

pub fn draw(ui: &mut Ui<'_>, preview: Preview<'_>) {
    let p = preview.palette;
    ui.canvas(Sizing::FILL, Sizing::FILL).paint(move |mut painter| {
        let (w, h) = painter.size();
        // The viewer sits on the app's own background, not on pure black: the picture is what is
        // black. (`PreviewView.swift:147`.)
        painter.rect(Rect::new(0.0, 0.0, w, h), p.bg_c());

        let stage = Rect::new(0.0, 0.0, w, (h - TRANSPORT_HEIGHT).max(0.0));
        let (px, py, pw, ph) = fit_16_9(stage, MARGIN);
        let picture = Rect::new(px, py, pw, ph);

        if preview.picture {
            draw_scene(&mut painter, picture, preview.title);
        } else {
            painter.rounded(picture, 10.0, Color::hex(0x000000));
            draw_empty_prompt(&mut painter, picture);
        }
        round_outline(&mut painter, picture, 10.0, 1.0, p.ink_at(0.06));

        draw_transport(&mut painter, w, h, p, &preview);
    });
}

/// Actions triggered by clicking the viewer's transport controls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransportAction {
    ToStart,
    StepBack,
    PlayPause,
    StepForward,
    ToEnd,
    ToggleLoop,
    ToggleFit,
    /// Explicit viewer magnification: `0.0` = Fit, `-1.0` = Fill, `0.5` = 50%, `1.0` = 100%, `2.0` = 200%.
    SetZoom(f32),
    /// User committed an edited timecode in seconds.
    SeekTime(f64),
    SetAspect(i64, i64),
    ToggleFullScreen,
}

/// Just the transport bar. Used when the picture above it is drawn by `ui::screen` into a
/// `custom_area`, which is how a decoded frame reaches the window.
pub fn transport(
    ui: &mut Ui<'_>,
    preview: Preview<'_>,
    fps: f64,
    tc_editing: &mut bool,
    tc_draft: &mut String,
) -> (Option<TransportAction>, bool) {
    let p = preview.palette;
    let l = preview.lang;
    let cur_dims = preview.dims;
    let mut action = None;
    let mut menu_open = false;

    ui.row()
        .w_fill()
        .h(TRANSPORT_HEIGHT)
        .bg(p.bg_c())
        .items_center()
        .gap(0)
        .children(|ui| {
            // Optional inline editable Timecode box (`PreviewView.swift:485`, click timecode to type).
            if *tc_editing {
                ui.row()
                    .pl(14)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        let resp = ui
                            .text_input(tc_draft)
                            .placeholder("00:00:00:00")
                            .small()
                            .w(122.0)
                            .response();
                        if ui.key_pressed(cpui::Key::Enter) || ui.button("↵").primary().small().clicked() {
                            if let Some(secs) = crate::engine::clock::parse_timecode(tc_draft, fps) {
                                action = Some(TransportAction::SeekTime(secs));
                            }
                            *tc_editing = false;
                        } else if ui.key_pressed(cpui::Key::Escape) {
                            *tc_editing = false;
                        } else if !resp.focused() && ui.input().pressed && !resp.hovered() {
                            if let Some(secs) = crate::engine::clock::parse_timecode(tc_draft, fps) {
                                action = Some(TransportAction::SeekTime(secs));
                            }
                            *tc_editing = false;
                        }
                    });
            }

            let tc_hidden = *tc_editing;
            let response = ui
                .canvas(Sizing::FILL, TRANSPORT_HEIGHT)
                .paint(move |mut painter| {
                    let (w, h) = painter.size();
                    painter.rect(Rect::new(0.0, 0.0, w, h), p.bg_c());
                    draw_transport_core(&mut painter, w, h, p, &preview, tc_hidden);
                });

            if response.clicked() {
                let rect = response.rect();
                if let Some((px, py)) = ui.pointer() {
                    let lx = px - rect.x;
                    let ly = py - rect.y;
                    let cy = rect.h * 0.5;
                    let mid = rect.w * 0.5;

                    if !*tc_editing && lx >= 12.0 && lx <= 186.0 && (ly - cy).abs() <= 18.0 {
                        *tc_editing = true;
                        *tc_draft = preview.timecode.to_owned();
                    } else if (lx - mid).hypot(ly - cy) <= PLAY_RING + 2.0 {
                        action = Some(TransportAction::PlayPause);
                    } else if (ly - cy).abs() <= 18.0 {
                        if (lx - (mid - END_X)).abs() <= 16.0 {
                            action = Some(TransportAction::ToStart);
                        } else if (lx - (mid - STEP_X)).abs() <= 16.0 {
                            action = Some(TransportAction::StepBack);
                        } else if (lx - (mid + STEP_X)).abs() <= 16.0 {
                            action = Some(TransportAction::StepForward);
                        } else if (lx - (mid + END_X)).abs() <= 16.0 {
                            action = Some(TransportAction::ToEnd);
                        } else if (lx - (rect.w - 42.0)).abs() <= 16.0 {
                            action = Some(TransportAction::ToggleLoop);
                        }
                    }
                }
            }

            // Right-side interactive controls: Aspect Ratio menu (16:9 / 9:16 / 3:4 / 4:3 / 4:5 / 1:1),
            // Viewer Zoom menu (Fit / Fill / 50% / 100% / 200%), and Fullscreen button.
            ui.row()
                .pr(14)
                .gap(6)
                .items_center()
                .children(|ui| {
                    let aspect_btn = ui
                        .button(format!("{} ▾", preview.aspect))
                        .outline()
                        .small()
                        .tooltip(l.t("切换视频画幅比例 (16:9 / 9:16 / 3:4…)", "Change canvas aspect ratio"))
                        .response();
                    if ui.dropdown_menu(&aspect_btn)
                        .side(cpui::Side::Top)
                        .align(cpui::Align::End)
                        .children(|ui| {
                            let presets: [(&str, &str, i64, i64); 8] = [
                                ("16:9 横屏 (1920×1080)", "16:9 Landscape (1920×1080)", 1920, 1080),
                                ("9:16 竖屏抖音 (1080×1920)", "9:16 Vertical (1080×1920)", 1080, 1920),
                                ("3:4 小红书竖屏 (1080×1440)", "3:4 Portrait (1080×1440)", 1080, 1440),
                                ("4:3 经典横屏 (1440×1080)", "4:3 Classic (1440×1080)", 1440, 1080),
                                ("4:5 信息流竖屏 (1080×1350)", "4:5 Feed (1080×1350)", 1080, 1350),
                                ("1:1 正方形 (1080×1080)", "1:1 Square (1080×1080)", 1080, 1080),
                                ("4K 16:9 (3840×2160)", "4K 16:9 (3840×2160)", 3840, 2160),
                                ("4K 9:16 (2160×3840)", "4K 9:16 (2160×3840)", 2160, 3840),
                            ];
                            for (zh, en, w, h) in presets {
                                let mark = if cur_dims == (w, h) { "✓ " } else { "   " };
                                let label = format!("{mark}{}", l.t(zh, en));
                                if ui.menu_item(&label).clicked() {
                                    action = Some(TransportAction::SetAspect(w, h));
                                }
                            }
                        }).is_some()
                    {
                        menu_open = true;
                    }

                    let zoom_btn = ui
                        .button(format!("{} ▾", preview.fit))
                        .outline()
                        .small()
                        .tooltip(l.t("预览缩放比例 (适应 / 填充 / 50% / 100% / 200%)", "Viewer zoom (Fit / Fill / 50% / 100% / 200%)"))
                        .response();
                    if ui.dropdown_menu(&zoom_btn)
                        .side(cpui::Side::Top)
                        .align(cpui::Align::End)
                        .children(|ui| {
                            let choices: [(&str, &str, f32); 5] = [
                                ("适应 (Fit)", "Fit", 0.0),
                                ("填充 (Fill)", "Fill", -1.0),
                                ("50%", "50%", 0.5),
                                ("100%", "100%", 1.0),
                                ("200%", "200%", 2.0),
                            ];
                            for (zh, en, z) in choices {
                                if ui.menu_item(l.t(zh, en)).clicked() {
                                    action = Some(TransportAction::SetZoom(z));
                                }
                            }
                        }).is_some()
                    {
                        menu_open = true;
                    }

                    if ui
                        .button("⛶")
                        .ghost()
                        .small()
                        .tooltip(l.t("全屏预览 (F)", "Fullscreen preview (F)"))
                        .clicked()
                    {
                        action = Some(TransportAction::ToggleFullScreen);
                    }
                });
        });

    (action, menu_open)
}

/// The largest 16:9 picture inside `stage`, less `margin` on every side, centred.
fn fit_16_9(stage: Rect, margin: f32) -> (f32, f32, f32, f32) {
    let avail_w = (stage.w - margin * 2.0).max(1.0);
    let avail_h = (stage.h - margin * 2.0).max(1.0);
    let (pw, ph) = if avail_w / avail_h > 16.0 / 9.0 {
        (avail_h * 16.0 / 9.0, avail_h)
    } else {
        (avail_w, avail_w * 9.0 / 16.0)
    };
    (
        stage.x + (stage.w - pw) * 0.5,
        stage.y + (stage.h - ph) * 0.5,
        pw,
        ph,
    )
}

// MARK: - The stand-in picture

/// A dusk ridge line with a low sun: the mock's shot, drawn with the canvas' primitives so the
/// picture region's position and size can be checked in `--shot`.
fn draw_scene(painter: &mut Painter<'_>, rect: Rect, title: &str) {
    // Sky: cool at the top, paling towards the horizon.
    let sky = Rect::new(rect.x, rect.y, rect.w, rect.h * 0.66);
    band(painter, sky, Color::hex(0x7F93A5), Color::hex(0xB6C2C8));

    // The sun, low and soft.
    let (sx, sy) = (rect.x + rect.w * 0.72, rect.y + rect.h * 0.29);
    for i in (0..16).rev() {
        let t = i as f32 / 15.0;
        disc(
            painter,
            (sx, sy),
            rect.w * 0.010 + t * rect.w * 0.038,
            Color::hex(0xFDF8EC).alpha(0.035 + 0.055 * (1.0 - t)),
        );
    }
    disc(
        painter,
        (sx, sy),
        rect.w * 0.011,
        Color::hex(0xFFFDF4).alpha(0.95),
    );

    // Two ranges, solid, the far one paler.
    fill_under(
        painter,
        rect,
        &[
            (0.00, 0.55),
            (0.13, 0.40),
            (0.24, 0.49),
            (0.36, 0.33),
            (0.47, 0.44),
            (0.58, 0.36),
            (0.69, 0.47),
            (0.80, 0.35),
            (0.90, 0.44),
            (1.00, 0.40),
        ],
        Color::hex(0x5E6B73),
        0.66,
    );
    fill_under(
        painter,
        rect,
        &[
            (0.00, 0.80),
            (0.10, 0.68),
            (0.22, 0.79),
            (0.33, 0.66),
            (0.45, 0.78),
            (0.56, 0.67),
            (0.68, 0.80),
            (0.79, 0.69),
            (0.90, 0.78),
            (1.00, 0.71),
        ],
        Color::hex(0x4C585F),
        0.66,
    );

    // Ground, darkening to the bottom of the frame.
    let ground = Rect::new(rect.x, rect.y + rect.h * 0.655, rect.w, rect.h * 0.345);
    band(painter, ground, Color::hex(0x3A4331), Color::hex(0x272D22));

    // Three conifers.
    for (fx, fh, fw) in [
        (0.235_f32, 0.34_f32, 18.0_f32),
        (0.277, 0.25, 14.0),
        (0.645, 0.29, 16.0),
    ] {
        conifer(painter, rect, fx, fh, fw);
    }

    // The burned-in title.
    if !title.is_empty() {
        let font = Font::ui(33.0).weight(cpui::FontWeight::SEMIBOLD);
        let tw = painter.measure(font, title);
        put(
            painter,
            font,
            33.0,
            rect.x + (rect.w - tw) * 0.5,
            rect.y + rect.h * 0.76,
            title,
            Color::hex(0xF6F6F4),
        );
    }
}

/// A vertical gradient as scan lines, the canvas' stand-in for `LinearGradient`.
fn band(painter: &mut Painter<'_>, rect: Rect, top: Color, bottom: Color) {
    let mut y = 0.0;
    while y < rect.h {
        let t = ((y + 0.5) / rect.h).min(1.0);
        painter.rect(
            Rect::new(rect.x, rect.y + y, rect.w, 1.0),
            top.mix(bottom, t),
        );
        y += 1.0;
    }
}

/// A fir: a solid triangle, scan line by scan line.
fn conifer(painter: &mut Painter<'_>, rect: Rect, fx: f32, fh: f32, fw: f32) {
    let base = rect.y + rect.h * 0.655 + rect.h * 0.02;
    let top = base - rect.h * fh;
    let x = rect.x + rect.w * fx;
    let mut y = top;
    while y < base {
        let t = ((y - top) / (base - top)).clamp(0.0, 1.0);
        let w = (fw * t).max(0.6);
        painter.rect(Rect::new(x - w * 0.5, y, w, 1.0), Color::hex(0x161B13));
        y += 1.0;
    }
}

// MARK: - Empty stage

/// Nothing in the sequence: the dashed frame, the film glyph and the two lines that tell you what
/// to do. (`PreviewView.swift:464`; `design/first-launch-mock.png`.)
fn draw_empty_prompt(painter: &mut Painter<'_>, picture: Rect) {
    let frame = Rect::new(
        picture.x + picture.w * 0.19,
        picture.y + picture.h * 0.21,
        picture.w * 0.62,
        picture.h * 0.58,
    );
    dashed_rounded(painter, frame, 16.0, 1.5, Color::hex(0x333333));

    // The film frame with its arrow.
    let gw = 46.0_f32;
    let gh = 32.0_f32;
    let gx = frame.x + (frame.w - gw) * 0.5 - 10.0;
    let gy = frame.y + frame.h * 0.22;
    round_outline(painter, Rect::new(gx, gy, gw, gh), 4.0, 1.3, Color::hex(0x8A8A86));
    for i in 0..5 {
        let fx = gx + 6.0 + i as f32 * 8.0;
        painter.rect(Rect::new(fx, gy + 2.6, 4.0, 3.0), Color::hex(0x8A8A86));
        painter.rect(Rect::new(fx, gy + gh - 5.6, 4.0, 3.0), Color::hex(0x8A8A86));
    }
    let ax = gx + gw + 9.0;
    let ay = gy - 4.0;
    painter.line((ax, ay), (ax, ay + 18.0), 1.4, Color::hex(0xA8A8A4));
    painter.line((ax - 4.0, ay + 13.0), (ax, ay + 18.0), 1.4, Color::hex(0xA8A8A4));
    painter.line((ax + 4.0, ay + 13.0), (ax, ay + 18.0), 1.4, Color::hex(0xA8A8A4));

    let head = Font::ui(13.0).weight(cpui::FontWeight::SEMIBOLD);
    let line = "Drop video, audio or images anywhere";
    let tw = painter.measure(head, line);
    put(
        painter,
        head,
        13.0,
        frame.x + (frame.w - tw) * 0.5,
        frame.y + frame.h * 0.62,
        line,
        Color::hex(0xF2F2F0),
    );

    let sub = Font::ui(11.0);
    let note = "or press ⌘I to import  ·  MP4, MOV, MKV, WebM, WAV, MP3, JPG, PNG";
    let nw = painter.measure(sub, note);
    put(
        painter,
        sub,
        11.0,
        frame.x + (frame.w - nw) * 0.5,
        frame.y + frame.h * 0.62 + 24.0,
        note,
        Color::hex(0x6E6E6B),
    );
}

/// A dashed rounded rectangle: the perimeter is walked by arc length so the dashes keep their
/// rhythm through the corners.
fn dashed_rounded(
    painter: &mut Painter<'_>,
    rect: Rect,
    radius: f32,
    width: f32,
    color: Color,
) {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
    let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
    let sx = (w - r * 2.0).max(0.0);
    let sy = (h - r * 2.0).max(0.0);
    let arc = FRAC_PI_2 * r;
    let total = 2.0 * sx + 2.0 * sy + 4.0 * arc;
    if total <= 0.0 {
        return;
    }

    // A point on the perimeter at arc length `t`, clockwise from the top-left corner.
    let at = |t0: f32| -> (f32, f32) {
        let mut t = t0.rem_euclid(total);
        if t < sx {
            return (x + r + t, y);
        }
        t -= sx;
        if t < arc {
            let a = -PI * 0.5 + t / r;
            return (x + w - r + r * a.cos(), y + r + r * a.sin());
        }
        t -= arc;
        if t < sy {
            return (x + w, y + r + t);
        }
        t -= sy;
        if t < arc {
            let a = t / r;
            return (x + w - r + r * a.cos(), y + h - r + r * a.sin());
        }
        t -= arc;
        if t < sx {
            return (x + w - r - t, y + h);
        }
        t -= sx;
        if t < arc {
            let a = PI * 0.5 + t / r;
            return (x + r + r * a.cos(), y + h - r + r * a.sin());
        }
        t -= arc;
        if t < sy {
            return (x, y + h - r - t);
        }
        t -= sy;
        let a = PI + t / r;
        (x + r + r * a.cos(), y + r + r * a.sin())
    };
    let _ = TAU;

    let (dash, gap) = (5.0_f32, 4.0_f32);
    let mut t = 0.0;
    while t < total {
        let end = (t + dash).min(total);
        let mut prev = at(t);
        let mut u = t;
        while u < end {
            u = (u + 1.5).min(end);
            let next = at(u);
            painter.line(prev, next, width, color);
            prev = next;
        }
        t += dash + gap;
    }
}

// MARK: - Transport

/// Core transport canvas (timecode, 5 playback buttons, loop icon, stereo output meters) paired
/// with the native interactive right-side Aspect Ratio / Fit / Fullscreen buttons.
fn draw_transport_core(
    painter: &mut Painter<'_>,
    w: f32,
    h: f32,
    p: Palette,
    preview: &Preview<'_>,
    tc_hidden: bool,
) {
    let cy = h - TRANSPORT_HEIGHT * 0.5;

    let tc_font = mono_font(20.0);
    let baseline = cy + 7.0;
    if !tc_hidden {
        put(painter, tc_font, 20.0, 20.0, baseline, preview.timecode, p.text_c());
        let tc_w = painter.measure(tc_font, preview.timecode);
        let dur_font = mono_font(13.0);
        put(
            painter,
            dur_font,
            13.0,
            20.0 + tc_w + 8.0,
            baseline,
            format_args!("/ {}", preview.duration),
            p.text_dim_c(),
        );
    }

    let mid = w * 0.5;
    for (dx, icon) in [
        (-END_X, LineIcon::ToStart),
        (-STEP_X, LineIcon::StepBack),
        (STEP_X, LineIcon::StepForward),
        (END_X, LineIcon::ToEnd),
    ] {
        icons::draw(
            painter,
            icon,
            Rect::new(mid + dx - GLYPH * 0.5, cy - GLYPH * 0.5, GLYPH, GLYPH),
            p.text_dim_c(),
        );
    }
    disc(painter, (mid, cy), PLAY_RING, p.transport_c());
    disc(painter, (mid, cy), PLAY_R, p.text_c());
    let glyph = if preview.playing {
        LineIcon::Pause
    } else {
        LineIcon::Play
    };
    let off = if preview.playing { 0.0 } else { 1.5 };
    icons::draw(
        painter,
        glyph,
        Rect::new(mid - 11.0 + off, cy - 12.0, 24.0, 24.0),
        p.on_text_c(),
    );
    // JKL shuttle rate badge when playing at non-1x speed (e.g. -4×, -2×, -1×, 2×, 4×).
    if preview.playing && (preview.rate - 1.0).abs() > 0.05 {
        let rate_str = format!("{:.0}×", preview.rate);
        let rfont = mono_font(10.5);
        let rw = painter.measure(rfont, &rate_str) + 12.0;
        let rx = mid + END_X + 20.0;
        let pill = Rect::new(rx, cy - 10.0, rw, 20.0);
        painter.rounded(pill, 6.0, p.accent_c().alpha(0.22));
        round_outline(painter, pill, 6.0, 1.0, p.accent_c().alpha(0.75));
        put(painter, rfont, 10.5, rx + 6.0, cy + 4.0, &rate_str, p.accent_c());
    }

    // Loop icon + stereo output meters on the right edge of the canvas.
    icons::draw(
        painter,
        LineIcon::Repeat,
        Rect::new(w - 42.0 - GLYPH * 0.5, cy - GLYPH * 0.5, GLYPH, GLYPH),
        if preview.looped {
            p.accent_c()
        } else {
            p.text_dim_c()
        },
    );
    for (col, level) in [preview.meters.0, preview.meters.1].into_iter().enumerate() {
        let mx = w - 20.0 + col as f32 * 6.0;
        let lit = (level.clamp(0.0, 1.0) * 8.0).round() as i32;
        draw_meter(painter, mx, cy - 12.0, 4.0, 24.0, lit, p);
    }
}

fn draw_transport(painter: &mut Painter<'_>, w: f32, h: f32, p: Palette, preview: &Preview<'_>) {
    let cy = h - TRANSPORT_HEIGHT * 0.5;

    // The playhead's timecode, then the sequence's length in its quieter mono.
    let tc_font = mono_font(20.0);
    let baseline = cy + 7.0;
    put(painter, tc_font, 20.0, 23.0, baseline, preview.timecode, p.text_c());
    let tc_w = painter.measure(tc_font, preview.timecode);
    let dur_font = mono_font(13.0);
    put(
        painter,
        dur_font,
        13.0,
        23.0 + tc_w + 9.0,
        baseline,
        format_args!("/ {}", preview.duration),
        p.text_dim_c(),
    );

    // The middle: two step buttons a side around the play button.
    let mid = w * 0.5;
    for (dx, icon) in [
        (-END_X, LineIcon::ToStart),
        (-STEP_X, LineIcon::StepBack),
        (STEP_X, LineIcon::StepForward),
        (END_X, LineIcon::ToEnd),
    ] {
        icons::draw(
            painter,
            icon,
            Rect::new(mid + dx - GLYPH * 0.5, cy - GLYPH * 0.5, GLYPH, GLYPH),
            p.text_dim_c(),
        );
    }
    disc(painter, (mid, cy), PLAY_RING, p.transport_c());
    disc(painter, (mid, cy), PLAY_R, p.text_c());
    let glyph = if preview.playing {
        LineIcon::Pause
    } else {
        LineIcon::Play
    };
    // The triangle sits a touch right of centre, as the mock's does.
    let off = if preview.playing { 0.0 } else { 1.5 };
    icons::draw(
        painter,
        glyph,
        Rect::new(mid - 11.0 + off, cy - 12.0, 24.0, 24.0),
        p.on_text_c(),
    );
    // JKL shuttle rate badge when playing at non-1x speed (e.g. -4×, -2×, -1×, 2×, 4×).
    if preview.playing && (preview.rate - 1.0).abs() > 0.05 {
        let rate_str = format!("{:.0}×", preview.rate);
        let rfont = mono_font(10.5);
        let rw = painter.measure(rfont, &rate_str) + 12.0;
        let rx = mid + END_X + 20.0;
        let pill = Rect::new(rx, cy - 10.0, rw, 20.0);
        painter.rounded(pill, 6.0, p.accent_c().alpha(0.22));
        round_outline(painter, pill, 6.0, 1.0, p.accent_c().alpha(0.75));
        put(painter, rfont, 10.5, rx + 6.0, cy + 4.0, &rate_str, p.accent_c());
    }

    // The right-hand group, laid out from the edge inwards as the mock measures it.
    icons::draw(
        painter,
        LineIcon::FullScreen,
        Rect::new(w - 36.0 - GLYPH * 0.5, cy - GLYPH * 0.5, GLYPH, GLYPH),
        p.text_dim_c(),
    );

    // The zoom menu: "Fit" and a chevron in a small raised pill.
    let pill_h = 24.0;
    let fit_font = Font::ui(11.5).weight(cpui::FontWeight::MEDIUM);
    let fit_w = painter.measure(fit_font, preview.fit);
    let pill_w = fit_w + 30.0;
    let pill = Rect::new(w - 56.0 - pill_w, cy - pill_h * 0.5, pill_w, pill_h);
    painter.rounded(pill, 6.0, p.raised_c());
    put(
        painter,
        fit_font,
        11.5,
        pill.x + 10.0,
        cy + 4.0,
        preview.fit,
        p.text_dim_c(),
    );
    let chev = pill.x + pill.w - 14.0;
    painter.line((chev - 3.0, cy - 0.5), (chev, cy + 3.0), 1.4, p.text_dim_c());
    painter.line((chev + 3.0, cy - 0.5), (chev, cy + 3.0), 1.4, p.text_dim_c());

    // The output meters: two four-point columns driven by live playback level.
    for (col, level) in [preview.meters.0, preview.meters.1].into_iter().enumerate() {
        let mx = w - 123.0 + col as f32 * 6.0;
        let lit = (level.clamp(0.0, 1.0) * 8.0).round() as i32;
        draw_meter(painter, mx, cy - 12.0, 4.0, 24.0, lit, p);
    }

    // Loop.
    icons::draw(
        painter,
        LineIcon::Repeat,
        Rect::new(w - 147.0 - GLYPH * 0.5, cy - GLYPH * 0.5, GLYPH, GLYPH),
        if preview.looped {
            p.accent_c()
        } else {
            p.text_dim_c()
        },
    );
}

/// One meter column: 2-point segments a point apart, lit from the bottom. (`TimelinePanel.swift:706`.)
fn draw_meter(painter: &mut Painter<'_>, x: f32, y: f32, w: f32, h: f32, lit: i32, p: Palette) {
    let seg = 2.0;
    let gap = 1.0;
    let n = (((h + gap) / (seg + gap)).floor() as i32).max(4);
    for i in 0..n {
        let sy = y + h - (i + 1) as f32 * (seg + gap) + gap;
        painter.rect(
            Rect::new(x, sy, w, seg),
            if i < lit { p.meter_low_c() } else { p.well_c() },
        );
    }
}
