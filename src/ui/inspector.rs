//! The Inspector: rebuilt with real scrollable `cpui` widgets matching Editroom's
//! `InspectorView.swift` sections (Text, Playback, Transform, Color & LUTs, Transitions, Captions).

use std::f32::consts::TAU;

use cpui::{Color, Rect, Ui};

use crate::i18n::Lang;
use crate::model::{
    ChromaKey, Clip, ClipKind, ClipMask, ClipTransform, LevelsAdjust, Project, Rgba as ModelRgba,
    TextOutline, Transition, TransitionKind, VoiceIsolation, WheelPoint,
};
use crate::theme::Palette;
use crate::ui::library::disc;

/// Actions emitted from Inspector buttons that need App-level dialogs or background tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorAction {
    LoadCustomLut,
    TranscribeClip(crate::model::Uuid),
}

pub struct InspectorOutcome {
    pub changed: bool,
    pub action: Option<InspectorAction>,
}

/// `InspectorView.width` (`InspectorView.swift:6`).
pub const WIDTH: f32 = 320.0;

/// Built-in looks and bundled LUT choices shown in the Color section.
const LOOK_OPTIONS: &[(&str, &str)] = &[
    ("", "None"),
    ("warm-print.cube", "Warm Print (LUT)"),
    ("mono-noir.cube", "Mono Noir (LUT)"),
    ("teal-orange.cube", "Teal & Orange (LUT)"),
];

/// Draws the Inspector panel directly over the selected clip (or sequence captions when nothing
/// is selected). Returns `true` if any project property was modified this frame.
pub fn draw(
    ui: &mut Ui<'_>,
    palette: Palette,
    lang: Lang,
    project: &mut Project,
    selected_clip_id: Option<crate::model::Uuid>,
    track_name: &str,
    clip_name: &str,
    clip_timecode: &str,
    transcribing: bool,
) -> InspectorOutcome {
    let p = palette;
    let l = lang;
    let mut changed = false;
    let mut action = None;

    ui.column()
        .w(WIDTH)
        .h_fill()
        .bg(p.panel_c())
        .gap(0)
        .children(|ui| {
            // Header
            ui.row()
                .w_fill()
                .h(46.0)
                .px(14)
                .gap(8)
                .items_center()
                .children(|ui| {
                    if selected_clip_id.is_some() {
                        ui.text(clip_name)
                            .text_size(13.0)
                            .font_semibold()
                            .truncate()
                            .text_color(p.text_c());
                        ui.spacer();
                        ui.text(format!("{track_name} · {clip_timecode}"))
                            .text_size(10.5)
                            .mono()
                            .text_color(p.text_faint_c());
                    } else {
                        ui.text(l.t("序列属性", "Sequence"))
                            .text_size(13.0)
                            .font_semibold()
                            .text_color(p.text_c());
                        ui.spacer();
                        ui.text(format!(
                            "{}×{} · {:.0} fps",
                            project.width, project.height, project.fps
                        ))
                        .text_size(10.5)
                        .mono()
                        .text_color(p.text_faint_c());
                    }
                });
            ui.separator();

            // Scrollable body
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column().w_fill().p(14).gap(12).children(|ui| {
                    let Some(clip_id) = selected_clip_id else {
                        changed |= draw_sequence_panel(ui, p, l, project);
                        return;
                    };
                    let Some(clip) = project.clip_mut(clip_id) else {
                        changed |= draw_sequence_panel(ui, p, l, project);
                        return;
                    };

                    // 1. TEXT section (only for Text clips)
                    if clip.kind == ClipKind::Text {
                        changed |= draw_text_section(ui, p, l, clip);
                        ui.separator();
                    }

                    // 2. PLAYBACK section (all clips)
                    changed |= draw_playback_section(ui, p, l, clip);
                    ui.separator();

                    // 3. TRANSFORM section (Video, Image, Text — hidden for Audio)
                    if clip.kind != ClipKind::Audio {
                        changed |= draw_transform_section(ui, p, l, clip);
                        ui.separator();
                    }

                    // 4. COLOR, LEVELS, MASK & KEYING (Video & Image only)
                    if matches!(clip.kind, ClipKind::Video | ClipKind::Image) {
                        let (c, lut_act) = draw_color_section(ui, p, l, clip);
                        changed |= c;
                        if lut_act.is_some() {
                            action = lut_act;
                        }
                        ui.separator();
                        changed |= draw_levels_section(ui, p, l, clip);
                        ui.separator();
                        changed |= draw_mask_section(ui, p, l, clip);
                        ui.separator();
                        changed |= draw_effects_section(ui, p, l, clip);
                        ui.separator();
                    }

                    // 5. AUDIO ISOLATION & ONE-CLICK CAPTIONS (Audio & Video)
                    if matches!(clip.kind, ClipKind::Audio | ClipKind::Video) {
                        changed |= draw_voice_section(ui, p, l, clip);
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            let btn = if transcribing {
                                l.t("🎙 正在识别语音生成字幕…", "🎙 Transcribing…")
                            } else {
                                l.t("🎙 一键语音转字幕", "🎙 Generate Captions")
                            };
                            if ui
                                .button(btn)
                                .outline()
                                .small()
                                .w_fill()
                                .disabled(transcribing)
                                .clicked()
                            {
                                action = Some(InspectorAction::TranscribeClip(clip_id));
                            }
                        });
                        ui.separator();
                    }

                    // 6. TRANSITIONS & FADES section (all clips)
                    changed |= draw_transitions_and_fades_section(ui, p, l, clip);
                });
            });
        });

    InspectorOutcome { changed, action }
}

fn section_label(ui: &mut Ui<'_>, p: Palette, title: &str) {
    ui.text(title)
        .text_size(10.5)
        .font_semibold()
        .text_color(p.text_faint_c());
}

fn slider_row(
    ui: &mut Ui<'_>,
    p: Palette,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    step: f64,
    fmt: impl Fn(f64) -> String,
) -> bool {
    let before = *value;
    let formatted = fmt(*value);
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(label)
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.slider(value, range).step(step).w_fill();
        ui.text(formatted)
            .w(52.0)
            .text_size(11.0)
            .mono()
            .text_color(p.text_c());
    });
    (*value - before).abs() > 1e-6
}

fn draw_text_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("标题文字", "TITLE"));
    let before = clip.text.string.clone();
    ui.text_input(&mut clip.text.string)
        .placeholder(l.t("输入标题文字…", "Enter title text…"))
        .small()
        .w_fill();
    if clip.text.string != before {
        changed = true;
    }
    let mut size = clip.text.size;
    if slider_row(ui, p, l.t("字号", "Size"), &mut size, 24.0..=220.0, 2.0, |v| {
        format!("{v:.0} pt")
    }) {
        clip.text.size = size;
        changed = true;
    }
    let bold_before = clip.text.bold;
    ui.switch(&mut clip.text.bold, l.t("粗体", "Bold"));
    if clip.text.bold != bold_before {
        changed = true;
    }
    let mut outline_on = clip.text.outline.as_ref().is_some_and(|o| o.on);
    let out_before = outline_on;
    ui.switch(&mut outline_on, l.t("文字描边", "Outline"));
    if outline_on != out_before {
        clip.text.outline = if outline_on {
            Some(TextOutline {
                on: true,
                color: ModelRgba::BLACK,
                width: 6.0,
            })
        } else {
            None
        };
        changed = true;
    }
    ui.row().w_fill().gap(4).items_center().children(|ui| {
        ui.text(l.t("颜色", "Color"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        for (lbl, rgba) in [
            ("白", ModelRgba::WHITE),
            ("黄", ModelRgba::new(1.0, 0.84, 0.25, 1.0)),
            ("红", ModelRgba::new(1.0, 0.30, 0.26, 1.0)),
            ("青", ModelRgba::new(0.25, 0.88, 0.96, 1.0)),
            ("黑", ModelRgba::BLACK),
        ] {
            if ui.button(lbl).outline().small().clicked() {
                clip.text.color = rgba;
                changed = true;
            }
        }
    });
    changed
}

fn draw_playback_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("播放与音量", "PLAYBACK"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.speed = 1.0;
            clip.gain_db = 0.0;
            changed = true;
        }
    });

    let mut speed = clip.speed;
    if slider_row(ui, p, l.t("速度", "Speed"), &mut speed, 0.25..=4.0, 0.05, |v| {
        format!("{:.0}%", v * 100.0)
    }) {
        let old = clip.speed.max(0.05);
        let new = speed.max(0.05);
        clip.duration = (clip.duration * old / new).max(0.1);
        clip.speed = new;
        changed = true;
    }

    let mut gain = clip.gain_db;
    if slider_row(ui, p, l.t("音量", "Volume"), &mut gain, -60.0..=12.0, 0.5, |v| {
        format!("{v:.1} dB")
    }) {
        clip.gain_db = gain;
        changed = true;
    }

    changed
}

fn draw_transform_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("变换", "TRANSFORM"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.transform = None;
            changed = true;
        }
    });

    let cur = clip.transform.unwrap_or(ClipTransform {
        scale: 1.0,
        ..Default::default()
    });
    let mut scale = if cur.scale > 0.0 { cur.scale } else { 1.0 };
    let mut x_px = cur.x * 1920.0;
    let mut y_px = cur.y * 1080.0;

    let mut touched = false;
    touched |= slider_row(ui, p, l.t("缩放", "Scale"), &mut scale, 0.2..=2.5, 0.01, |v| {
        format!("{:.0}%", v * 100.0)
    });
    touched |= slider_row(ui, p, l.t("位置 X", "Pos X"), &mut x_px, -960.0..=960.0, 2.0, |v| {
        format!("{v:.0}")
    });
    touched |= slider_row(ui, p, l.t("位置 Y", "Pos Y"), &mut y_px, -540.0..=540.0, 2.0, |v| {
        format!("{v:.0}")
    });

    if touched {
        clip.transform = Some(ClipTransform {
            scale,
            x: x_px / 1920.0,
            y: y_px / 1080.0,
            ..cur
        });
        changed = true;
    }
    changed
}

fn draw_color_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    clip: &mut Clip,
) -> (bool, Option<InspectorAction>) {
    let mut changed = false;
    let mut action = None;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("调色与风格", "COLOR"));
        ui.spacer();
        if ui.button(l.t("导入 .cube", "Load .cube")).ghost().small().clicked() {
            action = Some(InspectorAction::LoadCustomLut);
        }
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.grade = None;
            changed = true;
        }
    });

    let mut grade = clip.grade.clone().unwrap_or_default();
    let mut touched = false;

    ui.row().w_fill().gap(8).children(|ui| {
        touched |= color_wheel(ui, p, l.t("阴影", "SHADOWS"), &mut grade.shadows);
        touched |= color_wheel(ui, p, l.t("中间调", "MID"), &mut grade.midtones);
        touched |= color_wheel(ui, p, l.t("高光", "HIGHLIGHTS"), &mut grade.highlights);
    });

    // Look / LUT selector
    let mut look_key = grade.look.clone().unwrap_or_default();
    let look_before = look_key.clone();
    let options: Vec<(String, &str)> = LOOK_OPTIONS
        .iter()
        .map(|(k, label)| ((*k).to_owned(), *label))
        .collect();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("风格 LUT", "Look"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(&mut look_key, &options).small().w_fill();
    });
    if look_key != look_before {
        grade.look = if look_key.is_empty() {
            None
        } else {
            Some(look_key)
        };
        if grade.look.is_some() && grade.look_intensity <= 0.0 {
            grade.look_intensity = 1.0;
        }
        touched = true;
    }

    if grade.look.is_some() {
        touched |= slider_row(
            ui,
            p,
            l.t("强度", "Intensity"),
            &mut grade.look_intensity,
            0.0..=1.0,
            0.02,
            |v| format!("{:.0}%", v * 100.0),
        );
    }

    touched |= slider_row(ui, p, l.t("曝光", "Exposure"), &mut grade.exposure, -2.0..=2.0, 0.05, |v| {
        format!("{v:+.2}")
    });
    touched |= slider_row(ui, p, l.t("对比度", "Contrast"), &mut grade.contrast, -1.0..=1.0, 0.02, |v| {
        format!("{v:+.2}")
    });
    touched |= slider_row(
        ui,
        p,
        l.t("饱和度", "Saturation"),
        &mut grade.saturation,
        -1.0..=1.0,
        0.02,
        |v| format!("{v:+.2}"),
    );
    touched |= slider_row(ui, p, l.t("色温", "Temp"), &mut grade.temperature, -1.0..=1.0, 0.02, |v| {
        format!("{v:+.2}")
    });
    touched |= slider_row(ui, p, l.t("色调", "Tint"), &mut grade.tint, -1.0..=1.0, 0.02, |v| {
        format!("{v:+.2}")
    });

    if touched {
        clip.grade = if grade.is_neutral() {
            None
        } else {
            Some(grade)
        };
        changed = true;
    }
    (changed, action)
}

fn draw_levels_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("色阶", "LEVELS"));
    let mut on = clip.levels.as_ref().is_some_and(|lv| lv.on);
    let before = on;
    ui.switch(&mut on, l.t("启用色阶调整", "Enable Levels"));
    if on != before {
        if on {
            clip.levels = Some(LevelsAdjust {
                on: true,
                black: 0.0,
                white: 255.0,
                midtones: Some(1.0),
            });
        } else if let Some(lv) = clip.levels.as_mut() {
            lv.on = false;
        }
        changed = true;
    }
    if let Some(lv) = clip.levels.as_mut()
        && lv.on
    {
        changed |= slider_row(ui, p, l.t("黑场", "Black"), &mut lv.black, 0.0..=180.0, 1.0, |v| {
            format!("{v:.0}")
        });
        let mut mid = lv.midtones.unwrap_or(1.0);
        if slider_row(ui, p, l.t("灰场", "Mid"), &mut mid, 0.25..=3.0, 0.05, |v| {
            format!("{v:.2}")
        }) {
            lv.midtones = Some(mid);
            changed = true;
        }
        changed |= slider_row(ui, p, l.t("白场", "White"), &mut lv.white, 75.0..=255.0, 1.0, |v| {
            format!("{v:.0}")
        });
    }
    changed
}

fn draw_mask_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("蒙版遮罩", "MASK"));
    let mut on = clip.mask.as_ref().is_some_and(|m| m.on);
    let before = on;
    ui.switch(&mut on, l.t("启用圆角 / 矩形遮罩", "Enable Shape Mask"));
    if on != before {
        if on {
            clip.mask = Some(ClipMask::default());
        } else if let Some(m) = clip.mask.as_mut() {
            m.on = false;
        }
        changed = true;
    }
    if let Some(m) = clip.mask.as_mut()
        && m.on
    {
        changed |= slider_row(ui, p, l.t("宽度", "Width"), &mut m.width, 0.1..=1.0, 0.02, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("高度", "Height"), &mut m.height, 0.1..=1.0, 0.02, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("圆角", "Corners"), &mut m.corners, 0.0..=100.0, 2.0, |v| {
            format!("{v:.0}%")
        });
        changed |= slider_row(ui, p, l.t("羽化", "Feather"), &mut m.feather, 0.0..=100.0, 2.0, |v| {
            format!("{v:.0} px")
        });
        let inv_before = m.keep_outside;
        ui.switch(&mut m.keep_outside, l.t("反转遮罩", "Invert Mask"));
        if m.keep_outside != inv_before {
            changed = true;
        }
    }
    changed
}

fn color_wheel(ui: &mut Ui<'_>, p: Palette, label: &str, point: &mut WheelPoint) -> bool {
    let mut changed = false;
    let cur = *point;
    ui.column().w_fill().gap(4).items_center().children(|ui| {
        let size = 76.0;
        let radius = 32.0;
        let resp = ui.canvas(size, size).paint(move |mut painter| {
            let cx = size * 0.5;
            let cy = size * 0.5;
            // Inner dark well
            disc(&mut painter, (cx, cy), radius, p.well_c());
            // Hue ring (36 smooth segments matching Editroom's color wheel)
            let segs = 36;
            for i in 0..segs {
                let a0 = (i as f32 / segs as f32) * TAU;
                let a1 = ((i + 1) as f32 / segs as f32) * TAU;
                let h = (i as f32 / segs as f32) * 360.0;
                let c = hsv_rgb(h, 0.85, 0.95);
                let p0 = (cx + a0.cos() * radius, cy + a0.sin() * radius);
                let p1 = (cx + a1.cos() * radius, cy + a1.sin() * radius);
                painter.line(p0, p1, 2.2, c);
            }
            // Crosshair center
            painter.rect(Rect::new(cx - 3.0, cy - 0.5, 6.0, 1.0), p.ink_at(0.18));
            painter.rect(Rect::new(cx - 0.5, cy - 3.0, 1.0, 6.0), p.ink_at(0.18));
            // Puck position
            let px = cx + (cur.x as f32).clamp(-1.0, 1.0) * (radius - 6.0);
            let py = cy + (cur.y as f32).clamp(-1.0, 1.0) * (radius - 6.0);
            disc(&mut painter, (px, py), 4.5, p.text_c());
        });

        if resp.double_clicked() {
            *point = WheelPoint::default();
            changed = true;
        } else if (resp.pressed() || (resp.hovered() && ui.input().down))
            && let Some((mx, my)) = ui.pointer()
        {
            let r = resp.rect();
            let dx = ((mx - (r.x + r.w * 0.5)) / (radius - 6.0)) as f64;
            let dy = ((my - (r.y + r.h * 0.5)) / (radius - 6.0)) as f64;
            let len = dx.hypot(dy);
            let (nx, ny) = if len > 1.0 {
                (dx / len, dy / len)
            } else {
                (dx, dy)
            };
            if (nx - point.x).abs() > 1e-3 || (ny - point.y).abs() > 1e-3 {
                point.x = nx;
                point.y = ny;
                changed = true;
            }
        }

        ui.text(label)
            .text_size(9.5)
            .font_semibold()
            .text_color(p.text_faint_c());
    });
    changed
}

fn hsv_rgb(h: f32, s: f32, v: f32) -> Color {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h as i32) / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Color {
        r: r + m,
        g: g + m,
        b: b + m,
        a: 1.0,
    }
}

fn draw_effects_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("绿幕抠像", "KEYING"));
    let mut key_on = clip.green_screen.as_ref().is_some_and(|k| k.on);
    let before = key_on;
    ui.switch(&mut key_on, l.t("启用绿幕 / 蓝幕抠像", "Green / Blue Screen"));
    if key_on != before {
        if key_on {
            let mut k = clip.green_screen.unwrap_or(ChromaKey {
                on: true,
                blue: false,
                threshold: 40.0,
                feather: 10.0,
            });
            k.on = true;
            clip.green_screen = Some(k);
        } else if let Some(k) = clip.green_screen.as_mut() {
            k.on = false;
        }
        changed = true;
    }
    if let Some(k) = clip.green_screen.as_mut()
        && k.on
    {
        changed |= slider_row(ui, p, l.t("阈值", "Threshold"), &mut k.threshold, 5.0..=90.0, 1.0, |v| {
            format!("{v:.0}%")
        });
        changed |= slider_row(ui, p, l.t("羽化", "Feather"), &mut k.feather, 0.0..=50.0, 1.0, |v| {
            format!("{v:.0}%")
        });
    }
    changed
}

fn draw_voice_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("音频增强", "AUDIO ENHANCE"));
    let mut iso_on = clip.voice_isolation.as_ref().is_some_and(|v| v.on);
    let before = iso_on;
    ui.switch(&mut iso_on, l.t("人声隔离降噪", "Voice Isolation (Denoise)"));
    if iso_on != before {
        if iso_on {
            clip.voice_isolation = Some(VoiceIsolation {
                on: true,
                amount: 80.0,
            });
        } else if let Some(v) = clip.voice_isolation.as_mut() {
            v.on = false;
        }
        changed = true;
    }
    if let Some(v) = clip.voice_isolation.as_mut()
        && v.on
    {
        changed |= slider_row(ui, p, l.t("强度", "Amount"), &mut v.amount, 0.0..=100.0, 5.0, |x| {
            format!("{x:.0}%")
        });
    }
    changed
}

fn draw_transitions_and_fades_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("转场与淡入淡出", "TRANSITIONS & FADES"));

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TransChoice {
        None,
        Dissolve,
        DipToBlack,
        Wipe,
    }
    let mut choice = match clip.transition_in.as_ref().map(|t| t.kind) {
        None => TransChoice::None,
        Some(TransitionKind::Dissolve) => TransChoice::Dissolve,
        Some(TransitionKind::DipToBlack) => TransChoice::DipToBlack,
        Some(TransitionKind::Wipe) => TransChoice::Wipe,
    };
    let before = choice;
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("入场转场", "In"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(
            &mut choice,
            &[
                (TransChoice::None, l.t("无", "None")),
                (TransChoice::Dissolve, l.t("交叉叠化", "Cross Dissolve")),
                (TransChoice::DipToBlack, l.t("黑场过渡", "Dip to Black")),
                (TransChoice::Wipe, l.t("擦除", "Wipe")),
            ],
        )
        .small()
        .w_fill();
    });
    if choice != before {
        let dur = clip
            .transition_in
            .as_ref()
            .map(|t| t.duration)
            .unwrap_or(0.5);
        clip.transition_in = match choice {
            TransChoice::None => None,
            TransChoice::Dissolve => Some(Transition {
                kind: TransitionKind::Dissolve,
                duration: dur,
            }),
            TransChoice::DipToBlack => Some(Transition {
                kind: TransitionKind::DipToBlack,
                duration: dur,
            }),
            TransChoice::Wipe => Some(Transition {
                kind: TransitionKind::Wipe,
                duration: dur,
            }),
        };
        changed = true;
    }
    if let Some(t) = clip.transition_in.as_mut() {
        let max_t = (clip.duration * 0.5).clamp(0.2, 3.0);
        changed |= slider_row(ui, p, l.t("时长", "Duration"), &mut t.duration, 0.1..=max_t, 0.05, |v| {
            format!("{v:.2}s")
        });
    }

    let max_fade = (clip.duration * 0.5).clamp(0.5, 5.0);
    let mut fade_in = clip.fade_in;
    if slider_row(ui, p, l.t("淡入", "Fade In"), &mut fade_in, 0.0..=max_fade, 0.05, |v| {
        format!("{v:.2}s")
    }) {
        clip.fade_in = fade_in;
        changed = true;
    }
    let mut fade_out = clip.fade_out;
    if slider_row(ui, p, l.t("淡出", "Fade Out"), &mut fade_out, 0.0..=max_fade, 0.05, |v| {
        format!("{v:.2}s")
    }) {
        clip.fade_out = fade_out;
        changed = true;
    }
    changed
}

fn draw_sequence_panel(ui: &mut Ui<'_>, p: Palette, l: Lang, project: &mut Project) -> bool {
    let mut changed = false;
    ui.text(l.t(
        "在时间轴选中任意片段即可调节播放速度、音量、变换、色轮调色、抠像与转场。",
        "Select a clip on the timeline to edit its playback, transform, color grade, and fades.",
    ))
    .text_size(11.5)
    .text_color(p.text_dim_c());

    if let Some(track) = project.captions.as_mut() {
        ui.separator();
        section_label(ui, p, l.t("字幕样式", "CAPTIONS"));
        let style = &mut track.style;
        changed |= slider_row(ui, p, l.t("字号", "Size"), &mut style.size, 28.0..=140.0, 2.0, |v| {
            format!("{v:.0}")
        });
        let mut y_pct = style.y * 100.0;
        if slider_row(ui, p, l.t("位置", "Position"), &mut y_pct, 10.0..=95.0, 1.0, |v| {
            format!("{v:.0}%")
        }) {
            style.y = y_pct / 100.0;
            changed = true;
        }
        let hl_before = style.highlight;
        ui.switch(&mut style.highlight, l.t("逐词高亮", "Word Highlight"));
        if style.highlight != hl_before {
            changed = true;
        }
        let out_before = style.outline;
        ui.switch(&mut style.outline, l.t("文字描边", "Text Outline"));
        if style.outline != out_before {
            changed = true;
        }
    }

    changed
}

/// Kept for type compatibility with callers that inspect caption colours.
#[allow(dead_code)]
pub struct Captions {
    pub size: f64,
    pub y: f64,
    pub highlight: bool,
    pub text: Color,
    pub highlight_colour: Color,
    pub outline: bool,
}
