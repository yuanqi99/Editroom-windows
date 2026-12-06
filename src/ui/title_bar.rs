//! The title bar: multi-project tab strip (`TabStrip.swift`), quick file/undo actions,
//! bilingual `中/EN` switch, Magic AI, Export progress & button, Settings, and Windows caption controls.

use cpui::Ui;

use crate::i18n::Lang;
use crate::theme::Palette;

/// The bar's height.
pub const HEIGHT: f32 = 44.0;

pub struct TabInfo<'a> {
    pub title: &'a str,
    pub dirty: bool,
    pub active: bool,
}

pub struct TitleBar<'a> {
    pub palette: Palette,
    pub lang: Lang,
    pub tabs: &'a [TabInfo<'a>],
    pub progress: Option<(f32, &'a str)>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub focused: bool,
}

/// Actions triggered by clicking controls in the title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleBarAction {
    Open,
    Save,
    Undo,
    Redo,
    SelectTab(usize),
    CloseTab(usize),
    CloseOtherTabs(usize),
    NewTab,
    ToggleLang,
    Magic,
    Settings,
    Export,
    CancelExport,
    Minimize,
    Maximize,
    Close,
}

pub fn draw(ui: &mut Ui<'_>, bar: TitleBar<'_>) -> Option<TitleBarAction> {
    let p = bar.palette;
    let l = bar.lang;
    let mut action = None;

    ui.column().w_fill().gap(0).children(|ui| {
        ui.row()
            .w_fill()
            .h(HEIGHT - 1.0)
            .px(10)
            .gap(4)
            .bg(p.panel_c())
            .items_center()
            .drag_window()
            .children(|ui| {
                // Left: quick file & undo actions.
                if ui.button(l.t("打开", "Open")).ghost().small().clicked() {
                    action = Some(TitleBarAction::Open);
                }
                if ui.button(l.t("保存", "Save")).ghost().small().clicked() {
                    action = Some(TitleBarAction::Save);
                }
                if ui
                    .button(l.t("撤销", "Undo"))
                    .ghost()
                    .small()
                    .disabled(!bar.can_undo)
                    .clicked()
                {
                    action = Some(TitleBarAction::Undo);
                }
                if ui
                    .button(l.t("重做", "Redo"))
                    .ghost()
                    .small()
                    .disabled(!bar.can_redo)
                    .clicked()
                {
                    action = Some(TitleBarAction::Redo);
                }

                ui.spacer();

                // Center: multi-project tab strip (`TabStrip.swift`) with width cap, overflow dropdown,
                // and right-click context menu (Close / Close Other Tabs).
                ui.row().gap(4).items_center().children(|ui| {
                    const MAX_VISIBLE_TABS: usize = 4;
                    let total_tabs = bar.tabs.len();
                    let active_idx = bar.tabs.iter().position(|t| t.active).unwrap_or(0);
                    let visible_indices: Vec<usize> = if total_tabs <= MAX_VISIBLE_TABS {
                        (0..total_tabs).collect()
                    } else {
                        let start = active_idx
                            .saturating_sub(MAX_VISIBLE_TABS / 2)
                            .min(total_tabs - MAX_VISIBLE_TABS);
                        (start..start + MAX_VISIBLE_TABS).collect()
                    };

                    for idx in visible_indices {
                        let tab = &bar.tabs[idx];
                        let short_title: String = if tab.title.chars().count() > 16 {
                            let s: String = tab.title.chars().take(15).collect();
                            format!("{s}…")
                        } else {
                            tab.title.to_owned()
                        };
                        let label = if tab.dirty {
                            format!("{short_title} ·")
                        } else {
                            short_title
                        };
                        let resp = if tab.active {
                            ui.button(&label).outline().small().response()
                        } else {
                            ui.button(&label).ghost().small().response()
                        };
                        if resp.clicked() {
                            action = Some(TitleBarAction::SelectTab(idx));
                        }
                        if total_tabs > 1 {
                            ui.context_menu(&resp).children(|ui| {
                                if ui.menu_item(l.t("关闭此标签页", "Close Tab")).clicked() {
                                    action = Some(TitleBarAction::CloseTab(idx));
                                }
                                if ui
                                    .menu_item(l.t("关闭其他标签页", "Close Other Tabs"))
                                    .clicked()
                                {
                                    action = Some(TitleBarAction::CloseOtherTabs(idx));
                                }
                            });
                        }
                        if total_tabs > 1
                            && tab.active
                            && ui.button("×").ghost().small().clicked()
                        {
                            action = Some(TitleBarAction::CloseTab(idx));
                        }
                    }
                    if total_tabs > MAX_VISIBLE_TABS {
                        let hidden = total_tabs - MAX_VISIBLE_TABS;
                        let overflow_lbl = match l {
                            Lang::Zh => format!("+{hidden} ▾"),
                            Lang::En => format!("{hidden} more ▾"),
                        };
                        let ov_btn = ui.button(&overflow_lbl).ghost().small().response();
                        ui.dropdown_menu(&ov_btn)
                            .side(cpui::Side::Bottom)
                            .align(cpui::Align::End)
                            .children(|ui| {
                                for (idx, tab) in bar.tabs.iter().enumerate() {
                                    let mark = if tab.active { "✓ " } else { "   " };
                                    let dot = if tab.dirty { " ·" } else { "" };
                                    let item = format!("{mark}{}{dot}", tab.title);
                                    if ui.menu_item(&item).clicked() {
                                        action = Some(TitleBarAction::SelectTab(idx));
                                    }
                                }
                            });
                    }
                    if ui
                        .button("+")
                        .ghost()
                        .small()
                        .tooltip(l.t("新建工程标签页 (Ctrl+T)", "New Project Tab (Ctrl+T)"))
                        .clicked()
                    {
                        action = Some(TitleBarAction::NewTab);
                    }
                });

                ui.spacer();

                // Right: live export progress, Language toggle, Magic, Export, Settings, Window buttons.
                if let Some((fraction, caption)) = bar.progress {
                    ui.row().gap(4).items_center().children(|ui| {
                        ui.progress(fraction as f64).w(56.0);
                        ui.text(caption).text_size(11.0).text_color(p.text_dim_c());
                        if ui
                            .button("×")
                            .ghost()
                            .small()
                            .tooltip(l.t("取消导出", "Cancel Export"))
                            .clicked()
                        {
                            action = Some(TitleBarAction::CancelExport);
                        }
                    });
                }

                if ui
                    .button(l.code())
                    .ghost()
                    .small()
                    .tooltip(l.t("切换为 English", "Switch to 中文"))
                    .clicked()
                {
                    action = Some(TitleBarAction::ToggleLang);
                }
                if ui.button(l.t("✦ 魔法", "✦ Magic")).outline().small().clicked() {
                    action = Some(TitleBarAction::Magic);
                }
                if ui.button(l.t("导出", "Export")).primary().small().clicked() {
                    action = Some(TitleBarAction::Export);
                }
                if ui
                    .button("⚙")
                    .ghost()
                    .small()
                    .tooltip(l.t("设置", "Settings"))
                    .clicked()
                {
                    action = Some(TitleBarAction::Settings);
                }

                if ui
                    .button("—")
                    .ghost()
                    .small()
                    .tooltip(l.t("最小化", "Minimize"))
                    .clicked()
                {
                    action = Some(TitleBarAction::Minimize);
                }
                if ui
                    .button("□")
                    .ghost()
                    .small()
                    .tooltip(l.t("最大化", "Maximize"))
                    .clicked()
                {
                    action = Some(TitleBarAction::Maximize);
                }
                if ui
                    .button("×")
                    .ghost()
                    .small()
                    .tooltip(l.t("关闭", "Close"))
                    .clicked()
                {
                    action = Some(TitleBarAction::Close);
                }
            });

        ui.separator();
    });

    let _ = bar.focused;
    action
}
