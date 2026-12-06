//! Writing the edit as FCPXML, so a rough cut made here can be finished in Final Cut Pro.
//!
//! Editroom exports FCPXML 1.10 (`Engine/FCPXMLExporter.swift`): a library holding one event with
//! one project, whose sequence names an asset for every media file and a clip for every clip on the
//! timeline. This is the same document, built from the project with no external tools.

use std::fmt::Write as _;

use crate::model::clip::ClipKind;
use crate::model::project::Project;

/// The FCPXML version this writes. (`FCPXMLExporter.swift` targets 1.10.)
pub const VERSION: &str = "1.10";

/// Builds the FCPXML document for `project`.
///
/// The format is a good deal richer than what is written here: this covers the spine — clips in
/// order, each with its in-point, its length and its track's lane — plus the resources they name,
/// which is what an editor needs to open the cut and carry on.
pub fn export(project: &Project) -> String {
    let mut xml = String::with_capacity(2048);
    xml.push_str(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE fcpxml>
"#);
    let _ = writeln!(xml, r#"<fcpxml version="{VERSION}">"#);

    // Resources: the frame size and rate as a format, and one asset per media file in use.
    xml.push_str("  <resources>\n");
    let width = project.width.max(1);
    let height = project.height.max(1);
    let rate = rate_of(project.fps);
    let _ = writeln!(
        xml,
        "    <format id=\"r1\" name=\"FFVideoFormat{}x{}\" frameDuration=\"{}/{}s\" width=\"{}\" height=\"{}\"/>",
        width, height, rate.1, rate.0, width, height
    );
    let mut asset_ids: Vec<(crate::model::id::Uuid, usize)> = Vec::new();
    for (index, asset) in project.assets.iter().enumerate() {
        let id = index + 2;
        asset_ids.push((asset.id, id));
        let has_video = if matches!(asset.kind, crate::model::project::MediaKind::Audio) {
            "0"
        } else {
            "1"
        };
        let has_audio = if asset.has_audio { "1" } else { "0" };
        let _ = writeln!(
            xml,
            "    <asset id=\"r{id}\" name=\"{}\" uid=\"{}\" src=\"{}\" duration=\"{}\" hasVideo=\"{has_video}\" hasAudio=\"{has_audio}\">",
            escape(&asset.name),
            asset.id,
            file_url(&asset.url()),
            frames(asset.duration, project.fps),
        );
        let _ = writeln!(
            xml,
            "      <media-rep kind=\"original-media\" src=\"{}\"/>",
            file_url(&asset.url())
        );
        xml.push_str("    </asset>\n");
    }
    xml.push_str("  </resources>\n");

    // The library, its one event, and the project that holds the edit.
    let name = escape(
        project
            .export_name
            .clone()
            .unwrap_or_else(|| "Editroom Project".to_owned())
            .as_str(),
    );
    let duration = frames(project.duration(), project.fps);
    let _ = writeln!(xml, "  <library>\n    <event name=\"{name}\">");
    let _ = writeln!(
        xml,
        "      <project name=\"{name}\">\n        <sequence format=\"r1\" duration=\"{duration}\" tcStart=\"0s\" tcFormat=\"NDF\">"
    );
    xml.push_str("          <spine>\n");

    // Primary storyline = V1 clips; V2+ (positive lanes) and unlinked audio (negative lanes)
    // attach as nested connected clips inside their covering spine item (`FCPXMLExporter.swift`).
    // Linked Audio clips that mirror a Video clip of the same asset/time are deduplicated because
    // the video `<asset-clip>` already carries its embedded audio.
    let v1_id = project.video_tracks.first().map(|t| t.id);
    let mut primary: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|c| Some(c.track_id) == v1_id && c.kind != ClipKind::Text)
        .collect();
    primary.sort_by(|a, b| a.start.total_cmp(&b.start));

    let is_redundant_linked_audio = |clip: &crate::model::Clip| -> bool {
        if clip.kind != ClipKind::Audio {
            return false;
        }
        let Some(lid) = clip.link_id else {
            return false;
        };
        project.clips.iter().any(|other| {
            other.id != clip.id
                && other.kind == ClipKind::Video
                && other.link_id == Some(lid)
                && other.asset_id == clip.asset_id
                && (other.start - clip.start).abs() < 0.05
                && (other.duration - clip.duration).abs() < 0.05
        })
    };

    let mut connected: Vec<&crate::model::Clip> = project
        .clips
        .iter()
        .filter(|c| {
            !(Some(c.track_id) == v1_id && c.kind != ClipKind::Text)
                && !is_redundant_linked_audio(c)
        })
        .collect();
    connected.sort_by(|a, b| {
        lane_of(project, a)
            .cmp(&lane_of(project, b))
            .then(a.start.total_cmp(&b.start))
    });

    // Build ordered spine segments: (start, end, Option<&Clip>)
    let mut spine: Vec<(f64, f64, Option<&crate::model::Clip>)> = Vec::new();
    let mut cursor = 0.0_f64;
    for clip in primary {
        if clip.start > cursor + 1e-4 {
            spine.push((cursor, clip.start, None));
        }
        spine.push((clip.start, clip.end(), Some(clip)));
        cursor = cursor.max(clip.end());
    }
    let total_dur = project.duration();
    if total_dur > cursor + 1e-4 {
        spine.push((cursor, total_dur, None));
    }

    let asset_ref = |clip: &crate::model::Clip| -> Option<usize> {
        clip.asset_id.and_then(|aid| {
            asset_ids
                .iter()
                .find(|(id, _)| *id == aid)
                .map(|(_, idx)| *idx)
        })
    };

    let write_connected = |xml: &mut String, seg_start: f64, seg_source: f64, children: &[&crate::model::Clip]| {
        for child in children {
            let lane = lane_of(project, child);
            let child_offset = seg_source + (child.start - seg_start);
            if child.kind == ClipKind::Text {
                let _ = writeln!(
                    xml,
                    "              <title name=\"{}\" lane=\"{lane}\" offset=\"{}\" duration=\"{}\" tcFormat=\"NDF\">",
                    escape(&child.text.string),
                    time(child_offset, project.fps),
                    frames(child.duration, project.fps),
                );
                xml.push_str("                <text><text-style ref=\"ts1\">");
                xml.push_str(&escape(&child.text.string));
                xml.push_str("</text-style></text>\n");
                xml.push_str("              </title>\n");
            } else if let Some(r) = asset_ref(child) {
                let _ = writeln!(
                    xml,
                    "              <asset-clip name=\"{}\" ref=\"r{r}\" lane=\"{lane}\" offset=\"{}\" start=\"{}\" duration=\"{}\" tcFormat=\"NDF\"/>",
                    escape(&clip_name(project, child)),
                    time(child_offset, project.fps),
                    frames(child.source_start, project.fps),
                    frames(child.duration, project.fps),
                );
            }
        }
    };

    let mut attached = vec![false; connected.len()];
    for (seg_idx, &(seg_start, seg_end, clip_opt)) in spine.iter().enumerate() {
        let is_last = seg_idx + 1 == spine.len();
        let mut children: Vec<&crate::model::Clip> = Vec::new();
        for (ci, child) in connected.iter().enumerate() {
            if attached[ci] {
                continue;
            }
            if (child.start >= seg_start - 1e-4 && child.start < seg_end - 1e-4) || is_last {
                attached[ci] = true;
                children.push(*child);
            }
        }
        match clip_opt {
            Some(clip) if asset_ref(clip).is_some() => {
                let r = asset_ref(clip).unwrap_or(2);
                if children.is_empty() {
                    let _ = writeln!(
                        xml,
                        "            <asset-clip name=\"{}\" ref=\"r{r}\" offset=\"{}\" start=\"{}\" duration=\"{}\" tcFormat=\"NDF\"/>",
                        escape(&clip_name(project, clip)),
                        time(clip.start, project.fps),
                        frames(clip.source_start, project.fps),
                        frames(clip.duration, project.fps),
                    );
                } else {
                    let _ = writeln!(
                        xml,
                        "            <asset-clip name=\"{}\" ref=\"r{r}\" offset=\"{}\" start=\"{}\" duration=\"{}\" tcFormat=\"NDF\">",
                        escape(&clip_name(project, clip)),
                        time(clip.start, project.fps),
                        frames(clip.source_start, project.fps),
                        frames(clip.duration, project.fps),
                    );
                    write_connected(&mut xml, clip.start, clip.source_start, &children);
                    xml.push_str("            </asset-clip>\n");
                }
            }
            _ => {
                if children.is_empty() {
                    let _ = writeln!(
                        xml,
                        "            <gap name=\"Gap\" offset=\"{}\" duration=\"{}\" start=\"0s\"/>",
                        time(seg_start, project.fps),
                        frames((seg_end - seg_start).max(0.0), project.fps),
                    );
                } else {
                    let _ = writeln!(
                        xml,
                        "            <gap name=\"Gap\" offset=\"{}\" duration=\"{}\" start=\"0s\">",
                        time(seg_start, project.fps),
                        frames((seg_end - seg_start).max(0.0), project.fps),
                    );
                    write_connected(&mut xml, seg_start, 0.0, &children);
                    xml.push_str("            </gap>\n");
                }
            }
        }
    }

    xml.push_str("          </spine>\n");
    xml.push_str("        </sequence>\n      </project>\n    </event>\n  </library>\n</fcpxml>\n");
    xml
}

/// Writes the project to `path`.
pub fn write(project: &Project, path: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(path, export(project))
}

/// Which lane a clip sits on: video tracks count up from 1, audio down from −1, the way FCP numbers
/// connected clips. (`FCPXMLExporter.swift`.)
fn lane_of(project: &Project, clip: &crate::model::Clip) -> i32 {
    if let Some(index) = project.video_tracks.iter().position(|t| t.id == clip.track_id) {
        return index as i32 + 1;
    }
    if let Some(index) = project.audio_tracks.iter().position(|t| t.id == clip.track_id) {
        return -(index as i32) - 1;
    }
    if clip.kind == ClipKind::Text {
        // A title lives above the picture when its track is unknown.
        return project.video_tracks.len() as i32 + 1;
    }
    0
}

/// `30` → `(30, 1)`: the numerator and denominator of the frame rate as FCP writes it.
fn rate_of(fps: f64) -> (i32, i32) {
    // The rates FCP itself uses; anything else is written as a whole number.
    const STANDARD: [(i32, i32); 8] = [
        (24, 1),
        (25, 1),
        (30, 1),
        (48, 1),
        (50, 1),
        (60, 1),
        (30000, 1001),
        (24000, 1001),
    ];
    let fps = if fps > 0.0 { fps } else { 30.0 };
    for (numerator, denominator) in STANDARD {
        let value = f64::from(numerator) / f64::from(denominator);
        if (value - fps).abs() < 0.01 {
            return (numerator, denominator);
        }
    }
    (fps.round().max(1.0) as i32, 1)
}

/// Seconds as FCP's rational time, in frames (exact for NTSC rates like 30000/1001).
fn frames(seconds: f64, fps: f64) -> String {
    let rate = rate_of(fps);
    let value = (seconds.max(0.0) * f64::from(rate.0) / f64::from(rate.1)).round() as i64;
    let num = value * i64::from(rate.1);
    format!("{num}/{}s", rate.0)
}

/// A position on the timeline, in frames.
fn time(seconds: f64, fps: f64) -> String {
    frames(seconds, fps)
}

/// A path as a `file://` URL, percent-escaped where FCP needs it.
pub fn file_url(path: &str) -> String {
    let normalised = path.replace('\\', "/");
    let mut url = String::from("file://");
    if !normalised.starts_with('/') {
        url.push('/');
    }
    for character in normalised.chars() {
        match character {
            ' ' => url.push_str("%20"),
            '#' => url.push_str("%23"),
            '?' => url.push_str("%3F"),
            '%' => url.push_str("%25"),
            other => url.push(other),
        }
    }
    url
}

/// The text of a clip, for the name attribute.
fn clip_name(project: &Project, clip: &crate::model::Clip) -> String {
    if clip.kind == ClipKind::Text {
        return clip.text.string.clone();
    }
    clip.asset_id
        .and_then(|id| project.asset(id))
        .map(|asset| asset.name.clone())
        .unwrap_or_else(|| "Clip".to_owned())
}

/// XML text escaping, for the few fields that can carry arbitrary words.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::{Clip, ClipKind as Kind};
    use crate::model::project::{MediaAsset, MediaKind};
    use crate::model::id::Uuid;

    fn project_with_a_shot() -> Project {
        let mut project = Project::default();
        let asset = MediaAsset {
            id: Uuid::new(),
            path: "C:/media/clip.mp4".into(),
            relative_path: None,
            playable_path: None,
            name: "clip".into(),
            kind: MediaKind::Video,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        };
        let track = project.video_tracks[0].id;
        let mut clip = Clip::new(track, Kind::Video, 0.0, 4.0);
        clip.asset_id = Some(asset.id);
        project.clips.push(clip);
        project.assets.push(asset);
        project
    }

    #[test]
    fn the_document_has_the_shape_fcp_expects() {
        let project = project_with_a_shot();
        let xml = export(&project);
        assert!(xml.starts_with("<?xml version=\"1.0\""));
        assert!(xml.contains("<fcpxml version=\"1.10\">"));
        assert!(xml.contains("<resources>"));
        assert!(xml.contains("<format id=\"r1\""));
        assert!(xml.contains("<asset id=\"r2\""));
        assert!(xml.contains("<spine>"));
        assert!(xml.contains("<asset-clip"));
        assert!(xml.trim_end().ends_with("</fcpxml>"));
        // Balanced enough to parse: every opened tag has its close.
        assert_eq!(xml.matches("<spine>").count(), 1);
        assert_eq!(xml.matches("</spine>").count(), 1);
        assert_eq!(xml.matches("<asset-clip").count(), 1);
    }

    #[test]
    fn a_title_becomes_a_title_clip() {
        let mut project = project_with_a_shot();
        let top = *project.video_tracks.last().map(|t| &t.id).unwrap();
        let mut title = Clip::new(top, Kind::Text, 1.0, 2.0);
        title.text.string = "The Coast".into();
        project.clips.push(title);
        let xml = export(&project);
        assert!(xml.contains("<title name=\"The Coast\""));
        assert!(xml.contains("<text><text-style"));
    }

    #[test]
    fn rates_become_the_standards_fcp_knows() {
        assert_eq!(rate_of(30.0), (30, 1));
        assert_eq!(rate_of(29.97), (30000, 1001));
        assert_eq!(rate_of(23.976), (24000, 1001));
        assert_eq!(rate_of(12.0), (12, 1));
        assert_eq!(frames(2.0, 30.0), "60/30s");
    }

    #[test]
    fn paths_become_file_urls() {
        assert_eq!(file_url("C:\\a\\b c.mp4"), "file:///C:/a/b%20c.mp4");
        assert_eq!(file_url("/home/a.mp4"), "file:///home/a.mp4");
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(escape("a & b < c \"d\""), "a &amp; b &lt; c &quot;d&quot;");
    }

    #[test]
    fn an_empty_project_still_writes_a_document() {
        let project = Project::default();
        let xml = export(&project);
        assert!(xml.contains("<spine>"));
        assert!(xml.contains("</fcpxml>"));
    }
}
