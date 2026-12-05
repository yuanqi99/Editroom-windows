//! The application: the shell Editroom's `ContentView` builds, with each panel drawn by its own
//! canvas. Every size and colour comes from the Swift source; see `docs/spec-ui.md`.

use cpui::{App, Color, Rect, Sizing, Ui};

use crate::theme::{self, AppTheme, ClipKind, Palette, hairline};
use crate::ui::inspector::{self, Inspector};
use crate::ui::library::{self, Library, MediaItem};
use crate::ui::preview::{self, Preview};
use crate::ui::timeline::{self, Timeline, TrackHeader};
use crate::ui::title_bar::{self, TitleBar};

/// `PanelLayout.libraryWidth` (`Model/Workspace.swift`), clamped as `ContentView.swift:34` does.
pub const LIBRARY_DEFAULT: f32 = 252.0;
pub const LIBRARY_MIN: f32 = 190.0;
pub const LIBRARY_MAX: f32 = 440.0;
/// `InspectorView.width` (`UI/InspectorView.swift:6`).
pub const INSPECTOR_WIDTH: f32 = inspector::WIDTH;
/// `PanelLayout.timelineHeight` (`Model/Workspace.swift`), clamped as `ContentView.swift:44` does.
pub const TIMELINE_DEFAULT: f32 = 360.0;
pub const TIMELINE_MIN: f32 = 170.0;
/// `ContentView.swift:44`: the timeline may not take more than the window less this.
pub const TIMELINE_TOP_MARGIN: f32 = 240.0;

/// One media item in the panel. The real model keeps project assets; this is what the panel draws.
struct MediaRow {
    name: String,
    detail: String,
}

struct TrackRow {
    name: String,
    kind: ClipKind,
    muted: bool,
    solo: bool,
    locked: bool,
    hidden: bool,
    volume_db: f32,
}

pub struct EditroomApp {
    pub theme: AppTheme,
    pub system_dark: bool,
    pub library_width: f32,
    pub timeline_height: f32,
    pub project_title: String,
    pub project_state: Option<String>,
    media: Vec<MediaRow>,
    tracks: Vec<TrackRow>,
    playhead: f32,
    seconds_visible: f32,
    search: String,
    tool_cut: bool,
    snapping: bool,
    sticky: bool,
    skimming: bool,
    playing: bool,
    looped: bool,
    /// Set when drawing into memory (`--shot`), where there is no window to ask for its size.
    pub viewport: Option<(f32, f32)>,
}

impl Default for EditroomApp {
    fn default() -> Self {
        Self {
            theme: AppTheme::Dark,
            system_dark: true,
            library_width: LIBRARY_DEFAULT,
            timeline_height: TIMELINE_DEFAULT,
            project_title: "Untitled".into(),
            project_state: None,
            media: Vec::new(),
            tracks: vec![
                TrackRow { name: "V1".into(), kind: ClipKind::Video, muted: false, solo: false, locked: false, hidden: false, volume_db: 0.0 },
                TrackRow { name: "A1".into(), kind: ClipKind::Audio, muted: false, solo: false, locked: false, hidden: false, volume_db: -3.0 },
            ],
            playhead: 0.0,
            seconds_visible: 60.0,
            search: String::new(),
            tool_cut: false,
            snapping: true,
            sticky: false,
            skimming: false,
            playing: false,
            looped: false,
            viewport: None,
        }
    }
}

impl EditroomApp {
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

    /// A horizontal hairline between the editor and the timeline.
    fn h_hairline(&self, ui: &mut Ui<'_>, p: Palette) {
        ui.canvas(Sizing::FILL, 1.0).paint(move |mut painter| {
            let (w, h) = painter.size();
            painter.rect(Rect::new(0.0, 0.0, w, h), hairline(p, false));
        });
    }
}

impl App for EditroomApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let p = self.palette();
        let (win_w, window_h) = self.viewport.unwrap_or_else(|| ui.window_size());
        let _ = win_w;
        let timeline_h = self.timeline_height_for(window_h);
        let focused = ui.window_focused();
        let _ = self.is_light();

        ui.column().w_fill().h_fill().gap(0).bg(p.bg_c()).children(|ui| {
            // The title bar drags the window, being drawn rather than given by the system.
            ui.container(cpui::Style::row().w_fill().h(title_bar::HEIGHT)).drag_window().children(|ui| {
                title_bar::draw(
                    ui,
                    TitleBar {
                        palette: p,
                        title: &self.project_title,
                        state: self.project_state.as_deref(),
                        progress: None,
                        focused,
                    },
                );
            });

            ui.row().w_fill().h_fill().gap(0).children(|ui| {
                {
                    let items: Vec<MediaItem<'_>> = self
                        .media
                        .iter()
                        .map(|row| MediaItem {
                            name: &row.name,
                            detail: &row.detail,
                            selected: false,
                        })
                        .collect();
                    library::draw(
                        ui,
                        self.library_width,
                        Library {
                            palette: p,
                            items: &items,
                            search: &self.search,
                        },
                    );
                }
                self.v_hairline(ui, p);
                preview::draw(
                    ui,
                    Preview {
                        palette: p,
                        timecode: "00:00:00:00",
                        duration: "00:00:00:00",
                        playing: self.playing,
                        looped: self.looped,
                        fit: "Fit",
                    },
                );
                self.v_hairline(ui, p);
                inspector::draw(
                    ui,
                    Inspector {
                        palette: p,
                        clip_name: "",
                        clip_detail: "",
                        speed: 1.0,
                        volume_db: 0.0,
                    },
                );
            });

            self.h_hairline(ui, p);
            {
                let tracks: Vec<TrackHeader<'_>> = self
                    .tracks
                    .iter()
                    .map(|row| TrackHeader {
                        name: &row.name,
                        kind: row.kind,
                        muted: row.muted,
                        solo: row.solo,
                        locked: row.locked,
                        hidden: row.hidden,
                        level: 0.0,
                        volume_db: row.volume_db,
                    })
                    .collect();
                timeline::draw(
                    ui,
                    timeline_h,
                    Timeline {
                        palette: p,
                        tracks: &tracks,
                        seconds_visible: self.seconds_visible,
                        playhead: self.playhead,
                        snapping: self.snapping,
                        sticky: self.sticky,
                        skimming: self.skimming,
                        tool_cut: self.tool_cut,
                    },
                );
            }
        });
    }
}

/// Kept for the settings window and the tests: the palette a theme paints with.
pub fn palette_for(theme: AppTheme) -> Palette {
    theme.palette(true)
}

#[allow(dead_code)]
fn _assert_theme_is_public() {
    let _ = theme::cpui_theme(Palette::DARK);
    let _ = Color::hex(0);
}
