//! The Media panel: what's imported, and the search over it. (`UI/LibraryView.swift`, drawn to
//! `design/redesign-mock.png`.)
//!
//! Measured off the design at 2×, so every number here is the mock's own: a 54-point header with
//! its tracked-out label and three 26-point buttons, a 28-point search field, and 51-point rows
//! carrying a 72 × 40 thumbnail.

use cpui::{Bitmap, Color, Font, Painter, Rect, Ui};

use crate::i18n::Lang;
use crate::theme::Palette;
use crate::ui::icons::{self, LineIcon};
use crate::ui::{label_font, mono_font};

/// The panel's own padding: the title, the field and the rows all start here.
pub const PAD: f32 = 12.0;
/// The title row above the search field.
pub const HEADER_HEIGHT: f32 = 54.0;
/// The search field.
pub const SEARCH_HEIGHT: f32 = 28.0;
/// Rows: 51 apart, 50 tall, so a one-point gap separates them.
pub const ROW_PITCH: f32 = 51.0;
pub const ROW_HEIGHT: f32 = 50.0;
pub const THUMB_W: f32 = 72.0;
pub const THUMB_H: f32 = 40.0;
/// The three header buttons, and the pitch between their centres.
pub const BUTTON_PITCH: f32 = 32.0;
/// `Theme.label()`'s tracking (`kerning 1.6`).
pub const KERN: f32 = 1.6;

/// The stand-in picture a row shows until real thumbnails are decoded. The mock's four rows each
/// get their own look, so the list reads like a media bin rather than four grey boxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbLook {
    /// A hazy ridge line at dusk: video.
    Mountains,
    /// A warm sky fading into brown: video, golden hour.
    Warm,
    /// A figure against a cold background: interview footage.
    Portrait,
    /// A waveform on near-black: audio.
    Wave,
}

pub struct MediaItem<'a> {
    pub name: &'a str,
    /// "0:42 · 3840×2160", dim, monospaced digits.
    pub detail: &'a str,
    pub selected: bool,
    pub look: ThumbLook,
    /// Real decoded poster thumbnail, if ready.
    pub thumb: Option<Bitmap>,
    /// Cached spoken transcript text for `"quote"` / speech search (`UI-051`).
    pub transcript: &'a str,
    /// Visual SceneTags (e.g. `"outdoor 户外 sky 天空 warm 暖色"`) for visual search (`EN-061`).
    pub tags: &'a str,
    /// Optional linked folder full path if this asset belongs to a `MediaFolder` (`A1`).
    pub folder: Option<&'a str>,
    /// True if the media file is missing on disk.
    pub offline: bool,
}

pub struct FolderHeader<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub count: usize,
    pub collapsed: bool,
}

pub struct Library<'a> {
    pub palette: Palette,
    pub lang: Lang,
    pub grid: bool,
    pub items: &'a [MediaItem<'a>],
    pub folders: &'a [FolderHeader<'a>],
    /// A file drag is over the panel: the drop frame and its hint.
    pub drop_hover: bool,
}

/// Payload carried by `cpui`'s built-in drag-and-drop when dragging a media asset, Title, or
/// Solid color generator from the Media Library onto the timeline (`UI-055`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMedia {
    Asset(usize),
    Text,
    Solid,
}

/// Actions triggered by interacting with the Media library panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryAction {
    Import,
    ImportFolder,
    ToggleFolder(String),
    RefreshFolder(String),
    RemoveFolder(String),
    AddText,
    AddSolid,
    ToggleView,
    Select(usize),
    ToggleSelect(usize),
    RangeSelect(usize),
    AddToTimeline(usize),
    MatchSequence(usize),
    RevealInExplorer(usize),
    ReloadAsset(usize),
    DeleteAsset(usize),
    RelinkAsset(usize),
    StartDrag(usize),
}

pub fn draw(
    ui: &mut Ui<'_>,
    width: f32,
    search: &mut String,
    library: Library<'_>,
) -> (Option<LibraryAction>, Option<(usize, f32)>) {
    let p = library.palette;
    let l = library.lang;
    let mut action = None;
    let mut hovered_scrub: Option<(usize, f32)> = None;
    let query = search.trim().to_lowercase();

    ui.column()
        .w(width)
        .h_fill()
        .p(10)
        .gap(8)
        .bg(p.panel_c())
        .children(|ui| {
            // Header row 1: MEDIA title + Grid/List toggle + Import (never squeezes title vertically).
            ui.row().w_fill().items_center().gap(4).children(|ui| {
                ui.text(l.t("媒体素材", "MEDIA"))
                    .text_size(11.0)
                    .font_semibold()
                    .text_color(p.text_dim_c());
                ui.spacer();
                if ui
                    .button(if library.grid { "☰" } else { "⊞" })
                    .ghost()
                    .small()
                    .tooltip(l.t("切换网格/列表视图", "Toggle Grid / List"))
                    .clicked()
                {
                    action = Some(LibraryAction::ToggleView);
                }
                if ui
                    .button(l.t("+ 导入", "+ Import"))
                    .outline()
                    .small()
                    .tooltip(l.t("导入媒体 (Ctrl+I)", "Import Media (Ctrl+I)"))
                    .clicked()
                {
                    action = Some(LibraryAction::Import);
                }
            });

            // Header row 2: Quick generators (draggable Title / Solid) + Linked Folder import.
            ui.row().w_fill().items_center().gap(4).children(|ui| {
                let aa_resp = ui
                    .button(l.t("Aa 标题", "Aa Title"))
                    .ghost()
                    .small()
                    .tooltip(l.t("点击或拖到时间轴添加标题", "Click or drag to timeline to add Title"))
                    .response();
                if ui.drag_source(&aa_resp, || DragMedia::Text) {
                    ui.drag_preview(|ui| {
                        ui.text(l.t("Aa 标题文字 · 5.0s", "Aa Title · 5.0s"))
                            .text_size(11.5)
                            .font_medium()
                            .text_color(p.text_c());
                    });
                }
                if aa_resp.clicked() {
                    action = Some(LibraryAction::AddText);
                }
                let solid_resp = ui
                    .button(l.t("■ 纯色", "■ Solid"))
                    .ghost()
                    .small()
                    .tooltip(l.t("点击或拖到时间轴添加纯色", "Click or drag to timeline to add Solid"))
                    .response();
                if ui.drag_source(&solid_resp, || DragMedia::Solid) {
                    ui.drag_preview(|ui| {
                        ui.text(l.t("■ 纯色片段 · 5.0s", "■ Solid Color · 5.0s"))
                            .text_size(11.5)
                            .font_medium()
                            .text_color(p.text_c());
                    });
                }
                if solid_resp.clicked() {
                    action = Some(LibraryAction::AddSolid);
                }
                ui.spacer();
                if ui
                    .button(l.t("📁 文件夹", "📁 Folder"))
                    .ghost()
                    .small()
                    .tooltip(l.t("导入媒体文件夹", "Import Media Folder"))
                    .clicked()
                {
                    action = Some(LibraryAction::ImportFolder);
                }
            });

            // Real interactive search box (supports filename, visual SceneTags & `"quoted"` speech).
            ui.text_input(search)
                .placeholder(l.t("搜索名称、场景或 \"台词\"…", "Search name, scene or \"speech\"…"))
                .small()
                .clearable()
                .w_fill();

            if !library.folders.is_empty() {
                ui.column().w_fill().gap(2).children(|ui| {
                    for folder in library.folders {
                        let arrow = if folder.collapsed { "▸" } else { "▾" };
                        ui.row().w_fill().gap(4).items_center().children(|ui| {
                            if ui
                                .button(format!("{arrow} 📁 {} ({})", folder.name, folder.count))
                                .ghost()
                                .small()
                                .w_fill()
                                .clicked()
                            {
                                action = Some(LibraryAction::ToggleFolder(folder.path.to_owned()));
                            }
                            if ui
                                .button("↻")
                                .ghost()
                                .small()
                                .tooltip(l.t("刷新文件夹", "Rescan Folder"))
                                .clicked()
                            {
                                action = Some(LibraryAction::RefreshFolder(folder.path.to_owned()));
                            }
                            if ui
                                .button("×")
                                .ghost()
                                .small()
                                .tooltip(l.t("移除文件夹链接", "Unlink Folder"))
                                .clicked()
                            {
                                action = Some(LibraryAction::RemoveFolder(folder.path.to_owned()));
                            }
                        });
                    }
                });
            }

            if library.drop_hover {
                ui.alert(l.t("松开以导入媒体文件", "Drop media files to import"))
                    .primary();
            }

            // Scrollable media list / grid.
            let mut matched = 0usize;
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column().w_fill().gap(6).children(|ui| {
                    let quote_only = query.starts_with('"') && query.len() > 1;
                    let needle = query.trim_matches('"');
                    let mut visible_indices: Vec<usize> = Vec::new();
                    for (idx, item) in library.items.iter().enumerate() {
                        if let Some(fpath) = item.folder
                            && library.folders.iter().any(|f| f.path == fpath && f.collapsed)
                            && needle.is_empty()
                        {
                            continue;
                        }
                        if !needle.is_empty() {
                            let speech_hit = !item.transcript.is_empty()
                                && item.transcript.to_lowercase().contains(needle);
                            let tag_hit = !quote_only
                                && !item.tags.is_empty()
                                && item.tags.to_lowercase().contains(needle);
                            let name_hit = !quote_only && item.name.to_lowercase().contains(needle);
                            if !name_hit && !speech_hit && !tag_hit {
                                continue;
                            }
                        }
                        visible_indices.push(idx);
                    }
                    matched = visible_indices.len();
                    let cols = if library.grid {
                        (((width - 20.0) / 106.0).floor() as usize).clamp(2, 4)
                    } else {
                        1
                    };
                    let tile_w = ((width - 20.0 - (cols.saturating_sub(1) as f32) * 6.0) / cols as f32).max(86.0);
                    for chunk in visible_indices.chunks(cols) {
                        let mut render_item = |ui: &mut Ui<'_>, idx: usize, action: &mut Option<LibraryAction>| {
                            let item = &library.items[idx];
                            let bg = if item.selected { p.raised_c() } else { p.bg_c() };
                            let swatch = match item.look {
                                ThumbLook::Mountains => Color::hex(0x4A5E70),
                                ThumbLook::Warm => Color::hex(0xA47652),
                                ThumbLook::Portrait => Color::hex(0x364758),
                                ThumbLook::Wave => Color::hex(0x2D524A),
                            };
                            let tag = if item.offline {
                                "⚠"
                            } else if item.look == ThumbLook::Wave {
                                "♪"
                            } else {
                                "▶"
                            };
                            let (_, resp) = if library.grid {
                                ui.column()
                                    .w(tile_w)
                                    .p(5)
                                    .gap(4)
                                    .bg(bg)
                                    .rounded_md()
                                    .children_with_response(|ui| {
                                        let thumb_w = (tile_w - 10.0).max(64.0);
                                        let thumb_h = (thumb_w * 9.0 / 16.0).clamp(44.0, 74.0);
                                        if let Some(bmp) = &item.thumb {
                                            ui.image(bmp).w(thumb_w).h(thumb_h);
                                        } else {
                                            ui.container(
                                                cpui::Style::row()
                                                    .w(thumb_w)
                                                    .h(thumb_h)
                                                    .bg(if item.offline { Color::hex(0x5A2A24) } else { swatch })
                                                    .items_center(),
                                            )
                                            .rounded_sm()
                                            .children(|ui| {
                                                ui.spacer();
                                                ui.text(tag)
                                                    .text_size(14.0)
                                                    .text_color(if item.offline { Color::hex(0xFFCC44) } else { Color::hex(0xEAEAE6) });
                                                ui.spacer();
                                            });
                                        }
                                        ui.row().w_fill().items_center().gap(2).children(|ui| {
                                            ui.column().w_fill().gap(1).children(|ui| {
                                                let display_name = if item.offline {
                                                    format!("⚠ {}", item.name)
                                                } else {
                                                    item.name.to_owned()
                                                };
                                                ui.text(display_name)
                                                    .text_size(10.5)
                                                    .font_medium()
                                                    .truncate()
                                                    .text_color(if item.offline { Color::hex(0xFFCC44) } else { p.text_c() });
                                                ui.text(item.detail)
                                                    .text_size(9.5)
                                                    .mono()
                                                    .truncate()
                                                    .text_color(p.text_dim_c());
                                            });
                                            if ui
                                                .button("+")
                                                .ghost()
                                                .small()
                                                .tooltip(l.t("添加到时间轴", "Add to Timeline"))
                                                .clicked()
                                            {
                                                *action = Some(LibraryAction::AddToTimeline(idx));
                                            }
                                        });
                                    })
                            } else {
                                ui.row()
                                    .w_fill()
                                    .p(6)
                                    .gap(8)
                                    .bg(bg)
                                    .rounded_md()
                                    .items_center()
                                    .children_with_response(|ui| {
                                        if let Some(bmp) = &item.thumb {
                                            ui.image(bmp).w(48.0).h(28.0);
                                        } else {
                                            ui.container(
                                                cpui::Style::row()
                                                    .w(48.0)
                                                    .h(28.0)
                                                    .bg(if item.offline { Color::hex(0x5A2A24) } else { swatch })
                                                    .items_center(),
                                            )
                                            .rounded_sm()
                                            .children(|ui| {
                                                ui.spacer();
                                                ui.text(tag)
                                                    .text_size(11.0)
                                                    .text_color(if item.offline { Color::hex(0xFFCC44) } else { Color::hex(0xEAEAE6) });
                                                ui.spacer();
                                            });
                                        }

                                        ui.column().w_fill().gap(1).children(|ui| {
                                            let display_name = if item.offline {
                                                format!("⚠ {}", item.name)
                                            } else {
                                                item.name.to_owned()
                                            };
                                            ui.text(display_name)
                                                .text_size(12.0)
                                                .font_medium()
                                                .truncate()
                                                .text_color(if item.offline { Color::hex(0xFFCC44) } else { p.text_c() });
                                            ui.text(item.detail)
                                                .text_size(10.5)
                                                .mono()
                                                .truncate()
                                                .text_color(p.text_dim_c());
                                        });

                                        if ui
                                            .button("+")
                                            .ghost()
                                            .small()
                                            .tooltip(l.t("添加到时间轴", "Add to Timeline"))
                                            .clicked()
                                        {
                                            *action = Some(LibraryAction::AddToTimeline(idx));
                                        }
                                    })
                            };

                            ui.context_menu(&resp).children(|ui| {
                                if ui
                                    .menu_item(l.t("添加到时间轴", "Add to Timeline"))
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::AddToTimeline(idx));
                                }
                                if ui
                                    .menu_item(l.t("序列匹配此素材参数", "Match Sequence to Clip"))
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::MatchSequence(idx));
                                }
                                if ui
                                    .menu_item(l.t("在资源管理器中显示", "Show in Explorer"))
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::RevealInExplorer(idx));
                                }
                                if ui
                                    .menu_item(l.t("重新加载元数据", "Reload from Disk"))
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::ReloadAsset(idx));
                                }
                                if ui
                                    .menu_item(l.t("重新链接媒体…", "Relink Media…"))
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::RelinkAsset(idx));
                                }
                                ui.menu_separator();
                                if ui
                                    .menu_item(l.t("删除素材", "Delete Asset"))
                                    .danger()
                                    .clicked()
                                {
                                    *action = Some(LibraryAction::DeleteAsset(idx));
                                }
                            });

                            let dragging = ui.drag_source(&resp, || DragMedia::Asset(idx));
                            if dragging {
                                let drag_name = item.name;
                                let drag_detail = item.detail;
                                let drag_thumb = &item.thumb;
                                let multi_count = library.items.iter().filter(|it| it.selected).count();
                                let badge = if item.selected && multi_count > 1 {
                                    Some(if l.is_zh() {
                                        format!("+{multi_count} 项")
                                    } else {
                                        format!("{multi_count} items")
                                    })
                                } else {
                                    None
                                };
                                ui.drag_preview(|ui| {
                                    ui.row().gap(8).items_center().children(|ui| {
                                        if let Some(bmp) = drag_thumb {
                                            ui.image(bmp).w(44.0).h(26.0);
                                        } else {
                                            ui.container(
                                                cpui::Style::row()
                                                    .w(44.0)
                                                    .h(26.0)
                                                    .bg(swatch)
                                                    .items_center(),
                                            )
                                            .rounded_sm()
                                            .children(|ui| {
                                                ui.spacer();
                                                ui.text(tag)
                                                    .text_size(11.0)
                                                    .text_color(Color::hex(0xEAEAE6));
                                                ui.spacer();
                                            });
                                        }
                                        ui.column().gap(1).children(|ui| {
                                            ui.text(drag_name)
                                                .text_size(11.5)
                                                .font_medium()
                                                .text_color(p.text_c());
                                            ui.text(badge.as_deref().unwrap_or(drag_detail))
                                                .text_size(10.0)
                                                .mono()
                                                .text_color(p.text_dim_c());
                                        });
                                    });
                                });
                            }

                            if resp.hovered() && !item.offline && item.look != ThumbLook::Wave {
                                if let Some((px, _)) = ui.pointer() {
                                    let r = resp.rect();
                                    let frac = ((px - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
                                    hovered_scrub = Some((idx, frac));
                                }
                            }

                            if action.is_none() {
                                if dragging {
                                    *action = Some(LibraryAction::StartDrag(idx));
                                } else if resp.double_clicked() {
                                    *action = Some(LibraryAction::AddToTimeline(idx));
                                } else if resp.clicked() && ui.input().shift {
                                    *action = Some(LibraryAction::RangeSelect(idx));
                                } else if resp.clicked() && ui.input().command {
                                    *action = Some(LibraryAction::ToggleSelect(idx));
                                } else if resp.clicked() {
                                    *action = Some(LibraryAction::Select(idx));
                                }
                            }
                        };

                        if library.grid {
                            ui.row().w_fill().gap(6).children(|ui| {
                                for &idx in chunk {
                                    render_item(ui, idx, &mut action);
                                }
                            });
                        } else if let Some(&idx) = chunk.first() {
                            render_item(ui, idx, &mut action);
                        }
                    }
                    if matched == 0 {
                        let msg = if library.items.is_empty() {
                            l.t(
                                "暂无素材 — 拖入文件或点击 + 导入",
                                "No media yet — drop files or click + Import",
                            )
                        } else {
                            l.t("没有匹配的素材", "No matching media")
                        };
                        ui.text(msg)
                            .text_size(11.5)
                            .text_color(p.text_faint_c());
                    }
                });
            });
        });

    (action, hovered_scrub)
}

/// "MEDIA" in tracked-out 10-point semibold, with Aa, the layout switch and Import opposite it:
/// three 26-point boxes on a 32-point pitch, the last one a padding in from the edge.
fn draw_header(painter: &mut Painter<'_>, w: f32, p: Palette) {
    spaced(painter, label_font(), 10.0, PAD, 31.0, "MEDIA", KERN, p.text_dim_c());

    let cy = 27.0;
    let mut cx = w - PAD - 13.0;

    // Import: the tray-and-arrow outline.
    icons::draw(
        painter,
        LineIcon::Import,
        Rect::new(cx - 6.5, cy - 6.5, 13.0, 13.0),
        p.text_dim_c(),
    );

    // The list/grid switch: a frame with its left column marked.
    cx -= BUTTON_PITCH;
    let toggle = Rect::new(cx - 8.5, cy - 6.5, 17.0, 13.0);
    round_outline(painter, toggle, 3.5, 1.3, p.text_dim_c());
    painter.rect(
        Rect::new(toggle.x + 1.7, toggle.y + 1.7, 4.4, toggle.h - 3.4),
        p.text_dim_c(),
    );

    // Aa: the text-size button, set in the app's own 13-point UI face.
    cx -= BUTTON_PITCH;
    let aa = Font::ui(13.0);
    let aw = painter.measure(aa, "Aa");
    put(painter, aa, 13.0, cx - aw * 0.5, cy + 4.5, "Aa", p.text_dim_c());
}

/// The search field: a 28-point well with the magnifier and the placeholder. Returns the y the
/// list starts at.
fn draw_search(painter: &mut Painter<'_>, w: f32, p: Palette, search: &str) -> f32 {
    let field = Rect::new(PAD, HEADER_HEIGHT, w - PAD * 2.0, SEARCH_HEIGHT);
    painter.rounded(field, 8.0, Color::hex(0x161616));
    round_outline(painter, field, 8.0, 1.0, Color::hex(0x222222));

    let cy = field.y + field.h * 0.5;
    icons::draw(
        painter,
        LineIcon::Magnifier,
        Rect::new(field.x + 11.0, cy - 5.5, 11.0, 11.0),
        p.text_faint_c(),
    );

    let font = Font::ui(12.0);
    let x = field.x + 32.0;
    if search.is_empty() {
        put(painter, font, 12.0, x, cy + 4.5, "Search", p.text_faint_c());
    } else {
        put(painter, font, 12.0, x, cy + 4.5, search, p.text_c());
    }

    // A clear button once there is something to clear.
    if !search.is_empty() {
        let cx = field.x + field.w - 13.0;
        disc(painter, (cx, cy), 6.5, p.ink_at(0.14));
        icons::draw(
            painter,
            LineIcon::Close,
            Rect::new(cx - 3.5, cy - 3.5, 7.0, 7.0),
            p.text_dim_c(),
        );
    }

    field.y + field.h + 14.0
}

/// The media rows: thumbnail, name, and the monospaced line under it.
fn draw_rows(
    painter: &mut Painter<'_>,
    w: f32,
    h: f32,
    p: Palette,
    items: &[MediaItem<'_>],
    hovered: Option<usize>,
) {
    let mut y = HEADER_HEIGHT + SEARCH_HEIGHT + 14.0;
    for (i, item) in items.iter().enumerate() {
        if y + ROW_HEIGHT > h {
            break;
        }
        let row = Rect::new(PAD, y, w - PAD * 2.0, ROW_HEIGHT);
        if item.selected {
            painter.rounded(row, 8.0, p.ink_at(0.03));
            round_outline(painter, row, 8.0, 1.5, p.text_c());
        } else if hovered == Some(i) {
            painter.rounded(row, 8.0, p.hover_c());
        }

        let thumb = Rect::new(row.x + 5.0, row.y + 5.0, THUMB_W, THUMB_H);
        thumb_picture(painter, thumb, item.look);

        let tx = thumb.x + THUMB_W + 11.0;
        put(
            painter,
            Font::ui(12.5).weight(cpui::FontWeight::MEDIUM),
            12.5,
            tx,
            row.y + 21.5,
            item.name,
            p.text_c(),
        );
        put(
            painter,
            mono_font(10.0),
            10.0,
            tx,
            row.y + 37.5,
            item.detail,
            p.text_faint_c(),
        );
        y += ROW_PITCH;
    }
}

/// Nothing imported: the hint the panel shows.
fn draw_empty(painter: &mut Painter<'_>, w: f32, p: Palette, list_top: f32) {
    let font = Font::ui(11.5);
    let line = "Drop media here";
    let tw = painter.measure(font, line);
    put(
        painter,
        font,
        11.5,
        (w - tw) * 0.5,
        list_top + 30.0,
        line,
        p.hint_c(),
    );
    let sub = Font::ui(10.5);
    let note = "MP4, MOV, MKV, WAV, MP3, JPG, PNG";
    let nw = painter.measure(sub, note);
    put(
        painter,
        sub,
        10.5,
        (w - nw) * 0.5,
        list_top + 46.0,
        note,
        p.text_faint_c(),
    );
}

/// A file is over the panel: an accent edge around the content and the "Add to Media" call, as
/// `LibraryView.swift:216` draws it (less its gradient, which the canvas has no primitive for).
fn draw_drop(painter: &mut Painter<'_>, w: f32, h: f32, p: Palette) {
    let band_h = 150.0_f32.min(h * 0.45);
    let band_y = h - band_h;
    // A plain wash stands in for the mock's black-to-clear gradient.
    let steps = (band_h / 4.0).round().max(1.0) as i32;
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        painter.rect(
            Rect::new(0.0, band_y + band_h * t, w, band_h / steps as f32 + 0.5),
            Color::hex(0x000000).alpha(0.30 + 0.45 * t),
        );
    }
    round_outline(
        painter,
        Rect::new(1.5, 1.5, w - 3.0, h - 3.0),
        9.0,
        2.0,
        p.accent_c().alpha(0.9),
    );

    let font = Font::ui(12.0).weight(cpui::FontWeight::SEMIBOLD);
    let label = "Add to Media";
    let tw = painter.measure(font, label);
    let baseline = h - 22.0;
    put(
        painter,
        font,
        12.0,
        (w - tw) * 0.5,
        baseline,
        label,
        Color::hex(0xF2F2F0),
    );
    let ax = w * 0.5;
    let ay = baseline - 30.0;
    painter.line((ax, ay), (ax, ay + 10.0), 1.4, Color::hex(0xF2F2F0));
    painter.line((ax - 4.0, ay + 5.5), (ax, ay + 10.0), 1.4, Color::hex(0xF2F2F0));
    painter.line((ax + 4.0, ay + 5.5), (ax, ay + 10.0), 1.4, Color::hex(0xF2F2F0));
    painter.line(
        (ax - 7.0, ay + 12.5),
        (ax + 7.0, ay + 12.5),
        1.4,
        Color::hex(0xF2F2F0),
    );
}

// MARK: - Thumbnails

/// The picture in a media row: a stand-in for the decoded frame.
fn thumb_picture(painter: &mut Painter<'_>, rect: Rect, look: ThumbLook) {
    match look {
        ThumbLook::Mountains => {
            vgrad_rounded(painter, rect, 4.0, Color::hex(0x93A6B6), Color::hex(0xBFCAD1));
            // The sun, low behind the ridge.
            let (sx, sy) = (rect.x + rect.w * 0.62, rect.y + rect.h * 0.30);
            for i in 0..4 {
                let t = i as f32 / 3.0;
                disc(
                    painter,
                    (sx, sy),
                    1.8 + t * 3.4,
                    Color::hex(0xF7F3EC).alpha(0.30 * (1.0 - t) + 0.08),
                );
            }
            // A far ridge, filled down to the ground, then a nearer one.
            fill_under(
                painter,
                rect,
                &[
                    (0.00, 0.72),
                    (0.16, 0.48),
                    (0.32, 0.64),
                    (0.52, 0.36),
                    (0.70, 0.56),
                    (0.86, 0.44),
                    (1.00, 0.58),
                ],
                Color::hex(0x515D65),
                0.80,
            );
            fill_under(
                painter,
                rect,
                &[
                    (0.00, 0.88),
                    (0.20, 0.66),
                    (0.44, 0.82),
                    (0.62, 0.68),
                    (0.82, 0.84),
                    (1.00, 0.72),
                ],
                Color::hex(0x434F56),
                1.0,
            );
            // A strip of ground at the bottom.
            painter.rect(
                Rect::new(rect.x, rect.y + rect.h * 0.78, rect.w, rect.h * 0.22),
                Color::hex(0x39432E),
            );
        }
        ThumbLook::Warm => {
            vgrad_rounded(painter, rect, 4.0, Color::hex(0xEFE1CE), Color::hex(0x2F2118));
            // The band of light just above the horizon.
            painter.rect(
                Rect::new(rect.x, rect.y + rect.h * 0.46, rect.w, rect.h * 0.10),
                Color::hex(0xE8C39C).alpha(0.55),
            );
        }
        ThumbLook::Portrait => {
            vgrad_rounded(painter, rect, 4.0, Color::hex(0x232830), Color::hex(0x14161A));
            // A soft key light behind the subject.
            let (sx, sy) = (rect.x + rect.w * 0.54, rect.y + rect.h * 0.40);
            for i in 0..5 {
                let t = i as f32 / 4.0;
                disc(
                    painter,
                    (sx, sy),
                    2.0 + t * 7.0,
                    Color::hex(0x8C7058).alpha(0.18 * (1.0 - t) + 0.05),
                );
            }
            // Shoulders, then the head.
            painter.rounded(
                Rect::new(
                    rect.x + rect.w * 0.30,
                    rect.y + rect.h * 0.74,
                    rect.w * 0.40,
                    rect.h * 0.32,
                ),
                4.0,
                Color::hex(0x22262D),
            );
            disc(
                painter,
                (rect.x + rect.w * 0.50, rect.y + rect.h * 0.62),
                3.4,
                Color::hex(0x2A2F36),
            );
        }
        ThumbLook::Wave => {
            painter.rounded(rect, 4.0, Color::hex(0x151515));
            let mid = rect.y + rect.h * 0.5;
            let n = 17;
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32;
                let x = rect.x + 7.0 + t * (rect.w - 14.0);
                // A deterministic envelope, so a row always draws the same wave.
                let jitter = (((i * 37) % 11) as f32 / 10.0) * 0.45 + 0.30;
                let shape = (1.0 - (t - 0.5).abs() * 1.05).max(0.18);
                let half = 1.5 + jitter * 8.0 * shape;
                painter.line((x, mid - half), (x, mid + half), 1.6, Color::hex(0x7E7E7A));
            }
        }
    }
}

// MARK: - Shared pen work

/// The canvas sets a text's *line box top*, but every measurement in the design is to a baseline.
/// Measured on this renderer: the baseline lands `size` below the line box's top (half a point
/// less under 14 points, where the rounder line height shows).
pub fn baseline_drop(size: f32) -> f32 {
    if size < 14.0 { size - 0.5 } else { size }
}

/// Draws `text` with its baseline at `baseline`.
pub fn put(
    painter: &mut Painter<'_>,
    font: Font,
    size: f32,
    x: f32,
    baseline: f32,
    text: impl std::fmt::Display,
    color: Color,
) {
    painter.text(font, (x, baseline - baseline_drop(size)), text, color);
}

/// One line of text with `kern` points between the letters (`Theme.label()`'s `kerning 1.6`),
/// returning where it ends. The canvas has no tracking, so each letter is placed by hand.
pub fn spaced(
    painter: &mut Painter<'_>,
    font: Font,
    size: f32,
    x: f32,
    baseline: f32,
    text: &str,
    kern: f32,
    color: Color,
) -> f32 {
    let mut cx = x;
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        let s: &str = ch.encode_utf8(&mut buf);
        put(painter, font, size, cx, baseline, s, color);
        cx += painter.measure(font, s) + kern;
    }
    cx - kern
}

/// The width `spaced` would take, for centring.
pub fn spaced_width(painter: &Painter<'_>, font: Font, text: &str, kern: f32) -> f32 {
    let mut total = 0.0;
    let mut n = 0;
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        let s: &str = ch.encode_utf8(&mut buf);
        total += painter.measure(font, s);
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    total + kern * (n - 1) as f32
}

/// A filled circle. `Painter::circle` only strokes, and a square with a half-side radius *is* a
/// circle, so that is what a disc is drawn as.
pub fn disc(painter: &mut Painter<'_>, centre: (f32, f32), radius: f32, color: Color) {
    painter.rounded(
        Rect::new(
            centre.0 - radius,
            centre.1 - radius,
            radius * 2.0,
            radius * 2.0,
        ),
        radius,
        color,
    );
}

/// A rounded outline, drawn as four straight edges and four quarter arcs of short segments.
pub fn round_outline(painter: &mut Painter<'_>, rect: Rect, radius: f32, width: f32, color: Color) {
    if width <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let r = radius.min(rect.w * 0.5).min(rect.h * 0.5);
    let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
    painter.rect(Rect::new(x + r, y, (w - r * 2.0).max(0.0), width), color);
    painter.rect(
        Rect::new(x + r, y + h - width, (w - r * 2.0).max(0.0), width),
        color,
    );
    painter.rect(Rect::new(x, y + r, width, (h - r * 2.0).max(0.0)), color);
    painter.rect(
        Rect::new(x + w - width, y + r, width, (h - r * 2.0).max(0.0)),
        color,
    );

    // Corners: four segments per quarter, which reads as a curve at these radii.
    use std::f32::consts::PI;
    let step = PI * 0.5 / 4.0;
    let mut arc = |cx: f32, cy: f32, from: f32| {
        let mut prev = (cx + r * from.cos(), cy + r * from.sin());
        for i in 1..=4 {
            let a = from + step * i as f32;
            let next = (cx + r * a.cos(), cy + r * a.sin());
            painter.line(prev, next, width, color);
            prev = next;
        }
    };
    arc(x + r, y + r, PI);
    arc(x + w - r, y + r, PI * 1.5);
    arc(x + w - r, y + h - r, 0.0);
    arc(x + r, y + h - r, PI * 0.5);
}

/// A vertical gradient inside a rounded rect: one scan line at a time, each inset so the corners
/// stay round. The canvas' closest thing to the mock's gradients.
pub fn vgrad_rounded(painter: &mut Painter<'_>, rect: Rect, radius: f32, top: Color, bottom: Color) {
    let h = rect.h.max(1.0);
    let r = radius.min(rect.w * 0.5).min(h * 0.5);
    let mut y = 0.0;
    while y < h {
        let dy = if y < r {
            r - y
        } else if y > h - r {
            y - (h - r)
        } else {
            0.0
        };
        let inset = if dy > 0.0 {
            r - (r * r - dy * dy).max(0.0).sqrt()
        } else {
            0.0
        };
        let t = ((y + 0.5) / h).min(1.0);
        painter.rect(
            Rect::new(
                rect.x + inset,
                rect.y + y,
                (rect.w - inset * 2.0).max(1.0),
                1.0,
            ),
            top.mix(bottom, t),
        );
        y += 1.0;
    }
}

/// Fills the area *under* a polyline given in normalised points: a solid silhouette rather than a
/// floating line. There is no fill primitive, so each column gets a rectangle from the line down.
pub fn fill_under(painter: &mut Painter<'_>, rect: Rect, pts: &[(f32, f32)], color: Color, bottom: f32) {
    if pts.len() < 2 {
        return;
    }
    let x0 = rect.x;
    let x1 = rect.x + rect.w;
    let floor = rect.y + rect.h * bottom;
    let mut x = x0;
    while x < x1 {
        let t = ((x - x0) / rect.w).clamp(0.0, 1.0);
        // Where this column crosses the polyline.
        let mut y = pts[pts.len() - 1].1;
        for pair in pts.windows(2) {
            let (ax, ay) = pair[0];
            let (bx, by) = pair[1];
            if (ax <= t && t <= bx) || (bx <= t && t <= ax) {
                let span = bx - ax;
                let u = if span.abs() < 1e-6 { 0.0 } else { (t - ax) / span };
                y = ay + (by - ay) * u;
                break;
            }
        }
        let top = rect.y + rect.h * y;
        if floor > top {
            painter.rect(Rect::new(x, top, 1.0, floor - top), color);
        }
        x += 1.0;
    }
}
