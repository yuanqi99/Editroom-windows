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
    Lufs23,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Shortcuts,
    MagicMcp,
    Environment,
}

#[derive(Debug, Clone)]
pub struct ExportForm {
    pub format: ExportFormat,
    pub codec: Codec,
    pub shape: Shape,
    pub quality: Quality,
    pub loudness: LoudnessChoice,
    pub include_audio: bool,
    pub captions: bool,
    pub nvenc: bool,
    /// When In/Out points are set, whether to export only In..Out (`true`) or Whole timeline (`false`).
    pub range_only: bool,
    /// Reframe crop center (0.0..=1.0) when exporting Vertical / Square / Portrait (`DL-014`).
    pub reframe_x: f64,
    pub reframe_y: f64,
    /// Optional output height limit (None = source, 2160 = 4K, 1080 = 1080p, 720 = 720p).
    pub height_limit: Option<u32>,
    /// Multi-aspect batch export queue checkboxes (`A4`).
    pub batch_vertical: bool,
    pub batch_square: bool,
    pub batch_portrait: bool,
    /// Last exported file path & measured integrated LUFS (`DL-028`).
    pub last_output: Option<std::path::PathBuf>,
    pub last_lufs: Option<f64>,
    /// Inline validation / planning error message shown in the Export dialog.
    pub error: Option<String>,
}

impl Default for ExportForm {
    fn default() -> Self {
        Self {
            format: ExportFormat::Mp4,
            codec: Codec::H264,
            shape: Shape::Original,
            quality: Quality::High,
            loudness: LoudnessChoice::Off,
            include_audio: true,
            captions: false,
            nvenc: false,
            range_only: true,
            reframe_x: 0.5,
            reframe_y: 0.5,
            height_limit: None,
            batch_vertical: false,
            batch_square: false,
            batch_portrait: false,
            last_output: None,
            last_lufs: None,
            error: None,
        }
    }
}

impl ExportForm {
    pub fn loudness_target(&self) -> Option<f64> {
        match self.loudness {
            LoudnessChoice::Off => None,
            LoudnessChoice::Lufs14 => Some(-14.0),
            LoudnessChoice::Lufs16 => Some(-16.0),
            LoudnessChoice::Lufs23 => Some(-23.0),
        }
    }

    /// Rough estimated output file size in MB based on format, codec, quality, and duration.
    pub fn estimated_mb(&self, duration: f64) -> f64 {
        let secs = duration.max(0.0);
        match self.format {
            ExportFormat::Fcpxml => 0.05,
            // 48 kHz 24-bit stereo PCM ≈ 288 KB/s ≈ 0.275 MB/s
            ExportFormat::Wav => (secs * 0.275).max(0.1),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MagicBackend {
    #[default]
    Claude,
    ChatGpt,
    Local,
}

impl MagicBackend {
    pub fn label(self) -> &'static str {
        match self {
            MagicBackend::Claude => "Claude",
            MagicBackend::ChatGpt => "ChatGPT",
            MagicBackend::Local => "Local",
        }
    }

    pub fn tab_key(self) -> &'static str {
        match self {
            MagicBackend::Claude => "claude",
            MagicBackend::ChatGpt => "chatgpt",
            MagicBackend::Local => "local",
        }
    }

    pub fn cursor_colors(self) -> (cpui::Color, cpui::Color) {
        match self {
            // Coral-orange cursor + white text (matching screenshot's Claude pill)
            MagicBackend::Claude => (cpui::Color::hex(0xE07352), cpui::Color::hex(0xFFFFFF)),
            // Emerald cursor + white text (matching screenshot's ChatGPT pill)
            MagicBackend::ChatGpt => (cpui::Color::hex(0x10A37F), cpui::Color::hex(0xFFFFFF)),
            // Crisp white pill + dark ink (matching screenshot's Local cursor)
            MagicBackend::Local => (cpui::Color::hex(0xF4F4F0), cpui::Color::hex(0x141414)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MagicEffort {
    Low,
    #[default]
    Medium,
    High,
}

impl MagicEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            MagicEffort::Low => "low",
            MagicEffort::Medium => "medium",
            MagicEffort::High => "high",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClaudeModel {
    #[default]
    Default,
    Opus45,
    Sonnet45,
    Haiku45,
}

impl ClaudeModel {
    pub fn api_id(self) -> Option<&'static str> {
        match self {
            ClaudeModel::Default => None,
            ClaudeModel::Opus45 => Some("claude-opus-4-5"),
            ClaudeModel::Sonnet45 => Some("claude-sonnet-4-5"),
            ClaudeModel::Haiku45 => Some("claude-haiku-4-5"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatGptModel {
    #[default]
    Default,
    Gpt5,
    Gpt5Mini,
    O3,
}

impl ChatGptModel {
    pub fn api_id(self) -> Option<&'static str> {
        match self {
            ChatGptModel::Default => None,
            ChatGptModel::Gpt5 => Some("gpt-5"),
            ChatGptModel::Gpt5Mini => Some("gpt-5-mini"),
            ChatGptModel::O3 => Some("o3"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MagicForm {
    pub backend: MagicBackend,
    pub claude_model: ClaudeModel,
    pub chatgpt_model: ChatGptModel,
    pub effort: MagicEffort,
    pub prompt: String,
    pub status: String,
    pub preview_lines: Vec<String>,
    pub history: Vec<String>,
    pub show_history: bool,
    pub cli_claude_ready: bool,
    pub cli_codex_ready: bool,
    pub busy: bool,
}

impl Default for MagicForm {
    fn default() -> Self {
        Self {
            backend: MagicBackend::Claude,
            claude_model: ClaudeModel::Default,
            chatgpt_model: ChatGptModel::Default,
            effort: MagicEffort::Medium,
            prompt: String::new(),
            status: String::new(),
            preview_lines: Vec::new(),
            history: Vec::new(),
            show_history: false,
            cli_claude_ready: false,
            cli_codex_ready: false,
            busy: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogAction {
    ChooseExportPath,
    RevealLastExport,
    MagicPreview,
    MagicApply,
    MagicAutoEdit,
    ThemeChanged(AppTheme),
    LangChanged(Lang),
    SettingsSaved,
    CopyMcpHttpConfig,
    CopyMcpStdioConfig,
    OpenRecent(std::path::PathBuf),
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
    in_out_range: Option<(f64, f64)>,
    preview_frame: Option<&crate::engine::Rgba>,
    exporting: bool,
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;

    ui.dialog(EXPORT_DIALOG)
        .title(l.t("导出工程", "Export Project"))
        .children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                let effective_duration = match in_out_range {
                    Some((a, b)) if form.range_only => (b - a).max(0.0),
                    _ => duration,
                };
                let (out_w, out_h) = form.shape.size(width, height, None);
                let est_mb = form.estimated_mb(effective_duration);
                ui.text(format!(
                    "{}: {}×{} · {:.1}s · {} ~{:.1} MB",
                    l.t("输出规格", "Output"),
                    out_w,
                    out_h,
                    effective_duration,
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
                            (ExportFormat::Wav, l.t("WAV 纯音频 (48kHz 24-bit)", "WAV Audio (48kHz 24-bit)")),
                            (ExportFormat::Fcpxml, l.t("FCPXML 1.10 时间轴", "FCPXML 1.10 Timeline")),
                        ],
                    )
                    .small()
                    .w_fill();
                });

                if let Some((a, b)) = in_out_range {
                    let range_len = (b - a).max(0.0);
                    let in_out_label = if l.is_zh() {
                        format!("入点到出点 · {range_len:.1}s")
                    } else {
                        format!("In to out · {range_len:.1}s")
                    };
                    let whole_label = if l.is_zh() {
                        format!("完整时间轴 · {duration:.1}s")
                    } else {
                        format!("Whole timeline · {duration:.1}s")
                    };
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(l.t("导出范围", "Range"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.range_only,
                            &[
                                (true, in_out_label.as_str()),
                                (false, whole_label.as_str()),
                            ],
                        )
                        .small()
                        .w_fill();
                    });
                }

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
                        ui.text(l.t("分辨率", "Resolution"))
                            .w(86.0)
                            .text_size(12.0)
                            .text_color(p.text_dim_c());
                        ui.select(
                            &mut form.height_limit,
                            &[
                                (None, l.t("原始分辨率", "Original")),
                                (Some(2160), "4K (2160p)"),
                                (Some(1440), "2K QHD (1440p)"),
                                (Some(1080), "Full HD (1080p)"),
                                (Some(720), "HD (720p)"),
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

                    if form.shape != Shape::Original {
                        // Interactive draggable Reframe Crop Preview Box (`DL-014`).
                        let src_aspect = (width.max(1) as f32) / (height.max(1) as f32);
                        let (cw, ch) = form.shape.size(width, height, form.height_limit);
                        let dst_aspect = (cw.max(1) as f32) / (ch.max(1) as f32);
                        let rx_cur = form.reframe_x as f32;
                        let ry_cur = form.reframe_y as f32;
                        let preview_w = 240.0_f32;
                        let preview_h = (preview_w / src_aspect).clamp(76.0, 128.0);
                        let (crop_w, crop_h) = if dst_aspect < src_aspect {
                            (preview_h * dst_aspect, preview_h)
                        } else {
                            (preview_w, preview_w / dst_aspect)
                        };
                        let crop_x = (preview_w - crop_w) * rx_cur;
                        let crop_y = (preview_h - crop_h) * ry_cur;
                        let resp = if let Some(frame) = preview_frame.filter(|f| f.width > 0 && f.height > 0) {
                            let bw = preview_w.round().max(16.0) as u32;
                            let bh = preview_h.round().max(16.0) as u32;
                            let mut buf = vec![0u8; (bw * bh * 4) as usize];
                            let cx0 = crop_x.round() as i32;
                            let cy0 = crop_y.round() as i32;
                            let cx1 = (crop_x + crop_w).round() as i32;
                            let cy1 = (crop_y + crop_h).round() as i32;
                            let t_x1 = cx0 + ((cx1 - cx0) / 3);
                            let t_x2 = cx0 + (((cx1 - cx0) * 2) / 3);
                            let t_y1 = cy0 + ((cy1 - cy0) / 3);
                            let t_y2 = cy0 + (((cy1 - cy0) * 2) / 3);
                            let ac = p.accent_c();
                            let ar = (ac.r * 255.0).round() as u8;
                            let ag = (ac.g * 255.0).round() as u8;
                            let ab = (ac.b * 255.0).round() as u8;
                            for y in 0..bh {
                                let sy = ((y as f32 / bh as f32) * frame.height as f32)
                                    .floor()
                                    .clamp(0.0, (frame.height - 1) as f32) as usize;
                                for x in 0..bw {
                                    let sx = ((x as f32 / bw as f32) * frame.width as f32)
                                        .floor()
                                        .clamp(0.0, (frame.width - 1) as f32) as usize;
                                    let si = (sy * frame.width as usize + sx) * 4;
                                    let di = (y as usize * bw as usize + x as usize) * 4;
                                    let xi = x as i32;
                                    let yi = y as i32;
                                    let inside = xi >= cx0 && xi < cx1 && yi >= cy0 && yi < cy1;
                                    let on_border = inside
                                        && (xi - cx0 < 2
                                            || cx1 - 1 - xi < 2
                                            || yi - cy0 < 2
                                            || cy1 - 1 - yi < 2);
                                    if on_border {
                                        buf[di..di + 4].copy_from_slice(&[ar, ag, ab, 255]);
                                    } else if inside {
                                        let on_third = xi == t_x1 || xi == t_x2 || yi == t_y1 || yi == t_y2;
                                        for c in 0..3 {
                                            let v = frame.pixels[si + c] as u32;
                                            buf[di + c] = if on_third {
                                                ((v * 3 + 255) / 4) as u8
                                            } else {
                                                v as u8
                                            };
                                        }
                                        buf[di + 3] = 255;
                                    } else {
                                        buf[di] = ((frame.pixels[si] as u32 * 96) / 255) as u8;
                                        buf[di + 1] = ((frame.pixels[si + 1] as u32 * 96) / 255) as u8;
                                        buf[di + 2] = ((frame.pixels[si + 2] as u32 * 96) / 255) as u8;
                                        buf[di + 3] = 255;
                                    }
                                }
                            }
                            if let Some(bmp) = cpui::Bitmap::from_rgba(bw, bh, buf) {
                                ui.image(&bmp).w(preview_w).h(preview_h).response()
                            } else {
                                ui.canvas(preview_w, preview_h).paint(move |painter| {
                                    let (w, h) = painter.size();
                                    painter.rounded(cpui::Rect::new(0.0, 0.0, w, h), 4.0, p.well_c());
                                })
                            }
                        } else {
                            ui.canvas(preview_w, preview_h)
                                .paint(move |painter| {
                                    let (w, h) = painter.size();
                                    painter.rounded(cpui::Rect::new(0.0, 0.0, w, h), 4.0, p.well_c());
                                    painter.rect(cpui::Rect::new(crop_x, crop_y, crop_w, crop_h), p.accent_c().alpha(0.22));
                                    let b = p.accent_c();
                                    painter.rect(cpui::Rect::new(crop_x, crop_y, crop_w, 1.5), b);
                                    painter.rect(cpui::Rect::new(crop_x, crop_y + crop_h - 1.5, crop_w, 1.5), b);
                                    painter.rect(cpui::Rect::new(crop_x, crop_y, 1.5, crop_h), b);
                                    painter.rect(cpui::Rect::new(crop_x + crop_w - 1.5, crop_y, 1.5, crop_h), b);
                                })
                        };
                        if (resp.pressed() || (resp.hovered() && ui.input().down))
                            && let Some((px, py)) = ui.pointer()
                        {
                            let r = resp.rect();
                            if preview_w - crop_w > 1.0 {
                                form.reframe_x = (((px - r.x) - crop_w * 0.5) / (preview_w - crop_w))
                                    .clamp(0.0, 1.0) as f64;
                            }
                            if preview_h - crop_h > 1.0 {
                                form.reframe_y = (((py - r.y) - crop_h * 0.5) / (preview_h - crop_h))
                                    .clamp(0.0, 1.0) as f64;
                            }
                        }
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(l.t("取景水平", "Reframe X"))
                                .w(86.0)
                                .text_size(11.5)
                                .text_color(p.text_dim_c());
                            ui.slider(&mut form.reframe_x, 0.0..=1.0).step(0.02).w_fill();
                            ui.text(format!("{:.0}%", form.reframe_x * 100.0))
                                .w(38.0)
                                .text_size(11.0)
                                .mono()
                                .text_color(p.text_dim_c());
                        });
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(l.t("取景垂直", "Reframe Y"))
                                .w(86.0)
                                .text_size(11.5)
                                .text_color(p.text_dim_c());
                            ui.slider(&mut form.reframe_y, 0.0..=1.0).step(0.02).w_fill();
                            ui.text(format!("{:.0}%", form.reframe_y * 100.0))
                                .w(38.0)
                                .text_size(11.0)
                                .mono()
                                .text_color(p.text_dim_c());
                        });
                    }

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

                    ui.switch(
                        &mut form.include_audio,
                        l.t("包含音频轨（关闭则导出无声视频）", "Include audio track"),
                    );
                    if form.include_audio {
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
                                    (LoudnessChoice::Lufs23, l.t("-23 LUFS（广电 EBU R128）", "-23 LUFS (Broadcast EBU)")),
                                ],
                            )
                            .small()
                            .w_fill();
                        });
                    }

                    ui.switch(
                        &mut form.captions,
                        l.t("烧录逐词高亮字幕", "Burn in word-highlighted captions"),
                    );
                    ui.switch(
                        &mut form.nvenc,
                        l.t("NVIDIA NVENC 硬件加速编码", "NVIDIA NVENC Hardware Encoding"),
                    );
                    ui.text(l.t("多画幅队列批量导出（附加版本）", "BATCH MULTI-ASPECT QUEUE"))
                        .text_size(10.0)
                        .font_semibold()
                        .text_color(p.text_faint_c());
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.switch(&mut form.batch_vertical, "9:16");
                        ui.switch(&mut form.batch_square, "1:1");
                        ui.switch(&mut form.batch_portrait, "4:5");
                    });
                } else if form.format == ExportFormat::Wav {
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
                                (LoudnessChoice::Lufs23, l.t("-23 LUFS（广电 EBU R128）", "-23 LUFS (Broadcast EBU)")),
                            ],
                        )
                        .small()
                        .w_fill();
                    });
                }

                if let Some(last) = &form.last_output {
                    let fname = last
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let lufs_note = form
                        .last_lufs
                        .map(|v| format!(" · {v:.1} LUFS"))
                        .unwrap_or_default();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(format!(
                            "{}: {fname}{lufs_note}",
                            l.t("上次导出", "Last export")
                        ))
                        .text_size(11.0)
                        .truncate()
                        .text_color(p.text_dim_c());
                        ui.spacer();
                        if ui
                            .button(l.t("打开所在文件夹", "Reveal in Folder"))
                            .outline()
                            .small()
                            .clicked()
                        {
                            action = Some(DialogAction::RevealLastExport);
                        }
                    });
                }

                if let Some(err) = &form.error {
                    ui.text(err.as_str())
                        .text_size(11.5)
                        .text_color(cpui::Color::hex(0xFF7A6B));
                }

                ui.separator();

                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button(l.t("取消", "Cancel")).ghost().clicked() {
                        form.error = None;
                        close = true;
                    }
                    let btn_label = match form.format {
                        ExportFormat::Fcpxml => l.t("导出 FCPXML…", "Export FCPXML…"),
                        ExportFormat::Wav => l.t("导出 WAV…", "Export WAV…"),
                        ExportFormat::Mp4 => l.t("导出 MP4…", "Export MP4…"),
                    };
                    if ui.button(btn_label).primary().disabled(exporting).clicked() {
                        form.error = None;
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

/// Renders the Magic AI editing popover matching Editroom's Claude / ChatGPT / Local UX.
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
        .title(l.t("✦ 魔法剪辑", "✦ Magic"))
        .children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                // Top 3-backend segmented bar: Claude | ChatGPT | Local
                ui.row()
                    .w_fill()
                    .p(3)
                    .gap(4)
                    .bg(p.bg_c())
                    .rounded_md()
                    .children(|ui| {
                        for (tab, icon, label) in [
                            (MagicBackend::Claude, "✴", "Claude"),
                            (MagicBackend::ChatGpt, "◎", "ChatGPT"),
                            (MagicBackend::Local, "✦", l.t("本地 Local", "Local")),
                        ] {
                            let active = form.backend == tab;
                            let title = format!("{icon} {label}");
                            let btn = ui.button(&title).w_fill();
                            let resp = if active {
                                btn.outline()
                            } else {
                                btn.ghost()
                            };
                            if resp.clicked() {
                                form.backend = tab;
                            }
                        }
                    });

                // Header row: "What should change?" + right-side history clock toggle
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(l.t("想怎么调整这段剪辑？", "What should change?"))
                        .text_size(13.5)
                        .font_semibold()
                        .text_color(p.text_c());
                    ui.spacer();
                    let hist_label = if form.history.is_empty() {
                        "🕒".to_owned()
                    } else {
                        format!("🕒 {}", form.history.len())
                    };
                    let hist_btn = ui.button(&hist_label).small();
                    let hist_resp = if form.show_history {
                        hist_btn.outline()
                    } else {
                        hist_btn.ghost()
                    };
                    if hist_resp.clicked() {
                        form.show_history = !form.show_history;
                    }
                });

                // Collapsible Prompt History (`MagicHistory.swift`)
                if form.show_history {
                    ui.column()
                        .w_fill()
                        .p(8)
                        .gap(4)
                        .bg(p.bg_c())
                        .rounded_md()
                        .children(|ui| {
                            if form.history.is_empty() {
                                ui.text(l.t("暂无历史指令", "No recent prompts yet"))
                                    .text_size(11.0)
                                    .text_color(p.text_faint_c());
                            } else {
                                for prev in form.history.iter().rev().take(5) {
                                    let short: String = prev.chars().take(56).collect();
                                    let label = if prev.chars().count() > 56 {
                                        format!("{short}…")
                                    } else {
                                        short
                                    };
                                    if ui.button(&label).ghost().small().w_fill().clicked() {
                                        form.prompt = prev.clone();
                                        form.show_history = false;
                                    }
                                }
                            }
                        });
                }

                // Multiline prompt composer supporting @mentions & timestamps (e.g. 0:15)
                ui.text_input(&mut form.prompt)
                    .multiline(3)
                    .placeholder(l.t(
                        "例如：制作踩点蒙太奇，@素材 慢动作，0:15 添加标题",
                        "Make a montage, cut to beat, slow-mo @asset, title 0:15",
                    ))
                    .w_fill();

                // @Mention chips for quick context & asset referencing (`MagicMentions.swift`)
                ui.row().w_fill().gap(4).items_center().children(|ui| {
                    ui.text(l.t("@引用:", "@Mention:"))
                        .text_size(10.5)
                        .text_color(p.text_faint_c());
                    for (zh, en, tok) in [
                        ("@选中", "@selected", "@selected"),
                        ("@播放头", "@playhead", "@playhead"),
                        ("@出入点", "@in-out", "@in-out"),
                    ] {
                        if ui.button(l.t(zh, en)).ghost().small().clicked() {
                            if !form.prompt.is_empty() && !form.prompt.ends_with(' ') {
                                form.prompt.push(' ');
                            }
                            form.prompt.push_str(tok);
                            form.prompt.push(' ');
                        }
                    }
                    for name in asset_names.iter().take(2) {
                        let short: String = name.chars().take(10).collect();
                        let chip_label = format!("@{short}");
                        let chip_insert = format!("@{name}");
                        if ui.button(&chip_label).ghost().small().clicked() {
                            if !form.prompt.is_empty() && !form.prompt.ends_with(' ') {
                                form.prompt.push(' ');
                            }
                            form.prompt.push_str(&chip_insert);
                            form.prompt.push(' ');
                        }
                    }
                });

                // Quick prompt presets
                ui.row().w_fill().gap(4).children(|ui| {
                    for (zh, en) in [
                        ("踩点蒙太奇", "Make an intro montage from the best moments. Cut to the beat."),
                        ("淡入淡出", "fade in and fade out"),
                        ("0.5x 慢动作", "slow-mo 0.5x"),
                        ("胶片+标题", "warm look and add a title 'Intro' at 0:02"),
                    ] {
                        if ui.button(l.t(zh, en)).ghost().small().clicked() {
                            form.prompt = en.to_owned();
                        }
                    }
                });

                // Bottom control row: Model + Effort selectors on the left, Make it pill on the right
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    match form.backend {
                        MagicBackend::Claude => {
                            ui.select(
                                &mut form.claude_model,
                                &[
                                    (ClaudeModel::Default, l.t("默认模型", "Default")),
                                    (ClaudeModel::Opus45, "Opus 4.5"),
                                    (ClaudeModel::Sonnet45, "Sonnet 4.5"),
                                    (ClaudeModel::Haiku45, "Haiku 4.5"),
                                ],
                            )
                            .w(108.0);
                            ui.select(
                                &mut form.effort,
                                &[
                                    (MagicEffort::Low, l.t("轻度", "Low")),
                                    (MagicEffort::Medium, l.t("均衡", "Medium")),
                                    (MagicEffort::High, l.t("深度", "High")),
                                ],
                            )
                            .w(88.0);
                        }
                        MagicBackend::ChatGpt => {
                            ui.select(
                                &mut form.chatgpt_model,
                                &[
                                    (ChatGptModel::Default, l.t("默认模型", "Default")),
                                    (ChatGptModel::Gpt5, "GPT-5"),
                                    (ChatGptModel::Gpt5Mini, "GPT-5 mini"),
                                    (ChatGptModel::O3, "o3"),
                                ],
                            )
                            .w(108.0);
                            ui.select(
                                &mut form.effort,
                                &[
                                    (MagicEffort::Low, l.t("轻度", "Low")),
                                    (MagicEffort::Medium, l.t("均衡", "Medium")),
                                    (MagicEffort::High, l.t("深度", "High")),
                                ],
                            )
                            .w(88.0);
                        }
                        MagicBackend::Local => {
                            if ui
                                .button(l.t("✨ 一键自动成片", "✨ Auto Montage"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                action = Some(DialogAction::MagicAutoEdit);
                                close = true;
                            }
                        }
                    }

                    ui.spacer();

                    if ui
                        .button(l.t("预览", "Preview"))
                        .ghost()
                        .small()
                        .disabled(form.prompt.trim().is_empty() || form.busy)
                        .clicked()
                    {
                        action = Some(DialogAction::MagicPreview);
                    }

                    let empty_prompt = form.prompt.trim().is_empty();
                    let make_label = if form.busy {
                        l.t("制作中…", "Working…")
                    } else if empty_prompt {
                        l.t("自动成片", "Auto Cut")
                    } else {
                        l.t("开始制作", "Make it")
                    };
                    if ui
                        .button(make_label)
                        .primary()
                        .disabled(form.busy)
                        .clicked()
                    {
                        action = Some(if empty_prompt {
                            DialogAction::MagicAutoEdit
                        } else {
                            DialogAction::MagicApply
                        });
                        close = true;
                    }
                });

                // Footer plan / availability note matching "Uses your Claude plan"
                let footer_note = match form.backend {
                    MagicBackend::Claude => {
                        if form.cli_claude_ready {
                            l.t(
                                "使用你的 Claude 订阅计划（通过本机 Claude Code CLI + Live MCP）",
                                "Uses your Claude plan (via local Claude CLI + Live MCP)",
                            )
                        } else {
                            l.t(
                                "使用你的 Claude 计划（未检测到 claude CLI 时自动回退到设置中的 API 或本地引擎）",
                                "Uses your Claude plan (falls back to Settings API or Local planner if claude CLI not installed)",
                            )
                        }
                    }
                    MagicBackend::ChatGpt => {
                        if form.cli_codex_ready {
                            l.t(
                                "使用你的 ChatGPT 订阅计划（通过本机 Codex CLI + Live MCP）",
                                "Uses your ChatGPT plan (via local Codex CLI + Live MCP)",
                            )
                        } else {
                            l.t(
                                "使用你的 ChatGPT 计划（未检测到 codex CLI 时自动回退到设置中的 API 或本地引擎）",
                                "Uses your ChatGPT plan (falls back to Settings API or Local planner if codex CLI not installed)",
                            )
                        }
                    }
                    MagicBackend::Local => l.t(
                        "100% 本地离线运行 · 支持蒙太奇、踩点剪切、慢动作、调色与标题",
                        "Runs 100% locally offline · montage, cut-to-beat, slow-mo, grades & titles",
                    ),
                };
                ui.text(footer_note)
                    .text_size(10.5)
                    .text_color(p.text_faint_c());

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
            });
        });

    if close {
        ui.close_dialog(MAGIC_DIALOG);
    }
    action
}

/// Cached local tool availability shown in the Settings environment diagnostics section.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvHealth {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub ffplay: bool,
    pub whisper: bool,
    pub codex: bool,
    pub claude: bool,
}

/// Renders the 4-tab Settings modal (General, Shortcuts, Magic & MCP, Environment).
pub fn draw_settings_dialog(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    current_theme: AppTheme,
    settings: &mut crate::settings::UserSettings,
    active_tab: &mut SettingsTab,
    mcp_addr: Option<&str>,
    mcp_calls: u64,
    mcp_last: &str,
    env: EnvHealth,
) -> Option<DialogAction> {
    let mut action = None;
    let mut close = false;
    let mut selected_theme = current_theme;
    let mut selected_lang = l;

    ui.dialog(SETTINGS_DIALOG)
        .title(l.t("偏好设置", "Settings"))
        .children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                // 4-tab bar matching macOS SettingsView
                ui.row().w_fill().gap(4).children(|ui| {
                    for (tab, label) in [
                        (SettingsTab::General, l.t("通用", "General")),
                        (SettingsTab::Shortcuts, l.t("快捷键", "Shortcuts")),
                        (SettingsTab::MagicMcp, l.t("AI / MCP", "Magic & MCP")),
                        (SettingsTab::Environment, l.t("环境", "Env")),
                    ] {
                        let clicked = if *active_tab == tab {
                            ui.button(label).primary().small().w_fill().clicked()
                        } else {
                            ui.button(label).outline().small().w_fill().clicked()
                        };
                        if clicked {
                            *active_tab = tab;
                        }
                    }
                });
                ui.separator();

                match *active_tab {
                    SettingsTab::General => {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(l.t("界面语言", "Language"))
                                .w(96.0)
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
                                .w(96.0)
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

                        let simple_before = settings.simple_time;
                        ui.switch(
                            &mut settings.simple_time,
                            l.t("简洁时间显示（0:05.50 替代 00:00:05:15）", "Simple time readout (0:05.50 instead of SMPTE)"),
                        );
                        let auto_before = settings.autosave;
                        ui.switch(
                            &mut settings.autosave,
                            l.t("开启后台自动保存与崩溃恢复", "Enable background autosave & crash recovery"),
                        );
                        let reveal_before = settings.auto_reveal_export;
                        ui.switch(
                            &mut settings.auto_reveal_export,
                            l.t("导出完成后自动打开所在文件夹", "Reveal exported file in Explorer"),
                        );
                        if settings.simple_time != simple_before
                            || settings.autosave != auto_before
                            || settings.auto_reveal_export != reveal_before
                        {
                            action = Some(DialogAction::SettingsSaved);
                        }

                        if !settings.recent_projects.is_empty() {
                            ui.separator();
                            ui.text(l.t("最近打开的工程", "RECENT PROJECTS"))
                                .text_size(10.5)
                                .font_semibold()
                                .text_color(p.text_faint_c());
                            for rec in settings.recent_projects.iter().take(5) {
                                let pbuf = std::path::PathBuf::from(rec);
                                let label = pbuf
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| rec.clone());
                                if ui.button(format!("📄 {label}")).ghost().small().w_fill().clicked() {
                                    action = Some(DialogAction::OpenRecent(pbuf));
                                    close = true;
                                }
                            }
                        }
                    }
                    SettingsTab::MagicMcp => {
                        let mcp_before = settings.mcp_enabled;
                        ui.switch(
                            &mut settings.mcp_enabled,
                            l.t("启用本地活体 MCP 服务 (127.0.0.1:47920)", "Enable live local MCP server (127.0.0.1:47920)"),
                        );
                        let show_before = settings.show_magic_at_work;
                        ui.switch(
                            &mut settings.show_magic_at_work,
                            l.t("显示 AI 协作光标与逐步剪辑动画", "Show AI presence cursors & step animation"),
                        );
                        if settings.mcp_enabled != mcp_before || settings.show_magic_at_work != show_before {
                            action = Some(DialogAction::SettingsSaved);
                        }

                        let (mcp_status, mcp_color) = match mcp_addr {
                            Some(addr) => {
                                let on_default = addr.ends_with(":47920");
                                let port_hint = if on_default {
                                    ""
                                } else {
                                    l.t(" [47920 已占用，自动回退]", " [47920 busy, fallback]")
                                };
                                let text = if mcp_calls > 0 {
                                    format!(
                                        "● {} http://{addr}/mcp{port_hint}  ({}: {mcp_calls} · {mcp_last})",
                                        l.t("运行中", "Running"),
                                        l.t("已响应", "Calls"),
                                    )
                                } else {
                                    format!(
                                        "● {} http://{addr}/mcp{port_hint}",
                                        l.t("运行中", "Running")
                                    )
                                };
                                let col = if on_default {
                                    cpui::Color::hex(0x34D399)
                                } else {
                                    cpui::Color::hex(0xF59E0B)
                                };
                                (text, col)
                            }
                            None => (
                                l.t("○ MCP 服务未启动", "○ MCP server stopped").to_owned(),
                                p.text_dim_c(),
                            ),
                        };
                        ui.text(mcp_status)
                            .text_size(11.0)
                            .mono()
                            .text_color(mcp_color);
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            if ui
                                .button(l.t("复制 HTTP 配置", "Copy HTTP JSON"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                action = Some(DialogAction::CopyMcpHttpConfig);
                            }
                            if ui
                                .button(l.t("复制 Stdio 桥接 (推荐)", "Copy Stdio Bridge"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                action = Some(DialogAction::CopyMcpStdioConfig);
                            }
                        });

                        ui.separator();
                        let url_before = settings.llm_url.clone();
                        let model_before = settings.llm_model.clone();
                        let key_before = settings.llm_key.clone();
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("LLM URL").w(96.0).text_size(11.5).text_color(p.text_dim_c());
                            ui.text_input(&mut settings.llm_url)
                                .placeholder("https://api.openai.com/v1/chat/completions")
                                .small()
                                .w_fill();
                        });
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("Model").w(96.0).text_size(11.5).text_color(p.text_dim_c());
                            ui.text_input(&mut settings.llm_model)
                                .placeholder("gpt-4o-mini / claude-sonnet")
                                .small()
                                .w_fill();
                        });
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("API Key").w(96.0).text_size(11.5).text_color(p.text_dim_c());
                            ui.text_input(&mut settings.llm_key)
                                .placeholder(l.t("可选（本地模型留空）", "Optional (empty for local)"))
                                .small()
                                .w_fill();
                        });
                        if settings.llm_url != url_before
                            || settings.llm_model != model_before
                            || settings.llm_key != key_before
                        {
                            action = Some(DialogAction::SettingsSaved);
                        }
                    }
                    SettingsTab::Shortcuts => {
                        ui.row().w_fill().items_center().children(|ui| {
                            ui.text(l.t("自定义单键快捷键（输入字母即刻改绑）", "CUSTOM SHORTCUTS"))
                                .text_size(10.5)
                                .font_semibold()
                                .text_color(p.text_faint_c());
                            ui.spacer();
                            if !settings.shortcuts.is_empty()
                                && ui
                                    .button(l.t("恢复默认", "Reset"))
                                    .ghost()
                                    .small()
                                    .clicked()
                            {
                                settings.shortcuts.clear();
                                action = Some(DialogAction::SettingsSaved);
                            }
                        });

                        let editable_keys = [
                            ("select_tool", 'v', l.t("选择工具", "Select Tool")),
                            ("cut_tool", 'c', l.t("切割工具 (Blade)", "Cut / Blade Tool")),
                            ("snap", 's', l.t("吸附开关", "Toggle Snapping")),
                            ("sticky", 'r', l.t("粘滞边缘开关", "Toggle Sticky Edges")),
                            ("ripple_head", 'q', l.t("波纹裁头", "Ripple Trim Head")),
                            ("ripple_tail", 'w', l.t("波纹裁尾", "Ripple Trim Tail")),
                            ("in_point", 'i', l.t("设入点 (In)", "Set In Point")),
                            ("out_point", 'o', l.t("设出点 (Out)", "Set Out Point")),
                            ("marker", 'm', l.t("添加标记", "Add Marker")),
                        ];
                        ui.column().w_fill().gap(4).children(|ui| {
                            let resolved: Vec<char> = editable_keys
                                .iter()
                                .map(|(id, def_ch, _)| settings.key_for(id, *def_ch))
                                .collect();
                            for (idx, (id, _def_ch, desc)) in editable_keys.iter().enumerate() {
                                let cur = resolved[idx];
                                let conflict = resolved.iter().filter(|&&c| c == cur).count() > 1;
                                let mut buf = cur.to_ascii_uppercase().to_string();
                                let before_buf = buf.clone();
                                ui.row().w_fill().items_center().gap(8).children(|ui| {
                                    ui.text(*desc)
                                        .text_size(11.0)
                                        .text_color(if conflict { cpui::Color::hex(0xFF6B5B) } else { p.text_c() });
                                    if conflict {
                                        ui.text(l.t("⚠ 冲突", "⚠ Conflict"))
                                            .text_size(10.0)
                                            .text_color(cpui::Color::hex(0xFF6B5B));
                                    }
                                    ui.spacer();
                                    ui.text_input(&mut buf).small().w(44.0);
                                });
                                if buf != before_buf {
                                    if let Some(ch) = buf.chars().last().filter(|c| c.is_ascii_alphanumeric()) {
                                        settings.set_key(id, ch);
                                        action = Some(DialogAction::SettingsSaved);
                                    }
                                }
                            }
                        });
                        ui.separator();
                        ui.text(l.t(
                            "常用组合键：Ctrl+K 切割 · Ctrl+D 叠化 · Ctrl+L 循环 · Shift+Z 适配视野 · Alt+F 定格 · Alt+R 倒放 · Ctrl+Shift+L 音画分离 · Ctrl+Alt+C/V 属性复制粘贴 · Ctrl+, 设置",
                            "Combos: Ctrl+K Split · Ctrl+D Dissolve · Ctrl+L Loop · Shift+Z Fit · Alt+F Freeze · Alt+R Reverse · Ctrl+Shift+L Detach · Ctrl+Alt+C/V Attrs",
                        ))
                        .text_size(10.5)
                        .text_color(p.text_dim_c());
                    }
                    SettingsTab::Environment => {
                        ui.text(l.t("本机运行环境诊断", "ENVIRONMENT DIAGNOSTICS"))
                            .text_size(10.5)
                            .font_semibold()
                            .text_color(p.text_faint_c());
                        ui.column().w_fill().gap(6).children(|ui| {
                            for (name, ok, desc) in [
                                ("ffmpeg", env.ffmpeg, l.t("视频编解码与导出引擎", "Video encode/decode & export")),
                                ("ffprobe", env.ffprobe, l.t("媒体元数据与旋转/HDR 探测", "Media metadata, rotation & HDR probe")),
                                ("ffplay", env.ffplay, l.t("实时多轨 PCM 音频输出", "Live multi-track PCM audio output")),
                                ("whisper", env.whisper, l.t("本地语音识别转字幕", "Local speech-to-text captions")),
                                ("codex", env.codex, l.t("Codex / ChatGPT AI 剪辑后端", "Codex / ChatGPT AI backend")),
                                ("claude", env.claude, l.t("Claude Code AI 剪辑后端", "Claude Code AI backend")),
                            ] {
                                ui.row().w_fill().items_center().gap(8).children(|ui| {
                                    let col = if ok { cpui::Color::hex(0x10A37F) } else { cpui::Color::hex(0xFF7A6B) };
                                    ui.text(if ok { format!("● {name}") } else { format!("○ {name}") })
                                        .w(96.0)
                                        .text_size(11.5)
                                        .mono()
                                        .text_color(col);
                                    ui.text(desc).text_size(11.0).text_color(p.text_dim_c());
                                });
                            }
                        });
                    }
                }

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
