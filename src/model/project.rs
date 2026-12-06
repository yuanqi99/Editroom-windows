//! The project: its tracks, media, markers, captions and the document that wraps it.
//! Field for field from `Model/Project.swift`, `Model/Captions.swift`, `Model/MediaFolders.swift`
//! and `Magic/MagicHistory.swift`, with the JSON keys Swift's `Codable` writes.

use serde::{Deserialize, Serialize};

use super::clip::{Clip, Rgba, Seconds, TrackKind, one};
use super::id::Uuid;

/// A track. Video and audio share one type. (`Project.swift:14`.)
///
/// Swift decodes `id` and `kind` strictly and everything else with `decodeIfPresent ?? default`,
/// which is how a project saved before solo and locking existed still opens. `#[serde(default)]`
/// on each field is that same rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Uuid,
    pub kind: TrackKind,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(rename = "gainDB", default)]
    pub gain_db: f64,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub locked: bool,
    /// The track this one ducks under, for dialogue over music.
    #[serde(rename = "duckUnder", default, skip_serializing_if = "Option::is_none")]
    pub duck_under: Option<Uuid>,
    /// How far it ducks, in dB.
    #[serde(rename = "duckDB", default = "duck_db")]
    pub duck_db: f64,
}

fn duck_db() -> f64 {
    -12.0
}

impl Track {
    pub fn new(kind: TrackKind) -> Track {
        Track {
            id: Uuid::new(),
            kind,
            hidden: false,
            muted: false,
            gain_db: 0.0,
            solo: false,
            locked: false,
            duck_under: None,
            duck_db: -12.0,
        }
    }

    /// Whether the track plays, fades and clips considered.
    pub fn is_audible(&self, any_solo: bool) -> bool {
        !self.muted && (!any_solo || self.solo)
    }
}

/// What kind of file a media asset is. (`Project.swift:415`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

/// Something imported into the project. (`Project.swift:417`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaAsset {
    #[serde(default = "Uuid::new")]
    pub id: Uuid,
    /// An absolute path.
    pub path: String,
    /// Relative to the project's folder, written when the project is saved.
    #[serde(rename = "relativePath", default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    /// The transcoded copy macOS could not otherwise play.
    #[serde(rename = "playablePath", default, skip_serializing_if = "Option::is_none")]
    pub playable_path: Option<String>,
    /// The display name, without its extension.
    pub name: String,
    pub kind: MediaKind,
    pub duration: Seconds,
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    #[serde(rename = "hasAudio")]
    pub has_audio: bool,
    /// A minimal bookmark as base64, so the file is found again after it moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<String>,
}

impl MediaAsset {
    /// The file to play: the transcoded copy when there is one. (`Project.swift:435`.)
    pub fn url(&self) -> &str {
        self.playable_path.as_deref().unwrap_or(&self.path)
    }
}

/// A marker on the timeline. (`Project.swift:525`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    #[serde(default = "Uuid::new")]
    pub id: Uuid,
    pub time: Seconds,
    pub name: String,
    #[serde(default = "yellow")]
    pub tint: MarkerTint,
}

fn yellow() -> MarkerTint {
    MarkerTint::Yellow
}

/// (`Project.swift:526`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkerTint {
    White,
    #[default]
    Yellow,
    Green,
    Blue,
    Purple,
    Red,
}

impl MarkerTint {
    /// The colour the timeline draws, which is not part of the file. (`Project.swift:532`.)
    pub fn hex(self) -> u32 {
        match self {
            MarkerTint::White => 0xEDEDEA,
            MarkerTint::Yellow => 0xF2B33D,
            MarkerTint::Green => 0x6CC08B,
            MarkerTint::Blue => 0x5B9BF0,
            MarkerTint::Purple => 0xB07CF0,
            MarkerTint::Red => 0xF0503C,
        }
    }
}

/// The burned-in captions' look. (`Captions.swift:12`.)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CaptionStyle {
    /// Point size against a 1080-pixel frame's short side.
    #[serde(default = "sixty_four")]
    pub size: f64,
    /// Centre, as a fraction of the frame's height.
    #[serde(default = "point_seven_eight")]
    pub y: f64,
    /// Highlight the word being spoken.
    #[serde(default = "yes")]
    pub highlight: bool,
    #[serde(rename = "textColor", default = "white")]
    pub text_color: Rgba,
    #[serde(rename = "highlightColor", default = "gold")]
    pub highlight_color: Rgba,
    #[serde(default = "yes")]
    pub outline: bool,
    #[serde(rename = "outlineColor", default = "black")]
    pub outline_color: Rgba,
}

fn sixty_four() -> f64 {
    64.0
}
fn point_seven_eight() -> f64 {
    0.78
}
fn yes() -> bool {
    true
}
fn white() -> Rgba {
    Rgba::WHITE
}
fn black() -> Rgba {
    Rgba::BLACK
}
fn gold() -> Rgba {
    Rgba::new(1.0, 0.84, 0.25, 1.0)
}

impl Default for CaptionStyle {
    fn default() -> Self {
        CaptionStyle {
            size: 64.0,
            y: 0.78,
            highlight: true,
            text_color: Rgba::WHITE,
            highlight_color: gold(),
            outline: true,
            outline_color: Rgba::BLACK,
        }
    }
}

impl CaptionStyle {
    pub const SIZE_RANGE: std::ops::RangeInclusive<f64> = 28.0..=140.0;
}

/// The caption lane above the video tracks. (`Captions.swift:6`.)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CaptionTrack {
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub style: CaptionStyle,
}

/// A word correction, per source file. (`Captions.swift:44`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionFix {
    /// The word's start in the file, which is its identity.
    pub start: f64,
    /// Empty drops the word.
    pub text: String,
    /// Folded into the word before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<bool>,
}

impl CaptionFix {
    pub fn matches(&self, source_start: f64) -> bool {
        (self.start - source_start).abs() < 0.0005
    }
}

mod caption_fix_arrays {
    use super::{CaptionFix, Uuid};
    use serde::ser::SerializeSeq;
    use serde::{Deserialize, Deserializer, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Asset(Uuid),
        Fixes(Vec<CaptionFix>),
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Format {
        Legacy(Vec<(Uuid, Vec<CaptionFix>)>),
        Swift(Vec<Entry>),
    }

    pub fn serialize<S>(
        fixes: &Option<Vec<(Uuid, Vec<CaptionFix>)>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let Some(fixes) = fixes else {
            return serializer.serialize_none();
        };
        let mut seq = serializer.serialize_seq(Some(fixes.len() * 2))?;
        for (asset, fixes) in fixes {
            seq.serialize_element(asset)?;
            seq.serialize_element(fixes)?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<Vec<(Uuid, Vec<CaptionFix>)>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let Some(format) = Option::<Format>::deserialize(deserializer)? else {
            return Ok(None);
        };
        match format {
            Format::Legacy(pairs) => Ok(Some(pairs)),
            Format::Swift(entries) => {
                let mut pairs = Vec::with_capacity(entries.len() / 2);
                let mut entries = entries.into_iter();
                while let Some(entry) = entries.next() {
                    let (Entry::Asset(asset), Some(Entry::Fixes(fixes))) = (entry, entries.next())
                    else {
                        return Err(serde::de::Error::custom(
                            "captionFixes must alternate an asset UUID and its corrections",
                        ));
                    };
                    pairs.push((asset, fixes));
                }
                Ok(Some(pairs))
            }
        }
    }
}

/// A folder of media on disk, linked to the project. (`MediaFolders.swift:7`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFolder {
    #[serde(default = "Uuid::new")]
    pub id: Uuid,
    pub path: String,
    #[serde(rename = "relativePath", default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<String>,
}

impl MediaFolder {
    /// The last part of the path, which is the folder's name.
    pub fn name(&self) -> &str {
        self.path
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(&self.path)
    }
}

/// What Magic was asked for, kept so it can be asked again. (`Magic/MagicHistory.swift:6`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MagicEntry {
    pub text: String,
    /// "claude", "chatgpt" or "local".
    pub tab: String,
    /// Seconds since 2001, as Foundation's default date strategy writes it.
    pub date: f64,
}

impl MagicEntry {
    /// How many entries are kept. (`MagicHistory.swift:14`.)
    pub const LIMIT: usize = 20;
}

/// The project: the document the editor edits. (`Project.swift:488`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    /// `None` is SDR/Rec. 709.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr: Option<bool>,
    #[serde(rename = "settingsLocked", default)]
    pub settings_locked: bool,
    /// Index 0 is the bottom video track, V1.
    #[serde(rename = "videoTracks")]
    pub video_tracks: Vec<Track>,
    /// Index 0 is the top audio track, A1.
    #[serde(rename = "audioTracks")]
    pub audio_tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    pub assets: Vec<MediaAsset>,
    #[serde(rename = "exportName", default, skip_serializing_if = "Option::is_none")]
    pub export_name: Option<String>,
    #[serde(rename = "exportDir", default, skip_serializing_if = "Option::is_none")]
    pub export_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<Vec<Marker>>,
    #[serde(rename = "inPoint", default, skip_serializing_if = "Option::is_none")]
    pub in_point: Option<Seconds>,
    #[serde(rename = "outPoint", default, skip_serializing_if = "Option::is_none")]
    pub out_point: Option<Seconds>,
    #[serde(rename = "magicHistory", default, skip_serializing_if = "Option::is_none")]
    pub magic_history: Option<Vec<MagicEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captions: Option<CaptionTrack>,
    /// Corrections keyed by source asset. Swift writes its UUID dictionary as alternating elements.
    #[serde(
        rename = "captionFixes",
        default,
        skip_serializing_if = "Option::is_none",
        with = "caption_fix_arrays"
    )]
    pub caption_fixes: Option<Vec<(Uuid, Vec<CaptionFix>)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<MediaFolder>>,
    /// Absolute path prefixes that are hidden from the media panel.
    #[serde(rename = "hiddenMedia", default, skip_serializing_if = "Option::is_none")]
    pub hidden_media: Option<Vec<String>>,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            width: 1920,
            height: 1080,
            fps: 30.0,
            hdr: None,
            settings_locked: false,
            video_tracks: vec![Track::new(TrackKind::Video), Track::new(TrackKind::Video)],
            audio_tracks: vec![Track::new(TrackKind::Audio), Track::new(TrackKind::Audio)],
            clips: Vec::new(),
            assets: Vec::new(),
            export_name: None,
            export_dir: None,
            markers: None,
            in_point: None,
            out_point: None,
            magic_history: None,
            captions: None,
            caption_fixes: None,
            folders: None,
            hidden_media: None,
        }
    }
}

impl Project {
    /// The shortest clip the editor will make: one frame at the project's rate. (`Project.swift:547`.)
    pub const MIN_CLIP: Seconds = 1.0 / 60.0;

    pub fn is_hdr(&self) -> bool {
        self.hdr == Some(true)
    }

    /// The end of the last clip. (`Project.swift:549`.)
    pub fn duration(&self) -> Seconds {
        self.clips
            .iter()
            .map(|clip| clip.end())
            .fold(0.0_f64, f64::max)
    }

    pub fn aspect(&self) -> f64 {
        self.width as f64 / self.height as f64
    }

    /// Rounds `t` to the nearest frame. (`Project.swift:553`.)
    pub fn snap_frame(&self, t: Seconds) -> Seconds {
        (t * self.fps).round() / self.fps
    }

    pub fn asset(&self, id: Uuid) -> Option<&MediaAsset> {
        self.assets.iter().find(|asset| asset.id == id)
    }

    pub fn caption_fixes_for(&self, asset: Uuid) -> &[CaptionFix] {
        self.caption_fixes
            .iter()
            .flatten()
            .find(|(id, _)| *id == asset)
            .map_or(&[], |(_, fixes)| fixes.as_slice())
    }

    /// Each covered time refers to a word in the source transcript.
    pub fn set_caption_text(&mut self, asset: Uuid, covered: &[f64], text: &str) {
        if covered.is_empty() {
            return;
        }
        let words: Vec<_> = text.split_whitespace().collect();
        let mut fixes = self.caption_fixes_for(asset).to_vec();
        let joined = words.join(" ");
        for (index, source) in covered.iter().copied().enumerate() {
            fixes.retain(|fix| !fix.matches(source));
            let (text, merged) = if words.is_empty() {
                ("", None)
            } else if words.len() == covered.len() {
                (words[index], None)
            } else if index == 0 {
                (joined.as_str(), None)
            } else {
                ("", Some(true))
            };
            fixes.push(CaptionFix {
                start: source,
                text: text.to_owned(),
                merged,
            });
        }
        fixes.sort_by(|a, b| a.start.total_cmp(&b.start));
        let all = self.caption_fixes.get_or_insert_with(Vec::new);
        if let Some((_, previous)) = all.iter_mut().find(|(id, _)| *id == asset) {
            *previous = fixes;
        } else {
            all.push((asset, fixes));
        }
    }

    pub fn clip(&self, id: Uuid) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    pub fn clip_mut(&mut self, id: Uuid) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|clip| clip.id == id)
    }

    /// Every track, video then audio, in the order the timeline shows them top to bottom.
    pub fn tracks_top_down(&self) -> Vec<&Track> {
        let mut tracks: Vec<&Track> = self.video_tracks.iter().rev().collect();
        tracks.extend(self.audio_tracks.iter());
        tracks
    }

    /// Whether any audio track is soloed, which mutes the rest. (`Project.swift:575`.)
    pub fn any_solo(&self) -> bool {
        self.audio_tracks.iter().any(|track| track.solo)
    }

    pub fn track(&self, id: Uuid) -> Option<&Track> {
        self.video_tracks
            .iter()
            .chain(self.audio_tracks.iter())
            .find(|track| track.id == id)
    }

    pub fn is_locked(&self, id: Uuid) -> bool {
        self.track(id).is_some_and(|track| track.locked)
    }

    /// The markers in time order.
    pub fn marker_list(&self) -> Vec<&Marker> {
        let mut markers: Vec<&Marker> = self.markers.as_deref().unwrap_or(&[]).iter().collect();
        markers.sort_by(|a, b| a.time.total_cmp(&b.time));
        markers
    }

    /// The range an export or loop covers: honours single-sided In or Out as well as both
    /// (`Project.swift:614`).
    pub fn play_range(&self) -> (Seconds, Seconds) {
        let total = self.duration();
        if self.in_point.is_none() && self.out_point.is_none() {
            return (0.0, total);
        }
        let a = self.in_point.unwrap_or(0.0).clamp(0.0, total);
        let b = self.out_point.unwrap_or(total).clamp(0.0, total);
        if b > a + 1e-6 {
            (a, b)
        } else {
            (0.0, total)
        }
    }

    /// Drops clips whose track is gone, clips too short to see, and negative starts; keeps the fades
    /// inside their clips; and clears the captions once no clip asks for them. Every change to the
    /// project runs this, as Swift does. (`Project.swift:1194`.)
    pub fn sanitize(&mut self) {
        let track_ids: Vec<Uuid> = self
            .video_tracks
            .iter()
            .chain(self.audio_tracks.iter())
            .map(|track| track.id)
            .collect();
        self.clips
            .retain(|clip| track_ids.contains(&clip.track_id) && clip.duration > 1e-6);
        for clip in &mut self.clips {
            clip.start = clip.start.max(0.0);
            clip.clamp_fades();
            if let Some(tr) = clip.transform.as_mut() {
                tr.fit(clip.duration);
            }
        }
        let still_captioned = self.clips.iter().any(|clip| clip.captioned == Some(true));
        if !still_captioned {
            self.captions = None;
            self.caption_fixes = None;
        }
    }
}

/// The file on disk: a version number Swift writes but never reads, and the project.
/// (`EditorModel.swift:46`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedDocument {
    #[serde(default = "version_one")]
    pub version: u32,
    pub project: Project,
}

fn version_one() -> u32 {
    1
}

impl SavedDocument {
    /// What a saved project's extension has been since the app was called Cutplay.
    /// (`EditorModel.swift:3033`.)
    pub const EXTENSION: &'static str = "room";
    pub const OLD_EXTENSION: &'static str = "cutplay";

    pub fn new(project: Project) -> SavedDocument {
        SavedDocument {
            version: 1,
            project,
        }
    }

    /// Reads a `.room` file. Swift ignores keys it does not know, and so does this.
    pub fn from_json(bytes: &[u8]) -> Result<SavedDocument, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Writes the document the way `JSONEncoder` with `.prettyPrinted` lays it out.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::ClipKind;

    #[test]
    fn track_keys_match_swift() {
        let track = Track::new(TrackKind::Audio);
        let json = serde_json::to_value(&track).unwrap();
        let object = json.as_object().unwrap();
        assert!(object.contains_key("gainDB"));
        assert!(object.contains_key("duckDB"));
        assert!(!object.contains_key("gainDb"));
        assert_eq!(object["duckDB"], serde_json::json!(-12.0));
    }

    #[test]
    fn an_old_track_without_solo_or_lock_opens() {
        let json = r#"{"id":"6F1D8C64-0000-4000-8000-000000000001","kind":"video","hidden":false,"muted":false,"gainDB":0}"#;
        let track: Track = serde_json::from_str(json).unwrap();
        assert!(!track.solo);
        assert!(!track.locked);
        assert_eq!(track.duck_db, -12.0);
    }

    #[test]
    fn a_project_round_trips() {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        project.clips.push(Clip::new(track, ClipKind::Video, 0.0, 4.0));
        project.sanitize();
        let document = SavedDocument::new(project.clone());
        let text = document.to_json().unwrap();
        let back = SavedDocument::from_json(text.as_bytes()).unwrap();
        assert_eq!(back.version, 1);
        assert_eq!(back.project.clips.len(), 1);
        assert_eq!(back.project.width, 1920);
    }

    #[test]
    fn the_version_is_read_but_optional() {
        let json = r#"{"project":{"width":1920,"height":1080,"fps":30,"settingsLocked":false,"videoTracks":[],"audioTracks":[],"clips":[],"assets":[]}}"#;
        let document = SavedDocument::from_json(json.as_bytes()).unwrap();
        assert_eq!(document.version, 1);
    }

    #[test]
    fn caption_fixes_round_trip_through_swift_and_legacy_windows_array_shapes() {
        let asset = "6F1D8C64-0000-4000-8000-000000000001";
        let fixes = serde_json::json!([
            {"start": 0.5, "text": "corrected"},
            {"start": 1.0, "text": "", "merged": true}
        ]);
        let swift = serde_json::json!([asset, fixes]);
        let legacy = serde_json::json!([[asset.to_ascii_lowercase(), fixes]]);
        for input in [swift.clone(), legacy] {
            let mut document = serde_json::to_value(SavedDocument::new(Project::default())).unwrap();
            document["project"]["captionFixes"] = input;
            let opened = SavedDocument::from_json(document.to_string().as_bytes()).unwrap();
            let saved: serde_json::Value = serde_json::from_str(&opened.to_json().unwrap()).unwrap();
            assert_eq!(
                saved["project"]["captionFixes"],
                swift,
                "writes the macOS array shape"
            );
        }
    }

    #[test]
    fn sanitize_drops_orphans_and_keeps_the_fades_inside() {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        let mut clip = Clip::new(track, ClipKind::Video, -1.0, 3.0);
        clip.fade_in = 5.0;
        project.clips.push(clip);
        project.clips.push(Clip::new(Uuid::new(), ClipKind::Video, 0.0, 2.0));
        project.sanitize();
        assert_eq!(project.clips.len(), 1);
        assert_eq!(project.clips[0].start, 0.0);
        assert_eq!(project.clips[0].fade_in, 3.0);
    }
}
