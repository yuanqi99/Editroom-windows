//! The application: the shell Editroom's `ContentView` builds, with each panel drawn by its own
//! canvas over one [`Project`].
//!
//! The project is the truth. Panels are handed borrowed rows derived from it every frame, so there
//! is no second copy of the edit to keep in step — an edit changes the project and the next frame
//! shows it, which is how cpui's immediate mode wants it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpui::{App, Color, FileDialog, Key, Rect, Shortcut, Sizing, Ui};

use crate::engine::{Clock, simple_time, timecode};
use crate::i18n::Lang;
use crate::model::{
    Clip as ProjectClip, ClipKind as ProjectClipKind, History, MediaAsset, MediaKind, Project,
    TrackKind, Uuid,
};
use crate::theme::{self, AppTheme, ClipKind, Palette, hairline};
use crate::ui::dialogs::{
    self, CLIP_MENU_DIALOG, DialogAction, EXPORT_DIALOG, ExportForm, ExportFormat, MAGIC_DIALOG,
    MagicForm, SETTINGS_DIALOG,
};
use crate::ui::inspector::{self, InspectorAction};
use crate::ui::library::{self, Library, LibraryAction, MediaItem, ThumbLook};
use crate::ui::preview::{self, Preview, TransportAction};
use crate::ui::timeline::{
    self, CaptionBlock, Clip as TimelineClip, StripCell, Timeline, TimelineAction, TrackHeader,
};
use crate::ui::title_bar::{self, TabInfo, TitleBar, TitleBarAction};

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
    /// Horizontal scroll offset of the timeline, in seconds.
    pub scroll_offset: f32,
    /// Hover skim time when Skim mode is active over the timeline lanes.
    skim_time: Option<f32>,
    /// Pointer anchor while dragging the selected clip directly inside the Viewer.
    viewer_drag: Option<(f32, f32, f64, f64)>,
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
    /// Non-blocking background worker for timeline filmstrips and audio waveforms.
    media_worker: crate::engine::media_worker::MediaWorker,
    /// The viewer's frames, decoded off the UI thread.
    frames: FrameLoader,
    /// The timeline's rows, owned: `ui` fills them, `paint` reads them, because the lane area is
    /// a `custom_area` painted after `ui` has returned and cannot borrow the project.
    timeline_rows: TimelineRows,
    /// The captions the caption row draws, worked out from the captioned clip's transcript and
    /// kept until the project asks for different ones. Reading a transcript is a file, so it is
    /// never done per frame.
    captions: CaptionCache,
    /// Wall-clock timestamp of the previous playback tick so `Clock::tick` advances at real speed.
    last_tick: Option<Instant>,
    /// Live timeline audio playback via `ffplay`.
    audio: crate::engine::audio::AudioPlayer,
    /// Background export progress and completion status, shown in the title bar.
    export_job: Option<ExportJob>,
    /// Viewer zoom mode toggle ("Fit" vs "Fill").
    fit_fill: bool,
    /// Persistent state for the Export Sheet and Magic AI modals.
    export_form: ExportForm,
    magic_form: MagicForm,
    /// Full-screen viewer-only mode (`ContentView.swift:18`, toggled with `F` / `Esc`).
    viewer_only: bool,
    /// In-app clip & color-grade clipboard (`⌘C/X/V`, `⌘⇧C/V`).
    copied_clips: Vec<ProjectClip>,
    copied_grade: Option<crate::model::ColorGrade>,
    /// Bumped whenever async strips/waveforms finish decoding so timeline lanes repaint.
    media_revision: u64,
    /// Last applied cpui theme so widgets stay synced even on Windows Light Mode.
    applied_theme: Option<AppTheme>,
    /// Active UI language (Chinese / English).
    pub lang: Lang,
    /// Media panel Grid vs List view toggle.
    library_grid: bool,
    /// Background open project tabs (`TabStrip.swift`).
    tabs: Vec<WorkspaceTab>,
    active_tab: usize,
    /// Background speech-to-captions transcription job.
    transcribe_job: Option<TranscribeJob>,
    /// Live drag visual feedback (computed each frame while moving clips).
    drag_ghosts: Vec<(String, f32, f32)>,
    snap_guide: Option<f32>,
    drop_track: Option<String>,
}

struct TranscribeJob {
    clip_id: Uuid,
    done: Arc<Mutex<Option<Result<crate::engine::transcribe::Transcript, String>>>>,
}

/// Snapshot of an inactive project tab in the multi-tab workspace.
struct WorkspaceTab {
    project: Project,
    history: History,
    path: Option<PathBuf>,
    project_label: Option<String>,
    dirty: bool,
    selection: Vec<Uuid>,
    media_selection: Option<Uuid>,
    playhead: f64,
    seconds_visible: f32,
    scroll_offset: f32,
}

/// Shared progress state for a background GUI export.
struct ExportJob {
    progress: Arc<Mutex<ExportState>>,
    cancel: Arc<AtomicBool>,
}

struct ExportState {
    fraction: f32,
    done: Option<Result<PathBuf, String>>,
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
    /// The asset the clip plays, which is what the picture and peak caches are keyed on.
    asset: crate::model::MediaAsset,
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
        worker: &crate::engine::media_worker::MediaWorker,
    ) -> Vec<Option<StripCell>> {
        let Some(media) = self.media(clip) else {
            return vec![None; count];
        };
        if !media.online || count == 0 || width == 0 || height == 0 {
            return vec![None; count];
        }
        let cells = worker.strip(
            &media.asset,
            media.start,
            media.span,
            count,
            width,
            height,
        );
        cells
            .into_iter()
            .map(|cell| {
                cell.map(|rgba| StripCell {
                    width: rgba.width,
                    height: rgba.height,
                    pixels: rgba.pixels,
                })
            })
            .collect()
    }

    /// [`Timeline::peaks`]: the clip's loudness across the span it covers (non-blocking).
    fn peaks(
        &self,
        clip: &TimelineClip<'_>,
        buckets: usize,
        worker: &crate::engine::media_worker::MediaWorker,
    ) -> Vec<f32> {
        let Some(media) = self.media(clip) else {
            return Vec::new();
        };
        if !media.online || buckets == 0 {
            return Vec::new();
        }
        worker.peaks(&media.asset, media.start, media.span, buckets)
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


/// Decodes the viewer's frame on a thread of its own.
///
/// ffmpeg takes tens of milliseconds per frame; doing that inside ui froze the window while
/// scrubbing. The window now asks for a frame and keeps drawing the one it has until this thread
/// replaces it.
struct FrameLoader {
    requests: std::sync::mpsc::Sender<FrameRequest>,
    latest: std::sync::Arc<std::sync::Mutex<Option<LoadedFrame>>>,
    serial: u64,
    /// The serial the window is waiting for, if any.
    waiting: Option<u64>,
}

struct FrameRequest {
    serial: u64,
    path: std::path::PathBuf,
    time: f64,
    fps: f64,
    streaming: bool,
    extra_vf: Option<String>,
}

struct LoadedFrame {
    serial: u64,
    rgba: crate::engine::Rgba,
}

impl FrameLoader {
    fn new() -> FrameLoader {
        let (requests, inbox) = std::sync::mpsc::channel::<FrameRequest>();
        let latest: std::sync::Arc<std::sync::Mutex<Option<LoadedFrame>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = latest.clone();
        std::thread::spawn(move || {
            let mut stream: Option<crate::engine::frame::FrameStream> = None;
            // Older requests are skipped: only the newest picture matters.
            while let Ok(mut request) = inbox.recv() {
                while let Ok(newer) = inbox.try_recv() {
                    request = newer;
                }
                let vf = request.extra_vf.as_deref();
                let decoded = if request.streaming {
                    let reuse = stream
                        .as_ref()
                        .is_some_and(|s| s.matches(&request.path, vf, request.time));
                    if !reuse {
                        stream = crate::engine::frame::FrameStream::open(
                            &request.path,
                            request.time,
                            request.fps,
                            1280,
                            1280,
                            vf,
                        )
                        .ok();
                    }
                    match stream.as_mut() {
                        Some(s) => match s.read_at(request.time) {
                            Ok(rgba) => Ok(rgba),
                            Err(_) => {
                                stream = None;
                                crate::engine::frame::frame_at_filtered(
                                    &request.path,
                                    request.time,
                                    1280,
                                    1280,
                                    vf,
                                )
                            }
                        },
                        None => crate::engine::frame::frame_at_filtered(
                            &request.path,
                            request.time,
                            1280,
                            1280,
                            vf,
                        ),
                    }
                } else {
                    stream = None;
                    crate::engine::frame::frame_at_filtered(
                        &request.path,
                        request.time,
                        1280,
                        1280,
                        vf,
                    )
                };
                if let Ok(rgba) = decoded {
                    if let Ok(mut slot) = sink.lock() {
                        *slot = Some(LoadedFrame {
                            serial: request.serial,
                            rgba,
                        });
                    }
                }
            }
        });
        FrameLoader {
            requests,
            latest,
            serial: 0,
            waiting: None,
        }
    }

    /// Asks for the frame at `time`; returns the serial to wait for.
    fn request(
        &mut self,
        path: std::path::PathBuf,
        time: f64,
        fps: f64,
        streaming: bool,
        extra_vf: Option<String>,
    ) -> u64 {
        self.serial += 1;
        self.waiting = Some(self.serial);
        let _ = self.requests.send(FrameRequest {
            serial: self.serial,
            path,
            time,
            fps,
            streaming,
            extra_vf,
        });
        self.serial
    }

    /// The newest decoded frame, if one has landed since the last call.
    fn take(&mut self) -> Option<crate::engine::Rgba> {
        let mut slot = self.latest.lock().ok()?;
        let loaded = slot.take()?;
        if Some(loaded.serial) == self.waiting {
            self.waiting = None;
        }
        Some(loaded.rgba)
    }

    /// Whether a request is still being decoded.
    fn busy(&self) -> bool {
        self.waiting.is_some()
    }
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
            scroll_offset: 0.0,
            skim_time: None,
            viewer_drag: None,
            viewport: None,
            library_drag: crate::ui::splitter::Drag::default(),
            timeline_drag: crate::ui::splitter::Drag::default(),
            preview_frame: None,
            preview_from: None,
            frame_revision: 0,
            gesture: crate::ui::hit::Gesture::new(),
            magic_show: None,
            media_worker: crate::engine::media_worker::MediaWorker::new(),
            frames: FrameLoader::new(),
            timeline_rows: TimelineRows::default(),
            captions: CaptionCache::default(),
            last_tick: None,
            audio: crate::engine::audio::AudioPlayer::new(),
            export_job: None,
            fit_fill: false,
            export_form: ExportForm::default(),
            magic_form: MagicForm::default(),
            viewer_only: false,
            copied_clips: Vec::new(),
            copied_grade: None,
            media_revision: 0,
            applied_theme: None,
            lang: Lang::Zh,
            library_grid: false,
            tabs: Vec::new(),
            active_tab: 0,
            transcribe_job: None,
            drag_ghosts: Vec::new(),
            snap_guide: None,
            drop_track: None,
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
        // Keep video tracks in model order (V1, V2, ...); `timeline::rows_for` reverses them once
        // so V2 sits above V1, matching `hit::TimelineGeometry` and Editroom's layout.
        for (index, track) in self.project.video_tracks.iter().enumerate() {
            tracks.push(TrackRow {
                name: format!("V{}", index + 1),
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
                media: path.zip(asset.cloned()).map(|(path, asset)| ClipMedia {
                    asset,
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
            let now = self.skim_time.map(f64::from).unwrap_or_else(|| self.clock.time());
            let title_clip = self.title_clip_at(now);
            let title_overlay = title_clip.map(|c| {
                let t = c.transform.unwrap_or_default();
                crate::ui::screen::TitleOverlay {
                    text: &c.text.string,
                    size: c.text.size as f32,
                    bold: c.text.bold,
                    color: canvas_colour(c.text.color),
                    outline: c.text.outline.as_ref().is_some_and(|o| o.on),
                    scale: t.scale as f32,
                    offset_x: t.x as f32,
                    offset_y: t.y as f32,
                }
            });
            let active_clip = self.picture_clip_at(now);
            let clip_label = active_clip.map(|c| self.clip_name(c));
            let clip_look = active_clip
                .and_then(|c| c.asset_id)
                .and_then(|id| self.project.asset(id))
                .map(EditroomApp::thumb_look);
            let transform = active_clip.and_then(|c| c.transform);
            let fade_black = active_clip
                .map(|c| {
                    let into = (now - c.start).max(0.0);
                    let rem = (c.end() - now).max(0.0);
                    let mut alpha = 1.0_f64;
                    if c.fade_in > 1e-4 && into < c.fade_in {
                        alpha = alpha.min(into / c.fade_in);
                    }
                    if let Some(tr) = c.transition_in.as_ref()
                        && tr.duration > 1e-4
                        && into < tr.duration
                    {
                        alpha = alpha.min(into / tr.duration);
                    }
                    if c.fade_out > 1e-4 && rem < c.fade_out {
                        alpha = alpha.min(rem / c.fade_out);
                    }
                    (1.0 - alpha).clamp(0.0, 1.0) as f32
                })
                .unwrap_or(0.0);
            let caption_overlay = self.project.captions.as_ref().and_then(|track| {
                let block = self
                    .captions
                    .blocks
                    .iter()
                    .find(|b| (now as f32) >= b.start && (now as f32) < b.end)?;
                Some(crate::ui::screen::CaptionOverlay {
                    text: block.text.as_str(),
                    size: track.style.size as f32,
                    y: track.style.y as f32,
                    outline: track.style.outline,
                })
            });
            let screen = crate::ui::screen::Screen {
                palette: self.palette(),
                picture: self.preview_frame.as_ref(),
                clip_label: clip_label.as_deref(),
                clip_look,
                scale: transform.map(|t| t.scale as f32).unwrap_or(1.0),
                offset_x: transform.map(|t| t.x as f32).unwrap_or(0.0),
                offset_y: transform.map(|t| t.y as f32).unwrap_or(0.0),
                fill: self.fit_fill,
                fade_black,
                caption: caption_overlay,
                title: title_overlay,
                empty: self.lang.t("播放头处无片段", "No clip at playhead"),
                empty_sub: self.lang.t(
                    "拖入视频、音频或图片到此处，或按 Ctrl+I 导入",
                    "Drop video, audio or photos here, or press Ctrl+I to import",
                ),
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
                rows.strip(clip, count, width, height, &self.media_worker)
            };
            let peaks = |clip: &TimelineClip<'_>, buckets: usize| {
                rows.peaks(clip, buckets, &self.media_worker)
            };
            // The caption row's blocks, with the word under the playhead lit.
            let caption_blocks = self.caption_rows(self.clock.time() as f32);
            let timeline = Timeline {
                palette: self.palette(),
                lang: self.lang,
                tracks: &headers,
                clips: &clips,
                seconds_visible: self.seconds_visible,
                scroll_offset: self.scroll_offset,
                total_duration: self.project.duration() as f32,
                playhead: self.clock.time() as f32,
                in_point: self.project.in_point.map(|t| t as f32),
                out_point: self.project.out_point.map(|t| t as f32),
                markers: &[],
                skim_time: self.skim_time,
                snap_guide: self.snap_guide,
                drop_track: self.drop_track.as_deref(),
                drag_ghosts: &self
                    .drag_ghosts
                    .iter()
                    .map(|(t, s, d)| (t.as_str(), *s, *d))
                    .collect::<Vec<_>>(),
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
        if self.applied_theme != Some(self.theme) {
            ui.set_theme(crate::theme::cpui_theme(p));
            self.applied_theme = Some(self.theme);
        }
        let (win_w, window_h) = self.viewport.unwrap_or_else(|| ui.window_size());
        let _ = win_w;
        let focused = ui.window_focused();
        let _ = self.is_light();

        // The clock, advanced by real wall-clock elapsed time so playback runs at true speed
        // regardless of display refresh rate or frame rate.
        if self.clock.is_playing() {
            let now = Instant::now();
            let dt = self
                .last_tick
                .map(|prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 0.1))
                .unwrap_or(1.0 / 60.0);
            self.last_tick = Some(now);
            let range = Clock::range(&self.project);
            self.clock.tick(dt, range);
            ui.request_repaint();
        } else {
            self.last_tick = None;
        }

        // Poll native file dialogs and window-level file drops.
        self.handle_file_events(ui);
        // Handle Editroom keyboard shortcuts.
        self.handle_shortcuts(ui);
        // Sync live timeline audio playback.
        self.audio
            .sync(&self.project, self.clock.time(), self.clock.is_playing());

        // Check background export & transcription progress.
        let export_progress = self.poll_export(ui);
        self.poll_transcribe(ui);

        let time = self.clock.time();
        let preview_time = self.skim_time.map(f64::from).unwrap_or(time);
        let duration = self.project.duration();
        let title = self.project_title();
        let state = if self.dirty { Some("Edited") } else { None };
        self.ensure_frame(preview_time);

        // A frame that finished decoding off-thread replaces the viewer's picture.
        if let Some(rgba) = self.frames.take() {
            self.preview_frame = Some(rgba);
            self.frame_revision += 1;
        }
        if self.media_worker.take_dirty() {
            self.media_revision = self.media_revision.wrapping_add(1);
            ui.request_repaint();
        }
        if self.frames.busy() {
            ui.request_repaint();
        }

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

        // The timeline's pointer handling: press, drag, release, cut-tool click, skim, cross-track
        // move, and wheel zoom/pan.
        {
            let geometry = self.timeline_geometry(win_w, window_h);
            let pps = geometry.pps;
            let pointer = ui.pointer();
            let (pressed, released, down, scroll, scroll_x, shift) = (
                ui.input().pressed,
                ui.input().released,
                ui.input().down,
                ui.input().scroll,
                ui.input().scroll_x,
                ui.input().shift,
            );
            // Update skim hover time when Skim is enabled and paused.
            self.skim_time = if self.skimming && !self.clock.is_playing() {
                pointer.and_then(|(px, py)| {
                    if py >= geometry.top && px >= geometry.lane_x {
                        Some(geometry.t_at(px).clamp(0.0, duration.max(0.0)) as f32)
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            if let Some(point) = pointer {
                // Right-click on a timeline clip selects it so the native context menu acts on it.
                if ui.input().secondary && point.1 >= geometry.top && point.0 >= geometry.lane_x {
                    let hit = crate::ui::hit::hit_test(&self.project, &geometry, point);
                    if let Some(clip_id) = hit.clip() {
                        if !self.selection.contains(&clip_id) {
                            self.selection = vec![clip_id];
                        }
                    }
                }
                // Horizontal pan (Shift+Wheel or trackpad scroll_x) and zoom (Wheel) over timeline.
                if point.1 >= geometry.top - timeline::RULER {
                    let max_scroll = (duration as f32 - self.seconds_visible * 0.5).max(0.0);
                    if scroll_x.abs() > 0.01 {
                        self.scroll_offset = (self.scroll_offset
                            - scroll_x * self.seconds_visible * 0.015)
                            .clamp(0.0, max_scroll);
                    } else if scroll.abs() > 0.01 {
                        if shift {
                            self.scroll_offset = (self.scroll_offset
                                - scroll * self.seconds_visible * 0.06)
                                .clamp(0.0, max_scroll);
                        } else {
                            let factor = if scroll > 0.0 { 0.88 } else { 1.14 };
                            self.seconds_visible = (self.seconds_visible * factor).clamp(2.0, 600.0);
                        }
                    }
                }
                if pressed && !self.gesture.is_active() {
                    self.gesture.set_geometry(&geometry);
                    let hit = crate::ui::hit::hit_test(&self.project, &geometry, point);
                    if self.tool_cut {
                        if let crate::ui::hit::Hit::ClipBody { clip, at } = hit {
                            let outcome = self.history.mutate(&mut self.project, |project| {
                                crate::model::edit::split(project, &[clip], at)
                            });
                            if !outcome.created.is_empty() {
                                self.selection = outcome.created;
                                self.dirty = true;
                                self.preview_from = None;
                            }
                        } else {
                            let step = self.gesture.press(&self.project, &hit, point, pps);
                            self.apply_step(step, pps);
                        }
                    } else {
                        let step = self.gesture.press(&self.project, &hit, point, pps);
                        self.apply_step(step, pps);
                    }
                } else if self.gesture.is_active() && down {
                    // Auto-scroll timeline horizontally when dragging near left/right lane edges.
                    let lane_right = win_w - timeline::ROW_SCALE;
                    if point.0 > lane_right - 32.0 {
                        self.scroll_offset += self.seconds_visible * 0.015;
                    } else if point.0 < geometry.lane_x + 32.0 && self.scroll_offset > 0.0 {
                        self.scroll_offset =
                            (self.scroll_offset - self.seconds_visible * 0.015).max(0.0);
                    }
                    let step = self.gesture.drag(point, pps);
                    self.apply_step(step, pps);
                }
            }
            // Compute live drag ghost rectangles, snap guide line, and target track highlight.
            self.drag_ghosts.clear();
            self.snap_guide = None;
            self.drop_track = None;
            if let Some((origin, raw_delta)) = self.gesture.move_preview() {
                let ids: Vec<Uuid> = origin.iter().map(|(id, _, _)| *id).collect();
                let (delta, guide) = if self.snapping {
                    let pts = crate::ui::hit::snap_points(&self.project, self.clock.time(), &ids);
                    match crate::ui::hit::snap_guide_for(origin, raw_delta, &pts, pps) {
                        Some((snapped, g)) => (snapped, Some(g as f32)),
                        None => (raw_delta, None),
                    }
                } else {
                    (raw_delta, None)
                };
                self.snap_guide = guide;
                let hovered_track = pointer
                    .and_then(|(_, py)| geometry.track_at_y(py))
                    .map(|tid| self.track_name(tid));
                self.drop_track = hovered_track.clone();
                for &(id, start, dur) in origin {
                    let tname = hovered_track.clone().unwrap_or_else(|| {
                        self.project
                            .clip(id)
                            .map(|c| self.track_name(c.track_id))
                            .unwrap_or_default()
                    });
                    self.drag_ghosts
                        .push((tname, (start + delta).max(0.0) as f32, dur as f32));
                }
            }
            if released && self.gesture.is_active() {
                let target_track = pointer.and_then(|(_, py)| geometry.track_at_y(py));
                let step = self.gesture.release();
                let moved_ids = step.move_by.as_ref().map(|(ids, _)| ids.clone());
                self.apply_step(step, pps);
                // Cross-track move: if dragged vertically onto another compatible unlocked track.
                if let (Some(ids), Some(dest)) = (moved_ids, target_track) {
                    if let Some(dest_kind) = self.project.track(dest).map(|t| t.kind)
                        && !self.project.is_locked(dest)
                    {
                        let mut changed = false;
                        self.history.mutate(&mut self.project, |project| {
                            for id in &ids {
                                if let Some(clip) = project.clip_mut(*id) {
                                    let compat = matches!(
                                        (clip.kind, dest_kind),
                                        (ProjectClipKind::Audio, TrackKind::Audio)
                                            | (
                                                ProjectClipKind::Video
                                                    | ProjectClipKind::Image
                                                    | ProjectClipKind::Text
                                                    | ProjectClipKind::Solid,
                                                TrackKind::Video
                                            )
                                    );
                                    if compat && clip.track_id != dest {
                                        clip.track_id = dest;
                                        changed = true;
                                    }
                                }
                            }
                            if changed {
                                for id in &ids {
                                    crate::model::edit::resolve_overlaps(project, *id);
                                }
                            }
                        });
                        if changed {
                            self.dirty = true;
                            self.preview_from = None;
                        }
                    }
                }
            }
        }

        let live_meters = if self.clock.is_playing()
            && crate::engine::audio::audible_clip_at(&self.project, time).is_some()
        {
            let l = ((time * 9.3).sin().abs() * 0.55 + 0.30) as f32;
            let r = ((time * 11.7 + 0.8).sin().abs() * 0.55 + 0.28) as f32;
            (l, r)
        } else {
            (0.0, 0.0)
        };

        if self.viewer_only {
            let preview = Preview {
                palette: p,
                timecode: &timecode(time, self.project.fps),
                duration: &timecode(duration, self.project.fps),
                playing: self.clock.is_playing(),
                looped: self.clock.looped,
                fit: if self.fit_fill {
                    self.lang.t("填充", "Fill")
                } else {
                    self.lang.t("适应", "Fit")
                },
                meters: live_meters,
                picture: true,
                title: "",
            };
            let mut transport_action = None;
            ui.column().w_fill().h_fill().gap(0).bg(p.bg_c()).children(|ui| {
                ui.custom_area(crate::ui::screen::TAG, Sizing::FILL, Sizing::FILL)
                    .opaque()
                    .revision(self.frame_revision.wrapping_add((time * 100.0) as u64));
                transport_action = preview::transport(ui, preview);
            });
            if let Some(action) = transport_action {
                self.handle_transport_action(ui, action);
            }
            return;
        }

        ui.column().w_fill().h_fill().gap(0).bg(p.bg_c()).children(|ui| {
            // The title bar: real interactive cpui widgets + multi-project tabs + 中/EN toggle.
            let progress = export_progress
                .as_ref()
                .map(|(frac, label)| (*frac, label.as_str()));
            let tab_titles: Vec<(String, bool, bool)> = self.tab_headers(&title);
            let tab_infos: Vec<TabInfo<'_>> = tab_titles
                .iter()
                .map(|(name, dirty, active)| TabInfo {
                    title: name.as_str(),
                    dirty: *dirty,
                    active: *active,
                })
                .collect();
            if let Some(action) = title_bar::draw(
                ui,
                TitleBar {
                    palette: p,
                    lang: self.lang,
                    tabs: &tab_infos,
                    progress,
                    can_undo: self.history.can_undo(),
                    can_redo: self.history.can_redo(),
                    focused,
                },
            ) {
                match action {
                    TitleBarAction::Open => self.request_open_dialog(ui),
                    TitleBarAction::Save => {
                        if self.path.is_some() {
                            let _ = self.save();
                        } else {
                            self.request_save_as_dialog(ui);
                        }
                    }
                    TitleBarAction::Undo => {
                        if self.history.undo(&mut self.project) {
                            self.dirty = true;
                            self.preview_from = None;
                        }
                    }
                    TitleBarAction::Redo => {
                        if self.history.redo(&mut self.project) {
                            self.dirty = true;
                            self.preview_from = None;
                        }
                    }
                    TitleBarAction::SelectTab(idx) => self.switch_tab(idx),
                    TitleBarAction::CloseTab(idx) => self.close_tab(idx),
                    TitleBarAction::NewTab => self.new_tab(),
                    TitleBarAction::ToggleLang => self.lang = self.lang.toggle(),
                    TitleBarAction::Magic => ui.open_dialog(MAGIC_DIALOG),
                    TitleBarAction::Settings => ui.open_dialog(SETTINGS_DIALOG),
                    TitleBarAction::Export => ui.open_dialog(EXPORT_DIALOG),
                    TitleBarAction::CancelExport => {
                        if let Some(job) = &self.export_job {
                            job.cancel.store(true, Ordering::Release);
                        }
                    }
                    TitleBarAction::Minimize => ui.minimize_window(),
                    TitleBarAction::Maximize => ui.set_window_maximized(!ui.window_maximized()),
                    TitleBarAction::Close => ui.close_window(),
                }
            }

            ui.row().w_fill().h_fill().gap(0).children(|ui| {
                // The media panel: real search input + real thumbnails + Grid/List toggle.
                let lib_action = {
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
                        .map(|(asset, detail)| {
                            let thumb = if matches!(asset.kind, MediaKind::Video | MediaKind::Image)
                                && std::path::Path::new(asset.url()).exists()
                            {
                                self.media_worker.thumb(asset, 144, 80)
                            } else {
                                None
                            };
                            MediaItem {
                                name: &asset.name,
                                detail,
                                selected: self.media_selection == Some(asset.id),
                                look: EditroomApp::thumb_look(asset),
                                thumb,
                            }
                        })
                        .collect();
                    library::draw(
                        ui,
                        self.library_width,
                        &mut self.search,
                        Library {
                            palette: p,
                            lang: self.lang,
                            grid: self.library_grid,
                            items: &items,
                            drop_hover: ui.files_hovering(),
                        },
                    )
                };
                if let Some(action) = lib_action {
                    self.handle_library_action(ui, action);
                }
                // The splitter between the media panel and the viewer.
                if let Some(x) = crate::ui::splitter::vertical(ui, p, &mut self.library_drag) {
                    self.library_width =
                        (x - crate::ui::splitter::HIT * 0.5).clamp(LIBRARY_MIN, LIBRARY_MAX);
                }
                // The viewer: the picture is a `custom_area` painted from a decoded frame, the
                // transport under it a canvas.
                let transport_action = {
                    let preview = Preview {
                        palette: p,
                        timecode: &timecode(time, self.project.fps),
                        duration: &timecode(duration, self.project.fps),
                        playing: self.clock.is_playing(),
                        looped: self.clock.looped,
                        fit: if self.fit_fill {
                    self.lang.t("填充", "Fill")
                } else {
                    self.lang.t("适应", "Fit")
                },
                        meters: live_meters,
                        picture: true,
                        title: "",
                    };
                    let screen_rev = {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        self.frame_revision.hash(&mut h);
                        self.fit_fill.hash(&mut h);
                        if let Some(tc) = self.title_clip_at(time) {
                            tc.id.hash(&mut h);
                            tc.text.string.hash(&mut h);
                            tc.text.size.to_bits().hash(&mut h);
                            tc.text.bold.hash(&mut h);
                            tc.text.outline.as_ref().is_some_and(|o| o.on).hash(&mut h);
                            tc.text.color.r.to_bits().hash(&mut h);
                            tc.text.color.g.to_bits().hash(&mut h);
                            tc.text.color.b.to_bits().hash(&mut h);
                            if let Some(t) = tc.transform {
                                t.scale.to_bits().hash(&mut h);
                                t.x.to_bits().hash(&mut h);
                                t.y.to_bits().hash(&mut h);
                            }
                        }
                        if let Some(c) = self.picture_clip_at(time) {
                            c.id.hash(&mut h);
                            if let Some(t) = c.transform {
                                t.scale.to_bits().hash(&mut h);
                                t.x.to_bits().hash(&mut h);
                                t.y.to_bits().hash(&mut h);
                            }
                        }
                        h.finish()
                    };
                    let mut action = None;
                    let mut viewer_resp = None;
                    ui.column().w_fill().h_fill().gap(0).children(|ui| {
                        let resp = ui
                            .custom_area(crate::ui::screen::TAG, Sizing::FILL, Sizing::FILL)
                            .opaque()
                            .revision(screen_rev)
                            .response();
                        viewer_resp = Some(resp.rect());
                        action = preview::transport(ui, preview);
                    });
                    // Direct drag inside the Viewer moves the selected video/text clip's transform.
                    if let (Some(vrect), Some((px, py))) = (viewer_resp, ui.pointer()) {
                        let in_viewer = px >= vrect.x
                            && px <= vrect.x + vrect.w
                            && py >= vrect.y
                            && py <= vrect.y + vrect.h;
                        if ui.input().pressed && in_viewer {
                            let start_t = self
                                .active_clip()
                                .filter(|c| c.kind != ProjectClipKind::Audio)
                                .map(|c| c.transform.unwrap_or_default());
                            if let Some(t) = start_t {
                                self.history.begin_live(&self.project);
                                self.viewer_drag = Some((px, py, t.x, t.y));
                            }
                        } else if ui.input().down {
                            if let (Some((sx, sy, ox, oy)), Some(cid)) =
                                (self.viewer_drag, self.selection.first().copied())
                            {
                                let dx = (px - sx) as f64 / vrect.w.max(1.0) as f64;
                                let dy = (py - sy) as f64 / vrect.h.max(1.0) as f64;
                                if let Some(clip) = self.project.clip_mut(cid) {
                                    let mut t = clip.transform.unwrap_or_default();
                                    t.x = (ox + dx).clamp(-1.0, 1.0);
                                    t.y = (oy + dy).clamp(-1.0, 1.0);
                                    clip.transform = Some(t);
                                    self.dirty = true;
                                }
                            }
                        } else if ui.input().released {
                            if self.viewer_drag.take().is_some() {
                                self.history.commit_live(&mut self.project);
                            }
                        }
                    }
                    action
                };
                if let Some(action) = transport_action {
                    self.handle_transport_action(ui, action);
                }
                self.v_hairline(ui, p);
                {
                    let active = self.active_clip().cloned();
                    let selected_id = active.as_ref().map(|c| c.id);
                    let clip_name = active
                        .as_ref()
                        .map(|clip| self.clip_name(clip))
                        .unwrap_or_default();
                    let track_name = active
                        .as_ref()
                        .map(|clip| self.track_name(clip.track_id))
                        .unwrap_or_default();
                    let clip_tc = active
                        .as_ref()
                        .map(|clip| timecode(clip.start, self.project.fps))
                        .unwrap_or_default();
                    let before_inspector = self.project.clone();
                    let outcome = inspector::draw(
                        ui,
                        p,
                        self.lang,
                        &mut self.project,
                        selected_id,
                        &track_name,
                        &clip_name,
                        &clip_tc,
                        self.transcribe_job.is_some(),
                    );
                    if outcome.changed {
                        let after = self.project.clone();
                        self.project = before_inspector;
                        self.history.mutate(&mut self.project, |proj| {
                            *proj = after;
                        });
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                        ui.request_repaint();
                    }
                    if let Some(act) = outcome.action {
                        match act {
                            InspectorAction::LoadCustomLut => {
                                ui.show_file_dialog(
                                    "load_lut",
                                    FileDialog::open_file()
                                        .title(self.lang.t("选择 3D LUT 文件", "Choose 3D LUT"))
                                        .filter("3D LUT", &["cube"]),
                                );
                            }
                            InspectorAction::TranscribeClip(cid) => {
                                self.start_transcribe(cid);
                            }
                        }
                    }
                }
            });

            // The splitter between the editor and the timeline.
            if let Some(y) = crate::ui::splitter::horizontal(ui, p, &mut self.timeline_drag) {
                let ceiling = (window_h - TIMELINE_TOP_MARGIN).max(TIMELINE_MIN);
                self.timeline_height = (window_h - y).clamp(TIMELINE_MIN, ceiling);
            }
            let timeline_action = {
                // The timeline's rows, top row first: video bottom-up, then audio top-down.
                // They are owned, because the lane area `paint` fills reads them after this
                // function has returned: see `TimelineRows`.
                self.fill_timeline_rows();
                let headers = self.timeline_rows.headers();
                let clips = self.timeline_rows.clips();
                let caption_blocks = self.caption_rows(time as f32);
                let markers: Vec<(f32, u32)> = self
                    .project
                    .marker_list()
                    .into_iter()
                    .map(|m| (m.time as f32, m.tint.hex()))
                    .collect();
                timeline::draw(
                    ui,
                    self.timeline_height_for(window_h),
                    &Timeline {
                        palette: p,
                        lang: self.lang,
                        tracks: &headers,
                        clips: &clips,
                        seconds_visible: self.seconds_visible,
                        scroll_offset: self.scroll_offset,
                        total_duration: duration as f32,
                        playhead: time as f32,
                        in_point: self.project.in_point.map(|t| t as f32),
                        out_point: self.project.out_point.map(|t| t as f32),
                        markers: &markers,
                        skim_time: self.skim_time,
                        snap_guide: self.snap_guide,
                        drop_track: self.drop_track.as_deref(),
                        drag_ghosts: &self
                            .drag_ghosts
                            .iter()
                            .map(|(t, s, d)| (t.as_str(), *s, *d))
                            .collect::<Vec<_>>(),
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
                    self.media_revision,
                    self.copied_grade.is_some(),
                )
            };
            if let Some(action) = timeline_action {
                self.handle_timeline_action(action);
            }
        });

        // Modal dialogs: Export Sheet, Magic AI, Settings, and Clip Context Menu.
        if let Some(action) = dialogs::draw_export_dialog(
            ui,
            p,
            self.lang,
            &mut self.export_form,
            self.project.width,
            self.project.height,
            duration,
            self.export_job.is_some(),
        ) {
            self.handle_dialog_action(ui, action);
        }
        let asset_names: Vec<String> = self.project.assets.iter().map(|a| a.name.clone()).collect();
        if let Some(action) =
            dialogs::draw_magic_dialog(ui, p, self.lang, &mut self.magic_form, &asset_names)
        {
            self.handle_dialog_action(ui, action);
        }
        if let Some(action) = dialogs::draw_settings_dialog(ui, p, self.lang, self.theme) {
            self.handle_dialog_action(ui, action);
        }
        let _ = state;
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
            .unwrap_or_else(|| self.lang.t("未命名", "Untitled").to_owned())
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

    /// The clip playing at `time` on the highest visible video track that has one there.
    pub fn picture_clip_at(&self, time: f64) -> Option<&ProjectClip> {
        let mut best: Option<(&ProjectClip, usize)> = None;
        for clip in &self.project.clips {
            if !matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image) {
                continue;
            }
            if time < clip.start || time >= clip.end() {
                continue;
            }
            if clip.asset_id.is_none() {
                continue;
            }
            let Some(layer) = self
                .project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id)
            else {
                continue;
            };
            if self.project.video_tracks[layer].hidden {
                continue;
            }
            if best.is_none_or(|(_, top)| layer >= top) {
                best = Some((clip, layer));
            }
        }
        best.map(|(clip, _)| clip)
    }

    /// Where in its source the clip is at `time` seconds on the timeline.
    /// Handles still images (always 0.0), freeze frames (always source_start), and reverse clips.
    pub fn source_time_at(clip: &ProjectClip, time: f64) -> f64 {
        if clip.kind == ProjectClipKind::Image {
            return 0.0;
        }
        if clip.is_freeze() {
            return clip.source_start;
        }
        let into = (time - clip.start).max(0.0) * clip.speed;
        if clip.reversed.unwrap_or(false) {
            let total = clip.duration * clip.speed;
            (clip.source_start + (total - into).max(0.0)).max(0.0)
        } else {
            clip.source_start + into
        }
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
        // Quantize to the project frame rate so scrubbing within a single frame does not re-decode.
        let fps = self.project.fps.max(1.0);
        let frame_index = (source * fps).floor() as i64;
        let key = (clip.id, frame_index);
        if self.preview_from == Some(key) {
            return;
        }
        let Some(asset) = clip.asset_id.and_then(|id| self.project.asset(id)) else {
            return;
        };
        let mut vf_parts = Vec::new();
        let grade_and_levels =
            crate::engine::grade::full_chain(clip.grade.as_ref(), clip.levels.as_ref());
        if !grade_and_levels.is_empty() {
            vf_parts.push(grade_and_levels);
        }
        if crate::engine::effects::needs_alpha(clip) {
            let alpha_fx = crate::engine::effects::video_chain_alpha(clip);
            if !alpha_fx.is_empty() {
                vf_parts.push(format!("format=yuva420p,{alpha_fx},format=rgba"));
            }
        } else {
            let fx = crate::engine::effects::video_chain(clip);
            if !fx.is_empty() {
                vf_parts.push(fx);
            }
        }
        let extra_vf = (!vf_parts.is_empty()).then(|| vf_parts.join(","));
        // The decode happens on the loader's thread; the window keeps the frame it already has
        // until the new one lands.
        let path = std::path::PathBuf::from(asset.url());
        let streaming = self.clock.is_playing()
            && clip.kind == ProjectClipKind::Video
            && !clip.is_freeze()
            && !clip.reversed.unwrap_or(false);
        self.preview_from = Some(key);
        self.frames
            .request(path, source, fps, streaming, extra_vf);
    }

    /// Handles window-level file drops and native file dialog completions.
    fn handle_file_events(&mut self, ui: &mut Ui<'_>) {
        let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
        for path in dropped {
            if path.extension().and_then(|e| e.to_str()) == Some("room") {
                let _ = self.open(path);
            } else {
                self.import(&path);
            }
        }
        if let Some(paths) = ui.file_dialog_result("import_media").map(|s| s.to_vec()) {
            for path in paths {
                self.import(&path);
            }
        }
        if let Some(path) = ui
            .file_dialog_result("open_project")
            .and_then(|s| s.first().cloned())
        {
            let _ = self.open(path);
        }
        if let Some(path) = ui
            .file_dialog_result("save_project_as")
            .and_then(|s| s.first().cloned())
        {
            self.path = Some(path);
            let _ = self.save();
        }
        if let Some(path) = ui
            .file_dialog_result("export_video")
            .and_then(|s| s.first().cloned())
        {
            self.start_export(path);
        }
        if let Some(path) = ui
            .file_dialog_result("load_lut")
            .and_then(|s| s.first().cloned())
        {
            if let Some(cid) = self.selection.first().copied() {
                let lut_str = path.to_string_lossy().into_owned();
                self.history.mutate(&mut self.project, |project| {
                    if let Some(clip) = project.clip_mut(cid) {
                        let g = clip
                            .grade
                            .get_or_insert_with(crate::model::ColorGrade::default);
                        g.look = Some(lut_str);
                        if g.look_intensity <= 0.0 {
                            g.look_intensity = 1.0;
                        }
                    }
                });
                self.dirty = true;
                self.preview_from = None;
            }
        }
    }

    fn request_import_dialog(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            "import_media",
            FileDialog::open_files()
                .title("Import Media")
                .filter("Media Files", &["mp4", "mov", "mkv", "webm", "wav", "mp3", "m4a", "png", "jpg", "jpeg"]),
        );
    }

    fn request_open_dialog(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            "open_project",
            FileDialog::open_file()
                .title("Open Project")
                .filter("Editroom Project", &["room"]),
        );
    }

    fn request_save_as_dialog(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            "save_project_as",
            FileDialog::save_file()
                .title("Save Project As")
                .file_name(format!("{}.room", self.project_title()))
                .filter("Editroom Project", &["room"]),
        );
    }

    fn request_export_dialog(&self, ui: &mut Ui<'_>) {
        if self.export_job.is_some() {
            return;
        }
        match self.export_form.format {
            ExportFormat::Fcpxml => {
                ui.show_file_dialog(
                    "export_video",
                    FileDialog::save_file()
                        .title(self.lang.t("导出 FCPXML", "Export FCPXML"))
                        .file_name(format!("{}.fcpxml", self.project_title()))
                        .filter("FCPXML Timeline", &["fcpxml"]),
                );
            }
            ExportFormat::Wav => {
                ui.show_file_dialog(
                    "export_video",
                    FileDialog::save_file()
                        .title(self.lang.t("导出 WAV 音频", "Export WAV Audio"))
                        .file_name(format!("{}.wav", self.project_title()))
                        .filter("WAV Audio", &["wav"]),
                );
            }
            ExportFormat::Mp4 => {
                ui.show_file_dialog(
                    "export_video",
                    FileDialog::save_file()
                        .title(self.lang.t("导出 MP4 视频", "Export Video"))
                        .file_name(format!("{}.mp4", self.project_title()))
                        .filter("MP4 Video", &["mp4"]),
                );
            }
        }
    }

    fn start_export(&mut self, output: PathBuf) {
        if self.export_form.format == ExportFormat::Fcpxml {
            let _ = crate::engine::fcpxml::write(&self.project, &output);
            return;
        }
        let state = Arc::new(Mutex::new(ExportState {
            fraction: 0.0,
            done: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));

        if self.export_form.format == ExportFormat::Wav {
            let project = self.project.clone();
            let shared = state.clone();
            std::thread::spawn(move || {
                let res = crate::engine::export::export_wav(&project, &output);
                if let Ok(mut guard) = shared.lock() {
                    guard.fraction = 1.0;
                    guard.done = Some(res.map(|()| output).map_err(|e| e.to_string()));
                }
            });
            self.export_job = Some(ExportJob {
                progress: state,
                cancel,
            });
            return;
        }

        let mut settings = crate::engine::Settings::for_project(&self.project, &output);
        settings.codec = self.export_form.codec;
        settings.shape = self.export_form.shape;
        let (w, h) = settings
            .shape
            .size(self.project.width, self.project.height, None);
        settings.width = w;
        settings.height = h;
        settings.quality = self.export_form.quality;
        settings.loudness = self.export_form.loudness_target();
        settings.captions = self.export_form.captions;

        let Ok(mut plan) = crate::engine::plan(&self.project, &settings) else {
            return;
        };
        if self.export_form.nvenc {
            crate::engine::export::enable_nvenc(&mut plan);
        }
        let shared = state.clone();
        let cancel_flag = cancel.clone();
        std::thread::spawn(move || {
            let result = crate::engine::export::run_cancellable(&plan, &cancel_flag, |fraction| {
                if let Ok(mut guard) = shared.lock() {
                    guard.fraction = fraction.clamp(0.0, 1.0) as f32;
                }
            });
            if let Ok(mut guard) = shared.lock() {
                guard.fraction = 1.0;
                guard.done = Some(match result {
                    Ok(()) => Ok(plan.output),
                    Err(err) => Err(err.to_string()),
                });
            }
        });
        self.export_job = Some(ExportJob {
            progress: state,
            cancel,
        });
    }

    fn start_transcribe(&mut self, clip_id: Uuid) {
        if self.transcribe_job.is_some() {
            return;
        }
        let Some(path) = self
            .project
            .clip(clip_id)
            .and_then(|c| c.asset_id)
            .and_then(|aid| self.project.asset(aid))
            .map(|a| PathBuf::from(a.url()))
        else {
            return;
        };
        if !path.exists() {
            return;
        }
        let done = Arc::new(Mutex::new(None));
        let sink = done.clone();
        std::thread::spawn(move || {
            let res = crate::engine::transcribe::transcribe(&path, "base")
                .map(|tr| {
                    // Best-effort disk cache; never fail caption generation if a folder blocks writes.
                    let _ = crate::engine::transcribe::save_cached(&path, &tr);
                    tr
                })
                .map_err(|e| e.to_string());
            if let Ok(mut slot) = sink.lock() {
                *slot = Some(res);
            }
        });
        self.transcribe_job = Some(TranscribeJob { clip_id, done });
    }

    fn poll_transcribe(&mut self, ui: &mut Ui<'_>) {
        let Some(job) = self.transcribe_job.as_ref() else {
            return;
        };
        let finished = job
            .done
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        if let Some(outcome) = finished {
            let clip_id = job.clip_id;
            self.transcribe_job = None;
            match outcome {
                Ok(transcript) => {
                    let word_count = transcript.words.len();
                    self.history.mutate(&mut self.project, |project| {
                        if let Some(c) = project.clip_mut(clip_id) {
                            c.captioned = Some(true);
                        }
                        if project.captions.is_none() {
                            project.captions = Some(crate::model::CaptionTrack::default());
                        }
                    });
                    // Populate the caption cache directly in memory so it works even if disk cache was denied.
                    if let Some(source) = self.caption_source() {
                        let blocks = group_captions(
                            &transcript.words,
                            source.start,
                            source.start + source.duration,
                            source.source_start,
                            source.speed,
                        );
                        self.captions.source = Some(source);
                        self.captions.blocks = blocks;
                    }
                    self.dirty = true;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                    ui.toast(format!(
                        "{} ({word_count} {})",
                        self.lang.t("语音字幕生成完成", "Captions generated"),
                        self.lang.t("词", "words")
                    ))
                    .success();
                }
                Err(err) => {
                    ui.toast(format!(
                        "{}: {err}",
                        self.lang.t("语音转写失败", "Transcription failed")
                    ))
                    .danger();
                }
            }
            ui.request_repaint();
        } else {
            ui.request_repaint();
        }
    }

    fn poll_export(&mut self, ui: &mut Ui<'_>) -> Option<(f32, String)> {
        let job = self.export_job.as_ref()?;
        let (fraction, outcome) = {
            let Ok(mut guard) = job.progress.lock() else {
                return None;
            };
            (guard.fraction, guard.done.take())
        };
        if let Some(res) = outcome {
            self.export_job = None;
            match res {
                Ok(path) => {
                    ui.toast(format!(
                        "{}: {}",
                        self.lang.t("导出完成", "Export complete"),
                        path.file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ))
                    .success();
                }
                Err(err) => {
                    ui.toast(format!(
                        "{}: {err}",
                        self.lang.t("导出失败", "Export failed")
                    ))
                    .danger();
                }
            }
            return None;
        }
        ui.request_repaint();
        let pct = (fraction * 100.0).round() as i32;
        Some((fraction, format!("{pct}%")))
    }

    /// Editroom keyboard shortcuts (`Editroom/App/Shortcuts.swift`).
    fn handle_shortcuts(&mut self, ui: &mut Ui<'_>) {
        // Do not let timeline shortcuts bleed through while a modal dialog is open.
        if ui.is_dialog_open(EXPORT_DIALOG)
            || ui.is_dialog_open(MAGIC_DIALOG)
            || ui.is_dialog_open(SETTINGS_DIALOG)
            || ui.is_dialog_open(CLIP_MENU_DIALOG)
        {
            return;
        }
        // Playback
        if ui.key_pressed(Key::Space) {
            self.clock.toggle();
        }
        if ui.key_pressed(Key::Left) {
            self.clock.step(-1);
        }
        if ui.key_pressed(Key::Right) {
            self.clock.step(1);
        }
        if ui.key_pressed(Key::Up) {
            let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), false);
            self.clock.seek(t);
        }
        if ui.key_pressed(Key::Down) {
            let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), true);
            self.clock.seek(t);
        }
        if ui.key_pressed(Key::Home) {
            self.clock.seek(0.0);
        }
        if ui.key_pressed(Key::End) {
            self.clock.seek(self.project.duration());
        }

        // File & Undo
        if ui.shortcut_pressed(Shortcut::command('z').shift()) {
            if self.history.redo(&mut self.project) {
                self.dirty = true;
                self.preview_from = None;
            }
        } else if ui.shortcut_pressed(Shortcut::command('z')) {
            if self.history.undo(&mut self.project) {
                self.dirty = true;
                self.preview_from = None;
            }
        }
        if ui.shortcut_pressed(Shortcut::command('s').shift()) {
            self.request_save_as_dialog(ui);
        } else if ui.shortcut_pressed(Shortcut::command('s')) {
            if self.path.is_some() {
                let _ = self.save();
            } else {
                self.request_save_as_dialog(ui);
            }
        }
        if ui.shortcut_pressed(Shortcut::command('o')) {
            self.request_open_dialog(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('i')) {
            self.request_import_dialog(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('e')) {
            ui.open_dialog(EXPORT_DIALOG);
        }
        if ui.shortcut_pressed(Shortcut::command('t')) {
            self.new_tab();
        }
        if ui.shortcut_pressed(Shortcut::command('w')) && !self.tabs.is_empty() {
            let idx = self.active_tab;
            self.close_tab(idx);
        }
        if ui.shortcut_pressed(Shortcut::command('n')) {
            self.project = Project::default();
            self.project.clips.clear();
            self.history.clear();
            self.selection.clear();
            self.media_selection = None;
            self.path = None;
            self.dirty = false;
            self.clock.seek(0.0);
            self.captions.source = None;
            self.drag_ghosts.clear();
            self.viewer_drag = None;
            self.skim_time = None;
            self.preview_from = None;
            self.preview_frame = None;
            self.frame_revision += 1;
        }
        if ui.shortcut_pressed(Shortcut::command('k')) {
            self.split_at_playhead();
        }
        if ui.shortcut_pressed(Shortcut::command('d').shift()) {
            let ids = self.selection.clone();
            let created = self.history.mutate(&mut self.project, |project| {
                crate::model::edit::duplicate(project, &ids)
            });
            if !created.is_empty() {
                self.selection = created;
                self.dirty = true;
                self.preview_from = None;
            }
        } else if ui.shortcut_pressed(Shortcut::command('d')) {
            let ids = self.selection.clone();
            let count = self.history.mutate(&mut self.project, |project| {
                crate::model::edit::add_dissolve(project, &ids)
            });
            if count > 0 {
                self.dirty = true;
            }
        }
        if ui.shortcut_pressed(Shortcut::command('l').shift()) {
            let ids = self.selection.clone();
            let created = self.history.mutate(&mut self.project, |project| {
                crate::model::edit::detach_audio(project, &ids)
            });
            if !created.is_empty() {
                self.selection = created;
                self.dirty = true;
            }
        }
        if ui.shortcut_pressed(Shortcut::command('c').shift()) {
            self.copied_grade = self.active_clip().and_then(|c| c.grade.clone());
        } else if ui.shortcut_pressed(Shortcut::command('c')) {
            self.copied_clips = self
                .project
                .clips
                .iter()
                .filter(|c| self.selection.contains(&c.id))
                .cloned()
                .collect();
        }
        if ui.shortcut_pressed(Shortcut::command('x')) {
            self.copied_clips = self
                .project
                .clips
                .iter()
                .filter(|c| self.selection.contains(&c.id))
                .cloned()
                .collect();
            self.delete_selected(false);
        }
        if ui.shortcut_pressed(Shortcut::command('v').shift()) {
            if let Some(grade) = self.copied_grade.clone() {
                let ids = self.selection.clone();
                self.history.mutate(&mut self.project, |project| {
                    for id in &ids {
                        if let Some(clip) = project.clip_mut(*id) {
                            clip.grade = Some(grade.clone());
                        }
                    }
                });
                self.dirty = true;
                self.preview_from = None;
            }
        } else if ui.shortcut_pressed(Shortcut::command('v')) && !self.copied_clips.is_empty() {
            let at = self.clock.time();
            let copies = self.copied_clips.clone();
            let min_start = copies
                .iter()
                .map(|c| c.start)
                .fold(f64::INFINITY, f64::min);
            let created = self.history.mutate(&mut self.project, |project| {
                let mut ids = Vec::new();
                for mut clip in copies {
                    clip.id = Uuid::new();
                    clip.start = (at + (clip.start - min_start)).max(0.0);
                    let id = clip.id;
                    project.clips.push(clip);
                    crate::model::edit::resolve_overlaps(project, id);
                    ids.push(id);
                }
                ids
            });
            self.selection = created;
            self.dirty = true;
            self.preview_from = None;
        }
        if ui.shortcut_pressed(Shortcut::new('f').alt()) {
            if let Some(id) = self.selection.first().copied() {
                let at = self.clock.time();
                if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::freeze_frame(project, id, at, 2.0)
                }) {
                    self.selection = vec![fid];
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
        }
        if ui.shortcut_pressed(Shortcut::new('r').alt()) {
            let ids = self.selection.clone();
            if self.history.mutate(&mut self.project, |project| {
                crate::model::edit::toggle_reverse(project, &ids)
            }) > 0
            {
                self.dirty = true;
                self.preview_from = None;
            }
        }
        if ui.shortcut_pressed(Shortcut::command('a')) {
            self.selection = self.project.clips.iter().map(|c| c.id).collect();
        }
        if ui.key_pressed(Key::Escape) && self.viewer_only {
            self.viewer_only = false;
        }

        // Delete / Ripple Delete
        if ui.key_pressed(Key::Delete) || ui.key_pressed(Key::Backspace) {
            let ripple = ui.input().shift;
            self.delete_selected(ripple);
        }

        // Single-key Editroom shortcuts (only when no modifier held)
        if !ui.input().command {
            if ui.shortcut_pressed(Shortcut::new('f').shift()) {
                if let Some(aid) = self.active_clip().and_then(|c| c.asset_id) {
                    self.media_selection = Some(aid);
                }
            } else if ui.shortcut_pressed(Shortcut::new('f')) {
                self.viewer_only = !self.viewer_only;
            }
            if ui.shortcut_pressed(Shortcut::new('q')) {
                let ids = self.selection.clone();
                let at = self.clock.time();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::ripple_trim_start(project, &ids, at)
                }) {
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            if ui.shortcut_pressed(Shortcut::new('w')) {
                let ids = self.selection.clone();
                let at = self.clock.time();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::ripple_trim_end(project, &ids, at)
                }) {
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            if ui.shortcut_pressed(Shortcut::new('l')) {
                self.clock.looped = !self.clock.looped;
            }
            if ui.shortcut_pressed(Shortcut::new('v')) || ui.shortcut_pressed(Shortcut::new('a')) {
                self.tool_cut = false;
            }
            if ui.shortcut_pressed(Shortcut::new('c')) {
                self.tool_cut = true;
            }
            if ui.shortcut_pressed(Shortcut::new('s')) {
                self.snapping = !self.snapping;
            }
            if ui.shortcut_pressed(Shortcut::new('r')) {
                self.sticky = !self.sticky;
            }
            if ui.shortcut_pressed(Shortcut::new('k')) {
                self.skimming = !self.skimming;
            }
            if ui.shortcut_pressed(Shortcut::new('i')) {
                self.project.in_point = Some(self.clock.time());
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new('o')) {
                self.project.out_point = Some(self.clock.time());
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new('x').shift()) {
                self.project.in_point = None;
                self.project.out_point = None;
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new('m')) {
                let time = self.clock.time();
                self.history.mutate(&mut self.project, |project| {
                    project
                        .markers
                        .get_or_insert_with(Vec::new)
                        .push(crate::model::Marker {
                            id: Uuid::new(),
                            time,
                            name: String::new(),
                            tint: crate::model::MarkerTint::default(),
                        });
                });
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new('=')) {
                self.seconds_visible = (self.seconds_visible * 0.8).clamp(2.0, 600.0);
            }
            if ui.shortcut_pressed(Shortcut::new('-')) {
                self.seconds_visible = (self.seconds_visible * 1.25).clamp(2.0, 600.0);
            }
            if ui.shortcut_pressed(Shortcut::new('0')) {
                self.seconds_visible = (self.project.duration() as f32 * 1.15).clamp(10.0, 600.0);
                self.scroll_offset = 0.0;
            }
        }
    }

    fn handle_transport_action(&mut self, ui: &mut Ui<'_>, action: TransportAction) {
        match action {
            TransportAction::ToStart => self.clock.seek(0.0),
            TransportAction::StepBack => self.clock.step(-1),
            TransportAction::PlayPause => self.clock.toggle(),
            TransportAction::StepForward => self.clock.step(1),
            TransportAction::ToEnd => self.clock.seek(self.project.duration()),
            TransportAction::ToggleLoop => self.clock.looped = !self.clock.looped,
            TransportAction::ToggleFit => self.fit_fill = !self.fit_fill,
            TransportAction::ToggleFullScreen => {
                self.viewer_only = !self.viewer_only;
                let _ = ui;
            }
        }
    }

    fn handle_library_action(&mut self, ui: &mut Ui<'_>, action: LibraryAction) {
        match action {
            LibraryAction::Import => self.request_import_dialog(ui),
            LibraryAction::ToggleView => self.library_grid = !self.library_grid,
            LibraryAction::AddText => {
                let time = self.clock.time();
                let track = self
                    .project
                    .video_tracks
                    .last()
                    .or_else(|| self.project.video_tracks.first())
                    .map(|t| t.id);
                if let Some(track_id) = track {
                    let clip_id = self.history.mutate(&mut self.project, |project| {
                        let mut clip = ProjectClip::new(track_id, ProjectClipKind::Text, time, 4.0);
                        clip.text.string = "Title".to_owned();
                        let id = clip.id;
                        project.clips.push(clip);
                        id
                    });
                    self.selection = vec![clip_id];
                    self.dirty = true;
                }
            }
            LibraryAction::Select(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    self.media_selection = Some(asset.id);
                }
            }
            LibraryAction::AddToTimeline(idx) => {
                let Some(asset) = self.project.assets.get(idx).cloned() else {
                    return;
                };
                let start = self.clock.time();
                let dur = if asset.duration > 0.0 {
                    asset.duration
                } else {
                    5.0
                };
                let (track_id, kind) = match asset.kind {
                    MediaKind::Audio => (
                        self.project.audio_tracks.first().map(|t| t.id),
                        ProjectClipKind::Audio,
                    ),
                    MediaKind::Image => (
                        self.project.video_tracks.first().map(|t| t.id),
                        ProjectClipKind::Image,
                    ),
                    MediaKind::Video => (
                        self.project.video_tracks.first().map(|t| t.id),
                        ProjectClipKind::Video,
                    ),
                };
                if let Some(tid) = track_id {
                    let clip_id = self.history.mutate(&mut self.project, |project| {
                        let mut clip = ProjectClip::new(tid, kind, start, dur);
                        clip.asset_id = Some(asset.id);
                        let id = clip.id;
                        project.clips.push(clip);
                        crate::model::edit::resolve_overlaps(project, id);
                        id
                    });
                    self.selection = vec![clip_id];
                    self.media_selection = Some(asset.id);
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
        }
    }

    fn handle_dialog_action(&mut self, ui: &mut Ui<'_>, action: DialogAction) {
        match action {
            DialogAction::ChooseExportPath => self.request_export_dialog(ui),
            DialogAction::MagicPreview => {
                let plan = crate::magic::plan(&self.magic_form.prompt, &self.project);
                self.magic_form.preview_lines =
                    plan.edits.iter().map(|e| e.label().to_owned()).collect();
                self.magic_form.status = if plan.edits.is_empty() {
                    "No matching edits understood — try 'fade in', 'slow it down', 'add a title', or 'warm look'.".to_owned()
                } else {
                    format!("Planned {} edit(s):", plan.edits.len())
                };
            }
            DialogAction::MagicApply => {
                let prompt = self.magic_form.prompt.trim().to_owned();
                if !prompt.is_empty() && self.magic_form.history.last() != Some(&prompt) {
                    self.magic_form.history.push(prompt.clone());
                }
                let plan = crate::magic::plan(&prompt, &self.project);
                if !plan.edits.is_empty() {
                    self.magic_show = Some(crate::magic::Show::new(&plan));
                    self.magic_form.status =
                        format!("Applying {} edit(s)…", plan.edits.len());
                    self.magic_form.preview_lines.clear();
                }
            }
            DialogAction::ThemeChanged(theme) => {
                self.theme = theme;
            }
            DialogAction::LangChanged(lang) => {
                self.lang = lang;
            }
            DialogAction::ClipSplit => self.split_at_playhead(),
            DialogAction::ClipDissolve => {
                let ids = self.selection.clone();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::add_dissolve(project, &ids)
                }) > 0
                {
                    self.dirty = true;
                }
            }
            DialogAction::ClipDuplicate => {
                let ids = self.selection.clone();
                let created = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::duplicate(project, &ids)
                });
                if !created.is_empty() {
                    self.selection = created;
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            DialogAction::ClipDetachAudio => {
                let ids = self.selection.clone();
                let created = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::detach_audio(project, &ids)
                });
                if !created.is_empty() {
                    self.selection = created;
                    self.dirty = true;
                }
            }
            DialogAction::ClipFreeze => {
                if let Some(id) = self.selection.first().copied() {
                    let at = self.clock.time();
                    if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::freeze_frame(project, id, at, 2.0)
                    }) {
                        self.selection = vec![fid];
                        self.dirty = true;
                        self.preview_from = None;
                    }
                }
            }
            DialogAction::ClipReverse => {
                let ids = self.selection.clone();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::toggle_reverse(project, &ids)
                }) > 0
                {
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            DialogAction::ClipCopyGrade => {
                self.copied_grade = self.active_clip().and_then(|c| c.grade.clone());
            }
            DialogAction::ClipPasteGrade => {
                if let Some(grade) = self.copied_grade.clone() {
                    let ids = self.selection.clone();
                    self.history.mutate(&mut self.project, |project| {
                        for id in &ids {
                            if let Some(clip) = project.clip_mut(*id) {
                                clip.grade = Some(grade.clone());
                            }
                        }
                    });
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            DialogAction::ClipDelete => self.delete_selected(false),
            DialogAction::ClipRippleDelete => self.delete_selected(true),
        }
    }

    /// Builds tab header metadata `(title, dirty, is_active)` for the title bar strip.
    fn tab_headers(&self, active_title: &str) -> Vec<(String, bool, bool)> {
        if self.tabs.is_empty() {
            return vec![(active_title.to_owned(), self.dirty, true)];
        }
        let mut out = Vec::with_capacity(self.tabs.len() + 1);
        for (i, tab) in self.tabs.iter().enumerate() {
            if i == self.active_tab {
                out.push((active_title.to_owned(), self.dirty, true));
            }
            let name = tab
                .project_label
                .clone()
                .or_else(|| {
                    tab.path
                        .as_ref()
                        .and_then(|p| p.file_stem())
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| self.lang.t("未命名", "Untitled").to_owned());
            out.push((name, tab.dirty, false));
        }
        if self.active_tab >= self.tabs.len() {
            out.push((active_title.to_owned(), self.dirty, true));
        }
        out
    }

    fn snapshot_active_tab(&mut self) -> WorkspaceTab {
        WorkspaceTab {
            project: std::mem::take(&mut self.project),
            history: std::mem::replace(&mut self.history, History::new()),
            path: self.path.take(),
            project_label: self.project_label.take(),
            dirty: self.dirty,
            selection: std::mem::take(&mut self.selection),
            media_selection: self.media_selection.take(),
            playhead: self.clock.time(),
            seconds_visible: self.seconds_visible,
            scroll_offset: self.scroll_offset,
        }
    }

    fn restore_tab(&mut self, tab: WorkspaceTab) {
        self.project = tab.project;
        self.history = tab.history;
        self.path = tab.path;
        self.project_label = tab.project_label;
        self.dirty = tab.dirty;
        self.selection = tab.selection;
        self.media_selection = tab.media_selection;
        self.clock = Clock::new(self.project.fps);
        self.clock.seek(tab.playhead);
        self.seconds_visible = tab.seconds_visible;
        self.scroll_offset = tab.scroll_offset;
        self.audio.stop();
        self.captions.source = None;
        self.drag_ghosts.clear();
        self.viewer_drag = None;
        self.skim_time = None;
        self.preview_from = None;
        self.preview_frame = None;
        self.frame_revision += 1;
    }

    fn new_tab(&mut self) {
        let prev = self.snapshot_active_tab();
        let insert_at = self.active_tab.min(self.tabs.len());
        self.tabs.insert(insert_at, prev);
        self.active_tab = self.tabs.len();
        let mut fresh = Project::default();
        fresh.clips.clear();
        self.restore_tab(WorkspaceTab {
            project: fresh,
            history: History::new(),
            path: None,
            project_label: None,
            dirty: false,
            selection: Vec::new(),
            media_selection: None,
            playhead: 0.0,
            seconds_visible: 54.0,
            scroll_offset: 0.0,
        });
    }

    fn switch_tab(&mut self, target: usize) {
        let total = self.tabs.len() + 1;
        if target >= total || target == self.active_tab {
            return;
        }
        let current = self.snapshot_active_tab();
        let insert_at = self.active_tab.min(self.tabs.len());
        self.tabs.insert(insert_at, current);
        let next = self.tabs.remove(target);
        self.active_tab = target;
        self.restore_tab(next);
    }

    fn close_tab(&mut self, target: usize) {
        if self.tabs.is_empty() {
            return;
        }
        if target == self.active_tab {
            let next_idx = target.min(self.tabs.len() - 1);
            let next = self.tabs.remove(next_idx);
            self.active_tab = next_idx;
            self.restore_tab(next);
        } else {
            let vec_idx = if target > self.active_tab {
                target - 1
            } else {
                target
            };
            if vec_idx < self.tabs.len() {
                self.tabs.remove(vec_idx);
                if target < self.active_tab {
                    self.active_tab -= 1;
                }
            }
        }
    }

    fn handle_timeline_action(&mut self, action: TimelineAction) {
        match action {
            TimelineAction::SelectTool => self.tool_cut = false,
            TimelineAction::CutTool => self.tool_cut = true,
            TimelineAction::ToggleSnap => self.snapping = !self.snapping,
            TimelineAction::ToggleSticky => self.sticky = !self.sticky,
            TimelineAction::ToggleSkim => self.skimming = !self.skimming,
            TimelineAction::Split => self.split_at_playhead(),
            TimelineAction::Delete => self.delete_selected(false),
            TimelineAction::CloseGaps => {
                self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::close_all_gaps(project);
                });
                self.dirty = true;
                self.preview_from = None;
            }
            TimelineAction::ToggleTrackMute(idx) => {
                if let Some(track) = self.track_by_row_index_mut(idx) {
                    if track.kind == TrackKind::Video {
                        track.hidden = !track.hidden;
                    } else {
                        track.muted = !track.muted;
                    }
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                }
            }
            TimelineAction::ToggleTrackSolo(idx) => {
                if let Some(track) = self.track_by_row_index_mut(idx) {
                    track.solo = !track.solo;
                    self.dirty = true;
                }
            }
            TimelineAction::ToggleTrackLock(idx) => {
                if let Some(track) = self.track_by_row_index_mut(idx) {
                    track.locked = !track.locked;
                    self.dirty = true;
                }
            }
            TimelineAction::AddVideoTrack => {
                self.history.mutate(&mut self.project, |project| {
                    project
                        .video_tracks
                        .push(crate::model::Track::new(TrackKind::Video));
                });
                self.dirty = true;
            }
            TimelineAction::AddAudioTrack => {
                self.history.mutate(&mut self.project, |project| {
                    project
                        .audio_tracks
                        .push(crate::model::Track::new(TrackKind::Audio));
                });
                self.dirty = true;
            }
            TimelineAction::ScrollTo(offset) => {
                self.scroll_offset = offset.max(0.0);
            }
            TimelineAction::ClipDissolve => {
                let ids = self.selection.clone();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::add_dissolve(project, &ids)
                }) > 0
                {
                    self.dirty = true;
                }
            }
            TimelineAction::ClipDuplicate => {
                let ids = self.selection.clone();
                let created = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::duplicate(project, &ids)
                });
                if !created.is_empty() {
                    self.selection = created;
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            TimelineAction::ClipDetachAudio => {
                let ids = self.selection.clone();
                let created = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::detach_audio(project, &ids)
                });
                if !created.is_empty() {
                    self.selection = created;
                    self.dirty = true;
                }
            }
            TimelineAction::ClipFreeze => {
                if let Some(id) = self.selection.first().copied() {
                    let at = self.clock.time();
                    if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::freeze_frame(project, id, at, 2.0)
                    }) {
                        self.selection = vec![fid];
                        self.dirty = true;
                        self.preview_from = None;
                    }
                }
            }
            TimelineAction::ClipReverse => {
                let ids = self.selection.clone();
                if self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::toggle_reverse(project, &ids)
                }) > 0
                {
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            TimelineAction::ClipCopyGrade => {
                self.copied_grade = self.active_clip().and_then(|c| c.grade.clone());
            }
            TimelineAction::ClipPasteGrade => {
                if let Some(grade) = self.copied_grade.clone() {
                    let ids = self.selection.clone();
                    self.history.mutate(&mut self.project, |project| {
                        for id in &ids {
                            if let Some(clip) = project.clip_mut(*id) {
                                clip.grade = Some(grade.clone());
                            }
                        }
                    });
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            TimelineAction::ClipRippleDelete => self.delete_selected(true),
        }
    }

    fn track_by_row_index_mut(&mut self, idx: usize) -> Option<&mut crate::model::Track> {
        let vlen = self.project.video_tracks.len();
        if idx < vlen {
            self.project.video_tracks.get_mut(idx)
        } else {
            self.project.audio_tracks.get_mut(idx - vlen)
        }
    }

    fn split_at_playhead(&mut self) {
        let at = self.clock.time();
        let ids: Vec<Uuid> = if self.selection.is_empty() {
            self.project
                .clips
                .iter()
                .filter(|c| at > c.start && at < c.end())
                .map(|c| c.id)
                .collect()
        } else {
            self.selection.clone()
        };
        if ids.is_empty() {
            return;
        }
        let outcome = self.history.mutate(&mut self.project, |project| {
            crate::model::edit::split(project, &ids, at)
        });
        if !outcome.created.is_empty() {
            self.selection = outcome.created;
            self.dirty = true;
            self.preview_from = None;
        }
    }

    fn delete_selected(&mut self, ripple: bool) {
        if self.selection.is_empty() {
            return;
        }
        let ids = self.selection.clone();
        self.history.mutate(&mut self.project, |project| {
            crate::model::edit::remove(project, &ids, ripple);
        });
        self.selection.clear();
        self.dirty = true;
        self.preview_from = None;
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
            let points = if self.snapping {
                crate::ui::hit::snap_points(&self.project, self.clock.time(), &ids)
            } else {
                Vec::new()
            };
            self.history.mutate(&mut self.project, |project| {
                crate::ui::hit::apply_move_snapped(project, &ids, delta, &points, pps);
            });
            self.dirty = true;
        }
        if let Some((id, start, duration)) = step.trim {
            let points = if self.snapping {
                crate::ui::hit::snap_points(&self.project, self.clock.time(), &[id])
            } else {
                Vec::new()
            };
            let sticky = self.sticky;
            self.history.mutate(&mut self.project, |project| {
                if sticky {
                    crate::ui::hit::apply_trim_sticky(project, id, start, duration, &points, pps);
                } else {
                    crate::ui::hit::apply_trim_snapped(project, id, start, duration, &points, pps);
                }
            });
            self.dirty = true;
        }
    }

    /// The timeline's geometry this frame: where the lanes start, how many pixels a second takes,
    /// and where each track's row sits in the window.
    fn timeline_geometry(&self, window_w: f32, window_h: f32) -> crate::ui::hit::TimelineGeometry {
        let lane_x = timeline::HEADER_WIDTH;
        let lane_w = (window_w - lane_x - timeline::ROW_SCALE).max(1.0);
        let pps = lane_w / self.seconds_visible.max(0.001);
        let top = window_h - self.timeline_height_for(window_h)
            + timeline::TOOLBAR
            + 1.0
            + timeline::RULER;
        crate::ui::hit::TimelineGeometry::from_project(&self.project, pps, top)
            .with_scroll(self.scroll_offset as f64)
    }

    /// The highest visible title clip playing at `time`.
    pub fn title_clip_at(&self, time: f64) -> Option<&ProjectClip> {
        let mut best: Option<(&ProjectClip, usize)> = None;
        for clip in &self.project.clips {
            if clip.kind != ProjectClipKind::Text
                || time < clip.start
                || time >= clip.end()
            {
                continue;
            }
            let Some(layer) = self
                .project
                .video_tracks
                .iter()
                .position(|track| track.id == clip.track_id)
            else {
                continue;
            };
            if self.project.video_tracks[layer].hidden {
                continue;
            }
            if best.is_none_or(|(_, top)| layer >= top) {
                best = Some((clip, layer));
            }
        }
        best.map(|(clip, _)| clip)
    }

    /// The text of the highest title playing at `time`, which the viewer draws over the picture.
    pub fn title_at(&self, time: f64) -> String {
        self.title_clip_at(time)
            .map(|clip| clip.text.string.clone())
            .unwrap_or_default()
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
        self.captions.source = None;
        self.drag_ghosts.clear();
        self.viewer_drag = None;
        self.skim_time = None;
        self.preview_from = None;
        self.preview_frame = None;
        self.frame_revision += 1;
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
