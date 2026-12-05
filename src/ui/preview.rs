//! The viewer: the picture, and the transport under it. (`UI/PreviewView.swift`,
//! `UI/ViewerScreen.swift`.)

use cpui::{Color, Font, Rect, Sizing, Ui};

use crate::theme::Palette;
use crate::ui::icons::{self, LineIcon};
use crate::ui::mono_font;

/// The transport's height: the row of buttons under the picture.
pub const TRANSPORT_HEIGHT: f32 = 44.0;
/// The picture's margin inside the panel.
pub const MARGIN: f32 = 16.0;

pub struct Preview<'a> {
    pub palette: Palette,
    /// The timecode at the playhead, "00:00:12:06".
    pub timecode: &'a str,
    /// The sequence's length, "00:01:24:15".
    pub duration: &'a str,
    pub playing: bool,
    pub looped: bool,
    /// "Fit", "Fill", …
    pub fit: &'a str,
}

pub fn draw(ui: &mut Ui<'_>, preview: Preview<'_>) {
    let p = preview.palette;
    ui.canvas(Sizing::FILL, Sizing::FILL).paint(move |mut painter| {
        let (w, h) = painter.size();
        // The viewer stays black in every theme, light included (`Theme.swift:111`).
        painter.rect(Rect::new(0.0, 0.0, w, h), Color::hex(0x000000));

        // The picture's frame: the largest 16:9 inside the margins, above the transport.
        let stage_h = (h - TRANSPORT_HEIGHT - MARGIN * 2.0).max(0.0);
        let stage_w = (w - MARGIN * 2.0).max(0.0);
        let (pw, ph) = if stage_w / stage_h > 16.0 / 9.0 {
            (stage_h * 16.0 / 9.0, stage_h)
        } else {
            (stage_w, stage_w * 9.0 / 16.0)
        };
        let px = (w - pw) * 0.5;
        let py = MARGIN + (stage_h - ph) * 0.5;
        painter.rect(Rect::new(px, py, pw, ph), Color::hex(0x0E0E0E));
        // Nothing is loaded yet: the hint in the middle of the picture.
        let hint_font = Font::ui(12.0);
        let hint = "No clip in the viewer";
        let tw = painter.measure(hint_font, hint);
        painter.text(
            hint_font,
            (px + (pw - tw) * 0.5, py + ph * 0.5),
            hint,
            Color::hex(0x4A4A48),
        );

        // The transport.
        let ty = h - TRANSPORT_HEIGHT;
        let cy = ty + TRANSPORT_HEIGHT * 0.5;

        // The timecode, and the sequence's length dim after it.
        let tc_font = mono_font(13.0);
        let mut x = MARGIN + 4.0;
        let baseline = cy + 4.5;
        x = crate::ui::text_at(&mut painter, tc_font, x, baseline, preview.timecode, p.text_c());
        let dur_font = mono_font(11.0);
        painter.text(dur_font, (x + 8.0, baseline), format_args!("/ {}", preview.duration), p.text_faint_c());

        // The buttons, centred: to-start, back, play, forward, to-end.
        let centre = w * 0.5;
        let play_r = 17.0;
        painter.circle((centre, cy), play_r, 0.0, Color::hex(0xEDEDEA));
        icons::draw(
            &mut painter,
            if preview.playing {
                LineIcon::Pause
            } else {
                LineIcon::Play
            },
            Rect::new(centre - 7.0, cy - 7.0, 14.0, 14.0),
            Color::hex(0x0A0A0A),
        );
        let icon_at = |painter: &mut cpui::Painter<'_>, cx: f32, icon: LineIcon| {
            icons::draw(
                painter,
                icon,
                Rect::new(cx - 7.0, cy - 7.0, 14.0, 14.0),
                p.text_dim_c(),
            );
        };
        icon_at(&mut painter, centre - play_r - 22.0, LineIcon::ToStart);
        icon_at(&mut painter, centre - play_r - 48.0, LineIcon::StepBack);
        icon_at(&mut painter, centre + play_r + 22.0, LineIcon::StepForward);
        icon_at(&mut painter, centre + play_r + 48.0, LineIcon::ToEnd);

        // The right-hand controls: loop, the fit menu and full screen.
        let mut rx = w - MARGIN;
        let pill_font = Font::ui(11.0);
        let fit_w = 44.0;
        let fit_rect = Rect::new(rx - fit_w, cy - 11.0, fit_w, 22.0);
        painter.rounded(fit_rect, 5.0, p.ink_at(0.08));
        let fit_text_w = painter.measure(pill_font, preview.fit);
        painter.text(
            pill_font,
            (fit_rect.x + (fit_w - fit_text_w) * 0.5, cy + 4.0),
            preview.fit,
            p.text_c(),
        );
        rx = fit_rect.x - 14.0;
        icons::draw(
            &mut painter,
            LineIcon::FullScreen,
            Rect::new(rx - 14.0, cy - 7.0, 14.0, 14.0),
            p.text_dim_c(),
        );
        rx -= 30.0;
        let loop_color = if preview.looped {
            p.accent_c()
        } else {
            p.text_dim_c()
        };
        icons::draw(
            &mut painter,
            LineIcon::Repeat,
            Rect::new(rx - 14.0, cy - 7.0, 14.0, 14.0),
            loop_color,
        );
    });
}
