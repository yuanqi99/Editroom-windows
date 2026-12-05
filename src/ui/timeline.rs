//! The timeline: its toolbar, the ruler, the track headers and the lanes.
//! (`UI/TimelinePanel.swift`, `UI/TimelineCanvas.swift`, `UI/TimelineLayout.swift`.)

use cpui::{Font, Rect, Sizing, Ui};

use crate::theme::{ClipKind, Palette, hairline};
use crate::ui::icons::{self, LineIcon};
use crate::ui::{label_font, mono_font};

// `TimelineLayout` (`UI/TimelineLayout.swift:5`-`9`).
pub const RULER: f32 = 26.0;
pub const ZONE: f32 = 26.0;
pub const GAP: f32 = 1.0;
pub const DIVIDER: f32 = 9.0;
pub const HEADER_WIDTH: f32 = 176.0;
pub const FIXED_HEIGHT: f32 = ZONE * 2.0 + DIVIDER;
pub const CAPTION_ROW: f32 = 30.0;
/// The toolbar above the ruler, with the tools on the left and Split/Delete on the right.
pub const TOOLBAR: f32 = 37.0;
/// The scrollbar along the bottom.
pub const SCROLLBAR: f32 = 12.0;

/// The track header's eye, lock and mute/solo glyphs sit in a strip this wide.
pub const BADGE_W: f32 = 13.0;

pub struct TrackHeader<'a> {
    pub name: &'a str,
    pub kind: ClipKind,
    pub muted: bool,
    pub solo: bool,
    pub locked: bool,
    pub hidden: bool,
    /// The level shown in the audio track's meter, 0…1.
    pub level: f32,
    pub volume_db: f32,
}

pub struct Timeline<'a> {
    pub palette: Palette,
    pub tracks: &'a [TrackHeader<'a>],
    /// Seconds visible across the lane area.
    pub seconds_visible: f32,
    /// The playhead, in seconds.
    pub playhead: f32,
    pub snapping: bool,
    pub sticky: bool,
    pub skimming: bool,
    pub tool_cut: bool,
}

pub fn draw(ui: &mut Ui<'_>, height: f32, timeline: Timeline<'_>) {
    let p = timeline.palette;
    ui.canvas(Sizing::FILL, height).paint(move |mut painter| {
        let (w, h) = painter.size();
        painter.rect(Rect::new(0.0, 0.0, w, h), p.bg_c());

        // The toolbar: the tools on the left, the edit commands on the right.
        let tb_y = 0.0;
        painter.rect(Rect::new(0.0, tb_y, w, TOOLBAR), p.bg_c());
        let ty = tb_y + TOOLBAR * 0.5;
        let mut x = 10.0;

        // An icon button: an arrow or the scissors, 26 × 26, lit when it's the current tool.
        let tool_button = |painter: &mut cpui::Painter<'_>, x: f32, lit: bool, icon: LineIcon| {
            let rect = Rect::new(x, ty - 13.0, 26.0, 26.0);
            if lit {
                painter.rounded(rect, 6.0, p.raised_c());
            }
            icons::draw(
                painter,
                icon,
                Rect::new(x + 6.5, ty - 6.5, 13.0, 13.0),
                if lit { p.text_c() } else { p.text_dim_c() },
            );
            x + 30.0
        };
        x = tool_button(&mut painter, x, !timeline.tool_cut, LineIcon::CursorArrow);
        x = tool_button(&mut painter, x, timeline.tool_cut, LineIcon::Scissors);
        x += 6.0;

        // The toggles: a dot then its name, the dot in accent while on.
        let toggle = |painter: &mut cpui::Painter<'_>, x: f32, on: bool, name: &str| {
            painter.circle((x + 3.0, ty), 3.0, 0.0, if on { p.accent_c() } else { p.text_faint_c() });
            let font = Font::ui(11.5);
            painter.text(font, (x + 12.0, ty + 4.0), name, p.text_dim_c());
            x + 12.0 + painter.measure(font, name) + 16.0
        };
        x = toggle(&mut painter, x, timeline.snapping, "Snap");
        x = toggle(&mut painter, x, timeline.sticky, "Sticky");
        let _ = toggle(&mut painter, x, timeline.skimming, "Skim");

        // Split, Delete and close gaps, right-aligned.
        let right_font = Font::ui(11.5);
        let mut rx = w - 14.0;
        icons::draw(
            &mut painter,
            LineIcon::ArrowLeftRight,
            Rect::new(rx - 13.0, ty - 6.5, 13.0, 13.0),
            p.text_dim_c(),
        );
        rx -= 33.0;
        let dw = painter.measure(right_font, "Delete");
        painter.text(right_font, (rx - dw, ty + 4.0), "Delete", p.text_dim_c());
        rx -= dw + 20.0;
        let sw = painter.measure(right_font, "Split");
        painter.text(right_font, (rx - sw, ty + 4.0), "Split", p.text_dim_c());

        // The ruler.
        let ruler_y = TOOLBAR;
        painter.rect(Rect::new(0.0, ruler_y, w, RULER), p.bg_c());
        painter.rect(Rect::new(0.0, ruler_y + RULER - 1.0, w, 1.0), hairline(p, false));

        // The header column, which the ruler runs over.
        painter.rect(
            Rect::new(0.0, ruler_y, HEADER_WIDTH, h - ruler_y),
            p.bg_c(),
        );

        // The ticks: a label every 5 seconds, with shorter ticks between.
        let lane_x = HEADER_WIDTH;
        let lane_w = (w - HEADER_WIDTH).max(1.0);
        let px_per_second = lane_w / timeline.seconds_visible.max(0.001);
        let font = mono_font(9.5);
        let mut second = 0.0_f32;
        while second <= timeline.seconds_visible {
            let tx = lane_x + second * px_per_second;
            if tx > w {
                break;
            }
            let major = (second as i32) % 5 == 0;
            painter.rect(
                Rect::new(tx, ruler_y + if major { 8.0 } else { 14.0 }, 1.0, if major { 7.0 } else { 4.0 }),
                p.ink_at(if major { 0.25 } else { 0.12 }),
            );
            if major {
                let label = format!(
                    "{}:{:02}",
                    (second as i32) / 60,
                    (second as i32) % 60
                );
                painter.text(font, (tx + 3.0, ruler_y + 18.0), label, p.text_faint_c());
            }
            second += 1.0;
        }

        // "+ Video": the add-track row above the tracks.
        let mut y = ruler_y + RULER;
        let add_font = Font::ui(11.0);
        painter.text(add_font, (12.0, y + ZONE * 0.5 + 4.0), "+ Video", p.text_dim_c());
        y += ZONE;

        // The tracks: video above, a divider, audio below.
        let mut index = 0;
        for track in timeline.tracks {
            if index == 2 {
                // The divider between the video and audio zones.
                painter.rect(Rect::new(0.0, y, w, DIVIDER), p.bg_c());
                painter.rect(Rect::new(0.0, y + DIVIDER - 1.0, w, 1.0), hairline(p, false));
                y += DIVIDER;
            }
            index += 1;
            let row_h = if index <= 2 { ZONE } else { ZONE };
            // The lane.
            painter.rect(Rect::new(lane_x, y + GAP, lane_w, row_h - GAP * 2.0), p.lane_c());
            painter.rect(Rect::new(0.0, y + row_h - 1.0, w, 1.0), hairline(p, false));

            // The header: the name, then its badges.
            let name_font = Font::ui(10.0).weight(cpui::FontWeight::SEMIBOLD);
            painter.text(name_font, (12.0, y + ZONE * 0.5 + 3.5), track.name, p.text_dim_c());
            let mut bx = 34.0;
            let badge_font = Font::ui(9.5);
            if matches!(track.kind, ClipKind::Audio) {
                painter.text(
                    badge_font,
                    (bx, y + ZONE * 0.5 + 3.5),
                    "M",
                    if track.muted { p.accent_c() } else { p.text_faint_c() },
                );
                bx += 14.0;
                painter.rounded(
                    Rect::new(bx - 2.0, y + ZONE * 0.5 - 6.0, 12.0, 12.0),
                    3.0,
                    if track.solo { p.text_c() } else { p.control_c() },
                );
                painter.text(
                    badge_font,
                    (bx + 1.0, y + ZONE * 0.5 + 3.5),
                    "S",
                    if track.solo { p.on_text_c() } else { p.text_dim_c() },
                );
                bx += 18.0;
            }
            // The eye and the padlock.
            icons::draw(
                &mut painter,
                if track.hidden {
                    LineIcon::EyeSlash
                } else {
                    LineIcon::Eye
                },
                Rect::new(bx, y + ZONE * 0.5 - 5.5, 11.0, 11.0),
                p.text_faint_c(),
            );
            bx += 14.0;
            icons::draw(
                &mut painter,
                if track.locked {
                    LineIcon::Lock
                } else {
                    LineIcon::Unlock
                },
                Rect::new(bx, y + ZONE * 0.5 - 5.5, 11.0, 11.0),
                p.text_faint_c(),
            );

            // Audio tracks also carry their gain and a meter.
            if matches!(track.kind, ClipKind::Audio) {
                let gain_font = mono_font(9.5);
                let text = format!("{:.1}", track.volume_db);
                let tw = painter.measure(gain_font, &text);
                painter.text(gain_font, (HEADER_WIDTH - 34.0 - tw, y + ZONE * 0.5 + 3.5), text, p.text_faint_c());
                // The meter: lit segments bottom-up, in accent where it's loud.
                let segments = 14;
                let meter_h = ZONE - 8.0;
                let seg_h = meter_h / segments as f32;
                for i in 0..segments {
                    let lit = (i as f32 / segments as f32) < track.level;
                    let color = if lit {
                        if i as f32 / segments as f32 > 0.82 {
                            p.accent_c()
                        } else {
                            p.meter_low_c()
                        }
                    } else {
                        p.well_c()
                    };
                    painter.rect(
                        Rect::new(
                            HEADER_WIDTH - 10.0,
                            y + ZONE * 0.5 + meter_h * 0.5 - (i as f32 + 1.0) * seg_h,
                            3.0,
                            seg_h - 1.0,
                        ),
                        color,
                    );
                }
            }
            y += row_h;
        }

        // The playhead, over everything below the ruler.
        let playhead_x = lane_x + timeline.playhead * px_per_second;
        if playhead_x >= lane_x && playhead_x <= w {
            painter.rect(
                Rect::new(playhead_x, ruler_y, 1.5, h - ruler_y - SCROLLBAR),
                p.accent_c(),
            );
            // Its head.
            painter.rounded(
                Rect::new(playhead_x - 5.0, ruler_y + 2.0, 11.5, 7.0),
                2.0,
                p.accent_c(),
            );
        }

        // The empty timeline's hint, centred in the lanes.
        if timeline.tracks.is_empty() {
            let hint_font = Font::ui(12.0);
            let hint = "Drag clips here to start your edit";
            let tw = painter.measure(hint_font, hint);
            painter.text(
                hint_font,
                (lane_x + (lane_w - tw) * 0.5, ruler_y + 60.0),
                hint,
                p.hint_c(),
            );
        }

        // The horizontal scrollbar.
        painter.rect(
            Rect::new(0.0, h - SCROLLBAR, w, SCROLLBAR),
            p.bg_c(),
        );
        let thumb_w = (lane_w * 0.35).max(80.0);
        painter.rounded(
            Rect::new(lane_x + 24.0, h - SCROLLBAR + 4.0, thumb_w, 4.0),
            2.0,
            p.ink_at(0.12),
        );

        let _ = label_font();
    });
}
