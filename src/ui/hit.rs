//! Hit testing and the pointer gestures of the timeline: what the cursor is over, and what a
//! press, a drag and a release mean for the selection, the playhead and the clips.
//!
//! `UI/TimelineCanvas.swift` settles all of this inside the file that draws the clips; here it is
//! split off, so the rules can be exercised without a window. Nothing in this module paints and
//! nothing reads a clock: every function is a pure function of the model, a [`TimelineGeometry`]
//! and the pointer, and every decision a gesture makes comes back in a [`GestureStep`] for the
//! caller to apply.
//!
//! The numbers are the Swift ones:
//!
//! - A clip's edge is grabbable within 6 pt of it, and a clip too narrow to hold two edges is
//!   trimmed from whichever side the pointer is nearer.
//! - The ruler band seeks the playhead, on the project's frame grid.
//! - A clip drag keeps its starting geometry and reports the edit once on release.
//! - A trim keeps a whole frame, `1.0 / fps`, and takes the source with it when the head moves.
//! - A drag sticks to the clips' edges, the playhead and zero within 6 pt, measured in pixels.
//!
//! Times are seconds throughout, x is pixels from the left edge of the panel, and `pps` is pixels
//! per second, the way the lanes are scaled.

#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};

use crate::model::clip::Clip;
use crate::model::id::Uuid;
use crate::model::project::Project;
use crate::ui::timeline::{
    CAPTION_ROW, DIVIDER, GAP, HEADER_WIDTH, ROW_HEIGHT, RULER, TOOLBAR, ZONE,
};

/// How close to a clip's edge the pointer has to be to grab it, in points.
pub const EDGE_PT: f32 = 6.0;
/// How close a dragged edge has to come to a snap point before it sticks, in points.
pub const SNAP_PT: f32 = 6.0;

// ——— The geometry ———

/// One track's band on the lanes. `y` is the top of the row, and the row is `height` tall; the slit
/// of background under it belongs to no row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackRowGeometry {
    pub track: Uuid,
    pub y: f32,
    pub height: f32,
}

impl TrackRowGeometry {
    /// Whether `y` is inside the row, the top edge included and the bottom edge not.
    pub fn contains(&self, y: f32) -> bool {
        y >= self.y && y < self.y + self.height
    }
}

/// The geometry of one region of the timeline, as the panel laid it out, so that hit testing never
/// has to guess where a lane is. `rows` is in drawing order, top to bottom: the video tracks from
/// the top one down to V1, then the audio tracks from A1 down.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineGeometry {
    /// Where the lanes start; the header column is to the left of it.
    pub lane_x: f32,
    /// Pixels per second.
    pub pps: f32,
    /// The top of the lane area, which is the bottom of the ruler.
    pub top: f32,
    /// Horizontal scroll offset in seconds at the left edge of the lane area.
    pub scroll_offset: f64,
    pub rows: Vec<TrackRowGeometry>,
}

impl TimelineGeometry {
    /// The geometry the panel would compute for `project` at this scale. `TimelineLayout.rows`
    /// (`UI/TimelineLayout.swift:33`-`54`): a band for adding a video track, the video rows stacked
    /// upwards from V1, the divider, then the audio rows downwards from A1.
    pub fn new(project: &Project, lane_x: f32, pps: f32, top: f32) -> TimelineGeometry {
        let mut rows =
            Vec::with_capacity(project.video_tracks.len() + project.audio_tracks.len());
        // A project with captions has the caption lane above the tracks; every row below it sits
        // that much lower. (`TimelineLayout.swift:35`, `captionSpace`.)
        let mut y = top + ZONE;
        if project.captions.is_some() {
            y += CAPTION_ROW + GAP;
        }
        for track in project.video_tracks.iter().rev() {
            rows.push(TrackRowGeometry {
                track: track.id,
                y,
                height: ROW_HEIGHT,
            });
            y += ROW_HEIGHT + GAP;
        }
        y += DIVIDER;
        for track in project.audio_tracks.iter() {
            rows.push(TrackRowGeometry {
                track: track.id,
                y,
                height: ROW_HEIGHT,
            });
            y += ROW_HEIGHT + GAP;
        }
        TimelineGeometry {
            lane_x,
            pps,
            top,
            scroll_offset: 0.0,
            rows,
        }
    }

    /// The geometry with custom vertical scroll (`scroll_y`) and track row height (`row_height`,
    /// clamped to `30..=110`), matching `RowScaleBar` (`TL-048`).
    pub fn from_project_layout(
        project: &Project,
        pps: f32,
        top: f32,
        scroll_y: f32,
        row_height: f32,
    ) -> TimelineGeometry {
        let rh = row_height.clamp(30.0, 110.0);
        let mut rows =
            Vec::with_capacity(project.video_tracks.len() + project.audio_tracks.len());
        let mut y = top - scroll_y + ZONE;
        if project.captions.is_some() {
            y += CAPTION_ROW + GAP;
        }
        for track in project.video_tracks.iter().rev() {
            rows.push(TrackRowGeometry {
                track: track.id,
                y,
                height: rh,
            });
            y += rh + GAP;
        }
        y += DIVIDER;
        for track in project.audio_tracks.iter() {
            rows.push(TrackRowGeometry {
                track: track.id,
                y,
                height: rh,
            });
            y += rh + GAP;
        }
        TimelineGeometry {
            lane_x: HEADER_WIDTH,
            pps,
            top,
            scroll_offset: 0.0,
            rows,
        }
    }

    /// The geometry with the lanes starting where the header column ends.
    pub fn from_project(project: &Project, pps: f32, top: f32) -> TimelineGeometry {
        TimelineGeometry::new(project, HEADER_WIDTH, pps, top)
    }

    /// Sets the horizontal scroll offset in seconds.
    pub fn with_scroll(mut self, scroll_offset: f64) -> TimelineGeometry {
        self.scroll_offset = scroll_offset.max(0.0);
        self
    }

    /// Seconds to pixels, accounting for horizontal scroll offset.
    pub fn x_of(&self, t: f64) -> f32 {
        self.lane_x + (t - self.scroll_offset) as f32 * self.pps
    }

    /// Pixels to seconds, accounting for horizontal scroll offset.
    pub fn t_at(&self, x: f32) -> f64 {
        if self.pps <= 1e-6 {
            return 0.0;
        }
        self.scroll_offset + ((x - self.lane_x) / self.pps) as f64
    }

    /// Returns the track ID whose row contains `y`, if any.
    pub fn track_at_y(&self, y: f32) -> Option<Uuid> {
        self.rows
            .iter()
            .find(|row| row.contains(y))
            .map(|row| row.track)
    }

    /// The band a track is drawn in.
    pub fn row(&self, track: Uuid) -> Option<&TrackRowGeometry> {
        self.rows.iter().find(|row| row.track == track)
    }
}

// ——— The hit ———

/// Where the pointer landed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// The ruler: dragging it moves the playhead.
    Ruler,
    /// A track's empty lane: a click clears the selection and a drag starts a marquee.
    Empty { track: Uuid, at: f64 },
    /// The middle of a clip.
    ClipBody { clip: Uuid, at: f64 },
    /// The left edge of a clip, inside [`EDGE_PT`].
    ClipHead { clip: Uuid },
    /// The right edge of a clip, inside [`EDGE_PT`].
    ClipTail { clip: Uuid },
    /// The toolbar above the ruler, with the x the button lookup needs.
    Toolbar(f32),
    /// Nothing this module owns: the header column, or outside the panel.
    Outside,
}

impl Hit {
    /// The clip under the pointer, if there is one.
    pub fn clip(&self) -> Option<Uuid> {
        match *self {
            Hit::ClipBody { clip, .. } | Hit::ClipHead { clip } | Hit::ClipTail { clip } => {
                Some(clip)
            }
            _ => None,
        }
    }
}

/// What the pointer is over. `pointer` is in panel pixels, `geometry` is what the panel drew.
pub fn hit_test(project: &Project, geometry: &TimelineGeometry, pointer: (f32, f32)) -> Hit {
    let (x, y) = pointer;
    let ruler_top = geometry.top - RULER;
    let toolbar_top = ruler_top - TOOLBAR;
    if y < toolbar_top {
        return Hit::Outside;
    }
    if y < ruler_top {
        return Hit::Toolbar(x);
    }
    // The header column owns everything left of the lanes, the ruler included.
    if x < geometry.lane_x {
        return Hit::Outside;
    }
    if y < geometry.top {
        return Hit::Ruler;
    }
    let Some(row) = geometry.rows.iter().find(|row| row.contains(y)) else {
        // The slit under a row, the divider, and the band under the last audio track.
        return Hit::Outside;
    };
    let at = geometry.t_at(x).max(0.0);

    // The clips are drawn in model order, so the last one to cover the point is on top.
    // Clips on locked tracks cannot be picked or manipulated (`TimelineCanvas.swift:427`).
    if project.is_locked(row.track) {
        return Hit::Empty {
            track: row.track,
            at,
        };
    }
    let mut covering: Option<&Clip> = None;
    for clip in project.clips.iter().rev() {
        if clip.track_id == row.track && at >= clip.start && at <= clip.end() {
            covering = Some(clip);
            break;
        }
    }
    let Some(clip) = covering else {
        return Hit::Empty {
            track: row.track,
            at,
        };
    };

    let head_x = geometry.x_of(clip.start);
    let tail_x = geometry.x_of(clip.end());
    if tail_x - head_x <= EDGE_PT * 2.0 {
        // Too narrow for two edges of their own: the nearer edge wins, and the middle is the body.
        let to_head = (x - head_x).abs();
        let to_tail = (tail_x - x).abs();
        if to_head < to_tail {
            Hit::ClipHead { clip: clip.id }
        } else if to_tail < to_head {
            Hit::ClipTail { clip: clip.id }
        } else {
            Hit::ClipBody {
                clip: clip.id,
                at,
            }
        }
    } else if (x - head_x).abs() <= EDGE_PT {
        Hit::ClipHead { clip: clip.id }
    } else if (x - tail_x).abs() <= EDGE_PT {
        Hit::ClipTail { clip: clip.id }
    } else {
        Hit::ClipBody {
            clip: clip.id,
            at,
        }
    }
}

// ——— The gesture ———

/// Which gesture is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GestureKind {
    #[default]
    None,
    /// The ruler is held: the playhead follows.
    Playhead,
    /// The body of a clip is held: the clips move.
    MoveClips,
    /// A left edge is held.
    TrimHead,
    /// A right edge is held.
    TrimTail,
    /// Empty lane: the rubber band.
    Marquee,
}

/// What one event of a gesture asks the editor to do. Everything is optional, so a gesture only
/// reports the parts that changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GestureStep {
    /// The new selection, when the gesture replaced it.
    pub select: Option<Vec<Uuid>>,
    /// The playhead's new position, in seconds.
    pub seek: Option<f64>,
    /// These clips move by this many seconds. Applied on release, not during the drag.
    pub move_by: Option<(Vec<Uuid>, f64)>,
    /// `(clip, new start, new duration)` for a trim.
    pub trim: Option<(Uuid, f64, f64)>,
}

impl GestureStep {
    /// Whether the step asks for anything at all.
    pub fn is_empty(&self) -> bool {
        self.select.is_none()
            && self.seek.is_none()
            && self.move_by.is_none()
            && self.trim.is_none()
    }
}

/// One gesture, from press to release. The struct holds what the drag needs but the model no
/// longer offers once the pointer is moving: the lane's origin and scale, the frame rate, where the
/// press landed, the clips' shapes at that moment, and the neighbours that bound them.
#[derive(Debug)]
pub struct Gesture {
    kind: GestureKind,
    lane_x: f32,
    pps: f32,
    fps: f64,
    scroll_offset: f64,
    press: (f32, f32),
    /// The press time, in seconds.
    anchor: f64,
    /// `(clip, start, duration)` as they were when the edge was grabbed.
    origin: Vec<(Uuid, f64, f64)>,
    /// Every unlocked clip's shape at press, for the marquee: `(clip, track, start, end, link_id)`.
    snapshot: Vec<(Uuid, Uuid, f64, f64, Option<Uuid>)>,
    /// Selection preserved when extending a marquee with `Shift`.
    marquee_base: Vec<Uuid>,
    /// The rows at press, for the marquee's vertical band: `(track, y, height)`.
    rows: Vec<(Uuid, f32, f32)>,
    last_move: f64,
    last_trim: Option<(Uuid, f64, f64)>,
    dragging_clip: bool,
}

impl Gesture {
    pub fn new() -> Gesture {
        Gesture {
            kind: GestureKind::None,
            lane_x: HEADER_WIDTH,
            pps: 1.0,
            fps: 30.0,
            scroll_offset: 0.0,
            press: (0.0, 0.0),
            anchor: 0.0,
            origin: Vec::new(),
            snapshot: Vec::new(),
            marquee_base: Vec::new(),
            rows: Vec::new(),
            last_move: 0.0,
            last_trim: None,
            dragging_clip: false,
        }
    }

    pub fn kind(&self) -> GestureKind {
        self.kind
    }

    pub fn is_active(&self) -> bool {
        self.kind != GestureKind::None
    }

    /// Where the lanes start. A marquee needs it, and so does every conversion from x to time; the
    /// header column's width is only right until the panel is laid out.
    pub fn set_lane_x(&mut self, lane_x: f32) {
        self.lane_x = lane_x;
    }

    /// Adopts the panel's geometry: the lanes' origin, the scale, and the rows the marquee spans.
    /// Call it before [`Gesture::press`]; without it the marquee compares on x alone.
    pub fn set_geometry(&mut self, geometry: &TimelineGeometry) {
        self.lane_x = geometry.lane_x;
        self.pps = geometry.pps;
        self.scroll_offset = geometry.scroll_offset;
        self.rows = geometry
            .rows
            .iter()
            .map(|row| (row.track, row.y, row.height))
            .collect();
    }

    pub fn set_scroll_offset(&mut self, offset: f64) {
        self.scroll_offset = offset;
    }

    /// The same, for a gesture that is being built in one expression.
    pub fn with_geometry(mut self, geometry: &TimelineGeometry) -> Gesture {
        self.set_geometry(geometry);
        self
    }

    /// While moving clips, returns `(origin_clips, raw_delta)` for live ghost & snap-line rendering.
    pub fn move_preview(&self) -> Option<(&[(Uuid, f64, f64)], f64)> {
        if self.kind == GestureKind::MoveClips && self.dragging_clip {
            Some((&self.origin, self.last_move))
        } else {
            None
        }
    }

    pub fn trim_preview(&self) -> Option<(Uuid, f64, f64)> {
        self.last_trim
    }

    /// Live marquee selection rectangle in window coordinates (`TL-016`).
    pub fn marquee_rect(&self, pointer: (f32, f32)) -> Option<cpui::Rect> {
        if self.kind != GestureKind::Marquee {
            return None;
        }
        let x0 = self.press.0.min(pointer.0);
        let y0 = self.press.1.min(pointer.1);
        let x1 = self.press.0.max(pointer.0);
        let y1 = self.press.1.max(pointer.1);
        if (x1 - x0) < 3.0 && (y1 - y0) < 3.0 {
            return None;
        }
        Some(cpui::Rect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// The clips this gesture is holding, in press order.
    pub fn ids(&self) -> Vec<Uuid> {
        self.origin.iter().map(|(id, _, _)| *id).collect()
    }

    /// Press: what was hit decides which gesture runs, and the step reports what it changed — the
    /// click's selection, or the playhead's new place.
    pub fn press(
        &mut self,
        project: &Project,
        hit: &Hit,
        pointer: (f32, f32),
        pps: f32,
    ) -> GestureStep {
        self.press_with_selection(project, hit, pointer, pps, &[], false)
    }

    pub fn press_with_selection(
        &mut self,
        project: &Project,
        hit: &Hit,
        pointer: (f32, f32),
        pps: f32,
        selected: &[Uuid],
        extend: bool,
    ) -> GestureStep {
        if pps > 1e-6 {
            self.pps = pps;
        }
        self.kind = GestureKind::None;
        self.fps = project.fps.max(1.0);
        self.press = pointer;
        self.anchor = self.time_of(pointer.0);
        self.origin.clear();
        self.snapshot.clear();
        self.marquee_base.clear();
        self.last_move = 0.0;
        self.last_trim = None;
        self.dragging_clip = false;

        let mut step = GestureStep::default();
        match *hit {
            Hit::Ruler => {
                self.kind = GestureKind::Playhead;
                let seek = self.on_frame(self.anchor.max(0.0));
                step.seek = Some(seek);
            }
            Hit::Toolbar(_) | Hit::Outside => {}
            Hit::Empty { .. } => {
                self.kind = GestureKind::Marquee;
                self.snapshot = project
                    .clips
                    .iter()
                    .filter(|clip| !project.is_locked(clip.track_id))
                    .map(|clip| (clip.id, clip.track_id, clip.start, clip.end(), clip.link_id))
                    .collect();
                if extend {
                    self.marquee_base = selected.to_vec();
                    step.select = Some(self.marquee_base.clone());
                } else {
                    self.marquee_base.clear();
                    step.select = Some(Vec::new());
                }
            }
            Hit::ClipBody { .. } | Hit::ClipHead { .. } | Hit::ClipTail { .. } => {
                // The hit names a clip the project may already have dropped.
                let Some(found) = hit.clip().and_then(|id| project.clip(id)) else {
                    return step;
                };
                if project.is_locked(found.track_id) {
                    return step;
                }
                let id = found.id;
                let group = crate::model::edit::linked_unlocked(project, &[id]);
                if group.is_empty() {
                    return step;
                }
                if extend && group.iter().any(|id| selected.contains(id)) {
                    step.select = Some(selected.iter().copied().filter(|id| !group.contains(id)).collect());
                    return step;
                }
                let mut ids = vec![id];
                if extend || group.iter().any(|id| selected.contains(id)) {
                    ids.extend_from_slice(selected);
                }
                let mut expanded = crate::model::edit::linked_unlocked(project, &ids);
                expanded.retain(|other| *other != id);
                expanded.insert(0, id);
                self.kind = match *hit {
                    Hit::ClipBody { .. } => GestureKind::MoveClips,
                    Hit::ClipHead { .. } => GestureKind::TrimHead,
                    _ => GestureKind::TrimTail,
                };
                self.origin = expanded.iter().filter_map(|id| project.clip(*id))
                    .map(|clip| (clip.id, clip.start, clip.duration)).collect();
                step.select = Some(expanded);
            }
        }
        step
    }

    /// Drag the playhead or selection immediately. A clip's edit remains pending until release.
    pub fn drag(&mut self, pointer: (f32, f32), pps: f32) -> GestureStep {
        if pps > 1e-6 {
            self.pps = pps;
        }
        let mut step = GestureStep::default();
        if matches!(self.kind, GestureKind::MoveClips | GestureKind::TrimHead | GestureKind::TrimTail)
            && !self.dragging_clip
        {
            if (pointer.0 - self.press.0).hypot(pointer.1 - self.press.1) <= 3.0 {
                return step;
            }
            self.dragging_clip = true;
        }
        let delta = self.time_of(pointer.0) - self.anchor;
        match self.kind {
            GestureKind::None => {}
            GestureKind::Playhead => {
                let seek = self.on_frame((self.anchor + delta).max(0.0));
                step.seek = Some(seek);
            }
            GestureKind::MoveClips => {
                self.last_move = delta;
            }
            GestureKind::TrimHead => {
                if let Some(&(id, start, duration)) = self.origin.first() {
                    let end = start + duration;
                    let new_start = self.on_frame(start + delta);
                    let trim = (id, new_start, end - new_start);
                    self.last_trim = (new_start != start).then_some(trim);
                }
            }
            GestureKind::TrimTail => {
                if let Some(&(id, start, duration)) = self.origin.first() {
                    let end = self.on_frame(start + duration + delta);
                    let trim = (id, start, end - start);
                    self.last_trim = (end != start + duration).then_some(trim);
                }
            }
            GestureKind::Marquee => {
                step.select = Some(self.marquee(pointer));
            }
        }
        step
    }

    /// Release: the drag's result, which is the point a move or a trim is written to the project —
    /// a drag of a whole group is one edit, not one edit per frame.
    pub fn release(&mut self) -> GestureStep {
        let mut step = GestureStep::default();
        match self.kind {
            GestureKind::MoveClips if self.dragging_clip => {
                step.move_by = Some((self.ids(), self.last_move));
            }
            GestureKind::TrimHead | GestureKind::TrimTail => {
                step.trim = self.last_trim;
            }
            _ => {}
        }
        self.cancel();
        step
    }

    pub fn cancel(&mut self) {
        self.kind = GestureKind::None;
        self.origin.clear();
        self.snapshot.clear();
        self.marquee_base.clear();
        self.last_move = 0.0;
        self.last_trim = None;
        self.dragging_clip = false;
    }

    /// Seconds at `x`, from the lane's origin, accounting for horizontal scroll.
    fn time_of(&self, x: f32) -> f64 {
        if self.pps <= 1e-6 {
            return 0.0;
        }
        self.scroll_offset + ((x - self.lane_x) / self.pps) as f64
    }

    /// The nearest frame to `t`.
    fn on_frame(&self, t: f64) -> f64 {
        (t * self.fps).round() / self.fps
    }

    /// The clips the rubber band covers, from the press point to `pointer`, preserving
    /// `Shift+marquee` base selection and expanding unlocked linked partners.
    fn marquee(&self, pointer: (f32, f32)) -> Vec<Uuid> {
        let (press_x, press_y) = self.press;
        let (x, y) = pointer;
        let (left, right) = (press_x.min(x), press_x.max(x));
        let (top, bottom) = (press_y.min(y), press_y.max(y));
        let mut taken = self.marquee_base.clone();
        let mut links: Vec<Uuid> = Vec::new();
        for &(id, track, start, end, link_id) in &self.snapshot {
            let (from, to) = (self.x_of(start), self.x_of(end));
            if to < left || from > right {
                continue;
            }
            if let Some(&(_, row_y, row_h)) = self.rows.iter().find(|(t, _, _)| *t == track) {
                if row_y + row_h < top || row_y > bottom {
                    continue;
                }
            }
            if !taken.contains(&id) {
                taken.push(id);
            }
            if let Some(link) = link_id && !links.contains(&link) {
                links.push(link);
            }
        }
        if !links.is_empty() {
            for &(id, _, _, _, link_id) in &self.snapshot {
                if link_id.is_some_and(|l| links.contains(&l)) && !taken.contains(&id) {
                    taken.push(id);
                }
            }
        }
        taken
    }

    fn x_of(&self, t: f64) -> f32 {
        self.lane_x + (t - self.scroll_offset) as f32 * self.pps
    }
}

impl Default for Gesture {
    fn default() -> Gesture {
        Gesture::new()
    }
}

// ——— Snapping ———

/// The nearest snap point to `t` that is within [`SNAP_PT`] pixels of it, or `t` itself. The
/// distance is measured in pixels because the scale changes: 6 pt of lane is a different number of
/// seconds at every zoom.
pub fn snap_time(t: f64, points: &[f64], pps: f32) -> f64 {
    match nearest(t, points, pps) {
        Some((_, candidate)) => candidate,
        None => t,
    }
}

/// The points a drag sticks to: the edges of every clip but the ones being dragged, the playhead,
/// and the start of the sequence.
pub fn snap_points(project: &Project, playhead: f64, moving: &[Uuid]) -> Vec<f64> {
    let mut points: Vec<f64> = Vec::with_capacity(project.clips.len() * 2 + 8);
    points.push(0.0);
    if playhead.is_finite() {
        points.push(playhead);
    }
    for marker in project.marker_list() {
        points.push(marker.time);
    }
    if let Some(t) = project.in_point {
        points.push(t);
    }
    if let Some(t) = project.out_point {
        points.push(t);
    }
    for clip in &project.clips {
        if moving.contains(&clip.id) {
            continue;
        }
        points.push(clip.start);
        points.push(clip.end());
    }
    points.sort_by(f64::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    points
}

fn nearest(point: f64, points: &[f64], pps: f32) -> Option<(f32, f64)> {
    if pps <= 1e-6 {
        return None;
    }
    let mut best: Option<(f32, f64)> = None;
    for &candidate in points {
        let distance = ((candidate - point).abs() * pps as f64) as f32;
        if distance > SNAP_PT {
            continue;
        }
        let better = match best {
            Some((best_distance, _)) => distance < best_distance,
            None => true,
        };
        if better {
            best = Some((distance, candidate));
        }
    }
    best
}

// ——— Writing a gesture back to the project ———

/// Moves clips by `delta` seconds, stopping at the neighbours on their own tracks. The track is
/// never written, so a move can never put a clip on another row.
pub fn apply_move(project: &mut Project, ids: &[Uuid], delta: f64) {
    apply_move_snapped(project, ids, delta, &[], 0.0);
}

/// The same, sticking to `points` when one is within [`SNAP_PT`] pixels. Both the group's leading
/// edge and its trailing edge are tried, and the nearer one wins, so a group of clips snaps as one
/// block.
pub fn apply_move_snapped(
    project: &mut Project,
    ids: &[Uuid],
    delta: f64,
    points: &[f64],
    pps: f32,
) {
    // `(clip, track, start, end)` of everything that may move, locked tracks left out.
    let moving: Vec<(Uuid, Uuid, f64, f64)> = project
        .clips
        .iter()
        .filter(|clip| ids.contains(&clip.id) && !project.is_locked(clip.track_id))
        .map(|clip| (clip.id, clip.track_id, clip.start, clip.end()))
        .collect();
    if moving.is_empty() {
        return;
    }

    let mut delta = delta;

    // Snapping first: it is what the hand aimed at, so it outranks the frame grid below.
    let mut snapped = false;
    if !points.is_empty() && pps > 1e-6 {
        let lead = moving.iter().map(|m| m.2).fold(f64::INFINITY, f64::min);
        let tail = moving.iter().map(|m| m.3).fold(f64::NEG_INFINITY, f64::max);
        let mut best: Option<(f32, f64)> = None;
        for edge in [lead, tail] {
            if let Some((distance, candidate)) = nearest(edge + delta, points, pps) {
                let better = match best {
                    Some((best_distance, _)) => distance < best_distance,
                    None => true,
                };
                if better {
                    best = Some((distance, candidate - edge));
                }
            }
        }
        if let Some((_, exact)) = best {
            delta = exact;
            snapped = true;
        }
    }
    if !snapped {
        delta = project.snap_frame(delta);
    }

    // Then the neighbours, one interval per clip, intersected.
    let mut floor = f64::NEG_INFINITY;
    let mut ceiling = f64::INFINITY;
    for &(_, track, start, end) in &moving {
        let (previous, next) = neighbours(project, track, ids, start, end);
        floor = floor.max(previous - start);
        ceiling = ceiling.min(next - end);
        // Never before the start of the sequence.
        floor = floor.max(-start);
    }
    if floor > ceiling {
        // Already wedged between its neighbours: nothing to do.
        return;
    }
    let delta = delta.clamp(floor, ceiling);
    if delta == 0.0 {
        return;
    }

    for (id, _, start, _) in moving {
        if let Some(clip) = project.clip_mut(id) {
            clip.start = (start + delta).max(0.0);
        }
    }
    project.sanitize();
}

/// Checks whether moving `origin` clips by `delta` snaps any head/tail edge to `points`.
/// Returns `(snapped_delta, guide_time)` if a snap hit occurs.
pub fn snap_guide_for(
    origin: &[(Uuid, f64, f64)],
    delta: f64,
    points: &[f64],
    pps: f32,
) -> Option<(f64, f64)> {
    if pps <= 1e-6 || origin.is_empty() {
        return None;
    }
    let threshold = (EDGE_PT / pps) as f64;
    let mut best: Option<(f64, f64, f64)> = None;
    for &(_, start, dur) in origin {
        for edge in [start + delta, start + dur + delta] {
            for &pt in points {
                let dist = (edge - pt).abs();
                if dist <= threshold && best.is_none_or(|(d, _, _)| dist < d) {
                    best = Some((dist, delta + (pt - edge), pt));
                }
            }
        }
    }
    best.map(|(_, snapped, guide)| (snapped, guide))
}

/// Sticky-edge trim (`TimelineCanvas.swift:sticky`): adjusts the trimmed clip AND any abutting
/// neighbor clip on the same track so their shared edit point moves together without gaps.
pub fn apply_trim_sticky(
    project: &mut Project,
    id: Uuid,
    start: f64,
    duration: f64,
    points: &[f64],
    pps: f32,
) {
    let Some(before) = project.clip(id).cloned() else {
        return;
    };
    let old_start = before.start;
    let old_end = before.end();
    apply_trim_snapped(project, id, start, duration, points, pps);
    let Some(after) = project.clip(id).cloned() else {
        return;
    };
    let min_dur = 0.5 / project.fps.max(1.0);
    let head_moved = (after.start - old_start).abs() > 1e-5;
    let tail_moved = (after.end() - old_end).abs() > 1e-5;

    if head_moved {
        let new_cut = after.start;
        if let Some(prev) = project
            .clips
            .iter_mut()
            .find(|c| c.id != id && c.track_id == before.track_id && (c.end() - old_start).abs() < 0.05)
        {
            let new_dur = (new_cut - prev.start).max(min_dur);
            prev.duration = new_dur;
        }
    } else if tail_moved {
        let new_cut = after.end();
        if let Some(next) = project
            .clips
            .iter_mut()
            .find(|c| c.id != id && c.track_id == before.track_id && (c.start - old_end).abs() < 0.05)
        {
            let shift = new_cut - next.start;
            let new_dur = (next.duration - shift).max(min_dur);
            next.source_start = (next.source_start + shift * next.speed).max(0.0);
            next.start = new_cut;
            next.duration = new_dur;
        }
    }
}

/// Writes a trim: `start` and `duration` for one clip, kept on its own track, inside its
/// neighbours, and no shorter than a frame. Moving the head takes the source with it, so the frame
/// under the pointer stays the same frame.
pub fn apply_trim(project: &mut Project, id: Uuid, start: f64, duration: f64) {
    apply_trim_snapped(project, id, start, duration, &[], 0.0);
}

/// The same, sticking to `points` when the moving edge comes within [`SNAP_PT`] pixels of one.
pub fn apply_trim_snapped(
    project: &mut Project,
    id: Uuid,
    start: f64,
    duration: f64,
    points: &[f64],
    pps: f32,
) {
    let Some(clip) = project.clip(id).cloned() else {
        return;
    };
    // A locked track is never trimmed, the same rule `edit.rs` follows.
    if project.is_locked(clip.track_id) {
        return;
    }
    let shortest = 1.0 / project.fps.max(1.0);
    let old_end = clip.end();
    let old_start = clip.start;
    // Which edge the caller is holding: the one that did not move is the one still in place.
    let head_trim = (start + duration - old_end).abs() <= 1e-6 && (start - old_start).abs() > 1e-9;

    let (new_start, new_duration) = if head_trim {
        let (previous, _) = neighbours(project, clip.track_id, &[id], old_end, old_end);
        let floor = previous.max(0.0);
        let ceiling = (old_end - shortest).max(floor);
        let new_start = snap_time(start.max(0.0), points, pps).clamp(floor, ceiling);
        (new_start, old_end - new_start)
    } else {
        let (_, next) = neighbours(project, clip.track_id, &[id], old_start, old_start);
        let floor = old_start.max(0.0) + shortest;
        let ceiling = next.max(floor);
        let new_end = snap_time(start.max(0.0) + duration, points, pps).clamp(floor, ceiling);
        (old_start.max(0.0), new_end - old_start.max(0.0))
    };

    let Some(clip) = project.clip_mut(id) else {
        return;
    };
    if head_trim && clip.plays_source() {
        // The head the pointer holds stays on the same frame of the source.
        clip.source_start += (new_start - old_start) * clip.speed;
    }
    clip.start = new_start;
    clip.duration = new_duration;
    clip.clamp_fades();
    project.sanitize();
}

/// The nearest neighbour on one side of a clip: the latest end before it, and the earliest start
/// after it, ignoring the clips that are moving with it. A clip already overlapping neither side
/// constrains anything, because there is nothing left to protect.
fn neighbours(
    project: &Project,
    track: Uuid,
    moving: &[Uuid],
    start: f64,
    end: f64,
) -> (f64, f64) {
    let mut previous = 0.0_f64;
    let mut next = f64::INFINITY;
    for clip in &project.clips {
        if clip.track_id != track || moving.contains(&clip.id) {
            continue;
        }
        let (clip_start, clip_end) = (clip.start, clip.end());
        if clip_end <= start + 1e-9 {
            previous = previous.max(clip_end);
        } else if clip_start >= end - 1e-9 {
            next = next.min(clip_start);
        }
    }
    (previous, next)
}

pub struct TimelineTrim {
    pub ids: Vec<Uuid>,
    pub head: f64,
    pub tail: f64,
    pub carried: HashMap<Uuid, f64>,
    /// Clips on any track that prevented a sticky trim from going any further (drawn coral-red).
    pub blockers: Vec<Uuid>,
}

impl TimelineTrim {
    pub fn apply(&self, project: &mut Project) {
        crate::model::edit::trim_deltas(project, &self.ids, self.head, self.tail);
        for (id, start) in &self.carried {
            if let Some(clip) = project.clip_mut(*id) {
                clip.start = *start;
            }
        }
    }
}

/// Computes the same edit for the drag preview and mouse release.
/// Supports sticky tail AND sticky head trim with binary-search clamping & red blocker feedback
/// (`TimelineCanvas.swift:sticky` / `TimelineEdit.swift`).
pub fn timeline_trim(
    project: &Project,
    selection: &[Uuid],
    proposed: (Uuid, f64, f64),
    points: &[f64],
    pps: f32,
    sticky: bool,
) -> Option<TimelineTrim> {
    use crate::model::edit::{linked_unlocked, trim_offsets};

    let (id, start, duration) = proposed;
    let primary = project.clip(id)?;
    let ids = if selection.contains(&id) { selection } else { std::slice::from_ref(&id) };
    let ids = linked_unlocked(project, ids);
    let head_trim = (start - primary.start).abs() > 1e-7;
    let raw_head = if head_trim { snap_time(start, points, pps) - primary.start } else { 0.0 };
    let raw_tail = if head_trim { 0.0 } else { snap_time(start + duration, points, pps) - primary.end() };
    let (mut head, mut tail) = trim_offsets(project, &ids, raw_head, raw_tail);
    let mut blockers = Vec::new();
    for clip in ids.iter().filter_map(|id| project.clip(*id)) {
        let (previous, next) = neighbours(project, clip.track_id, &ids, clip.start, clip.end());
        if !sticky {
            let min_head = previous - clip.start;
            if head < min_head - 1e-7 {
                head = min_head;
                if let Some(prev_clip) = project.clips.iter().find(|c| {
                    c.track_id == clip.track_id && !ids.contains(&c.id) && (c.end() - previous).abs() < 1e-5
                }) {
                    if !blockers.contains(&prev_clip.id) {
                        blockers.push(prev_clip.id);
                    }
                }
            }
            let max_tail = next - clip.end();
            if tail > max_tail + 1e-7 {
                tail = max_tail;
                if let Some(next_clip) = project.clips.iter().find(|c| {
                    c.track_id == clip.track_id && !ids.contains(&c.id) && (c.start - next).abs() < 1e-5
                }) {
                    if !blockers.contains(&next_clip.id) {
                        blockers.push(next_clip.id);
                    }
                }
            }
        }
    }
    if head.abs() <= 1e-7 && tail.abs() <= 1e-7 {
        return (!blockers.is_empty()).then_some(TimelineTrim {
            ids,
            head: 0.0,
            tail: 0.0,
            carried: HashMap::new(),
            blockers,
        });
    }
    if sticky && tail.abs() > 1e-7 {
        match sticky_followers_tail(project, &ids, tail) {
            Ok(carried) => {
                return Some(TimelineTrim { ids, head, tail, carried, blockers });
            }
            Err(hit_blockers) => {
                blockers = hit_blockers;
                // Binary-search the largest valid sticky delta along 0..tail.
                let mut lo = 0.0_f64;
                let mut hi = tail;
                let mut best_tail = 0.0_f64;
                let mut best_carried = HashMap::new();
                for _ in 0..10 {
                    let mid = (lo + hi) * 0.5;
                    if let Ok(c) = sticky_followers_tail(project, &ids, mid) {
                        best_tail = mid;
                        best_carried = c;
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                return Some(TimelineTrim {
                    ids,
                    head: 0.0,
                    tail: best_tail,
                    carried: best_carried,
                    blockers,
                });
            }
        }
    }
    if sticky && head.abs() > 1e-7 {
        match sticky_followers_head(project, &ids, head) {
            Ok(carried) => {
                return Some(TimelineTrim { ids, head, tail, carried, blockers });
            }
            Err(hit_blockers) => {
                blockers = hit_blockers;
                let mut lo = 0.0_f64;
                let mut hi = head;
                let mut best_head = 0.0_f64;
                let mut best_carried = HashMap::new();
                for _ in 0..10 {
                    let mid = (lo + hi) * 0.5;
                    if let Ok(c) = sticky_followers_head(project, &ids, mid) {
                        best_head = mid;
                        best_carried = c;
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                return Some(TimelineTrim {
                    ids,
                    head: best_head,
                    tail: 0.0,
                    carried: best_carried,
                    blockers,
                });
            }
        }
    }
    Some(TimelineTrim {
        ids,
        head,
        tail,
        carried: HashMap::new(),
        blockers,
    })
}

fn sticky_followers_tail(
    project: &Project,
    edited: &[Uuid],
    delta: f64,
) -> Result<HashMap<Uuid, f64>, Vec<Uuid>> {
    let touch = 0.5 / project.fps.max(1.0);
    let mut carried = HashMap::new();
    let mut queue: VecDeque<_> = edited.iter().filter_map(|id| project.clip(*id))
        .map(|clip| (clip.track_id, clip.end(), clip.end() + delta)).collect();
    let mut remaining = project.clips.len().saturating_mul(2);
    while let Some((track, old_end, new_end)) = queue.pop_front() {
        let Some(next) = project.clips.iter().filter(|clip| clip.track_id == track && clip.start >= old_end - touch)
            .min_by(|a, b| a.start.total_cmp(&b.start)) else { continue };
        if edited.contains(&next.id) || ((next.start - old_end).abs() > touch && new_end <= next.start) {
            continue;
        }
        if project.is_locked(next.track_id) {
            return Err(vec![next.id]);
        }
        let shift = new_end - next.start;
        for id in crate::model::edit::linked_unlocked(project, &[next.id]) {
            let Some(clip) = project.clip(id) else { return Err(vec![next.id]); };
            let start = clip.start + shift;
            if edited.contains(&id) || carried.get(&id).is_some_and(|&existing| existing >= start - 1e-7) {
                continue;
            }
            remaining = match remaining.checked_sub(1) {
                Some(r) => r,
                None => return Err(vec![id]),
            };
            carried.insert(id, start);
            queue.push_back((clip.track_id, clip.end(), start + clip.duration));
        }
    }
    validate_sticky_layout(project, edited, 0.0, delta, &carried).map(|()| carried)
}

fn sticky_followers_head(
    project: &Project,
    edited: &[Uuid],
    head_delta: f64,
) -> Result<HashMap<Uuid, f64>, Vec<Uuid>> {
    let touch = 0.5 / project.fps.max(1.0);
    let mut carried = HashMap::new();
    let mut queue: VecDeque<_> = edited.iter().filter_map(|id| project.clip(*id))
        .map(|clip| (clip.track_id, clip.start, clip.start + head_delta)).collect();
    let mut remaining = project.clips.len().saturating_mul(2);
    while let Some((track, old_start, new_start)) = queue.pop_front() {
        let Some(prev) = project.clips.iter().filter(|clip| clip.track_id == track && clip.end() <= old_start + touch)
            .max_by(|a, b| a.end().total_cmp(&b.end())) else { continue };
        if edited.contains(&prev.id) || ((old_start - prev.end()).abs() > touch && new_start >= prev.end()) {
            continue;
        }
        if project.is_locked(prev.track_id) {
            return Err(vec![prev.id]);
        }
        let shift = new_start - prev.end();
        for id in crate::model::edit::linked_unlocked(project, &[prev.id]) {
            let Some(clip) = project.clip(id) else { return Err(vec![prev.id]); };
            let start = clip.start + shift;
            if edited.contains(&id) || carried.get(&id).is_some_and(|&existing| existing <= start + 1e-7) {
                continue;
            }
            remaining = match remaining.checked_sub(1) {
                Some(r) => r,
                None => return Err(vec![id]),
            };
            carried.insert(id, start);
            queue.push_back((clip.track_id, clip.start, start));
        }
    }
    validate_sticky_layout(project, edited, head_delta, 0.0, &carried).map(|()| carried)
}

fn validate_sticky_layout(
    project: &Project,
    edited: &[Uuid],
    head_delta: f64,
    tail_delta: f64,
    carried: &HashMap<Uuid, f64>,
) -> Result<(), Vec<Uuid>> {
    let mut tracks: HashMap<Uuid, Vec<(Uuid, f64, f64, bool)>> = HashMap::new();
    let mut blockers = Vec::new();
    for clip in &project.clips {
        let is_edited = edited.contains(&clip.id);
        let start = if is_edited {
            clip.start + head_delta
        } else {
            carried.get(&clip.id).copied().unwrap_or(clip.start)
        };
        let changed = is_edited || carried.contains_key(&clip.id);
        if changed && start < -1e-7 {
            blockers.push(clip.id);
        }
        let dur = if is_edited {
            clip.duration + tail_delta - head_delta
        } else {
            clip.duration
        };
        tracks.entry(clip.track_id).or_default().push((clip.id, start, start + dur, changed));
    }
    if !blockers.is_empty() {
        return Err(blockers);
    }
    for clips in tracks.values_mut() {
        clips.sort_by(|a, b| a.1.total_cmp(&b.1));
        for pair in clips.windows(2) {
            if (pair[0].3 || pair[1].3) && pair[0].2 > pair[1].1 + 1e-6 {
                let blocker = if !pair[1].3 { pair[1].0 } else if !pair[0].3 { pair[0].0 } else { pair[1].0 };
                if !blockers.contains(&blocker) {
                    blockers.push(blocker);
                }
            }
        }
    }
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(blockers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::ClipKind;

    const PPS: f32 = 100.0;
    const TOP: f32 = 100.0;

    fn stage() -> (Project, Uuid, Uuid) {
        let mut project = Project::default();
        let v1 = project.video_tracks[0].id;
        let a1 = project.audio_tracks[0].id;
        project
            .clips
            .push(Clip::new(v1, ClipKind::Video, 0.0, 4.0));
        project
            .clips
            .push(Clip::new(v1, ClipKind::Video, 6.0, 3.0));
        (project, v1, a1)
    }

    fn geometry(project: &Project) -> TimelineGeometry {
        TimelineGeometry::from_project(project, PPS, TOP)
    }

    fn row_y(geometry: &TimelineGeometry, track: Uuid) -> f32 {
        geometry.row(track).expect("a row for the track").y + 10.0
    }

    fn ids(project: &Project, track: Uuid) -> Vec<Uuid> {
        let mut out: Vec<(f64, Uuid)> = project
            .clips
            .iter()
            .filter(|clip| clip.track_id == track)
            .map(|clip| (clip.start, clip.id))
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|(_, id)| id).collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_rows_stack_video_upwards_from_v1() {
        let (project, v1, a1) = stage();
        let geometry = geometry(&project);
        let v1_row = geometry.row(v1).unwrap();
        let a1_row = geometry.row(a1).unwrap();
        // V1 sits below the second video track and above the divider, and A1 comes after both.
        assert_eq!(geometry.rows.first().unwrap().track, project.video_tracks[1].id);
        assert_eq!(v1_row.y, TOP + ZONE + ROW_HEIGHT + GAP);
        assert_eq!(a1_row.y, v1_row.y + ROW_HEIGHT + GAP + DIVIDER);
        // The lanes start where the header column ends.
        assert_eq!(geometry.x_of(0.0), HEADER_WIDTH);
        assert!(close(geometry.t_at(HEADER_WIDTH + 250.0), 2.5));
    }

    #[test]
    fn a_clips_head_and_tail_are_grabbable_within_six_points() {
        let (project, v1, _) = stage();
        let geometry = geometry(&project);
        let y = row_y(&geometry, v1);
        let first = ids(&project, v1)[0];
        // The clip runs 0…4 s, so 176…576 px.
        let head = hit_test(&project, &geometry, (178.0, y));
        let tail = hit_test(&project, &geometry, (574.0, y));
        let body = hit_test(&project, &geometry, (350.0, y));
        assert_eq!(head, Hit::ClipHead { clip: first });
        assert_eq!(tail, Hit::ClipTail { clip: first });
        match body {
            Hit::ClipBody { clip, at } => {
                assert_eq!(clip, first);
                // 350 px is 1.74 s, give or take the f32 the panel works in.
                assert!((at - 1.74).abs() < 1e-4);
            }
            other => panic!("expected the body, got {other:?}"),
        }
        // One point outside the edge is empty lane, not the edge.
        assert!(matches!(
            hit_test(&project, &geometry, (182.5, y)),
            Hit::ClipBody { .. }
        ));
        assert!(matches!(
            hit_test(&project, &geometry, (600.0, y)),
            Hit::Empty { track, .. } if track == v1
        ));
    }

    #[test]
    fn empty_lane_ruler_toolbar_and_header_are_told_apart() {
        let (project, v1, _) = stage();
        let geometry = geometry(&project);
        let y = row_y(&geometry, v1);
        match hit_test(&project, &geometry, (700.0, y)) {
            Hit::Empty { track, at } => {
                assert_eq!(track, v1);
                assert!((at - 5.24).abs() < 1e-3);
            }
            other => panic!("expected the empty lane, got {other:?}"),
        }
        // The gap between the two clips, and the playhead's own row, are both the ruler.
        assert_eq!(hit_test(&project, &geometry, (700.0, TOP - RULER / 2.0)), Hit::Ruler);
        // The toolbar is above the ruler and hands back the x for the button lookup.
        assert_eq!(
            hit_test(&project, &geometry, (410.0, TOP - RULER - 10.0)),
            Hit::Toolbar(410.0)
        );
        // The header column and the outside of the panel belong to nobody here.
        assert_eq!(hit_test(&project, &geometry, (10.0, y)), Hit::Outside);
        assert_eq!(hit_test(&project, &geometry, (400.0, 4.0)), Hit::Outside);
        // The slit between two rows is nobody's lane either.
        let slit = geometry.row(v1).unwrap().y - GAP / 2.0;
        assert_eq!(hit_test(&project, &geometry, (400.0, slit)), Hit::Outside);
    }

    #[test]
    fn a_click_selects_the_clip_and_an_empty_click_clears_it() {
        let (project, v1, _) = stage();
        let geometry = geometry(&project);
        let y = row_y(&geometry, v1);
        let first = ids(&project, v1)[0];
        let body = hit_test(&project, &geometry, (350.0, y));
        let empty = hit_test(&project, &geometry, (700.0, y));

        let mut gesture = Gesture::new().with_geometry(&geometry);
        let step = gesture.press(&project, &body, (350.0, y), PPS);
        assert_eq!(step.select, Some(vec![first]));
        assert_eq!(gesture.kind(), GestureKind::MoveClips);
        assert!(gesture.is_active());
        gesture.release();
        assert!(!gesture.is_active());

        let step = gesture.press(&project, &empty, (700.0, y), PPS);
        assert_eq!(step.select, Some(Vec::new()));
        assert_eq!(gesture.kind(), GestureKind::Marquee);

        // The toolbar and the header column start nothing at all.
        let mut idle = Gesture::new().with_geometry(&geometry);
        let step = idle.press(&project, &Hit::Outside, (4.0, y), PPS);
        assert!(step.is_empty());
        assert_eq!(idle.kind(), GestureKind::None);
    }

    #[test]
    fn the_playhead_follows_the_ruler_on_the_frame_grid() {
        let (project, _, _) = stage();
        let geometry = geometry(&project);
        let mut gesture = Gesture::new().with_geometry(&geometry);
        let press = (geometry.x_of(1.0) + 40.0, TOP - RULER / 2.0);
        let step = gesture.press(&project, &Hit::Ruler, press, PPS);
        assert_eq!(gesture.kind(), GestureKind::Playhead);
        // 1.4 s, on a 30 fps grid.
        let seek = step.seek.expect("a seek");
        assert!(close(seek, (1.4_f64 * 30.0).round() / 30.0));
        let moved = gesture.drag((geometry.x_of(2.0), press.1), PPS);
        assert!(close(moved.seek.expect("a seek"), 2.0));
        // Release commits nothing: the playhead has already been following.
        assert!(gesture.release().seek.is_none());
        assert!(!gesture.is_active());
    }

    #[test]
    fn a_move_stops_at_the_neighbour_and_never_changes_track() {
        let (mut project, v1, _) = stage();
        let clips = ids(&project, v1);
        let (first, second) = (clips[0], clips[1]);
        // The second clip starts at 6 s and the first ends at 4 s: it may not come further left.
        apply_move(&mut project, &[second], -3.0);
        assert!(close(project.clip(second).unwrap().start, 4.0));
        assert_eq!(project.clip(second).unwrap().track_id, v1);
        // And the first clips may not be pushed onto it.
        apply_move(&mut project, &[first], 10.0);
        assert!(close(project.clip(first).unwrap().start, 0.0));
        // The click already moved it right up to the second clip's head; nothing else changed.
        assert!(close(project.clip(second).unwrap().duration, 3.0));
        assert_eq!(project.clips.len(), 2);
    }

    #[test]
    fn a_drag_sticks_to_a_neighbouring_edge() {
        let (mut project, v1, _) = stage();
        let clips = ids(&project, v1);
        let second = clips[1];
        // 40 px/s: 0.1 s is 4 px, inside the 6 pt threshold, so the edge at 4.1 s sticks to 4.0.
        let pps = 40.0;
        let points = snap_points(&project, 0.0, &[second]);
        assert!(points.contains(&4.0));
        apply_move_snapped(&mut project, &[second], -1.9, &points, pps);
        assert!(close(project.clip(second).unwrap().start, 4.0));
        // Without the snap points the same drag lands where it was let go, on a frame.
        let (mut loose, loose_track, _) = stage();
        let loose_second = ids(&loose, loose_track)[1];
        apply_move(&mut loose, &[loose_second], -1.9);
        assert!(close(loose.clip(loose_second).unwrap().start, 4.1));
    }

    #[test]
    fn a_trim_never_goes_shorter_than_a_frame() {
        let (mut project, v1, _) = stage();
        let first = ids(&project, v1)[0];
        let frame = 1.0 / project.fps;
        // A head trim leaving a hundredth of a second: the floor is one frame.
        apply_trim(&mut project, first, 3.99, 0.01);
        let clip = project.clip(first).unwrap();
        assert!(close(clip.duration, frame));
        assert!(close(clip.end(), 4.0));
        // A tail trim pushed past the shortest clip behaves the same way.
        let (mut project, v1, _) = stage();
        let first = ids(&project, v1)[0];
        apply_trim(&mut project, first, 0.0, -2.0);
        assert!(close(project.clip(first).unwrap().duration, frame));
        assert!(close(project.clip(first).unwrap().start, 0.0));
    }

    #[test]
    fn a_head_trim_carries_the_source_and_stops_at_the_previous_clip() {
        let mut project = Project::default();
        let v1 = project.video_tracks[0].id;
        let mut earlier = Clip::new(v1, ClipKind::Video, 0.0, 2.0);
        earlier.id = Uuid::new();
        let mut later = Clip::new(v1, ClipKind::Video, 2.0, 4.0);
        later.source_start = 10.0;
        let (earlier_id, later_id) = (earlier.id, later.id);
        project.clips.push(earlier);
        project.clips.push(later);

        // The head is dragged left past the clip before it: it stops on that clip's end.
        apply_trim(&mut project, later_id, 1.0, 5.0);
        let moved = project.clip(later_id).unwrap();
        assert!(close(moved.start, 2.0));
        assert!(close(moved.duration, 4.0));
        assert!(close(moved.source_start, 10.0));

        // Dragged right, the head takes the source with it: half a second in, half a second of it.
        apply_trim(&mut project, later_id, 2.5, 3.5);
        let moved = project.clip(later_id).unwrap();
        assert!(close(moved.start, 2.5));
        assert!(close(moved.source_start, 10.5));
        assert!(project.clip(earlier_id).is_some());
    }

    #[test]
    fn a_marquee_takes_the_clips_it_covers() {
        let (project, v1, a1) = stage();
        let geometry = geometry(&project);
        let (v1_y, a1_y) = (row_y(&geometry, v1), row_y(&geometry, a1));
        let clips = ids(&project, v1);
        // The audio track is empty, so pressing at its start begins the band there.
        let start = (geometry.x_of(0.0), a1_y);
        let empty = hit_test(&project, &geometry, start);
        assert!(matches!(empty, Hit::Empty { track, .. } if track == a1));
        let mut gesture = Gesture::new().with_geometry(&geometry);
        gesture.press(&project, &empty, start, PPS);
        // A band along the empty audio row takes nothing, however wide it is.
        let step = gesture.drag((geometry.x_of(10.0), a1_y), PPS);
        assert_eq!(step.select, Some(Vec::new()));
        // Pulled up over the video row, it takes the clips it covers there.
        let step = gesture.drag((geometry.x_of(10.0), v1_y), PPS);
        assert_eq!(step.select, Some(clips.clone()));
        // Narrowed to the first clip's end, it drops the second one again.
        let step = gesture.drag((geometry.x_of(4.5), v1_y), PPS);
        assert_eq!(step.select, Some(vec![clips[0]]));
        assert!(gesture.release().select.is_none());
    }
}
