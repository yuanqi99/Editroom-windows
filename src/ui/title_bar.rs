//! The title bar: the window's own buttons, the project's name and state, the export progress and
//! the Export button. Editroom draws it in the panel colour with a hairline underneath
//! (`ContentView.swift:107`-`128`, `design/redesign-mock.png`).

use cpui::{Font, Painter, Rect, Sizing, Ui};

use crate::theme::{Palette, hairline};
use crate::ui::{label_font, text_at};

/// The bar's height, from the design (1560 pt wide window: the bar is 44 pt).
pub const HEIGHT: f32 = 44.0;
/// The diameter of the three window buttons.
const LIGHT: f32 = 12.0;
const LIGHT_GAP: f32 = 8.0;

pub struct TitleBar<'a> {
    pub palette: Palette,
    pub title: &'a str,
    /// "Saved", "Edited", …after the title, dim.
    pub state: Option<&'a str>,
    /// Export progress, shown left of the button when something is exporting.
    pub progress: Option<(f32, &'a str)>,
    pub focused: bool,
}

pub fn draw(ui: &mut Ui<'_>, bar: TitleBar<'_>) {
    let p = bar.palette;
    ui.canvas(Sizing::FILL, HEIGHT).paint(move |mut painter| {
            let (w, h) = painter.size();
            painter.rect(Rect::new(0.0, 0.0, w, h), p.panel_c());

            // The three window buttons, dimmed while the window is in the background. A filled
            // circle is a rounded square at the radius, since the canvas only strokes circles.
            let alpha = if bar.focused { 1.0 } else { 0.45 };
            let colours = [0xFF5F57_u32, 0xFEBC2E, 0x28C840];
            let mut x = 20.0;
            for hex in colours {
                let radius = LIGHT * 0.5;
                let centre = (x + radius, h * 0.5);
                painter.rounded(
                    Rect::new(
                        centre.0 - radius,
                        centre.1 - radius,
                        radius * 2.0,
                        radius * 2.0,
                    ),
                    radius,
                    cpui::Color::hex(hex).alpha(alpha),
                );
                x += LIGHT + LIGHT_GAP;
            }

            // The project's name, centred, with its state after it.
            let title_font = Font::ui(12.0).weight(cpui::FontWeight::MEDIUM);
            let state_font = Font::ui(12.0);
            let title_w = painter.measure(title_font, bar.title);
            let state_text = bar.state.unwrap_or("");
            let state_w = if state_text.is_empty() {
                0.0
            } else {
                painter.measure(state_font, state_text) + 8.0
            };
            let total = title_w + state_w;
            let mut tx = (w - total) * 0.5;
            let baseline = h * 0.5 + 4.0;
            tx = text_at(&mut painter, title_font, tx, baseline, bar.title, p.text_c());
            if !state_text.is_empty() {
                painter.text(
                    state_font,
                    (tx + 8.0, baseline),
                    format_args!("· {state_text}"),
                    p.text_faint_c(),
                );
            }

            // Export, the white pill at the right; progress and its percentage to its left.
            let pill_font = Font::ui(11.5).weight(cpui::FontWeight::SEMIBOLD);
            // The pill's size is fixed, as the design draws it, rather than measured from the font.
            let pill_w = 66.0;
            let pill_h = 28.0;
            let pill_x = w - 16.0 - pill_w;
            let pill_y = (h - pill_h) * 0.5;
            painter.rounded(Rect::new(pill_x, pill_y, pill_w, pill_h), pill_h * 0.5, p.text_c());
            let export_w = painter.measure(pill_font, "Export");
            painter.text(
                pill_font,
                (pill_x + (pill_w - export_w) * 0.5, pill_y + pill_h * 0.5 + 4.0),
                "Export",
                p.on_text_c(),
            );

            if let Some((fraction, caption)) = bar.progress {
                // A thin track with its fill, then the caption: "60% · 0:41".
                let caption_font = Font::ui(11.0);
                let caption_w = painter.measure(caption_font, caption);
                let track_w = 44.0;
                let track_x = pill_x - 12.0 - caption_w - 8.0 - track_w;
                let track_y = h * 0.5 - 1.5;
                painter.rounded(Rect::new(track_x, track_y, track_w, 3.0), 1.5, p.ink_at(0.12));
                painter.rounded(
                    Rect::new(track_x, track_y, track_w * fraction.clamp(0.0, 1.0), 3.0),
                    1.5,
                    p.text_c(),
                );
                painter.text(
                    caption_font,
                    (track_x + track_w + 8.0, h * 0.5 + 3.5),
                    caption,
                    p.text_dim_c(),
                );
            }

            // The hairline under the bar.
            painter.rect(Rect::new(0.0, h - 1.0, w, 1.0), hairline(p, true));
        });
}

/// The tabs above the editor, left of the window buttons' row, when a workspace has several
/// projects open (`UI/TabStrip.swift`). Drawn here while there is one project.
#[allow(dead_code)]
fn _tabs_are_drawn_by_the_strip() {
    let _ = label_font();
}
