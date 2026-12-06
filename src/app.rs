//! The application: the shell Editroom's `ContentView` builds, with each panel drawn by its own
//! canvas over one [`Project`].
//!
//! The project is the truth. Panels are handed borrowed rows derived from it every frame, so there
//! is no second copy of the edit to keep in step — an edit changes the project and the next frame
//! shows it, which is how cpui's immediate mode wants it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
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
use crate::model::file::{self, RecoveryDraft, RecoveryWriter};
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
const WORKSPACE_CONFIRM_DIALOG: &str = "confirm_workspace_change";
const WORKSPACE_SAVE_DIALOG: &str = "save_before_workspace_change";
const MARKER_DIALOG: &str = "editroom_marker_dialog";
const PASTE_ATTRS_DIALOG: &str = "editroom_paste_attrs_dialog";
const RECOVERY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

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
    /// The media row highlighted in the panel, plus optional Ctrl/Shift multi-selected asset IDs.
    pub media_selection: Option<Uuid>,
    media_multi: Vec<Uuid>,
    /// Persistent user settings (`%APPDATA%\Editroom\settings.json`).
    settings: crate::settings::UserSettings,
    /// Embedded Streamable HTTP MCP server (`http://127.0.0.1:47920/mcp`).
    mcp_server: Option<crate::mcp::http::LiveMcpServer>,
    mcp_notes: HashMap<Uuid, Vec<(f64, String)>>,
    mcp_call_count: u64,
    mcp_last_method: String,
    mcp_client_name: Option<String>,
    /// Newly downloaded assets from background async MCP calls (`download_media`) awaiting UI merge.
    mcp_async_assets: Arc<Mutex<Vec<crate::model::MediaAsset>>>,
    /// Number of currently running background async MCP tool calls (`export`, `get_transcript`, etc.).
    mcp_bg_inflight: Arc<std::sync::atomic::AtomicUsize>,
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
    /// Vertical timeline scroll offset, in pixels (`TL-048`).
    pub scroll_y: f32,
    /// Adjustable timeline track row height, in pixels (`30.0..=110.0`).
    pub row_height: f32,
    /// Hover skim time when Skim mode is active over the timeline lanes.
    skim_time: Option<f32>,
    /// Hover cut-blade preview time when the Cut/Blade tool (`C`) is active over the lanes.
    cut_blade: Option<f32>,
    /// Pointer anchor while dragging or scaling the selected clip directly inside the Viewer.
    viewer_drag: Option<ViewerDrag>,
    /// Active Source Preview override `(asset_id, source_time_s, top_left_pill_label)` when
    /// hover-scrubbing Media Library thumbnails or trimming a clip edge (`SourcePreview.swift`).
    source_preview: Option<(Uuid, f64, String)>,
    /// Active HSL color band selected in the Inspector (independent of shift values).
    inspector_hsl_band: crate::model::HueRange,
    /// Shared last MCP export status across live GUI background export threads.
    mcp_last_export: Arc<Mutex<Option<serde_json::Value>>>,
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
    /// Persistent state for the Export Sheet, Magic AI, and Settings modals.
    export_form: ExportForm,
    magic_form: MagicForm,
    settings_tab: dialogs::SettingsTab,
    /// Full-screen viewer-only mode (`ContentView.swift:18`, toggled with `F` / `Esc`).
    viewer_only: bool,
    /// In-app clip, color-grade (including HSL & Levels), and full-attribute clipboard.
    copied_clips: Vec<ProjectClip>,
    copied_grade: Option<crate::model::ColorGrade>,
    copied_hsl: Option<crate::model::HueSaturation>,
    copied_levels: Option<crate::model::LevelsAdjust>,
    copied_attrs: Option<ProjectClip>,
    paste_attrs: PasteAttrsForm,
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
    recovery_id: Uuid,
    recovery: Option<RecoveryWriter>,
    next_recovery: Option<Instant>,
    recovery_notice: Option<String>,
    pending_workspace_action: Option<PendingWorkspaceAction>,
    /// Background speech-to-captions transcription job & batch queue (`MD-041`).
    transcribe_job: Option<TranscribeJob>,
    transcribe_queue: Vec<Uuid>,
    /// Background Magic LLM planning job (`DL-063` / `MG-022`).
    magic_job: Option<MagicJob>,
    /// Asset currently being dragged from Media Library onto the timeline (`TL-058` / `UI-055`).
    library_drag_asset: Option<Uuid>,
    /// Asset currently waiting for a native file dialog to relink offline media (`MD-068`).
    relink_asset: Option<Uuid>,
    /// Currently selected caption block index in `self.captions.blocks`, if any.
    selected_caption: Option<usize>,
    caption_draft: Option<CaptionDraft>,
    /// Smoothed master audio peak meter (L, R) with attack/release ballistics (`EN-036`).
    meter_levels: (f32, f32),
    /// Per-audio-track smoothed meter levels keyed by track ID.
    track_meters: std::collections::HashMap<Uuid, f32>,
    /// Active on-clip fade handle, audio gain line, track gain pill, or ruler marker drag.
    clip_param_drag: Option<ClipParamDrag>,
    /// Live drag visual feedback (computed each frame while moving clips).
    drag_ghosts: Vec<(String, f32, f32)>,
    snap_guide: Option<f32>,
    drop_track: Option<String>,
    /// Live marquee box-selection rect in window coordinates (`TL-016`).
    marquee_rect: Option<Rect>,
    /// Hovered or actively trimmed clip edge `(track_name, time_s)` for 3.5px highlight (`TL-023`).
    trim_edge: Option<(String, f32)>,
    /// Currently edited ruler marker ID (opened in `MARKER_DIALOG`).
    editing_marker: Option<Uuid>,
    /// Cached detected music beat timestamps (seconds) & source clip key for Beat Grid (`MG-054`).
    beat_times: Vec<f32>,
    beat_source: Option<(Uuid, u64)>,
    /// Visual SceneTags per asset (`EN-061` / `B10`), populated asynchronously on background threads.
    scene_tags: Arc<Mutex<HashMap<Uuid, String>>>,
    scene_tags_pending: std::collections::HashSet<Uuid>,
    /// Collapsed media folder paths in the Media Library (`A1`).
    collapsed_folders: std::collections::HashSet<String>,
    /// Timestamp of last click on an audio track `0.0 dB` gain pill for double-click reset (`A3`).
    last_track_gain_click: Option<(Uuid, Instant)>,
    /// Timestamp of last click on an audio clip gain line for double-click reset to `0 dB`.
    last_clip_gain_click: Option<(Uuid, Instant)>,
    /// Multi-aspect batch export queue (`A4`).
    export_queue: Vec<(crate::engine::Shape, PathBuf)>,
    /// Background multi-turn Tool-Calling Magic AI agent job (`A6`).
    magic_agent_job: Option<Arc<Mutex<Option<Result<crate::magic::agent::AgentResult, String>>>>>,
    /// Background Claude Code / Codex CLI job driving the live timeline via MCP.
    magic_cli_job: Option<(
        crate::ui::dialogs::MagicBackend,
        Arc<Mutex<Option<Result<String, String>>>>,
    )>,
    /// Live animated multiplayer-style AI cursors gliding across the timeline during Magic / MCP edits.
    ai_cursors: Vec<LiveAiCursor>,
    /// True while a timeline context menu is open so clicks on menu items do not fall through to the lanes.
    timeline_menu_open: bool,
    /// True while the Viewer aspect-ratio dropdown menu is open so clicks do not fall through to the Viewer.
    viewer_menu_open: bool,
    /// Specific clip that was right-clicked to open the timeline context menu.
    context_clicked_clip: Option<Uuid>,
    /// Cached local tool health (`ffmpeg / ffprobe / ffplay / whisper / codex / claude`).
    env_health: crate::ui::dialogs::EnvHealth,
    /// When true, renders flat color clip bars instead of decoded filmstrips (`TimelinePanel.swift:Strip`).
    flat_strip: bool,
    /// Viewer magnification (`1.0` = Fit/Fill default, `0.5` = 50%, `2.0` = 200%).
    viewer_zoom: f32,
    /// Inline editable Timecode state in the Viewer transport bar.
    tc_editing: bool,
    tc_draft: String,
    /// Clip IDs blocking the current sticky trim drag (highlighted coral-red).
    trim_blockers: Vec<Uuid>,
    /// Concurrent MCP session registry: `session_id -> (display_brand, palette_slot)` so each
    /// simultaneous MCP worker (`ChatGPT`, `ChatGPT #2`, `Claude`, `Antigravity`, etc.) gets its
    /// own distinct colored multiplayer cursor on the timeline.
    mcp_sessions: HashMap<String, (String, usize)>,
    mcp_session_seq: usize,
}

#[derive(Debug, Clone)]
struct LiveAiCursor {
    key: String,
    label: String,
    color: cpui::Color,
    text_color: cpui::Color,
    track: String,
    cur_time: f32,
    target_time: f32,
    row_frac: f32,
    target_row_frac: f32,
    expires_at: Instant,
}

#[derive(Debug, Clone, Copy)]
struct PasteAttrsForm {
    grade: bool,
    transform: bool,
    effects: bool,
    audio: bool,
    fades: bool,
}

impl Default for PasteAttrsForm {
    fn default() -> Self {
        Self {
            grade: true,
            transform: true,
            effects: true,
            audio: false,
            fades: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum ViewerDrag {
    Move {
        start_x: f32,
        start_y: f32,
        orig_x: f64,
        orig_y: f64,
    },
    ScaleTitle {
        clip: Uuid,
        center_x: f32,
        center_y: f32,
        start_dist: f32,
        orig_size: f64,
    },
    MaskMove {
        clip: Uuid,
        start_x: f32,
        start_y: f32,
        orig_x: f64,
        orig_y: f64,
    },
    MaskEdge {
        clip: Uuid,
        /// 0 = Top, 1 = Bottom, 2 = Left, 3 = Right
        edge: u8,
        start_x: f32,
        start_y: f32,
        orig_x: f64,
        orig_y: f64,
        orig_w: f64,
        orig_h: f64,
    },
}

#[derive(Debug, Clone, Copy)]
enum ClipParamDrag {
    FadeIn { clip: Uuid },
    FadeOut { clip: Uuid },
    TransitionIn { clip: Uuid },
    Gain { clip: Uuid, row_y: f32, row_h: f32 },
    TrackGain { track: Uuid, start_y: f32, start_db: f64 },
    RowScale { edge: i8, start_y: f32, start_rh: f32 },
    Marker { id: Uuid, start_x: f32, moved: bool },
    RangeEdge { is_in: bool },
}

struct MagicJob {
    apply: bool,
    done: Arc<Mutex<Option<Result<crate::magic::Plan, String>>>>,
}

struct TranscribeJob {
    clip_id: Uuid,
    done: Arc<Mutex<Option<Result<crate::engine::transcribe::Transcript, String>>>>,
}

/// Snapshot of an inactive project tab in the multi-tab workspace.
struct WorkspaceTab {
    recovery_id: Uuid,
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
    scroll_y: f32,
    row_height: f32,
}

impl WorkspaceTab {
    fn empty() -> Self {
        Self {
            recovery_id: Uuid::new(),
            project: Project::default(),
            history: History::new(),
            path: None,
            project_label: None,
            dirty: false,
            selection: Vec::new(),
            media_selection: None,
            playhead: 0.0,
            seconds_visible: 54.0,
            scroll_offset: 0.0,
            scroll_y: 0.0,
            row_height: timeline::ROW_HEIGHT,
        }
    }
}

enum WorkspaceAction {
    CloseWindow,
    CloseTab(usize),
    New,
    Open(PathBuf),
}

struct PendingWorkspaceAction {
    action: WorkspaceAction,
    discarded: Vec<Uuid>,
    shown: bool,
}

/// Shared progress state for a background GUI export.
struct ExportJob {
    progress: Arc<Mutex<ExportState>>,
    cancel: Arc<AtomicBool>,
}

struct ExportState {
    fraction: f32,
    done: Option<Result<(PathBuf, Option<f64>), String>>,
}

/// One track, owned: what the timeline's header column draws, without borrowing the project.
struct TrackRow {
    name: String,
    kind: ClipKind,
    muted: bool,
    solo: bool,
    locked: bool,
    hidden: bool,
    level: f32,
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
    linked: bool,
    fade_in: f32,
    fade_out: f32,
    fade_in_curve: crate::model::clip::FadeCurve,
    fade_out_curve: crate::model::clip::FadeCurve,
    transition_in: f32,
    offline: bool,
    locked: bool,
    blocked: bool,
    freeze: bool,
    reversed: bool,
    graded: bool,
    solid_color: Option<[u8; 4]>,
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
                level: track.level,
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
                linked: clip.linked,
                fade_in: clip.fade_in,
                fade_out: clip.fade_out,
                fade_in_curve: clip.fade_in_curve,
                fade_out_curve: clip.fade_out_curve,
                transition_in: clip.transition_in,
                offline: clip.offline,
                locked: clip.locked,
                blocked: clip.blocked,
                freeze: clip.freeze,
                reversed: clip.reversed,
                graded: clip.graded,
                solid_color: clip.solid_color,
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
#[derive(Clone)]
struct CaptionRow {
    clip: Uuid,
    asset: Uuid,
    covered: Vec<f64>,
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
    asset: Uuid,
    start: f64,
    duration: f64,
    source_start: f64,
    speed: f64,
    path: PathBuf,
    fixes: Vec<crate::model::project::CaptionFix>,
}

/// The caption blocks, and where they came from. See [`CaptionSource`].
#[derive(Default)]
struct CaptionCache {
    sources: Vec<CaptionSource>,
    blocks: Vec<CaptionRow>,
    transcripts: HashMap<(Uuid, PathBuf), crate::engine::transcribe::Transcript>,
}

struct CaptionDraft {
    clip: Uuid,
    asset: Uuid,
    covered: Vec<f64>,
    original: String,
    text: String,
    focused: bool,
}

impl CaptionDraft {
    fn for_row(row: &CaptionRow) -> Self {
        Self {
            clip: row.clip,
            asset: row.asset,
            covered: row.covered.clone(),
            original: row.text.clone(),
            text: row.text.clone(),
            focused: false,
        }
    }

    fn matches(&self, row: &CaptionRow) -> bool {
        self.clip == row.clip && self.asset == row.asset && self.covered == row.covered
    }
}

/// Decodes the viewer's frame on a thread of its own.
///
/// ffmpeg takes tens of milliseconds per frame; doing that inside ui froze the window while
/// scrubbing. The window now asks for a frame and keeps drawing the one it has until this thread
/// replaces it.
struct FrameLoader {
    requests: std::sync::mpsc::Sender<FrameRequest>,
    latest: std::sync::Arc<std::sync::Mutex<Option<LoadedFrame>>>,
    waker: std::sync::Arc<std::sync::Mutex<Option<cpui::Waker>>>,
    serial: u64,
    /// The serial the window is waiting for, if any.
    waiting: Option<u64>,
}

/// Real dual-clip A->B transition preview descriptor blended inside `FrameLoader`.
struct TransitionBlend {
    prev_path: std::path::PathBuf,
    prev_time: f64,
    prev_vf: Option<String>,
    kind: crate::model::TransitionKind,
    progress: f32,
}

/// One upper visual layer composited over the base video frame (`EN-018`).
struct CompositeLayer {
    path: Option<std::path::PathBuf>,
    solid_rgba: Option<[u8; 4]>,
    time: f64,
    extra_vf: Option<String>,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
}

struct FrameRequest {
    serial: u64,
    path: std::path::PathBuf,
    time: f64,
    fps: f64,
    streaming: bool,
    extra_vf: Option<String>,
    base_scale: f32,
    base_x: f32,
    base_y: f32,
    overlays: Vec<CompositeLayer>,
    transition: Option<TransitionBlend>,
}

/// Blends outgoing clip frame `prev` (A) into incoming clip frame `curr` (B) in place.
fn blend_transition(
    curr: &mut crate::engine::Rgba,
    prev: &crate::engine::Rgba,
    kind: crate::model::TransitionKind,
    progress: f32,
) {
    let u = progress.clamp(0.0, 1.0);
    let cw = curr.width as usize;
    let ch = curr.height as usize;
    let pw = prev.width as usize;
    let ph = prev.height as usize;
    if cw == 0 || ch == 0 || pw == 0 || ph == 0 {
        return;
    }
    let split_x = u * cw as f32;
    for y in 0..ch {
        let py = (y * ph) / ch;
        let p_row = py * pw * 4;
        let c_row = y * cw * 4;
        for x in 0..cw {
            let px = (x * pw) / cw;
            let pi = p_row + px * 4;
            let ci = c_row + x * 4;
            let pr = f32::from(prev.pixels[pi]);
            let pg = f32::from(prev.pixels[pi + 1]);
            let pb = f32::from(prev.pixels[pi + 2]);
            let cr = f32::from(curr.pixels[ci]);
            let cg = f32::from(curr.pixels[ci + 1]);
            let cb = f32::from(curr.pixels[ci + 2]);
            let (r, g, b) = match kind {
                crate::model::TransitionKind::Dissolve => (
                    pr * (1.0 - u) + cr * u,
                    pg * (1.0 - u) + cg * u,
                    pb * (1.0 - u) + cb * u,
                ),
                crate::model::TransitionKind::Wipe => {
                    // 3px feathered horizontal curtain revealing B from left to right over A.
                    let w = ((split_x - x as f32 + 1.5) / 3.0).clamp(0.0, 1.0);
                    (
                        pr * (1.0 - w) + cr * w,
                        pg * (1.0 - w) + cg * w,
                        pb * (1.0 - w) + cb * w,
                    )
                }
                crate::model::TransitionKind::DipToBlack => {
                    if u < 0.5 {
                        let k = (1.0 - u * 2.0).clamp(0.0, 1.0);
                        (pr * k, pg * k, pb * k)
                    } else {
                        let k = ((u - 0.5) * 2.0).clamp(0.0, 1.0);
                        (cr * k, cg * k, cb * k)
                    }
                }
            };
            curr.pixels[ci] = r.round().clamp(0.0, 255.0) as u8;
            curr.pixels[ci + 1] = g.round().clamp(0.0, 255.0) as u8;
            curr.pixels[ci + 2] = b.round().clamp(0.0, 255.0) as u8;
            curr.pixels[ci + 3] = 255;
        }
    }
}

/// Alpha-composites `fg` onto `bg` in place using `fg`'s transform `(scale, ox, oy)` and
/// straight RGBA Porter-Duff `source-over` blending (`unsafe_code = "deny"`).
fn composite_over(
    bg: &mut crate::engine::Rgba,
    fg: &crate::engine::Rgba,
    scale: f32,
    offset_x: f32,
    offset_y: f32,
) {
    let bw = bg.width as i32;
    let bh = bg.height as i32;
    if bw <= 0 || bh <= 0 || fg.width == 0 || fg.height == 0 {
        return;
    }
    let s = scale.clamp(0.05, 10.0);
    let bg_aspect = bw as f32 / bh as f32;
    let fg_aspect = fg.width as f32 / fg.height as f32;
    let (fit_w, fit_h) = if bg_aspect > fg_aspect {
        (bh as f32 * fg_aspect, bh as f32)
    } else {
        (bw as f32, bw as f32 / fg_aspect.max(1e-4))
    };
    let draw_w = (fit_w * s).max(1.0);
    let draw_h = (fit_h * s).max(1.0);
    let dst_x0 = ((bw as f32 - draw_w) * 0.5 + offset_x * bw as f32).round() as i32;
    let dst_y0 = ((bh as f32 - draw_h) * 0.5 + offset_y * bh as f32).round() as i32;
    let x_start = dst_x0.max(0);
    let y_start = dst_y0.max(0);
    let x_end = (dst_x0 + draw_w.round() as i32).min(bw);
    let y_end = (dst_y0 + draw_h.round() as i32).min(bh);
    let fw = fg.width as usize;
    let fh = fg.height as usize;
    let bw_u = bg.width as usize;
    for y in y_start..y_end {
        let fy = (((y - dst_y0) as f32 / draw_h) * fh as f32)
            .clamp(0.0, (fh - 1) as f32) as usize;
        for x in x_start..x_end {
            let fx = (((x - dst_x0) as f32 / draw_w) * fw as f32)
                .clamp(0.0, (fw - 1) as f32) as usize;
            let si = (fy * fw + fx) * 4;
            let a = fg.pixels[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let di = (y as usize * bw_u + x as usize) * 4;
            if a == 255 {
                bg.pixels[di] = fg.pixels[si];
                bg.pixels[di + 1] = fg.pixels[si + 1];
                bg.pixels[di + 2] = fg.pixels[si + 2];
                bg.pixels[di + 3] = 255;
            } else {
                let inv = 255 - a;
                bg.pixels[di] = ((fg.pixels[si] as u32 * a + bg.pixels[di] as u32 * inv) / 255) as u8;
                bg.pixels[di + 1] = ((fg.pixels[si + 1] as u32 * a + bg.pixels[di + 1] as u32 * inv) / 255) as u8;
                bg.pixels[di + 2] = ((fg.pixels[si + 2] as u32 * a + bg.pixels[di + 2] as u32 * inv) / 255) as u8;
                bg.pixels[di + 3] = (a + (bg.pixels[di + 3] as u32 * inv) / 255).min(255) as u8;
            }
        }
    }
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
        let waker: std::sync::Arc<std::sync::Mutex<Option<cpui::Waker>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = latest.clone();
        let thread_waker = waker.clone();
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
                if let Ok(mut rgba) = decoded {
                    // Multi-track live Alpha compositing (`EN-018`): blend upper picture/solid layers
                    // bottom-up onto the base preview frame.
                    if !request.overlays.is_empty() {
                        // If base has non-identity transform, re-place base onto black canvas first.
                        if (request.base_scale - 1.0).abs() > 1e-3
                            || request.base_x.abs() > 1e-3
                            || request.base_y.abs() > 1e-3
                        {
                            let mut canvas = crate::engine::Rgba {
                                width: rgba.width,
                                height: rgba.height,
                                pixels: vec![0u8; (rgba.width * rgba.height * 4) as usize],
                            };
                            composite_over(
                                &mut canvas,
                                &rgba,
                                request.base_scale,
                                request.base_x,
                                request.base_y,
                            );
                            rgba = canvas;
                        }
                        for layer in &request.overlays {
                            if let Some(col) = layer.solid_rgba {
                                let solid = crate::engine::Rgba {
                                    width: 4,
                                    height: 4,
                                    pixels: col.repeat(16),
                                };
                                composite_over(
                                    &mut rgba,
                                    &solid,
                                    layer.scale,
                                    layer.offset_x,
                                    layer.offset_y,
                                );
                            } else if let Some(path) = &layer.path
                                && let Ok(fg) = crate::engine::frame::frame_at_filtered(
                                    path,
                                    layer.time,
                                    rgba.width.min(960),
                                    rgba.height.min(960),
                                    layer.extra_vf.as_deref(),
                                )
                            {
                                composite_over(
                                    &mut rgba,
                                    &fg,
                                    layer.scale,
                                    layer.offset_x,
                                    layer.offset_y,
                                );
                            }
                        }
                    }
                    if let Some(tr) = &request.transition
                        && let Ok(prev_rgba) = crate::engine::frame::frame_at_filtered(
                            &tr.prev_path,
                            tr.prev_time,
                            rgba.width,
                            rgba.height,
                            tr.prev_vf.as_deref(),
                        )
                    {
                        blend_transition(&mut rgba, &prev_rgba, tr.kind, tr.progress);
                    }
                    if let Ok(mut slot) = sink.lock() {
                        *slot = Some(LoadedFrame {
                            serial: request.serial,
                            rgba,
                        });
                    }
                    if let Ok(g) = thread_waker.lock()
                        && let Some(w) = g.as_ref()
                    {
                        w.wake();
                    }
                }
            }
        });
        FrameLoader {
            requests,
            latest,
            waker,
            serial: 0,
            waiting: None,
        }
    }

    fn set_waker(&self, waker: cpui::Waker) {
        if let Ok(mut g) = self.waker.lock() {
            *g = Some(waker);
        }
    }

    /// Asks for the frame at `time`; returns the serial to wait for.
    #[allow(clippy::too_many_arguments)]
    fn request(
        &mut self,
        path: std::path::PathBuf,
        time: f64,
        fps: f64,
        streaming: bool,
        extra_vf: Option<String>,
        base_transform: (f32, f32, f32),
        overlays: Vec<CompositeLayer>,
        transition: Option<TransitionBlend>,
    ) -> u64 {
        self.serial += 1;
        self.waiting = Some(self.serial);
        let _ = self.requests.send(FrameRequest {
            serial: self.serial,
            path,
            time,
            fps,
            streaming: streaming && overlays.is_empty() && transition.is_none(),
            extra_vf,
            base_scale: base_transform.0,
            base_x: base_transform.1,
            base_y: base_transform.2,
            overlays,
            transition,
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
        let settings = crate::settings::UserSettings::load();
        let initial_theme = settings.app_theme();
        let initial_lang = settings.lang();
        let mut magic_form = MagicForm::default();
        let env_health = crate::ui::dialogs::EnvHealth {
            ffmpeg: crate::magic::agent::has_cli("ffmpeg"),
            ffprobe: crate::magic::agent::has_cli("ffprobe"),
            ffplay: crate::magic::agent::has_cli("ffplay"),
            whisper: crate::magic::agent::has_cli("whisper")
                || crate::magic::agent::has_cli("whisper-cli")
                || crate::magic::agent::has_cli("faster-whisper"),
            codex: crate::magic::agent::has_cli("codex"),
            claude: crate::magic::agent::has_cli("claude"),
        };
        magic_form.cli_claude_ready = env_health.claude;
        magic_form.cli_codex_ready = env_health.codex;
        if magic_form.cli_codex_ready && !magic_form.cli_claude_ready {
            magic_form.backend = crate::ui::dialogs::MagicBackend::ChatGpt;
        }
        let init_library_w = settings
            .library_width
            .map(|w| w.clamp(LIBRARY_MIN, LIBRARY_MAX))
            .unwrap_or(LIBRARY_DEFAULT);
        let init_timeline_h = settings
            .timeline_height
            .map(|h| h.max(TIMELINE_MIN))
            .unwrap_or(TIMELINE_DEFAULT);
        let init_library_grid = settings.library_grid;
        EditroomApp {
            theme: initial_theme,
            system_dark: crate::settings::system_is_dark(),
            library_width: init_library_w,
            timeline_height: init_timeline_h,
            project: Project::default(),
            history: History::new(),
            clock: Clock::new(30.0),
            selection: Vec::new(),
            media_selection: None,
            media_multi: Vec::new(),
            settings,
            mcp_server: None,
            mcp_notes: HashMap::new(),
            mcp_call_count: 0,
            mcp_last_method: String::new(),
            mcp_client_name: None,
            mcp_async_assets: Arc::new(Mutex::new(Vec::new())),
            mcp_bg_inflight: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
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
            scroll_y: 0.0,
            row_height: timeline::ROW_HEIGHT,
            skim_time: None,
            cut_blade: None,
            viewer_drag: None,
            source_preview: None,
            inspector_hsl_band: crate::model::HueRange::Master,
            mcp_last_export: Arc::new(Mutex::new(None)),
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
            magic_form,
            settings_tab: dialogs::SettingsTab::General,
            viewer_only: false,
            copied_clips: Vec::new(),
            copied_grade: None,
            copied_hsl: None,
            copied_levels: None,
            copied_attrs: None,
            paste_attrs: PasteAttrsForm::default(),
            media_revision: 0,
            applied_theme: None,
            lang: initial_lang,
            library_grid: init_library_grid,
            tabs: Vec::new(),
            active_tab: 0,
            recovery_id: Uuid::new(),
            recovery: None,
            next_recovery: None,
            recovery_notice: None,
            pending_workspace_action: None,
            transcribe_job: None,
            transcribe_queue: Vec::new(),
            magic_job: None,
            library_drag_asset: None,
            relink_asset: None,
            selected_caption: None,
            caption_draft: None,
            meter_levels: (0.0, 0.0),
            track_meters: std::collections::HashMap::new(),
            clip_param_drag: None,
            drag_ghosts: Vec::new(),
            snap_guide: None,
            drop_track: None,
            marquee_rect: None,
            trim_edge: None,
            editing_marker: None,
            beat_times: Vec::new(),
            beat_source: None,
            scene_tags: Arc::new(Mutex::new(HashMap::new())),
            scene_tags_pending: std::collections::HashSet::new(),
            collapsed_folders: std::collections::HashSet::new(),
            last_track_gain_click: None,
            last_clip_gain_click: None,
            export_queue: Vec::new(),
            magic_agent_job: None,
            magic_cli_job: None,
            ai_cursors: Vec::new(),
            timeline_menu_open: false,
            viewer_menu_open: false,
            context_clicked_clip: None,
            env_health,
            flat_strip: false,
            viewer_zoom: 1.0,
            tc_editing: false,
            tc_draft: String::new(),
            trim_blockers: Vec::new(),
            mcp_sessions: HashMap::new(),
            mcp_session_seq: 0,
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

    /// The primary selected clip (supports a single clip or a single linked Video+Audio pair).
    pub fn active_clip(&self) -> Option<&ProjectClip> {
        match self.selection.as_slice() {
            [] => None,
            [id] => self.project.clip(*id),
            ids => {
                // If every selected clip shares the same link_id, treat the pair as one clip,
                // preferring the non-audio side so Video+Audio pairs show picture controls.
                let first_link = ids.first().and_then(|id| self.project.clip(*id))?.link_id?;
                if ids
                    .iter()
                    .all(|id| self.project.clip(*id).and_then(|c| c.link_id) == Some(first_link))
                {
                    ids.iter()
                        .filter_map(|id| self.project.clip(*id))
                        .find(|c| c.kind != ProjectClipKind::Audio)
                        .or_else(|| self.project.clip(ids[0]))
                } else {
                    None
                }
            }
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
                level: 0.0,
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
                level: self.track_meters.get(&track.id).copied().unwrap_or(0.0),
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
                linked: clip.link_id.is_some(),
                fade_in: clip.fade_in as f32,
                fade_out: clip.fade_out as f32,
                fade_in_curve: clip.in_curve(),
                fade_out_curve: clip.out_curve(),
                transition_in: clip.transition_in.map(|tr| tr.duration as f32).unwrap_or(0.0),
                // A clip is offline when its project was opened from disk and the file it names
                // is no longer there. The sample project's media never existed.
                offline: self.path.is_some() && path.as_ref().is_some_and(|path| !path.exists()),
                locked: self.project.is_locked(clip.track_id),
                blocked: self.trim_blockers.contains(&clip.id),
                freeze: clip.is_freeze(),
                reversed: clip.plays_backwards(),
                graded: clip.grade.as_ref().is_some_and(|g| !g.is_neutral())
                    || clip.hue_saturation.as_ref().is_some_and(|h| !h.is_neutral())
                    || clip.levels.as_ref().is_some_and(|l| !l.is_neutral()),
                solid_color: (clip.kind == ProjectClipKind::Solid).then(|| [
                    (clip.color.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (clip.color.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (clip.color.b.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (clip.color.a.clamp(0.0, 1.0) * 255.0).round() as u8,
                ]),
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

    /// Fills the caption blocks, if the project asks for a set that is not already in hand.
    fn fill_captions(&mut self) {
        let sources: Vec<_> = self
            .project
            .clips
            .iter()
            .filter(|clip| clip.captioned == Some(true))
            .filter_map(|clip| {
                let asset = self.project.asset(clip.asset_id?)?;
                Some(CaptionSource {
                    clip: clip.id,
                    asset: asset.id,
                    start: clip.start,
                    duration: clip.duration,
                    source_start: clip.source_start,
                    speed: clip.speed,
                    path: PathBuf::from(asset.url()),
                    fixes: self.project.caption_fixes_for(asset.id).to_vec(),
                })
            })
            .collect();
        if self.captions.sources == sources {
            return;
        }
        let selected = self
            .selected_caption
            .and_then(|index| self.captions.blocks.get(index))
            .and_then(|row| Some((row.clip, *row.covered.first()?)));
        let mut blocks = Vec::new();
        for source in &sources {
            let transcript = self
                .captions
                .transcripts
                .get(&(source.asset, source.path.clone()));
            let cached = if transcript.is_none() {
                crate::engine::transcribe::load_cached(&source.path)
            } else {
                None
            };
            let Some(transcript) = transcript.or(cached.as_ref()) else {
                continue;
            };
            for block in crate::engine::captions::blocks_with_fixes(
                &transcript.words,
                &source.fixes,
                source.start,
                source.start + source.duration,
                source.source_start,
                source.speed,
            ) {
                blocks.push(CaptionRow {
                    clip: source.clip,
                    asset: source.asset,
                    covered: block.covered(),
                    start: block.start as f32,
                    end: block.end as f32,
                    text: block.text(),
                    words: block
                        .words
                        .iter()
                        .map(|word| (word.start as f32, word.end as f32))
                        .collect(),
                });
            }
        }
        blocks.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.selected_caption = selected.and_then(|(clip, first)| {
            blocks.iter().position(|row| row.clip == clip && row.covered.contains(&first))
        });
        self.captions.sources = sources;
        self.captions.blocks = blocks;
    }

    fn reset_caption_selection(&mut self) {
        self.selected_caption = None;
        self.caption_draft = None;
        self.captions.sources.clear();
        self.captions.blocks.clear();
    }

    fn commit_caption_draft(&mut self) {
        let Some(draft) = &mut self.caption_draft else {
            return;
        };
        let text = draft.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text == draft.original {
            return;
        }
        if self.project.clip(draft.clip).and_then(|clip| clip.asset_id) != Some(draft.asset) {
            return;
        }
        self.history.mutate(&mut self.project, |project| {
            project.set_caption_text(draft.asset, &draft.covered, &text);
        });
        draft.original = text;
        self.dirty = true;
        self.frame_revision = self.frame_revision.wrapping_add(1);
    }

    fn caption_text_for<'a>(&'a self, row: &'a CaptionRow) -> &'a str {
        self.caption_draft
            .as_ref()
            .filter(|draft| draft.text != draft.original && draft.matches(row))
            .map_or(row.text.as_str(), |draft| draft.text.as_str())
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
                .enumerate()
                .map(|(idx, block)| {
                    let text = self.caption_text_for(block);
                    CaptionBlock {
                        start: block.start,
                        end: block.end,
                        text,
                        lit: if text == block.text
                            && track.style.highlight
                            && playhead >= block.start
                            && playhead < block.end
                        {
                            block.words.iter().position(|(start, end)| {
                                playhead >= *start && playhead < *end
                            })
                        } else {
                            None
                        },
                        selected: self.selected_caption == Some(idx),
                    }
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
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        if let Some(server) = &self.mcp_server {
            server.set_waker(app.waker());
        }
        self.media_worker.set_waker(app.waker());
        self.frames.set_waker(app.waker());
        if self.media_worker.take_dirty() {
            self.media_revision = self.media_revision.wrapping_add(1);
        }
        // Service live MCP requests immediately on wake — even when the window is minimized or
        // unfocused and Windows pauses `WM_PAINT` / `App::ui`.
        self.drain_mcp_requests();
        if app.windows().is_empty() {
            app.quit();
        }
    }

    fn close_requested(&mut self, _window: cpui::Window) -> bool {
        self.commit_caption_draft();
        if let Some(pending) = &self.pending_workspace_action {
            if matches!(pending.action, WorkspaceAction::CloseWindow) {
                return false;
            }
        }
        let pending = PendingWorkspaceAction {
            action: WorkspaceAction::CloseWindow,
            discarded: Vec::new(),
            shown: false,
        };
        if self.workspace_prompt_tab(&pending).is_some() {
            self.pending_workspace_action = Some(pending);
            false
        } else {
            true
        }
    }

    /// The viewer's picture, and the timeline's lanes. `custom_area` hands each area's rectangle
    /// here, and what it draws goes straight into the window's pixels: the decoded frame for the
    /// viewer, the clips for the lanes.
    fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: Rect) {
        if tag == crate::ui::screen::TAG {
            let now = self.skim_time.map(f64::from).unwrap_or_else(|| self.clock.time());
            let title_clips = self.title_clips_at(now);
            let title_overlays: Vec<crate::ui::screen::TitleOverlay<'_>> = title_clips
                .into_iter()
                .map(|c| {
                    let (ts, tx, ty) = c
                        .transform
                        .map(|t| t.at((now - c.start).max(0.0)))
                        .unwrap_or((1.0, 0.0, 0.0));
                    let shadow = c.text.shadow.as_ref();
                    let outline = c.text.outline.as_ref();
                    let alpha = c.fade_gain((now - c.start).max(0.0)) as f32;
                    crate::ui::screen::TitleOverlay {
                        text: &c.text.string,
                        size: c.text.size as f32,
                        bold: c.text.bold,
                        color: canvas_colour(c.text.color),
                        outline: outline.is_some_and(|o| o.on),
                        outline_color: outline
                            .map(|o| canvas_colour(o.color))
                            .unwrap_or(cpui::Color::hex(0x000000)),
                        outline_width: outline.map(|o| o.width as f32).unwrap_or(6.0),
                        shadow: shadow.is_some_and(|s| s.on),
                        shadow_color: shadow
                            .map(|s| canvas_colour(s.color))
                            .unwrap_or(cpui::Color::hex(0x000000)),
                        shadow_opacity: shadow.map(|s| s.opacity as f32).unwrap_or(0.0),
                        shadow_offset: shadow.map(|s| s.distance as f32).unwrap_or(4.0),
                        alpha,
                        anchor_x: c.text.x as f32,
                        anchor_y: c.text.y as f32,
                        scale: ts as f32,
                        offset_x: tx as f32,
                        offset_y: ty as f32,
                        selected: self.selection.contains(&c.id),
                    }
                })
                .collect();
            let mask_overlay = (!self.clock.is_playing() && self.source_preview.is_none())
                .then(|| {
                    self.active_clip()
                        .filter(|c| now >= c.start && now < c.end())
                        .and_then(|c| c.mask.filter(|m| m.on))
                        .map(|m| crate::ui::screen::MaskOverlay {
                            x: m.x as f32,
                            y: m.y as f32,
                            w: m.width as f32,
                            h: m.height as f32,
                        })
                })
                .flatten();
            let source_pill = self.source_preview.as_ref().map(|(_, _, lbl)| lbl.as_str());
            let active_clip = self.picture_clip_at(now);
            let solid_clip = self.solid_clip_at(now);
            let visual_layers = self.visual_layers_at(now);
            let has_composited_overlays = visual_layers.len() > 1 && active_clip.is_some();
            let top_visual = match (active_clip, solid_clip) {
                (Some(p), Some(s)) => {
                    let p_rank = self.project.video_tracks.iter().position(|t| t.id == p.track_id).unwrap_or(0);
                    let s_rank = self.project.video_tracks.iter().position(|t| t.id == s.track_id).unwrap_or(0);
                    if s_rank >= p_rank { Some(s) } else { Some(p) }
                }
                (Some(p), None) => Some(p),
                (None, Some(s)) => Some(s),
                (None, None) => None,
            };
            // Only fall back to standalone solid rect when there is NO picture layer underneath;
            // when V2 Solid sits above V1 Video, `FrameLoader` already alpha-blends it onto `preview_frame`.
            let showing_solid = active_clip.is_none() && solid_clip.is_some();
            let solid_color = showing_solid.then(|| canvas_colour(solid_clip.unwrap().color));
            let clip_label = top_visual.map(|c| self.clip_name(c));
            let clip_look = active_clip
                .and_then(|c| c.asset_id)
                .and_then(|id| self.project.asset(id))
                .map(EditroomApp::thumb_look);
            // When `FrameLoader` already composited multi-track layers (including base & overlay
            // transforms) into `preview_frame`, pass identity here so the frame isn't double-transformed.
            let (tr_scale, tr_x, tr_y) = if has_composited_overlays {
                (1.0, 0.0, 0.0)
            } else {
                top_visual
                    .map(|c| {
                        c.transform
                            .map(|t| t.at((now - c.start).max(0.0)))
                            .unwrap_or((1.0, 0.0, 0.0))
                    })
                    .unwrap_or((1.0, 0.0, 0.0))
            };
            let (fade_black, wipe_progress) = top_visual
                .map(|c| {
                    let into = (now - c.start).max(0.0);
                    let rem = (c.end() - now).max(0.0);
                    let mut alpha = 1.0_f64;
                    let mut wipe: Option<f32> = None;
                    if c.fade_in > 1e-4 && into < c.fade_in {
                        alpha = alpha.min(c.in_curve().apply((into / c.fade_in).clamp(0.0, 1.0)));
                    }
                    if let Some(tr) = c.transition_in.as_ref()
                        && tr.duration > 1e-4
                        && into < tr.duration
                    {
                        // When a preceding clip exists on the same track, `FrameLoader` blends
                        // a real A->B transition directly into `preview_frame`, so skip the
                        // single-clip black fallback curtain.
                        let has_prev = self.preceding_visual_clip(c).is_some()
                            && self.preview_frame.is_some();
                        if !has_prev {
                            let u = (into / tr.duration).clamp(0.0, 1.0);
                            match tr.kind {
                                crate::model::TransitionKind::Wipe => {
                                    wipe = Some(u as f32);
                                }
                                crate::model::TransitionKind::DipToBlack => {
                                    alpha = alpha.min(((u - 0.35) / 0.65).clamp(0.0, 1.0));
                                }
                                crate::model::TransitionKind::Dissolve => {
                                    alpha = alpha.min(u);
                                }
                            }
                        }
                    }
                    if c.fade_out > 1e-4 && rem < c.fade_out {
                        alpha = alpha.min(c.out_curve().apply((rem / c.fade_out).clamp(0.0, 1.0)));
                    }
                    ((1.0 - alpha).clamp(0.0, 1.0) as f32, wipe)
                })
                .unwrap_or((0.0, None));
            let caption_overlay = self.project.captions.as_ref().and_then(|track| {
                if track.hidden {
                    return None;
                }
                let block = self
                    .captions
                    .blocks
                    .iter()
                    .find(|b| (now as f32) >= b.start && (now as f32) < b.end)?;
                let lit_word = if track.style.highlight {
                    block.words.iter().position(|w| (now as f32) >= w.0 && (now as f32) < w.1)
                } else {
                    None
                };
                Some(crate::ui::screen::CaptionOverlay {
                    text: self.caption_text_for(block),
                    size: track.style.size as f32,
                    y: track.style.y as f32,
                    outline: track.style.outline,
                    lit_word,
                    text_color: canvas_colour(track.style.text_color),
                    highlight_color: canvas_colour(track.style.highlight_color),
                })
            });
            let aspect = (self.project.width.max(1) as f32) / (self.project.height.max(1) as f32);
            let screen = crate::ui::screen::Screen {
                palette: self.palette(),
                aspect,
                picture: if showing_solid && source_pill.is_none() {
                    None
                } else {
                    self.preview_frame.as_ref()
                },
                solid_color,
                clip_label: clip_label.as_deref(),
                clip_look,
                scale: if source_pill.is_some() { 1.0 } else { tr_scale as f32 },
                offset_x: if source_pill.is_some() { 0.0 } else { tr_x as f32 },
                offset_y: if source_pill.is_some() { 0.0 } else { tr_y as f32 },
                fill: self.fit_fill,
                zoom: self.viewer_zoom,
                fade_black: if source_pill.is_some() { 0.0 } else { fade_black },
                wipe_progress: if source_pill.is_some() { None } else { wipe_progress },
                caption: if source_pill.is_some() { None } else { caption_overlay },
                titles: if source_pill.is_some() { &[] } else { &title_overlays },
                mask_overlay,
                source_pill,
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
            let now_cur = Instant::now();
            let bob_phase = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f32())
                .unwrap_or(0.0);
            let ai_cursors: Vec<timeline::AiCursor<'_>> = self
                .ai_cursors
                .iter()
                .enumerate()
                .map(|(idx, c)| {
                    let rem = c.expires_at.saturating_duration_since(now_cur).as_secs_f32();
                    let alpha = (rem / 0.5).clamp(0.0, 1.0);
                    let bob = ((bob_phase * 2.6 + idx as f32 * 1.3).sin() * 0.035) * alpha;
                    timeline::AiCursor {
                        label: c.label.as_str(),
                        color: c.color,
                        text_color: c.text_color,
                        track: c.track.as_str(),
                        time: c.cur_time,
                        row_frac: (c.row_frac + bob).clamp(0.15, 0.92),
                        alpha,
                    }
                })
                .collect();
            let marker_list = self.project.marker_list();
            let marker_views: Vec<(f32, u32, &str)> = marker_list
                .iter()
                .map(|m| (m.time as f32, m.tint.hex(), m.name.as_str()))
                .collect();
            let timeline = Timeline {
                palette: self.palette(),
                lang: self.lang,
                tracks: &headers,
                clips: &clips,
                seconds_visible: self.seconds_visible,
                scroll_offset: self.scroll_offset,
                scroll_y: self.scroll_y,
                row_height: self.row_height,
                total_duration: self.project.duration() as f32,
                fps: self.project.fps as f32,
                playhead: self.clock.time() as f32,
                in_point: self.project.in_point.map(|t| t as f32),
                out_point: self.project.out_point.map(|t| t as f32),
                markers: &marker_views,
                skim_time: self.skim_time,
                cut_blade: self.cut_blade,
                snap_guide: self.snap_guide,
                drop_track: self.drop_track.as_deref(),
                drag_ghosts: &self
                    .drag_ghosts
                    .iter()
                    .map(|(t, s, d)| (t.as_str(), *s, *d))
                    .collect::<Vec<_>>(),
                marquee: self.marquee_rect,
                trim_edge: self.trim_edge.as_ref().map(|(tr, t)| (tr.as_str(), *t)),
                beat_times: &self.beat_times,
                ai_cursors: &ai_cursors,
                snapping: self.snapping,
                sticky: self.sticky,
                skimming: self.skimming,
                flat_strip: self.flat_strip,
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
        self.history.tick(&mut self.project);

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
            // Playhead auto-follow / page-scroll during playback (`TimelineCanvas.swift:317`).
            let ph = self.clock.time() as f32;
            if ph > self.scroll_offset + self.seconds_visible * 0.92 {
                self.scroll_offset = (ph - self.seconds_visible * 0.12).max(0.0);
            } else if ph < self.scroll_offset {
                self.scroll_offset = (ph - self.seconds_visible * 0.12).max(0.0);
            }
            ui.request_repaint();
        } else {
            self.last_tick = None;
        }

        // Poll native file dialogs and window-level file drops.
        self.handle_file_events(ui);
        self.prepare_workspace_confirmation(ui);
        // Sync persistent real-time multi-track PCM audio mixer with playback & JKL shuttle rate.
        self.audio.sync_with_rate(
            &self.project,
            self.clock.time(),
            self.clock.is_playing(),
            self.clock.rate(),
        );
        // Tight A/V sync (`EN-001`/`EN-002`): gently align wall-clock playhead to audio master clock
        // whenever drift exceeds 45ms during normal 1x forward playback.
        if self.clock.is_playing()
            && (self.clock.rate() - 1.0).abs() < 1e-4
            && let Some(audio_t) = self.audio.clock_time()
            && (audio_t - self.clock.time()).abs() > 0.045
            && (audio_t - self.clock.time()).abs() < 0.5
        {
            self.clock.seek(audio_t);
        }

        // Poll live beat grid detection for any standalone music clip on the timeline (`MG-054`).
        self.refresh_beat_grid();

        // Check background export, transcription, Magic LLM/CLI, live HTTP MCP requests, and AI cursors.
        let export_progress = self.poll_export(ui);
        self.poll_transcribe(ui);
        self.poll_magic_llm(ui);
        self.poll_mcp(ui);
        self.tick_ai_cursors(ui);
        self.magic_form.busy =
            self.magic_cli_job.is_some() || self.magic_agent_job.is_some() || self.magic_job.is_some();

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
        self.media_worker.set_waker(ui.waker());
        self.frames.set_waker(ui.waker());
        if self.media_worker.take_dirty() {
            self.media_revision = self.media_revision.wrapping_add(1);
            ui.request_repaint();
        }
        if self.frames.busy() {
            ui.request_repaint();
        }

        // A Magic plan plays one edit per beat inside a single atomic live undo step (`DL-077` /
        // `MG-030`). Pressing Escape mid-show aborts and rolls back cleanly.
        if self.magic_show.is_some() {
            if ui.key_pressed(Key::Escape) {
                self.magic_show = None;
                self.history.discard_live(&mut self.project);
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
                ui.toast(self.lang.t("已中止 Magic 剪辑并回滚", "Magic aborted and rolled back"));
            } else {
                let now = std::time::Instant::now();
                let mut due = Vec::new();
                let mut finished = false;
                if let Some(show) = self.magic_show.as_mut() {
                    due = show.tick(now);
                    finished = !show.is_running();
                }
                let mut done_lines = Vec::new();
                for (step_idx, index) in due.into_iter().enumerate() {
                    let edit = self
                        .magic_show
                        .as_ref()
                        .and_then(|show| show.edits.get(index))
                        .cloned();
                    if let Some(edit) = edit {
                        if self.settings.show_magic_at_work {
                            let (cursor_track, cursor_t) = self.magic_edit_cursor_target(&edit);
                            // Swarm multi-cursor演出 (`MagicShow.swift`): fan edits across up to 4
                            // distinct colored cursors gliding simultaneously on different tracks.
                            let swarm_slot = index % 4;
                            let base_lbl = self.magic_form.backend.label();
                            let (c_col, t_col) = if swarm_slot == 0 {
                                self.magic_form.backend.cursor_colors()
                            } else {
                                Self::multi_cursor_palette(swarm_slot)
                            };
                            let key = format!("magic-swarm-{swarm_slot}");
                            let badge = if swarm_slot == 0 {
                                base_lbl.to_owned()
                            } else {
                                format!("{base_lbl} #{}", swarm_slot + 1)
                            };
                            let row_frac = 0.34 + ((step_idx + swarm_slot) % 3) as f32 * 0.22;
                            self.aim_ai_cursor_ex(
                                &key,
                                &badge,
                                c_col,
                                t_col,
                                cursor_track,
                                cursor_t,
                                row_frac,
                                3600,
                            );
                        }
                        let step = crate::magic::apply::apply_direct(&mut self.project, &[edit]);
                        done_lines.extend(step.done);
                    }
                }
                if !done_lines.is_empty() {
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                }
                if finished {
                    self.magic_show = None;
                    self.history.commit_live(&mut self.project);
                    self.magic_form.status = self
                        .lang
                        .t("Magic 剪辑完成（按 Ctrl+Z 一键撤销）", "Magic applied (Ctrl+Z to undo)")
                        .to_owned();
                } else {
                    ui.request_repaint();
                }
            }
        }

        // Suppress background canvas click-through whenever a context menu, aspect dropdown, or modal dialog is open.
        let overlay_blocking = self.timeline_menu_open
            || self.viewer_menu_open
            || ui.is_dialog_open(EXPORT_DIALOG)
            || ui.is_dialog_open(MAGIC_DIALOG)
            || ui.is_dialog_open(SETTINGS_DIALOG)
            || ui.is_dialog_open(MARKER_DIALOG)
            || ui.is_dialog_open(PASTE_ATTRS_DIALOG)
            || ui.is_dialog_open(WORKSPACE_CONFIRM_DIALOG);

        // The timeline's pointer handling: press, drag, release, cut-tool click, skim, cross-track
        // move, and wheel zoom/pan.
        let mut trim_source_preview: Option<(Uuid, f64, String)> = None;
        if !overlay_blocking {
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
            if ui.input().cancel || !focused {
                self.gesture.cancel();
            }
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
                // Right-click on a ruler marker deletes it (`TL-040`); right-click on a clip selects it.
                if ui.input().secondary && point.0 >= geometry.lane_x {
                    if point.1 >= geometry.top - timeline::RULER && point.1 < geometry.top {
                        let click_t = geometry.t_at(point.0);
                        let tol = (8.0 / pps.max(1.0)) as f64;
                        if let Some(mid) = self
                            .project
                            .marker_list()
                            .iter()
                            .find(|m| (m.time - click_t).abs() <= tol)
                            .map(|m| m.id)
                        {
                            self.history.mutate(&mut self.project, |project| {
                                if let Some(ms) = project.markers.as_mut() {
                                    ms.retain(|m| m.id != mid);
                                }
                            });
                            self.dirty = true;
                        }
                    } else if point.1 >= geometry.top {
                        let hit = crate::ui::hit::hit_test(&self.project, &geometry, point);
                        if let Some(clip_id) = hit.clip() {
                            self.context_clicked_clip = Some(clip_id);
                            if !self.selection.contains(&clip_id) {
                                self.selection =
                                    crate::model::edit::linked_unlocked(&self.project, &[clip_id]);
                                if self.selection.is_empty() {
                                    self.selection = vec![clip_id];
                                }
                            }
                        } else {
                            self.context_clicked_clip = None;
                            self.selection.clear();
                        }
                    }
                }
                // Horizontal pan (Shift+Wheel or trackpad scroll_x), vertical scroll (over track
                // headers or Alt+Wheel), row height scaling (Alt+Shift+Wheel), and zoom (Wheel).
                if point.1 >= geometry.top - timeline::RULER {
                    let max_scroll = (duration as f32 - self.seconds_visible * 0.5).max(0.0);
                    let total_rows_h = timeline::ZONE * 2.0
                        + timeline::DIVIDER
                        + if self.project.captions.is_some() {
                            timeline::CAPTION_ROW + timeline::GAP
                        } else {
                            0.0
                        }
                        + (self.project.video_tracks.len() + self.project.audio_tracks.len()) as f32
                            * (self.row_height + timeline::GAP);
                    let lanes_view_h = (self.timeline_height_for(window_h)
                        - timeline::TOOLBAR
                        - 1.0
                        - timeline::RULER
                        - timeline::SCROLLBAR)
                        .max(60.0);
                    let max_scroll_y = (total_rows_h - lanes_view_h).max(0.0);
                    self.scroll_y = self.scroll_y.clamp(0.0, max_scroll_y);

                    let ctrl = ui.input().command;
                    // Right-side RowScaleBar: drag top/bottom 22px ends to resize track row_height
                    // (`A3`), drag middle to scrub vertical scroll_y (`TL-048`).
                    if pressed
                        && !self.gesture.is_active()
                        && self.clip_param_drag.is_none()
                        && point.0 >= win_w - timeline::ROW_SCALE
                        && point.1 >= geometry.top
                        && point.1 <= geometry.top + lanes_view_h
                    {
                        let local_y = point.1 - geometry.top;
                        if local_y <= 22.0 {
                            self.clip_param_drag = Some(ClipParamDrag::RowScale {
                                edge: -1,
                                start_y: point.1,
                                start_rh: self.row_height,
                            });
                        } else if local_y >= lanes_view_h - 22.0 {
                            self.clip_param_drag = Some(ClipParamDrag::RowScale {
                                edge: 1,
                                start_y: point.1,
                                start_rh: self.row_height,
                            });
                        } else if max_scroll_y > 1.0 {
                            let frac = (local_y / lanes_view_h).clamp(0.0, 1.0);
                            self.scroll_y = (frac * max_scroll_y).clamp(0.0, max_scroll_y);
                        }
                    } else if down
                        && !self.gesture.is_active()
                        && self.clip_param_drag.is_none()
                        && point.0 >= win_w - timeline::ROW_SCALE
                        && point.1 >= geometry.top
                        && point.1 <= geometry.top + lanes_view_h
                        && max_scroll_y > 1.0
                    {
                        let frac = ((point.1 - geometry.top) / lanes_view_h).clamp(0.0, 1.0);
                        self.scroll_y = (frac * max_scroll_y).clamp(0.0, max_scroll_y);
                    } else if scroll_x.abs() > 0.01 {
                        self.scroll_offset = (self.scroll_offset
                            - scroll_x * self.seconds_visible * 0.015)
                            .clamp(0.0, max_scroll);
                    } else if scroll.abs() > 0.01 {
                        if ctrl && shift {
                            self.row_height = (self.row_height + scroll * 4.0).clamp(30.0, 110.0);
                        } else if point.0 < geometry.lane_x || point.0 >= win_w - timeline::ROW_SCALE {
                            self.scroll_y = (self.scroll_y - scroll * 28.0).clamp(0.0, max_scroll_y);
                        } else if shift {
                            self.scroll_offset = (self.scroll_offset
                                - scroll * self.seconds_visible * 0.06)
                                .clamp(0.0, max_scroll);
                        } else {
                            let factor = if scroll > 0.0 { 0.88 } else { 1.14 };
                            self.zoom_timeline_anchored(factor);
                        }
                    }
                }
                // Active on-clip fade handle, clip gain line, track dB pill, or marker drag.
                if let Some(drag) = self.clip_param_drag {
                    if down {
                        match drag {
                            ClipParamDrag::FadeIn { clip: cid } => {
                                let t = geometry.t_at(point.0);
                                if let Some(clip) = self.project.clip_mut(cid) {
                                    let max_in = (clip.duration - clip.fade_out).max(0.0);
                                    clip.fade_in = (t - clip.start).clamp(0.0, max_in);
                                    clip.clamp_fades();
                                    self.dirty = true;
                                    self.frame_revision = self.frame_revision.wrapping_add(1);
                                }
                            }
                            ClipParamDrag::FadeOut { clip: cid } => {
                                let t = geometry.t_at(point.0);
                                if let Some(clip) = self.project.clip_mut(cid) {
                                    let max_out = (clip.duration - clip.fade_in).max(0.0);
                                    clip.fade_out = (clip.end() - t).clamp(0.0, max_out);
                                    clip.clamp_fades();
                                    self.dirty = true;
                                    self.frame_revision = self.frame_revision.wrapping_add(1);
                                }
                            }
                            ClipParamDrag::TransitionIn { clip: cid } => {
                                let t = geometry.t_at(point.0);
                                if let Some(clip) = self.project.clip_mut(cid) {
                                    let dur = (t - clip.start).clamp(0.05, (clip.duration * 0.5).min(4.0));
                                    if let Some(tr) = clip.transition_in.as_mut() {
                                        tr.duration = (dur * 20.0).round() / 20.0;
                                        self.dirty = true;
                                        self.frame_revision = self.frame_revision.wrapping_add(1);
                                    }
                                }
                            }
                            ClipParamDrag::RowScale { edge, start_y, start_rh } => {
                                let dy = (point.1 - start_y) * f32::from(edge);
                                self.row_height = (start_rh + dy * 0.5).clamp(30.0, 110.0);
                            }
                            ClipParamDrag::Gain { clip: cid, row_y, row_h } => {
                                let norm = ((point.1 - row_y) / row_h.max(1.0)).clamp(0.1, 0.92);
                                let db = timeline::gain_db_from_norm(norm).clamp(-60.0, 12.0);
                                if let Some(clip) = self.project.clip_mut(cid) {
                                    clip.gain_db = (db * 2.0).round() / 2.0;
                                    self.dirty = true;
                                }
                            }
                            ClipParamDrag::TrackGain { track: tid, start_y, start_db } => {
                                let dy = (start_y - point.1) as f64;
                                let db = (start_db + dy * 0.25).clamp(-60.0, 12.0);
                                if let Some(tr) = self.project.audio_tracks.iter_mut().find(|t| t.id == tid) {
                                    tr.gain_db = (db * 2.0).round() / 2.0;
                                    self.dirty = true;
                                }
                            }
                            ClipParamDrag::Marker { id: mid, start_x, moved } => {
                                if moved || (point.0 - start_x).abs() > 3.0 {
                                    self.clip_param_drag = Some(ClipParamDrag::Marker {
                                        id: mid,
                                        start_x,
                                        moved: true,
                                    });
                                    let t = self.project.snap_frame(geometry.t_at(point.0).max(0.0));
                                    if let Some(ms) = self.project.markers.as_mut()
                                        && let Some(m) = ms.iter_mut().find(|m| m.id == mid)
                                    {
                                        m.time = t;
                                        self.dirty = true;
                                    }
                                }
                            }
                            ClipParamDrag::RangeEdge { is_in } => {
                                let mut t = self.project.snap_frame(geometry.t_at(point.0).max(0.0));
                                if self.snapping {
                                    let pts = crate::ui::hit::snap_points(&self.project, self.clock.time(), &[]);
                                    t = crate::ui::hit::snap_time(t, &pts, pps);
                                }
                                if is_in {
                                    self.project.in_point = Some(t);
                                    if self.project.out_point.is_some_and(|o| o <= t) {
                                        self.project.out_point = None;
                                    }
                                } else {
                                    self.project.out_point = Some(t);
                                    if self.project.in_point.is_some_and(|i| i >= t) {
                                        self.project.in_point = None;
                                    }
                                }
                                self.dirty = true;
                            }
                        }
                    } else if released {
                        self.clip_param_drag = None;
                        match drag {
                            ClipParamDrag::Marker { id: mid, moved: false, .. } => {
                                self.history.discard_live(&mut self.project);
                                self.editing_marker = Some(mid);
                                ui.open_dialog(MARKER_DIALOG);
                            }
                            ClipParamDrag::RowScale { .. } => {}
                            _ => {
                                self.history.commit_live(&mut self.project);
                            }
                        }
                    }
                } else if pressed && !self.gesture.is_active() {
                    let mut hit_param = false;
                    // 1) Click/drag on ruler In/Out brackets or markers (`TimelineCanvas.swift:556-563`).
                    if point.0 >= geometry.lane_x
                        && point.1 >= geometry.top - timeline::RULER
                        && point.1 < geometry.top
                    {
                        let click_t = geometry.t_at(point.0);
                        let tol = (8.0 / pps.max(1.0)) as f64;
                        if let Some(inp) = self.project.in_point
                            && (inp - click_t).abs() <= tol
                        {
                            self.history.begin_live(&self.project);
                            self.clip_param_drag = Some(ClipParamDrag::RangeEdge { is_in: true });
                            hit_param = true;
                        } else if let Some(outp) = self.project.out_point
                            && (outp - click_t).abs() <= tol
                        {
                            self.history.begin_live(&self.project);
                            self.clip_param_drag = Some(ClipParamDrag::RangeEdge { is_in: false });
                            hit_param = true;
                        } else if let Some(mid) = self
                            .project
                            .marker_list()
                            .iter()
                            .find(|m| (m.time - click_t).abs() <= tol)
                            .map(|m| m.id)
                        {
                            self.history.begin_live(&self.project);
                            self.clip_param_drag = Some(ClipParamDrag::Marker {
                                id: mid,
                                start_x: point.0,
                                moved: false,
                            });
                            hit_param = true;
                        }
                    }
                    // 2) Vertical drag on an audio track header's `0.0 dB` gain pill (`TL-046`).
                    let meter_x = timeline::HEADER_WIDTH - 6.0 - timeline::METER_W;
                    let pill_x0 = meter_x - 3.0 - timeline::GAIN_W;
                    let pill_x1 = pill_x0 + timeline::GAIN_W;
                    if !hit_param
                        && point.0 >= pill_x0
                        && point.0 <= pill_x1
                        && point.1 >= geometry.top
                    {
                        for row in &geometry.rows {
                            if row.contains(point.1)
                                && let Some(tr) = self.project.audio_tracks.iter().find(|t| t.id == row.track)
                            {
                                let tid = tr.id;
                                let start_db = tr.gain_db;
                                let now = Instant::now();
                                let is_double = self
                                    .last_track_gain_click
                                    .is_some_and(|(prev, at)| prev == tid && now.duration_since(at).as_millis() <= 350);
                                if is_double {
                                    self.last_track_gain_click = None;
                                    self.history.mutate(&mut self.project, |project| {
                                        if let Some(t) = project.audio_tracks.iter_mut().find(|t| t.id == tid) {
                                            t.gain_db = 0.0;
                                        }
                                    });
                                    self.dirty = true;
                                } else {
                                    self.last_track_gain_click = Some((tid, now));
                                    self.history.begin_live(&self.project);
                                    self.clip_param_drag = Some(ClipParamDrag::TrackGain {
                                        track: tid,
                                        start_y: point.1,
                                        start_db,
                                    });
                                }
                                hit_param = true;
                                break;
                            }
                        }
                    }
                    // 3) Fade-in / fade-out handles & audio gain line on clips.
                    if !hit_param && point.0 >= geometry.lane_x && point.1 >= geometry.top {
                        for row in &geometry.rows {
                            if !row.contains(point.1) {
                                continue;
                            }
                            for clip in self.project.clips.iter().filter(|c| c.track_id == row.track) {
                                if self.project.is_locked(clip.track_id) {
                                    continue;
                                }
                                let x0 = geometry.x_of(clip.start);
                                let x1 = geometry.x_of(clip.end());
                                if point.0 < x0 - 6.0 || point.0 > x1 + 6.0 || (x1 - x0) < 28.0 {
                                    continue;
                                }
                                // Only hit-test a fade handle when that fade is active, so unset
                                // fade handles never hijack top-corner edge trims (`TimelineCanvas.swift:429`).
                                let handle_y = row.y + 6.5;
                                if clip.fade_in > 0.0 {
                                    let fi_x = (x0 + clip.fade_in as f32 * pps).clamp(x0 + 6.0, (x1 - 6.0).max(x0 + 6.0));
                                    if (point.1 - handle_y).abs() <= 7.0 && (point.0 - fi_x).abs() <= 7.0 {
                                        self.history.begin_live(&self.project);
                                        self.clip_param_drag = Some(ClipParamDrag::FadeIn { clip: clip.id });
                                        hit_param = true;
                                        break;
                                    }
                                }
                                if clip.fade_out > 0.0 {
                                    let fo_x = (x1 - clip.fade_out as f32 * pps).clamp(x0 + 6.0, (x1 - 6.0).max(x0 + 6.0));
                                    if (point.1 - handle_y).abs() <= 7.0 && (point.0 - fo_x).abs() <= 7.0 {
                                        self.history.begin_live(&self.project);
                                        self.clip_param_drag = Some(ClipParamDrag::FadeOut { clip: clip.id });
                                        hit_param = true;
                                        break;
                                    }
                                }
                                // Drag right edge of transition_in badge (drawn at bottom `row.y + row.height - 14..row.y + row.height`).
                                if let Some(tr) = clip.transition_in
                                    && tr.duration > 1e-4
                                {
                                    let tr_x = x0 + (tr.duration as f32 * pps).clamp(10.0, (x1 - x0) * 0.5);
                                    let badge_y = row.y + row.height - 8.0;
                                    if (point.1 - badge_y).abs() <= 10.0
                                        && (point.0 - tr_x).abs() <= 8.0
                                    {
                                        self.history.begin_live(&self.project);
                                        self.clip_param_drag = Some(ClipParamDrag::TransitionIn { clip: clip.id });
                                        hit_param = true;
                                        break;
                                    }
                                }
                                if clip.kind == ProjectClipKind::Audio
                                    && (self.selection.contains(&clip.id) || clip.gain_db.abs() > 0.05)
                                    && point.0 > x0 + 8.0
                                    && point.0 < x1 - 8.0
                                {
                                    let norm = timeline::gain_norm(clip.gain_db as f32);
                                    let gain_y = row.y + norm * row.height;
                                    if (point.1 - gain_y).abs() <= 5.5 {
                                        let cid = clip.id;
                                        let now = Instant::now();
                                        let is_double = self
                                            .last_clip_gain_click
                                            .is_some_and(|(prev, at)| prev == cid && now.duration_since(at).as_millis() <= 350);
                                        if is_double {
                                            self.last_clip_gain_click = None;
                                            self.history.mutate(&mut self.project, |project| {
                                                if let Some(c) = project.clip_mut(cid) {
                                                    c.gain_db = 0.0;
                                                }
                                            });
                                            self.dirty = true;
                                        } else {
                                            self.last_clip_gain_click = Some((cid, now));
                                            self.history.begin_live(&self.project);
                                            self.clip_param_drag = Some(ClipParamDrag::Gain {
                                                clip: cid,
                                                row_y: row.y,
                                                row_h: row.height,
                                            });
                                        }
                                        hit_param = true;
                                        break;
                                    }
                                }
                            }
                            if hit_param {
                                break;
                            }
                        }
                    }
                    // Check if user clicked a caption block in the Captions row (accounting for `scroll_y`).
                    let mut hit_caption = hit_param;
                    let cap_top = geometry.top - self.scroll_y;
                    if !hit_param
                        && self.project.captions.is_some()
                        && point.1 >= geometry.top
                        && point.1 >= cap_top
                        && point.1 < cap_top + timeline::CAPTION_ROW
                    {
                        if point.0 >= geometry.lane_x {
                            let click_t = geometry.t_at(point.0) as f32;
                            if let Some(idx) = self
                                .captions
                                .blocks
                                .iter()
                                .position(|b| click_t >= b.start && click_t <= b.end)
                            {
                                self.selected_caption = Some(idx);
                                self.selection.clear();
                                self.clock.seek(self.captions.blocks[idx].start as f64);
                                self.frame_revision = self.frame_revision.wrapping_add(1);
                                hit_caption = true;
                            } else {
                                self.selected_caption = None;
                                self.selection.clear();
                                hit_caption = true;
                            }
                        } else {
                            // Clicked the "字幕 / Captions" header on the left: open Caption Inspector.
                            self.selection.clear();
                            if self.selected_caption.is_none() {
                                let now = self.clock.time() as f32;
                                self.selected_caption = self
                                    .captions
                                    .blocks
                                    .iter()
                                    .position(|b| now >= b.start && now < b.end);
                            }
                            hit_caption = true;
                        }
                    }
                    if !hit_caption {
                        self.gesture.set_geometry(&geometry);
                        let hit = crate::ui::hit::hit_test(&self.project, &geometry, point);
                        if hit.clip().is_some() {
                            self.selected_caption = None;
                        }
                        if self.tool_cut {
                            if let Some(clip) = hit.clip() {
                                let raw_t = geometry.t_at(point.0).max(0.0);
                                let cut_t = if self.snapping {
                                    let pts = crate::ui::hit::snap_points(&self.project, self.clock.time(), &[]);
                                    crate::ui::hit::snap_time(raw_t, &pts, pps)
                                } else {
                                    self.project.snap_frame(raw_t)
                                };
                                let outcome = self.history.mutate(&mut self.project, |project| {
                                    crate::model::edit::split(project, &[clip], cut_t)
                                });
                                if !outcome.created.is_empty() {
                                    self.selection = outcome.created;
                                    self.dirty = true;
                                    self.preview_from = None;
                                }
                            } else {
                                let step = self.gesture.press_with_selection(
                                    &self.project, &hit, point, pps, &self.selection, shift,
                                );
                                self.apply_step(step, pps);
                            }
                        } else {
                            let step = self.gesture.press_with_selection(
                                &self.project, &hit, point, pps, &self.selection, shift,
                            );
                            self.apply_step(step, pps);
                        }
                    }
                } else if self.gesture.is_active() && (down || released) {
                    // Auto-scroll timeline horizontally when dragging near left/right lane edges.
                    let lane_right = win_w - timeline::ROW_SCALE;
                    if down && self.gesture.move_preview().is_some() {
                        if point.0 > lane_right - 32.0 {
                            self.scroll_offset += self.seconds_visible * 0.015;
                        } else if point.0 < geometry.lane_x + 32.0 && self.scroll_offset > 0.0 {
                            self.scroll_offset =
                                (self.scroll_offset - self.seconds_visible * 0.015).max(0.0);
                        }
                    }
                    self.gesture.set_scroll_offset(f64::from(self.scroll_offset));
                    let step = self.gesture.drag(point, pps);
                    if let Some(seek_t) = step.seek {
                        self.audio.scrub_burst(&self.project, seek_t);
                    }
                    self.apply_step(step, pps);
                }
            }
            // Live Source Preview overlay while trimming a clip edge (`SourcePreview.swift:43-59`).
            if let Some(proposed) = self.gesture.trim_preview()
                && let Some(trim) = self.plan_timeline_trim(proposed, pps)
                && let Some(clip) = self.project.clip(proposed.0)
                && let Some(aid) = clip.asset_id
            {
                let is_head = trim.head.abs() > trim.tail.abs();
                let edge_t = if is_head {
                    (clip.start + trim.head).max(0.0)
                } else {
                    (clip.end() + trim.tail - 0.02).max(clip.start)
                };
                let src_t = self.source_time_at(clip, edge_t);
                let tag = if is_head { "In" } else { "Out" };
                let lbl = format!("{tag} · {}", timecode(src_t, self.project.fps));
                trim_source_preview = Some((aid, src_t, lbl));
            }
            // Compute live drag ghost rectangles (per-track symmetric V+A offsets), snap guide line,
            // target track highlight, and sticky-trim blockers.
            self.drag_ghosts.clear();
            self.trim_blockers.clear();
            self.snap_guide = None;
            self.drop_track = None;
            if let Some((origin, raw_delta)) = self.gesture.move_preview() {
                let (delta, guide) = self.timeline_move_offset(origin, raw_delta, pps);
                self.snap_guide = guide;
                let hovered_tid = pointer.and_then(|(_, py)| geometry.track_at_y(py));
                self.drop_track = hovered_tid.map(|tid| self.track_name(tid));
                let anchor_clip = origin.first().and_then(|&(id, _, _)| self.project.clip(id));
                let track_offset: isize = if let (Some(anchor), Some(dest_tid)) = (anchor_clip, hovered_tid) {
                    let tracks = if anchor.kind == ProjectClipKind::Audio {
                        &self.project.audio_tracks
                    } else {
                        &self.project.video_tracks
                    };
                    tracks
                        .iter()
                        .position(|t| t.id == dest_tid)
                        .zip(tracks.iter().position(|t| t.id == anchor.track_id))
                        .map_or(0, |(d, s)| d as isize - s as isize)
                } else {
                    0
                };
                for &(id, start, dur) in origin {
                    let tname = if let Some(c) = self.project.clip(id) {
                        let list = if c.kind == ProjectClipKind::Audio {
                            &self.project.audio_tracks
                        } else {
                            &self.project.video_tracks
                        };
                        let dest_id = list
                            .iter()
                            .position(|t| t.id == c.track_id)
                            .and_then(|i| i.checked_add_signed(track_offset))
                            .and_then(|i| list.get(i))
                            .filter(|t| !t.locked)
                            .map(|t| t.id)
                            .unwrap_or(c.track_id);
                        self.track_name(dest_id)
                    } else {
                        String::new()
                    };
                    self.drag_ghosts
                        .push((tname, (start + delta).max(0.0) as f32, dur as f32));
                }
            }
            // Live drop target preview while dragging an asset, Title, or Solid onto the timeline.
            // The actual drop is consumed once by `timeline::draw`'s `ui.drop_target::<DragMedia>`.
            if let Some(&payload) = ui.drag_payload::<crate::ui::library::DragMedia>() {
                if let Some(point) = pointer {
                    let over_timeline = point.1 >= geometry.top - timeline::RULER - timeline::TOOLBAR;
                    if over_timeline {
                        let drop_t = self.project.snap_frame(geometry.t_at(point.0).max(0.0));
                        match payload {
                            crate::ui::library::DragMedia::Asset(idx) => {
                                if let Some(asset) = self.project.assets.get(idx) {
                                    let dur = asset.duration.max(1.0);
                                    let (main_tid, audio_tid) =
                                        self.resolve_drop_tracks(asset, point.1, drop_t, &geometry);
                                    if let Some(tid) = main_tid {
                                        let tname = self.track_name(tid);
                                        self.drop_track = Some(tname.clone());
                                        self.drag_ghosts.push((tname, drop_t as f32, dur as f32));
                                    }
                                    if let Some(aid) = audio_tid {
                                        let aname = self.track_name(aid);
                                        self.drag_ghosts.push((aname, drop_t as f32, dur as f32));
                                    }
                                }
                            }
                            crate::ui::library::DragMedia::Text | crate::ui::library::DragMedia::Solid => {
                                let tid = geometry
                                    .track_at_y(point.1)
                                    .filter(|id| self.project.video_tracks.iter().any(|t| t.id == *id && !t.locked))
                                    .or_else(|| self.project.video_tracks.iter().find(|t| !t.locked).map(|t| t.id));
                                if let Some(tid) = tid {
                                    let tname = self.track_name(tid);
                                    self.drop_track = Some(tname.clone());
                                    self.drag_ghosts.push((tname, drop_t as f32, 5.0));
                                }
                            }
                        }
                        ui.request_repaint();
                    }
                }
            } else {
                self.library_drag_asset = None;
            }
            if let Some(proposed) = self.gesture.trim_preview()
                && let Some(trim) = self.plan_timeline_trim(proposed, pps)
            {
                self.trim_blockers = trim.blockers.clone();
                for id in trim.ids {
                    if let Some(clip) = self.project.clip(id) {
                        self.drag_ghosts.push((self.track_name(clip.track_id),
                            (clip.start + trim.head) as f32,
                            (clip.duration + trim.tail - trim.head) as f32));
                    }
                }
                for (id, start) in trim.carried {
                    if let Some(clip) = self.project.clip(id) {
                        self.drag_ghosts.push((self.track_name(clip.track_id), start as f32, clip.duration as f32));
                    }
                }
            }
            // Compute live marquee rect, cut-blade preview line & hovered/active 3.5px trim-edge highlight.
            self.marquee_rect = pointer.and_then(|pt| self.gesture.marquee_rect(pt));
            self.cut_blade = if self.tool_cut {
                pointer.and_then(|pt| {
                    if pt.0 < geometry.lane_x || pt.1 < geometry.top || pt.1 > window_h - timeline::SCROLLBAR {
                        return None;
                    }
                    let raw_t = geometry.t_at(pt.0).max(0.0);
                    let t = if self.snapping {
                        let pts = crate::ui::hit::snap_points(&self.project, self.clock.time(), &[]);
                        crate::ui::hit::snap_time(raw_t, &pts, pps)
                    } else {
                        self.project.snap_frame(raw_t)
                    };
                    Some(t as f32)
                })
            } else {
                None
            };
            self.trim_edge = pointer.and_then(|pt| {
                if pt.0 < geometry.lane_x || pt.1 < geometry.top {
                    return None;
                }
                match crate::ui::hit::hit_test(&self.project, &geometry, pt) {
                    crate::ui::hit::Hit::ClipHead { clip } => self
                        .project
                        .clip(clip)
                        .map(|c| (self.track_name(c.track_id), c.start as f32)),
                    crate::ui::hit::Hit::ClipTail { clip } => self
                        .project
                        .clip(clip)
                        .map(|c| (self.track_name(c.track_id), c.end() as f32)),
                    _ => None,
                }
            });
            if released && self.gesture.is_active() {
                let mut target_track = pointer.and_then(|(_, py)| geometry.track_at_y(py));
                // Drag-to-New-Track: dropping a clip into the top `+ Video` zone or bottom `+ Audio` zone
                // automatically creates a new track and moves the clip onto it (`TimelineCanvas.swift`).
                if target_track.is_none()
                    && self.gesture.move_preview().is_some()
                    && let Some((_, py)) = pointer
                {
                    let anchor_audio = self
                        .gesture
                        .ids()
                        .first()
                        .and_then(|id| self.project.clip(*id))
                        .is_some_and(|c| c.kind == ProjectClipKind::Audio);
                    let cap_offset = if self.project.captions.is_some() {
                        timeline::CAPTION_ROW + timeline::GAP
                    } else {
                        0.0
                    };
                    let top_video_zone_y = geometry.top - self.scroll_y + cap_offset;
                    let audio_zone_y = geometry
                        .rows
                        .last()
                        .map(|r| r.y + r.height + timeline::GAP)
                        .unwrap_or(geometry.top + timeline::ZONE);
                    if !anchor_audio && py >= top_video_zone_y - 4.0 && py <= top_video_zone_y + timeline::ZONE + 4.0 {
                        let new_id = self.history.mutate(&mut self.project, |project| {
                            let tr = crate::model::Track::new(crate::model::TrackKind::Video);
                            let id = tr.id;
                            project.video_tracks.push(tr);
                            id
                        });
                        target_track = Some(new_id);
                    } else if anchor_audio && py >= audio_zone_y - 4.0 && py <= audio_zone_y + timeline::ZONE + 12.0 {
                        let new_id = self.history.mutate(&mut self.project, |project| {
                            let tr = crate::model::Track::new(crate::model::TrackKind::Audio);
                            let id = tr.id;
                            project.audio_tracks.push(tr);
                            id
                        });
                        target_track = Some(new_id);
                    }
                }
                self.finish_timeline_gesture_ex(pps, target_track, ui.input().command);
                self.trim_blockers.clear();
            }
        }

        // Real audio peak meters driven by decoded waveform peaks + clip/track gain + fade curves
        // with smooth attack/release ballistics (`EN-036` / `UI-041`).
        let live_meters = self.sample_audio_meters(time);

        let use_simple_time = self.settings.simple_time;
        let proj_fps = self.project.fps;
        let fmt_time = move |secs: f64| -> String {
            if use_simple_time {
                crate::engine::clock::simple_time(secs)
            } else {
                timecode(secs, proj_fps)
            }
        };
        let aspect_label = Self::aspect_ratio_label(self.project.width, self.project.height);
        let zoom_label: String = if (self.viewer_zoom - 1.0).abs() > 0.02 {
            format!("{}%", (self.viewer_zoom * 100.0).round() as i32)
        } else if self.fit_fill {
            self.lang.t("填充", "Fill").to_owned()
        } else {
            self.lang.t("适应", "Fit").to_owned()
        };
        if self.viewer_only {
            let tc_s = fmt_time(time);
            let dur_s = fmt_time(duration);
            let preview = Preview {
                palette: p,
                lang: self.lang,
                timecode: &tc_s,
                duration: &dur_s,
                playing: self.clock.is_playing(),
                rate: self.clock.rate(),
                looped: self.clock.looped,
                fit: &zoom_label,
                aspect: &aspect_label,
                dims: (self.project.width, self.project.height),
                meters: live_meters,
                picture: true,
                title: "",
            };
            let mut transport_action = None;
            let mut v_menu_open = false;
            ui.column().w_fill().h_fill().gap(0).bg(Color::hex(0x000000)).children(|ui| {
                ui.custom_area(crate::ui::screen::TAG, Sizing::FILL, Sizing::FILL)
                    .opaque()
                    .revision(self.frame_revision.wrapping_add((time * 100.0) as u64));
                let (act, open) = preview::transport(
                    ui,
                    preview,
                    self.project.fps,
                    &mut self.tc_editing,
                    &mut self.tc_draft,
                );
                transport_action = act;
                v_menu_open = open;
            });
            self.viewer_menu_open = v_menu_open;
            if let Some(action) = transport_action {
                self.handle_transport_action(ui, action);
            }
            self.handle_shortcuts(ui);
            self.draw_workspace_confirmation(ui);
            self.tick_recovery(ui);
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
                    TitleBarAction::Save => self.save_from_ui(ui),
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
                    TitleBarAction::CloseTab(idx) => {
                        self.request_workspace_action(ui, WorkspaceAction::CloseTab(idx));
                    }
                    TitleBarAction::CloseOtherTabs(keep) => {
                        self.switch_tab(keep);
                        self.tabs.clear();
                        self.active_tab = 0;
                    }
                    TitleBarAction::NewTab => self.new_tab(),
                    TitleBarAction::ToggleLang => {
                        self.lang = self.lang.toggle();
                        self.settings.set_lang(self.lang);
                        self.settings.save();
                    }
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
                    TitleBarAction::Close => {
                        self.request_workspace_action(ui, WorkspaceAction::CloseWindow);
                    }
                }
            }

            ui.row().w_fill().h_fill().gap(0).children(|ui| {
                // The media panel: filename + visual SceneTags + `"quote"` speech search +
                // linked folders (`A1`) + real thumbnails + Grid/List + Ctrl/Shift multi-select.
                let (lib_action, lib_hover) = {
                    if self.search.contains('"') {
                        for asset in &self.project.assets {
                            let path = PathBuf::from(asset.url());
                            let key = (asset.id, path.clone());
                            if !self.captions.transcripts.contains_key(&key) {
                                if let Some(tr) = crate::engine::transcribe::load_cached(&path) {
                                    self.captions.transcripts.insert(key, tr);
                                }
                            }
                        }
                    }
                    // Lazily kick off background visual SceneTags analysis for online visual assets (`B10`).
                    for asset in &self.project.assets {
                        if matches!(asset.kind, MediaKind::Video | MediaKind::Image)
                            && !self.scene_tags_pending.contains(&asset.id)
                            && Path::new(asset.url()).exists()
                        {
                            self.scene_tags_pending.insert(asset.id);
                            let sink = self.scene_tags.clone();
                            let id = asset.id;
                            let path = PathBuf::from(asset.url());
                            let dur = asset.duration;
                            let w = asset.width;
                            let h = asset.height;
                            let is_img = asset.kind == MediaKind::Image;
                            std::thread::spawn(move || {
                                let tags = crate::engine::scene_tags::analyze(&path, dur, w, h, is_img);
                                if !tags.is_empty()
                                    && let Ok(mut guard) = sink.lock()
                                {
                                    guard.insert(id, tags.join(" "));
                                }
                            });
                        }
                    }
                    let tags_snapshot: HashMap<Uuid, String> = self
                        .scene_tags
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let folder_defs: Vec<(String, String, usize, bool)> = self
                        .project
                        .folders
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .map(|f| {
                            let norm = f.path.replace('\\', "/").to_ascii_lowercase();
                            let cnt = self
                                .project
                                .assets
                                .iter()
                                .filter(|a| a.path.replace('\\', "/").to_ascii_lowercase().starts_with(&norm))
                                .count();
                            (
                                f.path.clone(),
                                f.name().to_owned(),
                                cnt,
                                self.collapsed_folders.contains(&f.path),
                            )
                        })
                        .collect();
                    let folder_headers: Vec<library::FolderHeader<'_>> = folder_defs
                        .iter()
                        .map(|(path, name, count, collapsed)| library::FolderHeader {
                            path,
                            name,
                            count: *count,
                            collapsed: *collapsed,
                        })
                        .collect();
                    let details: Vec<String> = self
                        .project
                        .assets
                        .iter()
                        .map(EditroomApp::media_detail)
                        .collect();
                    let transcripts: Vec<String> = self
                        .project
                        .assets
                        .iter()
                        .map(|asset| {
                            let key = (asset.id, PathBuf::from(asset.url()));
                            self.captions
                                .transcripts
                                .get(&key)
                                .map(|tr| {
                                    tr.words
                                        .iter()
                                        .map(|w| w.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                })
                                .unwrap_or_default()
                        })
                        .collect();
                    let tag_strings: Vec<String> = self
                        .project
                        .assets
                        .iter()
                        .map(|a| tags_snapshot.get(&a.id).cloned().unwrap_or_default())
                        .collect();
                    let item_folders: Vec<Option<String>> = self
                        .project
                        .assets
                        .iter()
                        .map(|a| {
                            let ap = a.path.replace('\\', "/").to_ascii_lowercase();
                            folder_defs
                                .iter()
                                .find(|(fp, _, _, _)| ap.starts_with(&fp.replace('\\', "/").to_ascii_lowercase()))
                                .map(|(fp, _, _, _)| fp.clone())
                        })
                        .collect();
                    let items: Vec<MediaItem<'_>> = self
                        .project
                        .assets
                        .iter()
                        .enumerate()
                        .map(|(i, asset)| {
                            let exists = std::path::Path::new(asset.url()).exists();
                            let thumb = if matches!(asset.kind, MediaKind::Video | MediaKind::Image) && exists {
                                self.media_worker.thumb(asset, 144, 80)
                            } else {
                                None
                            };
                            MediaItem {
                                name: &asset.name,
                                detail: &details[i],
                                selected: self.media_selection == Some(asset.id)
                                    || self.media_multi.contains(&asset.id),
                                look: EditroomApp::thumb_look(asset),
                                thumb,
                                transcript: &transcripts[i],
                                tags: &tag_strings[i],
                                folder: item_folders[i].as_deref(),
                                offline: self.path.is_some() && !exists,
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
                            folders: &folder_headers,
                            drop_hover: ui.files_hovering(),
                        },
                    )
                };
                if let Some(action) = lib_action {
                    self.handle_library_action(ui, action);
                }
                // Drive Viewer Source Preview from Media Library hover-scrub or active edge trim.
                let next_source_preview = if self.clock.is_playing() {
                    None
                } else if trim_source_preview.is_some() {
                    trim_source_preview
                } else if let Some((idx, frac)) = lib_hover
                    && let Some(asset) = self.project.assets.get(idx)
                    && matches!(asset.kind, MediaKind::Video | MediaKind::Image)
                    && Path::new(asset.url()).exists()
                {
                    let st = if asset.kind == MediaKind::Image {
                        0.0
                    } else {
                        (asset.duration * frac as f64).clamp(0.0, (asset.duration - 0.04).max(0.0))
                    };
                    let lbl = format!("{} · {}", asset.name, timecode(st, self.project.fps));
                    Some((asset.id, st, lbl))
                } else {
                    None
                };
                if self.source_preview != next_source_preview {
                    self.source_preview = next_source_preview;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                }
                // The splitter between the media panel and the viewer.
                if let Some(x) = crate::ui::splitter::vertical(ui, p, &mut self.library_drag) {
                    self.library_width =
                        (x - crate::ui::splitter::HIT * 0.5).clamp(LIBRARY_MIN, LIBRARY_MAX);
                    self.settings.library_width = Some(self.library_width);
                }
                // The viewer: the picture is a `custom_area` painted from a decoded frame, the
                // transport under it a canvas.
                let transport_action = {
                    let tc_s = fmt_time(time);
                    let dur_s = fmt_time(duration);
                    let preview = Preview {
                        palette: p,
                        lang: self.lang,
                        timecode: &tc_s,
                        duration: &dur_s,
                        playing: self.clock.is_playing(),
                        rate: self.clock.rate(),
                        looped: self.clock.looped,
                        fit: &zoom_label,
                        aspect: &aspect_label,
                        dims: (self.project.width, self.project.height),
                        meters: live_meters,
                        picture: true,
                        title: "",
                    };
                    let screen_rev = {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        self.frame_revision.hash(&mut h);
                        self.fit_fill.hash(&mut h);
                        self.project.width.hash(&mut h);
                        self.project.height.hash(&mut h);
                        if let Some(sc) = self.solid_clip_at(time) {
                            sc.id.hash(&mut h);
                            sc.color.r.to_bits().hash(&mut h);
                            sc.color.g.to_bits().hash(&mut h);
                            sc.color.b.to_bits().hash(&mut h);
                            sc.color.a.to_bits().hash(&mut h);
                            if let Some(t) = sc.transform {
                                t.scale.to_bits().hash(&mut h);
                                t.x.to_bits().hash(&mut h);
                                t.y.to_bits().hash(&mut h);
                            }
                        }
                        for tc in self.title_clips_at(time) {
                            tc.id.hash(&mut h);
                            self.selection.contains(&tc.id).hash(&mut h);
                            tc.text.string.hash(&mut h);
                            tc.text.size.to_bits().hash(&mut h);
                            tc.text.bold.hash(&mut h);
                            tc.text.x.to_bits().hash(&mut h);
                            tc.text.y.to_bits().hash(&mut h);
                            tc.text.outline.as_ref().is_some_and(|o| o.on).hash(&mut h);
                            if let Some(sh) = &tc.text.shadow {
                                sh.on.hash(&mut h);
                                sh.opacity.to_bits().hash(&mut h);
                                sh.distance.to_bits().hash(&mut h);
                            }
                            tc.text.color.r.to_bits().hash(&mut h);
                            tc.text.color.g.to_bits().hash(&mut h);
                            tc.text.color.b.to_bits().hash(&mut h);
                            if let Some(t) = tc.transform {
                                let (sc, tx, ty) = t.at((time - tc.start).max(0.0));
                                sc.to_bits().hash(&mut h);
                                tx.to_bits().hash(&mut h);
                                ty.to_bits().hash(&mut h);
                            }
                        }
                        if let Some(track) = &self.project.captions {
                            track.hidden.hash(&mut h);
                            track.style.size.to_bits().hash(&mut h);
                            track.style.y.to_bits().hash(&mut h);
                            track.style.highlight.hash(&mut h);
                            track.style.outline.hash(&mut h);
                            let now = time as f32;
                            if let Some(b) = self
                                .captions
                                .blocks
                                .iter()
                                .find(|b| now >= b.start && now < b.end)
                            {
                                self.caption_text_for(b).hash(&mut h);
                                let lit = if track.style.highlight {
                                    b.words.iter().position(|w| now >= w.0 && now < w.1)
                                } else {
                                    None
                                };
                                lit.hash(&mut h);
                            }
                        }
                        if let Some((aid, st, _)) = &self.source_preview {
                            aid.hash(&mut h);
                            ((st * 24.0).round() as i64).hash(&mut h);
                        }
                        if let Some(c) = self.active_clip()
                            && let Some(m) = c.mask
                        {
                            m.on.hash(&mut h);
                            (m.x as f32).to_bits().hash(&mut h);
                            (m.y as f32).to_bits().hash(&mut h);
                            (m.width as f32).to_bits().hash(&mut h);
                            (m.height as f32).to_bits().hash(&mut h);
                        }
                        if let Some(c) = self.picture_clip_at(time) {
                            c.id.hash(&mut h);
                            if let Some(t) = c.transform {
                                let (sc, tx, ty) = t.at((time - c.start).max(0.0));
                                sc.to_bits().hash(&mut h);
                                tx.to_bits().hash(&mut h);
                                ty.to_bits().hash(&mut h);
                            }
                        }
                        h.finish()
                    };
                    let mut action = None;
                    let mut v_menu_open = false;
                    let mut viewer_resp = None;
                    ui.column().w_fill().h_fill().gap(0).children(|ui| {
                        let resp = ui
                            .custom_area(crate::ui::screen::TAG, Sizing::FILL, Sizing::FILL)
                            .opaque()
                            .revision(screen_rev)
                            .response();
                        viewer_resp = Some(resp.rect());
                        let (act, open) = preview::transport(
                            ui,
                            preview,
                            self.project.fps,
                            &mut self.tc_editing,
                            &mut self.tc_draft,
                        );
                        action = act;
                        v_menu_open = open;
                    });
                    self.viewer_menu_open = v_menu_open;
                    // Direct click & drag inside the Viewer:
                    // 1) Click/drag any visible Title/Text clip directly on top of the video to select & position it;
                    // 2) Click a visible speech Caption band to edit it;
                    // 3) Click/drag the video or solid frame to reposition/reframe it inside the sequence aspect ratio.
                    if !overlay_blocking
                        && let (Some(vrect), Some((px, py))) = (viewer_resp, ui.pointer())
                    {
                        let in_viewer = px >= vrect.x
                            && px <= vrect.x + vrect.w
                            && py >= vrect.y
                            && py <= vrect.y + vrect.h;
                        let aspect = (self.project.width.max(1) as f32) / (self.project.height.max(1) as f32);
                        let pic = crate::ui::screen::picture_rect(vrect, aspect);
                        if ui.input().pressed && in_viewer {
                            // 0) Hit-test interactive on-viewer Mask handles first when selected clip has `mask.on`.
                            let hit_mask: Option<ViewerDrag> = (!self.clock.is_playing()
                                && self.source_preview.is_none())
                                .then(|| {
                                    let c = self
                                        .active_clip()
                                        .filter(|c| time >= c.start && time < c.end())?;
                                    let m = c.mask.filter(|m| m.on)?;
                                    let mw = (m.width.clamp(0.05, 1.0) as f32) * pic.w;
                                    let mh = (m.height.clamp(0.05, 1.0) as f32) * pic.h;
                                    let mcx = pic.x + (m.x.clamp(0.0, 1.0) as f32) * pic.w;
                                    let mcy = pic.y + (m.y.clamp(0.0, 1.0) as f32) * pic.h;
                                    let mx = mcx - mw * 0.5;
                                    let my = mcy - mh * 0.5;
                                    for (edge, (hx, hy)) in [
                                        (0u8, (mcx, my)),
                                        (1u8, (mcx, my + mh)),
                                        (2u8, (mx, mcy)),
                                        (3u8, (mx + mw, mcy)),
                                    ] {
                                        if (px - hx).abs() <= 10.0 && (py - hy).abs() <= 10.0 {
                                            return Some(ViewerDrag::MaskEdge {
                                                clip: c.id,
                                                edge,
                                                start_x: px,
                                                start_y: py,
                                                orig_x: m.x,
                                                orig_y: m.y,
                                                orig_w: m.width,
                                                orig_h: m.height,
                                            });
                                        }
                                    }
                                    if (px - mcx).hypot(py - mcy) <= 12.0 {
                                        return Some(ViewerDrag::MaskMove {
                                            clip: c.id,
                                            start_x: px,
                                            start_y: py,
                                            orig_x: m.x,
                                            orig_y: m.y,
                                        });
                                    }
                                    None
                                })
                                .flatten();
                            if let Some(mask_drag) = hit_mask {
                                self.history.begin_live(&self.project);
                                self.viewer_drag = Some(mask_drag);
                                self.frame_revision = self.frame_revision.wrapping_add(1);
                                ui.request_repaint();
                            } else {
                            // 1) Hit-test active Title/Text overlays top-to-bottom (including 4 corner scale handles).
                            let hit_title: Option<(Uuid, ViewerDrag)> = self
                                .title_clips_at(time)
                                .into_iter()
                                .rev()
                                .find_map(|c| {
                                    let (ts, tx, ty) = c
                                        .transform
                                        .map(|t| t.at((time - c.start).max(0.0)))
                                        .unwrap_or((1.0, 0.0, 0.0));
                                    let ts = if ts > 0.05 { ts as f32 } else { 1.0 };
                                    let size = ((c.text.size as f32) / 1080.0 * pic.h * ts)
                                        .clamp(10.0, pic.h * 0.8);
                                    // Estimate display width accounting for CJK full-width characters.
                                    let units: f32 = c
                                        .text
                                        .string
                                        .chars()
                                        .map(|ch| if ch.is_ascii() { 0.58 } else { 1.02 })
                                        .sum();
                                    let est_w = (units * size).max(64.0);
                                    let cx = pic.x + pic.w * (c.text.x as f32).clamp(0.0, 1.0) + (tx as f32) * pic.w;
                                    let cy = pic.y + pic.h * (c.text.y as f32).clamp(0.0, 1.0) + (ty as f32) * pic.h;
                                    let pad_x = 12.0;
                                    let pad_y = 8.0;
                                    let bx = cx - est_w * 0.5 - pad_x;
                                    let by = cy - size * 0.5 - pad_y;
                                    let bw = est_w + pad_x * 2.0;
                                    let bh = size + pad_y * 2.0;
                                    // Check 4 corner scale handles first when this title is already selected.
                                    if self.selection.contains(&c.id) {
                                        for (hx, hy) in [
                                            (bx, by),
                                            (bx + bw, by),
                                            (bx, by + bh),
                                            (bx + bw, by + bh),
                                        ] {
                                            if (px - hx).abs() <= 9.0 && (py - hy).abs() <= 9.0 {
                                                let dist = (px - cx).hypot(py - cy).max(12.0);
                                                return Some((
                                                    c.id,
                                                    ViewerDrag::ScaleTitle {
                                                        clip: c.id,
                                                        center_x: cx,
                                                        center_y: cy,
                                                        start_dist: dist,
                                                        orig_size: c.text.size,
                                                    },
                                                ));
                                            }
                                        }
                                    }
                                    let half_w = est_w * 0.5 + 18.0;
                                    let half_h = size * 0.5 + 16.0;
                                    if (px - cx).abs() <= half_w && (py - cy).abs() <= half_h {
                                        let st = c.transform.unwrap_or_default();
                                        Some((
                                            c.id,
                                            ViewerDrag::Move {
                                                start_x: px,
                                                start_y: py,
                                                orig_x: st.x,
                                                orig_y: st.y,
                                            },
                                        ))
                                    } else {
                                        None
                                    }
                                });
                            if let Some((tid, drag_mode)) = hit_title {
                                self.selection = vec![tid];
                                self.selected_caption = None;
                                self.history.begin_live(&self.project);
                                self.viewer_drag = Some(drag_mode);
                                self.frame_revision = self.frame_revision.wrapping_add(1);
                                ui.request_repaint();
                            } else {
                                // 2) Clicking directly on the visible speech caption band selects it for editing.
                                let mut clicked_caption = false;
                                if let Some(track) = &self.project.captions {
                                    if !track.hidden {
                                        let now = time as f32;
                                        if let Some(idx) = self
                                            .captions
                                            .blocks
                                            .iter()
                                            .position(|b| now >= b.start && now < b.end)
                                        {
                                            let cap_y = pic.y + pic.h * track.style.y as f32;
                                            if (py - cap_y).abs() <= 44.0 {
                                                self.selected_caption = Some(idx);
                                                self.selection.clear();
                                                clicked_caption = true;
                                            }
                                        }
                                    }
                                }
                                // 3) Otherwise drag the currently selected non-audio clip (or select top picture clip).
                                if !clicked_caption {
                                    let target_clip = self
                                        .active_clip()
                                        .filter(|c| c.kind != ProjectClipKind::Audio)
                                        .or_else(|| self.picture_clip_at(time))
                                        .or_else(|| self.solid_clip_at(time))
                                        .map(|c| (c.id, c.transform.unwrap_or_default()));
                                    if let Some((cid, t)) = target_clip {
                                        if !self.selection.contains(&cid) {
                                            self.selection = vec![cid];
                                            self.selected_caption = None;
                                        }
                                        self.history.begin_live(&self.project);
                                        self.viewer_drag = Some(ViewerDrag::Move {
                                            start_x: px,
                                            start_y: py,
                                            orig_x: t.x,
                                            orig_y: t.y,
                                        });
                                    }
                                }
                            }
                            }
                        } else if ui.input().down {
                            if let Some(drag) = self.viewer_drag {
                                match drag {
                                    ViewerDrag::Move {
                                        start_x: sx,
                                        start_y: sy,
                                        orig_x: ox,
                                        orig_y: oy,
                                    } => {
                                        if let Some(cid) = self.selection.first().copied() {
                                            let dx = (px - sx) as f64 / pic.w.max(1.0) as f64;
                                            let dy = (py - sy) as f64 / pic.h.max(1.0) as f64;
                                            if let Some(clip) = self.project.clip_mut(cid) {
                                                let mut t = clip.transform.unwrap_or_default();
                                                let mut nx = (ox + dx).clamp(-1.0, 1.0);
                                                let mut ny = (oy + dy).clamp(-1.0, 1.0);
                                                // Snap gently to horizontal/vertical center within ~5px.
                                                let snap_x = 5.0 / pic.w.max(1.0) as f64;
                                                let snap_y = 5.0 / pic.h.max(1.0) as f64;
                                                if nx.abs() < snap_x {
                                                    nx = 0.0;
                                                }
                                                if ny.abs() < snap_y {
                                                    ny = 0.0;
                                                }
                                                t.x = nx;
                                                t.y = ny;
                                                clip.transform = Some(t);
                                                self.dirty = true;
                                                self.frame_revision = self.frame_revision.wrapping_add(1);
                                            }
                                        }
                                    }
                                    ViewerDrag::ScaleTitle {
                                        clip: cid,
                                        center_x,
                                        center_y,
                                        start_dist,
                                        orig_size,
                                    } => {
                                        let cur_dist = (px - center_x).hypot(py - center_y).max(8.0);
                                        let ratio = (cur_dist / start_dist.max(1.0)) as f64;
                                        if let Some(clip) = self.project.clip_mut(cid) {
                                            clip.text.size = (orig_size * ratio).round().clamp(12.0, 600.0);
                                            self.dirty = true;
                                            self.frame_revision = self.frame_revision.wrapping_add(1);
                                        }
                                    }
                                    ViewerDrag::MaskMove {
                                        clip: cid,
                                        start_x: sx,
                                        start_y: sy,
                                        orig_x,
                                        orig_y,
                                    } => {
                                        let dx = (px - sx) as f64 / pic.w.max(1.0) as f64;
                                        let dy = (py - sy) as f64 / pic.h.max(1.0) as f64;
                                        if let Some(clip) = self.project.clip_mut(cid)
                                            && let Some(m) = clip.mask.as_mut()
                                        {
                                            m.x = (orig_x + dx).clamp(0.0, 1.0);
                                            m.y = (orig_y + dy).clamp(0.0, 1.0);
                                            self.dirty = true;
                                            self.preview_from = None;
                                            self.frame_revision = self.frame_revision.wrapping_add(1);
                                        }
                                    }
                                    ViewerDrag::MaskEdge {
                                        clip: cid,
                                        edge,
                                        start_x: sx,
                                        start_y: sy,
                                        orig_x,
                                        orig_y,
                                        orig_w,
                                        orig_h,
                                    } => {
                                        let dx = (px - sx) as f64 / pic.w.max(1.0) as f64;
                                        let dy = (py - sy) as f64 / pic.h.max(1.0) as f64;
                                        if let Some(clip) = self.project.clip_mut(cid)
                                            && let Some(m) = clip.mask.as_mut()
                                        {
                                            match edge {
                                                0 => {
                                                    let new_h = (orig_h - dy).clamp(0.05, 1.0);
                                                    m.y = (orig_y + (orig_h - new_h) * 0.5).clamp(0.0, 1.0);
                                                    m.height = new_h;
                                                }
                                                1 => {
                                                    let new_h = (orig_h + dy).clamp(0.05, 1.0);
                                                    m.y = (orig_y + (new_h - orig_h) * 0.5).clamp(0.0, 1.0);
                                                    m.height = new_h;
                                                }
                                                2 => {
                                                    let new_w = (orig_w - dx).clamp(0.05, 1.0);
                                                    m.x = (orig_x + (orig_w - new_w) * 0.5).clamp(0.0, 1.0);
                                                    m.width = new_w;
                                                }
                                                _ => {
                                                    let new_w = (orig_w + dx).clamp(0.05, 1.0);
                                                    m.x = (orig_x + (new_w - orig_w) * 0.5).clamp(0.0, 1.0);
                                                    m.width = new_w;
                                                }
                                            }
                                            self.dirty = true;
                                            self.preview_from = None;
                                            self.frame_revision = self.frame_revision.wrapping_add(1);
                                        }
                                    }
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
                    let primary_clip = self.active_clip().or_else(|| {
                        self.selection
                            .iter()
                            .filter_map(|id| self.project.clip(*id))
                            .find(|c| c.kind != ProjectClipKind::Audio)
                            .or_else(|| self.selection.first().and_then(|id| self.project.clip(*id)))
                    }).cloned();
                    let clip_name = primary_clip
                        .as_ref()
                        .map(|clip| self.clip_name(clip))
                        .unwrap_or_default();
                    let track_name = primary_clip
                        .as_ref()
                        .map(|clip| self.track_name(clip.track_id))
                        .unwrap_or_default();
                    let clip_tc = primary_clip
                        .as_ref()
                        .map(|clip| timecode(clip.start, self.project.fps))
                        .unwrap_or_default();
                    let caption_index = self.selection.is_empty().then_some(self.selected_caption).flatten();
                    let row = caption_index.and_then(|index| self.captions.blocks.get(index));
                    if !matches!((&self.caption_draft, row), (Some(draft), Some(row)) if draft.matches(row)) {
                        self.commit_caption_draft();
                        self.caption_draft = caption_index
                            .and_then(|index| self.captions.blocks.get(index))
                            .map(CaptionDraft::for_row);
                    } else if let (Some(draft), Some(row)) = (&self.caption_draft, row)
                        && !draft.focused && draft.original != row.text
                    {
                        self.caption_draft = Some(CaptionDraft::for_row(row));
                    }
                    let before_inspector = self.project.clone();
                    let cap_text = self
                        .caption_draft
                        .as_mut()
                        .map(|draft| &mut draft.text);
                    let luma_hist = self
                        .preview_frame
                        .as_ref()
                        .map(EditroomApp::compute_luma_histogram);
                    let outcome = inspector::draw(
                        ui,
                        p,
                        self.lang,
                        &mut self.project,
                        &self.selection,
                        cap_text,
                        &mut self.inspector_hsl_band,
                        luma_hist.as_ref(),
                        &track_name,
                        &clip_name,
                        &clip_tc,
                        self.transcribe_job.is_some(),
                    );
                    if outcome.changed {
                        // Coalesce continuous slider/wheel edits into a single undo step via live
                        // history (`IN-006` / `MD-056`); `history.tick` auto-commits after idle.
                        self.history.begin_live(&before_inspector);
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                        ui.request_repaint();
                    }
                    if let (Some(field), Some(draft)) = (outcome.caption, &mut self.caption_draft) {
                        let lost_focus = draft.focused && !field.focused;
                        draft.focused = field.focused;
                        if field.cancel {
                            draft.text.clone_from(&draft.original);
                        } else if field.apply || lost_focus {
                            self.commit_caption_draft();
                            ui.request_repaint();
                        }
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
                            InspectorAction::AutoCaptionAll => {
                                // Queue all uncaptioned audible audio clips (or video clips without separated audio).
                                let targets: Vec<Uuid> = self
                                    .project
                                    .clips
                                    .iter()
                                    .filter(|c| {
                                        !c.captioned.unwrap_or(false)
                                            && c.asset_id.is_some()
                                            && (c.kind == ProjectClipKind::Audio
                                                || (c.kind == ProjectClipKind::Video
                                                    && !crate::model::edit::video_audio_separated(
                                                        &self.project,
                                                        c,
                                                    )))
                                    })
                                    .map(|c| c.id)
                                    .collect();
                                if targets.is_empty() {
                                    ui.toast(self.lang.t(
                                        "时间轴上没有可转写的音频片段",
                                        "Nothing to caption on the timeline.",
                                    ));
                                } else {
                                    self.transcribe_queue = targets;
                                    if let Some(first) = self.transcribe_queue.pop() {
                                        self.start_transcribe(first);
                                    }
                                }
                            }
                            InspectorAction::RemoveClipCaptions(cid) => {
                                self.history.mutate(&mut self.project, |project| {
                                    for id in crate::model::edit::linked_unlocked(project, &[cid]) {
                                        if let Some(c) = project.clip_mut(id) {
                                            c.captioned = None;
                                        }
                                    }
                                    if let Some(c) = project.clip_mut(cid) {
                                        c.captioned = None;
                                    }
                                });
                                self.captions.sources.clear();
                                self.fill_captions();
                                self.dirty = true;
                                self.frame_revision = self.frame_revision.wrapping_add(1);
                            }
                            InspectorAction::RemoveCaptionTrack => {
                                self.history.mutate(&mut self.project, |project| {
                                    project.captions = None;
                                    for c in &mut project.clips {
                                        c.captioned = None;
                                    }
                                });
                                self.selected_caption = None;
                                self.caption_draft = None;
                                self.captions.blocks.clear();
                                self.captions.sources.clear();
                                self.dirty = true;
                                self.frame_revision = self.frame_revision.wrapping_add(1);
                            }
                            InspectorAction::BalanceLevels => {
                                self.balance_selected_audio_levels(ui);
                            }
                        }
                    }
                }
            });

            // The splitter between the editor and the timeline.
            if let Some(y) = crate::ui::splitter::horizontal(ui, p, &mut self.timeline_drag) {
                let ceiling = (window_h - TIMELINE_TOP_MARGIN).max(TIMELINE_MIN);
                self.timeline_height = (window_h - y).clamp(TIMELINE_MIN, ceiling);
                self.settings.timeline_height = Some(self.timeline_height);
            }
            let timeline_action = {
                // The timeline's rows, top row first: video bottom-up, then audio top-down.
                // They are owned, because the lane area `paint` fills reads them after this
                // function has returned: see `TimelineRows`.
                self.fill_timeline_rows();
                let headers = self.timeline_rows.headers();
                let clips = self.timeline_rows.clips();
                let caption_blocks = self.caption_rows(time as f32);
                let marker_list = self.project.marker_list();
                let markers: Vec<(f32, u32, &str)> = marker_list
                    .iter()
                    .map(|m| (m.time as f32, m.tint.hex(), m.name.as_str()))
                    .collect();
                let now_cur = Instant::now();
                let ai_cursors: Vec<timeline::AiCursor<'_>> = self
                    .ai_cursors
                    .iter()
                    .map(|c| {
                        let rem = c.expires_at.saturating_duration_since(now_cur).as_secs_f32();
                        timeline::AiCursor {
                            label: c.label.as_str(),
                            color: c.color,
                            text_color: c.text_color,
                            track: c.track.as_str(),
                            time: c.cur_time,
                            row_frac: c.row_frac,
                            alpha: (rem / 0.5).clamp(0.0, 1.0),
                        }
                    })
                    .collect();
                let can_detach_audio = self.selection.iter().any(|&id| {
                    let Some(c) = self.project.clip(id) else {
                        return false;
                    };
                    if self.project.is_locked(c.track_id) {
                        return false;
                    }
                    if crate::model::edit::linked_unlocked(&self.project, &[id]).len() > 1 {
                        return true;
                    }
                    c.kind == ProjectClipKind::Video
                        && !crate::model::edit::video_audio_separated(&self.project, c)
                        && !c.is_freeze()
                        && c.asset_id
                            .and_then(|aid| self.project.asset(aid))
                            .is_some_and(|a| a.has_audio)
                });
                let (tl_action, tl_menu_open) = timeline::draw(
                    ui,
                    self.timeline_height_for(window_h),
                    &Timeline {
                        palette: p,
                        lang: self.lang,
                        tracks: &headers,
                        clips: &clips,
                        seconds_visible: self.seconds_visible,
                        scroll_offset: self.scroll_offset,
                        scroll_y: self.scroll_y,
                        row_height: self.row_height,
                        total_duration: duration as f32,
                        fps: self.project.fps as f32,
                        playhead: time as f32,
                        in_point: self.project.in_point.map(|t| t as f32),
                        out_point: self.project.out_point.map(|t| t as f32),
                        markers: &markers,
                        skim_time: self.skim_time,
                        cut_blade: self.cut_blade,
                        snap_guide: self.snap_guide,
                        drop_track: self.drop_track.as_deref(),
                        drag_ghosts: &self
                            .drag_ghosts
                            .iter()
                            .map(|(t, s, d)| (t.as_str(), *s, *d))
                            .collect::<Vec<_>>(),
                        marquee: self.marquee_rect,
                        trim_edge: self.trim_edge.as_ref().map(|(tr, t)| (tr.as_str(), *t)),
                        beat_times: &self.beat_times,
                        ai_cursors: &ai_cursors,
                        snapping: self.snapping,
                        sticky: self.sticky,
                        skimming: self.skimming,
                        flat_strip: self.flat_strip,
                        tool_cut: self.tool_cut,
                        // The lanes are painted by `App::paint`, which asks for these itself;
                        // the toolbar, the ruler and the headers draw no pictures.
                        strip: None,
                        peaks: None,
                        caption_blocks: caption_blocks.as_deref(),
                    },
                    self.media_revision,
                    self.copied_grade.is_some() || self.copied_attrs.is_some(),
                    can_detach_audio,
                );
                self.timeline_menu_open = tl_menu_open;
                tl_action
            };
            if let Some(action) = timeline_action {
                match action {
                    TimelineAction::DropMedia { payload, x, y } => {
                        self.library_drag_asset = None;
                        self.drop_media_at(payload, x, y, win_w, window_h);
                    }
                    TimelineAction::ClipDetachAudio => {
                        self.detach_selected_audio(ui);
                    }
                    TimelineAction::ClipPasteAttrs => {
                        if self.copied_attrs.is_some() {
                            ui.open_dialog(PASTE_ATTRS_DIALOG);
                        }
                    }
                    other => self.handle_timeline_action(other),
                }
            }
        });

        // Modal dialogs: Export Sheet, Magic AI, Settings, and Clip Context Menu.
        let in_out_range = if self.project.in_point.is_some() || self.project.out_point.is_some() {
            let (a, b) = self.project.play_range();
            (b - a > 1e-4).then_some((a, b))
        } else {
            None
        };
        if let Some(action) = dialogs::draw_export_dialog(
            ui,
            p,
            self.lang,
            &mut self.export_form,
            self.project.width,
            self.project.height,
            duration,
            in_out_range,
            self.preview_frame.as_ref(),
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
        let mcp_addr = self.mcp_server.as_ref().map(|s| s.addr.to_string());
        if let Some(action) = dialogs::draw_settings_dialog(
            ui,
            p,
            self.lang,
            self.theme,
            &mut self.settings,
            &mut self.settings_tab,
            mcp_addr.as_deref(),
            self.mcp_call_count,
            &self.mcp_last_method,
            self.env_health,
        ) {
            self.handle_dialog_action(ui, action);
        }
        // Text inputs claim their keys during layout, including the frame that gives them focus.
        self.draw_marker_dialog(ui, p);
        self.draw_paste_attrs_dialog(ui, p);
        self.handle_shortcuts(ui);
        self.draw_workspace_confirmation(ui);
        self.tick_recovery(ui);
        let _ = state;
    }
}

impl EditroomApp {
    /// Starts the embedded Streamable HTTP MCP server (`127.0.0.1:47920/mcp`) when enabled.
    pub fn start_live_mcp(&mut self) {
        if self.settings.mcp_enabled && self.mcp_server.is_none() {
            self.mcp_server = crate::mcp::http::LiveMcpServer::start();
        }
    }

    /// Curated 8-color multiplayer AI cursor palette matching `robbietilton.com/editroom`
    /// (Emerald, Terracotta, Royal Violet, Sky Blue, Amber, Rose, Cyan, Crisp Local White).
    fn multi_cursor_palette(slot: usize) -> (cpui::Color, cpui::Color) {
        match slot % 8 {
            0 => (cpui::Color::hex(0x10A37F), cpui::Color::hex(0xFFFFFF)), // Emerald (ChatGPT)
            1 => (cpui::Color::hex(0xE07352), cpui::Color::hex(0xFFFFFF)), // Terracotta (Claude)
            2 => (cpui::Color::hex(0x7C5CFF), cpui::Color::hex(0xFFFFFF)), // Royal Violet
            3 => (cpui::Color::hex(0x2F9BFF), cpui::Color::hex(0xFFFFFF)), // Sky Blue
            4 => (cpui::Color::hex(0xF59E0B), cpui::Color::hex(0x18181B)), // Amber Gold
            5 => (cpui::Color::hex(0xEC4899), cpui::Color::hex(0xFFFFFF)), // Rose Pink
            6 => (cpui::Color::hex(0x06B6D4), cpui::Color::hex(0xFFFFFF)), // Cyan Teal
            _ => (cpui::Color::hex(0xF4F4F6), cpui::Color::hex(0x18181B)), // Crisp Local White
        }
    }

    /// Resolves `(cursor_key, display_name, fill_color, text_color)` for a specific MCP session.
    /// Every distinct `Mcp-Session-Id` (or `?agent=Name` / `X-Agent-Name`) gets its own persistent
    /// color slot so 5+ concurrent agents appear as 5 distinct colored cursors on the timeline.
    fn mcp_cursor_for_session(
        &mut self,
        session_id: Option<&str>,
        agent_name: Option<&str>,
        client_info: Option<&str>,
    ) -> (String, String, cpui::Color, cpui::Color) {
        let base_brand = |raw: &str| -> String {
            let low = raw.to_ascii_lowercase();
            if low.contains("codex") || low.contains("openai") || low.contains("chatgpt") {
                "ChatGPT".to_owned()
            } else if low.contains("claude") || low.contains("anthropic") {
                "Claude".to_owned()
            } else if low.contains("antigravity") || low.contains("gemini") || low.contains("agy") {
                "Gemini".to_owned()
            } else if low.contains("cursor") {
                "Cursor".to_owned()
            } else {
                raw.chars().take(16).collect()
            }
        };
        let preferred_slot = |brand: &str| -> usize {
            match brand {
                "ChatGPT" => 0,
                "Claude" => 1,
                "Gemini" => 2,
                "Cursor" => 3,
                "Local" => 7,
                _ => 0,
            }
        };

        let key = if let Some(sid) = session_id.filter(|s| !s.is_empty() && *s != "editroom-live") {
            sid.to_owned()
        } else if let Some(an) = agent_name.filter(|s| !s.is_empty()) {
            format!("agent:{an}")
        } else {
            let (brand, c, t) = self.mcp_cursor_identity();
            return (brand.clone(), brand, c, t);
        };

        if let Some((saved_name, slot)) = self.mcp_sessions.get_mut(&key) {
            if let Some(an) = agent_name.filter(|s| !s.is_empty()) {
                *saved_name = an.to_owned();
            } else if let Some(ci) = client_info.filter(|s| !s.is_empty()) {
                let b = base_brand(ci);
                if saved_name == "MCP" || saved_name == "Agent" {
                    *saved_name = b;
                }
            }
            let (c, t) = Self::multi_cursor_palette(*slot);
            return (key, saved_name.clone(), c, t);
        }

        let raw_brand = agent_name
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| client_info.filter(|s| !s.is_empty()).map(base_brand))
            .or_else(|| self.mcp_client_name.as_deref().map(base_brand))
            .unwrap_or_else(|| self.mcp_cursor_identity().0);

        let used_slots: Vec<usize> = self.mcp_sessions.values().map(|(_, s)| *s).collect();
        let pref = preferred_slot(&raw_brand);
        let slot = if !used_slots.contains(&pref) {
            pref
        } else {
            (0..8)
                .map(|off| (pref + off) % 8)
                .find(|s| !used_slots.contains(s))
                .unwrap_or_else(|| {
                    let s = self.mcp_session_seq % 8;
                    self.mcp_session_seq = self.mcp_session_seq.wrapping_add(1);
                    s
                })
        };

        let same_brand_count = self
            .mcp_sessions
            .values()
            .filter(|(name, _)| name == &raw_brand || name.starts_with(&format!("{raw_brand} #")))
            .count();
        let display = if agent_name.is_some() || same_brand_count == 0 {
            raw_brand
        } else {
            format!("{raw_brand} #{}", same_brand_count + 1)
        };
        self.mcp_sessions.insert(key.clone(), (display.clone(), slot));
        let (c, t) = Self::multi_cursor_palette(slot);
        (key, display, c, t)
    }

    /// Resolves the live AI cursor identity `(key, fill_color, text_color)` for incoming MCP calls
    /// from the MCP `initialize` handshake's `clientInfo.name` (e.g. Codex -> emerald `ChatGPT`).
    fn mcp_cursor_identity(&self) -> (String, cpui::Color, cpui::Color) {
        if let Some((backend, _)) = &self.magic_cli_job {
            let (c, t) = backend.cursor_colors();
            return (backend.label().to_owned(), c, t);
        }
        if let Some(raw) = self.mcp_client_name.as_deref() {
            let low = raw.to_ascii_lowercase();
            if low.contains("codex") || low.contains("openai") || low.contains("chatgpt") {
                return ("ChatGPT".to_owned(), cpui::Color::hex(0x10A37F), cpui::Color::hex(0xFFFFFF));
            }
            if low.contains("claude") || low.contains("anthropic") {
                return ("Claude".to_owned(), cpui::Color::hex(0xE07352), cpui::Color::hex(0xFFFFFF));
            }
            if low.contains("cursor") {
                return ("Cursor".to_owned(), cpui::Color::hex(0x7C6BF0), cpui::Color::hex(0xFFFFFF));
            }
            if low.contains("gemini") || low.contains("antigravity") {
                return ("Gemini".to_owned(), cpui::Color::hex(0x4285F4), cpui::Color::hex(0xFFFFFF));
            }
            let clean: String = raw.trim().chars().take(14).collect();
            if !clean.is_empty() {
                return (clean, cpui::Color::hex(0x10A37F), cpui::Color::hex(0xFFFFFF));
            }
        }
        if self.magic_form.cli_codex_ready {
            ("ChatGPT".to_owned(), cpui::Color::hex(0x10A37F), cpui::Color::hex(0xFFFFFF))
        } else {
            ("Claude".to_owned(), cpui::Color::hex(0xE07352), cpui::Color::hex(0xFFFFFF))
        }
    }

    fn mcp_tool_action_label(tool: &str, lang: Lang) -> &'static str {
        match tool {
            "project_info" | "list_tracks" | "list_clips" => lang.t("查看时间轴", "Inspecting"),
            "list_assets" | "search_media" | "analyze_media" => lang.t("分析素材", "Scanning"),
            "get_frame" | "look_at_media" => lang.t("查看画面", "Viewing"),
            "get_transcript" | "set_captions" => lang.t("处理字幕", "Captions"),
            "import_media" => lang.t("导入素材", "Importing"),
            "add_clip" | "add_solid" => lang.t("添加片段", "Adding"),
            "add_title" | "set_title_style" => lang.t("编辑标题", "Title"),
            "split_clip" => lang.t("切割片段", "Splitting"),
            "trim_clip" | "move_clip" => lang.t("微调剪辑", "Trimming"),
            "delete_clips" | "ripple_delete" | "close_gaps" => lang.t("删减片段", "Deleting"),
            "set_speed" => lang.t("调整变速", "Speed"),
            "set_grade" | "set_levels" | "set_effects" => lang.t("调色特效", "Grading"),
            "set_transform" => lang.t("调整变换", "Transform"),
            "set_audio" | "set_track_audio" | "detach_audio" => lang.t("音频混音", "Audio"),
            "set_transition" => lang.t("添加转场", "Transition"),
            "auto_edit" => lang.t("自动成片", "Auto Edit"),
            "export" => lang.t("导出成片", "Exporting"),
            "seek" => lang.t("定位画面", "Seeking"),
            _ => lang.t("协作中", "Working"),
        }
    }

    fn is_heavy_mcp_tool(tool: &str) -> bool {
        matches!(
            tool,
            "export"
                | "get_transcript"
                | "download_media"
                | "import_media"
                | "probe_media"
                | "analyze_media"
                | "get_frame"
                | "look_at_media"
        )
    }

    fn safe_mcp_dispatch(
        session: &mut crate::mcp::tools::EditorSession,
        line: &str,
    ) -> Option<String> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::mcp::server::dispatch(session, line)
        })) {
            Ok(ans) => ans,
            Err(_) => Some(
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"internal editor error caught safely"}}"#
                    .to_owned(),
            ),
        }
    }

    /// Drains any pending JSON-RPC requests from the embedded HTTP MCP server and runs them
    /// directly against the open project so external AI clients edit the live timeline.
    /// Heavy tools (`export`, `get_transcript`, `download_media`, `analyze_media`, `get_frame`,
    /// `look_at_media`) are offloaded onto background threads so the GUI never freezes.
    /// Returns `true` if any project state, playhead, or live AI cursor changed.
    fn drain_mcp_requests(&mut self) -> bool {
        let mut merged_assets = false;
        if let Ok(mut queue) = self.mcp_async_assets.lock()
            && !queue.is_empty()
        {
            for asset in queue.drain(..) {
                if !self.project.assets.iter().any(|a| a.id == asset.id || a.path == asset.path) {
                    self.project.assets.push(asset);
                    merged_assets = true;
                }
            }
        }
        if merged_assets {
            self.dirty = true;
            self.media_revision = self.media_revision.wrapping_add(1);
        }

        let Some(server) = &self.mcp_server else {
            return merged_assets;
        };
        let shared_waker = server.shared_waker();
        let pending: Vec<crate::mcp::http::LiveMcpRequest> = server.inbox.try_iter().collect();
        if pending.is_empty() {
            return merged_assets;
        }
        let before_project = self.project.clone();
        let cached_last_export = self
            .mcp_last_export
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let mut session = crate::mcp::tools::EditorSession {
            project: std::mem::take(&mut self.project),
            history: std::mem::replace(&mut self.history, History::new()),
            path: self.path.clone(),
            auto_save: false,
            name: self.project_title(),
            clock: Clock::new(30.0),
            last_export: cached_last_export,
            notes: std::mem::take(&mut self.mcp_notes),
        };
        session.clock = Clock::new(session.project.fps);
        session.clock.seek(self.clock.time());
        let before_t = session.clock.time();

        struct CursorEvent {
            key: String,
            badge: String,
            color: cpui::Color,
            text_color: cpui::Color,
            track: String,
            time: f32,
            row_frac: f32,
            ttl_ms: u64,
        }
        let mut cursor_events: Vec<CursorEvent> = Vec::new();

        for (req_idx, req) in pending.into_iter().enumerate() {
            let trimmed = req.body.trim();
            let mut heavy_tool: Option<String> = None;
            let mut req_tool: Option<(String, serde_json::Value)> = None;
            let mut req_initialized = false;
            let mut req_client_info: Option<String> = None;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                let method = v.get("method").and_then(serde_json::Value::as_str).unwrap_or("");
                if method == "initialize" {
                    req_initialized = true;
                    if let Some(cname) = v
                        .get("params")
                        .and_then(|p| p.get("clientInfo"))
                        .and_then(|c| c.get("name"))
                        .and_then(serde_json::Value::as_str)
                    {
                        self.mcp_client_name = Some(cname.to_owned());
                        req_client_info = Some(cname.to_owned());
                    }
                }
                if method == "tools/call"
                    && let Some(tname) = v
                        .get("params")
                        .and_then(|p| p.get("name"))
                        .and_then(serde_json::Value::as_str)
                {
                    let args = v
                        .get("params")
                        .and_then(|p| p.get("arguments"))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    req_tool = Some((tname.to_owned(), args));
                    if Self::is_heavy_mcp_tool(tname) {
                        heavy_tool = Some(tname.to_owned());
                    }
                }
                let label = v
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| (!method.is_empty()).then_some(method))
                    .unwrap_or("rpc");
                self.mcp_last_method = label.to_owned();
                self.mcp_call_count = self.mcp_call_count.saturating_add(1);
            }
            let (cur_key, cur_brand, cur_col, cur_text_col) = self.mcp_cursor_for_session(
                req.session_id.as_deref(),
                req.agent_name.as_deref(),
                req_client_info.as_deref(),
            );
            let badge_label = match &req_tool {
                Some((tname, _)) => {
                    format!("{cur_brand} · {}", Self::mcp_tool_action_label(tname, self.lang))
                }
                None if req_initialized => {
                    format!("{cur_brand} · {}", self.lang.t("已连接", "Connected"))
                }
                None => cur_brand.clone(),
            };
            let track_label = |proj: &crate::model::Project, tid: Uuid| -> String {
                if let Some(i) = proj.video_tracks.iter().position(|t| t.id == tid) {
                    format!("V{}", i + 1)
                } else if let Some(i) = proj.audio_tracks.iter().position(|t| t.id == tid) {
                    format!("A{}", i + 1)
                } else {
                    "V1".to_owned()
                }
            };
            let resolve_target = |before_clips: &[crate::model::Clip],
                                  proj: &crate::model::Project,
                                  tool: Option<&(String, serde_json::Value)>,
                                  playhead: f64|
             -> (String, f32) {
                if let Some(touched) = proj.clips.iter().find(|after| {
                    before_clips
                        .iter()
                        .find(|b| b.id == after.id)
                        .is_none_or(|before| before != *after)
                }) {
                    return (
                        track_label(proj, touched.track_id),
                        (touched.start + touched.duration * 0.35) as f32,
                    );
                }
                if let Some((_, args)) = tool {
                    let arg_clip_id = args
                        .get("clip_id")
                        .or_else(|| args.get("id"))
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| {
                            args.get("clip_ids")
                                .and_then(serde_json::Value::as_array)
                                .and_then(|arr| arr.first())
                                .and_then(serde_json::Value::as_str)
                        });
                    if let Some(id_str) = arg_clip_id
                        && let Some(clip) = proj
                            .clips
                            .iter()
                            .find(|c| c.id.to_string().eq_ignore_ascii_case(id_str))
                    {
                        return (
                            track_label(proj, clip.track_id),
                            (clip.start + clip.duration * 0.4) as f32,
                        );
                    }
                    if let Some(t) = args
                        .get("time")
                        .or_else(|| args.get("at"))
                        .or_else(|| args.get("start"))
                        .and_then(serde_json::Value::as_f64)
                    {
                        let tr = args
                            .get("track")
                            .and_then(serde_json::Value::as_str)
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| "V1".to_owned());
                        return (tr, t as f32);
                    }
                }
                if let Some(clip) = proj
                    .clips
                    .iter()
                    .find(|c| playhead >= c.start && playhead <= c.end())
                    .or_else(|| proj.clips.first())
                {
                    (
                        track_label(proj, clip.track_id),
                        (clip.start + clip.duration * 0.45) as f32,
                    )
                } else {
                    ("V1".to_owned(), playhead.max(0.5) as f32)
                }
            };
            // Fire-and-forget UI notifications (such as `initialize` already answered statelessly on the HTTP thread).
            let Some(reply_tx) = req.reply else {
                if req_initialized {
                    let (tr, tm) = resolve_target(&session.project.clips, &session.project, None, session.clock.time());
                    cursor_events.push(CursorEvent {
                        key: cur_key,
                        badge: badge_label,
                        color: cur_col,
                        text_color: cur_text_col,
                        track: tr,
                        time: tm + (req_idx as f32 * 0.35),
                        row_frac: 0.38 + (req_idx % 3) as f32 * 0.18,
                        ttl_ms: 8000,
                    });
                }
                continue;
            };
            if let Some(tname) = heavy_tool {
                let (tr, tm) = resolve_target(
                    &session.project.clips,
                    &session.project,
                    req_tool.as_ref(),
                    session.clock.time(),
                );
                cursor_events.push(CursorEvent {
                    key: cur_key,
                    badge: badge_label,
                    color: cur_col,
                    text_color: cur_text_col,
                    track: tr,
                    time: tm,
                    row_frac: 0.42 + (req_idx % 3) as f32 * 0.16,
                    ttl_ms: 14_000,
                });
                let mut bg_session = crate::mcp::tools::EditorSession {
                    project: session.project.clone(),
                    history: History::new(),
                    path: session.path.clone(),
                    auto_save: false,
                    name: session.name.clone(),
                    clock: Clock::new(session.project.fps),
                    last_export: None,
                    notes: session.notes.clone(),
                };
                bg_session.clock.seek(session.clock.time());
                let before_ids: std::collections::HashSet<Uuid> =
                    bg_session.project.assets.iter().map(|a| a.id).collect();
                let body_owned = req.body;
                let asset_sink = self.mcp_async_assets.clone();
                let export_sink = self.mcp_last_export.clone();
                let inflight = self.mcp_bg_inflight.clone();
                let bg_waker = Arc::clone(&shared_waker);
                if tname == "export"
                    && let Ok(mut ex) = export_sink.lock()
                {
                    *ex = Some(serde_json::json!({
                        "status": "running",
                        "project": bg_session.name,
                    }));
                }
                inflight.fetch_add(1, Ordering::AcqRel);
                std::thread::spawn(move || {
                    let reply = Self::safe_mcp_dispatch(&mut bg_session, &body_owned);
                    if tname == "export"
                        && let Ok(mut ex) = export_sink.lock()
                    {
                        *ex = bg_session.last_export.clone().or_else(|| {
                            Some(serde_json::json!({ "status": "finished" }))
                        });
                    }
                    if tname == "download_media" || tname == "import_media" {
                        let new_assets: Vec<_> = bg_session
                            .project
                            .assets
                            .into_iter()
                            .filter(|a| !before_ids.contains(&a.id))
                            .collect();
                        if !new_assets.is_empty()
                            && let Ok(mut q) = asset_sink.lock()
                        {
                            q.extend(new_assets);
                            if let Ok(g) = bg_waker.lock()
                                && let Some(w) = g.as_ref()
                            {
                                w.wake();
                            }
                        }
                    }
                    inflight.fetch_sub(1, Ordering::AcqRel);
                    let _ = reply_tx.send(reply);
                });
                continue;
            }
            let step_before_clips = session.project.clips.clone();
            let reply = if trimmed.starts_with('[') {
                // JSON-RPC 2.0 batch request array support.
                match serde_json::from_str::<Vec<serde_json::Value>>(trimmed) {
                    Ok(items) => {
                        let mut answers = Vec::new();
                        for item in items {
                            if let Some(ans) = Self::safe_mcp_dispatch(&mut session, &item.to_string()) {
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&ans) {
                                    answers.push(v);
                                }
                            }
                        }
                        if answers.is_empty() {
                            None
                        } else {
                            serde_json::to_string(&answers).ok()
                        }
                    }
                    Err(_) => Self::safe_mcp_dispatch(&mut session, trimmed),
                }
            } else {
                Self::safe_mcp_dispatch(&mut session, trimmed)
            };
            let _ = reply_tx.send(reply);
            if req_tool.is_some() || session.project.clips != step_before_clips {
                let (tr, tm) = resolve_target(
                    &step_before_clips,
                    &session.project,
                    req_tool.as_ref(),
                    session.clock.time(),
                );
                cursor_events.push(CursorEvent {
                    key: cur_key,
                    badge: badge_label,
                    color: cur_col,
                    text_color: cur_text_col,
                    track: tr,
                    time: tm,
                    row_frac: 0.38 + (req_idx % 3) as f32 * 0.18,
                    ttl_ms: 12_000,
                });
            }
        }

        let moved_playhead = (session.clock.time() - before_t).abs() > 1e-4;
        let new_time = session.clock.time();
        let changed = session.project != before_project;

        self.project = session.project;
        self.history = session.history;
        self.mcp_notes = session.notes;
        if moved_playhead {
            self.clock.seek(new_time);
        }

        let mut cursor_moved = false;
        if self.settings.show_magic_at_work {
            for ev in cursor_events {
                self.aim_ai_cursor_ex(
                    &ev.key,
                    &ev.badge,
                    ev.color,
                    ev.text_color,
                    ev.track,
                    ev.time,
                    ev.row_frac,
                    ev.ttl_ms,
                );
                if ev.time < self.scroll_offset
                    || ev.time > self.scroll_offset + self.seconds_visible * 0.92
                {
                    self.scroll_offset = (ev.time - self.seconds_visible * 0.25).max(0.0);
                }
                cursor_moved = true;
            }
        }

        if changed || moved_playhead {
            self.dirty = true;
            self.preview_from = None;
            self.frame_revision = self.frame_revision.wrapping_add(1);
            self.media_revision = self.media_revision.wrapping_add(1);
            self.captions.sources.clear();
            return true;
        }
        cursor_moved || merged_assets
    }

    fn poll_mcp(&mut self, ui: &mut Ui<'_>) {
        if let Some(server) = &self.mcp_server {
            server.set_waker(ui.waker());
        } else {
            return;
        }
        if self.drain_mcp_requests() {
            ui.request_repaint();
        }
    }

    pub fn start_recovery(&mut self) {
        let candidates = RecoveryWriter::candidate_directories();
        if candidates.is_empty() {
            return;
        }
        let mut last_err = None;
        let mut opened = None;
        for directory in candidates {
            match RecoveryWriter::open(directory) {
                Ok(state) => {
                    opened = Some(state);
                    break;
                }
                Err(error) => last_err = Some(error),
            }
        }
        let Some((writer, drafts)) = opened else {
            if let Some(error) = last_err {
                self.recovery_notice = Some(format!(
                    "{} {error}",
                    self.lang.t("无法开启崩溃恢复。", "Could not start crash recovery."),
                ));
            }
            return;
        };
        self.recovery = Some(writer);
        if !drafts.is_empty() {
            self.recovery_notice = Some(format!(
                "{} {}",
                self.lang.t("已从自动保存恢复工程", "Recovered projects from autosave"),
                drafts.len(),
            ));
        }
        for (index, draft) in drafts.into_iter().enumerate() {
            let replacing_initial_tab = index == 0 && self.path.is_none() && !self.dirty;
            let matching_active_path = self.path.as_ref()
                .and_then(|path| std::path::absolute(path).ok())
                .as_ref()
                .is_some_and(|path| Some(path) == draft.path.as_ref());
            if !replacing_initial_tab && !matching_active_path {
                self.new_tab();
            }
            let mut project = draft.document.project;
            if let Some(dir) = draft.path.as_deref().and_then(std::path::Path::parent) {
                file::resolve_moved_media(&mut project, dir);
            }
            self.restore_tab(WorkspaceTab {
                recovery_id: draft.id,
                path: draft.path,
                project_label: draft.label,
                project,
                dirty: true,
                ..WorkspaceTab::empty()
            });
        }
    }

    fn tick_recovery(&mut self, ui: &mut Ui<'_>) {
        if let Some(notice) = self.recovery_notice.take() {
            ui.toast(notice);
        }
        let Some(writer) = &self.recovery else { return; };
        if let Some(error) = writer.error() {
            ui.toast(format!("{} {error}", self.lang.t("自动保存失败。", "Autosave failed.")));
        }
        if !self.dirty && !self.tabs.iter().any(|tab| tab.dirty) {
            self.next_recovery = None;
            return;
        }
        let now = Instant::now();
        let next = self.next_recovery.get_or_insert(now + RECOVERY_INTERVAL);
        if now >= *next {
            let mut drafts = Vec::new();
            if self.dirty && !self.gesture.is_active() && self.viewer_drag.is_none() && self.magic_show.is_none() {
                drafts.push(RecoveryDraft::new(self.recovery_id, self.path.clone(), self.project_label.clone(), self.project.clone()));
            }
            drafts.extend(self.tabs.iter().filter(|tab| tab.dirty).map(|tab| {
                RecoveryDraft::new(tab.recovery_id, tab.path.clone(), tab.project_label.clone(), tab.project.clone())
            }));
            if !drafts.is_empty() {
                writer.snapshot(drafts);
            }
            *next = now + RECOVERY_INTERVAL;
        }
        ui.request_repaint_after(next.saturating_duration_since(now));
    }

    fn remove_recovery(&self, id: Uuid) {
        if let Some(writer) = &self.recovery {
            writer.remove(id);
        }
    }

    fn workspace_prompt_tab(&self, pending: &PendingWorkspaceAction) -> Option<usize> {
        let dirty_active = self.dirty && !pending.discarded.contains(&self.recovery_id);
        let inactive = self.tabs.iter().enumerate().filter_map(|(index, tab)| {
            (tab.dirty && !pending.discarded.contains(&tab.recovery_id))
                .then_some(index + usize::from(index >= self.active_tab))
        });
        match pending.action {
            WorkspaceAction::CloseWindow => dirty_active.then_some(self.active_tab).or_else(|| inactive.into_iter().next()),
            WorkspaceAction::CloseTab(target) if target != self.active_tab => inactive.into_iter().find(|index| *index == target),
            _ => dirty_active.then_some(self.active_tab),
        }
    }

    fn request_workspace_action(&mut self, ui: &mut Ui<'_>, action: WorkspaceAction) {
        if self.pending_workspace_action.is_some() {
            return;
        }
        self.commit_caption_draft();
        // Smart Open-in-New-Tab (`TabStrip.swift`):
        // 1) If `path` is already open in any tab, switch straight to it;
        // 2) If the current tab already has content or a saved path, open into a fresh tab instead of overwriting.
        if let WorkspaceAction::Open(ref path) = action {
            if self.path.as_ref() == Some(path) {
                return;
            }
            if let Some(pos) = self.tabs.iter().position(|t| t.path.as_ref() == Some(path)) {
                let tab_idx = pos + usize::from(pos >= self.active_tab);
                self.switch_tab(tab_idx);
                return;
            }
            let current_has_work = self.dirty
                || self.path.is_some()
                || !self.project.clips.is_empty()
                || !self.project.assets.is_empty();
            if current_has_work {
                self.new_tab();
                let pending = PendingWorkspaceAction { action, discarded: Vec::new(), shown: false };
                self.finish_workspace_action(ui, pending);
                return;
            }
        }
        let pending = PendingWorkspaceAction { action, discarded: Vec::new(), shown: false };
        if self.workspace_prompt_tab(&pending).is_some() {
            self.pending_workspace_action = Some(pending);
            self.prepare_workspace_confirmation(ui);
        } else {
            self.finish_workspace_action(ui, pending);
        }
    }

    fn prepare_workspace_confirmation(&mut self, ui: &mut Ui<'_>) {
        if let Some(pending) = self.pending_workspace_action.as_mut() {
            if !pending.shown {
                ui.open_dialog(WORKSPACE_CONFIRM_DIALOG);
                pending.shown = true;
            }
        }
    }

    fn draw_workspace_confirmation(&mut self, ui: &mut Ui<'_>) {
        let Some(mut pending) = self.pending_workspace_action.take() else { return; };
        if !ui.is_dialog_open(WORKSPACE_CONFIRM_DIALOG) {
            return;
        }
        let Some(target) = self.workspace_prompt_tab(&pending) else {
            self.finish_workspace_action(ui, pending);
            return;
        };
        self.switch_tab(target);
        enum Choice { Save, Discard, Cancel }
        let mut choice = None;
        let lang = self.lang;
        ui.dialog(WORKSPACE_CONFIRM_DIALOG)
            .title(lang.t("保存未保存的更改？", "Save your changes?"))
            .children(|ui| {
                ui.column().w(360.0).gap(14).children(|ui| {
                    ui.text(self.project_title());
                    ui.text(lang.t("如果放弃，这个工程的未保存更改将丢失。", "Discarding will lose unsaved changes to this project."));
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui.button(lang.t("取消", "Cancel")).ghost().clicked() {
                            choice = Some(Choice::Cancel);
                        }
                        if ui.button(lang.t("放弃更改", "Discard")).clicked() {
                            choice = Some(Choice::Discard);
                        }
                        if ui.button(lang.t("保存", "Save")).primary().clicked() {
                            choice = Some(Choice::Save);
                        }
                    });
                });
            });
        match choice {
            Some(Choice::Cancel) => {
                ui.close_dialog(WORKSPACE_CONFIRM_DIALOG);
                return;
            }
            Some(Choice::Discard) => pending.discarded.push(self.recovery_id),
            Some(Choice::Save) if self.path.is_none() => self.request_project_save_dialog(ui, WORKSPACE_SAVE_DIALOG),
            Some(Choice::Save) => {
                if let Err(error) = self.save() {
                    self.show_save_error(ui, &error);
                }
            }
            None if !ui.is_dialog_open(WORKSPACE_CONFIRM_DIALOG) => return,
            None => {}
        }
        if self.workspace_prompt_tab(&pending).is_none() {
            self.finish_workspace_action(ui, pending);
        } else {
            if choice.is_some() {
                ui.request_repaint();
            }
            self.pending_workspace_action = Some(pending);
        }
    }

    fn finish_workspace_action(&mut self, ui: &mut Ui<'_>, pending: PendingWorkspaceAction) {
        ui.close_dialog(WORKSPACE_CONFIRM_DIALOG);
        match pending.action {
            WorkspaceAction::CloseWindow => ui.close_window(),
            WorkspaceAction::CloseTab(index) => self.close_tab(index),
            WorkspaceAction::New => self.restore_tab(WorkspaceTab::empty()),
            WorkspaceAction::Open(path) => {
                if let Err(error) = self.open(path) {
                    ui.toast(format!("{} {error}", self.lang.t("无法打开工程。", "Could not open the project.")));
                    return;
                }
                let missing = self
                    .project
                    .assets
                    .iter()
                    .filter(|a| !Path::new(&a.url()).exists())
                    .count();
                if missing > 0 {
                    let msg = if self.lang.is_zh() {
                        format!("发现 {missing} 个离线素材：请在左侧媒体库右键素材 → 重新链接媒体…")
                    } else {
                        format!("{missing} offline media file(s): right-click an asset in Media → Relink Media…")
                    };
                    ui.toast(msg).warning();
                }
            }
        }
        for id in pending.discarded {
            self.remove_recovery(id);
        }
        ui.request_repaint();
    }

    fn save_from_ui(&mut self, ui: &mut Ui<'_>) {
        if self.path.is_none() {
            self.request_save_as_dialog(ui);
        } else if let Err(error) = self.save() {
            self.show_save_error(ui, &error);
        }
    }

    fn show_save_error(&self, ui: &mut Ui<'_>, error: &file::FileError) {
        ui.toast(format!("{} {error}", self.lang.t("保存失败。", "Could not save the project.")));
    }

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

    /// The solid-color clip playing at `time` on the highest visible video track (`EN-019`).
    pub fn solid_clip_at(&self, time: f64) -> Option<&ProjectClip> {
        let mut best: Option<(&ProjectClip, usize)> = None;
        for clip in &self.project.clips {
            if clip.kind != ProjectClipKind::Solid {
                continue;
            }
            if time < clip.start || time >= clip.end() {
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
    fn source_time_at(&self, clip: &ProjectClip, time: f64) -> f64 {
        if clip.kind == ProjectClipKind::Image {
            return 0.0;
        }
        crate::mcp::retime::frame_source_time(&self.project, clip, time)
    }

    /// Decodes the frame the playhead is on, if it is on a different one than last time. The
    /// viewer is one frame of the picture, not a stream: at 1280 pixels on the long side ffmpeg
    /// answers in tens of milliseconds, which is what makes scrubbing feel immediate.
    /// Computes real master L/R and per-track peak meters from decoded waveform peaks, clip/track
    /// gain, mute/solo, and fade curves with smooth attack/release ballistics (`EN-036` / `UI-041`).
    fn sample_audio_meters(&mut self, time: f64) -> (f32, f32) {
        self.track_meters.clear();
        if !self.clock.is_playing() {
            // Smooth decay toward 0 when paused.
            self.meter_levels = (
                (self.meter_levels.0 * 0.72).max(0.0),
                (self.meter_levels.1 * 0.72).max(0.0),
            );
            if self.meter_levels.0 < 0.005 && self.meter_levels.1 < 0.005 {
                self.meter_levels = (0.0, 0.0);
            }
            return self.meter_levels;
        }
        let audible = crate::engine::audio::audible_clips_at(&self.project, time);
        let mut master = 0.0_f32;
        for (clip, _path, total_gain_db) in audible {
            let Some(asset) = clip.asset_id.and_then(|id| self.project.asset(id)) else {
                continue;
            };
            let source_t = self.source_time_at(clip, time);
            let frac = if asset.duration > 1e-4 {
                (source_t / asset.duration).clamp(0.0, 0.999)
            } else {
                0.0
            };
            let peaks = self
                .media_worker
                .peaks(asset, 0.0, asset.duration.max(0.1), 128);
            let raw = if !peaks.is_empty() {
                let idx = ((frac * peaks.len() as f64) as usize).min(peaks.len() - 1);
                peaks[idx].clamp(0.0, 1.0)
            } else {
                0.22
            };
            let linear_gain = crate::model::clip::db_to_linear(total_gain_db) as f32;
            let fade = clip.fade_gain((time - clip.start).max(0.0)) as f32;
            let level = (raw * linear_gain * fade).clamp(0.0, 1.0);
            let entry = self.track_meters.entry(clip.track_id).or_insert(0.0);
            *entry = (*entry).max(level);
            master = (master + level * level).sqrt().min(1.0);
        }
        // Prefer real live mixed stereo peak from the persistent PCM mixer when available (`EN-036`).
        let (target_l, target_r) = if let Some((pl, pr)) = self.audio.live_peak()
            && (pl > 0.001 || pr > 0.001)
        {
            (pl.clamp(0.0, 1.0), pr.clamp(0.0, 1.0))
        } else {
            (master, (master * 0.96).min(1.0))
        };
        let smooth = |prev: f32, target: f32| {
            if target > prev {
                prev + (target - prev) * 0.65
            } else {
                prev * 0.82 + target * 0.18
            }
        };
        self.meter_levels = (
            smooth(self.meter_levels.0, target_l),
            smooth(self.meter_levels.1, target_r),
        );
        self.meter_levels
    }

    /// Returns all visible video/image/solid clips active at `time`, sorted bottom-to-top.
    fn visual_layers_at(&self, time: f64) -> Vec<&ProjectClip> {
        let mut layers: Vec<(usize, &ProjectClip)> = Vec::new();
        for clip in &self.project.clips {
            if !matches!(
                clip.kind,
                ProjectClipKind::Video | ProjectClipKind::Image | ProjectClipKind::Solid
            ) {
                continue;
            }
            if time < clip.start || time >= clip.end() {
                continue;
            }
            if matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image)
                && clip.asset_id.is_none()
            {
                continue;
            }
            let Some(rank) = self
                .project
                .video_tracks
                .iter()
                .position(|t| t.id == clip.track_id)
            else {
                continue;
            };
            if self.project.video_tracks[rank].hidden {
                continue;
            }
            layers.push((rank, clip));
        }
        layers.sort_by_key(|(rank, _)| *rank);
        layers.into_iter().map(|(_, c)| c).collect()
    }

    fn preview_vf_for(
        clip: &ProjectClip,
        force_alpha: bool,
        src_hdr: bool,
        project_hdr: bool,
    ) -> Option<String> {
        let mut vf_parts = Vec::new();
        let grade_and_levels = crate::engine::grade::picture_chain(
            clip.grade.as_ref(),
            clip.levels.as_ref(),
            src_hdr,
            project_hdr,
        );
        if !grade_and_levels.is_empty() {
            vf_parts.push(grade_and_levels);
        }
        if force_alpha || crate::engine::effects::needs_alpha(clip) {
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
        (!vf_parts.is_empty()).then(|| vf_parts.join(","))
    }

    /// Returns an immediately preceding Video/Image clip on the same track (for dual-clip A->B transition preview).
    fn preceding_visual_clip(&self, clip: &ProjectClip) -> Option<&ProjectClip> {
        self.project.clips.iter().find(|other| {
            other.id != clip.id
                && other.track_id == clip.track_id
                && matches!(other.kind, ProjectClipKind::Video | ProjectClipKind::Image)
                && other.asset_id.is_some()
                && (other.end() - clip.start).abs() <= 0.15
        })
    }

    pub fn ensure_frame(&mut self, time: f64) {
        // Source Preview mode: hovering Media Library video or trimming a clip edge shows raw source frame.
        if let Some((aid, src_t, _)) = &self.source_preview {
            let aid = *aid;
            let src_t = *src_t;
            let fps = self.project.fps.max(1.0);
            let bucket = ((src_t * 20.0).round() as i64).wrapping_add(0x50u64 as i64);
            let key = (aid, bucket);
            if self.preview_from == Some(key) {
                return;
            }
            if let Some(asset) = self.project.asset(aid) {
                let path = PathBuf::from(asset.url());
                if path.exists() {
                    let src_hdr = crate::engine::probe::is_hdr_cached(&path);
                    let vf = crate::engine::grade::picture_chain(None, None, src_hdr, self.project.is_hdr());
                    let extra_vf = (!vf.is_empty()).then_some(vf);
                    self.preview_from = Some(key);
                    self.frames.request(
                        path,
                        src_t,
                        fps,
                        false,
                        extra_vf,
                        (1.0, 0.0, 0.0),
                        Vec::new(),
                        None,
                    );
                    return;
                }
            }
        }
        let layers = self.visual_layers_at(time);
        let first_pic_idx = layers
            .iter()
            .position(|c| matches!(c.kind, ProjectClipKind::Video | ProjectClipKind::Image));
        let Some(base_idx) = first_pic_idx else {
            if self.preview_frame.is_some() {
                self.preview_frame = None;
                self.preview_from = None;
                self.frame_revision += 1;
            }
            return;
        };
        let base_clip = layers[base_idx];
        let source = self.source_time_at(base_clip, time);
        let fps = self.project.fps.max(1.0);
        let frame_index = (source * fps).floor() as i64;
        let project_hdr = self.project.is_hdr();
        // Detect active dual-clip A->B incoming transition on `base_clip`.
        let into = (time - base_clip.start).max(0.0);
        let transition_blend = base_clip
            .transition_in
            .as_ref()
            .filter(|tr| tr.duration > 1e-4 && into < tr.duration)
            .and_then(|tr| {
                let prev = self.preceding_visual_clip(base_clip)?;
                let passet = prev.asset_id.and_then(|id| self.project.asset(id))?;
                let ppath = std::path::PathBuf::from(passet.url());
                if !ppath.exists() {
                    return None;
                }
                let prev_hdr = crate::engine::probe::is_hdr_cached(&ppath);
                let prev_t = self.source_time_at(prev, (prev.end() - 0.02).max(prev.start));
                Some(TransitionBlend {
                    prev_path: ppath,
                    prev_time: prev_t,
                    prev_vf: Self::preview_vf_for(prev, false, prev_hdr, project_hdr),
                    kind: tr.kind,
                    progress: (into / tr.duration).clamp(0.0, 1.0) as f32,
                })
            });
        // Hash all active visual layers' frame indices & transforms so upper-track video never
        // freezes when V1 is a still image or freeze frame.
        let composite_key: i64 = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            frame_index.hash(&mut h);
            project_hdr.hash(&mut h);
            if let Some(tb) = &transition_blend {
                ((tb.progress * 30.0).round() as i64).hash(&mut h);
                (tb.kind as u8).hash(&mut h);
            }
            for layer in &layers {
                layer.id.hash(&mut h);
                let lt = self.source_time_at(layer, time);
                ((lt * fps).floor() as i64).hash(&mut h);
                let (ls, lx, ly) = layer
                    .transform
                    .map(|t| t.at((time - layer.start).max(0.0)))
                    .unwrap_or((1.0, 0.0, 0.0));
                (ls as f32).to_bits().hash(&mut h);
                (lx as f32).to_bits().hash(&mut h);
                (ly as f32).to_bits().hash(&mut h);
                if layer.kind == ProjectClipKind::Solid {
                    (layer.color.r as f32).to_bits().hash(&mut h);
                    (layer.color.g as f32).to_bits().hash(&mut h);
                    (layer.color.b as f32).to_bits().hash(&mut h);
                    (layer.color.a as f32).to_bits().hash(&mut h);
                }
            }
            h.finish() as i64
        };
        let key = (base_clip.id, composite_key);
        if self.preview_from == Some(key) {
            return;
        }
        let Some(asset) = base_clip.asset_id.and_then(|id| self.project.asset(id)) else {
            return;
        };
        let path = std::path::PathBuf::from(asset.url());
        let base_hdr = crate::engine::probe::is_hdr_cached(&path);
        let extra_vf = Self::preview_vf_for(base_clip, false, base_hdr, project_hdr);
        let (bs, bx, by) = base_clip
            .transform
            .map(|t| t.at((time - base_clip.start).max(0.0)))
            .unwrap_or((1.0, 0.0, 0.0));
        let mut overlays = Vec::new();
        for upper in layers.iter().skip(base_idx + 1) {
            let (us, ux, uy) = upper
                .transform
                .map(|t| t.at((time - upper.start).max(0.0)))
                .unwrap_or((1.0, 0.0, 0.0));
            if upper.kind == ProjectClipKind::Solid {
                overlays.push(CompositeLayer {
                    path: None,
                    solid_rgba: Some([
                        (upper.color.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (upper.color.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (upper.color.b.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (upper.color.a.clamp(0.0, 1.0) * 255.0).round() as u8,
                    ]),
                    time: 0.0,
                    extra_vf: None,
                    scale: us as f32,
                    offset_x: ux as f32,
                    offset_y: uy as f32,
                });
            } else if let Some(uasset) = upper.asset_id.and_then(|id| self.project.asset(id)) {
                let upath = std::path::PathBuf::from(uasset.url());
                if upath.exists() {
                    let uhdr = crate::engine::probe::is_hdr_cached(&upath);
                    overlays.push(CompositeLayer {
                        path: Some(upath),
                        solid_rgba: None,
                        time: self.source_time_at(upper, time),
                        extra_vf: Self::preview_vf_for(upper, true, uhdr, project_hdr),
                        scale: us as f32,
                        offset_x: ux as f32,
                        offset_y: uy as f32,
                    });
                }
            }
        }
        let streaming = self.clock.is_playing()
            && self.clock.rate() > 0.0
            && base_clip.kind == ProjectClipKind::Video
            && !base_clip.is_freeze()
            && !base_clip.reversed.unwrap_or(false)
            && overlays.is_empty();
        self.preview_from = Some(key);
        self.frames.request(
            path,
            source,
            fps,
            streaming,
            extra_vf,
            (bs as f32, bx as f32, by as f32),
            overlays,
            transition_blend,
        );
    }

    /// Handles window-level file drops and native file dialog completions.
    fn handle_file_events(&mut self, ui: &mut Ui<'_>) {
        let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
        for path in dropped {
            if path.is_dir() {
                let added = self.import_folder(&path);
                ui.toast(if self.lang.is_zh() {
                    format!("已链接文件夹，导入 {added} 个媒体文件")
                } else {
                    format!("Linked folder ({added} new media file(s))")
                })
                .success();
            } else if path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
                ext.eq_ignore_ascii_case(crate::model::SavedDocument::EXTENSION)
                    || ext.eq_ignore_ascii_case(crate::model::SavedDocument::OLD_EXTENSION)
            }) {
                self.request_workspace_action(ui, WorkspaceAction::Open(path));
            } else {
                self.import(&path);
            }
        }
        if let Some(paths) = ui.file_dialog_result("import_media").map(|s| s.to_vec()) {
            for path in paths {
                self.import(&path);
            }
        }
        if let Some(dir) = ui
            .file_dialog_result("import_folder")
            .and_then(|s| s.first().cloned())
        {
            let added = self.import_folder(&dir);
            ui.toast(if self.lang.is_zh() {
                format!("已导入文件夹，新增 {added} 个媒体文件")
            } else {
                format!("Linked folder ({added} new media file(s))")
            })
            .success();
        }
        if let Some(path) = ui
            .file_dialog_result("open_project")
            .and_then(|s| s.first().cloned())
        {
            self.request_workspace_action(ui, WorkspaceAction::Open(path));
        }
        if let Some(path) = ui
            .file_dialog_result("save_project_as")
            .and_then(|s| s.first().cloned())
        {
            if let Err(error) = self.save_to(path) {
                self.show_save_error(ui, &error);
            }
        }
        if let Some(path) = ui.file_dialog_result(WORKSPACE_SAVE_DIALOG).and_then(|s| s.first().cloned()) {
            if self.pending_workspace_action.is_some() {
                if let Err(error) = self.save_to(path) {
                    self.show_save_error(ui, &error);
                }
            }
        }
        if let Some(path) = ui
            .file_dialog_result("export_video")
            .and_then(|s| s.first().cloned())
        {
            self.start_export(ui, path);
        }
        if let Some(path) = ui
            .file_dialog_result("relink_media")
            .and_then(|s| s.first().cloned())
        {
            if let Some(asset_id) = self.relink_asset.take() {
                let parent = path.parent().map(Path::to_path_buf);
                let new_url = path.to_string_lossy().into_owned();
                let mut relinked = 0usize;
                self.history.mutate(&mut self.project, |project| {
                    if let Some(asset) = project.assets.iter_mut().find(|a| a.id == asset_id) {
                        asset.path = new_url;
                        asset.relative_path = None;
                        relinked += 1;
                    }
                    // Also auto-relink any other missing assets whose file name exists in the same folder (`MD-068`).
                    if let Some(dir) = &parent {
                        for other in &mut project.assets {
                            if other.id == asset_id || Path::new(&other.url()).exists() {
                                continue;
                            }
                            if let Some(fname) = Path::new(&other.path).file_name() {
                                let candidate = dir.join(fname);
                                if candidate.exists() {
                                    other.path = candidate.to_string_lossy().into_owned();
                                    other.relative_path = None;
                                    relinked += 1;
                                }
                            }
                        }
                    }
                });
                self.dirty = true;
                self.preview_from = None;
                self.media_revision = self.media_revision.wrapping_add(1);
                self.frame_revision = self.frame_revision.wrapping_add(1);
                ui.toast(format!(
                    "{} ({relinked})",
                    self.lang.t("已重新链接离线素材", "Relinked offline media")
                ))
                .success();
            }
        }
        if let Some(path) = ui
            .file_dialog_result("load_lut")
            .and_then(|s| s.first().cloned())
        {
            let valid_cube = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("cube"))
                && std::fs::read_to_string(&path)
                    .map(|s| s.contains("LUT_3D_SIZE") || s.contains("LUT_1D_SIZE"))
                    .unwrap_or(false);
            if !valid_cube {
                ui.toast(self.lang.t("所选文件不是有效的 .cube LUT", "Selected file is not a valid .cube LUT"))
                    .danger();
            } else if !self.selection.is_empty() {
                let lut_str = path.to_string_lossy().into_owned();
                let targets = crate::model::edit::linked_unlocked(&self.project, &self.selection);
                self.history.mutate(&mut self.project, |project| {
                    for cid in &targets {
                        if let Some(clip) = project.clip_mut(*cid)
                            && matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image)
                        {
                            let g = clip
                                .grade
                                .get_or_insert_with(crate::model::ColorGrade::default);
                            g.look = Some(lut_str.clone());
                            if g.look_intensity <= 0.0 {
                                g.look_intensity = 1.0;
                            }
                        }
                    }
                });
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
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
                .filter("Editroom Project", &["room", "cutplay"]),
        );
    }

    fn request_save_as_dialog(&self, ui: &mut Ui<'_>) {
        self.request_project_save_dialog(ui, "save_project_as");
    }

    fn request_project_save_dialog(&self, ui: &mut Ui<'_>, key: &str) {
        ui.show_file_dialog(
            key,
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

    fn start_export(&mut self, ui: &mut Ui<'_>, output: PathBuf) {
        self.commit_caption_draft();
        self.history.commit_live(&mut self.project);
        let export_range = if self.export_form.range_only
            && (self.project.in_point.is_some() || self.project.out_point.is_some())
        {
            Some(self.project.play_range())
        } else {
            Some((0.0, self.project.duration()))
        };

        if self.export_form.format == ExportFormat::Fcpxml {
            if self.project.clips.is_empty() {
                ui.toast(self.lang.t("时间轴为空，无法导出 FCPXML", "There's nothing on the timeline."))
                    .danger();
                return;
            }
            match crate::engine::fcpxml::write(&self.project, &output) {
                Ok(()) => {
                    ui.toast(format!(
                        "{}: {}",
                        self.lang.t("FCPXML 导出完成", "FCPXML exported"),
                        output
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ))
                    .success();
                }
                Err(err) => {
                    ui.toast(format!(
                        "{}: {err}",
                        self.lang.t("FCPXML 导出失败", "FCPXML export failed")
                    ))
                    .danger();
                }
            }
            return;
        }
        let state = Arc::new(Mutex::new(ExportState {
            fraction: 0.0,
            done: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));

        if self.export_form.format == ExportFormat::Wav {
            let any_solo = self.project.any_solo();
            let has_audio = self.project.clips.iter().any(|c| {
                (c.kind == ProjectClipKind::Audio
                    && self
                        .project
                        .track(c.track_id)
                        .is_none_or(|t| t.is_audible(any_solo)))
                    || (c.kind == ProjectClipKind::Video
                        && !c.is_freeze()
                        && !crate::model::edit::video_audio_separated(&self.project, c)
                        && c.asset_id
                            .and_then(|id| self.project.asset(id))
                            .is_some_and(|a| a.has_audio)
                        && !any_solo
                        && self
                            .project
                            .track(c.track_id)
                            .is_none_or(|t| !t.hidden && !t.muted))
            });
            if !has_audio {
                ui.toast(self.lang.t(
                    "时间轴上没有可导出的音频片段",
                    "There's no audio on the timeline.",
                ))
                .danger();
                return;
            }
            let project = self.project.clone();
            let loudness = self.export_form.loudness_target();
            let shared = state.clone();
            let cancel_flag = cancel.clone();
            std::thread::spawn(move || {
                let res = crate::engine::export::export_wav_cancellable(
                    &project,
                    &output,
                    export_range,
                    loudness,
                    &cancel_flag,
                    |fraction| {
                        if let Ok(mut guard) = shared.lock() {
                            guard.fraction = fraction.clamp(0.0, 1.0) as f32;
                        }
                    },
                );
                let lufs = if res.is_ok() && loudness.is_some() {
                    crate::engine::measure_loudness(&output).ok().map(|m| m.lufs)
                } else {
                    None
                };
                if let Ok(mut guard) = shared.lock() {
                    guard.fraction = 1.0;
                    guard.done = Some(res.map(|()| (output, lufs)).map_err(|e| e.to_string()));
                }
            });
            self.export_job = Some(ExportJob {
                progress: state,
                cancel,
            });
            return;
        }

        // Queue additional aspect ratios for batch multi-aspect export (`A4`).
        self.export_queue.clear();
        let stem = output
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "export".to_owned());
        let parent = output.parent().map(Path::to_path_buf).unwrap_or_default();
        for (enabled, shape, suffix) in [
            (self.export_form.batch_vertical, crate::engine::Shape::Vertical, "_9x16.mp4"),
            (self.export_form.batch_square, crate::engine::Shape::Square, "_1x1.mp4"),
            (self.export_form.batch_portrait, crate::engine::Shape::Portrait, "_4x5.mp4"),
        ] {
            if enabled && shape != self.export_form.shape {
                self.export_queue.push((shape, parent.join(format!("{stem}{suffix}"))));
            }
        }
        self.launch_mp4_export(ui, output, self.export_form.shape, export_range);
    }

    fn launch_mp4_export(
        &mut self,
        ui: &mut Ui<'_>,
        output: PathBuf,
        shape: crate::engine::Shape,
        export_range: Option<(f64, f64)>,
    ) {
        let state = Arc::new(Mutex::new(ExportState {
            fraction: 0.0,
            done: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut settings = crate::engine::Settings::for_project(&self.project, &output);
        settings.range = export_range;
        settings.codec = self.export_form.codec;
        settings.shape = shape;
        settings.reframe = (self.export_form.reframe_x, self.export_form.reframe_y);
        let (w, h) = settings.shape.size(
            self.project.width,
            self.project.height,
            self.export_form.height_limit,
        );
        settings.width = w;
        settings.height = h;
        settings.quality = self.export_form.quality;
        settings.include_audio = self.export_form.include_audio;
        settings.loudness = if self.export_form.include_audio {
            self.export_form.loudness_target()
        } else {
            None
        };
        settings.captions = self.export_form.captions;

        let mut plan = match crate::engine::plan(&self.project, &settings) {
            Ok(plan) => plan,
            Err(err) => {
                ui.toast(format!(
                    "{}: {err}",
                    self.lang.t("无法开始导出", "Cannot start export")
                ))
                .danger();
                return;
            }
        };
        if self.export_form.nvenc {
            crate::engine::export::enable_nvenc(&mut plan);
        }
        let shared = state.clone();
        let cancel_flag = cancel.clone();
        let measure_lufs = settings.loudness.is_some();
        std::thread::spawn(move || {
            let result = crate::engine::export::run_cancellable(&plan, &cancel_flag, |fraction| {
                if let Ok(mut guard) = shared.lock() {
                    guard.fraction = fraction.clamp(0.0, 1.0) as f32;
                }
            });
            let lufs = if result.is_ok() && measure_lufs {
                crate::engine::measure_loudness(&plan.output).ok().map(|m| m.lufs)
            } else {
                None
            };
            if let Ok(mut guard) = shared.lock() {
                guard.fraction = 1.0;
                guard.done = Some(match result {
                    Ok(()) => Ok((plan.output, lufs)),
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
                    let Some(asset) = self.project.clip(clip_id)
                        .and_then(|clip| clip.asset_id)
                        .and_then(|id| self.project.asset(id))
                    else {
                        return;
                    };
                    let key = (asset.id, PathBuf::from(asset.url()));
                    self.history.mutate(&mut self.project, |project| {
                        if let Some(c) = project.clip_mut(clip_id) {
                            c.captioned = Some(true);
                        }
                        if project.captions.is_none() {
                            project.captions = Some(crate::model::CaptionTrack::default());
                        }
                    });
                    // Keep the words available even when both transcript cache locations are read-only.
                    self.captions.transcripts.insert(key, transcript);
                    self.captions.sources.clear();
                    self.fill_captions();
                    self.dirty = true;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                    ui.toast(format!(
                        "{} ({word_count} {})",
                        self.lang.t("语音字幕生成完成", "Captions generated"),
                        self.lang.t("词", "words")
                    ))
                    .success();
                    if let Some(next_id) = self.transcribe_queue.pop() {
                        self.start_transcribe(next_id);
                    }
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
                Ok((path, lufs)) => {
                    self.export_form.last_output = Some(path.clone());
                    self.export_form.last_lufs = lufs;
                    let fname = path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let msg = if let Some(l) = lufs {
                        format!(
                            "{}: {} ({:.1} LUFS)",
                            self.lang.t("导出完成", "Export complete"),
                            fname,
                            l
                        )
                    } else {
                        format!("{}: {}", self.lang.t("导出完成", "Export complete"), fname)
                    };
                    ui.toast(msg).success();
                    if let Some((next_shape, next_path)) = self.export_queue.pop() {
                        let export_range = if self.export_form.range_only
                            && (self.project.in_point.is_some() || self.project.out_point.is_some())
                        {
                            Some(self.project.play_range())
                        } else {
                            Some((0.0, self.project.duration()))
                        };
                        self.launch_mp4_export(ui, next_path, next_shape, export_range);
                    } else if self.settings.auto_reveal_export {
                        crate::settings::reveal_in_folder(&path);
                    }
                }
                Err(err) => {
                    if err.contains("cancelled") {
                        ui.toast(self.lang.t("已取消导出", "Export cancelled"));
                    } else {
                        ui.toast(format!(
                            "{}: {err}",
                            self.lang.t("导出失败", "Export failed")
                        ))
                        .danger();
                    }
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
        // Do not let timeline shortcuts bleed through while a modal dialog or inline TC editor is active.
        if self.tc_editing
            || ui.is_dialog_open(EXPORT_DIALOG)
            || ui.is_dialog_open(MAGIC_DIALOG)
            || ui.is_dialog_open(SETTINGS_DIALOG)
            || ui.is_dialog_open(CLIP_MENU_DIALOG)
            || ui.is_dialog_open(MARKER_DIALOG)
            || ui.is_dialog_open(PASTE_ATTRS_DIALOG)
            || ui.is_dialog_open(WORKSPACE_CONFIRM_DIALOG)
        {
            return;
        }
        // Playback
        if ui.key_pressed(Key::Space) {
            self.clock.toggle();
        }
        if ui.key_pressed(Key::Left) {
            if ui.input().shift {
                let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), false);
                self.clock.seek(t);
            } else {
                self.clock.step(-1);
                self.audio.scrub_burst(&self.project, self.clock.time());
            }
        }
        if ui.key_pressed(Key::Right) {
            if ui.input().shift {
                let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), true);
                self.clock.seek(t);
            } else {
                self.clock.step(1);
                self.audio.scrub_burst(&self.project, self.clock.time());
            }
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
            self.save_from_ui(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('o')) {
            self.request_open_dialog(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('i')) {
            self.request_import_dialog(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('e')) {
            if self.viewer_only {
                self.viewer_only = false;
                ui.set_window_maximized(false);
            }
            ui.open_dialog(EXPORT_DIALOG);
        }
        if ui.shortcut_pressed(Shortcut::command('l')) {
            self.clock.looped = !self.clock.looped;
        }
        if ui.shortcut_pressed(Shortcut::command(',')) {
            if self.viewer_only {
                self.viewer_only = false;
                ui.set_window_maximized(false);
            }
            ui.open_dialog(SETTINGS_DIALOG);
        }
        if ui.shortcut_pressed(Shortcut::command('0')) {
            self.seconds_visible = (self.project.duration() as f32 * 1.15).clamp(10.0, 600.0);
            self.scroll_offset = 0.0;
        }
        if ui.shortcut_pressed(Shortcut::command('[').shift()) && self.tabs.len() > 1 {
            let prev = if self.active_tab == 0 { self.tabs.len() - 1 } else { self.active_tab - 1 };
            self.switch_tab(prev);
        }
        if ui.shortcut_pressed(Shortcut::command(']').shift()) && self.tabs.len() > 1 {
            let next = (self.active_tab + 1) % self.tabs.len();
            self.switch_tab(next);
        }
        if ui.shortcut_pressed(Shortcut::command('t')) {
            self.new_tab();
        }
        if ui.shortcut_pressed(Shortcut::command('w')) {
            self.request_workspace_action(ui, WorkspaceAction::CloseTab(self.active_tab));
            return;
        }
        if ui.shortcut_pressed(Shortcut::command('n')) {
            self.request_workspace_action(ui, WorkspaceAction::New);
            return;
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
            self.detach_selected_audio(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('c').alt()) {
            self.copied_attrs = self.active_clip().cloned();
            ui.toast(self.lang.t("已复制片段属性", "Copied clip properties"));
        } else if ui.shortcut_pressed(Shortcut::command('c').shift()) {
            let clip = self.active_clip().cloned();
            self.copied_grade = clip.as_ref().and_then(|c| c.grade.clone());
            self.copied_hsl = clip.as_ref().and_then(|c| c.hue_saturation.clone());
            self.copied_levels = clip.as_ref().and_then(|c| c.levels);
            self.copied_attrs = clip;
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
        if ui.shortcut_pressed(Shortcut::command('v').alt()) {
            if self.copied_attrs.is_some() {
                ui.open_dialog(PASTE_ATTRS_DIALOG);
            }
        } else if ui.shortcut_pressed(Shortcut::command('v').shift()) {
            if self.copied_grade.is_some() || self.copied_hsl.is_some() || self.copied_levels.is_some() {
                let grade = self.copied_grade.clone();
                let hsl = self.copied_hsl.clone();
                let levels = self.copied_levels;
                let targets = crate::model::edit::linked_unlocked(&self.project, &self.selection);
                self.history.mutate(&mut self.project, |project| {
                    for id in &targets {
                        if let Some(clip) = project.clip_mut(*id)
                            && matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image)
                        {
                            if let Some(g) = &grade {
                                clip.grade = Some(g.clone());
                            }
                            if let Some(h) = &hsl {
                                clip.hue_saturation = Some(h.clone());
                            }
                            if let Some(l) = levels {
                                clip.levels = Some(l);
                            }
                        }
                    }
                });
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
        } else if ui.shortcut_pressed(Shortcut::command('v')) && !self.copied_clips.is_empty() {
            let at = self.clock.time();
            let copies = self.copied_clips.clone();
            let (created, end_t) = self.history.mutate(&mut self.project, |project| {
                crate::model::edit::paste_clips(project, &copies, at)
            });
            if !created.is_empty() {
                self.selection = created;
                self.clock.seek(end_t);
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
        }
        if ui.shortcut_pressed(Shortcut::new('f').alt()) {
            let at = self.clock.time();
            let target = self.selection.iter().copied().find(|&id| {
                self.project.clip(id).is_some_and(|c| {
                    c.kind == ProjectClipKind::Video
                        && !c.is_freeze()
                        && !self.project.is_locked(c.track_id)
                        && at >= c.start
                        && at <= c.end()
                })
            });
            if let Some(id) = target {
                if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::freeze_frame(project, id, at, 2.0)
                }) {
                    self.selection = vec![fid];
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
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
            self.selection = self
                .project
                .clips
                .iter()
                .filter(|c| !self.project.is_locked(c.track_id))
                .map(|c| c.id)
                .collect();
        }
        if ui.key_pressed(Key::Escape) {
            if self.viewer_only {
                self.viewer_only = false;
                ui.set_window_maximized(false);
            } else {
                self.selection.clear();
                self.selected_caption = None;
                self.tool_cut = false;
            }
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
                    self.search.clear();
                    self.collapsed_folders.clear();
                    self.media_selection = Some(aid);
                }
            } else if ui.shortcut_pressed(Shortcut::new('f')) {
                self.viewer_only = !self.viewer_only;
                ui.set_window_maximized(self.viewer_only);
            }
            let k_head = self.settings.key_for("ripple_head", 'q');
            let k_tail = self.settings.key_for("ripple_tail", 'w');
            let head_trim = ui.shortcut_pressed(Shortcut::new(k_head));
            if head_trim || ui.shortcut_pressed(Shortcut::new(k_tail)) {
                let range = crate::model::edit::ripple_trim_range(
                    &self.project, &self.selection, self.clock.time(), head_trim,
                );
                if let Some((from, to, tracks)) = range {
                    self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::ripple_remove(project, from, to, &tracks);
                    });
                    self.selection.retain(|id| self.project.clip(*id).is_some());
                    if head_trim {
                        self.clock.seek(from);
                    }
                    self.dirty = true;
                    self.preview_from = None;
                }
            }
            if ui.shortcut_pressed(Shortcut::new('j')) {
                self.clock.shuttle_reverse();
            }
            if ui.shortcut_pressed(Shortcut::new('k')) {
                self.clock.pause();
            }
            if ui.shortcut_pressed(Shortcut::new('l')) {
                self.clock.shuttle_forward();
            }
            let k_sel = self.settings.key_for("select_tool", 'v');
            let k_cut = self.settings.key_for("cut_tool", 'c');
            let k_snap = self.settings.key_for("snap", 's');
            let k_sticky = self.settings.key_for("sticky", 'r');
            let k_in = self.settings.key_for("in_point", 'i');
            let k_out = self.settings.key_for("out_point", 'o');
            let k_marker = self.settings.key_for("marker", 'm');
            if ui.shortcut_pressed(Shortcut::new(k_sel)) || ui.shortcut_pressed(Shortcut::new('a')) {
                self.tool_cut = false;
            }
            if ui.shortcut_pressed(Shortcut::new(k_cut)) {
                self.tool_cut = true;
            }
            if ui.shortcut_pressed(Shortcut::new('s').shift()) {
                self.skimming = !self.skimming;
            } else if ui.shortcut_pressed(Shortcut::new(k_snap)) {
                self.snapping = !self.snapping;
            }
            if ui.shortcut_pressed(Shortcut::new(k_sticky)) {
                self.sticky = !self.sticky;
            }
            if ui.shortcut_pressed(Shortcut::new(k_in)) {
                let t = self.project.snap_frame(self.clock.time());
                self.history.mutate(&mut self.project, |project| {
                    project.in_point = Some(t);
                    if project.out_point.is_some_and(|o| o <= t) {
                        project.out_point = None;
                    }
                });
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new(k_out)) {
                let t = self.project.snap_frame(self.clock.time());
                self.history.mutate(&mut self.project, |project| {
                    project.out_point = Some(t);
                    if project.in_point.is_some_and(|i| i >= t) {
                        project.in_point = None;
                    }
                });
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new('x').shift()) {
                self.history.mutate(&mut self.project, |project| {
                    project.in_point = None;
                    project.out_point = None;
                });
                self.dirty = true;
            }
            if ui.shortcut_pressed(Shortcut::new(k_marker)) {
                let time = self.project.snap_frame(self.clock.time());
                let frame_tol = 0.6 / self.project.fps.max(1.0);
                if let Some(existing) = self
                    .project
                    .marker_list()
                    .iter()
                    .find(|m| (m.time - time).abs() <= frame_tol)
                    .map(|m| m.id)
                {
                    self.editing_marker = Some(existing);
                    ui.open_dialog(MARKER_DIALOG);
                } else {
                    self.history.mutate(&mut self.project, |project| {
                        let count = project.markers.as_ref().map_or(0, Vec::len) + 1;
                        project
                            .markers
                            .get_or_insert_with(Vec::new)
                            .push(crate::model::Marker {
                                id: Uuid::new(),
                                time,
                                name: format!("Marker {count}"),
                                tint: crate::model::MarkerTint::default(),
                            });
                    });
                    self.dirty = true;
                }
            }
            if ui.shortcut_pressed(Shortcut::new('=')) {
                self.zoom_timeline_anchored(0.8);
            }
            if ui.shortcut_pressed(Shortcut::new('-')) {
                self.zoom_timeline_anchored(1.25);
            }
            if ui.shortcut_pressed(Shortcut::new('0'))
                || ui.shortcut_pressed(Shortcut::new('z').shift())
                || ui.shortcut_pressed(Shortcut::new('\\'))
            {
                self.seconds_visible = (self.project.duration() as f32 * 1.15).clamp(10.0, 600.0);
                self.scroll_offset = 0.0;
            }
        }
    }

    fn zoom_timeline_anchored(&mut self, factor: f32) {
        let old_vis = self.seconds_visible.max(0.1);
        let new_vis = (old_vis * factor).clamp(2.0, 600.0);
        let ph = self.clock.time() as f32;
        if ph >= self.scroll_offset && ph <= self.scroll_offset + old_vis {
            let frac = ((ph - self.scroll_offset) / old_vis).clamp(0.0, 1.0);
            self.scroll_offset = (ph - frac * new_vis).max(0.0);
        }
        self.seconds_visible = new_vis;
    }

    fn compute_luma_histogram(frame: &crate::engine::Rgba) -> [f32; 64] {
        let mut counts = [0u32; 64];
        let step = ((frame.width.saturating_mul(frame.height) / 16_000).max(1) as usize) * 4;
        let mut i = 0usize;
        let px = &frame.pixels;
        while i + 3 < px.len() {
            let r = px[i] as f32;
            let g = px[i + 1] as f32;
            let b = px[i + 2] as f32;
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 255.0);
            let bin = ((luma / 256.0) * 64.0).floor().clamp(0.0, 63.0) as usize;
            counts[bin] += 1;
            i += step;
        }
        let max_c = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
        let mut out = [0.0f32; 64];
        for (o, &c) in out.iter_mut().zip(counts.iter()) {
            *o = (c as f32 / max_c).clamp(0.0, 1.0);
        }
        out
    }

    fn aspect_ratio_label(w: i64, h: i64) -> String {
        if w <= 0 || h <= 0 {
            return "16:9".to_owned();
        }
        let r = w as f64 / h as f64;
        if (r - 16.0 / 9.0).abs() < 0.03 {
            "16:9".to_owned()
        } else if (r - 9.0 / 16.0).abs() < 0.03 {
            "9:16".to_owned()
        } else if (r - 3.0 / 4.0).abs() < 0.03 {
            "3:4".to_owned()
        } else if (r - 4.0 / 3.0).abs() < 0.03 {
            "4:3".to_owned()
        } else if (r - 4.0 / 5.0).abs() < 0.03 {
            "4:5".to_owned()
        } else if (r - 1.0).abs() < 0.03 {
            "1:1".to_owned()
        } else {
            format!("{w}×{h}")
        }
    }

    fn handle_transport_action(&mut self, ui: &mut Ui<'_>, action: TransportAction) {
        match action {
            TransportAction::ToStart => {
                let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), false);
                self.clock.seek(t);
            }
            TransportAction::StepBack => self.clock.step(-1),
            TransportAction::PlayPause => self.clock.toggle(),
            TransportAction::StepForward => self.clock.step(1),
            TransportAction::ToEnd => {
                let t = crate::model::edit::jump_to_edit(&self.project, self.clock.time(), true);
                self.clock.seek(t);
            }
            TransportAction::ToggleLoop => self.clock.looped = !self.clock.looped,
            TransportAction::ToggleFit => {
                self.fit_fill = !self.fit_fill;
                self.viewer_zoom = 1.0;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            TransportAction::SetZoom(z) => {
                if z == 0.0 {
                    self.fit_fill = false;
                    self.viewer_zoom = 1.0;
                } else if z < 0.0 {
                    self.fit_fill = true;
                    self.viewer_zoom = 1.0;
                } else {
                    self.fit_fill = false;
                    self.viewer_zoom = z.clamp(0.25, 4.0);
                }
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            TransportAction::SeekTime(secs) => {
                let dur = self.project.duration().max(0.0);
                self.clock.seek(secs.clamp(0.0, dur));
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            TransportAction::SetAspect(w, h) => {
                self.history.mutate(&mut self.project, |project| {
                    project.width = w;
                    project.height = h;
                    project.settings_locked = true;
                });
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
                let ratio = Self::aspect_ratio_label(w, h);
                ui.toast(if self.lang.is_zh() {
                    format!("画幅比例已切换为 {ratio} ({w}×{h})")
                } else {
                    format!("Aspect ratio set to {ratio} ({w}×{h})")
                })
                .success();
            }
            TransportAction::ToggleFullScreen => {
                self.viewer_only = !self.viewer_only;
                ui.set_window_maximized(self.viewer_only);
            }
        }
    }

    fn handle_library_action(&mut self, ui: &mut Ui<'_>, action: LibraryAction) {
        match action {
            LibraryAction::Import => self.request_import_dialog(ui),
            LibraryAction::ImportFolder => {
                ui.show_file_dialog(
                    "import_folder",
                    FileDialog::open_folder().title(self.lang.t("选择媒体文件夹", "Choose Media Folder")),
                );
            }
            LibraryAction::ToggleFolder(path) => {
                if !self.collapsed_folders.remove(&path) {
                    self.collapsed_folders.insert(path);
                }
            }
            LibraryAction::RefreshFolder(path) => {
                let added = self.import_folder(Path::new(&path));
                ui.toast(if self.lang.is_zh() {
                    format!("刷新完成，新增 {added} 个媒体文件")
                } else {
                    format!("Rescanned folder ({added} new file(s))")
                });
            }
            LibraryAction::RemoveFolder(path) => {
                self.history.mutate(&mut self.project, |project| {
                    if let Some(folders) = project.folders.as_mut() {
                        folders.retain(|f| f.path != path);
                    }
                });
                self.collapsed_folders.remove(&path);
                self.dirty = true;
            }
            LibraryAction::ToggleView => {
                self.library_grid = !self.library_grid;
                self.settings.library_grid = self.library_grid;
                self.settings.save();
            }
            LibraryAction::AddText => {
                let time = self.project.snap_frame(self.clock.time());
                let clip_id = self.history.mutate(&mut self.project, |project| {
                    let track = crate::model::edit::free_or_new_track(
                        project, crate::model::clip::TrackKind::Video, time, 5.0,
                    );
                    let mut clip = ProjectClip::new(track, ProjectClipKind::Text, time, 5.0);
                    clip.text.string = "Title".to_owned();
                    let id = clip.id;
                    project.clips.push(clip);
                    id
                });
                self.selection = vec![clip_id];
                self.dirty = true;
            }
            LibraryAction::AddSolid => {
                let time = self.project.snap_frame(self.clock.time());
                let clip_id = self.history.mutate(&mut self.project, |project| {
                    let track = crate::model::edit::free_or_new_track(
                        project, crate::model::clip::TrackKind::Video, time, 5.0,
                    );
                    let mut clip = ProjectClip::new(track, ProjectClipKind::Solid, time, 5.0);
                    clip.color = crate::model::Rgba { r: 0.12, g: 0.14, b: 0.18, a: 1.0 };
                    let id = clip.id;
                    project.clips.push(clip);
                    id
                });
                self.selection = vec![clip_id];
                self.dirty = true;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            LibraryAction::Select(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    self.media_selection = Some(asset.id);
                    self.media_multi.clear();
                    self.selection.clear();
                }
            }
            LibraryAction::ToggleSelect(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    let id = asset.id;
                    if let Some(prev) = self.media_selection {
                        if prev != id && !self.media_multi.contains(&prev) {
                            self.media_multi.push(prev);
                        }
                    }
                    if let Some(pos) = self.media_multi.iter().position(|&x| x == id) {
                        self.media_multi.remove(pos);
                        if self.media_selection == Some(id) {
                            self.media_selection = self.media_multi.last().copied();
                        }
                    } else {
                        self.media_multi.push(id);
                        self.media_selection = Some(id);
                    }
                    self.selection.clear();
                }
            }
            LibraryAction::RangeSelect(idx) => {
                let anchor_idx = self
                    .media_selection
                    .and_then(|aid| self.project.assets.iter().position(|a| a.id == aid))
                    .unwrap_or(idx);
                let (lo, hi) = if anchor_idx <= idx {
                    (anchor_idx, idx)
                } else {
                    (idx, anchor_idx)
                };
                self.media_multi = self.project.assets[lo..=hi].iter().map(|a| a.id).collect();
                if let Some(asset) = self.project.assets.get(idx) {
                    self.media_selection = Some(asset.id);
                }
                self.selection.clear();
            }
            LibraryAction::MatchSequence(idx) => {
                if let Some(asset) = self.project.assets.get(idx).cloned() {
                    if asset.width > 0 && asset.height > 0 {
                        let fps = if asset.fps > 1.0 { asset.fps } else { self.project.fps };
                        self.history.mutate(&mut self.project, |project| {
                            project.width = asset.width;
                            project.height = asset.height;
                            project.fps = fps;
                            project.settings_locked = true;
                        });
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                        ui.toast(if self.lang.is_zh() {
                            format!("序列已匹配为 {}×{} · {:.2} fps", asset.width, asset.height, fps)
                        } else {
                            format!("Sequence matched to {}×{} · {:.2} fps", asset.width, asset.height, fps)
                        })
                        .success();
                    }
                }
            }
            LibraryAction::RevealInExplorer(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    crate::settings::reveal_in_folder(Path::new(asset.url()));
                }
            }
            LibraryAction::ReloadAsset(idx) => {
                if let Some(asset) = self.project.assets.get(idx).cloned() {
                    let path = PathBuf::from(asset.url());
                    if let Ok(info) = crate::engine::probe::probe(&path) {
                        self.history.mutate(&mut self.project, |project| {
                            if let Some(a) = project.assets.iter_mut().find(|a| a.id == asset.id) {
                                a.duration = info.duration;
                                a.width = info.width;
                                a.height = info.height;
                                a.fps = info.fps;
                                a.has_audio = info.has_audio;
                            }
                        });
                        self.dirty = true;
                        self.preview_from = None;
                        self.media_revision = self.media_revision.wrapping_add(1);
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                        ui.toast(self.lang.t("已重新加载媒体元数据", "Reloaded media metadata"))
                            .success();
                    }
                }
            }
            LibraryAction::StartDrag(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    self.media_selection = Some(asset.id);
                    self.library_drag_asset = Some(asset.id);
                }
            }
            LibraryAction::DeleteAsset(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    let aid = asset.id;
                    self.delete_asset(aid);
                }
            }
            LibraryAction::RelinkAsset(idx) => {
                if let Some(asset) = self.project.assets.get(idx) {
                    self.relink_asset = Some(asset.id);
                    ui.show_file_dialog(
                        "relink_media",
                        FileDialog::open_file()
                            .title(self.lang.t("重新链接媒体文件", "Locate Missing Media"))
                            .filter(
                                "Media Files",
                                &["mp4", "mov", "mkv", "webm", "wav", "mp3", "m4a", "png", "jpg", "jpeg"],
                            ),
                    );
                }
            }
            LibraryAction::AddToTimeline(idx) => {
                let Some(asset) = self.project.assets.get(idx).cloned() else {
                    return;
                };
                let start = self.clock.time();
                self.selection = self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::insert_asset(project, &asset, start)
                });
                self.media_selection = Some(asset.id);
                self.dirty = true;
                self.preview_from = None;
            }
        }
    }

    fn handle_dialog_action(&mut self, ui: &mut Ui<'_>, action: DialogAction) {
        match action {
            DialogAction::ChooseExportPath => self.request_export_dialog(ui),
            DialogAction::RevealLastExport => {
                if let Some(path) = &self.export_form.last_output {
                    crate::settings::reveal_in_folder(path);
                }
            }
            DialogAction::MagicPreview => {
                let prompt = self.magic_form.prompt.trim().to_owned();
                if self.magic_form.backend != crate::ui::dialogs::MagicBackend::Local
                    && let Some(cfg) = self.settings.llm_config()
                {
                    self.start_magic_llm(cfg, prompt, false);
                } else {
                    let plan = crate::magic::plan(&prompt, &self.project);
                    self.apply_magic_plan_preview(&plan);
                }
            }
            DialogAction::MagicApply => {
                let prompt = self.magic_form.prompt.trim().to_owned();
                let backend = self.magic_form.backend;
                let llm_cfg = self.settings.llm_config();
                if !prompt.is_empty() && self.magic_form.history.last() != Some(&prompt) {
                    self.magic_form.history.push(prompt.clone());
                    let hist = self.project.magic_history.get_or_insert_with(Vec::new);
                    if hist.last().map(|s| s.text.as_str()) != Some(prompt.as_str()) {
                        hist.push(crate::model::MagicEntry {
                            text: prompt.clone(),
                            tab: backend.tab_key().to_owned(),
                            date: 0.0,
                        });
                    }
                }
                match backend {
                    crate::ui::dialogs::MagicBackend::Claude => {
                        if self.magic_form.cli_claude_ready && self.mcp_server.is_some() {
                            self.start_magic_cli(backend, prompt);
                        } else if let Some(cfg) = llm_cfg {
                            self.start_magic_agent(cfg, prompt);
                        } else {
                            self.run_local_magic_prompt(ui, &prompt);
                        }
                    }
                    crate::ui::dialogs::MagicBackend::ChatGpt => {
                        if self.magic_form.cli_codex_ready && self.mcp_server.is_some() {
                            self.start_magic_cli(backend, prompt);
                        } else if let Some(cfg) = llm_cfg {
                            self.start_magic_agent(cfg, prompt);
                        } else {
                            self.run_local_magic_prompt(ui, &prompt);
                        }
                    }
                    crate::ui::dialogs::MagicBackend::Local => {
                        self.run_local_magic_prompt(ui, &prompt);
                    }
                }
            }
            DialogAction::MagicAutoEdit => {
                let summary = self.history.mutate(&mut self.project, |project| {
                    crate::magic::auto_edit::build_montage(project)
                });
                match summary {
                    Some(info) => {
                        self.clock.seek(0.0);
                        self.selection.clear();
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                        self.media_revision = self.media_revision.wrapping_add(1);
                        if self.settings.show_magic_at_work {
                            let swarm_targets: Vec<(String, f32)> = self
                                .project
                                .clips
                                .iter()
                                .take(4)
                                .map(|c| (self.track_name(c.track_id), (c.start + c.duration * 0.5) as f32))
                                .collect();
                            let base_lbl = self.magic_form.backend.label();
                            for (slot, (tr, at_t)) in swarm_targets.into_iter().enumerate() {
                                let (c_col, t_col) = if slot == 0 {
                                    self.magic_form.backend.cursor_colors()
                                } else {
                                    Self::multi_cursor_palette(slot)
                                };
                                let key = format!("magic-auto-{slot}");
                                let badge = if slot == 0 {
                                    base_lbl.to_owned()
                                } else {
                                    format!("{base_lbl} #{}", slot + 1)
                                };
                                self.aim_ai_cursor_ex(
                                    &key,
                                    &badge,
                                    c_col,
                                    t_col,
                                    tr,
                                    at_t,
                                    0.38 + (slot % 3) as f32 * 0.18,
                                    4500,
                                );
                            }
                        }
                        let msg = if self.lang.is_zh() {
                            format!(
                                "自动成片完成：{} 个画面镜头 · {:.1}s（Ctrl+Z 可撤销）",
                                info.visual_clips, info.total_duration
                            )
                        } else {
                            format!(
                                "Auto montage built: {} shots · {:.1}s (Ctrl+Z to undo)",
                                info.visual_clips, info.total_duration
                            )
                        };
                        self.magic_form.status = msg.clone();
                        ui.toast(msg).success();
                    }
                    None => {
                        let msg = self.lang.t(
                            "媒体库中没有视频或图片素材，无法自动成片",
                            "Import video or photo assets first to build an auto montage.",
                        );
                        self.magic_form.status = msg.to_owned();
                        ui.toast(msg).warning();
                    }
                }
            }
            DialogAction::ThemeChanged(theme) => {
                self.theme = theme;
                self.settings.set_theme(theme);
                self.settings.save();
            }
            DialogAction::LangChanged(lang) => {
                self.lang = lang;
                self.settings.set_lang(lang);
                self.settings.save();
            }
            DialogAction::SettingsSaved => {
                self.settings.save();
                if self.settings.mcp_enabled {
                    self.start_live_mcp();
                } else {
                    self.mcp_server = None;
                }
            }
            DialogAction::CopyMcpHttpConfig => {
                let url = self
                    .mcp_server
                    .as_ref()
                    .map(|s| format!("http://{}/mcp", s.addr))
                    .unwrap_or_else(|| "http://127.0.0.1:47920/mcp".to_owned());
                let json = format!(
                    "{{\n  \"mcpServers\": {{\n    \"editroom\": {{\n      \"url\": \"{url}\"\n    }}\n  }}\n}}"
                );
                if crate::settings::copy_to_clipboard(&json) {
                    ui.toast(self.lang.t(
                        "已复制 Streamable HTTP MCP 配置",
                        "Copied HTTP MCP config JSON",
                    ))
                    .success();
                } else {
                    ui.toast(self.lang.t("复制剪贴板失败", "Failed to copy to clipboard"))
                        .danger();
                }
            }
            DialogAction::CopyMcpStdioConfig => {
                let exe = std::env::current_exe()
                    .map(|p| p.display().to_string().replace('\\', "\\\\"))
                    .unwrap_or_else(|_| "editroom.exe".to_owned());
                let json = format!(
                    "{{\n  \"mcpServers\": {{\n    \"editroom\": {{\n      \"command\": \"{exe}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}"
                );
                if crate::settings::copy_to_clipboard(&json) {
                    ui.toast(self.lang.t(
                        "已复制 Stdio MCP 配置",
                        "Copied Stdio MCP config JSON",
                    ))
                    .success();
                } else {
                    ui.toast(self.lang.t("复制剪贴板失败", "Failed to copy to clipboard"))
                        .danger();
                }
            }
            DialogAction::OpenRecent(path) => {
                self.request_workspace_action(ui, WorkspaceAction::Open(path));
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
                self.detach_selected_audio(ui);
            }
            DialogAction::ClipFreeze => {
                let at = self.clock.time();
                let target = self.selection.iter().copied().find(|&id| {
                    self.project.clip(id).is_some_and(|c| {
                        c.kind == ProjectClipKind::Video
                            && !c.is_freeze()
                            && !self.project.is_locked(c.track_id)
                            && at >= c.start
                            && at <= c.end()
                    })
                });
                if let Some(id) = target {
                    if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::freeze_frame(project, id, at, 2.0)
                    }) {
                        self.selection = vec![fid];
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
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
                self.copied_attrs = self.active_clip().cloned();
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
        self.commit_caption_draft();
        WorkspaceTab {
            recovery_id: self.recovery_id,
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
            scroll_y: self.scroll_y,
            row_height: self.row_height,
        }
    }

    fn restore_tab(&mut self, tab: WorkspaceTab) {
        self.recovery_id = tab.recovery_id;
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
        self.scroll_y = tab.scroll_y;
        self.row_height = tab.row_height;
        self.audio.stop();
        self.reset_caption_selection();
        self.gesture = crate::ui::hit::Gesture::new();
        self.magic_show = None;
        self.drag_ghosts.clear();
        self.snap_guide = None;
        self.drop_track = None;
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
        self.restore_tab(WorkspaceTab::empty());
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
            self.restore_tab(WorkspaceTab::empty());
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
            TimelineAction::ToggleStrip => {
                self.flat_strip = !self.flat_strip;
                self.media_revision = self.media_revision.wrapping_add(1);
            }
            TimelineAction::Split => self.split_at_playhead(),
            TimelineAction::Delete => self.delete_selected(false),
            TimelineAction::ZoomToFit => {
                self.seconds_visible = (self.project.duration() as f32 * 1.15).clamp(10.0, 600.0);
                self.scroll_offset = 0.0;
            }
            TimelineAction::CloseGaps => {
                self.history.mutate(&mut self.project, |project| {
                    crate::model::edit::close_all_gaps(project);
                });
                self.dirty = true;
                self.preview_from = None;
            }
            TimelineAction::ToggleTrackMute(idx) => {
                let vlen = self.project.video_tracks.len();
                self.history.mutate(&mut self.project, |project| {
                    if idx < vlen {
                        project.video_tracks[idx].hidden = !project.video_tracks[idx].hidden;
                    } else if let Some(track) = project.audio_tracks.get_mut(idx - vlen) {
                        track.muted = !track.muted;
                    }
                });
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            TimelineAction::ToggleTrackSolo(idx) => {
                let vlen = self.project.video_tracks.len();
                self.history.mutate(&mut self.project, |project| {
                    if idx >= vlen
                        && let Some(track) = project.audio_tracks.get_mut(idx - vlen)
                    {
                        track.solo = !track.solo;
                    }
                });
                self.dirty = true;
            }
            TimelineAction::ToggleTrackLock(idx) => {
                let vlen = self.project.video_tracks.len();
                self.history.mutate(&mut self.project, |project| {
                    if idx < vlen {
                        project.video_tracks[idx].locked = !project.video_tracks[idx].locked;
                    } else if let Some(track) = project.audio_tracks.get_mut(idx - vlen) {
                        track.locked = !track.locked;
                    }
                });
                self.selection
                    .retain(|id| self.project.clip(*id).is_some_and(|c| !self.project.is_locked(c.track_id)));
                self.dirty = true;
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
            TimelineAction::DeleteTrack(idx) => {
                let vlen = self.project.video_tracks.len();
                let deleted = self.history.mutate(&mut self.project, |project| {
                    if idx < vlen {
                        if project.video_tracks.len() > 1 && !project.video_tracks[idx].locked {
                            let tid = project.video_tracks.remove(idx).id;
                            project.clips.retain(|c| c.track_id != tid);
                            return true;
                        }
                    } else {
                        let ai = idx - vlen;
                        if ai < project.audio_tracks.len()
                            && project.audio_tracks.len() > 1
                            && !project.audio_tracks[ai].locked
                        {
                            let tid = project.audio_tracks.remove(ai).id;
                            project.clips.retain(|c| c.track_id != tid);
                            return true;
                        }
                    }
                    false
                });
                if deleted {
                    self.selection.retain(|id| self.project.clip(*id).is_some());
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                }
            }
            TimelineAction::PasteClips => {
                if !self.copied_clips.is_empty() {
                    let at = self.clock.time();
                    let copies = self.copied_clips.clone();
                    let (created, end_t) = self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::paste_clips(project, &copies, at)
                    });
                    if !created.is_empty() {
                        self.selection = created;
                        self.clock.seek(end_t);
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
                    }
                }
            }
            TimelineAction::AddMarker => {
                let time = self.project.snap_frame(self.clock.time());
                self.history.mutate(&mut self.project, |project| {
                    let count = project.markers.as_ref().map_or(0, Vec::len) + 1;
                    project
                        .markers
                        .get_or_insert_with(Vec::new)
                        .push(crate::model::Marker {
                            id: Uuid::new(),
                            time,
                            name: format!("Marker {count}"),
                            tint: crate::model::MarkerTint::default(),
                        });
                });
                self.dirty = true;
            }
            TimelineAction::SetIn => {
                let t = self.project.snap_frame(self.clock.time());
                self.history.mutate(&mut self.project, |project| {
                    project.in_point = Some(t);
                    if project.out_point.is_some_and(|o| o <= t) {
                        project.out_point = None;
                    }
                });
                self.dirty = true;
            }
            TimelineAction::SetOut => {
                let t = self.project.snap_frame(self.clock.time());
                self.history.mutate(&mut self.project, |project| {
                    project.out_point = Some(t);
                    if project.in_point.is_some_and(|i| i >= t) {
                        project.in_point = None;
                    }
                });
                self.dirty = true;
            }
            TimelineAction::ClearInOut => {
                self.history.mutate(&mut self.project, |project| {
                    project.in_point = None;
                    project.out_point = None;
                });
                self.dirty = true;
            }
            TimelineAction::ScrollTo(offset) => {
                self.scroll_offset = offset.max(0.0);
            }
            TimelineAction::ZoomTo {
                scroll_offset,
                seconds_visible,
            } => {
                self.scroll_offset = scroll_offset.max(0.0);
                self.seconds_visible = seconds_visible.clamp(2.0, 600.0);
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
                let at = self.clock.time();
                let target = self.selection.iter().copied().find(|&id| {
                    self.project.clip(id).is_some_and(|c| {
                        c.kind == ProjectClipKind::Video
                            && !c.is_freeze()
                            && !self.project.is_locked(c.track_id)
                            && at >= c.start
                            && at <= c.end()
                    })
                });
                if let Some(id) = target {
                    if let Some(fid) = self.history.mutate(&mut self.project, |project| {
                        crate::model::edit::freeze_frame(project, id, at, 2.0)
                    }) {
                        self.selection = vec![fid];
                        self.dirty = true;
                        self.preview_from = None;
                        self.frame_revision = self.frame_revision.wrapping_add(1);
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
                let clip = self.active_clip().cloned();
                self.copied_grade = clip.as_ref().and_then(|c| c.grade.clone());
                self.copied_hsl = clip.as_ref().and_then(|c| c.hue_saturation.clone());
                self.copied_levels = clip.as_ref().and_then(|c| c.levels);
                self.copied_attrs = clip;
            }
            TimelineAction::ClipPasteGrade => {
                if self.copied_grade.is_some() || self.copied_hsl.is_some() || self.copied_levels.is_some() {
                    let grade = self.copied_grade.clone();
                    let hsl = self.copied_hsl.clone();
                    let levels = self.copied_levels;
                    let targets = crate::model::edit::linked_unlocked(&self.project, &self.selection);
                    self.history.mutate(&mut self.project, |project| {
                        for id in &targets {
                            if let Some(clip) = project.clip_mut(*id)
                                && matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image)
                            {
                                if let Some(g) = &grade {
                                    clip.grade = Some(g.clone());
                                }
                                if let Some(h) = &hsl {
                                    clip.hue_saturation = Some(h.clone());
                                }
                                if let Some(l) = levels {
                                    clip.levels = Some(l);
                                }
                            }
                        }
                    });
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                }
            }
            TimelineAction::ClipRippleDelete => self.delete_selected(true),
            TimelineAction::ClipPasteAttrs | TimelineAction::DropMedia { .. } => {}
        }
    }

    /// Resolves compatible target `(primary_track, linked_audio_track)` for dragging/dropping an
    /// asset at vertical coordinate `y` and time `drop_t`, ensuring video/image assets never land
    /// on audio tracks and audio assets never land on video tracks.
    fn resolve_drop_tracks(
        &self,
        asset: &MediaAsset,
        y: f32,
        drop_t: f64,
        geometry: &crate::ui::hit::TimelineGeometry,
    ) -> (Option<Uuid>, Option<Uuid>) {
        let hovered = geometry.track_at_y(y);
        let dur = asset.duration.max(0.1);
        let is_free = |tid: Uuid| {
            !self.project.is_locked(tid)
                && !self
                    .project
                    .clips
                    .iter()
                    .any(|c| c.track_id == tid && c.start < drop_t + dur && c.end() > drop_t)
        };
        if asset.kind == MediaKind::Audio {
            let target = hovered
                .filter(|&tid| self.project.audio_tracks.iter().any(|t| t.id == tid && !t.locked))
                .or_else(|| {
                    self.project
                        .audio_tracks
                        .iter()
                        .find(|t| is_free(t.id))
                        .or_else(|| self.project.audio_tracks.iter().find(|t| !t.locked))
                        .map(|t| t.id)
                });
            (target, None)
        } else {
            let main = hovered
                .filter(|&tid| self.project.video_tracks.iter().any(|t| t.id == tid && !t.locked))
                .or_else(|| {
                    self.project
                        .video_tracks
                        .iter()
                        .find(|t| is_free(t.id))
                        .or_else(|| self.project.video_tracks.iter().find(|t| !t.locked))
                        .map(|t| t.id)
                });
            let audio = if asset.kind == MediaKind::Video && asset.has_audio {
                self.project
                    .audio_tracks
                    .iter()
                    .find(|t| is_free(t.id))
                    .or_else(|| self.project.audio_tracks.iter().find(|t| !t.locked))
                    .map(|t| t.id)
            } else {
                None
            };
            (main, audio)
        }
    }

    fn drop_media_at(
        &mut self,
        payload: crate::ui::library::DragMedia,
        x: f32,
        y: f32,
        win_w: f32,
        window_h: f32,
    ) {
        let geometry = self.timeline_geometry(win_w, window_h);
        let drop_t = self.project.snap_frame(geometry.t_at(x).max(0.0));
        match payload {
            crate::ui::library::DragMedia::Text => {
                let target_track = geometry
                    .track_at_y(y)
                    .filter(|id| self.project.video_tracks.iter().any(|t| t.id == *id && !t.locked));
                let clip_id = self.history.mutate(&mut self.project, |project| {
                    let track = target_track.unwrap_or_else(|| {
                        crate::model::edit::free_or_new_track(project, TrackKind::Video, drop_t, 5.0)
                    });
                    let mut clip = ProjectClip::new(track, ProjectClipKind::Text, drop_t, 5.0);
                    clip.text.string = "Title".to_owned();
                    let id = clip.id;
                    project.clips.push(clip);
                    crate::model::edit::resolve_overlaps(project, id);
                    id
                });
                self.selection = vec![clip_id];
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            crate::ui::library::DragMedia::Solid => {
                let target_track = geometry
                    .track_at_y(y)
                    .filter(|id| self.project.video_tracks.iter().any(|t| t.id == *id && !t.locked));
                let clip_id = self.history.mutate(&mut self.project, |project| {
                    let track = target_track.unwrap_or_else(|| {
                        crate::model::edit::free_or_new_track(project, TrackKind::Video, drop_t, 5.0)
                    });
                    let mut clip = ProjectClip::new(track, ProjectClipKind::Solid, drop_t, 5.0);
                    clip.color = crate::model::Rgba { r: 0.12, g: 0.14, b: 0.18, a: 1.0 };
                    let id = clip.id;
                    project.clips.push(clip);
                    crate::model::edit::resolve_overlaps(project, id);
                    id
                });
                self.selection = vec![clip_id];
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
            }
            crate::ui::library::DragMedia::Asset(idx) => {
                let Some(first_asset) = self.project.assets.get(idx).cloned() else {
                    return;
                };
                // Multi-select batch drop (`UI-055`): if the dragged asset is part of a multi-selection,
                // lay all selected assets sequentially from `drop_t` in one single undo step.
                let batch: Vec<MediaAsset> =
                    if self.media_multi.len() > 1 && self.media_multi.contains(&first_asset.id) {
                        self.project
                            .assets
                            .iter()
                            .filter(|a| self.media_multi.contains(&a.id))
                            .cloned()
                            .collect()
                    } else {
                        vec![first_asset]
                    };
                let (first_track, _) = self.resolve_drop_tracks(&batch[0], y, drop_t, &geometry);
                let created = self.history.mutate(&mut self.project, |project| {
                    let mut cursor = drop_t;
                    let mut ids = Vec::new();
                    for asset in &batch {
                        let dur = asset.duration.max(0.1);
                        let added = if let Some(tid) = first_track {
                            crate::model::edit::insert_asset_on_track(project, asset, tid, cursor, 0.0, dur)
                        } else {
                            crate::model::edit::insert_asset(project, asset, cursor)
                        };
                        ids.extend(added);
                        cursor += dur;
                    }
                    ids
                });
                if !created.is_empty() {
                    self.selection = created;
                    self.dirty = true;
                    self.preview_from = None;
                    self.frame_revision = self.frame_revision.wrapping_add(1);
                    self.media_revision = self.media_revision.wrapping_add(1);
                }
            }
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
        let selected_under: Vec<Uuid> = self
            .selection
            .iter()
            .copied()
            .filter(|id| {
                self.project
                    .clip(*id)
                    .is_some_and(|c| at > c.start && at < c.end())
            })
            .collect();
        let ids: Vec<Uuid> = if !selected_under.is_empty() {
            selected_under
        } else {
            self.project
                .clips
                .iter()
                .filter(|c| at > c.start && at < c.end())
                .map(|c| c.id)
                .collect()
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

    fn delete_asset(&mut self, asset_id: Uuid) {
        self.history.mutate(&mut self.project, |project| {
            project.clips.retain(|c| c.asset_id != Some(asset_id));
            project.assets.retain(|a| a.id != asset_id);
        });
        self.selection.retain(|id| self.project.clip(*id).is_some());
        if self.media_selection == Some(asset_id) {
            self.media_selection = None;
        }
        self.dirty = true;
        self.preview_from = None;
        self.media_revision = self.media_revision.wrapping_add(1);
        self.frame_revision = self.frame_revision.wrapping_add(1);
    }

    fn apply_magic_plan_preview(&mut self, plan: &crate::magic::Plan) {
        self.magic_form.preview_lines = plan.edits.iter().map(|e| e.label().to_owned()).collect();
        self.magic_form.status = if plan.edits.is_empty() {
            if !plan.ignored.is_empty() {
                format!(
                    "{}: {}",
                    self.lang.t("未识别的指令或 @素材", "Unrecognized prompt / @mentions"),
                    plan.ignored.join(", ")
                )
            } else {
                self.lang
                    .t(
                        "未匹配到可执行指令 — 试试 'fade in'、'slow it down'、'warm look' 或 'add a title'。",
                        "No matching edits understood — try 'fade in', 'slow it down', 'warm look', or 'add a title'.",
                    )
                    .to_owned()
            }
        } else {
            format!("Planned {} edit(s):", plan.edits.len())
        };
    }

    fn start_magic_show(&mut self, plan: &crate::magic::Plan) {
        if plan.edits.is_empty() {
            self.apply_magic_plan_preview(plan);
            return;
        }
        self.history.commit_live(&mut self.project);
        self.history.begin_live(&self.project);
        self.magic_show = Some(crate::magic::Show::new(plan));
        self.magic_form.status = format!("Applying {} edit(s)…", plan.edits.len());
        self.magic_form.preview_lines.clear();
    }

    fn start_magic_llm(&mut self, cfg: crate::magic::Config, prompt: String, apply: bool) {
        if self.magic_job.is_some() {
            return;
        }
        let project = self.project.clone();
        let done = Arc::new(Mutex::new(None));
        let sink = done.clone();
        self.magic_form.status = self
            .lang
            .t("正在请求 AI 模型规划剪辑…", "Asking AI model to plan edits…")
            .to_owned();
        std::thread::spawn(move || {
            let res = match crate::magic::llm::complete(&cfg, &project, &prompt)
                .and_then(|reply| crate::magic::llm::to_plan(&reply, &project))
            {
                Ok(plan) => Ok(plan),
                Err(err) => {
                    let fallback = crate::magic::plan(&prompt, &project);
                    if !fallback.edits.is_empty() {
                        Ok(fallback)
                    } else {
                        Err(err.to_string())
                    }
                }
            };
            if let Ok(mut guard) = sink.lock() {
                *guard = Some(res);
            }
        });
        self.magic_job = Some(MagicJob { apply, done });
    }

    fn aim_ai_cursor(
        &mut self,
        label: &str,
        color: cpui::Color,
        text_color: cpui::Color,
        track: String,
        target_time: f32,
        row_frac: f32,
        ttl_ms: u64,
    ) {
        self.aim_ai_cursor_ex(label, label, color, text_color, track, target_time, row_frac, ttl_ms);
    }

    #[allow(clippy::too_many_arguments)]
    fn aim_ai_cursor_ex(
        &mut self,
        key: &str,
        label: &str,
        color: cpui::Color,
        text_color: cpui::Color,
        track: String,
        target_time: f32,
        row_frac: f32,
        ttl_ms: u64,
    ) {
        let expires_at = Instant::now() + std::time::Duration::from_millis(ttl_ms);
        if let Some(existing) = self.ai_cursors.iter_mut().find(|c| c.key == key) {
            existing.label = label.to_owned();
            existing.color = color;
            existing.text_color = text_color;
            existing.track = track;
            existing.target_time = target_time.max(0.0);
            existing.target_row_frac = row_frac;
            existing.expires_at = expires_at;
        } else {
            let start_time = (target_time - 1.5).max(0.0);
            self.ai_cursors.push(LiveAiCursor {
                key: key.to_owned(),
                label: label.to_owned(),
                color,
                text_color,
                track,
                cur_time: start_time,
                target_time: target_time.max(0.0),
                row_frac: 0.25,
                target_row_frac: row_frac,
                expires_at,
            });
        }
    }

    fn magic_edit_cursor_target(&self, edit: &crate::magic::Edit) -> (String, f32) {
        if let Some(cid) = edit.target_clip()
            && let Some(clip) = self.project.clip(cid)
        {
            let t = edit
                .target_time()
                .unwrap_or_else(|| clip.start + clip.duration * 0.45);
            return (self.track_name(clip.track_id), t as f32);
        }
        let default_track = self
            .project
            .video_tracks
            .first()
            .map(|t| self.track_name(t.id))
            .unwrap_or_else(|| "V1".to_owned());
        let t = edit
            .target_time()
            .unwrap_or_else(|| self.clock.time());
        (default_track, t as f32)
    }

    fn tick_ai_cursors(&mut self, ui: &mut Ui<'_>) {
        let now = Instant::now();
        // While a background CLI / Agent job is running, keep the active backend's cursor gently
        // patrolling the timeline clips so the user sees live progress on the timeline itself.
        let active_backend = self
            .magic_cli_job
            .as_ref()
            .map(|(b, _)| *b)
            .or_else(|| {
                (self.magic_agent_job.is_some() || self.magic_job.is_some())
                    .then_some(self.magic_form.backend)
            });
        if let Some(backend) = active_backend {
            let (c_col, t_col) = backend.cursor_colors();
            let dur = self.project.duration().max(6.0) as f32;
            let phase = (now.elapsed().as_secs_f32() * 0.0)
                + (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f32())
                    .unwrap_or(0.0));
            let patrol_t = ((phase * 0.7).sin() * 0.42 + 0.5) * dur.min(self.seconds_visible);
            let track = self
                .project
                .video_tracks
                .first()
                .map(|t| self.track_name(t.id))
                .unwrap_or_else(|| "V1".to_owned());
            if !self
                .ai_cursors
                .iter()
                .any(|c| c.key == backend.label())
            {
                self.aim_ai_cursor(backend.label(), c_col, t_col, track, patrol_t, 0.52, 2000);
            } else if let Some(cur) = self
                .ai_cursors
                .iter_mut()
                .find(|c| c.key == backend.label())
            {
                cur.expires_at = now + std::time::Duration::from_millis(1600);
                if (cur.cur_time - cur.target_time).abs() < 0.12 {
                    cur.target_time = patrol_t;
                }
            }
        }

        for cur in &mut self.ai_cursors {
            cur.cur_time += (cur.target_time - cur.cur_time) * 0.22;
            cur.row_frac += (cur.target_row_frac - cur.row_frac) * 0.22;
        }
        self.ai_cursors.retain(|c| now < c.expires_at);
        if !self.ai_cursors.is_empty() {
            ui.request_repaint();
        }
    }

    /// Runs a natural-language prompt locally: supports combined montage ("Make an intro montage…")
    /// plus follow-up edits (`slow-mo`, `@asset`, `add a title at 0:15`, `fade in`, `warm look`).
    fn run_local_magic_prompt(&mut self, ui: &mut Ui<'_>, prompt: &str) {
        let lower = prompt.to_lowercase();
        let wants_montage = lower.contains("montage")
            || lower.contains("best moments")
            || lower.contains("蒙太奇")
            || lower.contains("自动成片");
        if wants_montage {
            let built = self.history.mutate(&mut self.project, |project| {
                crate::magic::auto_edit::build_montage(project)
            });
            if let Some(info) = built {
                self.clock.seek(0.0);
                self.selection.clear();
                self.dirty = true;
                self.preview_from = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
                self.media_revision = self.media_revision.wrapping_add(1);
                let (c_col, t_col) = self.magic_form.backend.cursor_colors();
                let v_track = self
                    .project
                    .video_tracks
                    .first()
                    .map(|t| self.track_name(t.id))
                    .unwrap_or_else(|| "V1".to_owned());
                self.aim_ai_cursor(
                    self.magic_form.backend.label(),
                    c_col,
                    t_col,
                    v_track,
                    (info.total_duration * 0.35).max(0.4) as f32,
                    0.55,
                    2400,
                );
                let plan = crate::magic::plan(prompt, &self.project);
                if !plan.edits.is_empty() {
                    self.start_magic_show(&plan);
                } else {
                    let msg = if self.lang.is_zh() {
                        format!(
                            "蒙太奇制作完成：{} 个镜头 · {:.1}s（Ctrl+Z 可撤销）",
                            info.visual_clips, info.total_duration
                        )
                    } else {
                        format!(
                            "Montage built: {} shots · {:.1}s (Ctrl+Z to undo)",
                            info.visual_clips, info.total_duration
                        )
                    };
                    self.magic_form.status = msg.clone();
                    ui.toast(msg).success();
                }
                return;
            }
        }
        let plan = crate::magic::plan(prompt, &self.project);
        if plan.edits.is_empty() {
            self.apply_magic_plan_preview(&plan);
            ui.toast(self.magic_form.status.clone()).warning();
        } else {
            self.start_magic_show(&plan);
        }
    }

    fn start_magic_cli(&mut self, backend: crate::ui::dialogs::MagicBackend, prompt: String) {
        if self.magic_cli_job.is_some()
            || self.magic_agent_job.is_some()
            || self.magic_job.is_some()
        {
            return;
        }
        let Some(server) = &self.mcp_server else {
            return;
        };
        let mcp_url = format!("http://{}/mcp", server.addr);
        let effort = self.magic_form.effort.as_str().to_owned();
        let model = match backend {
            crate::ui::dialogs::MagicBackend::Claude => {
                self.magic_form.claude_model.api_id().map(str::to_owned)
            }
            crate::ui::dialogs::MagicBackend::ChatGpt => {
                self.magic_form.chatgpt_model.api_id().map(str::to_owned)
            }
            crate::ui::dialogs::MagicBackend::Local => return,
        };
        let slot = Arc::new(Mutex::new(None));
        let sink = slot.clone();
        self.magic_form.status = if self.lang.is_zh() {
            format!("{} 正在通过 Live MCP 实时剪辑时间轴…", backend.label())
        } else {
            format!("{} is editing your timeline live via MCP…", backend.label())
        };
        self.magic_form.preview_lines.clear();
        let (c_col, t_col) = backend.cursor_colors();
        let track = self
            .project
            .video_tracks
            .first()
            .map(|t| self.track_name(t.id))
            .unwrap_or_else(|| "V1".to_owned());
        self.aim_ai_cursor(
            backend.label(),
            c_col,
            t_col,
            track,
            self.clock.time() as f32,
            0.52,
            3000,
        );
        std::thread::spawn(move || {
            let res = match backend {
                crate::ui::dialogs::MagicBackend::Claude => crate::magic::agent::run_claude_cli(
                    model.as_deref(),
                    &effort,
                    &mcp_url,
                    &prompt,
                ),
                crate::ui::dialogs::MagicBackend::ChatGpt => crate::magic::agent::run_codex_cli(
                    model.as_deref(),
                    &effort,
                    &mcp_url,
                    &prompt,
                ),
                crate::ui::dialogs::MagicBackend::Local => Ok(String::new()),
            };
            if let Ok(mut guard) = sink.lock() {
                *guard = Some(res);
            }
        });
        self.magic_cli_job = Some((backend, slot));
    }

    fn start_magic_agent(&mut self, cfg: crate::magic::Config, prompt: String) {
        if self.magic_cli_job.is_some()
            || self.magic_agent_job.is_some()
            || self.magic_job.is_some()
        {
            return;
        }
        let project = self.project.clone();
        let slot = Arc::new(Mutex::new(None));
        let sink = slot.clone();
        self.magic_form.status = self
            .lang
            .t("AI 多轮代理正在分析工程并执行剪辑…", "Magic Agent is inspecting & editing…")
            .to_owned();
        let (c_col, t_col) = self.magic_form.backend.cursor_colors();
        let track = self
            .project
            .video_tracks
            .first()
            .map(|t| self.track_name(t.id))
            .unwrap_or_else(|| "V1".to_owned());
        self.aim_ai_cursor(
            self.magic_form.backend.label(),
            c_col,
            t_col,
            track,
            self.clock.time() as f32,
            0.52,
            3000,
        );
        std::thread::spawn(move || {
            let res = crate::magic::agent::run(&cfg, &project, &prompt);
            if let Ok(mut guard) = sink.lock() {
                *guard = Some(res);
            }
        });
        self.magic_agent_job = Some(slot);
    }

    fn poll_magic_llm(&mut self, ui: &mut Ui<'_>) {
        if let Some((backend, slot)) = self.magic_cli_job.as_ref() {
            let backend = *backend;
            let finished = slot.lock().ok().and_then(|mut g| g.take());
            if let Some(outcome) = finished {
                self.magic_cli_job = None;
                match outcome {
                    Ok(summary) => {
                        self.magic_form.status = if summary.is_empty() {
                            if self.lang.is_zh() {
                                format!("{} 已完成实时剪辑（Ctrl+Z 可撤销）", backend.label())
                            } else {
                                format!("{} finished live editing (Ctrl+Z to undo)", backend.label())
                            }
                        } else {
                            summary.lines().take(2).collect::<Vec<_>>().join(" ")
                        };
                        ui.toast(if self.lang.is_zh() {
                            format!("{} 剪辑完成", backend.label())
                        } else {
                            format!("{} finished editing", backend.label())
                        })
                        .success();
                    }
                    Err(err) => {
                        self.magic_form.status = format!(
                            "{} {}: {err}",
                            backend.label(),
                            self.lang.t("调用失败", "CLI failed")
                        );
                        ui.toast(self.magic_form.status.clone()).warning();
                    }
                }
                ui.request_repaint();
            } else {
                ui.request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        if let Some(slot) = self.magic_agent_job.as_ref() {
            let finished = slot.lock().ok().and_then(|mut g| g.take());
            if let Some(outcome) = finished {
                self.magic_agent_job = None;
                match outcome {
                    Ok(agent) => {
                        let changed = agent.project != self.project;
                        if changed {
                            let next_project = agent.project;
                            self.history.mutate(&mut self.project, |p| {
                                *p = next_project;
                            });
                            self.dirty = true;
                            self.preview_from = None;
                            self.frame_revision = self.frame_revision.wrapping_add(1);
                            self.media_revision = self.media_revision.wrapping_add(1);
                            self.captions.sources.clear();
                        }
                        self.magic_form.preview_lines = agent.steps;
                        self.magic_form.status = if agent.summary.is_empty() {
                            self.lang
                                .t("AI 代理已完成剪辑（Ctrl+Z 可一键撤销）", "Magic Agent finished (Ctrl+Z to undo)")
                                .to_owned()
                        } else {
                            agent.summary
                        };
                        ui.toast(self.lang.t("AI 代理剪辑完成", "Magic Agent applied")).success();
                    }
                    Err(err) => {
                        self.magic_form.status = format!(
                            "{}: {err}",
                            self.lang.t("AI 代理失败", "Magic Agent failed")
                        );
                    }
                }
                ui.request_repaint();
            } else {
                ui.request_repaint();
            }
        }
        let Some(job) = self.magic_job.as_ref() else {
            return;
        };
        let finished = job.done.lock().ok().and_then(|mut g| g.take());
        if let Some(res) = finished {
            let apply = job.apply;
            self.magic_job = None;
            match res {
                Ok(plan) => {
                    if apply {
                        self.start_magic_show(&plan);
                    } else {
                        self.apply_magic_plan_preview(&plan);
                    }
                }
                Err(err) => {
                    self.magic_form.status = format!(
                        "{}: {err}",
                        self.lang.t("AI 规划失败", "AI planning failed")
                    );
                }
            }
            ui.request_repaint();
        } else {
            ui.request_repaint();
        }
    }

    /// Balances audio clip volumes to a consistent target (-20 dB RMS envelope with -1 dBFS ceiling),
    /// matching macOS Editroom's `evenOutLevels` (`EditorModel.swift:2812-2853`).
    fn balance_selected_audio_levels(&mut self, ui: &mut Ui<'_>) {
        let candidates: Vec<Uuid> = if self.selection.is_empty() {
            self.project
                .clips
                .iter()
                .filter(|c| c.kind == ProjectClipKind::Audio && !self.project.is_locked(c.track_id))
                .map(|c| c.id)
                .collect()
        } else {
            let expanded = crate::model::edit::linked_unlocked(&self.project, &self.selection);
            let mut audio_ids: Vec<Uuid> = expanded
                .iter()
                .copied()
                .filter(|id| {
                    self.project
                        .clip(*id)
                        .is_some_and(|c| c.kind == ProjectClipKind::Audio)
                })
                .collect();
            if audio_ids.is_empty() {
                audio_ids = expanded
                    .into_iter()
                    .filter(|id| {
                        self.project
                            .clip(*id)
                            .is_some_and(|c| c.kind == ProjectClipKind::Video)
                    })
                    .collect();
            }
            audio_ids
        };
        if candidates.is_empty() {
            ui.toast(self.lang.t("没有可均衡的音频片段", "No audio clips to balance"));
            return;
        }
        let target_db = -20.0_f64;
        let mut adjustments: Vec<(Uuid, f64)> = Vec::new();
        for cid in candidates {
            let Some(clip) = self.project.clip(cid) else {
                continue;
            };
            let Some(asset) = clip.asset_id.and_then(|aid| self.project.asset(aid)) else {
                continue;
            };
            let peaks = self.media_worker.peaks(
                asset,
                clip.source_start,
                (clip.duration * clip.speed).max(0.1),
                128,
            );
            if peaks.is_empty() {
                continue;
            }
            let active: Vec<f64> = peaks
                .iter()
                .map(|&v| v as f64)
                .filter(|&v| v > 0.01)
                .collect();
            if active.is_empty() {
                continue;
            }
            let rms = (active.iter().map(|v| v * v).sum::<f64>() / active.len() as f64).sqrt();
            let peak = active.iter().copied().fold(0.0_f64, f64::max);
            if rms <= 1e-5 || peak <= 1e-5 {
                continue;
            }
            let rms_db = 20.0 * rms.log10();
            let peak_db = 20.0 * peak.log10();
            let max_gain = -1.0 - peak_db;
            let desired = (target_db - rms_db).min(max_gain).clamp(-24.0, 12.0);
            let rounded = (desired * 2.0).round() / 2.0;
            adjustments.push((cid, rounded));
        }
        if adjustments.is_empty() {
            ui.toast(self.lang.t("波形仍在解析中，请稍后再试", "Waveforms are still decoding — try again in a moment"));
            return;
        }
        let count = adjustments.len();
        self.history.mutate(&mut self.project, |project| {
            for (cid, db) in adjustments {
                if let Some(c) = project.clip_mut(cid) {
                    c.gain_db = db;
                }
            }
        });
        self.dirty = true;
        ui.toast(if self.lang.is_zh() {
            format!("已均衡 {count} 个音频片段电平至目标响度")
        } else {
            format!("Balanced audio levels across {count} clip(s)")
        })
        .success();
    }

    fn detach_selected_audio(&mut self, ui: &mut Ui<'_>) {
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        let preferred = self
            .context_clicked_clip
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first().copied());
        let changed = self.history.mutate(&mut self.project, |project| {
            crate::model::edit::detach_audio(project, &ids)
        });
        if !changed.is_empty() {
            // Keep only the single clicked/primary clip selected so the detached companion clip
            // immediately un-highlights and can be dragged or deleted independently.
            let keep = preferred
                .filter(|id| changed.contains(id))
                .unwrap_or(changed[0]);
            self.selection = vec![keep];
            self.dirty = true;
            self.frame_revision = self.frame_revision.wrapping_add(1);
            ui.toast(self.lang.t(
                "已分离音视频，可分别拖动或删除",
                "Audio detached — video & audio can now be edited independently",
            ))
            .success();
        } else {
            ui.toast(self.lang.t(
                "当前片段音视频已处于分离状态",
                "Audio is already detached",
            ));
        }
    }

    fn delete_selected(&mut self, ripple: bool) {
        if self.selection.is_empty() {
            if let Some(idx) = self.selected_caption
                && let Some(row) = self.captions.blocks.get(idx).cloned()
            {
                let mut draft = CaptionDraft::for_row(&row);
                draft.text.clear();
                self.caption_draft = Some(draft);
                self.commit_caption_draft();
                self.selected_caption = None;
                self.frame_revision = self.frame_revision.wrapping_add(1);
                return;
            }
            if !self.media_multi.is_empty() {
                let victims = std::mem::take(&mut self.media_multi);
                self.history.mutate(&mut self.project, |project| {
                    project.clips.retain(|c| {
                        c.asset_id.is_none_or(|aid| !victims.contains(&aid))
                    });
                    project.assets.retain(|a| !victims.contains(&a.id));
                });
                if self.media_selection.is_some_and(|id| victims.contains(&id)) {
                    self.media_selection = None;
                }
                self.dirty = true;
                self.preview_from = None;
                self.media_revision = self.media_revision.wrapping_add(1);
                self.frame_revision = self.frame_revision.wrapping_add(1);
                return;
            }
            if let Some(aid) = self.media_selection {
                self.delete_asset(aid);
            }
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
            self.move_timeline_clips(&ids, delta, pps, None);
        }
        if let Some(proposed) = step.trim
            && let Some(trim) = self.plan_timeline_trim(proposed, pps)
        {
            self.history.mutate(&mut self.project, |project| trim.apply(project));
            self.dirty = true;
            self.preview_from = None;
        }
    }

    fn plan_timeline_trim(&self, proposed: (Uuid, f64, f64), pps: f32) -> Option<crate::ui::hit::TimelineTrim> {
        use crate::ui::hit;
        let mut points = if self.snapping {
            hit::snap_points(&self.project, self.clock.time(), &self.selection)
        } else {
            Vec::new()
        };
        if self.snapping {
            points.extend(self.beat_times.iter().map(|&t| f64::from(t)));
        }
        hit::timeline_trim(&self.project, &self.selection, proposed, &points, pps, self.sticky)
    }

    fn draw_marker_dialog(&mut self, ui: &mut Ui<'_>, p: Palette) {
        let Some(mid) = self.editing_marker else {
            return;
        };
        if !ui.is_dialog_open(MARKER_DIALOG) {
            self.editing_marker = None;
            return;
        }
        let Some(current) = self.project.marker_list().into_iter().find(|m| m.id == mid).cloned() else {
            ui.close_dialog(MARKER_DIALOG);
            self.editing_marker = None;
            return;
        };
        let mut name = current.name.clone();
        let mut tint = current.tint;
        let mut delete = false;
        let mut close = false;
        let l = self.lang;
        ui.dialog(MARKER_DIALOG)
            .title(l.t("编辑标记", "Edit Marker"))
            .children(|ui| {
                ui.column().w(320.0).gap(10).children(|ui| {
                    ui.text(format!(
                        "{} {}",
                        l.t("位置：", "Time:"),
                        timecode(current.time, self.project.fps)
                    ))
                    .text_size(11.0)
                    .mono()
                    .text_color(p.text_dim_c());
                    ui.text_input(&mut name)
                        .placeholder(l.t("输入标记备注名称…", "Marker label…"))
                        .small()
                        .w_fill();
                    ui.row().w_fill().gap(4).children(|ui| {
                        for (lbl, t) in [
                            (l.t("白", "Wht"), crate::model::MarkerTint::White),
                            (l.t("黄", "Yel"), crate::model::MarkerTint::Yellow),
                            (l.t("红", "Red"), crate::model::MarkerTint::Red),
                            (l.t("绿", "Grn"), crate::model::MarkerTint::Green),
                            (l.t("蓝", "Blu"), crate::model::MarkerTint::Blue),
                            (l.t("紫", "Pur"), crate::model::MarkerTint::Purple),
                        ] {
                            let btn = if tint == t {
                                ui.button(lbl).primary().small()
                            } else {
                                ui.button(lbl).outline().small()
                            };
                            if btn.clicked() {
                                tint = t;
                            }
                        }
                    });
                    ui.separator();
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui.button(l.t("删除标记", "Delete")).danger().small().clicked() {
                            delete = true;
                            close = true;
                        }
                        ui.spacer();
                        if ui.button(l.t("完成", "Done")).primary().small().clicked() {
                            close = true;
                        }
                    });
                });
            });
        if delete {
            self.history.mutate(&mut self.project, |project| {
                if let Some(ms) = project.markers.as_mut() {
                    ms.retain(|m| m.id != mid);
                }
            });
            self.dirty = true;
        } else if name != current.name || tint != current.tint {
            self.history.mutate(&mut self.project, |project| {
                if let Some(ms) = project.markers.as_mut()
                    && let Some(m) = ms.iter_mut().find(|m| m.id == mid)
                {
                    m.name = name;
                    m.tint = tint;
                }
            });
            self.dirty = true;
        }
        if close {
            ui.close_dialog(MARKER_DIALOG);
            self.editing_marker = None;
        }
    }

    /// Lazily derives musical Beat Grid ticks for the first standalone music track on the timeline
    /// from already-decoded background waveform peaks (`MG-054`).
    fn refresh_beat_grid(&mut self) {
        let music_clip = self.project.clips.iter().find(|c| {
            c.kind == ProjectClipKind::Audio
                && c.link_id.is_none()
                && c.asset_id
                    .and_then(|id| self.project.asset(id))
                    .is_some_and(|a| a.kind == MediaKind::Audio)
        });
        let Some(clip) = music_clip else {
            self.beat_times.clear();
            self.beat_source = None;
            return;
        };
        let key = (clip.id, clip.start.to_bits() ^ clip.duration.to_bits());
        if self.beat_source == Some(key) && !self.beat_times.is_empty() {
            return;
        }
        let Some(asset) = clip.asset_id.and_then(|id| self.project.asset(id)).cloned() else {
            return;
        };
        let span = (clip.duration * clip.speed).min(90.0).max(2.0);
        let buckets = ((span * 20.0).round() as usize).clamp(64, 1800);
        let peaks = self.media_worker.peaks(&asset, clip.source_start, span, buckets);
        if peaks.len() >= 32 {
            if let Some(grid) = crate::engine::beats::detect_from_peaks(&peaks, span) {
                self.beat_times = grid
                    .beats
                    .into_iter()
                    .map(|bt| (clip.start + bt / clip.speed.max(0.01)) as f32)
                    .filter(|&t| t <= clip.end() as f32)
                    .collect();
                self.beat_source = Some(key);
            }
        }
    }

    /// Selective Paste Attributes modal (`MD-024`, `Ctrl+Alt+V` or context menu).
    fn draw_paste_attrs_dialog(&mut self, ui: &mut Ui<'_>, p: Palette) {
        if !ui.is_dialog_open(PASTE_ATTRS_DIALOG) {
            return;
        }
        let Some(src) = self.copied_attrs.clone() else {
            ui.close_dialog(PASTE_ATTRS_DIALOG);
            return;
        };
        let l = self.lang;
        let mut apply = false;
        let mut close = false;
        ui.dialog(PASTE_ATTRS_DIALOG)
            .title(l.t("选择性粘贴属性", "Paste Attributes"))
            .children(|ui| {
                ui.column().w(300.0).gap(8).children(|ui| {
                    ui.text(l.t("勾选要粘贴到当前选中片段的属性：", "Choose attributes to paste onto selected clips:"))
                        .text_size(11.5)
                        .text_color(p.text_dim_c());
                    ui.switch(&mut self.paste_attrs.grade, l.t("调色、色轮与 LUT", "Color Grade & LUT"));
                    ui.switch(&mut self.paste_attrs.transform, l.t("变换与动态推拉镜", "Transform & Zoom Move"));
                    ui.switch(&mut self.paste_attrs.effects, l.t("HSL、色阶、蒙版与抠像", "HSL, Levels, Mask & Keying"));
                    ui.switch(&mut self.paste_attrs.audio, l.t("音频增益与人声降噪", "Audio Gain & Voice Isolation"));
                    ui.switch(&mut self.paste_attrs.fades, l.t("转场与淡入淡出曲线", "Transitions & Fade Curves"));
                    ui.separator();
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.spacer();
                        if ui.button(l.t("取消", "Cancel")).ghost().small().clicked() {
                            close = true;
                        }
                        if ui.button(l.t("粘贴应用", "Apply")).primary().small().clicked() {
                            apply = true;
                            close = true;
                        }
                    });
                });
            });
        if apply && !self.selection.is_empty() {
            let ids = crate::model::edit::linked_unlocked(&self.project, &self.selection);
            let opts = self.paste_attrs;
            self.history.mutate(&mut self.project, |project| {
                for id in &ids {
                    if let Some(clip) = project.clip_mut(*id) {
                        if matches!(clip.kind, ProjectClipKind::Video | ProjectClipKind::Image) {
                            if opts.grade {
                                clip.grade = src.grade.clone();
                            }
                            if opts.effects {
                                clip.hue_saturation = src.hue_saturation.clone();
                                clip.levels = src.levels;
                                clip.mask = src.mask;
                                clip.green_screen = src.green_screen;
                            }
                        }
                        if clip.kind != ProjectClipKind::Audio && opts.transform {
                            clip.transform = src.transform;
                        }
                        if matches!(clip.kind, ProjectClipKind::Audio | ProjectClipKind::Video) && opts.audio {
                            clip.gain_db = src.gain_db;
                            clip.voice_isolation = src.voice_isolation;
                        }
                        if opts.fades {
                            clip.transition_in = src.transition_in;
                            clip.fade_in = src.fade_in.min(clip.duration * 0.5);
                            clip.fade_out = src.fade_out.min(clip.duration * 0.5);
                            clip.fade_in_curve = src.fade_in_curve;
                            clip.fade_out_curve = src.fade_out_curve;
                        }
                    }
                }
            });
            self.dirty = true;
            self.preview_from = None;
            self.frame_revision = self.frame_revision.wrapping_add(1);
            ui.toast(l.t("已选择性粘贴属性", "Attributes pasted")).success();
        }
        if close {
            ui.close_dialog(PASTE_ATTRS_DIALOG);
        }
    }

    fn finish_timeline_gesture(&mut self, pps: f32, target_track: Option<Uuid>) {
        self.finish_timeline_gesture_ex(pps, target_track, false);
    }

    fn finish_timeline_gesture_ex(&mut self, pps: f32, target_track: Option<Uuid>, duplicate: bool) {
        let mut step = self.gesture.release();
        if let Some((ids, delta)) = step.move_by.take() {
            if duplicate {
                self.duplicate_timeline_clips(&ids, delta, pps, target_track);
            } else {
                self.move_timeline_clips(&ids, delta, pps, target_track);
            }
        }
        self.apply_step(step, pps);
        self.drag_ghosts.clear();
        self.snap_guide = None;
        self.drop_track = None;
        self.marquee_rect = None;
    }

    /// `Ctrl+Drag` duplicate clips to the dragged offset/track in a single undo step (`TL-020`).
    fn duplicate_timeline_clips(&mut self, ids: &[Uuid], raw_delta: f64, pps: f32, target: Option<Uuid>) {
        let moving: Vec<_> = ids
            .iter()
            .filter_map(|id| self.project.clip(*id))
            .filter(|clip| !self.project.is_locked(clip.track_id))
            .cloned()
            .collect();
        let Some(anchor) = moving.first() else { return };
        let origin: Vec<_> = moving.iter().map(|c| (c.id, c.start, c.duration)).collect();
        let delta = self.timeline_move_offset(&origin, raw_delta, pps).0;
        let tracks = if anchor.kind == ProjectClipKind::Audio {
            &self.project.audio_tracks
        } else {
            &self.project.video_tracks
        };
        let position = |id| tracks.iter().position(|t| t.id == id);
        let track_offset = target
            .and_then(position)
            .zip(position(anchor.track_id))
            .map_or(0, |(dest, src)| dest as isize - src as isize);
        let mut link_map: HashMap<Uuid, Uuid> = HashMap::new();
        let created = self.history.mutate(&mut self.project, |project| {
            let mut new_ids = Vec::new();
            for mut clip in moving {
                clip.id = Uuid::new();
                clip.start = (clip.start + delta).max(0.0);
                if let Some(old_link) = clip.link_id {
                    let nl = *link_map.entry(old_link).or_insert_with(Uuid::new);
                    clip.link_id = Some(nl);
                }
                if track_offset != 0 {
                    let list = if clip.kind == ProjectClipKind::Audio {
                        &project.audio_tracks
                    } else {
                        &project.video_tracks
                    };
                    if let Some(idx) = list.iter().position(|t| t.id == clip.track_id)
                        && let Some(dest) = idx.checked_add_signed(track_offset).and_then(|i| list.get(i))
                        && !dest.locked
                    {
                        clip.track_id = dest.id;
                    }
                }
                let nid = clip.id;
                project.clips.push(clip);
                new_ids.push(nid);
            }
            crate::model::edit::resolve_overlaps_for(project, &new_ids);
            new_ids
        });
        if !created.is_empty() {
            self.selection = created;
            self.dirty = true;
            self.preview_from = None;
        }
    }

    fn move_timeline_clips(&mut self, ids: &[Uuid], raw_delta: f64, pps: f32, target: Option<Uuid>) {
        use crate::model::edit;

        let moving: Vec<_> = ids.iter().filter_map(|id| self.project.clip(*id))
            .filter(|clip| !self.project.is_locked(clip.track_id))
            .collect();
        let Some(anchor) = moving.first() else { return };
        let origin: Vec<_> = moving.iter().map(|clip| (clip.id, clip.start, clip.duration)).collect();
        let delta = self.timeline_move_offset(&origin, raw_delta, pps).0;
        let tracks = if anchor.kind == ProjectClipKind::Audio {
            &self.project.audio_tracks
        } else {
            &self.project.video_tracks
        };
        let position = |id| tracks.iter().position(|track| track.id == id);
        let track_offset = target.and_then(position).zip(position(anchor.track_id))
            .map_or(0, |(destination, source)| destination as isize - source as isize);
        // Symmetric cross-track move for linked V+A pairs: video clips shift in `video_tracks` and
        // companion audio clips shift by the same `track_offset` in `audio_tracks` when unlocked.
        let adjusted_track = |clip: &ProjectClip| -> Option<Uuid> {
            let list = if clip.kind == ProjectClipKind::Audio {
                &self.project.audio_tracks
            } else {
                &self.project.video_tracks
            };
            let Some(index) = list.iter().position(|t| t.id == clip.track_id) else {
                return Some(clip.track_id);
            };
            let dest = list.get(index.checked_add_signed(track_offset)?)?;
            (!dest.locked).then_some(dest.id)
        };
        let change_tracks = track_offset != 0 && moving.iter().all(|clip| adjusted_track(clip).is_some());
        if delta == 0.0 && !change_tracks {
            return;
        }
        let positions: Vec<_> = moving.iter().map(|clip| {
            let track = if change_tracks { adjusted_track(clip).unwrap_or(clip.track_id) } else { clip.track_id };
            (clip.id, track, (clip.start + delta).max(0.0))
        }).collect();
        self.history.mutate(&mut self.project, |project| {
            for (id, track, start) in positions {
                if let Some(clip) = project.clip_mut(id) {
                    clip.track_id = track;
                    clip.start = start;
                }
            }
            edit::resolve_overlaps_for(project, ids);
        });
        self.dirty = true;
        self.preview_from = None;
    }

    fn timeline_move_offset(&self, origin: &[(Uuid, f64, f64)], raw_delta: f64, pps: f32) -> (f64, Option<f32>) {
        use crate::ui::hit;

        let mut delta = self.project.snap_frame(raw_delta);
        let mut guide = None;
        if self.snapping && raw_delta.abs() > 1e-7 {
            let ids: Vec<_> = origin.iter().map(|(id, _, _)| *id).collect();
            let mut points = hit::snap_points(&self.project, self.clock.time(), &ids);
            points.extend(self.beat_times.iter().map(|&t| f64::from(t)));
            if let Some((snapped, at)) = hit::snap_guide_for(origin, raw_delta, &points, pps) {
                delta = snapped;
                guide = Some(at as f32);
            }
        }
        let lower_bound = origin.iter().map(|(_, start, _)| -*start).fold(f64::NEG_INFINITY, f64::max);
        if delta < lower_bound {
            return (lower_bound, None);
        }
        (delta, guide)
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
        crate::ui::hit::TimelineGeometry::from_project_layout(
            &self.project,
            pps,
            top,
            self.scroll_y,
            self.row_height,
        )
        .with_scroll(self.scroll_offset as f64)
    }

    /// The highest visible title clip playing at `time`.
    /// All visible title clips playing at `time`, sorted bottom-to-top by video track rank.
    pub fn title_clips_at(&self, time: f64) -> Vec<&ProjectClip> {
        let mut active: Vec<(&ProjectClip, usize)> = Vec::new();
        for clip in &self.project.clips {
            if clip.kind != ProjectClipKind::Text || time < clip.start || time >= clip.end() {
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
            active.push((clip, layer));
        }
        active.sort_by_key(|(_, layer)| *layer);
        active.into_iter().map(|(c, _)| c).collect()
    }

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
        let document = file::load(&path)?;
        self.settings.push_recent(&path);
        self.settings.save();
        self.restore_tab(WorkspaceTab {
            project: document.project,
            path: Some(path),
            ..WorkspaceTab::empty()
        });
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
        self.save_to(path)
    }

    fn save_to(&mut self, path: PathBuf) -> Result<(), file::FileError> {
        self.commit_caption_draft();
        file::save(&path, &mut self.project)?;
        self.settings.push_recent(&path);
        self.settings.save();
        self.path = Some(path);
        self.project_label = None;
        self.dirty = false;
        self.remove_recovery(self.recovery_id);
        self.recovery_id = Uuid::new();
        Ok(())
    }

    /// Links a disk folder to `project.folders` and imports all new media files inside it (`A1`).
    pub fn import_folder(&mut self, dir: &Path) -> usize {
        if !dir.is_dir() {
            return 0;
        }
        let dir_str = dir.to_string_lossy().into_owned();
        let already_linked = self
            .project
            .folders
            .as_deref()
            .is_some_and(|list| list.iter().any(|f| f.path.eq_ignore_ascii_case(&dir_str)));
        if !already_linked {
            self.history.mutate(&mut self.project, |project| {
                project
                    .folders
                    .get_or_insert_with(Vec::new)
                    .push(crate::model::MediaFolder {
                        id: Uuid::new(),
                        path: dir_str.clone(),
                        relative_path: None,
                        bookmark: None,
                    });
            });
            self.dirty = true;
        }
        let files = crate::engine::media_in(dir);
        let mut added = 0usize;
        for file in files {
            let s = file.to_string_lossy().into_owned();
            if self
                .project
                .assets
                .iter()
                .any(|a| a.path.eq_ignore_ascii_case(&s))
            {
                continue;
            }
            if self.import(&file) {
                added += 1;
            }
        }
        added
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

    #[test]
    fn native_close_keeps_unsaved_work_in_any_tab_open() {
        let mut app = app();
        app.dirty = true;
        assert!(!app.close_requested(cpui::Window::MAIN));
        app.new_tab();
        assert!(!app.dirty);
        assert!(!app.close_requested(cpui::Window::MAIN));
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
        app.snapping = false;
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
        assert!(((after - before) - 3.0).abs() < 0.001, "moved from {before} to {after}");
        assert_eq!(app.history.undo_depth(), 1);
        assert!(app.history.undo(&mut app.project));
        assert_eq!(app.project.clip(clip.id).unwrap().start, before);
    }

    #[test]
    fn a_vertical_only_drag_changes_track_in_one_undo_step() {
        let mut app = app();
        let clip = app.project.clips.iter()
            .find(|clip| clip.kind == ProjectClipKind::Video)
            .unwrap().clone();
        let destination = app.project.video_tracks.iter()
            .map(|track| track.id)
            .find(|track| *track != clip.track_id && !app.project.clips.iter().any(|c| c.track_id == *track))
            .unwrap_or_else(|| {
                let track = crate::model::Track::new(TrackKind::Video);
                let id = track.id;
                app.project.video_tracks.push(track);
                id
            });
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(W, H, 1.0).unwrap();
        cx.frame(&mut target, &mut app);
        let from = middle_of(&app, &clip);
        let geometry = app.timeline_geometry(W, H);
        let row = geometry.row(destination).unwrap();
        let to = (from.0, row.y + row.height / 2.0);
        cx.input.pointer = Some(from);
        cx.input.pressed = true;
        cx.input.down = true;
        cx.frame(&mut target, &mut app);
        cx.input.pointer = Some(to);
        cx.frame(&mut target, &mut app);
        assert_eq!(app.project.clip(clip.id).unwrap().track_id, clip.track_id);
        assert_eq!(app.history.undo_depth(), 0);

        cx.input.down = false;
        cx.input.released = true;
        cx.frame(&mut target, &mut app);
        assert_eq!(app.project.clip(clip.id).unwrap().track_id, destination);
        assert_eq!(app.project.clip(clip.id).unwrap().start, clip.start);
        assert_eq!(app.history.undo_depth(), 1);
    }

    #[test]
    fn searching_media_claims_editing_keys_before_the_timeline() {
        let mut app = app();
        let clip = app.project.clips[0].id;
        app.selection = vec![clip];
        app.search = "test".to_owned();
        let mut cx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(W, H, 1.0).unwrap();
        cx.frame(&mut target, &mut app);
        cx.input.pointer = Some((60.0, 95.0));
        cx.input.pressed = true;
        cx.input.down = true;
        cx.input.shortcuts.push(Shortcut::new('c'));
        cx.input.text.push('c');
        cx.frame(&mut target, &mut app);
        cx.input.down = false;
        cx.input.released = true;
        assert!(cx.frame(&mut target, &mut app).ime, "the media search box has focus");
        assert!(!app.tool_cut, "C goes to search when focus and typing arrive together");

        cx.input.push_key(Key::Backspace);
        cx.input.shortcuts.push(Shortcut::new('c'));
        cx.input.text.push('c');
        cx.frame(&mut target, &mut app);
        assert!(app.project.clip(clip).is_some(), "typing must preserve the selected clip");
        assert!(!app.tool_cut, "typing C is not a blade shortcut in search");

        cx.input.pointer = Some((W / 2.0, H - 12.0));
        cx.input.pressed = true;
        cx.input.down = true;
        cx.frame(&mut target, &mut app);
        cx.input.down = false;
        cx.input.released = true;
        assert!(!cx.frame(&mut target, &mut app).ime);
        cx.input.shortcuts.push(Shortcut::new('c'));
        cx.frame(&mut target, &mut app);
        assert!(app.tool_cut, "C switches to the blade after leaving search");
    }

    #[test]
    fn caption_correction_updates_both_references_and_undo_restores_them() {
        use crate::engine::transcribe::{Transcript, Word};
        let mut app = app();
        let asset = app.project.assets.first().unwrap().clone();
        let track = app.project.audio_tracks[0].id;
        app.project.clips.clear();
        for start in [0.0, 4.0] {
            let mut clip = ProjectClip::new(track, ProjectClipKind::Audio, start, 2.0);
            clip.asset_id = Some(asset.id);
            clip.captioned = Some(true);
            app.project.clips.push(clip);
        }
        app.project.captions = Some(crate::model::CaptionTrack::default());
        app.captions.transcripts.insert(
            (asset.id, PathBuf::from(asset.url())),
            Transcript {
                language: "en".to_owned(),
                words: vec![Word { start: 0.0, end: 0.5, text: "misheard".to_owned() }],
            },
        );
        app.fill_captions();
        assert_eq!(app.captions.blocks.len(), 2);
        let mut draft = CaptionDraft::for_row(&app.captions.blocks[0]);
        draft.text = "corrected".to_owned();
        app.caption_draft = Some(draft);
        app.commit_caption_draft();
        app.commit_caption_draft();
        app.fill_captions();
        assert!(app.caption_rows(0.0).unwrap().iter().all(|row| row.text == "corrected"));
        assert_eq!(app.history.undo_depth(), 1);

        assert!(app.history.undo(&mut app.project));
        app.fill_captions();
        assert!(app.caption_rows(0.0).unwrap().iter().all(|row| row.text == "misheard"));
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
