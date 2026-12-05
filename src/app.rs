//! The application: the shell Editroom's `ContentView` builds, with each panel drawn by its own
//! canvas over one [`Project`].
//!
//! The project is the truth. Panels are handed borrowed rows derived from it every frame, so there
//! is no second copy of the edit to keep in step — an edit changes the project and the next frame
//! shows it, which is how cpui's immediate mode wants it.

use std::path::PathBuf;

use cpui::{App, Color, Rect, Sizing, Ui};

use crate::engine::{Clock, simple_time, timecode};
use crate::model::{
    Clip as ProjectClip, ClipKind as ProjectClipKind, History, MediaAsset, MediaKind, Project,
    TrackKind, Uuid,
};
use crate::theme::{self, AppTheme, ClipKind, Palette, hairline};
use crate::ui::inspector::{self, Inspector};
use crate::ui::library::{self, Library, MediaItem, ThumbLook};
use crate::ui::preview::{self, Preview};
use crate::ui::timeline::{
    self, CaptionBlock, Clip as TimelineClip, StripCell, Timeline, TrackHeader,
};
use crate::ui::title_bar::{self, TitleBar};

/// `PanelLayout.libraryWidth` (`Model/Workspace.swift`), clamped as `ContentView.swift:34` does.
pub const LIBRARY_DEFAULT: f32 = 252.0;
pub const LIBRARY_MIN: f32 = 190.0;
pub const LIBRARY_MAX: f32 = 440.0;
/// `InspectorView.width` (`UI/InspectorView.swift:6`).
pub const INSPECTOR_WIDTH: f32 = inspector::WIDTH;
/// `PanelLayout.timelineHeight` (`Model/Workspace.swift`), clamped as `ContentView.swift:44` does.
pub const TIMELINE_DEFAULT: f32 = 420.0;
pub const TIMELINE_MIN: f32 = 170.0;
/// `ContentView.swift:44`: the timeline may not take more than the window less this.
pub const TIMELINE_TOP_MARGIN: f32 = 240.0;

pub struct EditroomApp {
    pub theme: AppTheme,
    pub system_dark: bool,
    pub library_width: f32,
    pub timeline_height: f32,
    /// The edit. Everything on screen is derived from this.
    pub project: Project,
    pub history: History,
    /// The playhead, and whether it is running.
    pub clock: Clock,
    /// The clips the timeline shows as selected.
    pub selection: Vec<Uuid>,
    /// The media row highlighted in the panel.
    pub media_selection: Option<Uuid>,
    /// Where the project was read from, once it has been saved somewhere.
    pub path: Option<PathBuf>,
    /// Whether the project has changes that are not on disk.
    pub dirty: bool,
    /// A name to show when there is no file yet (--name).
    pub project_label: Option<String>,
    pub search: String,
    pub tool_cut: bool,
    pub snapping: bool,
    pub sticky: bool,
    pub skimming: bool,
    /// How many seconds the lanes show across the window.
    pub seconds_visible: f32,
    /// Set when drawing into memory (`--shot`), where there is no window to ask for its size.
    pub viewport: Option<(f32, f32)>,
    /// The splitters, while one of them is being dragged.
    library_drag: crate::ui::splitter::Drag,
    timeline_drag: crate::ui::splitter::Drag,
    /// The frame the viewer is showing, and the clip and source time it came from.
    pub preview_frame: Option<crate::engine::Rgba>,
    preview_from: Option<(Uuid, i64)>,
    /// Bumped whenever the viewer's picture changes, so the area is redrawn only then.
    pub frame_revision: u64,
    /// The timeline gesture in progress: a click, a drag, a trim, the playhead, a marquee.
    gesture: crate::ui::hit::Gesture,
    /// A Magic plan being played onto the timeline, one edit per beat.
    pub magic_show: Option<crate::magic::Show>,
    /// The timeline's rows, owned: `ui` fills them, `paint` reads them, because the lane area is
    /// a `custom_area` painted after `ui` has returned and cannot borrow the project.
    timeline_rows: TimelineRows,
    /// The captions the caption row draws, worked out from the captioned clip's transcript and
    /// kept until the project asks for different ones. Reading a transcript is a file, so it is
    /// never done per frame.
    captions: CaptionCache,
}

/// One track, owned: what the timeline's header column draws, without borrowing the project.
struct TrackRow {
    name: String,
    kind: ClipKind,
    muted: bool,
    solo: bool,
    locked: bool,
    hidden: bool,
    volume_db: f32,
}

/// The media a clip draws from: its file, the span of it the clip covers, and whether it is there.
struct ClipMedia {
    path: PathBuf,
    /// Where in the source the clip starts, and how much of it it takes, in seconds.
    start: f64,
    span: f64,
    /// Whether the file is on disk. A clip whose media has gone draws its stand-in instead.
    online: bool,
}

/// One clip, owned.
struct ClipRow {
    track: String,
    start: f32,
    duration: f32,
    kind: ClipKind,
    name: String,
    speed: f32,
    selected: bool,
    fade_in: f32,
    fade_out: f32,
    offline: bool,
    gain_db: f32,
    media: Option<ClipMedia>,
}

/// The timeline's rows, owned by the app.
///
/// The panels are normally handed borrowed rows derived from the project every frame (see the
/// module comment). The lanes cannot work that way: they are a `custom_area`, and cpui calls
/// `App::paint` for them after `ui` has returned, so the `Timeline` it draws from has to outlive
/// `ui`'s stack. These rows are the owned form — `ui` refills them from the project each frame and
/// `paint` borrows them to build that `Timeline`. They are a copy of the project, never a second
/// truth: nothing writes to them but `ui`, and the project is still what an edit changes.
#[derive(Default)]
struct TimelineRows {
    tracks: Vec<TrackRow>,
    clips: Vec<ClipRow>,
}

impl TimelineRows {
    /// The headers the panel draws, borrowing the owned rows.
    fn headers(&self) -> Vec<TrackHeader<'_>> {
        self.tracks
            .iter()
            .map(|track| TrackHeader {
                name: &track.name,
                kind: track.kind,
                muted: track.muted,
                solo: track.solo,
                locked: track.locked,
                hidden: track.hidden,
                level: 0.0,
                volume_db: track.volume_db,
            })
            .collect()
    }

    /// The clips the lanes draw, borrowing the owned rows. `media` is the row's index, which is
    /// how the strip and peaks callbacks find the file again.
    fn clips(&self) -> Vec<TimelineClip<'_>> {
        self.clips
            .iter()
            .enumerate()
            .map(|(index, clip)| TimelineClip {
                track: &clip.track,
                start: clip.start,
                duration: clip.duration,
                kind: clip.kind,
                name: &clip.name,
                speed: clip.speed,
                selected: clip.selected,
                fade_in: clip.fade_in,
                fade_out: clip.fade_out,
                offline: clip.offline,
                gain_db: clip.gain_db,
                media: clip.media.as_ref().map(|_| index),
            })
            .collect()
    }

    /// The media behind a clip, by the key it carries.
    fn media(&self, clip: &TimelineClip<'_>) -> Option<&ClipMedia> {
        clip.media
            .and_then(|index| self.clips.get(index))
            .and_then(|row| row.media.as_ref())
    }

    /// [`Timeline::strip`]: `count` pictures of the clip's media across it, a hole where ffmpeg
    /// had none. Nothing is decoded while the file is missing, so the sample project draws its
    /// stand-in without shelling out.
    fn strip(
        &self,
        clip: &TimelineClip<'_>,
        count: usize,
        width: u32,
        height: u32,
    ) -> Vec<Option<StripCell>> {
        let Some(media) = self.media(clip) else {
            return vec![None; count];
        };
        if !media.online || count == 0 || width == 0 || height == 0 {
            return vec![None; count];
        }
        (0..count)
            .map(|cell| {
                let at = media.start + media.span * (cell as f64 / count as f64);
                crate::engine::frame_at(&media.path, at, width, height)
                    .ok()
                    .map(|rgba| StripCell {
                        width: rgba.width,
                        height: rgba.height,
                        pixels: rgba.pixels,
                    })
            })
            .collect()
    }

    /// [`Timeline::peaks`]: the clip's loudness across the span it covers.
    fn peaks(&self, clip: &TimelineClip<'_>, buckets: usize) -> Vec<f32> {
        let Some(media) = self.media(clip) else {
            return Vec::new();
        };
        if !media.online || buckets == 0 {
            return Vec::new();
        }
        crate::engine::waveform(&media.path, buckets, media.start, media.span)
    }
}

/// One caption block, owned: the words it shows and when each of them is heard.
///
/// The row draws these; the app works them out from the transcript beside the captioned clip's
/// media, because a panel that is handed pictures should not also be handed a transcript.
struct CaptionRow {
    start: f32,
    end: f32,
    /// The words, one space apart, in the order they are said.
    text: String,
    /// Each word's span on the timeline, in seconds, in the same order as `text`'s words.
    words: Vec<(f32, f32)>,
}

/// What the caption blocks were worked out from.
///
/// Reading a transcript is a file read and grouping it is not free, so the blocks are kept until
/// the project asks for a different set: the captioned clip moves, is trimmed, is retimed, or
/// names another file.
#[derive(Clone, PartialEq)]
struct CaptionSource {
    clip: Uuid,
    start: f64,
    duration: f64,
    source_start: f64,
    speed: f64,
    path: PathBuf,
}

/// The caption blocks, and where they came from. See [`CaptionSource`].
#[derive(Default)]
struct CaptionCache {
    source: Option<CaptionSource>,
    blocks: Vec<CaptionRow>,
}

impl Default for EditroomApp {
    fn default() -> Self {
        Self::with_sample_project()
    }
}

impl EditroomApp {
    /// An empty editor.
    pub fn new() -> EditroomApp {
        EditroomApp {
            theme: AppTheme::Dark,
            system_dark: true,
            library_width: LIBRARY_DEFAULT,
            timeline_height: TIMELINE_DEFAULT,
            project: Project::default(),
            history: History::new(),
            clock: Clock::new(30.0),
            selection: Vec::new(),
            media_selection: None,
            path: None,
            dirty: false,
            project_label: None,
            search: String::new(),
            tool_cut: false,
            snapping: true,
            sticky: false,
            skimming: false,
            seconds_visible: 54.0,
            viewport: None,
            library_drag: crate::ui::splitter::Drag::default(),
            timeline_drag: crate::ui::splitter::Drag::default(),
            preview_frame: None,
            preview_from: None,
            frame_revision: 0,
            gesture: crate::ui::hit::Gesture::new(),
            magic_show: None,
            timeline_rows: TimelineRows::default(),
            captions: CaptionCache::default(),
        }
    }

    /// The editor with the sample edit `design/redesign-mock.png` shows, so `--shot` can be
    /// compared with the design before anything has been imported.
    pub fn with_sample_project() -> EditroomApp {
        let mut app = EditroomApp::new();
        let mut project = Project::default();
        project.clips.clear();

        // Four pieces of media, named as the design names them.
        let names: [(&str, MediaKind, f64, i64, i64, ThumbLook); 4] = [
            ("Ridge walk", MediaKind::Video, 42.0, 3840, 2160, ThumbLook::Mountains),
            ("Golden hour", MediaKind::Video, 66.0, 3840, 2160, ThumbLook::Warm),
            ("Interview A", MediaKind::Video, 378.0, 1920, 1080, ThumbLook::Portrait),
            ("Score v2", MediaKind::Audio, 192.0, 0, 0, ThumbLook::Wave),
        ];
        for (name, kind, duration, width, height, _) in names {
            let extension = match kind {
                MediaKind::Audio => "wav",
                _ => "mov",
            };
            project.assets.push(MediaAsset {
                id: Uuid::new(),
                path: format!("/footage/{name}.{extension}"),
                relative_path: None,
                playable_path: None,
                name: name.to_owned(),
                kind,
                duration,
                width,
                height,
                fps: 24.0,
                has_audio: matches!(kind, MediaKind::Video),
                bookmark: None,
            });
        }

        let v1 = project.video_tracks[0].id;
        let v2 = project.video_tracks[1].id;
        let a1 = project.audio_tracks[0].id;
        let a2 = project.audio_tracks[1].id;
        project.audio_tracks[0].gain_db = -3.0;

        let mut clip = |track: Uuid, start: f64, duration: f64, kind: ProjectClipKind, name: &str, asset: Option<&str>| {
            let mut clip = ProjectClip::new(track, kind, start, duration);
            clip.asset_id = asset.and_then(|name| {
                project.assets.iter().find(|a| a.name == name).map(|a| a.id)
            });
            if kind == ProjectClipKind::Text {
                clip.text.string = name.to_owned();
            }
            clip
        };
        let golden = project.assets[1].id;
        let ridge = project.assets[0].id;
        let interview = project.assets[2].id;
        let score = project.assets[3].id;
        let _ = (golden, ridge, interview, score);

        let mut title = clip(v2, 11.0, 5.0, ProjectClipKind::Text, "The Coast", None);
        title.color = crate::model::Rgba::new(0.16, 0.16, 0.2, 1.0);

        let mut ridge_clip = clip(v1, 8.0, 12.0, ProjectClipKind::Video, "Ridge walk", Some("Ridge walk"));
        ridge_clip.speed = 2.0;
        ridge_clip.gain_db = -3.0;
        ridge_clip.grade = Some(crate::model::ColorGrade::default());
        ridge_clip.transform = Some(crate::model::ClipTransform {
            scale: 1.12,
            x: 0.0,
            y: -64.0 / 1080.0,
            ..Default::default()
        });

        let mut score_clip = clip(a2, 0.0, 50.0, ProjectClipKind::Audio, "Score v2", Some("Score v2"));
        score_clip.fade_in = 1.5;
        score_clip.fade_out = 2.5;

        let selected = ridge_clip.id;
        project.clips = vec![
            title,
            clip(v1, 0.0, 8.0, ProjectClipKind::Video, "Golden hour", Some("Golden hour")),
            ridge_clip,
            clip(v1, 20.0, 15.0, ProjectClipKind::Video, "Interview A", Some("Interview A")),
            clip(a1, 20.0, 15.0, ProjectClipKind::Audio, "Interview A", Some("Interview A")),
            score_clip,
        ];

        app.clock = Clock::new(project.fps);
        app.clock.seek(12.0);
        app.project = project;
        app.selection = vec![selected];
        app.media_selection = app.project.assets.first().map(|asset| asset.id);
        app
    }

    pub fn palette(&self) -> Palette {
        self.theme.palette(self.system_dark)
    }

    fn is_light(&self) -> bool {
        self.theme.is_light(self.system_dark)
    }

    /// The timeline's height for a window this tall (`ContentView.swift:44`).
    fn timeline_height_for(&self, window_height: f32) -> f32 {
        let ceiling = (window_height - TIMELINE_TOP_MARGIN).max(TIMELINE_MIN);
        self.timeline_height.min(ceiling).max(TIMELINE_MIN)
    }

    /// A vertical hairline between two panels (`UI/Theme.swift:441`).
    fn v_hairline(&self, ui: &mut Ui<'_>, p: Palette) {
        ui.canvas(1.0, Sizing::FILL).paint(move |mut painter| {
            let (w, h) = painter.size();
            painter.rect(Rect::new(0.0, 0.0, w, h), hairline(p, false));
        });
    }

    /// The selected clip, if exactly one is.
    pub fn active_clip(&self) -> Option<&ProjectClip> {
        match self.selection.as_slice() {
            [id] => self.project.clip(*id),
            _ => None,
        }
    }

    /// The name of the track a clip sits on: V1, V2, A1, A2 …
    fn track_name(&self, track: Uuid) -> String {
        if let Some(index) = self.project.video_tracks.iter().position(|t| t.id == track) {
            return format!("V{}", index + 1);
        }
        if let Some(index) = self.project.audio_tracks.iter().position(|t| t.id == track) {
            return format!("A{}", index + 1);
        }
        String::new()
    }

    /// A media row's second line: its length and its picture's size, or just its kind for sound.
    /// (The media panel's own formatting, `UI/LibraryView.swift`.)
    fn media_detail(asset: &MediaAsset) -> String {
        let length = simple_time(asset.duration);
        match asset.kind {
            MediaKind::Audio => format!("{length} · Audio"),
            MediaKind::Image => format!("{length} · {}×{}", asset.width, asset.height),
            MediaKind::Video => format!("{length} · {}×{}", asset.width, asset.height),
        }
    }

    /// Which of the panel's drawn stand-ins to use for an asset whose real picture has not been
    /// decoded yet. Once a thumbnail is available this goes away.
    fn thumb_look(asset: &MediaAsset) -> ThumbLook {
        match asset.kind {
            MediaKind::Audio => ThumbLook::Wave,
            MediaKind::Image => ThumbLook::Portrait,
            MediaKind::Video => {
                if asset.width > asset.height {
                    ThumbLook::Mountains
                } else {
                    ThumbLook::Portrait
                }
            }
        }
    }

    /// The clip kind the timeline draws with.
    fn timeline_kind(kind: ProjectClipKind) -> ClipKind {
        match kind {
            ProjectClipKind::Video => ClipKind::Video,
            ProjectClipKind::Audio => ClipKind::Audio,
            ProjectClipKind::Image => ClipKind::Image,
            ProjectClipKind::Text => ClipKind::Text,
            ProjectClipKind::Solid => ClipKind::Solid,
        }
    }

    /// Refills [`EditroomApp::timeline_rows`] from the project, once per frame.
    ///
    /// The rows are what the timeline's canvases are drawn from in `ui`, and what the lane area is
    /// drawn from in `paint`; both get the same borrows, so the two halves of the panel can never
    /// disagree. Everything here is derived from the project and nothing is written back to it.
    fn fill_timeline_rows(&mut self) {
        let mut tracks: Vec<TrackRow> = Vec::new();
        // V1 is the bottom video track, so the rows read top-down from the last one.
        for (index, track) in self.project.video_tracks.iter().rev().enumerate() {
            tracks.push(TrackRow {
                name: format!("V{}", self.project.video_tracks.len() - index),
                kind: ClipKind::Video,
                muted: track.muted,
                solo: track.solo,
                locked: track.locked,
                hidden: track.hidden,
                volume_db: track.gain_db as f32,
            });
        }
        for (index, track) in self.project.audio_tracks.iter().enumerate() {
            tracks.push(TrackRow {
                name: format!("A{}", index + 1),
                kind: ClipKind::Audio,
                muted: track.muted,
                solo: track.solo,
                locked: track.locked,
                hidden: track.hidden,
                volume_db: track.gain_db as f32,
            });
        }

        let mut clips: Vec<ClipRow> = Vec::with_capacity(self.project.clips.len());
        for clip in &self.project.clips {
            let asset = clip.asset_id.and_then(|id| self.project.asset(id));
            let path = asset.map(|asset| PathBuf::from(asset.url()));
            let online = path
                .as_ref()
                .is_some_and(|path| path.exists());
            clips.push(ClipRow {
                track: self.track_name(clip.track_id),
                start: clip.start as f32,
                duration: clip.duration as f32,
                kind: EditroomApp::timeline_kind(clip.kind),
                name: self.clip_name(clip),
                speed: clip.speed as f32,
                selected: self.selection.contains(&clip.id),
                fade_in: clip.fade_in as f32,
                fade_out: clip.fade_out as f32,
                // A clip is offline when its project was opened from disk and the file it names
                // is no longer there. The sample project's media never existed.
                offline: self.path.is_some() && path.as_ref().is_some_and(|path| !path.exists()),
                gain_db: clip.gain_db as f32,
                media: path.map(|path| ClipMedia {
                    path,
                    start: clip.source_start,
                    span: clip.duration * clip.speed,
                    online,
                }),
            });
        }

        self.timeline_rows.tracks = tracks;
        self.timeline_rows.clips = clips;
        self.fill_captions();
    }

    /// The captioned clip's source, when the project has one: the first clip that asks to be
    /// captioned, where it sits on the timeline and in its file, and the file itself.
    fn caption_source(&self) -> Option<CaptionSource> {
        let clip = self
            .project
            .clips
            .iter()
            .find(|clip| clip.captioned == Some(true))?;
        let asset = clip.asset_id.and_then(|id| self.project.asset(id))?;
        Some(CaptionSource {
            clip: clip.id,
            start: clip.start,
            duration: clip.duration,
            source_start: clip.source_start,
            speed: clip.speed,
            path: PathBuf::from(asset.url()),
        })
    }

    /// Fills the caption blocks, if the project asks for a set that is not already in hand.
    ///
    /// The words come from the transcript cached beside the media (`--transcribe` writes it), and
    /// are grouped the way `engine::captions` groups them for the burn-in. No transcript, or a
    /// media file that is gone, leaves the row empty rather than wrong.
    fn fill_captions(&mut self) {
        let source = self.caption_source();
        if self.captions.source == source {
            return;
        }
        let blocks = match &source {
            Some(source) if source.path.exists() => {
                match crate::engine::transcribe::load_cached(&source.path) {
                    Some(transcript) => group_captions(
                        &transcript.words,
                        source.start,
                        source.start + source.duration,
                        source.source_start,
                        source.speed,
                    ),
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        };
        self.captions.source = source;
        self.captions.blocks = blocks;
    }

    /// The blocks the caption row draws this frame, borrowing the cache.
    ///
    /// `None` is a sequence with no caption track, which leaves the row off the timeline
    /// altogether (`TimelineLayout.captionSpace`). The word under the playhead is the lit one, and
    /// only when the sequence lights its words at all.
    fn caption_rows(&self, playhead: f32) -> Option<Vec<CaptionBlock<'_>>> {
        let track = self.project.captions?;
        Some(
            self.captions
                .blocks
                .iter()
                .map(|block| CaptionBlock {
                    start: block.start,
                    end: block.end,
                    text: &block.text,
                    lit: if track.style.highlight && playhead >= block.start && playhead < block.end {
                        block
                            .words
                            .iter()
                            .position(|(start, end)| playhead >= *start && playhead < *end)
                    } else {
                        None
                    },
                })
                .collect(),
        )
    }

    /// The caption look the inspector's CAPTIONS group shows, when the sequence has captions.
    fn caption_panel(&self) -> Option<inspector::Captions> {
        let track = self.project.captions?;
        let style = track.style;
        Some(inspector::Captions {
            size: style.size,
            y: style.y,
            highlight: style.highlight,
            text: canvas_colour(style.text_color),
            highlight_colour: canvas_colour(style.highlight_color),
            outline: style.outline,
        })
    }
}

impl App for EditroomApp {
    /// The viewer's picture, and the timeline's lanes. `custom_area` hands each area's rectangle
    /// here, and what it draws goes straight into the window's pixels: the decoded frame for the
    /// viewer, the clips for the lanes.
    fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: Rect) {
        if tag == crate::ui::screen::TAG {
            let title = self.title_at(self.clock.time());
            let screen = crate::ui::screen::Screen {
                palette: self.palette(),
                picture: self.preview_frame.as_ref(),
                title: &title,
                empty: "No clip in the viewer",
            };
            crate::ui::screen::draw(frame, rect, &screen);
            return;
        }
        if tag == timeline::LANES_TAG {
            // The rows `ui` filled this frame, borrowed for as long as this frame's `Timeline`.
            let rows = &self.timeline_rows;
            let headers = rows.headers();
            let clips = rows.clips();
            let strip = |clip: &TimelineClip<'_>, count: usize, width: u32, height: u32| {
                rows.strip(clip, count, width, height)
            };
            let peaks =
                |clip: &TimelineClip<'_>, buckets: usize| rows.peaks(clip, buckets);
            // The caption row's blocks, with the word under the playhead lit.
            let caption_blocks = self.caption_rows(self.clock.time() as f32);
            let timeline = Timeline {
                palette: self.palette(),
                tracks: &headers,
                clips: &clips,
                seconds_visible: self.seconds_visible,
                playhead: self.clock.time() as f32,
                snapping: self.snapping,
                sticky: self.sticky,
                skimming: self.skimming,
                tool_cut: self.tool_cut,
                strip: Some(&strip),
                peaks: Some(&peaks),
                caption_blocks: caption_blocks.as_deref(),
            };
            timeline::paint_lanes(frame, rect, &timeline);
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let p = self.palette();
        let (win_w, window_h) = self.viewport.unwrap_or_else(|| ui.window_size());
        let _ = win_w;
        let focused = ui.window_focused();
        let _ = self.is_light();

        // The clock, one frame's worth of time. cpui asks for input-driven frames; while playing
        // it is asked to come back as fast as the display allows.
        if self.clock.is_playing() {
            let range = Clock::range(&self.project);
            self.clock.tick(1.0 / 60.0, range);
            ui.request_repaint();
        }

        let time = self.clock.time();
        let duration = self.project.duration();
        let title = self.project_title();
        let state = if self.dirty { Some("Edited") } else { None };
        self.ensure_frame(time);

        // A Magic plan plays one edit per beat: the clock says which are due, each is applied as
        // its own undoable step, and the window keeps asking for frames until the show is over.
        if self.magic_show.is_some() {
            let now = std::time::Instant::now();
            let mut due = Vec::new();
            let mut finished = false;
            if let Some(show) = self.magic_show.as_mut() {
                due = show.tick(now);
                finished = !show.is_running();
            }
            let mut done_lines = Vec::new();
            for index in due {
                let edit = self
                    .magic_show
                    .as_ref()
                    .and_then(|show| show.edits.get(index))
                    .cloned();
                if let Some(edit) = edit {
                    let step =
                        crate::magic::apply(&mut self.project, &mut self.history, &[edit]);
                    done_lines.extend(step.done);
                }
            }
            if !done_lines.is_empty() {
                self.dirty = true;
            }
            if finished {
                self.magic_show = None;
            } else {
                ui.request_repaint();
            }
        }

        // The timeline's pointer handling: press, drag, release. The gesture decides what a click
        // means (select, playhead, trim, marquee) and reports only what changed.
        {
            let geometry = self.timeline_geometry(win_w, window_h);
            let pps = geometry.pps;
            let pointer = ui.pointer();
            let (pressed, released, down) = (
                ui.input().pressed,
                ui.input().released,
                ui.input().down,
            );
            if let Some(point) = pointer {
                if pressed && !self.gesture.is_active() {
                    self.gesture.set_geometry(&geometry);
                    let hit = crate::ui::hit::hit_test(&self.project, &geometry, point);
                    let step = self.gesture.press(&self.project, &hit, point, pps);
                    self.apply_step(step, pps);
                } else if self.gesture.is_active() && down {
                    let step = self.gesture.drag(point, pps);
                    self.apply_step(step, pps);
                }
            }
            if released && self.gesture.is_active() {
                let step = self.gesture.release();
                self.apply_step(step, pps);
            }
        }

        ui.column().w_fill().h_fill().gap(0).bg(p.bg_c()).children(|ui| {
            // The title bar drags the window, being drawn rather than given by the system.
            ui.container(cpui::Style::row().w_fill().h(title_bar::HEIGHT))
                .drag_window()
                .children(|ui| {
                    title_bar::draw(
                        ui,
                        TitleBar {
                            palette: p,
                            title: &title,
                            state: state.as_deref(),
                            progress: None,
                            focused,
                        },
                    );
                });

            ui.row().w_fill().h_fill().gap(0).children(|ui| {
                // The media panel: one row per asset, the selected one lit.
                {
                    let details: Vec<String> = self
                        .project
                        .assets
                        .iter()
                        .map(EditroomApp::media_detail)
                        .collect();
                    let items: Vec<MediaItem<'_>> = self
                        .project
                        .assets
                        .iter()
                        .zip(details.iter())
                        .map(|(asset, detail)| MediaItem {
                            name: &asset.name,
                            detail,
                            selected: self.media_selection == Some(asset.id),
                            look: EditroomApp::thumb_look(asset),
                        })
                        .collect();
                    library::draw(
                        ui,
                        self.library_width,
                        Library {
                            palette: p,
                            items: &items,
                            search: &self.search,
                            hovered: None,
                            drop_hover: false,
                        },
                    );
                }
                // The splitter between the media panel and the viewer.
                if let Some(x) = crate::ui::splitter::vertical(ui, p, &mut self.library_drag) {
                    self.library_width =
                        (x - crate::ui::splitter::HIT * 0.5).clamp(LIBRARY_MIN, LIBRARY_MAX);
                }
                // The viewer: the picture is a `custom_area` painted from a decoded frame, the
                // transport under it a canvas.
                {
                    let preview = Preview {
                        palette: p,
                        timecode: &timecode(time, self.project.fps),
                        duration: &timecode(duration, self.project.fps),
                        playing: self.clock.is_playing(),
                        looped: self.clock.looped,
                        fit: "Fit",
                        picture: true,
                        title: "",
                    };
                    ui.column().w_fill().h_fill().gap(0).children(|ui| {
                        ui.custom_area(crate::ui::screen::TAG, Sizing::FILL, Sizing::FILL)
                            .opaque()
                            .revision(self.frame_revision);
                        preview::transport(ui, preview);
                    });
                }
                self.v_hairline(ui, p);
                {
                    // The inspector reads the one selected clip, or says nothing is selected.
                    let active = self.active_clip().cloned();
                    let name = active
                        .as_ref()
                        .map(|clip| self.clip_name(clip))
                        .unwrap_or_default();
                    let detail = active
                        .as_ref()
                        .map(|clip| {
                            format!(
                                "{} · {}",
                                self.track_name(clip.track_id),
                                timecode(clip.start, self.project.fps)
                            )
                        })
                        .unwrap_or_default();
                    let transform = active.as_ref().and_then(|clip| clip.transform);
                    inspector::draw(
                        ui,
                        Inspector {
                            palette: p,
                            clip_name: &name,
                            clip_detail: &detail,
                            speed: active.as_ref().map(|clip| clip.speed as f32).unwrap_or(1.0),
                            volume_db: active.as_ref().map(|clip| clip.gain_db as f32).unwrap_or(0.0),
                            scale: transform.map(|t| t.scale as f32).unwrap_or(1.0),
                            offset_x: transform.map(|t| (t.x * 1920.0).round() as i32).unwrap_or(0),
                            offset_y: transform.map(|t| (t.y * 1080.0).round() as i32).unwrap_or(0),
                            captions: self.caption_panel(),
                        },
                    );
                }
            });

            // The splitter between the editor and the timeline.
            if let Some(y) = crate::ui::splitter::horizontal(ui, p, &mut self.timeline_drag) {
                let ceiling = (window_h - TIMELINE_TOP_MARGIN).max(TIMELINE_MIN);
                self.timeline_height = (window_h - y).clamp(TIMELINE_MIN, ceiling);
            }
            {
                // The timeline's rows, top row first: video bottom-up, then audio top-down.
                // They are owned, because the lane area `paint` fills reads them after this
                // function has returned: see `TimelineRows`.
                self.fill_timeline_rows();
                let headers = self.timeline_rows.headers();
                let clips = self.timeline_rows.clips();
                let caption_blocks = self.caption_rows(time as f32);
                timeline::draw(
                    ui,
                    self.timeline_height_for(window_h),
                    &Timeline {
                        palette: p,
                        tracks: &headers,
                        clips: &clips,
                        seconds_visible: self.seconds_visible,
                        playhead: time as f32,
                        snapping: self.snapping,
                        sticky: self.sticky,
                        skimming: self.skimming,
                        tool_cut: self.tool_cut,
                        // The lanes are painted by `App::paint`, which asks for these itself;
                        // the toolbar, the ruler and the headers draw no pictures.
                        strip: None,
                        peaks: None,
                        caption_blocks: caption_blocks.as_deref(),
                    },
                );
            }
        });
    }
}

impl EditroomApp {
    /// What the title bar shows: the project's file name, or "Untitled".
    pub fn project_title(&self) -> String {
        if let Some(label) = &self.project_label {
            return label.clone();
        }
        self.path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    /// A clip's name: its text when it is a title, else its asset's name.
    pub fn clip_name(&self, clip: &ProjectClip) -> String {
        if clip.kind == ProjectClipKind::Text {
            return clip.text.string.clone();
        }
        clip.asset_id
            .and_then(|id| self.project.asset(id))
            .map(|asset| asset.name.clone())
            .unwrap_or_else(|| "Clip".to_owned())
    }

    /// The clip playing at `time` on the highest video track that has one there, which is what the
    /// viewer shows. Titles are skipped: they draw over the picture rather than being it.
    pub fn picture_clip_at(&self, time: f64) -> Option<&ProjectClip> {
        let mut best: Option<(&ProjectClip, usize)> = None;
        for clip in &self.project.clips {
            if !matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image) {
                continue;
            }
            if time < clip.start || time >= clip.end() || clip.is_freeze() {
                continue;
            }
            if clip.asset_id.is_none() {
                continue;
            }
            let layer = self
                .project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id)
                .unwrap_or(0);
            if best.is_none_or(|(_, top)| layer >= top) {
                best = Some((clip, layer));
            }
        }
        best.map(|(clip, _)| clip)
    }

    /// Where in its source the clip is at `time` seconds on the timeline.
    pub fn source_time_at(clip: &ProjectClip, time: f64) -> f64 {
        let into = (time - clip.start).max(0.0) * clip.speed;
        clip.source_start + into
    }

    /// Decodes the frame the playhead is on, if it is on a different one than last time. The
    /// viewer is one frame of the picture, not a stream: at 1280 pixels on the long side ffmpeg
    /// answers in tens of milliseconds, which is what makes scrubbing feel immediate.
    pub fn ensure_frame(&mut self, time: f64) {
        let Some(clip) = self.picture_clip_at(time) else {
            if self.preview_frame.is_some() {
                self.preview_frame = None;
                self.preview_from = None;
                self.frame_revision += 1;
            }
            return;
        };
        let source = EditroomApp::source_time_at(clip, time);
        // Which frame of the source this is, so a scrub inside one frame does not decode again.
        let frame_index = (source * clip.speed.max(1.0) * 1000.0).round() as i64;
        let key = (clip.id, frame_index);
        if self.preview_from == Some(key) {
            return;
        }
        let Some(asset) = clip.asset_id.and_then(|id| self.project.asset(id)) else {
            return;
        };
        let path = std::path::PathBuf::from(asset.url());
        match crate::engine::frame_at(&path, source, 1280, 1280) {
            Ok(rgba) => {
                self.preview_frame = Some(rgba);
                self.preview_from = Some(key);
                self.frame_revision += 1;
            }
            Err(_) => {
                // A file that cannot be read now leaves the viewer empty rather than stale.
                if self.preview_frame.is_some() {
                    self.preview_frame = None;
                    self.preview_from = None;
                    self.frame_revision += 1;
                }
            }
        }
    }

    /// Runs one event of a timeline gesture: the click's selection, the playhead's new place, a
    /// trim, or clips moved on release. Each change to the project is one undoable step.
    fn apply_step(&mut self, step: crate::ui::hit::GestureStep, pps: f32) {
        if step.is_empty() {
            return;
        }
        if let Some(selection) = step.select {
            self.media_selection = selection
                .first()
                .and_then(|id| self.project.clip(*id))
                .and_then(|clip| clip.asset_id);
            self.selection = selection;
        }
        if let Some(time) = step.seek {
            self.clock.seek(time.clamp(0.0, self.project.duration().max(0.0)));
        }
        if let Some((ids, delta)) = step.move_by {
            let points = crate::ui::hit::snap_points(&self.project, self.clock.time(), &ids);
            self.history.mutate(&mut self.project, |project| {
                crate::ui::hit::apply_move_snapped(project, &ids, delta, &points, pps);
            });
            self.dirty = true;
        }
        if let Some((id, start, duration)) = step.trim {
            let points = crate::ui::hit::snap_points(&self.project, self.clock.time(), &[id]);
            self.history.mutate(&mut self.project, |project| {
                crate::ui::hit::apply_trim_snapped(project, id, start, duration, &points, pps);
            });
            self.dirty = true;
        }
    }

    /// The timeline's geometry this frame: where the lanes start, how many pixels a second takes,
    /// and where each track's row sits in the window.
    fn timeline_geometry(&self, window_w: f32, window_h: f32) -> crate::ui::hit::TimelineGeometry {
        let lane_x = timeline::HEADER_WIDTH;
        let lane_w = (window_w - lane_x).max(1.0);
        let pps = lane_w / self.seconds_visible.max(0.001);
        let top = window_h - self.timeline_height_for(window_h) + timeline::TOOLBAR + timeline::RULER;
        crate::ui::hit::TimelineGeometry::from_project(&self.project, pps, top)
    }

    /// The text of the highest title playing at `time`, which the viewer draws over the picture.
    pub fn title_at(&self, time: f64) -> String {
        let mut best: Option<(&ProjectClip, usize)> = None;
        for clip in &self.project.clips {
            if clip.kind != ProjectClipKind::Text
                || time < clip.start
                || time >= clip.end()
            {
                continue;
            }
            // Video tracks are bottom-up, so a higher index is higher on screen.
            let layer = self
                .project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id)
                .unwrap_or(0);
            if best.is_none_or(|(_, top)| layer >= top) {
                best = Some((clip, layer));
            }
        }
        best.map(|(clip, _)| clip.text.string.clone()).unwrap_or_default()
    }

    /// Opens a `.room` file, replacing the project.
    pub fn open(&mut self, path: PathBuf) -> Result<(), crate::model::file::FileError> {
        let document = crate::model::file::load(&path)?;
        self.clock = Clock::new(document.project.fps);
        self.project = document.project;
        self.history.clear();
        self.selection.clear();
        self.media_selection = None;
        self.dirty = false;
        self.path = Some(path);
        Ok(())
    }

    /// Saves the project, remembering where.
    pub fn save(&mut self) -> Result<(), crate::model::file::FileError> {
        let Some(path) = self.path.clone() else {
            return Err(crate::model::file::FileError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the project has no file yet",
            )));
        };
        crate::model::file::save(&path, &mut self.project)?;
        self.dirty = false;
        Ok(())
    }

    /// Imports a file into the media panel, reading what it is first. Returns whether it was media.
    pub fn import(&mut self, path: &std::path::Path) -> bool {
        let kind = match crate::engine::probe(path) {
            Ok(info) => info,
            Err(_) => return false,
        };
        let asset = kind.to_asset();
        let asset_id = asset.id;
        self.history.mutate(&mut self.project, |project| {
            project.assets.push(asset);
        });
        self.media_selection = Some(asset_id);
        self.dirty = true;
        true
    }
}

/// Kept for the settings window and the tests: the palette a theme paints with.
pub fn palette_for(theme: AppTheme) -> Palette {
    theme.palette(true)
}

// ——— The caption row's blocks, from a transcript ———

/// `captions::HOLD` (`src/engine/captions.rs:51`): how long a caption stays after its last word.
const CAPTION_HOLD: f64 = 0.25;
/// `captions::LEAST` (`src/engine/captions.rs:52`): the shortest a caption is on screen.
const CAPTION_LEAST: f64 = 0.6;

/// One word, with where it is heard on the timeline (`captions::Placed`).
#[derive(Debug, Clone)]
struct Placed {
    start: f64,
    end: f64,
    text: String,
}

/// The caption blocks a transcript makes inside one clip.
///
/// This is `engine::captions`' grouping (`captions.rs:185`-`325`) worked out again on this side:
/// the engine keeps its own version of the rule to itself, and the row needs the words' times as
/// well as the words, so it can light the one being said. The rules are the same ones the burn-in
/// follows — the words whose middle is inside the clip, runs of talking broken by a
/// [`crate::engine::captions::PAUSE`] or a finished sentence, and each run cut into as few even
/// phrases as keep every one of them within the character and time limits.
fn group_captions(
    words: &[crate::engine::transcribe::Word],
    clip_start: f64,
    clip_end: f64,
    source_start: f64,
    speed: f64,
) -> Vec<CaptionRow> {
    if !(clip_end > clip_start) {
        return Vec::new();
    }
    // The part of the file the clip covers, in file seconds.
    let source_end = source_start + (clip_end - clip_start) * speed;
    // A time in the file, as a time on the timeline, kept inside the clip.
    let at = |source: f64| (clip_start + (source - source_start) / speed).clamp(clip_start, clip_end);

    // The words heard in the clip: most of the word has to be inside it.
    let mut heard: Vec<Placed> = Vec::new();
    for word in words {
        if !(word.start.is_finite() && word.end.is_finite()) {
            continue;
        }
        let middle = (word.start + word.end) / 2.0;
        if middle < source_start || middle >= source_end {
            continue;
        }
        let text = word.text.trim();
        let start = at(word.start.max(source_start));
        let end = at(word.end.min(source_end));
        if text.is_empty() || end <= start {
            continue;
        }
        heard.push(Placed {
            start,
            end,
            text: text.to_owned(),
        });
    }
    heard.sort_by(|a, b| a.start.total_cmp(&b.start));

    // Runs of talking: a pause, or a finished sentence, starts a new one.
    let mut runs: Vec<Vec<Placed>> = Vec::new();
    for word in heard {
        let joins = runs
            .last()
            .and_then(|run| run.last())
            .is_some_and(|last| word.start - last.end < crate::engine::captions::PAUSE && !ends_sentence(&last.text));
        if joins {
            if let Some(run) = runs.last_mut() {
                run.push(word);
            }
        } else {
            runs.push(vec![word]);
        }
    }

    let groups: Vec<Vec<Placed>> = runs.iter().flat_map(|run| phrases(run)).collect();

    let mut out: Vec<CaptionRow> = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        // Held a moment after the last word, never into the next caption or past the clip.
        let next = groups.get(i + 1).map_or(clip_end, |next| next[0].start);
        let end = next
            .min(clip_end)
            .min((last.end + CAPTION_HOLD).max(first.start + CAPTION_LEAST))
            .max(last.end);
        out.push(CaptionRow {
            start: first.start as f32,
            end: end as f32,
            text: group
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            words: group
                .iter()
                .map(|word| (word.start as f32, word.end as f32))
                .collect(),
        });
    }
    out
}

/// Whether a word finishes a sentence, so the next one starts a fresh caption.
fn ends_sentence(text: &str) -> bool {
    text.ends_with('.') || text.ends_with('?') || text.ends_with('!')
}

/// A run of talking cut into as few even phrases as keep each within the character and time
/// limits, each cut at the word nearest an even share, a little nearer after a comma.
fn phrases(run: &[Placed]) -> Vec<Vec<Placed>> {
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return Vec::new();
    };
    // Characters up to the end of each word, the way the caption is written.
    let mut ends: Vec<usize> = Vec::with_capacity(run.len());
    let mut total = 0;
    for (i, word) in run.iter().enumerate() {
        total += word.text.chars().count() + usize::from(i > 0);
        ends.push(total);
    }
    let by_chars =
        (total as f64 / crate::engine::captions::MAX_CHARS as f64).ceil() as usize;
    let by_time = (((last.end - first.start) / crate::engine::captions::MAX_SECONDS).ceil().max(1.0))
        as usize;
    let n = run.len().min(usize::max(by_chars, by_time).max(1));
    if n <= 1 {
        return vec![run.to_vec()];
    }

    let mut cuts: Vec<usize> = Vec::new();
    let mut from = 0;
    for k in 1..n {
        let target = total as f64 * k as f64 / n as f64;
        // Cut after word i, leaving a word for each phrase still to come.
        let Some(upper) = run.len().checked_sub(n - k + 1) else {
            break;
        };
        if from > upper {
            break;
        }
        let mut best: Option<usize> = None;
        let mut best_score = f64::INFINITY;
        for i in from..=upper {
            let mut score = (ends[i] as f64 - target).abs();
            if run[i].text.ends_with(',') {
                score -= 6.0;
            }
            if score < best_score {
                best_score = score;
                best = Some(i);
            }
        }
        let Some(best) = best else { break };
        cuts.push(best);
        from = best + 1;
        if from >= run.len() {
            break;
        }
    }

    let mut out: Vec<Vec<Placed>> = Vec::new();
    let mut start = 0;
    cuts.push(run.len() - 1);
    for cut in cuts {
        if cut < start {
            continue;
        }
        out.push(run[start..=cut].to_vec());
        start = cut + 1;
    }
    out
}

/// A project colour as the canvas draws it.
fn canvas_colour(colour: crate::model::Rgba) -> Color {
    Color {
        r: colour.r as f32,
        g: colour.g as f32,
        b: colour.b as f32,
        a: colour.a as f32,
    }
}

#[allow(dead_code)]
fn _assert_theme_is_public() {
    let _ = theme::cpui_theme(Palette::DARK);
    let _ = Color::hex(0);
    let _: Option<TrackKind> = None;
}

#[cfg(test)]
mod wiring_tests {
    //! The window cannot be opened in this environment, so the wiring between pointer, gesture and
    //! project is exercised here instead: the same calls ui() makes, with hand-made coordinates.

    use super::*;
    use crate::ui::hit;

    const W: f32 = 1480.0;
    const H: f32 = 900.0;

    fn app() -> EditroomApp {
        EditroomApp::with_sample_project()
    }

    /// A point in the middle of clip, in window coordinates.
    fn middle_of(app: &EditroomApp, clip: &ProjectClip) -> (f32, f32) {
        let geometry = app.timeline_geometry(W, H);
        let row = geometry.row(clip.track_id).expect("the clip's row");
        let x = geometry.x_of(clip.start + clip.duration / 2.0);
        let y = row.y + row.height / 2.0;
        (x, y)
    }

    /// Presses, drags and releases as the window would, returning what the project looks like after.
    fn gesture_at(app: &mut EditroomApp, from: (f32, f32), to: (f32, f32)) {
        let geometry = app.timeline_geometry(W, H);
        let pps = geometry.pps;
        app.gesture.set_geometry(&geometry);
        let hit = hit::hit_test(&app.project, &geometry, from);
        let step = app.gesture.press(&app.project, &hit, from, pps);
        app.apply_step(step, pps);
        let step = app.gesture.drag(to, pps);
        app.apply_step(step, pps);
        let step = app.gesture.release();
        app.apply_step(step, pps);
    }

    #[test]
    fn pressing_a_clip_selects_it() {
        let mut app = app();
        app.selection.clear();
        let clip = app
            .project
            .clips
            .iter()
            .find(|clip| clip.kind == ProjectClipKind::Video)
            .cloned()
            .expect("a clip");
        let at = middle_of(&app, &clip);
        let geometry = app.timeline_geometry(W, H);
        app.gesture.set_geometry(&geometry);
        let hit = hit::hit_test(&app.project, &geometry, at);
        let step = app.gesture.press(&app.project, &hit, at, geometry.pps);
        app.apply_step(step, geometry.pps);
        assert_eq!(app.selection, vec![clip.id]);
    }

    #[test]
    fn pressing_empty_lane_clears_the_selection() {
        let mut app = app();
        app.selection = app.project.clips.iter().map(|clip| clip.id).collect();
        let geometry = app.timeline_geometry(W, H);
        app.gesture.set_geometry(&geometry);
        let row = geometry.rows.first().expect("a row").clone();
        // Far to the right of everything, on the first row.
        let at = (geometry.lane_x + 600.0, row.y + row.height / 2.0);
        let hit = hit::hit_test(&app.project, &geometry, at);
        let step = app.gesture.press(&app.project, &hit, at, geometry.pps);
        app.apply_step(step, geometry.pps);
        assert!(app.selection.is_empty());
    }

    #[test]
    fn pressing_the_ruler_moves_the_playhead() {
        let mut app = app();
        let geometry = app.timeline_geometry(W, H);
        let at = (geometry.lane_x + 200.0, geometry.top - 8.0);
        app.gesture.set_geometry(&geometry);
        let hit = hit::hit_test(&app.project, &geometry, at);
        let step = app.gesture.press(&app.project, &hit, at, geometry.pps);
        app.apply_step(step, geometry.pps);
        assert!(app.clock.time() > 0.0, "the playhead should have moved");
    }

    #[test]
    fn dragging_a_clip_moves_it_on_the_project() {
        let mut app = app();
        // The last picture clip has room to its right; the ones before it are boxed in by their
        // neighbours, which is correct behaviour and would make this test assert nothing.
        let clip = app
            .project
            .clips
            .iter()
            .filter(|clip| clip.kind == ProjectClipKind::Video)
            .max_by(|a, b| a.start.total_cmp(&b.start))
            .cloned()
            .expect("a clip that can move");
        let before = clip.start;
        let from = middle_of(&app, &clip);
        let geometry = app.timeline_geometry(W, H);
        let to = (from.0 + geometry.pps * 3.0, from.1);
        gesture_at(&mut app, from, to);
        let after = app.project.clip(clip.id).expect("the clip").start;
        assert!((after - before).abs() > 1.0, "moved from {before} to {after}");
    }

    #[test]
    fn a_magic_show_applies_its_edits_over_its_beats() {
        let mut app = app();
        let plan = crate::magic::plan("fade in", &app.project);
        assert!(!plan.edits.is_empty());
        let mut show = crate::magic::Show::new(&plan);
        // One frame per beat, so the show runs to the end as it would in the window.
        let start = std::time::Instant::now();
        let mut applied = 0;
        for step in 0..plan.edits.len() + 1 {
            let now = start + std::time::Duration::from_millis(400 * step as u64);
            for index in show.tick(now) {
                let edit = show.edits[index].clone();
                crate::magic::apply(&mut app.project, &mut app.history, &[edit]);
                applied += 1;
            }
        }
        assert_eq!(applied, plan.edits.len());
        let clip = app
            .project
            .clips
            .iter()
            .find(|clip| clip.kind == ProjectClipKind::Video)
            .expect("a clip");
        assert!(clip.fade_in > 0.0, "the fade landed on the clip");
    }
}
