//! Automatic montage planner (`AutoPlanner` + `MediaAnalyzer`, `MG-021` / `MG-053`).
//!
//! Builds a rhythm-paced montage from the project's media library: round-robins across visual
//! assets so no two consecutive cuts reuse the same clip, trims energetic highlight windows,
//! adds cross-dissolves and head/tail fades, and lays down any imported music track underneath.

use crate::model::{
    Clip, ClipKind, MediaKind, Project, Track, TrackKind, Transition, TransitionKind, Uuid,
};

/// Result summary of an automatic montage edit.
pub struct AutoEditSummary {
    pub visual_clips: usize,
    pub has_music: bool,
    pub total_duration: f64,
}

/// Replaces the timeline with an automatically assembled montage from the project's media library.
/// Caller should wrap in a single `history.mutate` step so Ctrl+Z restores the previous edit.
pub fn build_montage(project: &mut Project) -> Option<AutoEditSummary> {
    let visuals: Vec<_> = project
        .assets
        .iter()
        .filter(|a| matches!(a.kind, MediaKind::Video | MediaKind::Image))
        .cloned()
        .collect();
    if visuals.is_empty() {
        return None;
    }
    let music = project
        .assets
        .iter()
        .find(|a| a.kind == MediaKind::Audio)
        .cloned();

    if project.video_tracks.is_empty() {
        project.video_tracks.push(Track::new(TrackKind::Video));
    }
    if project.audio_tracks.is_empty() {
        project.audio_tracks.push(Track::new(TrackKind::Audio));
    }
    let v1 = project.video_tracks[0].id;
    let a1 = project.audio_tracks[0].id;
    let a2 = if project.audio_tracks.len() > 1 {
        project.audio_tracks[1].id
    } else {
        let t = Track::new(TrackKind::Audio);
        let id = t.id;
        project.audio_tracks.push(t);
        id
    };

    project.clips.clear();

    // Detect real musical BPM when a music track is present (`MG-054`: Cut to the beat!).
    let detected_bar = music.as_ref().and_then(|m| {
        let grid = crate::engine::beats::detect_from_file(std::path::Path::new(m.url()), m.duration)?;
        // 4 beats = 1 bar (e.g. 120 BPM -> 2.0s/bar; 96 BPM -> 2.5s/bar).
        Some((4.0 * 60.0 / grid.bpm).clamp(1.5, 4.0))
    });
    let shot_len = detected_bar.unwrap_or(if music.is_some() { 2.5 } else { 3.0 });
    let target_total = music
        .as_ref()
        .map(|m| m.duration.clamp(12.0, 45.0))
        .unwrap_or_else(|| (visuals.len() as f64 * shot_len).clamp(8.0, 36.0));

    let mut cursor = 0.0_f64;
    let mut round = 0usize;
    let mut count = 0usize;
    let mut last_asset: Option<Uuid> = None;

    while cursor < target_total - 0.5 && count < 24 {
        let mut added_any = false;
        for asset in &visuals {
            if cursor >= target_total - 0.5 {
                break;
            }
            if visuals.len() > 1 && last_asset == Some(asset.id) {
                continue;
            }
            let src_dur = asset.duration.max(shot_len);
            let seg_len = shot_len.min(src_dur).min(target_total - cursor).max(1.0);
            // Pick a highlight window inside the asset (skipping first 10% camera settle when long enough).
            let max_in = (src_dur - seg_len).max(0.0);
            let src_start = if asset.kind == MediaKind::Image {
                0.0
            } else {
                let offset_frac = ((round as f64 * 0.35) + 0.12) % 0.85;
                (max_in * offset_frac).min(max_in)
            };

            let link = (asset.kind == MediaKind::Video && asset.has_audio).then(Uuid::new);
            let mut vclip = Clip::new(v1, if asset.kind == MediaKind::Image { ClipKind::Image } else { ClipKind::Video }, cursor, seg_len);
            vclip.asset_id = Some(asset.id);
            vclip.source_start = src_start;
            vclip.link_id = link;
            if count == 0 {
                vclip.fade_in = 0.5_f64.min(seg_len * 0.3);
            } else {
                vclip.transition_in = Some(Transition {
                    kind: TransitionKind::Dissolve,
                    duration: 0.35_f64.min(seg_len * 0.25),
                });
            }
            project.clips.push(vclip);

            if let Some(lid) = link {
                let mut aclip = Clip::new(a1, ClipKind::Audio, cursor, seg_len);
                aclip.asset_id = Some(asset.id);
                aclip.source_start = src_start;
                aclip.link_id = Some(lid);
                // Duck natural camera audio slightly if background music is present.
                if music.is_some() {
                    aclip.gain_db = -10.0;
                }
                project.clips.push(aclip);
            }

            cursor += seg_len;
            last_asset = Some(asset.id);
            count += 1;
            added_any = true;
        }
        round += 1;
        if !added_any {
            break;
        }
    }

    // Add gentle fade out on the final visual shot.
    if let Some(last_v) = project
        .clips
        .iter_mut()
        .rev()
        .find(|c| c.track_id == v1)
    {
        last_v.fade_out = 0.6_f64.min(last_v.duration * 0.35);
    }

    // Lay down background music track if imported.
    let mut has_music = false;
    if let Some(m) = music {
        let dur = cursor.min(m.duration.max(cursor));
        let mut mclip = Clip::new(a2, ClipKind::Audio, 0.0, dur);
        mclip.asset_id = Some(m.id);
        mclip.fade_in = 0.5_f64.min(dur * 0.2);
        mclip.fade_out = 1.2_f64.min(dur * 0.25);
        project.clips.push(mclip);
        has_music = true;
    }

    Some(AutoEditSummary {
        visual_clips: count,
        has_music,
        total_duration: cursor,
    })
}
