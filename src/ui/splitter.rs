//! A draggable line between two panels — the splitter Editroom draws between the media panel and
//! the viewer, and between the editor and the timeline (`UI/Theme.swift:460`).
//!
//! In the Swift app the line is one point and the thing you grab is a nine-point overlay on top of
//! it. cpui lays every element out in flow, with no overlay, so the grab area is nine points wide
//! and the line is drawn down its middle: the pointer gets the same target, at the cost of eight
//! points of layout that Swift did not spend. Recorded in `docs/README.md`.

use cpui::{Rect, Sizing, Style, Ui};

use crate::theme::{Palette, hairline};

/// How wide the grab area is. (`Theme.swift:475`, the splitter's nine-point overlay.)
pub const HIT: f32 = 9.0;

/// Whether a splitter is being dragged, so the line can stay lit after the pointer leaves it.
#[derive(Default, Clone, Copy)]
pub struct Drag {
    active: bool,
}

impl Drag {
    pub fn is_active(self) -> bool {
        self.active
    }
}

/// A vertical splitter. Returns the new boundary while it is being dragged: the pointer's x, which
/// the caller clamps and turns into the panel's width.
pub fn vertical(ui: &mut Ui<'_>, p: Palette, drag: &mut Drag) -> Option<f32> {
    let ((), response) = ui
        .container(Style::row().w(HIT).h_fill())
        .children_with_response(|ui| {
            let lit = drag.active;
            ui.canvas(HIT, Sizing::FILL).paint(move |mut painter| {
                let (w, h) = painter.size();
                let x = ((w - 1.0) * 0.5).round();
                painter.rect(
                    Rect::new(x, 0.0, 1.0, h),
                    if lit {
                        p.ink_at(0.45)
                    } else {
                        hairline(p, false)
                    },
                );
            });
        });
    track(ui, drag, &response)?;
    // The pointer is the line's middle, so the boundary it sets is the pointer's own x.
    ui.pointer().map(|(x, _)| x)
}

/// A horizontal splitter. Returns the pointer's y while it is being dragged.
pub fn horizontal(ui: &mut Ui<'_>, p: Palette, drag: &mut Drag) -> Option<f32> {
    let ((), response) = ui
        .container(Style::row().w_fill().h(HIT))
        .children_with_response(|ui| {
            let lit = drag.active;
            ui.canvas(Sizing::FILL, HIT).paint(move |mut painter| {
                let (w, h) = painter.size();
                let y = ((h - 1.0) * 0.5).round();
                painter.rect(
                    Rect::new(0.0, y, w, 1.0),
                    if lit {
                        p.ink_at(0.45)
                    } else {
                        hairline(p, false)
                    },
                );
            });
        });
    track(ui, drag, &response)?;
    ui.pointer().map(|(_, y)| y)
}

/// Starts a drag when the splitter is pressed, keeps it while the button is down, and ends it when
/// the button comes up. Returns whether the drag is live this frame.
fn track(ui: &mut Ui<'_>, drag: &mut Drag, response: &cpui::Response) -> Option<()> {
    let down = ui.input().down;
    if response.pressed() && down {
        drag.active = true;
    }
    if !down {
        drag.active = false;
    }
    drag.active.then_some(())
}
