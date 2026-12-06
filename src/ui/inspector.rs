//! The Inspector: rebuilt with real scrollable `cpui` widgets matching Editroom's
//! `InspectorView.swift` sections (Text, Playback, Transform, Color & LUTs, Transitions, Captions).

use std::f32::consts::TAU;

use cpui::{Color, Key, Rect, Ui};

use crate::i18n::Lang;
use crate::model::{
    AxisMove, ChromaKey, Clip, ClipKind, ClipTransform, FadeCurve, HueRange, Project,
    Rgba as ModelRgba, SpeedRamp, TextOutline, TextShadow, Transition, TransitionKind,
    VoiceIsolation, WheelPoint, ZoomMode, ZoomMove,
};
use crate::theme::Palette;
use crate::ui::library::disc;

/// Actions emitted from Inspector buttons that need App-level dialogs or background tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorAction {
    LoadCustomLut,
    TranscribeClip(crate::model::Uuid),
    AutoCaptionAll,
    RemoveClipCaptions(crate::model::Uuid),
    RemoveCaptionTrack,
    BalanceLevels,
}

pub struct InspectorOutcome {
    pub changed: bool,
    pub action: Option<InspectorAction>,
    pub caption: Option<CaptionField>,
}

pub struct CaptionField {
    pub focused: bool,
    pub apply: bool,
    pub cancel: bool,
}

/// `InspectorView.width` (`InspectorView.swift:6`).
pub const WIDTH: f32 = 320.0;

/// Built-in looks and bundled LUT choices shown in the Color section (`ColorGrade.swift`).
const LOOK_OPTIONS: &[(&str, &str)] = &[
    ("", "None"),
    ("Warm film", "Warm Film"),
    ("Golden hour", "Golden Hour"),
    ("Film print", "Film Print"),
    ("Teal and orange", "Teal & Orange"),
    ("Pastel", "Pastel"),
    ("Bleach bypass", "Bleach Bypass"),
    ("Mono", "Mono"),
    ("Cool night", "Cool Night"),
    ("Faded", "Faded"),
    ("warm-print.cube", "Warm Print (.cube)"),
    ("mono-noir.cube", "Mono Noir (.cube)"),
    ("teal-orange.cube", "Teal & Orange (.cube)"),
];

/// Sequence frame presets (`InspectorView.swift:190-207`).
const FRAME_PRESETS: &[(&str, i64, i64)] = &[
    ("4K UHD 16:9 (3840×2160)", 3840, 2160),
    ("1440p QHD 16:9 (2560×1440)", 2560, 1440),
    ("1080p HD 16:9 (1920×1080)", 1920, 1080),
    ("720p HD 16:9 (1280×720)", 1280, 720),
    ("9:16 竖屏 / Vertical (1080×1920)", 1080, 1920),
    ("9:16 4K 竖屏 / Vertical 4K (2160×3840)", 2160, 3840),
    ("3:4 小红书竖屏 / Portrait (1080×1440)", 1080, 1440),
    ("4:3 经典横屏 / Classic (1440×1080)", 1440, 1080),
    ("4:5 信息流竖屏 / Feed (1080×1350)", 1080, 1350),
    ("1:1 正方形 / Square (1080×1080)", 1080, 1080),
];

/// Draws the Inspector panel directly over the selected clips (supporting linked V+A pairs and
/// multi-selection) or sequence/caption settings when nothing is selected.
pub fn draw(
    ui: &mut Ui<'_>,
    palette: Palette,
    lang: Lang,
    project: &mut Project,
    selected_clip_ids: &[crate::model::Uuid],
    selected_caption_text: Option<&mut String>,
    hsl_band: &mut HueRange,
    luma_hist: Option<&[f32; 64]>,
    track_name: &str,
    clip_name: &str,
    clip_timecode: &str,
    transcribing: bool,
) -> InspectorOutcome {
    let p = palette;
    let l = lang;
    let mut changed = false;
    let mut action = None;
    let mut caption = None;
    let mut playback = None;

    // Expand linked unlocked clips so clicking either video or audio of a linked pair edits both,
    // while counting logical clip groups for the multi-select header ("N clips").
    let unlocked_ids: Vec<crate::model::Uuid> = selected_clip_ids
        .iter()
        .copied()
        .filter(|id| {
            project
                .clip(*id)
                .is_some_and(|c| !project.is_locked(c.track_id))
        })
        .collect();
    let logical_count = {
        let mut links = Vec::new();
        let mut count = 0usize;
        for &id in selected_clip_ids {
            if let Some(c) = project.clip(id) {
                if let Some(lid) = c.link_id {
                    if !links.contains(&lid) {
                        links.push(lid);
                        count += 1;
                    }
                } else {
                    count += 1;
                }
            }
        }
        count
    };
    let primary_id = selected_clip_ids
        .iter()
        .copied()
        .find(|id| {
            project
                .clip(*id)
                .is_some_and(|c| c.kind != ClipKind::Audio)
        })
        .or_else(|| selected_clip_ids.first().copied());
    let has_audio_sel = unlocked_ids
        .iter()
        .chain(selected_clip_ids.iter())
        .any(|id| {
            crate::model::edit::linked_unlocked(project, &[*id])
                .into_iter()
                .any(|lid| {
                    project
                        .clip(lid)
                        .is_some_and(|c| matches!(c.kind, ClipKind::Audio | ClipKind::Video))
                })
        });
    let primary_before = primary_id.and_then(|id| project.clip(id).cloned());
    // Capture audio track ducking info before borrowing the primary clip mutably.
    let audio_track_opts: Vec<(String, String)> = project
        .audio_tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.to_string(), format!("A{}", i + 1)))
        .collect();
    let mut duck_edit: Option<(crate::model::Uuid, Option<crate::model::Uuid>, f64)> = None;
    let mut voice_edit: Option<(crate::model::Uuid, Option<VoiceIsolation>)> = None;
    let mut out_transition_edit: Option<(crate::model::Uuid, Option<Transition>)> = None;
    let touching_next_clip = primary_id.and_then(|pid| {
        let cur = project.clip(pid)?;
        project
            .clips
            .iter()
            .find(|other| {
                other.id != pid
                    && other.track_id == cur.track_id
                    && (other.start - cur.end()).abs() <= 0.08
                    && !project.is_locked(other.track_id)
            })
            .map(|c| (c.id, c.duration, c.transition_in.clone()))
    });
    let project_width = project.width.max(1) as f64;
    let project_height = project.height.max(1) as f64;
    let linked_audio_id = primary_id.and_then(|pid| {
        crate::model::edit::linked_unlocked(project, &[pid])
            .into_iter()
            .find(|id| project.clip(*id).is_some_and(|clip| clip.kind == ClipKind::Audio))
    });
    let clip_audio_track_info = linked_audio_id
        .and_then(|aid| project.clip(aid))
        .and_then(|c| {
            project
                .track(c.track_id)
                .map(|t| (t.id, t.duck_under, t.duck_db))
        });
    let initial_voice_iso = linked_audio_id
        .or(primary_id)
        .and_then(|id| project.clip(id))
        .and_then(|c| c.voice_isolation);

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
                    if logical_count > 1 {
                        let title = if l.is_zh() {
                            format!("已选 {logical_count} 个片段")
                        } else {
                            format!("{logical_count} clips")
                        };
                        ui.text(title)
                            .text_size(13.0)
                            .font_semibold()
                            .truncate()
                            .text_color(p.text_c());
                        ui.spacer();
                        ui.text(l.t("批量编辑", "Batch"))
                            .text_size(10.5)
                            .mono()
                            .text_color(p.text_faint_c());
                    } else if primary_id.is_some() {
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
                    } else if selected_caption_text.is_some() {
                        ui.text(l.t("字幕编辑", "Caption"))
                            .text_size(13.0)
                            .font_semibold()
                            .text_color(p.text_c());
                        ui.spacer();
                        ui.text(l.t("字幕轨", "Captions"))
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
                    let Some(clip_id) = primary_id else {
                        let (c, seq_act) = draw_sequence_panel(
                            ui, p, l, project, selected_caption_text, &mut caption, transcribing,
                        );
                        changed |= c;
                        if seq_act.is_some() {
                            action = seq_act;
                        }
                        return;
                    };
                    let volume_id = crate::model::edit::linked_unlocked(project, &[clip_id])
                        .into_iter()
                        .find(|id| project.clip(*id).is_some_and(|clip| clip.kind == ClipKind::Audio))
                        .unwrap_or(clip_id);
                    let volume = project.clip(volume_id).map(|clip| clip.gain_db).unwrap_or(0.0);
                    let is_captioned = project
                        .clip(volume_id)
                        .and_then(|c| c.captioned)
                        .unwrap_or(false)
                        || project
                            .clip(clip_id)
                            .and_then(|c| c.captioned)
                            .unwrap_or(false);
                    let Some(clip) = project.clip_mut(clip_id) else {
                        let (c, seq_act) = draw_sequence_panel(
                            ui, p, l, project, selected_caption_text, &mut caption, transcribing,
                        );
                        changed |= c;
                        if seq_act.is_some() {
                            action = seq_act;
                        }
                        return;
                    };

                    // 1. TEXT or SOLID section
                    if clip.kind == ClipKind::Text {
                        changed |= draw_text_section(ui, p, l, clip);
                        ui.separator();
                    } else if clip.kind == ClipKind::Solid {
                        changed |= draw_solid_section(ui, p, l, clip);
                        ui.separator();
                    }

                    // 2. PLAYBACK section (all clips)
                    playback = Some((clip_id, volume_id, draw_playback_section(ui, p, l, clip, volume)));
                    ui.separator();

                    // 3. TRANSFORM section (Video, Image, Solid — hidden for Audio and Text,
                    // since Text uses its own Anchor X/Y + direct viewer positioning).
                    if matches!(clip.kind, ClipKind::Video | ClipKind::Image | ClipKind::Solid) {
                        changed |= draw_transform_section(ui, p, l, clip, project_width, project_height);
                        ui.separator();
                    }

                    // 4. COLOR, HSL, LEVELS, MASK & KEYING (Video & Image; Mask also on Solid)
                    if matches!(clip.kind, ClipKind::Video | ClipKind::Image) {
                        let (c, lut_act) = draw_color_section(ui, p, l, clip);
                        changed |= c;
                        if lut_act.is_some() {
                            action = lut_act;
                        }
                        ui.separator();
                        changed |= draw_hsl_section(ui, p, l, clip, hsl_band);
                        ui.separator();
                        changed |= draw_levels_section(ui, p, l, clip, luma_hist);
                        ui.separator();
                        changed |= draw_mask_section(ui, p, l, clip);
                        ui.separator();
                        changed |= draw_drop_shadow_section(ui, p, l, clip);
                        ui.separator();
                        changed |= draw_effects_section(ui, p, l, clip);
                        ui.separator();
                    } else if clip.kind == ClipKind::Solid {
                        changed |= draw_mask_section(ui, p, l, clip);
                        ui.separator();
                        changed |= draw_drop_shadow_section(ui, p, l, clip);
                        ui.separator();
                    }

                    // 5. AUDIO ISOLATION, TRACK DUCKING, BALANCE LEVELS & ONE-CLICK CAPTIONS
                    if has_audio_sel && matches!(clip.kind, ClipKind::Audio | ClipKind::Video) {
                        let mut iso = initial_voice_iso;
                        if draw_voice_section(ui, p, l, &mut iso) {
                            voice_edit = Some((volume_id, iso));
                            changed = true;
                        }
                        if ui
                            .button(l.t("⚖ 一键均衡音频音量", "⚖ Even Out Audio Levels"))
                            .outline()
                            .small()
                            .w_fill()
                            .clicked()
                        {
                            action = Some(InspectorAction::BalanceLevels);
                        }
                        if let Some((tid, duck_under, duck_db)) = clip_audio_track_info
                            && audio_track_opts.len() > 1
                        {
                            if let Some((new_under, new_db)) =
                                draw_ducking_section(ui, p, l, tid, duck_under, duck_db, &audio_track_opts)
                            {
                                duck_edit = Some((tid, new_under, new_db));
                            }
                        }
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
                                action = Some(InspectorAction::TranscribeClip(volume_id));
                            }
                        });
                        if is_captioned
                            && ui
                                .button(l.t("移除该片段字幕", "Remove Clip Captions"))
                                .ghost()
                                .small()
                                .w_fill()
                                .clicked()
                        {
                            action = Some(InspectorAction::RemoveClipCaptions(volume_id));
                        }
                        ui.separator();
                    }

                    // 6. TRANSITIONS (In & Out) & FADES section (all clips)
                    let (tf_changed, next_tr) = draw_transitions_and_fades_section(
                        ui,
                        p,
                        l,
                        clip,
                        touching_next_clip.as_ref().map(|(_, d, tr)| (*d, tr.as_ref())),
                    );
                    changed |= tf_changed;
                    if let (Some((next_id, _, _)), Some(updated_tr)) = (&touching_next_clip, next_tr) {
                        out_transition_edit = Some((*next_id, updated_tr));
                        changed = true;
                    }
                });
            });
        });

    // Propagate primary clip property edits to all other selected unlocked clips in batch mode.
    if changed
        && let (Some(pid), Some(before)) = (primary_id, primary_before)
        && let Some(after) = project.clip(pid).cloned()
    {
        let batch_ids = crate::model::edit::linked_unlocked(project, &unlocked_ids);
        for id in batch_ids {
            if id == pid {
                continue;
            }
            if let Some(other) = project.clip_mut(id) {
                if other.kind != ClipKind::Audio {
                    if after.transform != before.transform {
                        other.transform = after.transform;
                    }
                    if matches!(other.kind, ClipKind::Video | ClipKind::Image) {
                        if after.grade != before.grade {
                            other.grade = after.grade.clone();
                        }
                        if after.hue_saturation != before.hue_saturation {
                            other.hue_saturation = after.hue_saturation.clone();
                        }
                        if after.levels != before.levels {
                            other.levels = after.levels;
                        }
                        if after.mask != before.mask {
                            other.mask = after.mask;
                        }
                        if after.drop_shadow != before.drop_shadow {
                            other.drop_shadow = after.drop_shadow;
                        }
                        if after.green_screen != before.green_screen {
                            other.green_screen = after.green_screen;
                        }
                    }
                    if other.kind == ClipKind::Text && after.kind == ClipKind::Text && after.text != before.text {
                        other.text = after.text.clone();
                    }
                }
                if matches!(other.kind, ClipKind::Audio | ClipKind::Video)
                    && after.voice_isolation != before.voice_isolation
                {
                    other.voice_isolation = after.voice_isolation;
                }
                if after.transition_in != before.transition_in {
                    other.transition_in = after.transition_in.clone();
                }
                if (after.fade_in - before.fade_in).abs() > 1e-6 {
                    other.fade_in = after.fade_in.min(other.duration);
                }
                if (after.fade_out - before.fade_out).abs() > 1e-6 {
                    other.fade_out = after.fade_out.min(other.duration);
                }
                if after.fade_in_curve != before.fade_in_curve {
                    other.fade_in_curve = after.fade_in_curve;
                }
                if after.fade_out_curve != before.fade_out_curve {
                    other.fade_out_curve = after.fade_out_curve;
                }
                if other.kind == ClipKind::Solid && after.kind == ClipKind::Solid && after.color != before.color {
                    other.color = after.color;
                }
            }
        }
    }

    if let Some((next_id, updated_tr)) = out_transition_edit {
        if let Some(c) = project.clip_mut(next_id) {
            c.transition_in = updated_tr;
        }
    }

    if let Some((target_audio, iso)) = voice_edit {
        let mut applied_any = false;
        let targets = crate::model::edit::linked_unlocked(project, &unlocked_ids);
        for id in targets {
            if let Some(c) = project.clip_mut(id)
                && c.kind == ClipKind::Audio
            {
                c.voice_isolation = iso;
                applied_any = true;
            }
        }
        if !applied_any && let Some(c) = project.clip_mut(target_audio) {
            c.voice_isolation = iso;
        }
    }

    if let Some((tid, new_under, new_db)) = duck_edit {
        if let Some(track) = project.audio_tracks.iter_mut().find(|t| t.id == tid) {
            track.duck_under = new_under;
            track.duck_db = new_db;
            changed = true;
        }
    }

    if let Some((clip_id, volume_id, playback)) = playback {
        let targets: Vec<crate::model::Uuid> = if unlocked_ids.is_empty() {
            vec![clip_id]
        } else {
            unlocked_ids.clone()
        };
        if playback.reset {
            for &id in &targets {
                crate::model::edit::reset_playback(project, id);
            }
            changed = true;
        } else if let Some(ramp_change) = playback.ramp {
            let expanded = crate::model::edit::linked_unlocked(project, &targets);
            crate::mcp::retime::retime(project, &expanded, |edited| {
                edited.ramp = ramp_change;
            });
            changed = true;
        } else if let Some(speed) = playback.speed {
            crate::model::edit::set_speed(project, &targets, speed);
            changed = true;
        }
        if let Some(gain) = playback.gain {
            let expanded = crate::model::edit::linked_unlocked(project, &targets);
            let mut applied_audio = false;
            for &id in &expanded {
                if let Some(clip) = project.clip_mut(id)
                    && clip.kind == ClipKind::Audio
                {
                    clip.gain_db = gain;
                    applied_audio = true;
                }
            }
            if !applied_audio
                && let Some(track) = project.clip(volume_id).map(|clip| clip.track_id)
                && !project.is_locked(track)
                && let Some(clip) = project.clip_mut(volume_id)
            {
                clip.gain_db = gain;
            }
            changed = true;
        }
    }
    InspectorOutcome { changed, action, caption }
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
        .placeholder(l.t("输入标题文字（支持换行）…", "Enter title text (multiline)…"))
        .multiline(3)
        .small()
        .w_fill();
    if clip.text.string != before {
        changed = true;
    }
    // System font family selector (`A5`).
    let mut font_key = clip.text.font_name.clone();
    let font_before = font_key.clone();
    let font_opts = [
        (String::new(), l.t("微软雅黑（默认）", "Microsoft YaHei (Default)")),
        ("SimHei".to_owned(), l.t("黑体 (SimHei)", "SimHei")),
        ("SimSun".to_owned(), l.t("宋体 (SimSun)", "SimSun")),
        ("KaiTi".to_owned(), l.t("楷体 (KaiTi)", "KaiTi")),
        ("Arial".to_owned(), "Arial"),
        ("Georgia".to_owned(), "Georgia"),
        ("Consolas".to_owned(), "Consolas (Mono)"),
        ("Impact".to_owned(), "Impact"),
    ];
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("字体", "Font"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(&mut font_key, &font_opts).small().w_fill();
    });
    if font_key != font_before {
        clip.text.font_name = font_key;
        changed = true;
    }
    let mut size = clip.text.size;
    if slider_row(ui, p, l.t("字号", "Size"), &mut size, 12.0..=600.0, 2.0, |v| {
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
        if outline_on {
            let mut o = clip.text.outline.unwrap_or(TextOutline {
                on: true,
                color: ModelRgba::BLACK,
                width: 6.0,
            });
            o.on = true;
            clip.text.outline = Some(o);
        } else if let Some(o) = clip.text.outline.as_mut() {
            o.on = false;
        }
        changed = true;
    }
    if let Some(out) = clip.text.outline.as_mut()
        && out.on
    {
        changed |= slider_row(ui, p, l.t("描边粗细", "Width"), &mut out.width, 1.0..=40.0, 1.0, |v| {
            format!("{v:.0} px")
        });
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(l.t("描边色", "Outline"))
                .w(68.0)
                .text_size(11.0)
                .text_color(p.text_dim_c());
            for (lbl, rgba) in [
                ("黑", ModelRgba::BLACK),
                ("白", ModelRgba::WHITE),
                ("红", ModelRgba::new(0.88, 0.18, 0.16, 1.0)),
                ("蓝", ModelRgba::new(0.12, 0.32, 0.72, 1.0)),
            ] {
                if ui.button(lbl).outline().small().clicked() {
                    out.color = rgba;
                    changed = true;
                }
            }
        });
    }
    let mut shadow_on = clip.text.shadow.as_ref().is_some_and(|s| s.on);
    let sh_before = shadow_on;
    ui.switch(&mut shadow_on, l.t("文字阴影", "Shadow"));
    if shadow_on != sh_before {
        if shadow_on {
            let mut s = clip.text.shadow.unwrap_or(TextShadow {
                on: true,
                color: ModelRgba::BLACK,
                opacity: 0.6,
                blur: 14.0,
                distance: 5.0,
            });
            s.on = true;
            clip.text.shadow = Some(s);
        } else if let Some(s) = clip.text.shadow.as_mut() {
            s.on = false;
        }
        changed = true;
    }
    if let Some(sh) = clip.text.shadow.as_mut()
        && sh.on
    {
        changed |= slider_row(ui, p, l.t("阴影浓淡", "Opacity"), &mut sh.opacity, 0.0..=1.0, 0.05, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("阴影模糊", "Blur"), &mut sh.blur, 0.0..=60.0, 1.0, |v| {
            format!("{v:.0} px")
        });
        changed |= slider_row(ui, p, l.t("阴影距离", "Distance"), &mut sh.distance, 0.0..=60.0, 1.0, |v| {
            format!("{v:.0} px")
        });
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(l.t("阴影色", "Color"))
                .w(68.0)
                .text_size(11.0)
                .text_color(p.text_dim_c());
            for (lbl, rgba) in [
                ("黑", ModelRgba::BLACK),
                ("深蓝", ModelRgba::new(0.06, 0.12, 0.28, 1.0)),
                ("暖棕", ModelRgba::new(0.28, 0.14, 0.06, 1.0)),
            ] {
                if ui.button(lbl).outline().small().clicked() {
                    sh.color = rgba;
                    changed = true;
                }
            }
        });
    }
    let mut tx_pct = clip.text.x * 100.0;
    if slider_row(ui, p, l.t("水平锚点", "Anchor X"), &mut tx_pct, 5.0..=95.0, 1.0, |v| {
        format!("{v:.0}%")
    }) {
        clip.text.x = tx_pct / 100.0;
        changed = true;
    }
    let mut ty_pct = clip.text.y * 100.0;
    if slider_row(ui, p, l.t("垂直锚点", "Anchor Y"), &mut ty_pct, 5.0..=95.0, 1.0, |v| {
        format!("{v:.0}%")
    }) {
        clip.text.y = ty_pct / 100.0;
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

#[derive(Default)]
struct PlaybackChange {
    speed: Option<f64>,
    gain: Option<f64>,
    ramp: Option<Option<SpeedRamp>>,
    reset: bool,
}

fn draw_playback_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &Clip, volume: f64)
    -> PlaybackChange
{
    let mut change = PlaybackChange::default();
    let is_modified = (clip.speed - 1.0).abs() > 1e-4 || volume.abs() > 1e-4 || clip.ramp.is_some();
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("播放与音量", "PLAYBACK"));
        ui.spacer();
        if ui
            .button(l.t("重置", "Reset"))
            .ghost()
            .small()
            .disabled(!is_modified)
            .clicked()
        {
            change.reset = true;
        }
    });

    let mut speed = clip.speed;
    if clip.plays_source() && slider_row(ui, p, l.t("速度", "Speed"), &mut speed, 0.05..=8.0, 0.05, |v| {
        format!("{:.0}%", v * 100.0)
    }) {
        change.speed = Some(speed);
    }

    // Speed Ramp curve controls (`IN-021`).
    if clip.plays_source() {
        let mut ramp_on = clip.ramp.is_some();
        let ramp_before = ramp_on;
        ui.switch(&mut ramp_on, l.t("变速曲线 (Speed Ramp)", "Speed Ramp"));
        if ramp_on != ramp_before {
            if ramp_on {
                let s0 = clip.source_start;
                let footage = (clip.duration * clip.speed).max(0.5);
                let ease = (footage * 0.25).clamp(0.1, 1.5);
                change.ramp = Some(Some(SpeedRamp {
                    in_from: s0,
                    in_to: (s0 + ease).min(s0 + footage * 0.45),
                    out_from: (s0 + footage - ease).max(s0 + footage * 0.55),
                    out_to: s0 + footage,
                    start_speed: 1.0,
                    end_speed: 1.0,
                }));
            } else {
                change.ramp = Some(None);
            }
        }
        if let Some(mut r) = clip.ramp {
            let mut rtouched = false;
            // Interactive Speed Ramp curve canvas (`InspectorView.swift:2553-2937`).
            let span = (r.out_to - r.in_from).max(0.05);
            let f_in_to = ((r.in_to - r.in_from) / span).clamp(0.02, 0.96) as f32;
            let f_out_from =
                ((r.out_from - r.in_from) / span).clamp(f64::from(f_in_to) + 0.02, 0.98) as f32;
            let mid_spd = clip.speed;
            let s_start = r.start_speed;
            let s_end = r.end_speed;
            let graph_resp = ui.canvas(cpui::Sizing::FILL, 56.0).paint(move |painter| {
                let (w, h) = painter.size();
                painter.rounded(Rect::new(0.0, 0.0, w, h), 6.0, p.well_c());
                let spd_y = |s: f64| -> f32 {
                    let norm = ((s.clamp(0.1, 4.0).ln() - 0.1_f64.ln())
                        / (4.0_f64.ln() - 0.1_f64.ln())) as f32;
                    h - 7.0 - norm.clamp(0.0, 1.0) * (h - 14.0)
                };
                // 100% speed reference line
                let y100 = spd_y(1.0);
                let mut x = 6.0;
                while x < w - 6.0 {
                    painter.rect(Rect::new(x, y100, 4.0, 1.0), p.ink_at(0.18));
                    x += 8.0;
                }
                let x0 = 6.0;
                let x1 = 6.0 + f_in_to * (w - 12.0);
                let x2 = 6.0 + f_out_from * (w - 12.0);
                let x3 = w - 6.0;
                let y0 = spd_y(s_start);
                let ym = spd_y(mid_spd);
                let y3 = spd_y(s_end);
                let accent = p.accent_c();
                painter.line((x0, y0), (x1, ym), 2.0, accent);
                painter.line((x1, ym), (x2, ym), 2.0, accent);
                painter.line((x2, ym), (x3, y3), 2.0, accent);
                disc(painter, (x1, ym), 4.0, p.text_c());
                disc(painter, (x2, ym), 4.0, p.text_c());
            });
            if (graph_resp.pressed() || (graph_resp.hovered() && ui.input().down))
                && let Some((px, _)) = ui.pointer()
            {
                let gr = graph_resp.rect();
                let frac = ((px - gr.x - 6.0) / (gr.w - 12.0).max(1.0)).clamp(0.05, 0.95) as f64;
                if (frac - f64::from(f_in_to)).abs() <= (frac - f64::from(f_out_from)).abs() {
                    r.in_to = (r.in_from + frac * span).min(r.out_from - 0.05);
                } else {
                    r.out_from = (r.in_from + frac * span).max(r.in_to + 0.05);
                }
                rtouched = true;
            }
            rtouched |= slider_row(ui, p, l.t("起始速度", "Start Spd"), &mut r.start_speed, 0.1..=4.0, 0.05, |v| {
                format!("{:.0}%", v * 100.0)
            });
            rtouched |= slider_row(ui, p, l.t("结束速度", "End Spd"), &mut r.end_speed, 0.1..=4.0, 0.05, |v| {
                format!("{:.0}%", v * 100.0)
            });
            let mut ease_in = (r.in_to - r.in_from).max(0.05);
            let max_ease = ((r.out_to - r.in_from) * 0.45).max(0.1);
            if slider_row(ui, p, l.t("缓入时长", "Ease In"), &mut ease_in, 0.05..=max_ease, 0.05, |v| {
                format!("{v:.2}s")
            }) {
                r.in_to = (r.in_from + ease_in).min(r.out_from);
                rtouched = true;
            }
            let mut ease_out = (r.out_to - r.out_from).max(0.05);
            if slider_row(ui, p, l.t("缓出时长", "Ease Out"), &mut ease_out, 0.05..=max_ease, 0.05, |v| {
                format!("{v:.2}s")
            }) {
                r.out_from = (r.out_to - ease_out).max(r.in_to);
                rtouched = true;
            }
            if rtouched {
                change.ramp = Some(Some(r));
            }
        }
    }

    let mut gain = volume;
    if slider_row(ui, p, l.t("音量", "Volume"), &mut gain, -60.0..=12.0, 0.5, |v| {
        format!("{v:.1} dB")
    }) {
        change.gain = Some(gain);
    }

    change
}

fn draw_transform_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    clip: &mut Clip,
    project_width: f64,
    project_height: f64,
) -> bool {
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
    let mut x_px = cur.x * project_width;
    let mut y_px = cur.y * project_height;
    let max_x = project_width.max(320.0);
    let max_y = project_height.max(320.0);

    let mut touched = false;
    touched |= slider_row(ui, p, l.t("缩放", "Scale"), &mut scale, 0.05..=10.0, 0.02, |v| {
        format!("{:.0}%", v * 100.0)
    });
    touched |= slider_row(ui, p, l.t("位置 X", "Pos X"), &mut x_px, -max_x..=max_x, 2.0, |v| {
        format!("{v:.0}")
    });
    touched |= slider_row(ui, p, l.t("位置 Y", "Pos Y"), &mut y_px, -max_y..=max_y, 2.0, |v| {
        format!("{v:.0}")
    });

    let mut zoom = cur.zoom;
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ZoomChoice {
        Off,
        In,
        Out,
        InOut,
    }
    let mut zc = match zoom.map(|z| z.mode) {
        None => ZoomChoice::Off,
        Some(ZoomMode::ZoomIn) => ZoomChoice::In,
        Some(ZoomMode::ZoomOut) => ZoomChoice::Out,
        Some(ZoomMode::InOut) => ZoomChoice::InOut,
    };
    let zc_before = zc;
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("缩放动画", "Zoom Move"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(
            &mut zc,
            &[
                (ZoomChoice::Off, l.t("关闭", "Off")),
                (ZoomChoice::In, l.t("缓慢推近 (Zoom In)", "Zoom In")),
                (ZoomChoice::Out, l.t("缓慢拉远 (Zoom Out)", "Zoom Out")),
                (ZoomChoice::InOut, l.t("推近再拉回 (In & Out)", "In & Out")),
            ],
        )
        .small()
        .w_fill();
    });
    if zc != zc_before {
        let len = clip.duration.max(0.5);
        let span = (len * 0.25).clamp(0.4, 2.0).min(len * 0.5);
        zoom = match zc {
            ZoomChoice::Off => None,
            ZoomChoice::In => {
                if scale <= 1.01 {
                    scale = 1.2;
                }
                Some(ZoomMove {
                    mode: ZoomMode::ZoomIn,
                    from: Some(1.0),
                    p1: 0.0,
                    p2: span,
                    p3: len,
                    p4: len,
                    smooth: true,
                })
            }
            ZoomChoice::Out => {
                if scale <= 1.01 {
                    scale = 1.2;
                }
                Some(ZoomMove {
                    mode: ZoomMode::ZoomOut,
                    from: Some(1.0),
                    p1: 0.0,
                    p2: 0.0,
                    p3: (len - span).max(0.0),
                    p4: len,
                    smooth: true,
                })
            }
            ZoomChoice::InOut => {
                if scale <= 1.01 {
                    scale = 1.2;
                }
                Some(ZoomMove {
                    mode: ZoomMode::InOut,
                    from: Some(1.0),
                    p1: 0.0,
                    p2: span,
                    p3: (len - span).max(span),
                    p4: len,
                    smooth: true,
                })
            }
        };
        touched = true;
    }
    if let Some(mut z) = zoom {
        // Live ZoomMove curve preview graph (`InspectorView.swift:2942-3258`).
        let z_dur = clip.duration.max(0.1);
        let z_copy = z;
        let z_to = scale;
        ui.canvas(cpui::Sizing::FILL, 42.0).paint(move |painter| {
            let (w, h) = painter.size();
            painter.rounded(Rect::new(0.0, 0.0, w, h), 6.0, p.well_c());
            let from_s = z_copy.from.unwrap_or(1.0).clamp(0.2, 4.0);
            let lo = from_s.min(z_to).min(1.0) * 0.9;
            let hi = from_s.max(z_to).max(1.2) * 1.1;
            let sy = |s: f64| -> f32 {
                let n = ((s - lo) / (hi - lo).max(0.05)).clamp(0.0, 1.0) as f32;
                h - 5.0 - n * (h - 10.0)
            };
            let y1 = sy(1.0);
            painter.rect(Rect::new(6.0, y1, (w - 12.0).max(0.0), 1.0), p.ink_at(0.14));
            let tr = ClipTransform {
                scale: z_to,
                zoom: Some(z_copy),
                ..Default::default()
            };
            let steps = 28usize;
            let mut prev: Option<(f32, f32)> = None;
            for i in 0..=steps {
                let f = i as f64 / steps as f64;
                let (sc, _, _) = tr.at(f * z_dur);
                let pt = (6.0 + f as f32 * (w - 12.0), sy(sc));
                if let Some(a) = prev {
                    painter.line(a, pt, 1.8, p.accent_c());
                }
                prev = Some(pt);
            }
        });
        let mut from_s = z.from.unwrap_or(1.0);
        if slider_row(ui, p, l.t("起始缩放", "From"), &mut from_s, 0.5..=2.5, 0.02, |v| {
            format!("{:.0}%", v * 100.0)
        }) {
            z.from = Some(from_s);
            touched = true;
        }
        let sm_before = z.smooth;
        ui.switch(&mut z.smooth, l.t("平滑缓动", "Smooth Ease"));
        if z.smooth != sm_before {
            touched = true;
        }
        zoom = Some(z);
    }

    // AxisMove: Pan X / Tilt Y animation controls (`ZoomMove.swift:95-149`).
    let mut x_move = cur.x_move;
    let mut y_move = cur.y_move;
    let len = clip.duration.max(0.5);
    let span = (len * 0.25).clamp(0.4, 2.0).min(len * 0.5);
    let axis_select = |ui: &mut Ui<'_>, label: &str, mv: &mut Option<AxisMove>, scale_px: f64| -> bool {
        let mut ch = false;
        let mut ac = match mv.map(|m| m.mode) {
            None => ZoomChoice::Off,
            Some(ZoomMode::ZoomIn) => ZoomChoice::In,
            Some(ZoomMode::ZoomOut) => ZoomChoice::Out,
            Some(ZoomMode::InOut) => ZoomChoice::InOut,
        };
        let ac_before = ac;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(label).w(68.0).text_size(11.5).text_color(p.text_dim_c());
            ui.select(
                &mut ac,
                &[
                    (ZoomChoice::Off, l.t("关闭", "Off")),
                    (ZoomChoice::In, l.t("移入 (In)", "Pan In")),
                    (ZoomChoice::Out, l.t("移出 (Out)", "Pan Out")),
                    (ZoomChoice::InOut, l.t("往返 (In & Out)", "In & Out")),
                ],
            )
            .small()
            .w_fill();
        });
        if ac != ac_before {
            *mv = match ac {
                ZoomChoice::Off => None,
                ZoomChoice::In => Some(AxisMove {
                    mode: ZoomMode::ZoomIn,
                    from: -0.1,
                    p1: 0.0,
                    p2: span,
                    p3: len,
                    p4: len,
                    smooth: true,
                }),
                ZoomChoice::Out => Some(AxisMove {
                    mode: ZoomMode::ZoomOut,
                    from: 0.1,
                    p1: 0.0,
                    p2: 0.0,
                    p3: (len - span).max(0.0),
                    p4: len,
                    smooth: true,
                }),
                ZoomChoice::InOut => Some(AxisMove {
                    mode: ZoomMode::InOut,
                    from: -0.1,
                    p1: 0.0,
                    p2: span,
                    p3: (len - span).max(span),
                    p4: len,
                    smooth: true,
                }),
            };
            ch = true;
        }
        if let Some(mut m) = *mv {
            let mut from_px = m.from * scale_px;
            if slider_row(ui, p, l.t("起点", "From"), &mut from_px, -scale_px..=scale_px, 4.0, |v| {
                format!("{v:+.0} px")
            }) {
                m.from = from_px / scale_px;
                ch = true;
            }
            let sb = m.smooth;
            ui.switch(&mut m.smooth, l.t("平滑缓动", "Smooth"));
            if m.smooth != sb {
                ch = true;
            }
            *mv = Some(m);
        }
        ch
    };
    touched |= axis_select(ui, l.t("水平移动", "Pan X"), &mut x_move, project_width);
    touched |= axis_select(ui, l.t("垂直移动", "Tilt Y"), &mut y_move, project_height);

    if touched {
        clip.transform = Some(ClipTransform {
            scale,
            x: x_px / project_width,
            y: y_px / project_height,
            zoom,
            x_move,
            y_move,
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
    let mut grade_on = !grade.off;
    let grade_on_before = grade_on;
    ui.switch(&mut grade_on, l.t("启用调色（对比开关）", "Enable Color Grade"));
    if grade_on != grade_on_before {
        grade.off = !grade_on;
        touched = true;
    }

    ui.row().w_fill().gap(8).children(|ui| {
        touched |= color_wheel(ui, p, l.t("阴影", "SHADOWS"), &mut grade.shadows);
        touched |= color_wheel(ui, p, l.t("中间调", "MID"), &mut grade.midtones);
        touched |= color_wheel(ui, p, l.t("高光", "HIGHLIGHTS"), &mut grade.highlights);
    });

    // Look / LUT selector
    let mut look_key = grade.look.clone().unwrap_or_default();
    let look_before = look_key.clone();
    let mut options: Vec<(String, String)> = LOOK_OPTIONS
        .iter()
        .map(|(k, label)| ((*k).to_owned(), (*label).to_owned()))
        .collect();
    if !look_key.is_empty() && !options.iter().any(|(k, _)| k == &look_key) {
        let short = std::path::Path::new(&look_key)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| look_key.clone());
        options.push((look_key.clone(), short));
    }
    let option_refs: Vec<(String, &str)> = options
        .iter()
        .map(|(k, label)| (k.clone(), label.as_str()))
        .collect();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("风格 LUT", "Look"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(&mut look_key, &option_refs).small().w_fill();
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
    touched |= slider_row(ui, p, l.t("对比度", "Contrast"), &mut grade.contrast, -50.0..=50.0, 1.0, |v| {
        format!("{v:+.0}")
    });
    touched |= slider_row(
        ui,
        p,
        l.t("饱和度", "Saturation"),
        &mut grade.saturation,
        -100.0..=100.0,
        1.0,
        |v| format!("{v:+.0}"),
    );
    touched |= slider_row(ui, p, l.t("色温", "Temp"), &mut grade.temperature, -50.0..=50.0, 1.0, |v| {
        format!("{v:+.0}")
    });
    touched |= slider_row(ui, p, l.t("色调", "Tint"), &mut grade.tint, -50.0..=50.0, 1.0, |v| {
        format!("{v:+.0}")
    });

    touched |= slider_row(ui, p, l.t("阴影亮度", "Shadows L"), &mut grade.shadows_level, -100.0..=100.0, 1.0, |v| {
        format!("{v:+.0}")
    });
    touched |= slider_row(ui, p, l.t("中间调亮度", "Midtones L"), &mut grade.midtones_level, -100.0..=100.0, 1.0, |v| {
        format!("{v:+.0}")
    });
    touched |= slider_row(ui, p, l.t("高光亮度", "Highs L"), &mut grade.highlights_level, -100.0..=100.0, 1.0, |v| {
        format!("{v:+.0}")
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

fn draw_solid_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("纯色填充", "SOLID COLOR"));
    ui.row().w_fill().gap(4).children(|ui| {
        for (label, col) in [
            (l.t("黑", "Blk"), ModelRgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            (l.t("白", "Wht"), ModelRgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }),
            (l.t("深蓝", "Navy"), ModelRgba { r: 0.08, g: 0.14, b: 0.24, a: 1.0 }),
            (l.t("暖橙", "Org"), ModelRgba { r: 0.90, g: 0.34, b: 0.12, a: 1.0 }),
            (l.t("绿幕", "Grn"), ModelRgba { r: 0.0, g: 0.69, b: 0.25, a: 1.0 }),
        ] {
            if ui.button(label).outline().small().clicked() {
                clip.color = col;
                changed = true;
            }
        }
    });
    changed |= slider_row(ui, p, "R", &mut clip.color.r, 0.0..=1.0, 0.01, |v| format!("{:.0}", v * 255.0));
    changed |= slider_row(ui, p, "G", &mut clip.color.g, 0.0..=1.0, 0.01, |v| format!("{:.0}", v * 255.0));
    changed |= slider_row(ui, p, "B", &mut clip.color.b, 0.0..=1.0, 0.01, |v| format!("{:.0}", v * 255.0));
    changed |= slider_row(ui, p, l.t("不透明", "Alpha"), &mut clip.color.a, 0.0..=1.0, 0.02, |v| format!("{:.0}%", v * 100.0));
    changed
}

fn draw_hsl_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    clip: &mut Clip,
    active_band: &mut HueRange,
) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("HSL 色彩分离", "HUE / SATURATION"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.hue_saturation = None;
            changed = true;
        }
    });
    let mut on = clip.hue_saturation.as_ref().is_some_and(|h| h.on);
    let before = on;
    ui.switch(&mut on, l.t("启用 HSL 7 色域调整", "Enable Hue / Saturation"));
    if on != before {
        if on {
            let mut h = clip.hue_saturation.clone().unwrap_or_default();
            h.on = true;
            clip.hue_saturation = Some(h);
        } else if let Some(h) = clip.hue_saturation.as_mut() {
            h.on = false;
        }
        changed = true;
    }
    if let Some(hsl) = clip.hue_saturation.as_mut()
        && hsl.on
    {
        // Band selector row — keeps selected band independent of shift values so dragging to 0
        // never destroys the sliders mid-drag (`InspectorView.swift:477-484`).
        ui.row().w_fill().gap(3).children(|ui| {
            for (lbl, range) in [
                ("All", HueRange::Master),
                ("R", HueRange::Reds),
                ("Y", HueRange::Yellows),
                ("G", HueRange::Greens),
                ("C", HueRange::Cyans),
                ("B", HueRange::Blues),
                ("M", HueRange::Magentas),
            ] {
                let key = serde_json::to_value(range)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "master".to_owned());
                let modified = hsl.shifts.get(&key).is_some_and(|s| !s.is_zero());
                let text = if modified { format!("{lbl}•") } else { lbl.to_owned() };
                let btn = if *active_band == range {
                    ui.button(text).primary().small()
                } else {
                    ui.button(text).outline().small()
                };
                if btn.clicked() {
                    *active_band = range;
                }
            }
        });
        let key = serde_json::to_value(*active_band)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "master".to_owned());
        let mut shift = hsl.shifts.get(&key).copied().unwrap_or_default();
        let before_s = shift;
        ui.text(active_band.label()).text_size(10.0).text_color(p.text_faint_c());
        slider_row(ui, p, l.t("色相", "Hue"), &mut shift.hue, -180.0..=180.0, 1.0, |v| format!("{v:+.0}°"));
        slider_row(ui, p, l.t("饱和", "Sat"), &mut shift.saturation, -100.0..=100.0, 1.0, |v| format!("{v:+.0}"));
        slider_row(ui, p, l.t("明度", "Light"), &mut shift.lightness, -100.0..=100.0, 1.0, |v| format!("{v:+.0}"));
        if shift != before_s {
            if shift.is_zero() {
                hsl.shifts.remove(&key);
            } else {
                hsl.shifts.insert(key, shift);
            }
            changed = true;
        }
    }
    changed
}

fn draw_levels_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    clip: &mut Clip,
    luma_hist: Option<&[f32; 64]>,
) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("色阶", "LEVELS"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.levels = None;
            changed = true;
        }
    });
    let mut on = clip.levels.as_ref().is_some_and(|lv| lv.on);
    let before = on;
    ui.switch(&mut on, l.t("启用色阶调整", "Enable Levels"));
    if on != before {
        if on {
            let mut lv = clip.levels.unwrap_or_default();
            lv.on = true;
            clip.levels = Some(lv);
        } else if let Some(lv) = clip.levels.as_mut() {
            lv.on = false;
        }
        changed = true;
    }
    if let Some(lv) = clip.levels.as_mut()
        && lv.on
    {
        // Real-time 64-bin luminance histogram + draggable Black / Mid / White handles (`InspectorView.swift:1854`).
        let hist_bins = luma_hist.copied().unwrap_or([0.0; 64]);
        let blk_f = (lv.black / 255.0).clamp(0.0, 1.0) as f32;
        let wht_f = (lv.white / 255.0).clamp(0.0, 1.0) as f32;
        let mid_gamma = lv.midtones.unwrap_or(1.0).clamp(0.25, 3.0);
        let mid_rel = (1.0 - (mid_gamma.ln() - 0.25_f64.ln()) / (3.0_f64.ln() - 0.25_f64.ln()))
            .clamp(0.05, 0.95) as f32;
        let mid_f = blk_f + (wht_f - blk_f) * mid_rel;
        let hist_resp = ui.canvas(cpui::Sizing::FILL, 58.0).paint(move |painter| {
            let (w, h) = painter.size();
            painter.rounded(Rect::new(0.0, 0.0, w, h), 6.0, p.well_c());
            let bin_w = (w - 8.0) / 64.0;
            for (i, &val) in hist_bins.iter().enumerate() {
                let bh = (val.clamp(0.0, 1.0) * (h - 10.0)).max(1.0);
                let bx = 4.0 + i as f32 * bin_w;
                painter.rect(Rect::new(bx, h - 4.0 - bh, (bin_w - 0.5).max(1.0), bh), p.ink_at(0.32));
            }
            let x_blk = 4.0 + blk_f * (w - 8.0);
            let x_mid = 4.0 + mid_f * (w - 8.0);
            let x_wht = 4.0 + wht_f * (w - 8.0);
            painter.rect(Rect::new(x_blk, 2.0, 1.5, h - 4.0), Color::hex(0x9A9AA0));
            painter.rect(Rect::new(x_mid, 2.0, 1.5, h - 4.0), p.accent_c());
            painter.rect(Rect::new(x_wht, 2.0, 1.5, h - 4.0), Color::hex(0xFFFFFF));
        });
        if (hist_resp.pressed() || (hist_resp.hovered() && ui.input().down))
            && let Some((px, _)) = ui.pointer()
        {
            let hr = hist_resp.rect();
            let f = ((px - hr.x - 4.0) / (hr.w - 8.0).max(1.0)).clamp(0.0, 1.0);
            let d_blk = (f - blk_f).abs();
            let d_mid = (f - mid_f).abs();
            let d_wht = (f - wht_f).abs();
            if d_blk <= d_mid && d_blk <= d_wht {
                lv.black = ((f as f64) * 255.0).round().clamp(0.0, (lv.white - 1.0).max(0.0));
            } else if d_wht <= d_mid {
                lv.white = ((f as f64) * 255.0).round().clamp((lv.black + 1.0).min(255.0), 255.0);
            } else {
                let rel = ((f - blk_f) / (wht_f - blk_f).max(0.05)).clamp(0.05, 0.95) as f64;
                let ln_g = 0.25_f64.ln() + (1.0 - rel) * (3.0_f64.ln() - 0.25_f64.ln());
                lv.midtones = Some((ln_g.exp() * 20.0).round() / 20.0);
            }
            changed = true;
        }
        if slider_row(ui, p, l.t("黑场", "Black"), &mut lv.black, 0.0..=254.0, 1.0, |v| {
            format!("{v:.0}")
        }) {
            lv.black = lv.black.min((lv.white - 1.0).max(0.0));
            changed = true;
        }
        let mut mid = lv.midtones.unwrap_or(1.0);
        if slider_row(ui, p, l.t("灰场", "Mid"), &mut mid, 0.25..=3.0, 0.05, |v| {
            format!("{v:.2}")
        }) {
            lv.midtones = Some(mid);
            changed = true;
        }
        if slider_row(ui, p, l.t("白场", "White"), &mut lv.white, 1.0..=255.0, 1.0, |v| {
            format!("{v:.0}")
        }) {
            lv.white = lv.white.max((lv.black + 1.0).min(255.0));
            changed = true;
        }
    }
    changed
}

fn draw_mask_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("蒙版遮罩", "MASK"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.mask = None;
            changed = true;
        }
    });
    let mut on = clip.mask.as_ref().is_some_and(|m| m.on);
    let before = on;
    ui.switch(&mut on, l.t("启用圆角 / 矩形遮罩", "Enable Shape Mask"));
    if on != before {
        if on {
            let mut m = clip.mask.unwrap_or_default();
            m.on = true;
            clip.mask = Some(m);
        } else if let Some(m) = clip.mask.as_mut() {
            m.on = false;
        }
        changed = true;
    }
    if let Some(m) = clip.mask.as_mut()
        && m.on
    {
        changed |= slider_row(ui, p, l.t("中心 X", "Center X"), &mut m.x, 0.0..=1.0, 0.01, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("中心 Y", "Center Y"), &mut m.y, 0.0..=1.0, 0.01, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("宽度", "Width"), &mut m.width, 0.1..=1.0, 0.02, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("高度", "Height"), &mut m.height, 0.1..=1.0, 0.02, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("圆角", "Corners"), &mut m.corners, 0.0..=100.0, 2.0, |v| {
            format!("{v:.0}%")
        });
        changed |= slider_row(ui, p, l.t("羽化", "Feather"), &mut m.feather, 0.0..=200.0, 2.0, |v| {
            format!("{v:.0} px")
        });
        let mut shadow = m.shadow.unwrap_or(0.0);
        if slider_row(ui, p, l.t("阴影", "Shadow"), &mut shadow, 0.0..=100.0, 2.0, |v| {
            format!("{v:.0}%")
        }) {
            m.shadow = (shadow > 0.5).then_some(shadow);
            changed = true;
        }
        let inv_before = m.keep_outside;
        ui.switch(&mut m.keep_outside, l.t("反转遮罩", "Invert Mask"));
        if m.keep_outside != inv_before {
            changed = true;
        }
    }
    changed
}

fn draw_drop_shadow_section(ui: &mut Ui<'_>, p: Palette, l: Lang, clip: &mut Clip) -> bool {
    let mut changed = false;
    ui.row().w_fill().items_center().children(|ui| {
        section_label(ui, p, l.t("片段投影", "DROP SHADOW"));
        ui.spacer();
        if ui.button(l.t("重置", "Reset")).ghost().small().clicked() {
            clip.drop_shadow = None;
            changed = true;
        }
    });
    let mut on = clip.drop_shadow.as_ref().is_some_and(|s| s.on);
    let before = on;
    ui.switch(&mut on, l.t("启用画面投影", "Enable Drop Shadow"));
    if on != before {
        if on {
            let mut s = clip.drop_shadow.unwrap_or(TextShadow {
                on: true,
                color: ModelRgba::BLACK,
                opacity: 0.65,
                blur: 24.0,
                distance: 12.0,
            });
            s.on = true;
            clip.drop_shadow = Some(s);
        } else if let Some(s) = clip.drop_shadow.as_mut() {
            s.on = false;
        }
        changed = true;
    }
    if let Some(s) = clip.drop_shadow.as_mut()
        && s.on
    {
        changed |= slider_row(ui, p, l.t("浓淡", "Opacity"), &mut s.opacity, 0.0..=1.0, 0.05, |v| {
            format!("{:.0}%", v * 100.0)
        });
        changed |= slider_row(ui, p, l.t("模糊", "Blur"), &mut s.blur, 0.0..=120.0, 2.0, |v| {
            format!("{v:.0} px")
        });
        changed |= slider_row(ui, p, l.t("距离", "Distance"), &mut s.distance, 0.0..=120.0, 2.0, |v| {
            format!("{v:.0} px")
        });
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
        let blue_before = k.blue;
        ui.switch(&mut k.blue, l.t("蓝幕模式（默认绿幕）", "Blue Screen (default Green)"));
        if k.blue != blue_before {
            changed = true;
        }
        changed |= slider_row(ui, p, l.t("阈值", "Threshold"), &mut k.threshold, 5.0..=90.0, 1.0, |v| {
            format!("{v:.0}%")
        });
        changed |= slider_row(ui, p, l.t("羽化", "Feather"), &mut k.feather, 0.0..=50.0, 1.0, |v| {
            format!("{v:.0}%")
        });
    }
    changed
}

fn draw_voice_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    voice_isolation: &mut Option<VoiceIsolation>,
) -> bool {
    let mut changed = false;
    section_label(ui, p, l.t("音频增强", "AUDIO ENHANCE"));
    let mut iso_on = voice_isolation.as_ref().is_some_and(|v| v.on);
    let before = iso_on;
    ui.switch(&mut iso_on, l.t("人声隔离降噪", "Voice Isolation (Denoise)"));
    if iso_on != before {
        if iso_on {
            let mut v = voice_isolation.unwrap_or(VoiceIsolation {
                on: true,
                amount: 80.0,
            });
            v.on = true;
            *voice_isolation = Some(v);
        } else if let Some(v) = voice_isolation.as_mut() {
            v.on = false;
        }
        changed = true;
    }
    if let Some(v) = voice_isolation.as_mut()
        && v.on
    {
        changed |= slider_row(ui, p, l.t("强度", "Amount"), &mut v.amount, 0.0..=100.0, 5.0, |x| {
            format!("{x:.0}%")
        });
    }
    changed
}

fn draw_ducking_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    track_id: crate::model::Uuid,
    duck_under: Option<crate::model::Uuid>,
    mut duck_db: f64,
    audio_tracks: &[(String, String)],
) -> Option<(Option<crate::model::Uuid>, f64)> {
    let mut changed = false;
    let mut selected = duck_under.map(|id| id.to_string()).unwrap_or_default();
    let before = selected.clone();
    let mut opts: Vec<(String, String)> = vec![(String::new(), l.t("关闭", "Off").to_owned())];
    for (id_str, name) in audio_tracks {
        if id_str != &track_id.to_string() {
            opts.push((id_str.clone(), format!("{} ({name})", l.t("跟随人声轨", "Duck under"))));
        }
    }
    let opt_refs: Vec<(String, &str)> = opts.iter().map(|(k, v)| (k.clone(), v.as_str())).collect();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(l.t("自动闪避", "Ducking"))
            .w(68.0)
            .text_size(11.5)
            .text_color(p.text_dim_c());
        ui.select(&mut selected, &opt_refs).small().w_fill();
    });
    if selected != before {
        changed = true;
    }
    if !selected.is_empty() {
        changed |= slider_row(ui, p, l.t("压低音量", "Duck dB"), &mut duck_db, -30.0..=0.0, 1.0, |v| {
            format!("{v:.0} dB")
        });
    }
    if changed {
        let new_under = if selected.is_empty() {
            None
        } else {
            crate::model::Uuid::parse(&selected)
        };
        Some((new_under, duck_db))
    } else {
        None
    }
}

fn draw_transitions_and_fades_section(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    clip: &mut Clip,
    touching_next: Option<(f64, Option<&Transition>)>,
) -> (bool, Option<Option<Transition>>) {
    let mut changed = false;
    let mut out_tr_update: Option<Option<Transition>> = None;
    section_label(ui, p, l.t("转场与淡入淡出", "TRANSITIONS & FADES"));

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TransChoice {
        None,
        Dissolve,
        DipToBlack,
        Wipe,
    }
    let trans_opts = [
        (TransChoice::None, l.t("无", "None")),
        (TransChoice::Dissolve, l.t("交叉叠化", "Cross Dissolve")),
        (TransChoice::DipToBlack, l.t("黑场过渡", "Dip to Black")),
        (TransChoice::Wipe, l.t("擦除", "Wipe")),
    ];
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
        ui.select(&mut choice, &trans_opts).small().w_fill();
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
        changed |= slider_row(ui, p, l.t("入场时长", "In Dur"), &mut t.duration, 0.1..=max_t, 0.05, |v| {
            format!("{v:.2}s")
        });
    }

    // Out Transition (edits the immediately touching next clip's `transition_in`, `InspectorView.swift:902`).
    if let Some((next_dur, cur_out)) = touching_next {
        let mut out_choice = match cur_out.map(|t| t.kind) {
            None => TransChoice::None,
            Some(TransitionKind::Dissolve) => TransChoice::Dissolve,
            Some(TransitionKind::DipToBlack) => TransChoice::DipToBlack,
            Some(TransitionKind::Wipe) => TransChoice::Wipe,
        };
        let out_before = out_choice;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("出场转场", "Out"))
                .w(68.0)
                .text_size(11.5)
                .text_color(p.text_dim_c());
            ui.select(&mut out_choice, &trans_opts).small().w_fill();
        });
        let mut out_dur = cur_out.map(|t| t.duration).unwrap_or(0.5);
        let max_out = (clip.duration.min(next_dur) * 0.5).clamp(0.2, 3.0);
        if out_choice != out_before {
            out_tr_update = Some(match out_choice {
                TransChoice::None => None,
                TransChoice::Dissolve => Some(Transition { kind: TransitionKind::Dissolve, duration: out_dur.min(max_out) }),
                TransChoice::DipToBlack => Some(Transition { kind: TransitionKind::DipToBlack, duration: out_dur.min(max_out) }),
                TransChoice::Wipe => Some(Transition { kind: TransitionKind::Wipe, duration: out_dur.min(max_out) }),
            });
        } else if let Some(tr) = cur_out {
            if slider_row(ui, p, l.t("出场时长", "Out Dur"), &mut out_dur, 0.1..=max_out, 0.05, |v| {
                format!("{v:.2}s")
            }) {
                out_tr_update = Some(Some(Transition {
                    kind: tr.kind,
                    duration: out_dur,
                }));
            }
        }
    }

    let max_fade = (clip.duration * 0.5).clamp(0.5, 5.0);
    let curve_opts = [
        (FadeCurve::Linear, l.t("线性", "Linear")),
        (FadeCurve::EaseIn, l.t("指数缓入", "Exponential")),
        (FadeCurve::EaseOut, l.t("对数缓出", "Logarithmic")),
        (FadeCurve::Smooth, l.t("S 曲线", "S-Curve")),
    ];
    let mut fade_in = clip.fade_in;
    if slider_row(ui, p, l.t("淡入", "Fade In"), &mut fade_in, 0.0..=max_fade, 0.05, |v| {
        format!("{v:.2}s")
    }) {
        clip.fade_in = fade_in;
        changed = true;
    }
    if clip.fade_in > 0.0 {
        let mut c_in = clip.in_curve();
        let before = c_in;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("淡入曲线", "In Curve")).w(68.0).text_size(11.0).text_color(p.text_faint_c());
            ui.select(&mut c_in, &curve_opts).small().w_fill();
        });
        if c_in != before {
            clip.fade_in_curve = Some(c_in);
            changed = true;
        }
    }
    let mut fade_out = clip.fade_out;
    if slider_row(ui, p, l.t("淡出", "Fade Out"), &mut fade_out, 0.0..=max_fade, 0.05, |v| {
        format!("{v:.2}s")
    }) {
        clip.fade_out = fade_out;
        changed = true;
    }
    if clip.fade_out > 0.0 {
        let mut c_out = clip.out_curve();
        let before = c_out;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("淡出曲线", "Out Curve")).w(68.0).text_size(11.0).text_color(p.text_faint_c());
            ui.select(&mut c_out, &curve_opts).small().w_fill();
        });
        if c_out != before {
            clip.fade_out_curve = Some(c_out);
            changed = true;
        }
    }
    (changed, out_tr_update)
}

fn draw_sequence_panel(
    ui: &mut Ui<'_>,
    p: Palette,
    l: Lang,
    project: &mut Project,
    selected_caption_text: Option<&mut String>,
    caption: &mut Option<CaptionField>,
    transcribing: bool,
) -> (bool, Option<InspectorAction>) {
    let mut changed = false;
    let mut action = None;

    let has_cap_text = selected_caption_text.is_some();
    if let Some(cap_text) = selected_caption_text {
        section_label(ui, p, l.t("当前字幕文本", "CAPTION TEXT"));
        let response = ui.text_input(cap_text)
            .placeholder(l.t("修改字幕错别字…", "Edit caption text…"))
            .multiline(3)
            .small()
            .w_fill()
            .response();
        let cancel = ui.key_pressed_on(&response, Key::Escape);
        let apply = ui.button(l.t("应用修改", "Apply")).small().clicked();
        *caption = Some(CaptionField { focused: response.focused(), apply, cancel });
        ui.separator();
    } else {
        // Sequence Frame presets (IN-011: 4K / 1440p / 1080p / 720p / Vertical / Vertical 4K / Square)
        section_label(ui, p, l.t("画幅与帧率", "FRAME"));
        let mut frame_key = format!("{}x{}", project.width, project.height);
        let frame_before = frame_key.clone();
        let mut frame_opts: Vec<(String, String)> = FRAME_PRESETS
            .iter()
            .map(|(label, w, h)| (format!("{w}x{h}"), (*label).to_owned()))
            .collect();
        if !frame_opts.iter().any(|(k, _)| k == &frame_key) {
            frame_opts.push((
                frame_key.clone(),
                format!("Custom ({}×{})", project.width, project.height),
            ));
        }
        let frame_refs: Vec<(String, &str)> = frame_opts
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str()))
            .collect();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("分辨率", "Resolution"))
                .w(68.0)
                .text_size(11.5)
                .text_color(p.text_dim_c());
            ui.select(&mut frame_key, &frame_refs).small().w_fill();
        });
        if frame_key != frame_before {
            if let Some((_, w, h)) = FRAME_PRESETS
                .iter()
                .find(|(_, w, h)| format!("{w}x{h}") == frame_key)
            {
                project.width = *w;
                project.height = *h;
                project.settings_locked = true;
                changed = true;
            }
        }
        let mut fps_key = if (project.fps - 23.976).abs() < 0.05 {
            "23.976".to_owned()
        } else if (project.fps - 29.97).abs() < 0.05 {
            "29.97".to_owned()
        } else if (project.fps - 59.94).abs() < 0.05 {
            "59.94".to_owned()
        } else {
            format!("{:.0}", project.fps)
        };
        let fps_before = fps_key.clone();
        let fps_opts = [
            ("23.976".to_owned(), "23.98 fps (Film)"),
            ("24".to_owned(), "24 fps"),
            ("25".to_owned(), "25 fps (PAL)"),
            ("29.97".to_owned(), "29.97 fps (NTSC)"),
            ("30".to_owned(), "30 fps"),
            ("59.94".to_owned(), "59.94 fps (NTSC)"),
            ("60".to_owned(), "60 fps"),
        ];
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("帧率", "Frame Rate"))
                .w(68.0)
                .text_size(11.5)
                .text_color(p.text_dim_c());
            ui.select(&mut fps_key, &fps_opts).small().w_fill();
        });
        if fps_key != fps_before {
            if let Ok(fps) = fps_key.parse::<f64>() {
                project.fps = fps;
                project.settings_locked = true;
                changed = true;
            }
        }
        let mut hdr = project.is_hdr();
        ui.switch(&mut hdr, l.t("HDR 宽色域", "HDR Color"));
        if hdr != project.is_hdr() {
            project.hdr = Some(hdr);
            project.settings_locked = true;
            changed = true;
        }
        ui.separator();
        ui.text(l.t(
            "在时间轴选中片段或字幕块即可编辑参数。",
            "Select a clip or caption block on the timeline to edit it.",
        ))
        .text_size(11.5)
        .text_color(p.text_dim_c());
    }

    if let Some(track) = project.captions.as_mut() {
        if !has_cap_text {
            ui.separator();
        }
        section_label(ui, p, l.t("字幕样式", "CAPTIONS"));
        let mut visible = !track.hidden;
        let vis_before = visible;
        ui.switch(&mut visible, l.t("显示字幕轨", "Show Captions"));
        if visible != vis_before {
            track.hidden = !visible;
            changed = true;
        }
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
        if style.outline {
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                ui.text(l.t("描边色", "Outline"))
                    .w(56.0)
                    .text_size(11.0)
                    .text_color(p.text_dim_c());
                for (lbl, col) in [
                    ("黑", ModelRgba::BLACK),
                    ("白", ModelRgba::WHITE),
                    ("深蓝", ModelRgba::new(0.08, 0.16, 0.38, 1.0)),
                    ("深红", ModelRgba::new(0.45, 0.08, 0.08, 1.0)),
                ] {
                    if ui.button(lbl).outline().small().clicked() {
                        style.outline_color = col;
                        changed = true;
                    }
                }
            });
        }
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(l.t("字幕色", "Text"))
                .w(56.0)
                .text_size(11.0)
                .text_color(p.text_dim_c());
            for (lbl, col) in [
                ("白", ModelRgba::WHITE),
                ("黄", ModelRgba::new(1.0, 0.86, 0.28, 1.0)),
                ("青", ModelRgba::new(0.28, 0.90, 0.98, 1.0)),
                ("黑", ModelRgba::BLACK),
            ] {
                if ui.button(lbl).outline().small().clicked() {
                    style.text_color = col;
                    changed = true;
                }
            }
        });
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(l.t("高亮色", "Accent"))
                .w(56.0)
                .text_size(11.0)
                .text_color(p.text_dim_c());
            for (lbl, col) in [
                ("橙", ModelRgba::new(1.0, 0.42, 0.22, 1.0)),
                ("黄", ModelRgba::new(1.0, 0.85, 0.20, 1.0)),
                ("绿", ModelRgba::new(0.22, 0.90, 0.48, 1.0)),
                ("粉", ModelRgba::new(1.0, 0.36, 0.64, 1.0)),
            ] {
                if ui.button(lbl).outline().small().clicked() {
                    style.highlight_color = col;
                    changed = true;
                }
            }
        });
        if ui
            .button(l.t("删除整条字幕轨", "Remove Caption Track"))
            .danger()
            .small()
            .w_fill()
            .clicked()
        {
            action = Some(InspectorAction::RemoveCaptionTrack);
        }
    } else if !has_cap_text {
        ui.separator();
        let lbl = if transcribing {
            l.t("🎙 正在识别全轨语音…", "🎙 Auto-Captioning…")
        } else {
            l.t("🎙 全轨自动生成字幕", "🎙 Auto-Caption Timeline")
        };
        if ui.button(lbl).outline().small().w_fill().disabled(transcribing).clicked() {
            action = Some(InspectorAction::AutoCaptionAll);
        }
    }

    (changed, action)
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
