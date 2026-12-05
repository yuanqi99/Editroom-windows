//! The inspector: the selected clip's playback, transform, colour and transitions.
//! (`UI/InspectorView.swift`, drawn to `design/redesign-mock.png`.)
//!
//! The panel is a fixed 320 points wide. Everything below is laid out at the mock's own
//! positions — a 50-point header, then hairline-separated groups — squeezed by the same factor if
//! the window is shorter than the design's, so the last row still lands on screen.

use cpui::{Color, Font, Painter, Rect, Sizing, Ui};

use crate::theme::{Palette, hairline};
use crate::ui::library::{disc, put, round_outline, spaced, spaced_width};
use crate::ui::{label_font, mono_font};

/// `InspectorView.width` (`InspectorView.swift:6`).
pub const WIDTH: f32 = 320.0;
const PAD: f32 = 19.0;
const HEADER_HEIGHT: f32 = 50.0;
/// Where the CAPTIONS group's label sits, under the header and the line that explains the empty
/// panel: the same rhythm the clip groups keep (a label, a hairline, then a row every 26 points).
const CAPTIONS_TOP: f32 = 112.0;
/// The colour well a CAPTIONS row shows (`ColorField`'s own size).
const SWATCH_W: f32 = 46.0;
const SWATCH_H: f32 = 18.0;
/// `Theme.label()`'s tracking.
const KERN: f32 = 1.6;
/// The height the mock's layout needs, header to the fade row.
const DESIGN_HEIGHT: f32 = 518.0;

pub struct Inspector<'a> {
    pub palette: Palette,
    /// The selected clip's name, "Ridge walk"; empty when nothing is selected.
    pub clip_name: &'a str,
    /// "V1 · 00:06:0:18".
    pub clip_detail: &'a str,
    /// 2.0 = 200%.
    pub speed: f32,
    pub volume_db: f32,
    /// 1.0 = 100%.
    pub scale: f32,
    pub offset_x: i32,
    pub offset_y: i32,
    /// The sequence's caption look, when it has a caption track: the CAPTIONS group shows it while
    /// no clip is selected. Read only — this round draws the style, it does not write it back.
    pub captions: Option<Captions>,
}

/// `CaptionStyle` as the panel draws it (`Model/Captions.swift:12`).
#[derive(Debug, Clone, Copy)]
pub struct Captions {
    /// Point size against a 1080-pixel frame (`CaptionStyle.sizeRange`, 28…140).
    pub size: f64,
    /// The centre, as a fraction of the frame's height (10…95 % in the design).
    pub y: f64,
    /// Whether the word being said is lit.
    pub highlight: bool,
    pub text: Color,
    pub highlight_colour: Color,
    pub outline: bool,
}

pub fn draw(ui: &mut Ui<'_>, inspector: Inspector<'_>) {
    let p = inspector.palette;
    ui.canvas(WIDTH, Sizing::FILL).paint(move |mut painter| {
        let (w, h) = painter.size();
        painter.rect(Rect::new(0.0, 0.0, w, h), p.panel_c());
        // The panel's left edge.
        painter.rect(Rect::new(0.0, 0.0, 1.0, h), hairline(p, false));

        if inspector.clip_name.is_empty() {
            draw_nothing_selected(&mut painter, w, p, inspector.captions);
            return;
        }

        // The design's own rhythm, squeezed only if the window is shorter than the mock's.
        let k = ((h - 4.0) / DESIGN_HEIGHT).min(1.0).max(0.6);
        let y = |v: f32| v * k;

        draw_header(&mut painter, w, p, &inspector);
        draw_playback(&mut painter, w, p, &inspector, k);
        draw_transform(&mut painter, w, p, &inspector, k);
        draw_color(&mut painter, w, p, k);
        draw_transitions(&mut painter, w, p, k);
        let _ = y;
    });
}

/// No selection: the panel keeps its header and says what to do, then shows the sequence's
/// caption look when it has one (`Style`, `InspectorView.swift:137`-`162`).
fn draw_nothing_selected(painter: &mut Painter<'_>, w: f32, p: Palette, captions: Option<Captions>) {
    clip_glyph(painter, p);
    put(
        painter,
        Font::ui(13.0).weight(cpui::FontWeight::SEMIBOLD),
        13.0,
        PAD + 21.0,
        HEADER_HEIGHT * 0.5 + 4.5,
        "Sequence",
        p.text_c(),
    );
    rule(painter, w, HEADER_HEIGHT - 0.5, p);

    put(
        painter,
        Font::ui(11.5),
        11.5,
        PAD,
        HEADER_HEIGHT + 26.0,
        "Select a clip to edit it",
        p.hint_c(),
    );

    if let Some(captions) = captions {
        draw_captions_group(painter, w, p, captions);
    }
}

/// CAPTIONS: the sequence's caption look, laid out on the same grid the clip groups use — a
/// tracked-out label, a row per setting, values right-aligned.
fn draw_captions_group(painter: &mut Painter<'_>, w: f32, p: Palette, captions: Captions) {
    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        CAPTIONS_TOP,
        "CAPTIONS",
        KERN,
        p.text_faint_c(),
    );

    let row_font = Font::ui(11.5);
    let value_font = mono_font(11.0);
    let track_x = PAD + 74.0;
    let track_w = (w - PAD - 62.0 - track_x).max(20.0);
    // The wells are right-aligned, so the switch beside one stands a little to its left.
    let swatch_x = w - PAD - SWATCH_W;
    let switch_x = swatch_x - 34.0;

    // Size: 28…140 points against a 1080-pixel frame.
    let size = captions.size.clamp(28.0, 140.0);
    let size_fraction = ((size - 28.0) / (140.0 - 28.0)).clamp(0.0, 1.0) as f32;
    caption_slider(
        painter,
        w,
        p,
        row_font,
        value_font,
        track_x,
        track_w,
        0,
        "Size",
        &format!("{}", size.round() as i32),
        size_fraction,
    );

    // Position: how far down the frame the caption sits, as a percentage.
    let percent = (captions.y * 100.0).clamp(10.0, 95.0);
    let y_fraction = ((percent - 10.0) / (95.0 - 10.0)).clamp(0.0, 1.0) as f32;
    caption_slider(
        painter,
        w,
        p,
        row_font,
        value_font,
        track_x,
        track_w,
        1,
        "Position",
        &format!("{}%", percent.round() as i32),
        y_fraction,
    );

    // Text: the colour the words are written in.
    caption_row_label(painter, p, row_font, 2, "Text");
    caption_swatch(painter, p, caption_swatch_rect(w, 2), captions.text, true);

    // Word highlight: the colour the word being said takes, and whether it takes one at all.
    caption_row_label(painter, p, row_font, 3, "Highlight");
    caption_switch(painter, p, switch_x, caption_row_y(3) - 6.0, captions.highlight);
    caption_swatch(painter, p, caption_swatch_rect(w, 3), captions.highlight_colour, captions.highlight);

    // Outline: whether the words are edged.
    caption_row_label(painter, p, row_font, 4, "Outline");
    caption_switch(painter, p, swatch_x, caption_row_y(4) - 6.0, captions.outline);

    rule(painter, w, CAPTIONS_TOP + 5.0 * 26.0 + 4.0, p);
}

/// The baseline of one CAPTIONS row, counted from the group's label.
fn caption_row_y(index: i32) -> f32 {
    CAPTIONS_TOP + 22.0 + index as f32 * 26.0
}

/// A row's colour well, right-aligned in the panel.
fn caption_swatch_rect(w: f32, index: i32) -> Rect {
    Rect::new(w - PAD - SWATCH_W, caption_row_y(index) - 6.0, SWATCH_W, SWATCH_H)
}

/// A row's name, on the panel's left gutter.
fn caption_row_label(painter: &mut Painter<'_>, p: Palette, font: Font, index: i32, name: &str) {
    put(
        painter,
        font,
        11.5,
        PAD + 2.5,
        caption_row_y(index) + 4.0,
        name,
        p.text_dim_c(),
    );
}

/// A CAPTIONS row that is a slider and its value: the track, the knob, the number at the right.
#[allow(clippy::too_many_arguments)]
fn caption_slider(
    painter: &mut Painter<'_>,
    w: f32,
    p: Palette,
    row_font: Font,
    value_font: Font,
    track_x: f32,
    track_w: f32,
    index: i32,
    name: &str,
    value: &str,
    fraction: f32,
) {
    let cy = caption_row_y(index);
    caption_row_label(painter, p, row_font, index, name);

    // The same track the transform group draws: quiet behind the knob, lit ahead of it.
    painter.rounded(Rect::new(track_x, cy - 1.0, track_w, 2.0), 1.0, p.ink_at(0.12));
    let knob_x = track_x + track_w * fraction;
    painter.rounded(
        Rect::new(track_x, cy - 1.0, (knob_x - track_x).max(0.0), 2.0),
        1.0,
        p.text_c(),
    );
    disc(painter, (knob_x, cy), 9.75, p.panel_c());
    disc(painter, (knob_x, cy), 6.75, p.text_c());

    let vw = painter.measure(value_font, value);
    put(
        painter,
        value_font,
        11.0,
        w - PAD - vw,
        cy + 4.0,
        value,
        p.text_c(),
    );
}

/// A colour well, as `ColorField` draws it: the colour, a ring, and dimmed when it is off.
fn caption_swatch(painter: &mut Painter<'_>, p: Palette, rect: Rect, colour: Color, on: bool) {
    let shown = if on {
        colour
    } else {
        colour.mix(p.panel_c(), 0.62)
    };
    painter.rounded(rect, 6.0, shown);
    round_outline(painter, rect, 6.0, 1.0, p.ink_at(0.18));
}

/// A switch, drawn as the design's toggle: a track with the knob at the end it is set to.
fn caption_switch(painter: &mut Painter<'_>, p: Palette, x: f32, y: f32, on: bool) {
    let rect = Rect::new(x, y, 28.0, 14.0);
    painter.rounded(rect, 7.0, if on { p.accent_c() } else { p.ink_at(0.12) });
    let cx = if on { rect.x + rect.w - 7.0 } else { rect.x + 7.0 };
    let knob = if on { p.on_text_c() } else { p.text_faint_c() };
    disc(painter, (cx, rect.y + rect.h * 0.5), 5.0, knob);
}

/// The little frame glyph that marks the panel's subject.
fn clip_glyph(painter: &mut Painter<'_>, p: Palette) {
    let icon = Rect::new(PAD, HEADER_HEIGHT * 0.5 - 5.5, 13.0, 11.0);
    round_outline(painter, icon, 2.0, 1.2, p.text_dim_c());
    painter.rect(
        Rect::new(icon.x + 2.0, icon.y + 2.0, 3.0, icon.h - 4.0),
        p.text_dim_c(),
    );
}

/// The clip's name and where it sits on the timeline.
fn draw_header(painter: &mut Painter<'_>, w: f32, p: Palette, ins: &Inspector<'_>) {
    clip_glyph(painter, p);
    put(
        painter,
        Font::ui(13.0).weight(cpui::FontWeight::SEMIBOLD),
        13.0,
        PAD + 21.0,
        HEADER_HEIGHT * 0.5 + 4.5,
        ins.clip_name,
        p.text_c(),
    );

    let detail_font = mono_font(10.0);
    let dw = painter.measure(detail_font, ins.clip_detail);
    put(
        painter,
        detail_font,
        10.0,
        w - PAD - dw,
        HEADER_HEIGHT * 0.5 + 4.0,
        ins.clip_detail,
        p.text_faint_c(),
    );
    rule(painter, w, HEADER_HEIGHT - 0.5, p);
}

/// PLAYBACK: the two big readouts, their labels, and the ruler under them.
fn draw_playback(painter: &mut Painter<'_>, w: f32, p: Palette, ins: &Inspector<'_>, k: f32) {
    let content = w - PAD * 2.0;
    let col_w = (content - 20.0) * 0.5;
    let col2 = PAD + col_w + 20.0;
    let y = |v: f32| v * k;

    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        y(73.0),
        "PLAYBACK",
        KERN,
        p.text_faint_c(),
    );

    // The values: 26-point figures with a smaller unit trailing each.
    let big = Font::ui(26.0).weight(cpui::FontWeight::MEDIUM);
    let unit = Font::ui(11.5);
    let speed = format!("{}", (ins.speed * 100.0).round() as i32);
    let sw = painter.measure(big, &speed);
    put(painter, big, 26.0, PAD, y(107.0), &speed, p.text_c());
    put(painter, unit, 11.5, PAD + sw + 1.5, y(107.0), "%", p.text_c());

    let vol = format!("{:.1}", ins.volume_db);
    put(painter, big, 26.0, col2, y(107.0), &vol, p.text_c());
    let vw = painter.measure(big, &vol);
    put(painter, unit, 11.5, col2 + vw + 1.5, y(107.0), "dB", p.text_c());

    // The underlines that separate the readouts from their labels.
    let line_color = p.ink_at(0.12);
    painter.rect(Rect::new(PAD, y(117.0), col_w, 1.0), line_color);
    painter.rect(Rect::new(col2, y(117.0), col_w, 1.0), line_color);

    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        y(132.0),
        "SPEED",
        KERN,
        p.text_faint_c(),
    );
    spaced(
        painter,
        label_font(),
        10.0,
        col2,
        y(132.0),
        "VOLUME",
        KERN,
        p.text_faint_c(),
    );

    // The scale: 40 ticks across the content width, every sixth one short and brighter, with the
    // current value marked in accent.
    let ticks = 40;
    let top = y(147.0);
    let tall = 26.0;
    let short = 14.0;
    for i in 0..ticks {
        let t = i as f32 / (ticks - 1) as f32;
        let x = PAD + t * content;
        let is_mark = i % 6 == 0;
        let (height, color) = if is_mark {
            (short, p.ink_at(0.43))
        } else {
            (tall, p.ink_at(0.17))
        };
        painter.rect(
            Rect::new(x, top + (tall - height) * 0.5, 1.0, height),
            color,
        );
    }
    painter.rect(
        Rect::new(PAD + content * 0.57, top, 1.5, tall),
        p.accent_c(),
    );

    rule(painter, w, y(179.0), p);
}

/// TRANSFORM: Scale, X and Y, each a label, a track with its knob, and the value at the right.
fn draw_transform(painter: &mut Painter<'_>, w: f32, p: Palette, ins: &Inspector<'_>, k: f32) {
    let y = |v: f32| v * k;
    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        y(203.5),
        "TRANSFORM",
        KERN,
        p.text_faint_c(),
    );
    let reset = Font::ui(10.5);
    let rw = painter.measure(reset, "Reset");
    put(painter, reset, 10.5, w - PAD - rw, y(203.5), "Reset", p.text_dim_c());

    let rows: [(&str, String, f32); 3] = [
        (
            "Scale",
            format!("{}%", (ins.scale * 100.0).round() as i32),
            (0.5 + (ins.scale - 1.0) * 0.5).clamp(0.0, 1.0),
        ),
        (
            "X",
            format!("{}", ins.offset_x),
            (ins.offset_x as f32 / 2000.0 + 0.5).clamp(0.0, 1.0),
        ),
        (
            "Y",
            format!("{}", ins.offset_y),
            (ins.offset_y as f32 / 2000.0 + 0.5).clamp(0.0, 1.0),
        ),
    ];

    let row_font = Font::ui(11.5);
    let value_font = mono_font(11.0);
    let track_x = PAD + 74.0;
    let track_w = w - PAD - 62.0 - track_x;
    for (i, (name, value, fraction)) in rows.iter().enumerate() {
        let cy = y(233.25 + i as f32 * 30.0);
        put(painter, row_font, 11.5, PAD + 2.5, cy + 4.0, *name, p.text_dim_c());

        // The track: quiet behind the knob, the clip's own colour ahead of it.
        painter.rounded(Rect::new(track_x, cy - 1.0, track_w, 2.0), 1.0, p.ink_at(0.12));
        let knob_x = track_x + track_w * fraction;
        painter.rounded(
            Rect::new(track_x, cy - 1.0, (knob_x - track_x).max(0.0), 2.0),
            1.0,
            p.text_c(),
        );
        // The knob: a disc with a panel-coloured ring around it, so it reads on the track.
        disc(painter, (knob_x, cy), 9.75, p.panel_c());
        disc(painter, (knob_x, cy), 6.75, p.text_c());

        let vw = painter.measure(value_font, value);
        put(
            painter,
            value_font,
            11.0,
            w - PAD - vw,
            cy + 4.0,
            value,
            p.text_c(),
        );
    }

    rule(painter, w, y(314.5), p);
}

/// COLOR: the three colour wheels with their level labels, exactly on the mock's grid.
fn draw_color(painter: &mut Painter<'_>, w: f32, p: Palette, k: f32) {
    let y = |v: f32| v * k;
    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        y(339.0),
        "COLOR",
        KERN,
        p.text_faint_c(),
    );
    let reset = Font::ui(10.5);
    let rw = painter.measure(reset, "Reset");
    put(painter, reset, 10.5, w - PAD - rw, y(339.0), "Reset", p.text_dim_c());

    // Three 72-point wheels, 30 apart, 22 in from each edge — the mock's own grid.
    let d = 72.0 * k;
    let edge = 22.0;
    let gap = ((w - edge * 2.0 - d * 3.0) / 2.0).max(0.0);
    let names = ["SHADOWS", "MID", "HIGHLIGHTS"];
    let top = y(354.0);
    for (i, name) in names.iter().enumerate() {
        let cx = edge + d * 0.5 + i as f32 * (d + gap);
        let cy = top + d * 0.5;
        hue_wheel(painter, (cx, cy), d * 0.5 - 4.0, p);
        // The crosshair through the middle, then the puck.
        painter.line((cx - 9.0, cy), (cx + 9.0, cy), 1.0, p.ink_at(0.10));
        painter.line((cx, cy - 9.0), (cx, cy + 9.0), 1.0, p.ink_at(0.10));
        disc(painter, (cx, cy), 3.0, p.text_c());

        let font = label_font();
        let lw = spaced_width(painter, font, name, KERN);
        spaced(
            painter,
            font,
            10.0,
            cx - lw * 0.5,
            y(442.0),
            name,
            KERN,
            p.text_faint_c(),
        );
    }

    rule(painter, w, y(451.0), p);
}

/// TRANSITIONS: the group's label with its accent dot, and the single fade row under it.
fn draw_transitions(painter: &mut Painter<'_>, w: f32, p: Palette, k: f32) {
    let y = |v: f32| v * k;
    spaced(
        painter,
        label_font(),
        10.0,
        PAD,
        y(471.5),
        "TRANSITIONS",
        KERN,
        p.text_faint_c(),
    );
    disc(painter, (w - PAD - 3.0, y(469.0)), 3.0, p.accent_c());
    rule(painter, w, y(485.0), p);

    put(painter, Font::ui(11.5), 11.5, PAD, y(505.5), "FADE", p.text_c());
}

/// A hue ring: colour sampled around the circle, drawn as short chords. The wheel runs red at
/// three o'clock, green at six, cyan at nine and magenta at twelve.
fn hue_wheel(painter: &mut Painter<'_>, centre: (f32, f32), radius: f32, p: Palette) {
    use std::f32::consts::TAU;
    let steps = 96;
    let width = 3.0;
    let (cx, cy) = centre;
    for i in 0..steps {
        let a0 = i as f32 / steps as f32 * TAU;
        let a1 = (i + 1) as f32 / steps as f32 * TAU;
        let from = (cx + radius * a0.cos(), cy + radius * a0.sin());
        let to = (cx + radius * a1.cos(), cy + radius * a1.sin());
        painter.line(from, to, width, hsv(a0 / TAU * 360.0).mix(p.panel_c(), 0.12));
    }
    let _ = p;
}

/// HSV with full saturation, for the colour wheels.
fn hsv(hue: f32) -> Color {
    let h = hue.rem_euclid(360.0) / 60.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    let (r, g, b) = match h as i32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    let f = |v: f32| (v * 255.0).round() as u32;
    Color::hex((f(r) << 16) | (f(g) << 8) | f(b))
}

/// A hairline across the panel's content, above a group.
fn rule(painter: &mut Painter<'_>, w: f32, y: f32, p: Palette) {
    painter.rect(Rect::new(PAD, y, w - PAD * 2.0, 1.0), hairline(p, false));
}
