//! The Media panel: what's imported, and the search over it. (`UI/LibraryView.swift`.)

use cpui::{Font, Rect, Sizing, Ui};

use crate::theme::{Palette, hairline};
use crate::ui::icons::{self, LineIcon};
use crate::ui::{label_font, mono_font};

/// The panel's own paddings, from the design.
pub const PAD: f32 = 14.0;
pub const HEADER_HEIGHT: f32 = 34.0;
pub const SEARCH_HEIGHT: f32 = 26.0;
pub const TILE_HEIGHT: f32 = 56.0;
pub const THUMB_W: f32 = 64.0;
pub const THUMB_H: f32 = 36.0;

pub struct MediaItem<'a> {
    pub name: &'a str,
    /// "0:42 · 3840×2160", dim, monospaced digits.
    pub detail: &'a str,
    pub selected: bool,
}

pub struct Library<'a> {
    pub palette: Palette,
    pub items: &'a [MediaItem<'a>],
    pub search: &'a str,
}

pub fn draw(ui: &mut Ui<'_>, width: f32, library: Library<'_>) {
    let p = library.palette;
    ui.canvas(width, Sizing::FILL).paint(move |mut painter| {
        let (w, h) = painter.size();
        painter.rect(Rect::new(0.0, 0.0, w, h), p.panel_c());

        // "MEDIA", and the panel's own buttons opposite it.
        let baseline = PAD + 9.0;
        let _ = painter.measure(label_font(), "MEDIA");
        painter.text(label_font(), (PAD, baseline), "MEDIA", p.text_faint_c());

        // Aa (text sizes), the list/grid switch and import, right-aligned.
        let mut bx = w - PAD;
        icons::draw(
            &mut painter,
            LineIcon::Import,
            Rect::new(bx - 12.0, baseline - 10.0, 12.0, 12.0),
            p.text_dim_c(),
        );
        bx -= 22.0;
        icons::draw(
            &mut painter,
            LineIcon::Grid,
            Rect::new(bx - 12.0, baseline - 10.0, 12.0, 12.0),
            p.text_dim_c(),
        );
        bx -= 22.0;
        let aa_font = Font::ui(11.5);
        let aw = painter.measure(aa_font, "Aa");
        painter.text(aa_font, (bx - aw, baseline), "Aa", p.text_dim_c());

        // The search field.
        let search_y = HEADER_HEIGHT + PAD - 6.0;
        let field = Rect::new(PAD, search_y, w - PAD * 2.0, SEARCH_HEIGHT);
        painter.rounded(field, 6.0, p.field_c());
        // A magnifier, then the query or its placeholder.
        let gx = field.x + 9.0;
        let gy = field.y + field.h * 0.5;
        painter.circle((gx + 3.0, gy - 1.0), 3.6, 1.2, p.text_faint_c());
        painter.line((gx + 5.6, gy + 1.6), (gx + 8.5, gy + 4.4), 1.2, p.text_faint_c());
        let query_font = Font::ui(11.5);
        let text_x = gx + 14.0;
        if library.search.is_empty() {
            painter.text(query_font, (text_x, gy + 4.0), "Search", p.text_faint_c());
        } else {
            painter.text(query_font, (text_x, gy + 4.0), library.search, p.text_c());
        }

        // The list.
        let list_top = field.y + field.h + 10.0;
        if library.items.is_empty() {
            painter.text(
                Font::ui(11.5),
                (PAD, list_top + 16.0),
                "Drop media here",
                p.hint_c(),
            );
        }
        for (i, item) in library.items.iter().enumerate() {
            let y = list_top + i as f32 * (TILE_HEIGHT + 4.0);
            if y + TILE_HEIGHT > h {
                break;
            }
            let tile = Rect::new(PAD - 4.0, y, w - (PAD - 4.0) * 2.0, TILE_HEIGHT);
            if item.selected {
                painter.rounded(tile, 7.0, p.ink_at(0.06));
                crate::ui::stroke_rounded(&mut painter, tile, 7.0, 1.2, p.selection_c());
            }
            let thumb = Rect::new(tile.x + 5.0, y + (TILE_HEIGHT - THUMB_H) * 0.5, THUMB_W, THUMB_H);
            painter.rounded(thumb, 4.0, p.lane_c());
            painter.rounded(thumb, 4.0, p.ink_at(0.04));

            let name_font = Font::ui(11.5);
            painter.text(
                name_font,
                (thumb.x + THUMB_W + 8.0, y + 22.0),
                item.name,
                p.text_c(),
            );
            painter.text(
                mono_font(9.5),
                (thumb.x + THUMB_W + 8.0, y + 37.0),
                item.detail,
                p.text_faint_c(),
            );
        }

        // The panel's right edge.
        painter.rect(Rect::new(w - 1.0, 0.0, 1.0, h), hairline(p, false));
    });
}
