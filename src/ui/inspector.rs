//! The inspector: the selected clip's playback, transform, colour and transitions.
//! (`UI/InspectorView.swift`, `design/redesign-mock.png`.)

use cpui::{Color, Font, Rect, Sizing, Ui};

use crate::theme::{Palette, hairline};
use crate::ui::{label_font, mono_font};

/// `InspectorView.width` (`InspectorView.swift:6`).
pub const WIDTH: f32 = 320.0;
const PAD: f32 = 16.0;
const HEADER_HEIGHT: f32 = 44.0;
const GROUP_GAP: f32 = 20.0;

pub struct Inspector<'a> {
    pub palette: Palette,
    /// The selected clip's name, "Ridge walk".
    pub clip_name: &'a str,
    /// "V1 · 00:06:0:18".
    pub clip_detail: &'a str,
    pub speed: f32,
    pub volume_db: f32,
}

pub fn draw(ui: &mut Ui<'_>, inspector: Inspector<'_>) {
    let p = inspector.palette;
    ui.canvas(WIDTH, Sizing::FILL).paint(move |mut painter| {
        let (w, h) = painter.size();
        painter.rect(Rect::new(0.0, 0.0, w, h), p.panel_c());
        // The panel's left edge.
        painter.rect(Rect::new(0.0, 0.0, 1.0, h), hairline(p, false));

        // Nothing selected: the panel is a hint, and none of the controls below.
        if inspector.clip_name.is_empty() {
            painter.text(label_font(), (PAD, 24.0), "INSPECTOR", p.text_faint_c());
            painter.text(
                Font::ui(11.5),
                (PAD, 56.0),
                "Select a clip to edit it",
                p.hint_c(),
            );
            return;
        }

        // The clip's name and where it sits.
        let mut y = HEADER_HEIGHT * 0.5 + 4.0;
        painter.text(
            Font::ui(13.0).weight(cpui::FontWeight::SEMIBOLD),
            (PAD, y),
            inspector.clip_name,
            p.text_c(),
        );
        let detail_font = mono_font(10.0);
        let dw = painter.measure(detail_font, inspector.clip_detail);
        painter.text(
            detail_font,
            (w - PAD - dw, y),
            inspector.clip_detail,
            p.text_faint_c(),
        );
        painter.rect(
            Rect::new(PAD, HEADER_HEIGHT - 1.0, w - PAD * 2.0, 1.0),
            hairline(p, false),
        );

        // PLAYBACK: the speed as a big number, the volume beside it, and a scale under them.
        y = HEADER_HEIGHT + GROUP_GAP;
        painter.text(label_font(), (PAD, y), "PLAYBACK", p.text_faint_c());
        y += 22.0;
        let big_font = Font::ui(26.0).weight(cpui::FontWeight::MEDIUM);
        let speed_text = format!("{}%", (inspector.speed * 100.0).round() as i32);
        painter.text(big_font, (PAD, y + 18.0), speed_text, p.text_c());
        let volume_text = format!("{:.1} dB", inspector.volume_db);
        let vw = painter.measure(big_font, &volume_text);
        painter.text(big_font, (w - PAD - vw, y + 18.0), volume_text, p.text_c());
        y += 26.0;
        painter.text(label_font(), (PAD, y + 8.0), "SPEED", p.text_faint_c());
        let vlab = painter.measure(label_font(), "VOLUME");
        painter.text(label_font(), (w - PAD - vlab, y + 8.0), "VOLUME", p.text_faint_c());
        y += 16.0;
        // The ruler under them: one tick per step, the current one in accent.
        let ticks = 40;
        let step = (w - PAD * 2.0) / ticks as f32;
        for i in 0..ticks {
            let tx = PAD + i as f32 * step;
            let tall = i % 5 == 0;
            painter.rect(
                Rect::new(tx, y, 1.0, if tall { 9.0 } else { 5.0 }),
                p.ink_at(0.18),
            );
        }
        let marker_x = PAD + (w - PAD * 2.0) * 0.62;
        painter.rect(Rect::new(marker_x, y - 2.0, 2.0, 13.0), p.accent_c());
        y += 28.0;

        // TRANSFORM: Scale, X, Y rows and Reset.
        painter.text(label_font(), (PAD, y), "TRANSFORM", p.text_faint_c());
        let reset = "Reset";
        let rw = painter.measure(Font::ui(10.5), reset);
        painter.text(Font::ui(10.5), (w - PAD - rw, y), reset, p.text_faint_c());
        y += 20.0;
        for (name, value, fraction) in [("Scale", "112%", 0.55_f32), ("X", "0", 0.5), ("Y", "-64", 0.35)] {
            let row_font = Font::ui(11.0);
            painter.text(row_font, (PAD, y + 4.0), name, p.text_dim_c());
            let track_x = PAD + 52.0;
            let track_w = w - PAD * 2.0 - 52.0 - 44.0;
            painter.rounded(Rect::new(track_x, y, track_w, 2.0), 1.0, p.control_c());
            painter.rounded(
                Rect::new(track_x, y, track_w * fraction, 2.0),
                1.0,
                p.text_dim_c(),
            );
            painter.circle(
                (track_x + track_w * fraction, y + 1.0),
                5.0,
                0.0,
                p.text_c(),
            );
            let vfont = mono_font(10.5);
            let vw = painter.measure(vfont, value);
            painter.text(vfont, (w - PAD - vw, y + 4.0), value, p.text_c());
            y += 24.0;
        }

        // COLOUR: three wheels —shadows, mid, highlights.
        y += 6.0;
        painter.text(label_font(), (PAD, y), "COLOR", p.text_faint_c());
        let rw = painter.measure(Font::ui(10.5), reset);
        painter.text(Font::ui(10.5), (w - PAD - rw, y), reset, p.text_faint_c());
        y += 24.0;
        let wheel = 62.0;
        let gap = (w - PAD * 2.0 - wheel * 3.0) / 2.0;
        for (i, name) in ["SHADOWS", "MID", "HIGHLIGHTS"].iter().enumerate() {
            let cx = PAD + wheel * 0.5 + i as f32 * (wheel + gap);
            let cy = y + wheel * 0.5;
            // The wheel's rim, then four quadrant arcs standing in for the hue ring.
            painter.circle((cx, cy), wheel * 0.5, 2.0, p.control_c());
            painter.circle((cx, cy), wheel * 0.5 - 2.0, 6.0, p.lane_c());
            painter.circle((cx, cy), 3.0, 0.0, p.text_c());
            let lf = label_font();
            let lw = painter.measure(lf, name);
            painter.text(lf, (cx - lw * 0.5, y + wheel + 14.0), *name, p.text_faint_c());
        }
        y += wheel + 26.0;

        // TRANSITIONS: FADE, with its dot.
        painter.text(label_font(), (PAD, y), "TRANSITIONS", p.text_faint_c());
        painter.circle((w - PAD - 3.0, y - 3.0), 3.0, 0.0, p.accent_c());
        y += 20.0;
        painter.text(Font::ui(12.0), (PAD, y), "FADE", p.text_c());

        let _ = label_font();
    });
}
