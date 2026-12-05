//! The timeline panel: the toolbar, the ruler, the track headers and the lanes of clips.
//!
//! The shell is `UI/TimelinePanel.swift` (toolbar, headers, scrollbars), the drawing inside it is
//! `UI/TimelineCanvas.swift` (ruler, clips, playhead) and the vertical stacking is
//! `UI/TimelineLayout.swift`. `docs/spec-ui.md` §8 and §9 are the map; the numbers below are the
//! Swift ones, so a clip insets 2 pt vertically, rounds to 7 pt, and the ruler picks a tick every
//! time one would take 86 pt.
//!
//! The panel is four stacked pieces, because the lanes need pixels and only a [`Frame`] can draw
//! them:
//!
//! ```text
//! column (the panel's height)
//!   ├─ toolbar   canvas      TOOLBAR            (draw_toolbar)
//!   ├─ ruler     canvas      RULER              (draw_ruler)
//!   ├─ row       h_fill
//!   │    ├─ headers  canvas  HEADER_WIDTH       (draw_header)
//!   │    └─ lanes    custom_area(LANES_TAG)     (paint_lanes, into the Frame)
//!   └─ scrollbar canvas      SCROLLBAR          (draw_scrollbar)
//! ```
//!
//! Inside the lane area the caption row comes first, when the sequence has captions: the blocks of
//! [`CaptionBlock`], a `CAPTION_ROW` tall, above the video rows (`TimelineLayout.captionSpace`).
//!
//! Everything except the lanes stays a `Painter`: the toolbar, the ruler, the track headers and the
//! scrollbar draw no pictures. The lanes are where the clips live, and a clip wants its filmstrip
//! to be the media's own frames — a `Painter` cannot draw a bitmap, so the lanes are an area
//! [`crate::app`]'s `paint` fills through [`paint_lanes`].
//!
//! The lane canvas has no clipping either — `Frame::within` is the clip — so anything a clip draws
//! is held inside the clip's own box, and a clip that runs off the lane is cut by the edges of the
//! area rather than drawn as its visible span.

use cpui::{Color, Font, FontWeight, Frame, Painter, Rect, Shortcut, Sizing, Stroke, Ui};

use crate::i18n::Lang;
use crate::theme::{ClipKind, Palette, hairline};
use crate::ui::icons::{self, LineIcon};
use crate::ui::mono_font;

// ——— `TimelineLayout` (`UI/TimelineLayout.swift:5`-`9`) and the shell's own heights ———

/// The ruler along the top of the lanes.
pub const RULER: f32 = 26.0;
/// The "add a track" band above the video tracks and below the audio ones.
pub const ZONE: f32 = 26.0;
/// The slit between two track rows.
pub const GAP: f32 = 1.0;
/// The band between the video and audio zones.
pub const DIVIDER: f32 = 9.0;
/// The track-header column.
pub const HEADER_WIDTH: f32 = 176.0;
/// The caption track's row, above the video tracks (`TimelineLayout.swift:28`). It is only there
/// when the sequence has captions: `captionSpace` (`:31`) answers `captionRow + gap`, or nothing.
pub const CAPTION_ROW: f32 = 30.0;
/// `TimelineViewState.rowHeight`'s default (`Model/EditorModel.swift:18`-`32`), within 30…110.
pub const ROW_HEIGHT: f32 = 62.0;
/// The toolbar above the ruler (`TimelinePanel.swift:35`).
pub const TOOLBAR: f32 = 44.0;
/// `RangeBarStyle.thickness` (`TimelinePanel.swift:199`), and the column beside the lanes.
pub const SCROLLBAR: f32 = 15.0;
pub const ROW_SCALE: f32 = 15.0;
/// `LetterToggle` / `MiniKey`: a 20 × 20 key.
pub const KEY: f32 = 20.0;
/// `GainPill` (`TimelinePanel.swift:748`).
pub const GAIN_W: f32 = 46.0;
pub const GAIN_H: f32 = 22.0;
/// `LevelMeter`: 6 wide (`TimelinePanel.swift:987`), 2 pt segments with 1 pt gaps.
pub const METER_W: f32 = 6.0;
/// The tick interval that wins is the first one at least this wide (`TimelineCanvas.swift:1753`).
const TICK_MIN_PX: f32 = 86.0;
/// The project's frame rate, for the ruler's tick table (`TimelineCanvas.swift:1746`).
const FPS: f32 = 30.0;

/// The tag the lane area is drawn under: the timeline registers it, [`crate::app`]'s `paint` fills
/// it. Distinct from the viewer's tag in [`crate::ui::screen`].
pub const LANES_TAG: u32 = 2;

/// The band the toolbar's canvas covers: the bar itself and the hairline under it, which
/// `draw_toolbar` paints at `TOOLBAR` and which a canvas of exactly `TOOLBAR` would clip away.
const TOOLBAR_BAND: f32 = TOOLBAR + 1.0;

/// One track's header. The panel keeps the model; this is what the column draws.
pub struct TrackHeader<'a> {
    pub name: &'a str,
    pub kind: ClipKind,
    pub muted: bool,
    pub solo: bool,
    pub locked: bool,
    pub hidden: bool,
    /// The level shown in the audio track's meter, 0…1. Zero asks the panel to read one off the
    /// track's clips, which is what the sample project does.
    pub level: f32,
    pub volume_db: f32,
}

/// One clip on a lane. `track` is the header's name, the way `clip.trackID` names its row.
#[derive(Debug, Clone)]
pub struct Clip<'a> {
    pub track: &'a str,
    /// Where the clip starts on the timeline, in seconds.
    pub start: f32,
    pub duration: f32,
    pub kind: ClipKind,
    pub name: &'a str,
    /// `Clip.speed`: 1 is normal, and the clip prints anything else as a percentage.
    pub speed: f32,
    pub selected: bool,
    /// Seconds of fade at each end; 0 leaves that end bare.
    pub fade_in: f32,
    pub fade_out: f32,
    /// The media can't be found, so the clip goes `offline` red instead of its own colour.
    pub offline: bool,
    /// The clip's own level trim, in dB, drawn as a line across the waveform.
    pub gain_db: f32,
    /// A key the caller uses to find the clip's media, handed back with the clip to [`Timeline::strip`]
    /// and [`Timeline::peaks`] so they can look up what to decode. Opaque here.
    pub media: Option<usize>,
}

impl<'a> Default for Clip<'a> {
    fn default() -> Clip<'a> {
        Clip {
            track: "",
            start: 0.0,
            duration: 1.0,
            kind: ClipKind::Video,
            name: "",
            speed: 1.0,
            selected: false,
            fade_in: 0.0,
            fade_out: 0.0,
            offline: false,
            gain_db: 0.0,
            media: None,
        }
    }
}

/// One caption on the caption row: the words shown together, and which of them is being said.
///
/// The row's own shape, deliberately not the transcribe module's: a caption's words and their
/// times are the engine's business, and the app flattens them into this before the panel sees
/// them, so the drawing code knows nothing of transcripts.
#[derive(Debug, Clone)]
pub struct CaptionBlock<'a> {
    /// Where the caption appears and goes, in timeline seconds.
    pub start: f32,
    pub end: f32,
    /// The words it shows, one space apart, in the order they are said.
    pub text: &'a str,
    /// Which of `text`'s words the playhead is on, if it is on one: that one draws in the accent.
    pub lit: Option<usize>,
}

/// One frame of a clip's strip: `width` × `height` non-premultiplied RGBA pixels, the layout
/// [`Frame::pixels_scaled`] takes.
///
/// It is not a [`cpui::Bitmap`] because cpui keeps a bitmap's pixels to itself (`Bitmap::rgba` is
/// `pub(crate)`), so an area painted through [`Frame`] cannot draw one. These are the bytes
/// `Bitmap::from_rgba` is handed, so a caller holding bitmaps converts one for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripCell {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Everything one frame of the panel draws.
pub struct Timeline<'a> {
    pub palette: Palette,
    pub lang: Lang,
    pub tracks: &'a [TrackHeader<'a>],
    pub clips: &'a [Clip<'a>],
    /// Seconds across the lane area.
    pub seconds_visible: f32,
    /// Horizontal scroll offset, in seconds at the left edge of the lane area.
    pub scroll_offset: f32,
    /// Total duration of the edit, in seconds, for sizing the horizontal scrollbar.
    pub total_duration: f32,
    /// The playhead, in seconds.
    pub playhead: f32,
    /// Optional In/Out range shown as a highlight bar on the ruler.
    pub in_point: Option<f32>,
    pub out_point: Option<f32>,
    /// Sequence markers `(time_seconds, tint_hex)` shown on the ruler.
    pub markers: &'a [(f32, u32)],
    /// Hover skim time, when Skim mode is active and pointer is over the lanes.
    pub skim_time: Option<f32>,
    /// Live vertical snap guide line time (drawn in white with top/bottom dots while dragging).
    pub snap_guide: Option<f32>,
    /// Highlighted target track name during cross-track drag.
    pub drop_track: Option<&'a str>,
    /// Translucent drag ghost rectangles `(track_name, start_s, duration_s)` while moving clips.
    pub drag_ghosts: &'a [(&'a str, f32, f32)],
    pub snapping: bool,
    pub sticky: bool,
    pub skimming: bool,
    pub tool_cut: bool,
    /// The media's own frames for a clip: `strip(clip, cells, width, height)` answers `cells`
    /// pictures of `width` × `height` pixels across the clip, `None` where ffmpeg had none.
    ///
    /// A closure rather than a cache so the drawing side knows nothing of `engine`: the app hands
    /// the timeline engine's strip cache and this module only calls it.
    pub strip: Option<&'a dyn Fn(&Clip<'_>, usize, u32, u32) -> Vec<Option<StripCell>>>,
    /// The clip's loudness: `peaks(clip, buckets)` answers `buckets` values, 0…1, across it.
    pub peaks: Option<&'a dyn Fn(&Clip<'_>, usize) -> Vec<f32>>,
    /// The caption row: the blocks to draw on it, in timeline seconds. `None` is a sequence with no
    /// caption track, which is what leaves the row out altogether and gives the tracks their height
    /// back (`TimelineLayout.captionSpace`, `UI/TimelineLayout.swift:31`).
    pub caption_blocks: Option<&'a [CaptionBlock<'a>]>,
}

impl Timeline<'_> {
    /// A number for everything [`paint_lanes`] reads.
    ///
    /// The lane area is a `custom_area` with a revision, so it is only redrawn when this changes:
    /// it has to cover every input, or the lanes would keep last frame's pixels.
    pub fn revision(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut colour = |c: Color| {
            for channel in [c.r, c.g, c.b, c.a] {
                channel.to_bits().hash(&mut hasher);
            }
        };
        let pal = self.palette;
        colour(pal.bg_c());
        colour(pal.lane_c());
        colour(pal.panel_c());
        colour(pal.accent_c());
        colour(pal.text_c());
        colour(pal.offline_c());
        for kind in [ClipKind::Video, ClipKind::Audio, ClipKind::Text, ClipKind::Solid, ClipKind::Image] {
            colour(pal.clip(kind));
        }
        self.seconds_visible.to_bits().hash(&mut hasher);
        self.scroll_offset.to_bits().hash(&mut hasher);
        self.playhead.to_bits().hash(&mut hasher);
        self.skim_time.map(f32::to_bits).hash(&mut hasher);
        self.snap_guide.map(f32::to_bits).hash(&mut hasher);
        self.drop_track.hash(&mut hasher);
        self.drag_ghosts.len().hash(&mut hasher);
        for &(tr, s, d) in self.drag_ghosts {
            tr.hash(&mut hasher);
            s.to_bits().hash(&mut hasher);
            d.to_bits().hash(&mut hasher);
        }
        for track in self.tracks {
            track.name.hash(&mut hasher);
            (track.kind as u8).hash(&mut hasher);
            for flag in [track.muted, track.solo, track.locked, track.hidden] {
                flag.hash(&mut hasher);
            }
            track.level.to_bits().hash(&mut hasher);
            track.volume_db.to_bits().hash(&mut hasher);
        }
        for clip in self.clips {
            clip.track.hash(&mut hasher);
            clip.name.hash(&mut hasher);
            (clip.kind as u8).hash(&mut hasher);
            for value in [clip.start, clip.duration, clip.speed, clip.fade_in, clip.fade_out] {
                value.to_bits().hash(&mut hasher);
            }
            clip.gain_db.to_bits().hash(&mut hasher);
            for flag in [clip.selected, clip.offline] {
                flag.hash(&mut hasher);
            }
            clip.media.hash(&mut hasher);
        }
        // The caption row: its blocks, and which word each one is lighting. The lit word follows
        // the playhead, so this is what repaints the lanes when the playhead crosses a word.
        match self.caption_blocks {
            None => 0u8.hash(&mut hasher),
            Some(blocks) => {
                1u8.hash(&mut hasher);
                blocks.len().hash(&mut hasher);
                for block in blocks {
                    block.start.to_bits().hash(&mut hasher);
                    block.end.to_bits().hash(&mut hasher);
                    block.text.hash(&mut hasher);
                    block.lit.hash(&mut hasher);
                }
            }
        }
        hasher.finish()
    }
}

/// Where the rows sit (`TimelineLayout.rows`, `UI/TimelineLayout.swift:33`-`54`).
struct Rows {
    /// The caption row's top, when the sequence has captions: it comes before everything else.
    caption: Option<f32>,
    /// The band that adds a video track, above the video rows.
    video_zone: f32,
    /// The band that adds an audio track, below the audio rows.
    audio_zone: f32,
    divider: f32,
    /// `(track index, top)` for every row, in the order they are drawn.
    rows: Vec<(usize, f32)>,
    /// The bottom of the last band.
    bottom: f32,
}

fn rows_for(tracks: &[TrackHeader<'_>], top: f32, captions: bool) -> Rows {
    let mut y = top;
    // The caption row, at the very top: `TimelineLayout.init` puts it before the video zone and
    // takes `captionRow + gap` off everything below it.
    let caption = captions.then(|| {
        let at = y;
        y += CAPTION_ROW + GAP;
        at
    });
    let video_zone = y;
    y += ZONE;
    let mut rows = Vec::with_capacity(tracks.len());
    // Video tracks stack upwards: the last one in the model is the top row.
    for i in (0..tracks.len()).rev() {
        if tracks[i].kind != ClipKind::Audio {
            rows.push((i, y));
            y += ROW_HEIGHT + GAP;
        }
    }
    let divider = y;
    y += DIVIDER;
    // Audio tracks read downwards.
    for (i, track) in tracks.iter().enumerate() {
        if track.kind == ClipKind::Audio {
            rows.push((i, y));
            y += ROW_HEIGHT + GAP;
        }
    }
    let audio_zone = y;
    Rows {
        caption,
        video_zone,
        audio_zone,
        divider,
        rows,
        bottom: y + ZONE,
    }
}

/// The horizontal spread of the lanes, in panel coordinates: where they start, where the scale
/// bar takes over, and how many pixels a second is.
struct Band {
    lane_x: f32,
    lane_right: f32,
    lane_w: f32,
    pps: f32,
}

impl Band {
    fn of(panel_w: f32, seconds_visible: f32) -> Band {
        let lane_x = HEADER_WIDTH;
        let lane_right = (panel_w - ROW_SCALE).max(lane_x + 1.0);
        let lane_w = (lane_right - lane_x).max(1.0);
        Band {
            lane_x,
            lane_right,
            lane_w,
            pps: lane_w / seconds_visible.max(0.001),
        }
    }
}

/// Actions triggered by clicking the timeline's toolbar or track headers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimelineAction {
    SelectTool,
    CutTool,
    ToggleSnap,
    ToggleSticky,
    ToggleSkim,
    Split,
    Delete,
    CloseGaps,
    ToggleTrackMute(usize),
    ToggleTrackSolo(usize),
    ToggleTrackLock(usize),
    AddVideoTrack,
    AddAudioTrack,
    ScrollTo(f32),
    ClipDissolve,
    ClipDuplicate,
    ClipDetachAudio,
    ClipFreeze,
    ClipReverse,
    ClipCopyGrade,
    ClipPasteGrade,
    ClipRippleDelete,
}

/// Lays the panel out: the toolbar, the ruler, the headers beside the lanes, and the scrollbar.
///
/// The lanes themselves are an area drawn by [`paint_lanes`] in `App::paint`, because a clip's
/// filmstrip is a bitmap and only a [`Frame`] puts pixels down.
pub fn draw(
    ui: &mut Ui<'_>,
    height: f32,
    timeline: &Timeline<'_>,
    extra_revision: u64,
    can_paste_grade: bool,
) -> Option<TimelineAction> {
    let t = timeline;
    let mut action = None;
    ui.column().w_fill().h(height).gap(0).children(|ui| {
        // The toolbar, and the hairline it draws along its own bottom edge.
        let tb_resp = ui
            .canvas(Sizing::FILL, TOOLBAR_BAND)
            .paint(|mut painter| paint_toolbar(&mut painter, t));
        if tb_resp.clicked() {
            let rect = tb_resp.rect();
            if let Some((px, _py)) = ui.pointer() {
                let lx = px - rect.x;
                // Dynamic chip boundaries matching both Chinese (narrower) and English labels.
                let (snap_end, sticky_end, skim_end) = match t.lang {
                    Lang::Zh => (142.0, 200.0, 258.0),
                    Lang::En => (146.0, 214.0, 280.0),
                };
                let (del_x, split_x) = match t.lang {
                    Lang::Zh => (rect.w - 72.0, rect.w - 114.0),
                    Lang::En => (rect.w - 86.0, rect.w - 134.0),
                };
                if (15.0..=45.0).contains(&lx) {
                    action = Some(TimelineAction::SelectTool);
                } else if (47.0..=77.0).contains(&lx) {
                    action = Some(TimelineAction::CutTool);
                } else if (88.0..=snap_end).contains(&lx) {
                    action = Some(TimelineAction::ToggleSnap);
                } else if (snap_end + 4.0..=sticky_end).contains(&lx) {
                    action = Some(TimelineAction::ToggleSticky);
                } else if (sticky_end + 4.0..=skim_end).contains(&lx) {
                    action = Some(TimelineAction::ToggleSkim);
                } else if lx >= rect.w - 30.0 {
                    action = Some(TimelineAction::CloseGaps);
                } else if lx >= del_x {
                    action = Some(TimelineAction::Delete);
                } else if lx >= split_x {
                    action = Some(TimelineAction::Split);
                }
            }
        }
        // The ruler, which runs over the header column too.
        ui.canvas(Sizing::FILL, RULER)
            .paint(|mut painter| paint_ruler(&mut painter, t));
        // The headers and the lanes, side by side.
        ui.row().w_fill().h_fill().gap(0).children(|ui| {
            let hdr_resp = ui
                .canvas(HEADER_WIDTH, Sizing::FILL)
                .paint(|mut painter| paint_header(&mut painter, t));
            if hdr_resp.clicked() && action.is_none() {
                let rect = hdr_resp.rect();
                if let Some((px, py)) = ui.pointer() {
                    let lx = px - rect.x;
                    let ly = py - rect.y;
                    let layout = rows_for(t.tracks, 0.0, t.caption_blocks.is_some());
                    if ly >= layout.video_zone && ly <= layout.video_zone + ZONE {
                        action = Some(TimelineAction::AddVideoTrack);
                    } else if ly >= layout.audio_zone && ly <= layout.audio_zone + ZONE {
                        action = Some(TimelineAction::AddAudioTrack);
                    } else {
                        for (track_idx, row_y) in layout.rows {
                            if ly >= row_y && ly <= row_y + ROW_HEIGHT {
                                let is_audio = t.tracks[track_idx].kind == ClipKind::Audio;
                                let mut bx = 12.0 + 24.0 + 3.0;
                                if is_audio {
                                    if lx >= bx && lx <= bx + KEY {
                                        action = Some(TimelineAction::ToggleTrackMute(track_idx));
                                    } else {
                                        bx += KEY + 3.0;
                                        if lx >= bx && lx <= bx + KEY {
                                            action =
                                                Some(TimelineAction::ToggleTrackSolo(track_idx));
                                        } else {
                                            bx += KEY + 3.0;
                                            if lx >= bx && lx <= bx + KEY {
                                                action = Some(TimelineAction::ToggleTrackLock(
                                                    track_idx,
                                                ));
                                            }
                                        }
                                    }
                                } else if lx >= bx && lx <= bx + KEY {
                                    action = Some(TimelineAction::ToggleTrackMute(track_idx));
                                } else {
                                    bx += KEY + 3.0;
                                    if lx >= bx && lx <= bx + KEY {
                                        action = Some(TimelineAction::ToggleTrackLock(track_idx));
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
            }
            let lanes_resp = ui
                .custom_area(LANES_TAG, Sizing::FILL, Sizing::FILL)
                .opaque()
                .revision(t.revision() ^ extra_revision)
                .response();
            let has_selection = t.clips.iter().any(|c| c.selected);
            let l = t.lang;
            ui.context_menu(&lanes_resp).children(|ui| {
                if ui
                    .menu_item(l.t("在播放头切割", "Split at Playhead"))
                    .shortcut(Shortcut::command('k'))
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::Split);
                }
                if ui
                    .menu_item(l.t("添加叠化转场", "Add Cross Dissolve"))
                    .shortcut(Shortcut::command('d'))
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipDissolve);
                }
                if ui
                    .menu_item(l.t("复制片段", "Duplicate"))
                    .shortcut(Shortcut::command('d').shift())
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipDuplicate);
                }
                if ui
                    .menu_item(l.t("音视频分离", "Detach Audio"))
                    .shortcut(Shortcut::command('l').shift())
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipDetachAudio);
                }
                if ui
                    .menu_item(l.t("插入定格帧", "Freeze Frame"))
                    .shortcut(Shortcut::new('f').alt())
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipFreeze);
                }
                if ui
                    .menu_item(l.t("切换倒放", "Reverse"))
                    .shortcut(Shortcut::new('r').alt())
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipReverse);
                }
                ui.menu_separator();
                if ui
                    .menu_item(l.t("复制调色", "Copy Grade"))
                    .shortcut(Shortcut::command('c').shift())
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipCopyGrade);
                }
                if ui
                    .menu_item(l.t("粘贴调色", "Paste Grade"))
                    .shortcut(Shortcut::command('v').shift())
                    .disabled(!has_selection || !can_paste_grade)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipPasteGrade);
                }
                ui.menu_separator();
                if ui
                    .menu_item(l.t("删除片段", "Delete"))
                    .danger()
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::Delete);
                }
                if ui
                    .menu_item(l.t("波纹删除", "Ripple Delete"))
                    .danger()
                    .disabled(!has_selection)
                    .clicked()
                {
                    action = Some(TimelineAction::ClipRippleDelete);
                }
            });
        });
        let sb_resp = ui
            .canvas(Sizing::FILL, SCROLLBAR)
            .paint(|mut painter| paint_scrollbar(&mut painter, t));
        if (sb_resp.pressed() || (sb_resp.hovered() && ui.input().down)) && action.is_none() {
            let rect = sb_resp.rect();
            if let Some((px, _py)) = ui.pointer() {
                let band = Band::of(rect.w, t.seconds_visible);
                let world = t
                    .total_duration
                    .max(t.seconds_visible * 1.25)
                    .max(t.scroll_offset + t.seconds_visible)
                    .max(1.0);
                let max_scroll = (world - t.seconds_visible).max(0.0);
                let frac = ((px - rect.x - band.lane_x) / band.lane_w).clamp(0.0, 1.0);
                let half_view = (t.seconds_visible * 0.5) / world;
                let norm = ((frac - half_view) / (1.0 - t.seconds_visible / world).max(1e-4))
                    .clamp(0.0, 1.0);
                action = Some(TimelineAction::ScrollTo(norm * max_scroll));
            }
        }
    });
    action
}

/// The toolbar's canvas: `draw_toolbar` unchanged, with the canvas's own width.
fn paint_toolbar(p: &mut Painter<'_>, t: &Timeline<'_>) {
    let w = p.size().0;
    draw_toolbar(p, t.palette, w, t);
}

/// The ruler's canvas. Its top is the panel's `TOOLBAR + 1`, so everything `draw_ruler` measures
/// from its own top is measured from `0.0` here.
fn paint_ruler(p: &mut Painter<'_>, t: &Timeline<'_>) {
    let pal = t.palette;
    let w = p.size().0;
    let band = Band::of(w, t.seconds_visible);

    p.rect(Rect::new(0.0, 0.0, w, RULER), pal.panel_c());
    draw_ruler(
        p,
        pal,
        w,
        band.lane_x,
        band.lane_right,
        band.lane_w,
        band.pps,
        t.scroll_offset,
        0.0,
    );

    // In/Out range highlight bar on the ruler (`TimelineCanvas.swift`).
    if t.in_point.is_some() || t.out_point.is_some() {
        let from = t.in_point.unwrap_or(0.0);
        let to = t.out_point.unwrap_or(t.total_duration.max(from));
        if to > from {
            let x0 = (band.lane_x + (from - t.scroll_offset) * band.pps).max(band.lane_x);
            let x1 = (band.lane_x + (to - t.scroll_offset) * band.pps).min(band.lane_right);
            if x1 > x0 {
                p.rect(
                    Rect::new(x0, 0.0, x1 - x0, 4.0),
                    pal.accent_c().alpha(0.75),
                );
            }
        }
    }

    // Sequence markers on the ruler.
    for &(mt, hex) in t.markers {
        let mx = band.lane_x + (mt - t.scroll_offset) * band.pps;
        if mx >= band.lane_x && mx <= band.lane_right {
            p.rounded(
                Rect::new(mx - 3.5, RULER - 11.0, 7.0, 7.0),
                2.0,
                Color::hex(hex),
            );
        }
    }

    p.rect(Rect::new(0.0, RULER - 1.0, w, 1.0), pal.stroke_c());
    // The ruler corner's right edge; the header canvas carries it on down.
    p.rect(Rect::new(band.lane_x - 1.0, 0.0, 1.0, RULER), pal.stroke_c());

    // The playhead's flag sits in the ruler (`PlayheadView`); its line runs on into the lanes.
    let head_x = band.lane_x + (t.playhead - t.scroll_offset) * band.pps;
    if head_x >= band.lane_x - 1.0 && head_x <= band.lane_right + 1.0 {
        draw_playhead(p, pal, head_x, 0.0, RULER);
    }
}

/// The header column's canvas: one cell per track, the two "add a track" bands, and the border
/// between the column and the lanes.
fn paint_header(p: &mut Painter<'_>, t: &Timeline<'_>) {
    let pal = t.palette;
    let (w, h) = p.size();
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let layout = rows_for(t.tracks, 0.0, t.caption_blocks.is_some());
    p.rect(Rect::new(0.0, 0.0, w, h), pal.bg_c());

    // The caption row's own header cell, above the track headers (`CaptionHeader`,
    // `TimelinePanel.swift`, named in `docs/spec-ui.md` §8).
    if let Some(y) = layout.caption {
        p.rect(Rect::new(0.0, y, HEADER_WIDTH, CAPTION_ROW), pal.panel_c());
        p.rect(Rect::new(0.0, y + CAPTION_ROW, HEADER_WIDTH, GAP), hairline(pal, false));
        p.text(
            Font::ui(10.5).weight(FontWeight::MEDIUM),
            (12.0, y + CAPTION_ROW * 0.5 - 7.0),
            "Captions",
            pal.text_dim_c(),
        );
    }

    for &(index, y) in &layout.rows {
        let track = &t.tracks[index];
        p.rect(Rect::new(0.0, y, HEADER_WIDTH, ROW_HEIGHT), pal.panel_c());
        p.rect(Rect::new(0.0, y + ROW_HEIGHT, HEADER_WIDTH, GAP), hairline(pal, false));
        draw_header(p, pal, t, track, y);
    }
    for (y, label) in [
        (layout.video_zone, t.lang.t("视频", "Video")),
        (layout.audio_zone, t.lang.t("音频", "Audio")),
    ] {
        p.rect(Rect::new(0.0, y, HEADER_WIDTH, ZONE), pal.bg_c());
        p.rect(Rect::new(0.0, y + ZONE - 1.0, HEADER_WIDTH, 1.0), hairline(pal, false));
        icons::draw(
            p,
            LineIcon::Plus,
            Rect::new(12.0, y + ZONE * 0.5 - 4.5, 9.0, 9.0),
            pal.text_faint_c(),
        );
        p.text(
            Font::ui(10.5),
            (26.0, y + ZONE * 0.5 - 6.5),
            label,
            pal.text_faint_c(),
        );
    }

    // The column's own right edge, which runs from under the ruler to the scrollbar.
    p.rect(Rect::new(HEADER_WIDTH - 1.0, 0.0, 1.0, h), pal.stroke_c());
}

/// The scrollbar's canvas: `draw_scrollbar` at its own height, so its top is `0`.
fn paint_scrollbar(p: &mut Painter<'_>, t: &Timeline<'_>) {
    let w = p.size().0;
    let band = Band::of(w, t.seconds_visible);
    draw_scrollbar(
        p,
        t.palette,
        w,
        SCROLLBAR,
        band.lane_x,
        band.lane_w,
        t.seconds_visible,
        t.scroll_offset,
        t.total_duration,
    );
}

// ——— The lanes, drawn into the frame ———

/// Paints the lane area: the row bands, the band between picture and sound, the clips and their
/// filmstrips and waveforms, the playhead's line and the scale bar down the right.
///
/// `rect` is the area's rectangle in the window; everything here is clipped to it, and each clip's
/// own artwork is clipped to the clip, which is what lets a filmstrip, a waveform or a fade run
/// past the edge of a clip that has been scrolled half out of view.
pub fn paint_lanes(frame: &mut Frame<'_>, rect: Rect, timeline: &Timeline<'_>) {
    let t = timeline;
    let pal = t.palette;
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let area = rect;
    let lane_x = rect.x;
    let lane_right = (rect.right() - ROW_SCALE).max(lane_x + 1.0);
    let lane_w = (lane_right - lane_x).max(1.0);
    let pps = lane_w / t.seconds_visible.max(0.001);
    let lanes_bottom = rect.bottom();
    let layout = rows_for(t.tracks, rect.y, t.caption_blocks.is_some());

    // The background, and the scale column at the right it also fills.
    frame.rect(area, pal.bg_c());

    // The caption row, above every lane: its captions as blocks of their words (`:1462`).
    if let Some(row_y) = layout.caption {
        draw_captions(frame, t, row_y, lane_x, lane_right, pps, area);
    }

    // The lanes: one band per track, a slit of background under each. A locked, hidden or muted
    // row sits back towards the background, as it does in the canvas (`:1463`).
    for &(index, y) in &layout.rows {
        let track = &t.tracks[index];
        let off = track.locked
            || if track.kind == ClipKind::Audio {
                track.muted
            } else {
                track.hidden
            };
        let mut lane = if off {
            pal.bg_c().mix(pal.lane_c(), 0.4)
        } else {
            pal.lane_c()
        };
        if t.drop_track == Some(track.name) {
            lane = lane.mix(pal.accent_c(), 0.14);
        }
        frame.rect(Rect::new(lane_x, y, lane_w, ROW_HEIGHT), lane);
        frame.rect(Rect::new(lane_x, y + ROW_HEIGHT, lane_w, GAP), hairline(pal, false));
    }
    // The band between the picture and the sound.
    frame.rect(Rect::new(lane_x, layout.divider, lane_w, DIVIDER), pal.bg_c());
    frame.rect(
        Rect::new(lane_x, layout.divider + DIVIDER - 1.0, lane_w, 1.0),
        hairline(pal, false),
    );

    // The clips.
    for &(index, y) in &layout.rows {
        let track = &t.tracks[index];
        for clip in t.clips.iter().filter(|c| c.track == track.name) {
            draw_clip(frame, t, clip, y, lane_x, lane_right, pps, area);
        }
    }

    // The empty timeline's hint, in the middle of the first video row (`TimelineCanvas.swift:1474`).
    if t.clips.is_empty() {
        let hint_font = Font::ui(11.5);
        let hint = t.lang.t(
            "拖入素材到此处，或在媒体库中双击添加",
            "Drag media here, or double-click it in the library",
        );
        let tw = frame.measure(hint_font, hint);
        let y = layout
            .rows
            .iter()
            .find(|(i, _)| t.tracks[*i].kind != ClipKind::Audio)
            .map(|(_, y)| *y)
            .unwrap_or(rect.y + ZONE);
        let x = lane_x + (lane_w - tw) * 0.5;
        text(frame, hint_font, (x, y + ROW_HEIGHT * 0.5 - 7.0), hint, pal.hint_c(), area);
    }

    // Translucent drag ghost previews while moving clips (`TimelineCanvas.swift:1444`).
    for &(ghost_track, g_start, g_dur) in t.drag_ghosts {
        if let Some(&(_, y)) = layout
            .rows
            .iter()
            .find(|(idx, _)| t.tracks[*idx].name == ghost_track)
        {
            let x0 = (lane_x + (g_start - t.scroll_offset) * pps).max(lane_x);
            let x1 = (lane_x + (g_start + g_dur - t.scroll_offset) * pps).min(lane_right);
            if x1 > x0 + 1.0 {
                let r = Rect::new(x0, y + 3.0, x1 - x0, ROW_HEIGHT - 6.0);
                frame.rounded(r, 6.0, pal.accent_c().alpha(0.28));
                frame.rect(Rect::new(r.x, r.y, r.w, 1.5), pal.text_c().alpha(0.85));
                frame.rect(
                    Rect::new(r.x, r.y + r.h - 1.5, r.w, 1.5),
                    pal.text_c().alpha(0.85),
                );
            }
        }
    }

    // White snap guide line with top/bottom ⌀6 dots when snapping hits an edge.
    if let Some(guide) = t.snap_guide {
        let gx = lane_x + (guide - t.scroll_offset) * pps;
        if gx >= lane_x && gx <= lane_right {
            let white = pal.ink_at(0.92);
            frame.rect(Rect::new(gx - 0.5, rect.y, 1.0, lanes_bottom - rect.y), white);
            frame.rounded(Rect::new(gx - 3.0, rect.y + 2.0, 6.0, 6.0), 3.0, white);
            frame.rounded(
                Rect::new(gx - 3.0, lanes_bottom - 8.0, 6.0, 6.0),
                3.0,
                white,
            );
        }
    }

    // The skim line, when Skimming is enabled and pointer is over the lanes.
    if let Some(skim) = t.skim_time {
        let sx = lane_x + (skim - t.scroll_offset) * pps;
        if sx >= lane_x && sx <= lane_right {
            frame.rect(
                Rect::new(sx - 0.5, rect.y, 1.0, lanes_bottom - rect.y),
                pal.ink_at(0.55),
            );
        }
    }

    // The playhead's line, over every lane. Its flag is drawn by the ruler.
    let head_x = lane_x + (t.playhead - t.scroll_offset) * pps;
    if head_x >= lane_x - 1.0 && head_x <= lane_right + 1.0 {
        frame.rect(
            Rect::new(head_x - 0.75, rect.y, 1.5, lanes_bottom - rect.y),
            pal.accent_c(),
        );
    }

    draw_scale_bar(frame, pal, lane_right, rect.y, lanes_bottom, &layout);
}

// ——— The caption row (`TimelineCanvas.swift:1687`) ———

/// The caption row: a band of lane, and one chip per caption across it.
///
/// Each chip is its caption's words, and the chip under the playhead is the one being heard: it
/// sits a shade towards the accent and wears an accent edge, and inside it the word being said is
/// written in the accent (`drawCaptions`, `:1687`-`1722`).
fn draw_captions(
    frame: &mut Frame<'_>,
    t: &Timeline<'_>,
    row_y: f32,
    lane_x: f32,
    lane_right: f32,
    pps: f32,
    area: Rect,
) {
    let Some(blocks) = t.caption_blocks else {
        return;
    };
    let pal = t.palette;
    let lane_w = (lane_right - lane_x).max(1.0);

    // The row's own band, and the slit of background under it, as every track row has.
    frame.rect(Rect::new(lane_x, row_y, lane_w, CAPTION_ROW), pal.lane_c());
    frame.rect(Rect::new(lane_x, row_y + CAPTION_ROW, lane_w, GAP), hairline(pal, false));

    if blocks.is_empty() {
        // Nothing to show: the row says why, as the canvas does (`:1689`-`1695`).
        let font = Font::ui(11.5);
        let hint = "No speech heard in the captioned clips";
        text(
            frame,
            font,
            (lane_x + 12.0, row_y + CAPTION_ROW * 0.5 - 7.0),
            hint,
            pal.hint_c(),
            area,
        );
        return;
    }

    let font = Font::ui(10.5).weight(FontWeight::MEDIUM);
    let head = t.playhead;
    for block in blocks {
        let left = lane_x + (block.start - t.scroll_offset) * pps;
        let right = left + ((block.end - block.start) * pps).max(2.0);
        // Cull with the 4 pt slack the clips are culled with.
        if right <= lane_x - 4.0 || left >= lane_right + 4.0 {
            continue;
        }
        // `captionRect` then `insetBy(dx: min(0.5, w/4), dy: 3)`: a round end stays square where
        // the lane cuts it.
        let cut_left = left < lane_x;
        let cut_right = right > lane_right;
        let x0 = left.max(lane_x) + if cut_left { 0.0 } else { 0.5 };
        let x1 = right.min(lane_right) - if cut_right { 0.0 } else { 0.5 };
        let r = Rect::new(x0, row_y + 3.0, (x1 - x0).max(1.0), CAPTION_ROW - 6.0);
        let radius = 5.0f32.min(r.w * 0.5);
        let playing = head >= block.start && head < block.end;

        let fill = if playing {
            pal.raised_c().mix(pal.accent_c(), 0.16)
        } else {
            pal.raised_c()
        };
        frame.rect_corners(r, [radius; 4], fill, area);

        // The words, inside the chip and cut by it.
        if r.w > 18.0 {
            frame.within(r, |frame| {
                draw_caption_words(
                    frame,
                    font,
                    (r.x.max(lane_x) + 6.0, r.y + r.h * 0.5 - 7.0),
                    block.text,
                    block.lit,
                    pal.text_dim_c(),
                    pal.accent_c(),
                    area,
                );
            });
        }
        if playing {
            outline(frame, r, radius, 1.0, pal.accent_c(), area);
        }
    }
}

/// Writes a caption's words: the ones not being said in `quiet`, the one that is in `loud`.
///
/// The runs are byte ranges of the whole text, drawn with [`Frame::text_in`], so they share one
/// layout: the light word lands exactly where it would in the whole line, spacing and all.
fn draw_caption_words(
    frame: &mut Frame<'_>,
    font: Font,
    at: (f32, f32),
    words: &str,
    lit: Option<usize>,
    quiet: Color,
    loud: Color,
    area: Rect,
) {
    let Some(lit) = lit else {
        text(frame, font, at, words, quiet, area);
        return;
    };
    let baseline = baseline_of(frame, font, at.1);

    // The words, and the spaces between them, as (byte range, is-a-word).
    let mut runs: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
    let mut start = 0usize;
    let mut space: Option<bool> = None;
    for (i, ch) in words.char_indices() {
        let now = ch.is_whitespace();
        match space {
            None => {
                space = Some(now);
                start = i;
            }
            Some(was) if was != now => {
                runs.push((start..i, !was));
                space = Some(now);
                start = i;
            }
            _ => {}
        }
    }
    if let Some(was) = space {
        runs.push((start..words.len(), !was));
    }

    let mut pen = at.0;
    let mut word = 0usize;
    for (range, is_word) in runs {
        let colour = if is_word && word == lit { loud } else { quiet };
        pen = frame.text_in(font, (pen, baseline), words, range, colour, area);
        if is_word {
            word += 1;
        }
    }
}

// ——— The toolbar (`UI/TimelinePanel.swift:35`-`195`) ———

fn draw_toolbar(p: &mut Painter<'_>, pal: Palette, w: f32, t: &Timeline<'_>) {
    p.rect(Rect::new(0.0, 0.0, w, TOOLBAR), pal.panel_c());
    p.rect(Rect::new(0.0, TOOLBAR, w, 1.0), hairline(pal, false));

    // The two tools in their well: 30 × 24 keys in a 9 pt rounded tray.
    let tray_y = (TOOLBAR - 30.0) * 0.5;
    p.rounded(Rect::new(12.0, tray_y, 68.0, 30.0), 9.0, pal.bg_c());
    tool_key(p, pal, 15.0, tray_y + 3.0, !t.tool_cut, LineIcon::CursorArrow);
    tool_key(p, pal, 47.0, tray_y + 3.0, t.tool_cut, LineIcon::Scissors);

    // Snap / Sticky / Skim: a dot that lights in the accent, then the name.
    let chip_y = (TOOLBAR - 24.0) * 0.5;
    let mut x = 88.0;
    for (on, name) in [
        (t.snapping, t.lang.t("吸附", "Snap")),
        (t.sticky, t.lang.t("粘滞", "Sticky")),
        (t.skimming, t.lang.t("掠览", "Skim")),
    ] {
        x = toggle_chip(p, pal, x, chip_y, on, name) + 8.0;
    }

    // Split, Delete and close-gaps, on the right.
    let action_font = Font::ui(11.5).weight(FontWeight::MEDIUM);
    let mut rx = w - 12.0;
    icons::draw(
        p,
        LineIcon::ArrowLeftRight,
        Rect::new(rx - 14.0, TOOLBAR * 0.5 - 7.0, 14.0, 14.0),
        pal.text_dim_c(),
    );
    rx -= 14.0 + 10.0;
    for label in [t.lang.t("删除", "Delete"), t.lang.t("切割", "Split")] {
        let tw = p.measure(action_font, label);
        let bx = rx - tw - 9.0;
        if t.clips.iter().all(|c| !c.selected) {
            // `TextAction` dims to 0.4 when there is nothing to act on.
            p.text(action_font, (bx, chip_y + 5.0), label, pal.text_dim_c().alpha(0.4));
        } else {
            p.text(action_font, (bx, chip_y + 5.0), label, pal.text_dim_c());
        }
        rx = bx - 9.0;
    }
}

fn tool_key(p: &mut Painter<'_>, pal: Palette, x: f32, y: f32, on: bool, icon: LineIcon) {
    let rect = Rect::new(x, y, 30.0, 24.0);
    if on {
        p.rounded(rect, 6.0, pal.raised_c());
        ring(p, rect, 6.0, 1.0, pal.ink_at(0.10));
    }
    icons::draw(
        p,
        icon,
        Rect::new(x + 8.5, y + 5.5, 13.0, 13.0),
        if on { pal.text_c() } else { pal.text_dim_c() },
    );
}

/// A `ToggleChip`: 24 high, 7 pt rounded, an accent dot when it is on (`TimelinePanel.swift:145`).
fn toggle_chip(p: &mut Painter<'_>, pal: Palette, x: f32, y: f32, on: bool, name: &str) -> f32 {
    let font = Font::ui(11.5).weight(FontWeight::MEDIUM);
    let w = 9.0 + 5.0 + 6.0 + p.measure(font, name) + 9.0;
    if on {
        p.rounded(Rect::new(x, y, w, 24.0), 7.0, pal.raised_c());
    }
    // The dot is a round square: the canvas draws circles as outlines, so a 5 pt rounded rect is
    // the only way to get a filled dot (`p.circle` with width 0 draws nothing).
    p.rounded(
        Rect::new(x + 9.0, y + 9.5, 5.0, 5.0),
        2.5,
        if on { pal.accent_c() } else { pal.text_faint_c().alpha(0.9) },
    );
    p.text(
        font,
        (x + 20.0, y + 5.5),
        name,
        if on { pal.text_c() } else { pal.text_dim_c() },
    );
    x + w
}

// ——— The ruler (`TimelineCanvas.swift:1739`) ———

fn draw_ruler(
    p: &mut Painter<'_>,
    pal: Palette,
    _w: f32,
    lane_x: f32,
    lane_right: f32,
    lane_w: f32,
    pps: f32,
    scroll_offset: f32,
    ruler_top: f32,
) {
    // A tick a second until one of them would crowd the ruler, then the next rung up.
    let f = 1.0 / FPS;
    let steps: [(f32, i32); 20] = [
        (f, 1),
        (2.0 * f, 2),
        (5.0 * f, 5),
        (10.0 * f, 5),
        (1.0, 4),
        (2.0, 4),
        (5.0, 5),
        (10.0, 5),
        (15.0, 3),
        (30.0, 6),
        (60.0, 6),
        (120.0, 4),
        (300.0, 5),
        (600.0, 5),
        (900.0, 3),
        (1800.0, 6),
        (3600.0, 6),
        (7200.0, 4),
        (18000.0, 5),
        (36000.0, 5),
    ];
    let mut step = steps[steps.len() - 1];
    for candidate in steps {
        if candidate.0 * pps >= TICK_MIN_PX && (candidate.0 >= 1.0 || candidate.0 < 0.5) {
            step = candidate;
            break;
        }
    }
    let (major, subdivisions) = step;
    if major <= 0.0 {
        return;
    }

    let font = mono_font(10.0);
    let label_top = ruler_top + 5.0;
    let start_t = scroll_offset.max(0.0);
    let end_t = start_t + lane_w / pps;
    let mut k = (start_t / major).floor().max(0.0) as i32;
    while (k as f32) * major <= end_t + 1e-3 {
        let t = k as f32 * major;
        let px = (lane_x + (t - start_t) * pps).round();
        if px >= lane_x - 1.0 && px <= lane_right {
            p.rect(
                Rect::new(px, ruler_top + RULER - 9.0, 1.0, 8.0),
                pal.ink_at(0.28),
            );
            let label = short_time(t);
            if px + 5.0 + p.measure(font, &label) < lane_right {
                p.text(font, (px + 5.0, label_top), label, pal.text_faint_c());
            }
        }
        if subdivisions > 1 {
            for j in 1..subdivisions {
                let mt = t + major * j as f32 / subdivisions as f32;
                let mx = (lane_x + (mt - start_t) * pps).round();
                if mx < lane_x {
                    continue;
                }
                if mx > lane_right {
                    break;
                }
                p.rect(
                    Rect::new(mx, ruler_top + RULER - 5.0, 1.0, 4.0),
                    pal.ink_at(0.13),
                );
            }
        }
        k += 1;
    }
}

/// `Timecode.short` (`Timecode.swift`): minutes and seconds, with hours when there are any.
fn short_time(t: f32) -> String {
    let secs = t.max(0.0).round() as i32;
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ——— The track headers (`TimelinePanel.swift:470`-`813`) ———

fn draw_header(
    p: &mut Painter<'_>,
    pal: Palette,
    t: &Timeline<'_>,
    track: &TrackHeader<'_>,
    y: f32,
) {
    let audio = track.kind == ClipKind::Audio;
    let cy = y + ROW_HEIGHT * 0.5;
    let name_top = cy - 7.0;
    let off = if audio {
        track.muted
    } else {
        track.hidden
    } || track.locked;

    // The name, 24 wide, then the badges.
    p.text(
        mono_font(11.5).weight(FontWeight::SEMIBOLD),
        (12.0, name_top),
        track.name,
        if off { pal.text_faint_c() } else { pal.text_c() },
    );
    let mut x = 12.0 + 24.0 + 3.0;
    if audio {
        x = letter_key(p, pal, x, cy, "M", track.muted) + 3.0;
        x = letter_key(p, pal, x, cy, "S", track.solo) + 3.0;
    } else {
        key_box(p, pal, x, cy);
        icons::draw(
            p,
            if track.hidden {
                LineIcon::EyeSlash
            } else {
                LineIcon::Eye
            },
            Rect::new(x + 4.0, cy - 5.0, 12.0, 10.0),
            if track.hidden {
                pal.text_faint_c()
            } else {
                pal.text_dim_c()
            },
        );
        x += KEY + 3.0;
    }
    key_box(p, pal, x, cy);
    icons::draw(
        p,
        if track.locked {
            LineIcon::Lock
        } else {
            LineIcon::Unlock
        },
        Rect::new(x + 5.5, cy - 6.0, 9.0, 12.0),
        if track.locked {
            pal.text_dim_c()
        } else {
            pal.text_faint_c()
        },
    );

    if !audio {
        return;
    }

    // The gain pill, right-aligned before the meter.
    let meter_x = HEADER_WIDTH - 6.0 - METER_W;
    let pill = Rect::new(meter_x - 3.0 - GAIN_W, cy - GAIN_H * 0.5, GAIN_W, GAIN_H);
    p.rounded(pill, 6.0, pal.field_c());
    let db_text = format_db(track.volume_db);
    let db_font = mono_font(10.0);
    let dw = p.measure(db_font, &db_text);
    p.text(
        db_font,
        (pill.x + (GAIN_W - dw) * 0.5, cy - 6.0),
        db_text,
        if track.volume_db.abs() > 0.05 {
            pal.text_c()
        } else {
            pal.text_dim_c()
        },
    );

    // The meter: 2 pt segments up from the bottom, the top of it in the alert colour.
    let level = if track.level > 0.0 {
        track.level.min(1.0)
    } else {
        track_level(t, track.name)
    };
    let bar_top = y + 8.0;
    let bar_h = ROW_HEIGHT - 16.0;
    let segments = (bar_h / 3.0).max(1.0) as i32;
    for i in 0..segments {
        let fraction = (i as f32 + 0.5) / segments as f32;
        let lit = fraction <= level;
        let colour = if lit {
            if fraction > 0.82 {
                pal.accent_c()
            } else {
                pal.meter_low_c()
            }
        } else {
            pal.well_c()
        };
        p.rect(
            Rect::new(
                meter_x,
                bar_top + bar_h - (i as f32 + 1.0) * 3.0,
                METER_W,
                2.0,
            ),
            colour,
        );
    }
}

/// The 20 × 20 well behind a `MiniKey`.
fn key_box(p: &mut Painter<'_>, pal: Palette, x: f32, cy: f32) {
    p.rounded(Rect::new(x, cy - KEY * 0.5, KEY, KEY), 5.0, pal.field_c());
}

/// `LetterToggle`: M and S, filled with the text colour when they are on.
fn letter_key(p: &mut Painter<'_>, pal: Palette, x: f32, cy: f32, letter: &str, on: bool) -> f32 {
    let rect = Rect::new(x, cy - KEY * 0.5, KEY, KEY);
    p.rounded(rect, 5.0, if on { pal.text_c() } else { pal.field_c() });
    let font = Font::ui(10.0).weight(FontWeight::BOLD);
    let w = p.measure(font, letter);
    p.text(
        font,
        (x + (KEY - w) * 0.5, cy - 6.5),
        letter,
        if on { pal.on_text_c() } else { pal.text_dim_c() },
    );
    x + KEY
}

/// `formatDB` (`Project.swift`): one decimal, a real minus sign, −∞ at the bottom of the fader.
fn format_db(db: f32) -> String {
    if db <= -59.5 {
        return "−∞".to_owned();
    }
    let text = format!("{:.1}", db.abs());
    if db < -0.05 {
        format!("−{text}")
    } else if db > 0.05 {
        format!("+{text}")
    } else {
        text
    }
}

/// The meter's level when the panel isn't given one: how loud the track's clips run, averaged.
fn track_level(t: &Timeline<'_>, name: &str) -> f32 {
    let (mut sum, mut n) = (0.0f32, 0u32);
    for clip in t
        .clips
        .iter()
        .filter(|c| c.track == name && c.kind == ClipKind::Audio)
    {
        let seed = seed_of(clip.name);
        for i in 0..24 {
            let at = clip.start + clip.duration * (i as f32 + 0.5) / 24.0;
            sum += envelope(at, seed) * db_gain(clip.gain_db);
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        (sum / n as f32 * 0.92).clamp(0.0, 0.95)
    }
}

// ——— The clips (`TimelineCanvas.swift:1902`-`2102`) ———

#[allow(clippy::too_many_arguments)]
fn draw_clip(
    frame: &mut Frame<'_>,
    t: &Timeline<'_>,
    clip: &Clip<'_>,
    row_y: f32,
    lane_x: f32,
    lane_right: f32,
    pps: f32,
    area: Rect,
) {
    let pal = t.palette;
    let left = lane_x + (clip.start - t.scroll_offset) * pps;
    let right = left + (clip.duration * pps).max(1.0);
    // Cull what the lane can't show, with the 4 pt slack the canvas keeps (`:1905`).
    if right <= lane_x - 4.0 || left >= lane_right + 4.0 {
        return;
    }
    // `insetBy(dx: 0, dy: 2)` then `insetBy(dx: min(0.5, w/4), dy: 0)`, cut to the lane.
    let cut_left = left < lane_x;
    let cut_right = right > lane_right;
    let x0 = left.max(lane_x) + if cut_left { 0.0 } else { 0.5 };
    let x1 = right.min(lane_right) - if cut_right { 0.0 } else { 0.5 };
    let r = Rect::new(x0, row_y + 2.0, (x1 - x0).max(1.0), ROW_HEIGHT - 4.0);
    let radius = 7.0f32.min(r.w * 0.5);

    let base = if clip.offline {
        pal.offline_c()
    } else {
        pal.clip(clip.kind)
    };
    // A clamped end is a cut, not an edge: its corners stay square.
    let round = radius;
    let radii = [
        if cut_left { 0.0 } else { round },
        if cut_right { 0.0 } else { round },
        if cut_right { 0.0 } else { round },
        if cut_left { 0.0 } else { round },
    ];
    frame.rect_corners(r, radii, base, area);

    // What goes on the clip: pictures, bars, a colour, or nothing. Held inside the clip by
    // `within`, which is what the canvas had to fake by drawing spans and masking corners.
    frame.within(r, |frame| {
        match clip.kind {
            ClipKind::Video | ClipKind::Image => {
                if !clip.offline {
                    draw_filmstrip(frame, t, r, clip, area);
                }
            }
            ClipKind::Audio => draw_wave(frame, t, r, clip, lane_x, pps),
            ClipKind::Solid => frame.rect(
                Rect::new(r.x, r.y + r.h - 5.0, r.w, 5.0),
                pal.clip_type(ClipKind::Solid),
            ),
            ClipKind::Text => {}
        }

        // The strip the name sits on: pictures get a dark band across their top (`:1964`).
        if r.w > 26.0 && r.h > 20.0 && matches!(clip.kind, ClipKind::Video | ClipKind::Image) {
            frame.rect(Rect::new(r.x, r.y, r.w, 17.0), Color::hex(0x000000).alpha(0.45));
        }
    });

    // The name, and what has been done to the clip.
    if r.w > 26.0 && r.h > 20.0 {
        let font = Font::ui(10.5).weight(FontWeight::SEMIBOLD);
        let mut label = String::from(clip.name);
        if (clip.speed - 1.0).abs() > 0.001 {
            label.push_str(&format!("   {}%", (clip.speed * 100.0).round() as i32));
        }
        if clip.kind == ClipKind::Audio && clip.gain_db.abs() > 0.05 {
            label.push_str(&format!("   {}", format_db(clip.gain_db)));
        }
        let mut lx = r.x.max(0.0) + 8.0;
        if r.w > 36.0 && clip.fade_in > 0.0 {
            lx = lx.max(fade_handle_x(r, clip.fade_in, true, pps) + 10.0);
        }
        let room = r.x + r.w - 8.0 - lx;
        let shown = fit(frame, font, &label, room);
        if !shown.is_empty() {
            text(frame, font, (lx, r.y + 2.5), &shown, pal.text_c().alpha(0.95), area);
        }
    }

    // Text and solid clips carry their glyph on the right, as the design draws them.
    match clip.kind {
        ClipKind::Text => clip_glyph(frame, r, pal, true, area),
        ClipKind::Solid => clip_glyph(frame, r, pal, false, area),
        _ => {}
    }

    // Fades, over the picture: a dark wedge under a white curve (`:2009`).
    if clip.fade_in > 0.0 {
        draw_fade(frame, r, clip.fade_in * pps, true, area);
    }
    if clip.fade_out > 0.0 {
        draw_fade(frame, r, clip.fade_out * pps, false, area);
    }

    // The gain line across an audio clip (`:2036`).
    if clip.kind == ClipKind::Audio && r.w > 8.0 && clip.gain_db.abs() > 0.05 {
        let y = (r.y + gain_norm(clip.gain_db) * r.h).round() + 0.5;
        frame.rect(Rect::new(r.x, y, r.w, 1.0), Color::hex(0xFFFFFF).alpha(0.5));
    }

    // The artwork squares off the rounded corners of the fill; put them back before the edge goes
    // on, over the lane the clip sits on.
    if radius > 0.5 {
        mask_corners(frame, r, radius, pal.lane_c());
    }
    let (edge, width) = if clip.selected {
        (pal.selection_c(), 1.5)
    } else {
        (pal.clip_stroke_c(), 1.0)
    };
    outline(frame, r, radius, width, edge, area);
}

/// The `TextFrameIcon` / `SolidIcon` a text or solid clip wears, quiet and right-aligned.
fn clip_glyph(frame: &mut Frame<'_>, r: Rect, pal: Palette, text_clip: bool, area: Rect) {
    let box_w = 14.0;
    if r.w < box_w + 16.0 {
        return;
    }
    let rect = Rect::new(
        r.x + r.w - box_w - 8.0,
        r.y + r.h - box_w - 7.0,
        box_w,
        box_w,
    );
    let colour = pal.ink_at(0.32);
    // `icons::draw_text_frame` and `draw_solid_frame`, in the frame's own primitives.
    let pen = 1.3;
    frame.rounded(rect, 2.2, colour);
    if text_clip {
        let inner = Rect::new(
            rect.x + pen,
            rect.y + pen,
            (rect.w - pen * 2.0).max(0.0),
            (rect.h - pen * 2.0).max(0.0),
        );
        let scale = inner.w.min(inner.h) / 16.0;
        let ox = inner.x + (inner.w - 16.0 * scale) * 0.5;
        let oy = inner.y + (inner.h - 16.0 * scale) * 0.5;
        let at = |(x, y): (f32, f32)| (ox + x * scale, oy + y * scale);
        let (a, b, c, d) = (
            at((3.0, 13.5)),
            at((7.0, 2.5)),
            at((9.0, 2.5)),
            at((13.0, 13.5)),
        );
        let (e, f) = (at((4.6, 9.5)), at((11.4, 9.5)));
        let shapes = [
            Stroke::Line(a.0, a.1, b.0, b.1),
            Stroke::Line(b.0, b.1, c.0, c.1),
            Stroke::Line(c.0, c.1, d.0, d.1),
            Stroke::Line(e.0, e.1, f.0, f.1),
        ];
        frame.stroke(&shapes, 1.2, colour, area);
    } else {
        let inner = Rect::new(
            rect.x + pen + 1.1,
            rect.y + pen + 1.1,
            (rect.w - (pen + 1.1) * 2.0).max(0.0),
            (rect.h - (pen + 1.1) * 2.0).max(0.0),
        );
        frame.rounded(inner, 1.0, colour);
    }
}

/// `drawFilmstrip` (`:2182`): frames a tile wide, each with a 1 pt seam, only the visible ones.
///
/// With [`Timeline::strip`] the tiles are the media's own frames; without it, or where ffmpeg had
/// no picture for a cell, the tile falls back to the painted stand-in.
fn draw_filmstrip(frame: &mut Frame<'_>, t: &Timeline<'_>, r: Rect, clip: &Clip<'_>, area: Rect) {
    let tile = (r.h * 1.15).max(28.0);
    let end = r.x + r.w;
    let cells = match t.strip {
        Some(strip) => {
            let count = ((r.w / tile).ceil() as usize).max(1);
            let scale = frame.scale();
            let pw = ((tile * scale).round() as u32).max(1);
            let ph = ((r.h * scale).round() as u32).max(1);
            strip(clip, count, pw, ph)
        }
        None => Vec::new(),
    };
    let art = art_for(clip.name);
    let seed = seed_of(clip.name);
    let mut x = r.x;
    let mut index = 0usize;
    while x < end {
        let frame_end = (x + tile - 1.0).min(end);
        let start = x.max(r.x);
        if frame_end > start {
            let cell = Rect::new(start, r.y, frame_end - start, r.h);
            match cells.get(index).and_then(Option::as_ref) {
                Some(picture) => frame.pixels_scaled(
                    cell,
                    picture.width,
                    picture.height,
                    &picture.pixels,
                    area,
                ),
                None => draw_frame(
                    frame,
                    cell,
                    art,
                    seed.wrapping_add((index as u32).wrapping_mul(2654435761)),
                    area,
                ),
            }
        }
        if frame_end < end {
            frame.rect(
                Rect::new(frame_end, r.y, 1.0, r.h),
                Color::hex(0x000000).alpha(0.35),
            );
        }
        x += tile;
        index += 1;
    }
}

/// The three looks the sample media stands in for, until the media's own frames are there.
#[derive(Clone, Copy, PartialEq)]
enum Art {
    Sunset,
    Ridge,
    Interior,
}

fn art_for(name: &str) -> Art {
    if name.contains("Golden") {
        Art::Sunset
    } else if name.contains("Ridge") {
        Art::Ridge
    } else if name.contains("Interview") {
        Art::Interior
    } else {
        match seed_of(name) % 3 {
            0 => Art::Sunset,
            1 => Art::Ridge,
            _ => Art::Interior,
        }
    }
}

fn draw_frame(frame: &mut Frame<'_>, r: Rect, art: Art, seed: u32, area: Rect) {
    if r.w < 0.5 || r.h < 1.0 {
        return;
    }
    match art {
        Art::Sunset => {
            bands(frame, r, 0.0, 0.46, 0xE9D7C2, 0xD7A77E, 5, area);
            bands(frame, r, 0.46, 1.0, 0x8A5A3C, 0x2A1D16, 6, area);
        }
        Art::Ridge => {
            bands(frame, r, 0.0, 0.42, 0x78899A, 0xA6B3BD, 4, area);
            // A ridge line drawn as columns, so its top wanders like a horizon.
            let ground = r.y + r.h * 0.64;
            let mut x = r.x;
            while x < r.x + r.w {
                let phase = seed as f32 * 0.001;
                let top = r.y
                    + r.h
                        * (0.24
                            + 0.10 * (x * 0.09 + phase).sin()
                            + 0.06 * (x * 0.31 + phase * 2.0).sin());
                frame.rect(
                    Rect::new(x, top, 3.0, (ground - top).max(0.0)),
                    Color::hex(0x414C56),
                );
                x += 3.0;
            }
            bands(frame, r, 0.64, 1.0, 0x45503F, 0x1C2019, 3, area);
        }
        Art::Interior => {
            bands(frame, r, 0.0, 1.0, 0x1B1D22, 0x2B2F38, 6, area);
            // Someone sitting in the dark: shoulders, then a face.
            let cx = r.x + r.w * 0.44;
            let cy = r.y + r.h * 0.44;
            frame.rounded(
                Rect::new(
                    cx - r.h * 0.24,
                    cy + r.h * 0.04,
                    r.h * 0.48,
                    r.h * 0.55,
                ),
                6.0,
                Color::hex(0x24262B),
            );
            let face = r.h * 0.15;
            frame.rounded(
                Rect::new(cx - face * 0.5, cy - face * 0.5, face, face),
                face * 0.5,
                Color::hex(0x584C46),
            );
        }
    }
}

/// A vertical run of flat bands between two colours, which is the gradient the canvas can't do.
fn bands(
    frame: &mut Frame<'_>,
    r: Rect,
    from: f32,
    to: f32,
    top: u32,
    bottom: u32,
    count: i32,
    _area: Rect,
) {
    let (a, b) = (Color::hex(top), Color::hex(bottom));
    for i in 0..count {
        let t0 = from + (to - from) * i as f32 / count as f32;
        let t1 = from + (to - from) * (i as f32 + 1.0) / count as f32;
        let y = r.y + r.h * t0;
        let h = (r.h * (t1 - t0)).max(1.0);
        frame.rect(
            Rect::new(r.x, y, r.w, h + 0.6),
            a.mix(b, (i as f32 + 0.5) / count as f32),
        );
    }
}

/// `drawWaveform` (`:2251`): bars a bar apart, mirrored about the middle, with headroom.
///
/// With [`Timeline::peaks`] the bars are the media's own loudness; without it the painted swell
/// stands in, as it does for the sample project's missing files.
fn draw_wave(
    frame: &mut Frame<'_>,
    t: &Timeline<'_>,
    r: Rect,
    clip: &Clip<'_>,
    lane_x: f32,
    pps: f32,
) {
    if r.h <= 8.0 {
        return;
    }
    let gain = db_gain(clip.gain_db);
    let colour = Color::hex(0xDCDCD8).alpha(0.72);
    let mid = r.y + r.h * 0.5;
    let room = (r.h * 0.5 - 2.0).max(1.0) * 0.95;
    let step = 3.0;
    let mut x = r.x + 4.0;
    let end = r.x + r.w - 2.0;

    if let Some(peaks) = t.peaks {
        let buckets = (((end - x) / step).ceil() as usize).max(1);
        let values = peaks(clip, buckets);
        if values.iter().any(|value| *value > 0.0) {
            let mut index = 0;
            while x < end {
                let value = values.get(index).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                let h = (value * gain * room).max(0.75);
                frame.rect(Rect::new(x, mid - h, 1.6, h * 2.0), colour);
                x += step;
                index += 1;
            }
            return;
        }
    }

    let seed = seed_of(clip.name);
    while x < end {
        let at = (x - lane_x) / pps;
        let h = (envelope(at, seed) * gain * room).max(0.75);
        frame.rect(Rect::new(x, mid - h, 1.6, h * 2.0), colour);
        x += step;
    }
}

/// A clip's loudness at `t`, 0…1: a slow swell, a faster one, and a little grit, all keyed off the
/// clip's name so the same clip always draws the same shape.
fn envelope(t: f32, seed: u32) -> f32 {
    let s = (seed % 101) as f32 * 0.37;
    let a = (t * 1.9 + s).sin().abs();
    let b = (t * 0.43 + s * 0.7).sin().abs();
    let grit = ((t * 7.3 + s).sin() * (t * 3.1 + s * 0.6).cos()).abs();
    ((0.30 + 0.54 * a) * (0.60 + 0.40 * b) * (0.70 + 0.30 * grit)).clamp(0.0, 1.0)
}

fn db_gain(db: f32) -> f32 {
    if db <= -59.5 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// `gainNorm` (`:378`): where 0 dB sits on an audio clip, 0.3 of its height down.
fn gain_norm(db: f32) -> f32 {
    if db >= 0.0 {
        0.3 - (db / 12.0) * 0.2
    } else {
        0.3 + (-db / 60.0) * 0.62
    }
}

/// `fadeHandleX` (`:373`): where the little circle sits, kept 6 pt inside the clip.
fn fade_handle_x(r: Rect, seconds: f32, fade_in: bool, pps: f32) -> f32 {
    let x = if fade_in {
        r.x + seconds * pps
    } else {
        r.x + r.w - seconds * pps
    };
    x.clamp(r.x + 6.0, (r.x + r.w - 6.0).max(r.x + 6.0))
}

/// A fade: the darkening closed off under a white curve, sampled the way `drawClip` does (`:2009`).
fn draw_fade(frame: &mut Frame<'_>, r: Rect, width: f32, fade_in: bool, area: Rect) {
    if width <= 0.5 {
        return;
    }
    let edge = if fade_in { r.x } else { r.x + r.w };
    let dir = if fade_in { 1.0 } else { -1.0 };
    let end = (edge + dir * width).clamp(r.x, r.x + r.w);
    let (from, to) = if edge <= end { (edge, end) } else { (end, edge) };

    // The shade: a column per point, from the curve up to the clip's top edge.
    let mut x = from;
    while x < to {
        let n = ((x + 0.5 - edge) * dir / width).clamp(0.0, 1.0);
        let y = r.y + r.h - smooth(n) * r.h;
        let top = y.min(r.y + r.h);
        if top > r.y {
            frame.rect(
                Rect::new(x, r.y, 1.0, top - r.y),
                Color::hex(0x000000).alpha(0.55),
            );
        }
        x += 1.0;
    }

    // The curve itself, as one polyline of short segments.
    let steps = 24;
    let mut shapes = Vec::with_capacity(steps);
    let mut previous: Option<(f32, f32)> = None;
    for i in 0..=steps {
        let n = i as f32 / steps as f32;
        let point = (edge + dir * n * width, r.y + r.h - smooth(n) * r.h);
        if let Some(last) = previous {
            shapes.push(Stroke::Line(last.0, last.1, point.0, point.1));
        }
        previous = Some(point);
    }
    frame.stroke(&shapes, 1.0, Color::hex(0xFFFFFF).alpha(0.85), area);
}

/// `FadeCurve.smooth` (`Project.swift:105`).
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

// ——— The playhead and the scrollbars ———

fn draw_playhead(p: &mut Painter<'_>, pal: Palette, x: f32, ruler_top: f32, bottom: f32) {
    let accent = pal.accent_c();
    p.rect(Rect::new(x - 0.75, ruler_top, 1.5, bottom - ruler_top), accent);
    // The flag: an 11 wide shoulder that comes to a point (`PlayheadView`, `:13`-`41`).
    let top = ruler_top + 4.0;
    p.rect(Rect::new(x - 5.5, top, 11.0, 5.0), accent);
    for i in 0..4 {
        let w = 11.0 * (1.0 - (i as f32 + 1.0) / 5.0);
        p.rect(Rect::new(x - w * 0.5, top + 5.0 + i as f32, w.max(1.0), 1.0), accent);
    }
}

/// The vertical handle on the right: how much of the track stack is in view. Every row fits here,
/// so it runs the height the rows take up rather than the whole column.
fn draw_scale_bar(
    frame: &mut Frame<'_>,
    pal: Palette,
    x: f32,
    top: f32,
    bottom: f32,
    layout: &Rows,
) {
    frame.rect(Rect::new(x, top, ROW_SCALE, bottom - top), pal.bg_c());
    frame.rect(Rect::new(x, top, 1.0, bottom - top), pal.stroke_c());
    let thumb_top = top + 3.0;
    let thumb_h = (layout.bottom - top - 3.0).clamp(28.0, (bottom - top - 6.0).max(28.0));
    let (thumb_x, thumb_w) = (x + 4.0, ROW_SCALE - 8.0);
    frame.rounded(
        Rect::new(thumb_x, thumb_top, thumb_w, thumb_h),
        thumb_w * 0.5,
        pal.ink_at(0.07),
    );
}

/// `ZoomScrollBar` (`TimelinePanel.swift:292`): the bar is the whole edit, the thumb the view.
/// The model's scroll lives outside this drawing, so the thumb is sized from the viewport against
/// a nominal world a shade under twice as long as the window.
fn draw_scrollbar(
    p: &mut Painter<'_>,
    pal: Palette,
    w: f32,
    h: f32,
    lane_x: f32,
    lane_w: f32,
    seconds_visible: f32,
    scroll_offset: f32,
    total_duration: f32,
) {
    let top = h - SCROLLBAR;
    p.rect(Rect::new(0.0, top, w, SCROLLBAR), pal.bg_c());
    p.rect(Rect::new(0.0, top, w, 1.0), pal.stroke_c());

    let world = total_duration
        .max(seconds_visible * 1.25)
        .max(scroll_offset + seconds_visible)
        .max(1.0);
    let len = (lane_w * (seconds_visible / world).clamp(0.05, 1.0)).max(28.0);
    let max_scroll = (world - seconds_visible).max(0.0);
    let frac = if max_scroll > 1e-4 {
        (scroll_offset / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let travel = (lane_w - len - 6.0).max(0.0);
    let x = lane_x + 3.0 + frac * travel;
    let cy = top + SCROLLBAR * 0.5;
    p.rounded(
        Rect::new(x, cy - 5.0, len, 10.0),
        5.0,
        pal.ink_at(0.24),
    );
    for grip in [x, x + len] {
        p.rounded(Rect::new(grip - 5.5, cy - 5.5, 11.0, 11.0), 5.5, pal.bg_c());
        p.circle((grip, cy), 5.5, 2.0, pal.ink_at(0.6));
    }
}

// ——— Drawing tools: the canvas's, and their frame equivalents ———

/// A rounded outline: four edges with the corners run as short arcs.
fn ring(p: &mut Painter<'_>, r: Rect, radius: f32, width: f32, colour: Color) {
    let rad = radius.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
    if rad < 0.75 {
        p.rect(Rect::new(r.x, r.y, r.w, width), colour);
        p.rect(Rect::new(r.x, r.y + r.h - width, r.w, width), colour);
        p.rect(Rect::new(r.x, r.y, width, r.h), colour);
        p.rect(Rect::new(r.x + r.w - width, r.y, width, r.h), colour);
        return;
    }
    p.rect(Rect::new(r.x + rad, r.y, r.w - rad * 2.0, width), colour);
    p.rect(Rect::new(r.x + rad, r.y + r.h - width, r.w - rad * 2.0, width), colour);
    p.rect(Rect::new(r.x, r.y + rad, width, r.h - rad * 2.0), colour);
    p.rect(Rect::new(r.x + r.w - width, r.y + rad, width, r.h - rad * 2.0), colour);
    let stroke_r = rad - width * 0.5;
    let corners = [
        (r.x + rad, r.y + rad, std::f32::consts::PI),
        (r.x + r.w - rad, r.y + rad, 1.5 * std::f32::consts::PI),
        (r.x + r.w - rad, r.y + r.h - rad, 0.0),
        (r.x + rad, r.y + r.h - rad, 0.5 * std::f32::consts::PI),
    ];
    for (cx, cy, start) in corners {
        let steps = 4;
        let mut previous: Option<(f32, f32)> = None;
        for i in 0..=steps {
            let angle = start + std::f32::consts::FRAC_PI_2 * (i as f32 / steps as f32);
            let point = (cx + stroke_r * angle.cos(), cy + stroke_r * angle.sin());
            if let Some(last) = previous {
                p.line(last, point, width, colour);
            }
            previous = Some(point);
        }
    }
}

/// The same outline into the frame: one inset rounded rectangle, stroked.
///
/// `Painter` has no rounded stroke, so the canvas runs four edges and four arcs; a frame can say
/// it outright. The rectangle is inset by half the pen so the stroke stays inside `r`, where the
/// canvas's edge rectangles put it.
fn outline(frame: &mut Frame<'_>, r: Rect, radius: f32, width: f32, colour: Color, area: Rect) {
    let rad = radius.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
    if rad < 0.75 {
        frame.rect(Rect::new(r.x, r.y, r.w, width), colour);
        frame.rect(Rect::new(r.x, r.y + r.h - width, r.w, width), colour);
        frame.rect(Rect::new(r.x, r.y, width, r.h), colour);
        frame.rect(Rect::new(r.x + r.w - width, r.y, width, r.h), colour);
        return;
    }
    let half = width * 0.5;
    let inset = Rect::new(
        r.x + half,
        r.y + half,
        (r.w - width).max(0.0),
        (r.h - width).max(0.0),
    );
    let outline = Stroke::rounded_rect(inset, (rad - half).max(0.0));
    frame.stroke(&outline, width, colour, area);
}

/// Paints the four corner notches of `r` back to `colour`: the artwork fills the rectangle the
/// rounded fill left open.
fn mask_corners(frame: &mut Frame<'_>, r: Rect, radius: f32, colour: Color) {
    let steps = radius.ceil() as i32;
    for i in 0..steps {
        let dy = i as f32 + 0.5;
        let d = radius - dy;
        if d <= 0.0 {
            continue;
        }
        let gap = radius - (radius * radius - d * d).max(0.0).sqrt();
        if gap <= 0.0 {
            continue;
        }
        let y = r.y + i as f32;
        let bottom = r.y + r.h - 1.0 - i as f32;
        frame.rect(Rect::new(r.x, y, gap, 1.0), colour);
        frame.rect(Rect::new(r.x + r.w - gap, y, gap, 1.0), colour);
        frame.rect(Rect::new(r.x, bottom, gap, 1.0), colour);
        frame.rect(Rect::new(r.x + r.w - gap, bottom, gap, 1.0), colour);
    }
}

/// Draws `text` as the canvas would at `cpui::Painter::text`: `(x, top)` of the line, not the
/// baseline, so the two paths put a label in the same place.
fn text(frame: &mut Frame<'_>, font: Font, at: (f32, f32), text: &str, colour: Color, area: Rect) {
    let baseline = baseline_of(frame, font, at.1);
    frame.text(font, (at.0, baseline), text, colour, area);
}

/// Where the baseline sits under a line's top, on the renderer's pixel grid.
fn baseline_of(frame: &Frame<'_>, font: Font, top: f32) -> f32 {
    let scale = frame.scale();
    let ascent = frame.metrics(font).ascent;
    round_half_up((top + ascent) * scale) / scale
}

/// Rounds half up, as the renderer positions text: halves go away from zero.
fn round_half_up(value: f32) -> f32 {
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// Cuts `text` to `max_w`, with an ellipsis. The canvas can't clip a string, so this does.
fn fit(frame: &mut Frame<'_>, font: Font, text: &str, max_w: f32) -> String {
    if max_w <= 6.0 || text.is_empty() {
        return String::new();
    }
    if frame.measure(font, text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if frame.measure(font, &candidate) <= max_w && mid < chars.len() {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        return String::new();
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push('…');
    out
}

/// A stable number for a name, so a clip's painted waveform doesn't change between frames.
fn seed_of(name: &str) -> u32 {
    let mut hash = 2166136261u32;
    for byte in name.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash
}
