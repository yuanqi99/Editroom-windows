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

                // Center: multi-project tab strip (`TabStrip.swift`).
                ui.row().gap(4).items_center().children(|ui| {
                    for (idx, tab) in bar.tabs.iter().enumerate() {
                        let label = if tab.dirty {
                            format!("{} ·", tab.title)
                        } else {
                            tab.title.to_owned()
                        };
                        let clicked = if tab.active {
                            ui.button(&label).outline().small().clicked()
                        } else {
                            ui.button(&label).ghost().small().clicked()
                        };
                        if clicked {
                            action = Some(TitleBarAction::SelectTab(idx));
                        }
                        if bar.tabs.len() > 1
                            && tab.active
                            && ui.button("×").ghost().small().clicked()
                        {
                            action = Some(TitleBarAction::CloseTab(idx));
                        }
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
