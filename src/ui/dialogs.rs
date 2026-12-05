//! Editroom's modal dialogs (bilingual Chinese / English):
//! - **Export Sheet** (`ExportSheet.swift`)
//! - **Magic AI** (`MagicPopover.swift`)
//! - **Settings** (`SettingsView.swift`)
//! - **Clip Actions Menu** (right-click on timeline clip)

use cpui::Ui;

use crate::engine::{Codec, Quality, Shape};
use crate::i18n::Lang;
use crate::theme::{AppTheme, Palette};

pub const EXPORT_DIALOG: &str = "editroom_export_sheet";
pub const MAGIC_DIALOG: &str = "editroom_magic_dialog";
pub const SETTINGS_DIALOG: &str = "editroom_settings_dialog";
pub const CLIP_MENU_DIALOG: &str = "editroom_clip_menu_dialog";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    Wav,
    Fcpxml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoudnessChoice {
    Off,
    Lufs14,
    Lufs16,
}

#[derive(Debug, Clone)]
pub struct ExportForm {
    pub format: ExportFormat,
    pub codec: Codec,
    pub shape: Shape,
    pub quality: Quality,
    pub loudness: LoudnessChoice,
    pub captions: bool,
    pub nvenc: bool,
}

impl Default for ExportForm {
    fn default() -> Self {
        Self {
            format: ExportFormat::Mp4,
            codec: Codec::H264,
            shape: Shape::Original,
            quality: Quality::High,
            loudness: LoudnessChoice::Off,
            captions: false,
            nvenc: false,
        }
    }
}

impl ExportForm {
    pub fn loudness_target(&self) -> Option<f64> {
        match self.loudness {
            LoudnessChoice::Off => None,
            LoudnessChoice::Lufs14 => Some(-14.0),
            LoudnessChoice::Lufs16 => Some(-16.0),
        }
    }

    /// Rough estimated output file size in MB based on format, codec, quality, and duration.
    pub fn estimated_mb(&self, duration: f64) -> f64 {
        let secs = duration.max(0.0);
        match self.format {
            ExportFormat::Fcpxml => 0.05,
            // 48 kHz 16-bit stereo PCM ≈ 192 KB/s ≈ 0.183 MB/s
            ExportFormat::Wav => (secs * 0.183).max(0.1),
            ExportFormat::Mp4 => {
                let mbps = match (self.quality, self.codec) {
                    (Quality::High, Codec::H264) => 16.0,
                    (Quality::High, Codec::Hevc) => 10.0,
                    (Quality::Web, Codec::H264) => 6.0,
                    (Quality::Web, Codec::Hevc) => 4.0,
                };
                ((secs * mbps) / 8.0).max(0.1)
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MagicForm {
    pub prompt: String,
    pub status: String,
    pub preview_lines: Vec<String>,
    pub history: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogAction {
    ChooseExportPath,
    MagicPreview,
    MagicApply,
    ThemeChanged(AppTheme),
    LangChanged(Lang),
    ClipSplit,
    ClipDissolve,
    ClipDuplicate,
    ClipDetachAudio,
    ClipFreeze,
    ClipReverse,
    ClipCopyGrade,
    ClipPasteGrade,
    ClipDelete,
    ClipRippleDelete,
}

/// Renders the Export Sheet modal when open.
pub fn draw_export_dialog(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    form: &mut ExportForm,
    width: i64,
    height: i64,
    duration: f64,
    exporting: bool,
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;

    ui.dialog(EXPORT_DIALOG)
        .title(l.t("导出工程", "Export Project"))
        .children(|ui| {
            ui.column().w(430.0).gap(12).children(|ui| {
                let (out_w, out_h) = form.shape.size(width, height, None);
                let est_mb = form.estimated_mb(duration);
                ui.text(format!(
                    "{}: {}×{} · {:.1}s · {} ~{:.1} MB",
                    l.t("输出规格", "Output"),
                    out_w,
                    out_h,
                    duration,
                    l.t("预估体积", "Est."),
                    est_mb
                ))
                .text_size(11.5)
                .mono()
                .text_color(p.text_dim_c());

                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(l.t("格式", "Format"))
                        .w(86.0)
                        .text_size(12.0)
                        .text_color(p.text_dim_c());
                    ui.select(
                        &mut form.format,
                        &[
                            (ExportFormat::Mp4, l.t("MP4 视频", "MP4 Video")),
                            (ExportFormat::Wav, l.t("WAV 纯音频 (48kHz)", "WAV Audio (48kHz)")),
                            (ExportFormat::Fcpxml, l.t("FCPXML 时间轴", "FCPXML Timeline")),
                        ],
                    )
                    .small()
                    .w_fill();
                });

                if form.format == ExportFormat::Mp4 {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(l.t("编码器", "Codec"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.codec,
                            &[
                                (Codec::H264, l.t("H.264（通用兼容）", "H.264 (Compatible)")),
                                (Codec::Hevc, l.t("HEVC / H.265（高压缩）", "HEVC / H.265 (Smaller)")),
                            ],
                        )
                        .small()
                        .w_fill();
                    });

                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(l.t("画幅比例", "Aspect"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.shape,
                            &[
                                (Shape::Original, l.t("原始比例 (16:9)", "Original (16:9)")),
                                (Shape::Vertical, l.t("竖屏短视频 (9:16)", "Vertical (9:16)")),
                                (Shape::Square, l.t("方形 (1:1)", "Square (1:1)")),
                                (Shape::Portrait, l.t("人像 (4:5)", "Portrait (4:5)")),
                            ],
                        )
                        .small()
                        .w_fill();
                    });

                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(l.t("画质", "Quality"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.quality,
                            &[
                                (Quality::High, l.t("高画质（母带）", "High (Master)")),
                                (Quality::Web, l.t("网络发布（轻量）", "Web (Compact)")),
                            ],
                        )
                        .small()
                        .w_fill();
                    });

                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(l.t("响度标准", "Loudness"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.loudness,
                            &[
                                (LoudnessChoice::Off, l.t("关闭（保持原混音）", "Off (Keep Mix)")),
                                (LoudnessChoice::Lufs14, l.t("-14 LUFS（B站/YouTube）", "-14 LUFS (YouTube / Web)")),
                                (LoudnessChoice::Lufs16, l.t("-16 LUFS（播客/移动端）", "-16 LUFS (Podcast / Mobile)")),
                            ],
                        )
                        .small()
                        .w_fill();
                    });

                    ui.switch(
                        &mut form.captions,
                        l.t("烧录逐词高亮字幕", "Burn in word-highlighted captions"),
                    );
                    ui.switch(
                        &mut form.nvenc,
                        l.t("NVIDIA NVENC 硬件加速编码", "NVIDIA NVENC Hardware Encoding"),
                    );
                }

                ui.separator();

                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button(l.t("取消", "Cancel")).ghost().clicked() {
                        close = true;
                    }
                    let btn_label = match form.format {
                        ExportFormat::Fcpxml => l.t("导出 FCPXML…", "Export FCPXML…"),
                        ExportFormat::Wav => l.t("导出 WAV…", "Export WAV…"),
                        ExportFormat::Mp4 => l.t("导出 MP4…", "Export MP4…"),
                    };
                    if ui.button(btn_label).primary().disabled(exporting).clicked() {
                        action = Some(DialogAction::ChooseExportPath);
                        close = true;
                    }
                });
            });
        });

    if close {
        ui.close_dialog(EXPORT_DIALOG);
    }
    action
}

/// Renders the Magic AI editing modal when open.
pub fn draw_magic_dialog(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    form: &mut MagicForm,
    asset_names: &[String],
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;

    ui.dialog(MAGIC_DIALOG)
        .title(l.t("✦ 魔法剪辑", "✦ Magic Edit"))
        .children(|ui| {
            ui.column().w(480.0).gap(10).children(|ui| {
                ui.text(l.t(
                    "输入剪辑指令（支持离线本地规则引擎，或配置 EDITROOM_LLM_URL 接入大模型）：",
                    "Describe the edits you want (works offline with local planner, or via EDITROOM_LLM_URL):",
                ))
                .text_size(11.5)
                .text_color(p.text_dim_c());

                ui.text_input(&mut form.prompt)
                    .placeholder(l.t(
                        "例如：fade in, slow it down, add a title 'The Coast'",
                        "e.g. fade in, slow it down, add a title 'The Coast'",
                    ))
                    .w_fill();

                // @Mention chips for quick asset referencing (`MagicMentions.swift`)
                if !asset_names.is_empty() {
                    ui.row().w_fill().gap(4).items_center().children(|ui| {
                        ui.text(l.t("引用素材:", "Mention:"))
                            .text_size(10.5)
                            .text_color(p.text_faint_c());
                        for name in asset_names.iter().take(4) {
                            let chip = format!("@{name}");
                            if ui.button(&chip).ghost().small().clicked() {
                                if !form.prompt.is_empty() && !form.prompt.ends_with(' ') {
                                    form.prompt.push(' ');
                                }
                                form.prompt.push_str(&chip);
                                form.prompt.push(' ');
                            }
                        }
                    });
                }

                ui.row().w_fill().gap(6).children(|ui| {
                    for (zh, en) in [
                        ("首尾淡入淡出", "fade in and fade out"),
                        ("放慢节奏", "slow it down"),
                        ("添加片头标题", "add a title 'Intro'"),
                        ("暖色调胶片", "warm look"),
                    ] {
                        if ui.button(l.t(zh, en)).outline().small().clicked() {
                            form.prompt = en.to_owned();
                        }
                    }
                });

                // Prompt History (`MagicHistory.swift`)
                if !form.history.is_empty() {
                    ui.row().w_fill().gap(4).items_center().children(|ui| {
                        ui.text(l.t("历史:", "Recent:"))
                            .text_size(10.5)
                            .text_color(p.text_faint_c());
                        for prev in form.history.iter().rev().take(3) {
                            let short: String = prev.chars().take(18).collect();
                            if ui.button(&short).ghost().small().clicked() {
                                form.prompt = prev.clone();
                            }
                        }
                    });
                }

                if !form.status.is_empty() {
                    ui.text(&form.status)
                        .text_size(11.5)
                        .text_color(p.text_dim_c());
                }

                if !form.preview_lines.is_empty() {
                    ui.column()
                        .w_fill()
                        .p(8)
                        .gap(3)
                        .bg(p.bg_c())
                        .rounded_md()
                        .children(|ui| {
                            for line in &form.preview_lines {
                                ui.text(format!("· {line}"))
                                    .text_size(11.5)
                                    .text_color(p.text_c());
                            }
                        });
                }

                ui.separator();

                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button(l.t("关闭", "Close")).ghost().clicked() {
                        close = true;
                    }
                    if ui
                        .button(l.t("预览方案", "Preview Plan"))
                        .outline()
                        .disabled(form.prompt.trim().is_empty())
                        .clicked()
                    {
                        action = Some(DialogAction::MagicPreview);
                    }
                    if ui
                        .button(l.t("执行剪辑", "Apply Edits"))
                        .primary()
                        .disabled(form.prompt.trim().is_empty())
                        .clicked()
                    {
                        action = Some(DialogAction::MagicApply);
                        close = true;
                    }
                });
            });
        });

    if close {
        ui.close_dialog(MAGIC_DIALOG);
    }
    action
}

/// Renders the Settings modal when open.
pub fn draw_settings_dialog(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    current_theme: AppTheme,
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;
    let mut selected_theme = current_theme;
    let mut selected_lang = l;

    ui.dialog(SETTINGS_DIALOG)
        .title(l.t("偏好设置", "Settings"))
        .children(|ui| {
            ui.column().w(440.0).gap(12).children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(l.t("界面语言", "Language"))
                        .w(90.0)
                        .text_size(12.0)
                        .text_color(p.text_dim_c());
                    ui.select(
                        &mut selected_lang,
                        &[(Lang::Zh, "简体中文"), (Lang::En, "English")],
                    )
                    .small()
                    .w_fill();
                });
                if selected_lang != l {
                    action = Some(DialogAction::LangChanged(selected_lang));
                }

                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(l.t("外观主题", "Appearance"))
                        .w(90.0)
                        .text_size(12.0)
                        .text_color(p.text_dim_c());
                    ui.select(
                        &mut selected_theme,
                        &[
                            (AppTheme::Dark, l.t("深黑 (Dark)", "Dark")),
                            (AppTheme::Grey, l.t("中性灰 (Grey)", "Grey")),
                            (AppTheme::Amber, l.t("琥珀暖色 (Amber)", "Amber")),
                            (AppTheme::Light, l.t("浅色 (Light)", "Light")),
                            (AppTheme::Auto, l.t("跟随系统 (Auto)", "Auto (System)")),
                        ],
                    )
                    .small()
                    .w_fill();
                });
                if selected_theme != current_theme {
                    action = Some(DialogAction::ThemeChanged(selected_theme));
                }

                ui.separator();
                ui.text(l.t("快捷键一览", "KEYBOARD SHORTCUTS"))
                    .text_size(10.5)
                    .font_semibold()
                    .text_color(p.text_faint_c());

                let shortcuts = [
                    ("Space", l.t("播放 / 暂停", "Play / Pause")),
                    ("← / →", l.t("逐帧后退 / 前进", "Step 1 frame")),
                    ("↑ / ↓", l.t("上一剪辑点 / 下一剪辑点", "Previous / Next edit")),
                    ("V / C", l.t("选择工具 / 剪切工具", "Select / Cut tool")),
                    ("Ctrl+K", l.t("在播放头处切割", "Split at playhead")),
                    ("Q / W", l.t("波纹裁切片段头 / 尾", "Ripple trim start / end")),
                    ("Ctrl+D / Alt+F", l.t("添加叠化 / 定格帧", "Add dissolve / Freeze frame")),
                    ("Ctrl+Shift+L / Alt+R", l.t("音视频分离 / 倒放", "Detach audio / Reverse")),
                    ("Del / Shift+Del", l.t("删除 / 波纹删除", "Delete / Ripple delete")),
                    ("F / Esc", l.t("全屏纯预览模式", "Full screen viewer")),
                ];
                ui.column().w_fill().gap(4).children(|ui| {
                    for (key, desc) in shortcuts {
                        ui.row().w_fill().items_center().children(|ui| {
                            ui.text(desc).text_size(11.5).text_color(p.text_c());
                            ui.spacer();
                            ui.kbd(key);
                        });
                    }
                });

                ui.separator();
                ui.row().w_fill().children(|ui| {
                    ui.spacer();
                    if ui.button(l.t("完成", "Done")).primary().clicked() {
                        close = true;
                    }
                });
            });
        });

    if close {
        ui.close_dialog(SETTINGS_DIALOG);
    }
    action
}

/// Renders the timeline Clip Right-Click Context Menu modal (`TimelineCanvas.swift:menu(for:)`).
pub fn draw_clip_menu_dialog(
    ui: &mut Ui<'_>,
    l: Lang,
    clip_name: &str,
    can_paste_grade: bool,
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;

    ui.dialog(CLIP_MENU_DIALOG)
        .title(format!("{} · {clip_name}", l.t("片段操作", "Clip Actions")))
        .children(|ui| {
            ui.column().w(280.0).gap(6).children(|ui| {
                let items: [(&str, &str, DialogAction, bool); 10] = [
                    ("在播放头切割 (Ctrl+K)", "Split at Playhead (Ctrl+K)", DialogAction::ClipSplit, false),
                    ("添加叠化转场 (Ctrl+D)", "Add Cross Dissolve (Ctrl+D)", DialogAction::ClipDissolve, false),
                    ("复制片段 (Ctrl+Shift+D)", "Duplicate Clip (Ctrl+Shift+D)", DialogAction::ClipDuplicate, false),
                    ("音视频分离 (Ctrl+Shift+L)", "Detach Audio (Ctrl+Shift+L)", DialogAction::ClipDetachAudio, false),
                    ("插入定格帧 (Alt+F)", "Insert Freeze Frame (Alt+F)", DialogAction::ClipFreeze, false),
                    ("切换倒放 (Alt+R)", "Toggle Reverse (Alt+R)", DialogAction::ClipReverse, false),
                    ("复制调色 (Ctrl+Shift+C)", "Copy Color Grade (Ctrl+Shift+C)", DialogAction::ClipCopyGrade, false),
                    ("粘贴调色 (Ctrl+Shift+V)", "Paste Color Grade (Ctrl+Shift+V)", DialogAction::ClipPasteGrade, false),
                    ("删除片段 (Del)", "Delete Clip (Del)", DialogAction::ClipDelete, true),
                    ("波纹删除 (Shift+Del)", "Ripple Delete (Shift+Del)", DialogAction::ClipRippleDelete, true),
                ];
                for (zh, en, act, danger) in items {
                    let disabled = act == DialogAction::ClipPasteGrade && !can_paste_grade;
                    let clicked = if danger {
                        ui.button(l.t(zh, en)).danger().small().w_fill().clicked()
                    } else {
                        ui.button(l.t(zh, en))
                            .ghost()
                            .small()
                            .w_fill()
                            .disabled(disabled)
                            .clicked()
                    };
                    if clicked {
                        action = Some(act);
                        close = true;
                    }
                }
                ui.separator();
                if ui.button(l.t("取消", "Cancel")).outline().small().w_fill().clicked() {
                    close = true;
                }
            });
        });

    if close {
        ui.close_dialog(CLIP_MENU_DIALOG);
    }
    action
}
