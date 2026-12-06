//! The tools an agent gets, and what each of them does to the cut.
//!
//! This is the Windows build's tool table (`docs/spec-engine.md` §8.4). All 58 names are listed and
//! all 58 answer: the 44 §8 tools, and the ones this build answers under its own names
//! (`project_info`, `list_assets`, `set_project_settings`…). A tool that cannot do what it was asked
//! says so in a sentence, never with a made-up success.
//!
//! Nine of them needed something outside the project — the machine's hearing, a picture of one file,
//! the network, Magic — and have it now: `get_transcript` hears a file with `faster-whisper`,
//! `look_at_media` decodes a frame with ffmpeg, `download_media` fetches with `curl`, `auto_edit`
//! runs the same request reader `--magic` does. Two of them keep state that the model has nowhere to
//! put: `note_media`'s notes live in this process for as long as it runs, and the answer says so.
//!
//! The tools take the same arguments the macOS ones do. Where the design left both spellings in the
//! air, both are accepted: `gain_db` and `gainDB`, `clip_id` and `clipId`, `fade_in` and `fadeIn`.
//! Answers are a JSON document in a `text` block, with the keys §8 lists.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::engine;
use crate::magic;
use crate::mcp::protocol::{
    prop_boolean, prop_choice, prop_integer, prop_number, prop_string, prop_strings, CallToolResult,
    Content, Tool,
};
use crate::mcp::retime;
use crate::model::{
    edit, file, AxisMove, CaptionStyle, CaptionTrack, ChromaKey, Clip, ClipKind, ClipMask,
    ClipTransform, ColorGrade, History, HueRange, HueSaturation, HueShift, LevelsAdjust, Marker,
    MarkerTint, MediaAsset, MediaKind, Project, Rgba, Seconds, SpeedRamp, TextOutline, TextShadow,
    Track, TrackKind, Transition, TransitionKind, Uuid, VoiceIsolation, ZoomMode, ZoomMove,
};

/// The `initialize` answer's `instructions`: what an agent needs to know before its first call.
/// (`MCPTools.swift:13`, shortened to what this build can honour.)
pub const INSTRUCTIONS: &str = "\
Editroom is a video editor. Times are in seconds. Video tracks are V1, V2, … (V1 is the bottom; \
higher tracks cover lower ones) and audio tracks are A1, A2, …. A video with sound is placed as a \
linked pair: moving, trimming or deleting either moves both. Placing, moving or trimming a clip over \
another on the same track overwrites what's underneath, as on the timeline. Start with project_info \
and list_assets; set_speed, set_speed_ramp, duplicate_clip, freeze_frame, reverse_clip and \
detach_audio change how a clip plays, set_grade, set_effects, set_transform, set_title_style and \
set_audio change how it looks and sounds, and get_frame shows one frame of the cut. get_transcript \
hears what is said in a file, set_captions sets the caption lane, search_media and analyze_media \
find and measure footage in the library, look_at_media shows a frame of one file, and auto_edit \
builds a cut from a request in words. export writes the cut to a file with ffmpeg. Every change is \
saved to the project file at once and can be undone with undo. Sounds that go wrong come back as \
isError with a sentence to act on.";

// ---------------------------------------------------------------------------------------------
// The session

/// The project this server owns while an agent edits it.
///
/// The server has the project to itself — the app is not running beside it — so there is no draft
/// copy and no locking: every call changes [`project`](EditorSession::project) in place, and every
/// change is written back to the `.room` file the process was started with.
pub struct EditorSession {
    pub project: Project,
    pub history: History,
    /// The file to write after every change; `None` for a session that began without one.
    pub path: Option<PathBuf>,
    /// When `true` (headless `--mcp` stdio mode), every mutating tool automatically saves to `path`.
    /// When `false` (live GUI HTTP MCP mode), edits update the in-memory GUI timeline and mark it
    /// dirty without failing individual tool calls on transient disk/sandbox locks; explicit
    /// `save_project` and GUI `Ctrl+S` still write to disk.
    pub auto_save: bool,
    /// What the project is called, taken from its file name.
    pub name: String,
    /// The playhead. Nothing plays here — there is no window — but `playback` moves it and keeps it
    /// moving, and `get_frame` starts from it, which is what the app's playhead is for.
    pub clock: engine::Clock,
    /// The last export's answer, which `export_status` reports.
    pub last_export: Option<Value>,
    /// What an agent has noticed about each file: `note_media`'s notes, by asset id, each with the
    /// moment in the file it was about. A note is not part of the cut, so the model has nowhere to
    /// keep it — these live in this process, and last exactly as long as it does. `list_media`
    /// hands them back so a later call can see what an earlier one learned.
    pub notes: HashMap<Uuid, Vec<(f64, String)>>,
}

impl EditorSession {
    /// Opens `path`, or starts an empty project when there is none.
    pub fn open(path: Option<PathBuf>) -> Result<EditorSession, String> {
        match path {
            Some(path) => {
                let document = file::load(&path)
                    .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
                let name = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Editroom".to_owned());
                eprintln!(
                    "editroom mcp: {} — {} clips, {} assets, {}s",
                    path.display(),
                    document.project.clips.len(),
                    document.project.assets.len(),
                    document.project.duration()
                );
                let fps = document.project.fps;
                Ok(EditorSession {
                    project: document.project,
                    history: History::new(),
                    path: Some(path),
                    auto_save: true,
                    name,
                    clock: engine::Clock::new(fps),
                    last_export: None,
                    notes: HashMap::new(),
                })
            }
            None => {
                eprintln!("editroom mcp: an empty project (no file to write to)");
                Ok(EditorSession {
                    project: Project::default(),
                    history: History::new(),
                    path: None,
                    auto_save: true,
                    name: "Untitled".to_owned(),
                    clock: engine::Clock::new(30.0),
                    last_export: None,
                    notes: HashMap::new(),
                })
            }
        }
    }

    /// Writes the project back, if it has a file. Relative media paths are stamped on the way out,
    /// so a project still finds its footage after it moves.
    pub fn save(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        file::save(&path, &mut self.project)
            .map_err(|error| format!("cannot save {}: {error}", path.display()))
    }

    /// Saves automatically after a mutation when `auto_save` is enabled (headless `--mcp` mode).
    pub fn auto_save(&mut self) -> Result<(), String> {
        if self.auto_save {
            self.save()
        } else {
            Ok(())
        }
    }
}

/// Runs `step` as one undoable change and writes the project back when `auto_save` is enabled.
/// Every edit in this module goes through here, which is what makes `undo` put exactly one tool
/// call back.
fn change<R>(session: &mut EditorSession, step: impl FnOnce(&mut Project) -> R) -> Result<R, String> {
    let result = session.history.mutate(&mut session.project, step);
    session.auto_save()?;
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// Dispatch

/// Calls `name` with `args`. A tool that could not do what was asked returns `isError: true` with a
/// sentence; only a missing or unknown tool name is a protocol error, and [`super::server`] decides
/// that before it gets here.
pub fn call(session: &mut EditorSession, name: &str, args: &Value) -> CallToolResult {
    match run(session, name, args) {
        Ok(result) => result,
        Err(message) => CallToolResult::failure(message),
    }
}

fn run(session: &mut EditorSession, name: &str, args: &Value) -> Result<CallToolResult, String> {
    match name {
        // Reading.
        "project_info" | "get_project" => Ok(CallToolResult::json(&project_json(session))),
        "list_tracks" => Ok(CallToolResult::json(&json!({ "tracks": track_rows(&session.project) }))),
        "list_clips" => list_clips(session, args),
        "list_assets" => Ok(CallToolResult::json(
            &json!({ "assets": asset_rows(&session.project) }),
        )),
        "list_media" => Ok(list_media(session)),
        "list_markers" => Ok(CallToolResult::json(
            &json!({ "markers": marker_rows(&session.project) }),
        )),
        "list_looks" => Ok(CallToolResult::json(&json!(retime::LOOKS))),
        "get_frame" => get_frame(session, args),
        "export_status" => Ok(CallToolResult::json(&export_status(session))),

        // The cut.
        "add_clip" => add_clip(session, args),
        "add_title" => add_title(session, args),
        "add_solid" => add_solid(session, args),
        "move_clip" => move_clip(session, args),
        "trim_clip" => trim_clip(session, args),
        "split_clip" => split_clip(session, args),
        "delete_clips" => delete_clips(session, args),
        "ripple_delete" => ripple_delete(session, args),
        "duplicate_clip" => duplicate_clip(session, args),
        "freeze_frame" => freeze_frame(session, args),
        "reverse_clip" => reverse_clip(session, args),
        "detach_audio" => detach_audio(session, args),
        "set_speed" => set_speed(session, args),
        "set_speed_ramp" => set_speed_ramp(session, args),
        "set_clip_properties" => set_clip_properties(session, args),

        // Look and sound on a clip.
        "set_transform" => set_transform(session, args),
        "set_grade" => set_grade(session, args),
        "set_audio" => set_audio(session, args),
        "set_transition" => set_transition(session, args),
        "set_title_style" => set_title_style(session, args),
        "set_solid_color" => set_solid_color(session, args),

        // Tracks and the sequence.
        "add_track" => add_track(session, args),
        "remove_track" => remove_track(session, args),
        "set_track" => set_track(session, args),
        "set_project_settings" => set_project_settings(session, args),
        "set_sequence" => set_sequence(session, args),

        // Markers, and the range an export writes.
        "add_marker" => add_marker(session, args),
        "set_marker" => set_marker(session, args),
        "remove_marker" => remove_marker(session, args),
        "delete_markers" => delete_markers(session, args),
        "set_in_out" => set_in_out(session, args),

        // Media.
        "import_media" => import_media(session, args),
        "probe_media" => probe_media(session, args),
        "download_media" => download_media(session, args),

        // The media itself: what is said in it, what it looks like, what it is, and what an agent
        // noticed about it.
        "get_transcript" => get_transcript(session, args),
        "set_captions" => set_captions(session, args),
        "search_media" => search_media(session, args),
        "look_at_media" => look_at_media(session, args),
        "analyze_media" => analyze_media(session, args),
        "note_media" => note_media(session, args),

        // The inspector's effects, and Magic.
        "set_effects" => set_effects(session, args),
        "auto_edit" => auto_edit(session, args),

        // Out, back, and the file.
        "export" => export(session, args),
        "save_project" => save_project(session),
        "undo" => history_step(session, false),
        "redo" => history_step(session, true),
        "history" => history_tool(session, args),
        "playback" => playback(session, args),

        other => Err(unknown_tool(other)),
    }
}

/// A name that is not in the table at all is a refusal with a sentence, not a panic.
fn unknown_tool(name: &str) -> String {
    format!("No tool called {name}. tools/list has every tool this build has.")
}

// ---------------------------------------------------------------------------------------------
// Arguments

/// The first of `names` that `args` carries, with `null` counting as absent.
fn get<'a>(args: &'a Value, names: &[&str]) -> Option<&'a Value> {
    let object = args.as_object()?;
    names
        .iter()
        .filter_map(|name| object.get(*name))
        .find(|value| !value.is_null())
}

/// A number, or a string that reads as one — some clients send `"2"` where the schema says number.
fn number(args: &Value, names: &[&str]) -> Option<f64> {
    match get(args, names)? {
        Value::Number(value) => value.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn integer(args: &Value, names: &[&str]) -> Option<i64> {
    number(args, names).map(|value| value.round() as i64)
}

fn flag(args: &Value, names: &[&str]) -> Option<bool> {
    match get(args, names)? {
        Value::Bool(value) => Some(*value),
        Value::String(text) => match text.trim().to_lowercase().as_str() {
            "true" | "yes" | "1" | "on" => Some(true),
            "false" | "no" | "0" | "off" => Some(false),
            _ => None,
        },
        Value::Number(value) => Some(value.as_f64().unwrap_or(0.0) != 0.0),
        _ => None,
    }
}

fn text_arg(args: &Value, names: &[&str]) -> Option<String> {
    match get(args, names)? {
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// A list of strings, accepting a lone string for a list of one.
fn list_arg(args: &Value, names: &[&str]) -> Vec<String> {
    match get(args, names) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                Value::Number(value) => Some(value.to_string()),
                _ => None,
            })
            .collect(),
        Some(Value::String(text)) => vec![text.clone()],
        _ => Vec::new(),
    }
}

fn needs_number(args: &Value, names: &[&str], label: &str) -> Result<f64, String> {
    number(args, names).ok_or_else(|| format!("{label} is needed, in seconds."))
}

fn needs_id(args: &Value, names: &[&str], label: &str) -> Result<Uuid, String> {
    let text = text_arg(args, names).ok_or_else(|| format!("{label} is needed."))?;
    Uuid::parse(text.trim()).ok_or_else(|| format!("{label} isn't an id from this project: {text}"))
}

fn needs_text(args: &Value, names: &[&str], label: &str) -> Result<String, String> {
    text_arg(args, names).ok_or_else(|| format!("{label} is needed."))
}

// ---------------------------------------------------------------------------------------------
// Names and small forms

/// Three decimals, so an answer reads as seconds rather than as a float's whole life story.
fn round3(value: f64) -> f64 {
    if value.is_finite() {
        (value * 1000.0).round() / 1000.0
    } else {
        value
    }
}

fn media_kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Video => "video",
        MediaKind::Audio => "audio",
        MediaKind::Image => "image",
    }
}

fn clip_kind_name(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Video => "video",
        ClipKind::Audio => "audio",
        ClipKind::Image => "image",
        ClipKind::Solid => "solid",
        ClipKind::Text => "text",
    }
}

fn tint_name(tint: MarkerTint) -> &'static str {
    match tint {
        MarkerTint::White => "white",
        MarkerTint::Yellow => "yellow",
        MarkerTint::Green => "green",
        MarkerTint::Blue => "blue",
        MarkerTint::Purple => "purple",
        MarkerTint::Red => "red",
    }
}

fn tint_of(text: &str) -> Option<MarkerTint> {
    match text.trim().to_lowercase().as_str() {
        "white" => Some(MarkerTint::White),
        "yellow" => Some(MarkerTint::Yellow),
        "green" => Some(MarkerTint::Green),
        "blue" => Some(MarkerTint::Blue),
        "purple" => Some(MarkerTint::Purple),
        "red" => Some(MarkerTint::Red),
        _ => None,
    }
}

/// `#RRGGBB`, which is how a colour is written in and out of these tools.
fn colour_of(text: &str) -> Option<Rgba> {
    let hex = text.trim().trim_start_matches('#');
    let digits = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    if hex.len() != 6 {
        return None;
    }
    let (r, g, b) = (digits(0)?, digits(2)?, digits(4)?);
    Some(Rgba::new(
        f64::from(r) / 255.0,
        f64::from(g) / 255.0,
        f64::from(b) / 255.0,
        1.0,
    ))
}

fn colour_hex(colour: Rgba) -> String {
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    format!(
        "#{:02X}{:02X}{:02X}",
        channel(colour.r),
        channel(colour.g),
        channel(colour.b)
    )
}

/// The name of the track a clip sits on: V1, V2, A1, A2 … (`app.rs:384` names them the same way.)
fn track_name(project: &Project, id: Uuid) -> String {
    if let Some(index) = project.video_tracks.iter().position(|track| track.id == id) {
        return format!("V{}", index + 1);
    }
    if let Some(index) = project.audio_tracks.iter().position(|track| track.id == id) {
        return format!("A{}", index + 1);
    }
    String::new()
}

fn track_kind_of(project: &Project, id: Uuid) -> Option<TrackKind> {
    if project.video_tracks.iter().any(|track| track.id == id) {
        return Some(TrackKind::Video);
    }
    if project.audio_tracks.iter().any(|track| track.id == id) {
        return Some(TrackKind::Audio);
    }
    None
}

/// "V2" / "v2" / "A1" → the track's id. Out-of-range names are refusals, not new tracks.
fn track_by_name(project: &Project, name: &str) -> Option<Uuid> {
    let upper = name.trim().to_uppercase();
    let mut letters = upper.chars();
    let kind = match letters.next()? {
        'V' => TrackKind::Video,
        'A' => TrackKind::Audio,
        _ => return None,
    };
    let index = letters.as_str().trim().parse::<usize>().ok()?;
    if index < 1 {
        return None;
    }
    let tracks = match kind {
        TrackKind::Video => &project.video_tracks,
        TrackKind::Audio => &project.audio_tracks,
    };
    tracks.get(index - 1).map(|track| track.id)
}

// ---------------------------------------------------------------------------------------------
// Reading

fn project_json(session: &EditorSession) -> Value {
    let project = &session.project;
    json!({
        "name": session.name,
        "path": session.path.as_ref().map(|path| path.display().to_string()),
        "settings_locked": project.settings_locked,
        "sequence": {
            "width": project.width,
            "height": project.height,
            "fps": round3(project.fps),
            "hdr": project.is_hdr(),
            "duration": round3(project.duration()),
        },
        "playhead": round3(session.clock.time()),
        "tracks": track_rows(project),
        "clips": clip_rows(project, project.clips.iter().map(|clip| clip.id).collect()),
        "markers": marker_rows(project),
        "in_out": { "in": project.in_point, "out": project.out_point },
        "captions": project.captions.map(|captions| json!({
            "hidden": captions.hidden,
            "size": captions.style.size,
            "position": captions.style.y,
            "highlight": captions.style.highlight,
        })),
        "assets": project.assets.len(),
        "undo": { "can_undo": session.history.can_undo(), "can_redo": session.history.can_redo() },
    })
}

fn track_rows(project: &Project) -> Vec<Value> {
    let mut rows = Vec::with_capacity(project.video_tracks.len() + project.audio_tracks.len());
    let count = |id: Uuid| project.clips.iter().filter(|clip| clip.track_id == id).count();
    let ducking = |track: &Track| {
        (
            track.duck_under.map(|id| track_name(project, id)),
            round3(track.duck_db),
        )
    };
    for (index, track) in project.video_tracks.iter().enumerate() {
        let (duck_under, duck_db) = ducking(track);
        rows.push(json!({
            "track": format!("V{}", index + 1),
            "kind": "video",
            "hidden": track.hidden,
            "muted": track.muted,
            "solo": track.solo,
            "locked": track.locked,
            "gain_db": round3(track.gain_db),
            "duck_under": duck_under,
            "duck_db": duck_db,
            "clips": count(track.id),
        }));
    }
    for (index, track) in project.audio_tracks.iter().enumerate() {
        let (duck_under, duck_db) = ducking(track);
        rows.push(json!({
            "track": format!("A{}", index + 1),
            "kind": "audio",
            "hidden": track.hidden,
            "muted": track.muted,
            "solo": track.solo,
            "locked": track.locked,
            "gain_db": round3(track.gain_db),
            "duck_under": duck_under,
            "duck_db": duck_db,
            "clips": count(track.id),
        }));
    }
    rows
}

fn clip_json(project: &Project, clip: &Clip) -> Value {
    let asset = clip.asset_id.and_then(|id| project.asset(id));
    let track = project.track(clip.track_id);
    json!({
        "id": clip.id.to_string(),
        "name": clip_name(project, clip),
        "track": track_name(project, clip.track_id),
        "kind": clip_kind_name(clip.kind),
        "asset_id": clip.asset_id.map(|id| id.to_string()),
        "link_id": clip.link_id.map(|id| id.to_string()),
        "start": round3(clip.start),
        "duration": round3(clip.duration),
        "end": round3(clip.end()),
        "source_start": round3(clip.source_start),
        "speed": round3(clip.speed),
        "gain_db": round3(clip.gain_db),
        "fade_in": round3(clip.fade_in),
        "fade_out": round3(clip.fade_out),
        "color": colour_hex(clip.color),
        "text": clip.text.string,
        "online": asset.map(|asset| Path::new(&asset.path).exists()).unwrap_or(true),
        "graded": clip.grade.as_ref().is_some_and(|grade| !grade.is_neutral()),
        "grade": clip.grade.as_ref().map(grade_json),
        "transform": clip.transform.as_ref().map(transform_json),
        "ramp": clip.ramp.as_ref().map(ramp_json),
        "freeze": clip.freeze == Some(true),
        "reversed": clip.is_reversed(),
        "style": title_style_json(clip),
        "effects": effects_json(clip),
        "transition": clip.transition_in.map(|transition| json!({
            "kind": transition.kind.label(),
            "duration": round3(transition.duration),
        })),
        "duck_under": track.and_then(|track| track.duck_under).map(|id| track_name(project, id)),
        "duck_db": track.map(|track| round3(track.duck_db)),
        "locked": project.is_locked(clip.track_id),
    })
}

/// A grade as an answer shows it: every control, whether or not it changes anything.
fn grade_json(grade: &ColorGrade) -> Value {
    json!({
        "look": grade.look,
        "look_intensity": round3(grade.look_intensity),
        "exposure": round3(grade.exposure),
        "contrast": round3(grade.contrast),
        "saturation": round3(grade.saturation),
        "temperature": round3(grade.temperature),
        "tint": round3(grade.tint),
        "shadows_level": round3(grade.shadows_level),
        "midtones_level": round3(grade.midtones_level),
        "highlights_level": round3(grade.highlights_level),
        "enabled": !grade.off,
    })
}

fn zoom_mode_name(mode: ZoomMode) -> &'static str {
    match mode {
        ZoomMode::ZoomIn => "in",
        ZoomMode::InOut => "inOut",
        ZoomMode::ZoomOut => "out",
    }
}

/// A transform as an answer shows it, with any zoom or move inside it.
fn transform_json(transform: &ClipTransform) -> Value {
    json!({
        "scale": round3(transform.scale),
        "x": round3(transform.x),
        "y": round3(transform.y),
        "zoom": transform.zoom.map(|zoom| json!({
            "mode": zoom_mode_name(zoom.mode),
            "from": zoom.from.map(round3),
            "p1": round3(zoom.p1),
            "p2": round3(zoom.p2),
            "p3": round3(zoom.p3),
            "p4": round3(zoom.p4),
            "smooth": zoom.smooth,
        })),
        "x_move": transform.x_move.map(|axis| json!({
            "mode": zoom_mode_name(axis.mode),
            "from": round3(axis.from),
            "p1": round3(axis.p1),
            "p2": round3(axis.p2),
            "p3": round3(axis.p3),
            "p4": round3(axis.p4),
            "smooth": axis.smooth,
        })),
        "y_move": transform.y_move.map(|axis| json!({
            "mode": zoom_mode_name(axis.mode),
            "from": round3(axis.from),
            "p1": round3(axis.p1),
            "p2": round3(axis.p2),
            "p3": round3(axis.p3),
            "p4": round3(axis.p4),
            "smooth": axis.smooth,
        })),
    })
}

fn ramp_json(ramp: &SpeedRamp) -> Value {
    json!({
        "in_from": round3(ramp.in_from),
        "in_to": round3(ramp.in_to),
        "out_from": round3(ramp.out_from),
        "out_to": round3(ramp.out_to),
        "start_speed": round3(ramp.start_speed),
        "end_speed": round3(ramp.end_speed),
    })
}

/// A title's look, for the clips that have one.
fn title_style_json(clip: &Clip) -> Value {
    if clip.kind != ClipKind::Text {
        return Value::Null;
    }
    let style = &clip.text;
    json!({
        "font": style.font_name,
        "size": round3(style.size),
        "bold": style.bold,
        "color": colour_hex(style.color),
        "x": round3(style.x),
        "y": round3(style.y),
        "outline": style.outline.map(|outline| json!({
            "on": outline.on,
            "color": colour_hex(outline.color),
            "width": round3(outline.width),
        })),
        "shadow": style.shadow.map(|shadow| json!({
            "on": shadow.on,
            "color": colour_hex(shadow.color),
            "opacity": round3(shadow.opacity),
            "blur": round3(shadow.blur),
            "distance": round3(shadow.distance),
        })),
    })
}

fn clip_rows(project: &Project, ids: Vec<Uuid>) -> Vec<Value> {
    let mut clips: Vec<&Clip> = ids.iter().filter_map(|id| project.clip(*id)).collect();
    // Reading order: down the timeline, and where two start together, the picture before its sound.
    clips.sort_by(|a, b| clip_order(project, a).cmp(&clip_order(project, b)));
    clips
        .iter()
        .map(|clip| clip_json(project, clip))
        .collect()
}

/// Where a clip sits in reading order: its start, then video tracks before audio ones.
fn clip_order(project: &Project, clip: &Clip) -> (i64, u8, usize) {
    let start = (clip.start * 1000.0).round() as i64;
    if let Some(index) = project
        .video_tracks
        .iter()
        .position(|track| track.id == clip.track_id)
    {
        return (start, 0, index);
    }
    if let Some(index) = project
        .audio_tracks
        .iter()
        .position(|track| track.id == clip.track_id)
    {
        return (start, 1, index);
    }
    (start, 2, 0)
}

/// What to call a clip in an answer: the asset's name, or what kind of thing it is.
fn clip_name(project: &Project, clip: &Clip) -> String {
    if let Some(asset) = clip.asset_id.and_then(|id| project.asset(id)) {
        return asset.name.clone();
    }
    match clip.kind {
        ClipKind::Text => clip.text.string.clone(),
        ClipKind::Solid => "Solid".to_owned(),
        ClipKind::Audio => "Sound".to_owned(),
        _ => "Clip".to_owned(),
    }
}

fn asset_json(project: &Project, asset: &MediaAsset) -> Value {
    let clips = project
        .clips
        .iter()
        .filter(|clip| clip.asset_id == Some(asset.id))
        .count();
    json!({
        "id": asset.id.to_string(),
        "name": asset.name,
        "kind": media_kind_name(asset.kind),
        "path": asset.path,
        "duration": round3(asset.duration),
        "width": asset.width,
        "height": asset.height,
        "fps": round3(asset.fps),
        "has_audio": asset.has_audio,
        "clips": clips,
        "online": Path::new(&asset.path).exists(),
    })
}

fn asset_rows(project: &Project) -> Vec<Value> {
    project
        .assets
        .iter()
        .map(|asset| asset_json(project, asset))
        .collect()
}

fn marker_json(marker: &Marker) -> Value {
    json!({
        "id": marker.id.to_string(),
        "time": round3(marker.time),
        "name": marker.name,
        "color": tint_name(marker.tint),
    })
}

fn marker_rows(project: &Project) -> Vec<Value> {
    project
        .marker_list()
        .iter()
        .map(|marker| marker_json(marker))
        .collect()
}

fn list_clips(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let project = &session.project;
    let mut ids: Vec<Uuid> = if let Some(track) = text_arg(args, &["track"]) {
        let id = track_by_name(project, &track).ok_or_else(|| format!("There's no {track}."))?;
        project
            .clips
            .iter()
            .filter(|clip| clip.track_id == id)
            .map(|clip| clip.id)
            .collect()
    } else {
        project.clips.iter().map(|clip| clip.id).collect()
    };
    let wanted = list_arg(args, &["clip_ids", "clipIds"]);
    if !wanted.is_empty() {
        let keep: Vec<Uuid> = wanted.iter().filter_map(|text| Uuid::parse(text)).collect();
        ids.retain(|id| keep.contains(id));
    }
    ids.sort_by(|a, b| {
        match (project.clip(*a), project.clip(*b)) {
            (Some(left), Some(right)) => clip_order(project, left).cmp(&clip_order(project, right)),
            _ => std::cmp::Ordering::Equal,
        }
    });
    let count = ids.len();
    Ok(CallToolResult::json(
        &json!({ "clips": clip_rows(project, ids), "count": count }),
    ))
}

// ---------------------------------------------------------------------------------------------
// Placing and cutting

/// `add_clip`: a library item dragged onto the timeline. A video with sound comes in as a linked
/// pair, and whatever is underneath where it lands is trimmed away — an overwrite edit, as on the
/// timeline. (`MCPTools.swift:269`.)
fn add_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let asset_id = needs_id(args, &["asset_id", "assetId"], "asset_id")?;
    let asset = session
        .project
        .asset(asset_id)
        .cloned()
        .ok_or_else(|| format!("No asset with id {asset_id}; list_assets lists them."))?;
    let audio_only = asset.kind == MediaKind::Audio;
    let default_track = if audio_only { "A1" } else { "V1" };
    let requested = text_arg(args, &["track"]).unwrap_or_else(|| default_track.to_owned());
    let track = track_by_name(&session.project, &requested)
        .ok_or_else(|| format!("There's no {requested} in this project."))?;
    let wanted = if audio_only {
        TrackKind::Audio
    } else {
        TrackKind::Video
    };
    if track_kind_of(&session.project, track) != Some(wanted) {
        return Err(format!(
            "{requested} is a {} track, and {} goes on a {} one.",
            if audio_only { "video" } else { "audio" },
            asset.name,
            if audio_only { "audio" } else { "video" }
        ));
    }

    let fps = session.project.fps.max(1.0);
    let start = match number(args, &["start"]) {
        Some(start) => start.max(0.0),
        None => session
            .project
            .clips
            .iter()
            .filter(|clip| clip.track_id == track)
            .map(|clip| clip.end())
            .fold(0.0_f64, f64::max),
    };
    let source = number(args, &["source_start", "sourceStart"]).unwrap_or(0.0).max(0.0);
    if asset.kind != MediaKind::Image && source >= asset.duration - 0.05 {
        return Err(format!(
            "source_start is past the end of {} ({}s).",
            asset.name,
            round3(asset.duration)
        ));
    }
    let rest = if asset.kind == MediaKind::Image {
        5.0
    } else {
        (asset.duration - source).max(0.0)
    };
    let ceiling = if asset.kind == MediaKind::Image { 3600.0 } else { rest };
    let length = number(args, &["duration"])
        .unwrap_or(rest)
        .clamp(1.0 / fps, ceiling.max(1.0 / fps));
    let start = session.project.snap_frame(start);
    let length = session.project.snap_frame(length).max(1.0 / fps);
    let source_start = if asset.kind == MediaKind::Image { 0.0 } else { source };

    let made = change(session, |project| {
        let picture_kind = match asset.kind {
            MediaKind::Video => ClipKind::Video,
            MediaKind::Audio => ClipKind::Audio,
            MediaKind::Image => ClipKind::Image,
        };
        let mut clips: Vec<Clip> = Vec::new();
        if !audio_only {
            let mut picture = Clip::new(track, picture_kind, start, length);
            picture.asset_id = Some(asset.id);
            picture.source_start = source_start;
            clips.push(picture);
        } else {
            let mut sound = Clip::new(track, ClipKind::Audio, start, length);
            sound.asset_id = Some(asset.id);
            sound.source_start = source_start;
            clips.push(sound);
        }
        if !audio_only && asset.has_audio {
            // The sound comes with the picture, on a free audio track, and the two move together.
            let audio_track = free_audio_track(project, start, length)
                .or_else(|| project.audio_tracks.first().map(|track| track.id))
                .unwrap_or_else(|| {
                    let track = Track::new(TrackKind::Audio);
                    let id = track.id;
                    project.audio_tracks.push(track);
                    id
                });
            let mut sound = Clip::new(audio_track, ClipKind::Audio, start, length);
            sound.asset_id = Some(asset.id);
            sound.source_start = source_start;
            let link = Uuid::new();
            clips[0].link_id = Some(link);
            sound.link_id = Some(link);
            clips.push(sound);
        }
        for clip in &clips {
            project.clips.push(clip.clone());
        }
        for clip in &clips {
            edit::resolve_overlaps(project, clip.id);
        }
        clips
            .iter()
            .filter_map(|clip| {
                project.clip(clip.id).map(|kept| {
                    json!({
                        "id": kept.id.to_string(),
                        "track": track_name(project, kept.track_id),
                        "start": round3(kept.start),
                        "end": round3(kept.end()),
                    })
                })
            })
            .collect::<Vec<Value>>()
    })?;
    Ok(CallToolResult::json(&json!({ "added": made })))
}

/// The first audio track with nothing where the clip is about to go.
fn free_audio_track(project: &Project, start: f64, length: f64) -> Option<Uuid> {
    project
        .audio_tracks
        .iter()
        .find(|track| {
            !project.clips.iter().any(|clip| {
                clip.track_id == track.id && clip.start < start + length && clip.end() > start
            })
        })
        .map(|track| track.id)
}

/// `move_clip`: in time, and to another track of the same kind. Anything linked to it follows.
fn move_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let target = needs_number(args, &["start"], "start")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let mut to_track: Option<Uuid> = None;
    if let Some(name) = text_arg(args, &["track"]) {
        let found =
            track_by_name(&session.project, &name).ok_or_else(|| format!("There's no {name}."))?;
        if track_kind_of(&session.project, found) != Some(clip.kind.track_kind()) {
            return Err(format!(
                "{name} is a {} track, and {} is {}.",
                if clip.kind == ClipKind::Audio { "video" } else { "audio" },
                clip_name(&session.project, &clip),
                clip_kind_name(clip.kind)
            ));
        }
        to_track = Some(found);
    }
    let start = session.project.snap_frame(target.max(0.0));
    let delta = start - clip.start;
    let ids = linked_unlocked(&session.project, id);
    let rows = change(session, |project| {
        for clip_id in &ids {
            if let Some(moving) = project.clip_mut(*clip_id) {
                moving.start = (moving.start + delta).max(0.0);
            }
        }
        if let Some(track) = to_track {
            if let Some(moved) = project.clip_mut(id) {
                moved.track_id = track;
            }
        }
        for clip_id in &ids {
            edit::resolve_overlaps(project, *clip_id);
        }
        clip_rows(project, ids.clone())
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `trim_clip`: the start edge, the end edge, or both. The source moves with the start edge, as it
/// does when a clip's head is dragged on the timeline. (`MCPTools.swift:329`.)
fn trim_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let fps = session.project.fps.max(1.0);
    let speed = clip.speed.max(0.01);
    let mut new_start = clip.start;
    let mut new_end = clip.end();
    if let Some(start) = number(args, &["start"]) {
        // Never before the beginning of the file the clip plays.
        let earliest = if clip.plays_source() {
            clip.start - clip.source_start / speed
        } else {
            0.0
        };
        new_start = session.project.snap_frame(start.max(0.0).max(earliest));
    }
    if let Some(end) = number(args, &["end"]) {
        let mut latest = f64::INFINITY;
        if clip.plays_source() {
            if let Some(asset) = clip.asset_id.and_then(|asset| session.project.asset(asset)) {
                if asset.duration > clip.source_start {
                    latest = clip.start + (asset.duration - clip.source_start) / speed;
                }
            }
        }
        new_end = session.project.snap_frame(end.min(latest).max(0.0));
    }
    if new_end - new_start < 1.0 / fps {
        return Err("That would leave the clip with no length.".to_owned());
    }
    let head = new_start - clip.start;
    let tail = new_end - clip.end();
    if head.abs() < 1e-9 && tail.abs() < 1e-9 {
        return Ok(CallToolResult::json(
            &json!({ "clips": clip_rows(&session.project, vec![id]) }),
        ));
    }
    let ids = linked_unlocked(&session.project, id);
    let rows = change(session, |project| {
        for clip_id in &ids {
            let primary = *clip_id == id;
            let Some(editing) = project.clip_mut(*clip_id) else {
                continue;
            };
            if primary {
                editing.start = new_start;
                editing.duration = new_end - new_start;
            } else {
                editing.start = (editing.start + head).max(0.0);
                editing.duration = (editing.duration + tail - head).max(0.0);
            }
            if editing.plays_source() && head.abs() > 0.0 {
                editing.source_start = (editing.source_start + head * speed).max(0.0);
            }
            editing.clamp_fades();
        }
        clip_rows(project, ids.clone())
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `split_clip`: the blade at `at`, on the clip and on anything linked to it.
fn split_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let at = session
        .project
        .snap_frame(needs_number(args, &["at"], "at")?);
    let fps = session.project.fps.max(1.0);
    if at <= clip.start + 0.5 / fps || at >= clip.end() - 0.5 / fps {
        return Err(format!(
            "{}s isn't inside the clip ({}–{}).",
            round3(at),
            round3(clip.start),
            round3(clip.end())
        ));
    }
    let ids = linked_unlocked(&session.project, id);
    let (left, right, skipped) = change(session, |project| {
        let outcome = edit::split(project, &ids, at);
        // The split keeps the head's id and gives the tail's pieces the new ones, in order.
        let tails: Vec<Uuid> = outcome.created.iter().skip(1).step_by(2).copied().collect();
        (
            clip_rows(project, ids.clone()),
            clip_rows(project, tails),
            outcome
                .skipped
                .iter()
                .map(|skipped| skipped.to_string())
                .collect::<Vec<String>>(),
        )
    })?;
    Ok(CallToolResult::json(&json!({
        "left": left,
        "right": right,
        "skipped": skipped,
    })))
}

/// `delete_clips`: takes the clips and anything linked to them, closing the gap with `ripple`.
fn delete_clips(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let wanted = listed_ids(args, &["clip_ids", "clipIds", "clip_id", "clipId"])?;
    let ripple = flag(args, &["ripple"]).unwrap_or(false);
    let mut all: Vec<Uuid> = Vec::new();
    for id in &wanted {
        if session.project.clip(*id).is_none() {
            return Err(format!("No clip with id {id}; list_clips lists them."));
        }
        for linked in linked_unlocked(&session.project, *id) {
            if !all.contains(&linked) {
                all.push(linked);
            }
        }
    }
    let all: Vec<Uuid> = all
        .into_iter()
        .filter(|id| {
            session
                .project
                .clip(*id)
                .is_some_and(|clip| !session.project.is_locked(clip.track_id))
        })
        .collect();
    if all.is_empty() {
        return Err("Nothing to delete: those clips are on locked tracks.".to_owned());
    }
    let count = all.len();
    change(session, |project| edit::remove(project, &all, ripple))?;
    Ok(CallToolResult::text(format!(
        "Deleted {count} clip{}.",
        if count == 1 { "" } else { "s" }
    )))
}

/// `ripple_delete`: everything inside a range comes out and the hole closes.
fn ripple_delete(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let from = needs_number(args, &["from", "start"], "from")?;
    let to = needs_number(args, &["to", "end"], "to")?;
    let (from, to) = (from.min(to), from.max(to));
    if to - from <= 1e-6 {
        return Err("That range is empty.".to_owned());
    }
    let names = list_arg(args, &["tracks", "track"]);
    let tracks: Vec<Uuid> = if names.is_empty() {
        session
            .project
            .video_tracks
            .iter()
            .chain(session.project.audio_tracks.iter())
            .filter(|track| !track.locked)
            .map(|track| track.id)
            .collect()
    } else {
        let mut ids = Vec::new();
        for name in &names {
            let id = track_by_name(&session.project, name)
                .ok_or_else(|| format!("There's no {name}."))?;
            if session.project.is_locked(id) {
                return Err(format!("{name} is locked."));
            }
            ids.push(id);
        }
        ids
    };
    let count = tracks.len();
    change(session, |project| edit::ripple_remove(project, from, to, &tracks))?;
    Ok(CallToolResult::json(&json!({
        "from": round3(from),
        "to": round3(to),
        "tracks": names,
        "removed": round3(to - from),
        "note": format!("Removed {}s on {count} track{}.", round3(to - from), if count == 1 { "" } else { "s" }),
    })))
}

/// The ids a delete takes: an array of them, or one.
fn listed_ids(args: &Value, names: &[&str]) -> Result<Vec<Uuid>, String> {
    let texts = list_arg(args, names);
    if texts.is_empty() {
        return Err("clip_ids is needed.".to_owned());
    }
    let mut ids = Vec::new();
    for text in texts {
        let id = Uuid::parse(text.trim())
            .ok_or_else(|| format!("{text} isn't a clip id; list_clips lists them."))?;
        ids.push(id);
    }
    Ok(ids)
}

/// Every clip that moves with `id` — itself, and whatever shares its link — that is not locked.
fn linked_unlocked(project: &Project, id: Uuid) -> Vec<Uuid> {
    let Some(clip) = project.clip(id) else {
        return Vec::new();
    };
    let mut ids = vec![id];
    if let Some(link) = clip.link_id {
        for other in &project.clips {
            if other.id != id && other.link_id == Some(link) {
                ids.push(other.id);
            }
        }
    }
    ids.retain(|id| {
        project
            .clip(*id)
            .is_some_and(|clip| !project.is_locked(clip.track_id))
    });
    ids
}

/// `set_clip_properties`: speed, level, fades, a solid's colour, a title's words.
fn set_clip_properties(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let speed = number(args, &["speed"]);
    let gain = number(args, &["gain_db", "gainDB", "gain"]);
    let fade_in = number(args, &["fade_in", "fadeIn"]);
    let fade_out = number(args, &["fade_out", "fadeOut"]);
    let colour = text_arg(args, &["color", "colour"]);
    let words = text_arg(args, &["text"]);
    if speed.is_none()
        && gain.is_none()
        && fade_in.is_none()
        && fade_out.is_none()
        && colour.is_none()
        && words.is_none()
    {
        return Err(
            "Give speed, gain_db, fade_in, fade_out, color or text — whatever should change."
                .to_owned(),
        );
    }
    if let Some(speed) = speed {
        if !clip.plays_source() {
            return Err(format!(
                "{} is a {} clip; only video and sound clips have a speed.",
                clip_name(&session.project, &clip),
                clip_kind_name(clip.kind)
            ));
        }
        if !(0.05..=100.0).contains(&speed) {
            return Err("speed is 0.05…100 (1 is normal).".to_owned());
        }
    }
    if let Some(gain) = gain {
        if clip.kind != ClipKind::Audio {
            return Err(format!(
                "{} has no sound of its own; its level is set on the linked audio clip.",
                clip_name(&session.project, &clip)
            ));
        }
        if !(-60.0..=12.0).contains(&gain) {
            return Err("gain_db is −60…12.".to_owned());
        }
    }
    let parsed_colour = match &colour {
        Some(text) => Some(
            colour_of(text)
                .ok_or_else(|| format!("color is a hex colour like #000000, not {text}."))?,
        ),
        None => None,
    };
    if let Some(_words) = &words {
        if clip.kind != ClipKind::Text {
            return Err(format!(
                "{} isn't a title; only titles carry words.",
                clip_name(&session.project, &clip)
            ));
        }
    }
    if colour.is_some() && !matches!(clip.kind, ClipKind::Solid | ClipKind::Text) {
        return Err(format!(
            "{} is a {} clip: its look is set by the grade, not by a fill colour.",
            clip_name(&session.project, &clip),
            clip_kind_name(clip.kind)
        ));
    }

    let rows = change(session, |project| {
        if let Some(speed) = speed {
            apply_speed(project, &[id], speed);
        }
        let Some(editing) = project.clip_mut(id) else {
            return Vec::new();
        };
        if let Some(gain) = gain {
            editing.gain_db = gain;
        }
        if let Some(fade_in) = fade_in {
            editing.fade_in = fade_in.max(0.0);
        }
        if let Some(fade_out) = fade_out {
            editing.fade_out = fade_out.max(0.0);
        }
        if let Some(colour) = parsed_colour {
            match editing.kind {
                ClipKind::Solid => editing.color = colour,
                ClipKind::Text => editing.text.color = colour,
                _ => {}
            }
        }
        if let Some(words) = &words {
            editing.text.string = words.clone();
        }
        editing.clamp_fades();
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// Sets the speed and retimes the clip, keeping the same part of the file; whatever followed on the
/// track slides over to stay butted up. (`MCPTools.swift:357`.)
fn apply_speed(project: &mut Project, ids: &[Uuid], speed: f64) {
    let speed = speed.clamp(0.05, 100.0);
    let minimum = 1.0 / project.fps.max(1.0);
    for id in ids {
        let Some(index) = project.clips.iter().position(|clip| clip.id == *id) else {
            continue;
        };
        if !project.clips[index].plays_source() {
            continue;
        }
        let old_speed = project.clips[index].speed.max(0.01);
        let old_duration = project.clips[index].duration;
        let old_end = project.clips[index].end();
        let track = project.clips[index].track_id;
        let new_duration = (old_duration * old_speed / speed).max(minimum);
        project.clips[index].duration = new_duration;
        project.clips[index].speed = speed;
        let delta = new_duration - old_duration;
        if delta.abs() < 1e-9 {
            continue;
        }
        for clip in &mut project.clips {
            if clip.track_id == track && clip.id != *id && clip.start >= old_end - 1e-9 {
                clip.start = (clip.start + delta).max(0.0);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tracks and the sequence

/// `add_track`: one more, on top of the others of its kind ("Added V3."). (`MCPTools.swift:536`.)
fn add_track(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let kind = match text_arg(args, &["kind"]).as_deref() {
        Some("video") => TrackKind::Video,
        Some("audio") => TrackKind::Audio,
        Some(other) => return Err(format!("kind is video or audio, not {other}.")),
        None => return Err("kind is needed: video or audio.".to_owned()),
    };
    let count = change(session, |project| {
        match kind {
            TrackKind::Video => project.video_tracks.push(Track::new(TrackKind::Video)),
            TrackKind::Audio => project.audio_tracks.push(Track::new(TrackKind::Audio)),
        }
        match kind {
            TrackKind::Video => project.video_tracks.len(),
            TrackKind::Audio => project.audio_tracks.len(),
        }
    })?;
    Ok(CallToolResult::text(format!(
        "Added {}{count}.",
        if kind == TrackKind::Video { "V" } else { "A" }
    )))
}

/// `remove_track`: the track and everything on it. The last track of a kind stays.
fn remove_track(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let name = needs_text(args, &["track"], "track")?;
    let id = track_by_name(&session.project, &name).ok_or_else(|| format!("There's no {name}."))?;
    if session.project.is_locked(id) {
        return Err(format!("{name} is locked."));
    }
    let kind = track_kind_of(&session.project, id).unwrap_or(TrackKind::Video);
    let total = match kind {
        TrackKind::Video => session.project.video_tracks.len(),
        TrackKind::Audio => session.project.audio_tracks.len(),
    };
    if total <= 1 {
        return Err(format!(
            "{name} is the only {} track; the timeline needs it.",
            if kind == TrackKind::Video { "video" } else { "audio" }
        ));
    }
    let label = track_name(&session.project, id);
    change(session, |project| {
        match kind {
            TrackKind::Video => project.video_tracks.retain(|track| track.id != id),
            TrackKind::Audio => project.audio_tracks.retain(|track| track.id != id),
        }
        project.clips.retain(|clip| clip.track_id != id);
    })?;
    Ok(CallToolResult::text(format!("Removed {label}.")))
}

/// `set_track`: what a track's switches are set to. (`MCPTools.swift:1509`.)
fn set_track(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let name = needs_text(args, &["track"], "track")?;
    let id = track_by_name(&session.project, &name).ok_or_else(|| format!("There's no {name}."))?;
    let hidden = flag(args, &["hidden"]);
    let muted = flag(args, &["muted"]);
    let solo = flag(args, &["solo"]);
    let locked = flag(args, &["locked"]);
    let gain = number(args, &["gain_db", "gainDB", "gain"]).map(|gain| gain.clamp(-60.0, 12.0));
    if hidden.is_none()
        && muted.is_none()
        && solo.is_none()
        && locked.is_none()
        && gain.is_none()
    {
        return Err("Give hidden, muted, solo, locked or gain_db.".to_owned());
    }
    let label = track_name(&session.project, id);
    let row = change(session, |project| {
        let track = project
            .video_tracks
            .iter_mut()
            .chain(project.audio_tracks.iter_mut())
            .find(|track| track.id == id);
        let Some(track) = track else {
            return Value::Null;
        };
        if let Some(hidden) = hidden {
            track.hidden = hidden;
        }
        if let Some(muted) = muted {
            track.muted = muted;
        }
        if let Some(solo) = solo {
            track.solo = solo;
        }
        if let Some(locked) = locked {
            track.locked = locked;
        }
        if let Some(gain) = gain {
            track.gain_db = gain;
        }
        json!({
            "track": label,
            "hidden": track.hidden,
            "muted": track.muted,
            "solo": track.solo,
            "locked": track.locked,
            "gain_db": round3(track.gain_db),
        })
    })?;
    Ok(CallToolResult::json(&row))
}

/// The frame rates §8 allows for a sequence.
const STANDARD_FPS: [f64; 11] = [
    23.976, 24.0, 25.0, 29.97, 30.0, 50.0, 59.94, 60.0, 100.0, 119.88, 120.0,
];

/// `set_project_settings` / `set_sequence`: the sequence's size, rate and dynamic range. Refused
/// while the sequence is locked, which is the app's own rule (`settingsLocked`).
fn set_project_settings(
    session: &mut EditorSession,
    args: &Value,
) -> Result<CallToolResult, String> {
    let row = apply_sequence(session, args)?;
    Ok(CallToolResult::json(&row))
}

/// `set_sequence`: the same change under the name §8.4 lists, answering just the four settings.
fn set_sequence(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let row = apply_sequence(session, args)?;
    Ok(CallToolResult::json(&json!({
        "width": row["width"],
        "height": row["height"],
        "fps": row["fps"],
        "hdr": row["hdr"],
    })))
}

fn apply_sequence(session: &mut EditorSession, args: &Value) -> Result<Value, String> {
    if session.project.settings_locked {
        return Err(
            "The sequence is locked (settingsLocked); unlock it in the app first.".to_owned(),
        );
    }
    let width = integer(args, &["width"]);
    let height = integer(args, &["height"]);
    if width.is_some() != height.is_some() {
        return Err("Give width and height together.".to_owned());
    }
    if let (Some(width), Some(height)) = (width, height) {
        if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) {
            return Err("Width and height are 16…8192.".to_owned());
        }
    }
    let fps = match number(args, &["fps"]) {
        Some(fps) => {
            let matched = STANDARD_FPS
                .iter()
                .find(|standard| (**standard - fps).abs() < 0.01)
                .copied();
            match matched {
                Some(standard) => Some(standard),
                None => {
                    return Err(
                        "fps is 23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 100, 119.88 or 120."
                            .to_owned(),
                    );
                }
            }
        }
        None => None,
    };
    let hdr = flag(args, &["hdr"]);
    if width.is_none() && fps.is_none() && hdr.is_none() {
        return Err("Give width and height, an fps, or hdr — whatever should change.".to_owned());
    }
    let row = change(session, |project| {
        if let (Some(width), Some(height)) = (width, height) {
            project.width = width;
            project.height = height;
        }
        if let Some(fps) = fps {
            project.fps = fps;
        }
        if let Some(hdr) = hdr {
            project.hdr = if hdr { Some(true) } else { None };
        }
        json!({
            "width": project.width,
            "height": project.height,
            "fps": round3(project.fps),
            "hdr": project.is_hdr(),
            "settings_locked": project.settings_locked,
        })
    })?;
    Ok(row)
}

// ---------------------------------------------------------------------------------------------
// Markers

/// `add_marker`: a mark on the ruler. (`MCPTools.swift:1135`.)
fn add_marker(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let time = session
        .project
        .snap_frame(needs_number(args, &["time"], "time")?.max(0.0));
    let tint = match text_arg(args, &["color", "colour"]) {
        Some(text) => {
            tint_of(&text).ok_or_else(|| format!("color is white, yellow, green, blue, purple or red, not {text}."))?
        }
        None => MarkerTint::Yellow,
    };
    let existing = session.project.markers.as_ref().map(Vec::len).unwrap_or(0);
    let name = text_arg(args, &["name"]).unwrap_or_else(|| format!("Marker {}", existing + 1));
    let row = change(session, |project| {
        let id = Uuid::new();
        let marker = Marker {
            id,
            time,
            name: name.clone(),
            tint,
        };
        project
            .markers
            .get_or_insert_with(Vec::new)
            .push(marker.clone());
        json!({
            "id": marker.id.to_string(),
            "time": round3(marker.time),
            "name": marker.name,
            "color": tint_name(marker.tint),
        })
    })?;
    Ok(CallToolResult::json(&row))
}

/// `remove_marker`: named markers, or every one with `all: true`. (`MCPTools.swift:1160`.)
fn remove_marker(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let all = flag(args, &["all"]).unwrap_or(false);
    let ids = listed_ids(args, &["marker_ids", "markerIds", "marker_id", "markerId"]);
    let ids = match ids {
        Ok(ids) => ids,
        Err(message) if !all => return Err(format!("{message} Or all: true.")),
        Err(_) => Vec::new(),
    };
    if ids.is_empty() && !all {
        return Err("Give marker_id, marker_ids, or all: true.".to_owned());
    }
    let left = change(session, |project| {
        if let Some(markers) = project.markers.as_mut() {
            markers.retain(|marker| !all && !ids.contains(&marker.id));
        }
        if project
            .markers
            .as_ref()
            .is_some_and(|markers| markers.is_empty())
        {
            project.markers = None;
        }
        project.marker_list().len()
    })?;
    Ok(CallToolResult::text(format!(
        "{left} marker{} left.",
        if left == 1 { "" } else { "s" }
    )))
}

// ---------------------------------------------------------------------------------------------
// Media

/// `import_media`: files or folders into the library, probed with ffprobe. (`MCPTools.swift:167`.)
fn import_media(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let paths = list_arg(args, &["paths", "path"]);
    if paths.is_empty() {
        return Err("paths is needed: files or folders.".to_owned());
    }
    // What is on disk, before anything changes: a folder brings in everything inside it.
    let mut files: Vec<PathBuf> = Vec::new();
    for path in &paths {
        let path = PathBuf::from(path);
        if path.is_dir() {
            files.extend(engine::media_in(&path));
        } else if path.exists() {
            files.push(path);
        } else {
            return Err(format!("There's no file or folder at {}", path.display()));
        }
    }
    let mut imported: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut fresh: Vec<MediaAsset> = Vec::new();
    for path in files {
        let shown = path.display().to_string();
        if session
            .project
            .assets
            .iter()
            .any(|asset| asset.path.eq_ignore_ascii_case(&shown))
        {
            skipped.push(shown);
            continue;
        }
        match engine::probe(&path) {
            Ok(info) => fresh.push(info.to_asset()),
            Err(error) => failed.push(json!({ "path": shown, "why": error.to_string() })),
        }
    }
    if !fresh.is_empty() {
        let added = change(session, |project| {
            let mut rows = Vec::new();
            for asset in &fresh {
                project.assets.push(asset.clone());
                rows.push(asset_json(project, asset));
            }
            rows
        })?;
        imported = added;
    }
    Ok(CallToolResult::json(&json!({
        "imported": imported,
        "failed": failed,
        "skipped": skipped,
    })))
}

/// `probe_media`: what ffprobe makes of one file, without importing it.
fn probe_media(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let path = if let Some(text) = text_arg(args, &["path"]) {
        PathBuf::from(text)
    } else {
        let id = needs_id(args, &["asset_id", "assetId"], "path (or asset_id)")?;
        let asset = session
            .project
            .asset(id)
            .ok_or_else(|| format!("No asset with id {id}; list_assets lists them."))?;
        PathBuf::from(&asset.path)
    };
    if !path.is_file() {
        return Err(format!("{} isn't a file.", path.display()));
    }
    let info = engine::probe(&path).map_err(|error| error.to_string())?;
    Ok(CallToolResult::json(&json!({
        "path": info.path.display().to_string(),
        "name": info.name,
        "kind": media_kind_name(info.kind),
        "duration": round3(info.duration),
        "width": info.width,
        "height": info.height,
        "fps": round3(info.fps),
        "has_audio": info.has_audio,
    })))
}

// ---------------------------------------------------------------------------------------------
// Export

/// `export`: the cut written to a file, waited for. (§8.4 `export`; the Swift job queue is replaced
/// by one synchronous ffmpeg run, so the answer is the finished file.)
fn export(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let project = session.project.clone();
    if project.clips.is_empty() {
        return Err("The timeline is empty.".to_owned());
    }
    let audio_only = text_arg(args, &["format"])
        .is_some_and(|format| format.eq_ignore_ascii_case("audio"));
    if audio_only
        && !project
            .clips
            .iter()
            .any(|clip| clip.kind == ClipKind::Audio)
    {
        return Err("There's no sound on the timeline.".to_owned());
    }
    let shape = match text_arg(args, &["shape"]).as_deref() {
        None | Some("") | Some("original") => engine::Shape::Original,
        Some("vertical") => engine::Shape::Vertical,
        Some("square") => engine::Shape::Square,
        Some("portrait") => engine::Shape::Portrait,
        Some(other) => {
            return Err(format!(
                "shape is original, vertical, square or portrait, not {other}."
            ));
        }
    };
    let height_limit = match number(args, &["height"]) {
        Some(height) => {
            if !(144.0..=4320.0).contains(&height) {
                return Err("height is 144…4320.".to_owned());
            }
            Some(height.round() as u32)
        }
        None => None,
    };
    let codec = match text_arg(args, &["codec"]).as_deref() {
        Some("hevc") => engine::Codec::Hevc,
        _ => engine::Codec::H264,
    };
    let quality = match text_arg(args, &["quality"]).as_deref() {
        Some("web") => engine::Quality::Web,
        _ => engine::Quality::High,
    };
    let include_audio = flag(args, &["include_audio", "includeAudio"]).unwrap_or(true);
    let loudness = match number(args, &["loudness"]) {
        Some(loudness) => {
            if !(-40.0..=-5.0).contains(&loudness) {
                return Err("loudness is a LUFS target, −40…−5 (like −14).".to_owned());
            }
            Some(loudness)
        }
        None => None,
    };
    let range = if flag(args, &["range_only", "rangeOnly"]).unwrap_or(false) {
        match (project.in_point, project.out_point) {
            (Some(start), Some(end)) if end > start => Some((start, end)),
            _ => return Err("There's no in/out range to export.".to_owned()),
        }
    } else {
        None
    };
    let reframe = (
        number(args, &["reframe_x"]).unwrap_or(0.5).clamp(0.0, 1.0),
        number(args, &["reframe_y"]).unwrap_or(0.5).clamp(0.0, 1.0),
    );

    // Where the file goes: the project's export folder, else beside the project, else here.
    let extension = if audio_only { "m4a" } else { "mp4" };
    let base = text_arg(args, &["name"])
        .or_else(|| project.export_name.clone())
        .unwrap_or_else(|| session.name.clone());
    let base = sanitize_name(&base);
    let folder = export_folder(&project, session.path.as_deref());
    let mut path = folder.join(format!("{base}.{extension}"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} {n}.{extension}"));
        n += 1;
    }

    // An audio export writes the mix alone, so the pictures are left out of the copy that is planned.
    let source = if audio_only {
        let mut only_sound = project.clone();
        only_sound.clips.retain(|clip| clip.kind == ClipKind::Audio);
        only_sound
    } else {
        project.clone()
    };
    let mut settings = engine::Settings::for_project(&source, path.clone());
    let (width, height) = shape.size(source.width, source.height, height_limit);
    settings.width = width;
    settings.height = height;
    settings.shape = shape;
    settings.codec = codec;
    settings.quality = quality;
    settings.include_audio = include_audio || audio_only;
    settings.loudness = loudness;
    settings.range = range;
    settings.reframe = reframe;

    let plan = engine::plan(&source, &settings).map_err(|error| error.to_string())?;
    eprintln!("editroom mcp: {}", plan.command());
    let mut reported = -1_i32;
    engine::run_export(&plan, |fraction| {
        let percent = (fraction * 100.0).round() as i32;
        if percent / 10 != reported / 10 {
            reported = percent;
            eprintln!("editroom mcp: export {percent}%");
        }
    })
    .map_err(|error| format!("The export failed: {error}"))?;

    let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let mut record = json!({
        "file": path.display().to_string(),
        "size": if audio_only { "audio".to_owned() } else { format!("{width}×{height}") },
        "status": "done",
        "bytes": bytes,
        "duration": round3(plan.duration),
    });
    if let Some(target) = loudness {
        if let Ok(measured) = engine::export::measure_loudness(&path) {
            record["loudness_lufs"] = json!(round3(measured.lufs));
            record["true_peak_dbtp"] = json!(round3(measured.true_peak));
            if (measured.lufs - target).abs() > 1.0 {
                record["note"] = json!(format!(
                    "The target was {target:.0} LUFS; the sound is too quiet or too short to reach it."
                ));
            }
        }
    }
    session.last_export = Some(record.clone());
    Ok(CallToolResult::json(&record))
}

/// Where an export lands: the folder the project last exported to, else beside its file.
fn export_folder(project: &Project, project_path: Option<&Path>) -> PathBuf {
    if let Some(dir) = &project.export_dir {
        let folder = PathBuf::from(dir);
        if folder.is_dir() {
            return folder;
        }
    }
    if let Some(parent) = project_path.and_then(Path::parent) {
        if parent.is_dir() {
            return parent.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// A file name with the characters Windows refuses taken out of it.
fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            other => other,
        })
        .collect();
    let cleaned = cleaned.trim().to_owned();
    if cleaned.is_empty() {
        "Editroom".to_owned()
    } else {
        cleaned
    }
}

/// `export_status`: what the last export did. (§8.4 `export_status`; one at a time here.)
fn export_status(session: &EditorSession) -> Value {
    match &session.last_export {
        Some(record) => json!({ "exports": [record] }),
        None => json!({
            "exports": [],
            "note": "Nothing exported yet in this session.",
        }),
    }
}

// ---------------------------------------------------------------------------------------------
// Undo

/// `undo` / `redo`: one tool call is one step. (`MCPTools.swift:579`.)
fn history_step(session: &mut EditorSession, redo: bool) -> Result<CallToolResult, String> {
    let done = if redo {
        session.history.redo(&mut session.project)
    } else {
        session.history.undo(&mut session.project)
    };
    if !done {
        return Err(if redo {
            "Nothing to redo.".to_owned()
        } else {
            "Nothing to undo.".to_owned()
        });
    }
    session.auto_save()?;
    let clips = session.project.clips.len();
    Ok(CallToolResult::text(format!(
        "Done. {clips} clip{} on the timeline.",
        if clips == 1 { "" } else { "s" }
    )))
}

// ---------------------------------------------------------------------------------------------
// Reading, the two ways §8.4 names it

fn notes_file_for(path: &str) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("Editroom").join("Notes");
    let _ = std::fs::create_dir_all(&dir);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    Some(dir.join(format!("{:016x}.json", h.finish())))
}

fn load_disk_notes(path: &str) -> Vec<(f64, String)> {
    let Some(file) = notes_file_for(path) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_disk_notes(path: &str, notes: &[(f64, String)]) {
    if let Some(file) = notes_file_for(path)
        && let Ok(json) = serde_json::to_string_pretty(notes)
    {
        let _ = std::fs::write(file, json);
    }
}

/// `list_media`: returns the library with real cached visual SceneTags, speech transcripts, and
/// persistent MediaNotes (`MCPTools.swift:150`).
fn list_media(session: &EditorSession) -> CallToolResult {
    let project = &session.project;
    let rows: Vec<Value> = project
        .assets
        .iter()
        .map(|asset| {
            let mut row = asset_json(project, asset);
            row["folder"] = json!(folder_label(&asset.path));
            let file_path = PathBuf::from(asset.url());
            let merged_notes: Vec<(f64, String)> = match session.notes.get(&asset.id) {
                Some(in_mem) if !in_mem.is_empty() => in_mem.clone(),
                _ => load_disk_notes(asset.url()),
            };
            row["notes"] = if merged_notes.is_empty() {
                Value::Null
            } else {
                json!(
                    merged_notes
                        .iter()
                        .map(|(at, text)| json!({ "time": round3(*at), "text": text }))
                        .collect::<Vec<Value>>()
                )
            };
            let tags = engine::scene_tags::load_cached(&file_path).unwrap_or_default();
            row["shows"] = json!(tags);
            if let Some(tr) = engine::transcribe::load_cached(&file_path) {
                let preview: String = tr
                    .words
                    .iter()
                    .take(40)
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                row["speech"] = json!({
                    "language": tr.language,
                    "words": tr.words.len(),
                });
                row["says"] = json!(preview);
            } else {
                row["speech"] = Value::Null;
                row["says"] = Value::Null;
            }
            row
        })
        .collect();
    CallToolResult::json(&json!({ "assets": rows }))
}

/// The folder a file sits in, named the way the media panel names it.
fn folder_label(path: &str) -> String {
    Path::new(path)
        .parent()
        .and_then(|parent| parent.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `get_frame`: renders a graded, effects-applied, multi-track composited PNG frame of the
/// timeline at `time` (supporting Video, Image, and Solid layers with grades, LUTs, masks,
/// green screen, and transforms) and returns both the saved file path and inline base64 PNG.
fn get_frame(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let project = &session.project;
    if project.clips.is_empty() {
        return Err("The timeline is empty.".to_owned());
    }
    let time = project.snap_frame(number(args, &["time"]).unwrap_or_else(|| session.clock.time()).max(0.0));

    // Collect all visible Video / Image / Solid layers active at `time`, sorted bottom-to-top.
    let mut active_layers: Vec<(&crate::model::Clip, usize)> = Vec::new();
    for clip in &project.clips {
        if !matches!(clip.kind, ClipKind::Video | ClipKind::Image | ClipKind::Solid) {
            continue;
        }
        if time < clip.start || time >= clip.end() {
            continue;
        }
        let Some(rank) = project
            .video_tracks
            .iter()
            .position(|t| t.id == clip.track_id)
        else {
            continue;
        };
        if project.video_tracks[rank].hidden {
            continue;
        }
        active_layers.push((clip, rank));
    }
    active_layers.sort_by_key(|&(_, rank)| rank);

    let Some(&(primary_clip, _)) = active_layers.last() else {
        return Err(format!(
            "Nothing is on screen at {}s; the cut runs to {}s.",
            round3(time),
            round3(project.duration())
        ));
    };

    let vf_for_clip = |clip: &crate::model::Clip, path: &Path| -> String {
        let mut parts: Vec<String> = Vec::new();
        let src_hdr = crate::engine::probe::is_hdr_cached(path);
        let g = crate::engine::grade::picture_chain(
            clip.grade.as_ref(),
            clip.levels.as_ref(),
            src_hdr,
            false,
        );
        if !g.is_empty() {
            parts.push(g);
        }
        let e = crate::engine::effects::video_chain(clip);
        if !e.is_empty() {
            parts.push(e);
        }
        parts.join(",")
    };

    let mut composite: Option<crate::engine::Rgba> = None;
    let mut primary_asset_name = String::new();
    let mut primary_source = 0.0_f64;

    for (idx, (clip, _)) in active_layers.iter().enumerate() {
        let is_top = idx + 1 == active_layers.len();
        let layer_rgba: crate::engine::Rgba = if clip.kind == ClipKind::Solid {
            let (cw, ch) = composite
                .as_ref()
                .map(|b| (b.width, b.height))
                .unwrap_or_else(|| {
                    crate::engine::fit(
                        project.width.max(1) as u32,
                        project.height.max(1) as u32,
                        1280,
                        1280,
                    )
                });
            let c = clip.color;
            let px = [
                (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
                (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
            ];
            let mut pixels = vec![0u8; (cw * ch * 4) as usize];
            for chunk in pixels.chunks_exact_mut(4) {
                chunk.copy_from_slice(&px);
            }
            if is_top {
                primary_asset_name = "Solid".to_owned();
            }
            crate::engine::Rgba { width: cw, height: ch, pixels }
        } else {
            let asset = clip
                .asset_id
                .and_then(|id| project.asset(id))
                .ok_or_else(|| format!("The clip at {}s has no file behind it.", round3(time)))?;
            let path = PathBuf::from(asset.url());
            if !path.is_file() {
                return Err(format!(
                    "{} isn't where the project says: {}",
                    asset.name,
                    path.display()
                ));
            }
            let source = retime::frame_source_time(project, clip, time);
            if is_top {
                primary_asset_name = asset.name.clone();
                primary_source = source;
            }
            let vf = vf_for_clip(clip, &path);
            let pic = crate::engine::frame::frame_at_filtered(
                &path,
                source,
                1280,
                1280,
                (!vf.is_empty()).then_some(vf.as_str()),
            )
            .map_err(|error| format!("Couldn't render a frame at {}s: {error}", round3(time)))?;
            if pic.is_empty() {
                return Err(format!("The frame at {}s came back empty.", round3(time)));
            }
            pic
        };

        let (scale, off_x, off_y) = clip
            .transform
            .map(|t| t.at((time - clip.start).max(0.0)))
            .unwrap_or((1.0, 0.0, 0.0));

        match composite.as_mut() {
            None => {
                if (scale - 1.0).abs() < 1e-4 && off_x.abs() < 1e-4 && off_y.abs() < 1e-4 {
                    composite = Some(layer_rgba);
                } else {
                    let mut bg = crate::engine::Rgba {
                        width: layer_rgba.width,
                        height: layer_rgba.height,
                        pixels: vec![0u8; (layer_rgba.width * layer_rgba.height * 4) as usize],
                    };
                    for p in bg.pixels.chunks_exact_mut(4) {
                        p[3] = 255;
                    }
                    blend_rgba_layer(&mut bg, &layer_rgba, scale as f32, off_x as f32, off_y as f32);
                    composite = Some(bg);
                }
            }
            Some(bg) => {
                blend_rgba_layer(bg, &layer_rgba, scale as f32, off_x as f32, off_y as f32);
            }
        }
    }

    let picture = composite.ok_or_else(|| format!("The frame at {}s came back empty.", round3(time)))?;
    let png = retime::png_bytes(picture.width, picture.height, &picture.pixels);
    let wanted = text_arg(args, &["path"]).map(PathBuf::from);
    let file = wanted.unwrap_or_else(|| {
        export_folder(project, session.path.as_deref()).join(format!(
            "{}-frame-{:.3}.png",
            sanitize_name(&session.name),
            time
        ))
    });
    if let Some(parent) = file.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&file, &png)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;

    let body = json!({
        "file": file.display().to_string(),
        "time": round3(time),
        "width": picture.width,
        "height": picture.height,
        "bytes": png.len(),
        "clip_id": primary_clip.id.to_string(),
        "asset": primary_asset_name,
        "source_time": round3(primary_source),
        "layers": active_layers.len(),
        "composited": true,
    });
    let mut answer = CallToolResult::json(&body);
    // The picture itself too, so a client that can show an image does not have to open the file.
    if png.len() <= 4 << 20 {
        answer.content.push(Content::Image {
            data: retime::base64(&png),
            mime_type: "image/png".to_owned(),
        });
    }
    Ok(answer)
}

/// Pure-Rust Porter-Duff `source-over` RGBA layer compositor with scale & normalized offset.
fn blend_rgba_layer(
    bg: &mut crate::engine::Rgba,
    fg: &crate::engine::Rgba,
    scale: f32,
    off_x: f32,
    off_y: f32,
) {
    let bw = bg.width as i32;
    let bh = bg.height as i32;
    let fw = fg.width as i32;
    let fh = fg.height as i32;
    if bw <= 0 || bh <= 0 || fw <= 0 || fh <= 0 {
        return;
    }
    let s = scale.clamp(0.05, 10.0);
    let draw_w = (bw as f32) * s;
    let draw_h = (bh as f32) * s;
    let x0 = ((bw as f32 - draw_w) * 0.5 + off_x * bw as f32).round() as i32;
    let y0 = ((bh as f32 - draw_h) * 0.5 + off_y * bh as f32).round() as i32;
    let y_start = y0.max(0);
    let y_end = (y0 + draw_h.round() as i32).min(bh);
    let x_start = x0.max(0);
    let x_end = (x0 + draw_w.round() as i32).min(bw);
    for dy in y_start..y_end {
        let sy = ((((dy - y0) as f32) / draw_h.max(1.0)) * fh as f32)
            .floor()
            .clamp(0.0, (fh - 1) as f32) as usize;
        for dx in x_start..x_end {
            let sx = ((((dx - x0) as f32) / draw_w.max(1.0)) * fw as f32)
                .floor()
                .clamp(0.0, (fw - 1) as f32) as usize;
            let fi = (sy * fg.width as usize + sx) * 4;
            let bi = (dy as usize * bg.width as usize + dx as usize) * 4;
            let fa = fg.pixels[fi + 3] as u32;
            if fa == 0 {
                continue;
            }
            if fa == 255 {
                bg.pixels[bi..bi + 4].copy_from_slice(&fg.pixels[fi..fi + 4]);
            } else {
                let inv = 255 - fa;
                for c in 0..3 {
                    bg.pixels[bi + c] =
                        ((fg.pixels[fi + c] as u32 * fa + bg.pixels[bi + c] as u32 * inv + 127)
                            / 255) as u8;
                }
                bg.pixels[bi + 3] = (fa + (bg.pixels[bi + 3] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Placing the two things that are not files

/// A video track with nothing where `start…start + length` goes, searching from the top down.
fn free_video_track(project: &Project, start: f64, length: f64, skip_bottom: bool) -> Option<Uuid> {
    project
        .video_tracks
        .iter()
        .skip(if skip_bottom { 1 } else { 0 })
        .find(|track| {
            !track.locked
                && !track.hidden
                && !project.clips.iter().any(|clip| {
                    clip.track_id == track.id && clip.start < start + length && clip.end() > start
                })
        })
        .map(|track| track.id)
}

/// `add_title`: words on a track above the picture (`MCPTools.swift:289`). Answers the clip it made.
fn add_title(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let words = needs_text(args, &["text"], "text")?.trim().to_owned();
    if words.is_empty() {
        return Err("The title needs some text.".to_owned());
    }
    let fps = session.project.fps.max(1.0);
    let start = session.project.snap_frame(number(args, &["start"]).unwrap_or(0.0).max(0.0));
    let length = session
        .project
        .snap_frame(number(args, &["duration"]).unwrap_or(3.0).max(0.2))
        .max(1.0 / fps);
    let wanted = match text_arg(args, &["track"]) {
        Some(name) => {
            let track = track_by_name(&session.project, &name)
                .ok_or_else(|| format!("There's no {name} in this project."))?;
            if track_kind_of(&session.project, track) != Some(TrackKind::Video) {
                return Err(format!("{name} is a sound track; a title needs a video one."));
            }
            Some(track)
        }
        None => None,
    };
    let added = change(session, |project| {
        // Above the picture: the first video track after V1 that is free where the title goes, and
        // a new one on top when none is.
        let track = match wanted {
            Some(track) => track,
            None => free_video_track(project, start, length, true).unwrap_or_else(|| {
                let track = Track::new(TrackKind::Video);
                let id = track.id;
                project.video_tracks.push(track);
                id
            }),
        };
        let mut clip = Clip::new(track, ClipKind::Text, start, length);
        clip.text.string = words.clone();
        let id = clip.id;
        project.clips.push(clip);
        edit::resolve_overlaps(project, id);
        project
            .clip(id)
            .map(|kept| {
                json!({
                    "id": kept.id.to_string(),
                    "track": track_name(project, kept.track_id),
                    "start": round3(kept.start),
                    "end": round3(kept.end()),
                })
            })
            .unwrap_or(Value::Null)
    })?;
    Ok(CallToolResult::json(&json!({ "added": added })))
}

/// `add_solid`: a block of colour on the timeline (`MCPTools.swift:1535`).
fn add_solid(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let colour = match text_arg(args, &["color", "colour"]) {
        Some(text) => colour_of(&text)
            .ok_or_else(|| format!("color is a hex colour like #000000, not {text}."))?,
        None => Rgba::BLACK,
    };
    let fps = session.project.fps.max(1.0);
    let start = session.project.snap_frame(number(args, &["start"]).unwrap_or(0.0).max(0.0));
    let length = session
        .project
        .snap_frame(number(args, &["duration"]).unwrap_or(3.0).max(1.0 / fps))
        .max(1.0 / fps);
    let wanted = match text_arg(args, &["track"]) {
        Some(name) => {
            let track = track_by_name(&session.project, &name)
                .ok_or_else(|| format!("There's no {name} in this project."))?;
            if track_kind_of(&session.project, track) != Some(TrackKind::Video) {
                return Err(format!("{name} is a sound track; a solid needs a video one."));
            }
            Some(track)
        }
        None => None,
    };
    let rows = change(session, |project| {
        let track = match wanted {
            Some(track) => track,
            None => free_video_track(project, start, length, false).unwrap_or_else(|| {
                let track = Track::new(TrackKind::Video);
                let id = track.id;
                project.video_tracks.push(track);
                id
            }),
        };
        let mut solid = Clip::new(track, ClipKind::Solid, start, length);
        solid.color = colour;
        let id = solid.id;
        project.clips.push(solid);
        edit::resolve_overlaps(project, id);
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `set_solid_color`: the fill of a solid (`MCPTools.swift:1555`).
fn set_solid_color(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if clip.kind != ClipKind::Solid {
        return Err(format!(
            "{} isn't a solid; its look comes from the grade or its file.",
            clip_name(&session.project, &clip)
        ));
    }
    let colour = needs_text(args, &["color", "colour"], "color")?;
    let colour = colour_of(&colour)
        .ok_or_else(|| format!("color is a hex colour like #000000, not {colour}."))?;
    let rows = change(session, |project| {
        if let Some(editing) = project.clip_mut(id) {
            editing.color = colour;
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

// ---------------------------------------------------------------------------------------------
// More of the cut

/// `duplicate_clip`: a copy of the clip and anything linked to it, laid where asked — or right after
/// the original when no place is given (`MCPTools.swift:1493`).
fn duplicate_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    if session.project.clip(id).is_none() {
        return Err(format!("No clip with id {id}; list_clips lists them."));
    }
    let group = linked_unlocked(&session.project, id);
    if group.is_empty() {
        return Err("That clip is on a locked track.".to_owned());
    }
    let originals: Vec<Clip> = group
        .iter()
        .filter_map(|id| session.project.clip(*id).cloned())
        .collect();
    let first = originals
        .iter()
        .map(|clip| clip.start)
        .fold(f64::INFINITY, f64::min);
    let last = originals
        .iter()
        .map(|clip| clip.end())
        .fold(f64::NEG_INFINITY, f64::max);
    let at = session.project.snap_frame(number(args, &["start"]).unwrap_or(last).max(0.0));
    let rows = change(session, |project| {
        let mut links: Vec<(Uuid, Uuid)> = Vec::new();
        let mut copies: Vec<Uuid> = Vec::new();
        for original in &originals {
            let mut copy = original.clone();
            copy.id = Uuid::new();
            if let Some(link) = copy.link_id {
                // The copy is linked to its own sound, not to the original's.
                let shared = match links.iter().find(|(old, _)| *old == link) {
                    Some((_, new)) => *new,
                    None => {
                        let new = Uuid::new();
                        links.push((link, new));
                        new
                    }
                };
                copy.link_id = Some(shared);
            }
            copy.start = at + (original.start - first);
            copies.push(copy.id);
            project.clips.push(copy);
        }
        for id in &copies {
            edit::resolve_overlaps(project, *id);
        }
        clip_rows(project, copies)
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `freeze_frame`: the frame at `at` held for `seconds`, cut in and the rest of the track moved over
/// to make room (`MCPTools.swift:1441`).
fn freeze_frame(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if clip.kind != ClipKind::Video || clip.is_freeze() {
        return Err("Freeze frames are made from a video clip.".to_owned());
    }
    let fps = session.project.fps.max(1.0);
    let at = session
        .project
        .snap_frame(number(args, &["at"]).unwrap_or(clip.start + clip.duration / 2.0));
    if at <= clip.start || at >= clip.end() {
        return Err(format!(
            "at has to be inside the clip ({}–{}s).",
            round3(clip.start),
            round3(clip.end())
        ));
    }
    let hold = number(args, &["seconds"]).unwrap_or(2.0).max(1.0 / fps);
    let mut source = retime::source_time(&clip, at);
    if clip.plays_backwards() {
        if let Some(length) = clip
            .asset_id
            .and_then(|asset| session.project.asset(asset))
            .map(|asset| asset.duration)
        {
            source = (length - source - 0.001).max(0.0);
        }
    }
    let made = Uuid::new();
    let track = clip.track_id;
    let asset = clip.asset_id;
    let grade = clip.grade.clone();
    let transform = clip.transform;
    let rows = change(session, |project| {
        // Cut the clip where the freeze goes, so the frames after it can slide over.
        let group = linked_unlocked(project, id);
        edit::split(project, &group, at);
        let tracks: Vec<Uuid> = group
            .iter()
            .filter_map(|id| project.clip(*id).map(|clip| clip.track_id))
            .collect();
        // Everything from the cut onwards moves along, and so does anything linked to it — but only
        // what is at or after the cut: the halves on the other side of it stay where they are.
        let mut moving: Vec<Uuid> = project
            .clips
            .iter()
            .filter(|clip| tracks.contains(&clip.track_id) && clip.start >= at - 1e-6)
            .map(|clip| clip.id)
            .collect();
        let links: Vec<Uuid> = moving
            .iter()
            .filter_map(|id| project.clip(*id).and_then(|clip| clip.link_id))
            .collect();
        for clip in &project.clips {
            if clip.start >= at - 1e-6
                && clip.link_id.is_some_and(|link| links.contains(&link))
                && !moving.contains(&clip.id)
            {
                moving.push(clip.id);
            }
        }
        moving.retain(|id| {
            project
                .clip(*id)
                .is_some_and(|clip| !project.is_locked(clip.track_id))
        });
        for id in &moving {
            if let Some(clip) = project.clip_mut(*id) {
                clip.start += hold;
            }
        }
        let mut frozen = Clip::new(track, ClipKind::Video, at, hold);
        frozen.id = made;
        frozen.asset_id = asset;
        frozen.source_start = source;
        frozen.freeze = Some(true);
        frozen.grade = grade.clone();
        frozen.transform = transform;
        project.clips.push(frozen);
        edit::resolve_overlaps(project, made);
        for id in &moving {
            edit::resolve_overlaps(project, *id);
        }
        clip_rows(project, vec![made])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `reverse_clip`: play a clip and its sound backwards, and back the other way when it already is
/// (`MCPTools.swift:1467`).
fn reverse_clip(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if !clip.plays_source() || clip.reversed_from.is_some() {
        return Err("Only video and sound from a file can be reversed.".to_owned());
    }
    let group = linked_unlocked(&session.project, id);
    if group.is_empty() {
        return Err("That clip is on a locked track.".to_owned());
    }
    let backwards = !clip.plays_backwards();
    let rows = change(session, |project| {
        for id in &group {
            let Some(current) = project.clip(*id).cloned() else {
                continue;
            };
            if !current.plays_source() || current.reversed_from.is_some() {
                continue;
            }
            let Some(length) = current
                .asset_id
                .and_then(|asset| project.asset(asset))
                .map(|asset| asset.duration)
            else {
                continue;
            };
            let start = current.source_start;
            let span = retime::source_length(&current);
            if let Some(editing) = project.clip_mut(*id) {
                // The same footage, measured from the other end of the file.
                editing.source_start = (length - (start + span)).max(0.0);
                editing.ramp = current.ramp.map(|ramp| retime::mirrored_ramp(&ramp, length));
                editing.reversed = if backwards { Some(true) } else { None };
            }
        }
        clip_rows(project, group.clone())
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `detach_audio`: a video's sound as a clip of its own.
///
/// A picture and its sound that came in together are already two clips sharing a `linkID`, so
/// "detach" there means what it means in the app: break the link, and each one is free to move
/// (`MCPTools.swift:1486`). When the picture has *no* sound clip beside it — the sound was deleted,
/// or the file was placed picture-only — the sound is made from the file, on a free audio track, and
/// linked to the picture so the two still travel together.
fn detach_audio(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if clip.kind == ClipKind::Audio {
        return Err(format!(
            "{} is sound already; there is nothing to detach.",
            clip_name(&session.project, &clip)
        ));
    }
    if clip.kind != ClipKind::Video {
        return Err(format!(
            "{} has no sound to detach.",
            clip_name(&session.project, &clip)
        ));
    }
    // A partner already exists: this is a link to break.
    let partners: Vec<Uuid> = match clip.link_id {
        Some(link) => session
            .project
            .clips
            .iter()
            .filter(|other| other.id != id && other.link_id == Some(link))
            .map(|other| other.id)
            .collect(),
        None => Vec::new(),
    };
    if !partners.is_empty() {
        let group = linked_unlocked(&session.project, id);
        let rows = change(session, |project| {
            for id in &group {
                if let Some(editing) = project.clip_mut(*id) {
                    editing.link_id = None;
                }
            }
            clip_rows(project, group.clone())
        })?;
        return Ok(CallToolResult::json(
            &json!({ "clips": rows, "note": "The sound is a clip of its own now: the link is broken." }),
        ));
    }

    // No partner: make the sound from the file the picture plays.
    let asset = clip
        .asset_id
        .and_then(|asset| session.project.asset(asset))
        .cloned()
        .ok_or_else(|| format!("{} has no file to take sound from.", clip_name(&session.project, &clip)))?;
    if !asset.has_audio {
        return Err(format!("{} has no sound to detach.", asset.name));
    }
    let start = clip.start;
    let length = clip.duration;
    let link = clip.link_id.unwrap_or_else(Uuid::new);
    let made = Uuid::new();
    let source_start = clip.source_start;
    let speed = clip.speed;
    let rows = change(session, |project| {
        let track = free_audio_track(project, start, length)
            .or_else(|| project.audio_tracks.iter().find(|track| !track.locked).map(|track| track.id))
            .unwrap_or_else(|| {
                let track = Track::new(TrackKind::Audio);
                let id = track.id;
                project.audio_tracks.push(track);
                id
            });
        let mut sound = Clip::new(track, ClipKind::Audio, start, length);
        sound.id = made;
        sound.asset_id = Some(asset.id);
        sound.source_start = source_start;
        sound.speed = speed;
        sound.link_id = Some(link);
        if let Some(picture) = project.clip_mut(id) {
            picture.link_id = Some(link);
        }
        project.clips.push(sound);
        edit::resolve_overlaps(project, made);
        clip_rows(project, vec![id, made])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

// ---------------------------------------------------------------------------------------------
// Speed

/// `set_speed`: how fast a clip plays, keeping the same part of the file, so its length follows
/// (`MCPTools.swift:351`, `Project.swift:850`).
fn set_speed(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if !clip.plays_source() {
        return Err(format!(
            "{} is a {} clip: only video and sound from a file have a speed.",
            clip_name(&session.project, &clip),
            clip_kind_name(clip.kind)
        ));
    }
    let speed = number(args, &["speed"])
        .ok_or_else(|| "speed is needed (1 is normal).".to_owned())?
        .clamp(0.05, 100.0);
    let ids = linked_unlocked(&session.project, id);
    if ids.is_empty() {
        return Err("That clip is on a locked track.".to_owned());
    }
    let rows = change(session, |project| {
        retime::retime(project, &ids, |edited| edited.speed = speed);
        clip_rows(project, ids.clone())
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `set_speed_ramp`: a speed that changes across a clip — `from`/`to` are where in the file the
/// ramps sit, `around` the speed outside them — or `points`, four fractions across the clip, for the
/// ramp drawn in the inspector (`MCPTools.swift:409`, `SpeedRamp.drawn`).
fn set_speed_ramp(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if !clip.plays_source() {
        return Err(format!(
            "{} is a {} clip: only video and sound from a file have a speed.",
            clip_name(&session.project, &clip),
            clip_kind_name(clip.kind)
        ));
    }
    let ids = linked_unlocked(&session.project, id);
    if ids.is_empty() {
        return Err("That clip is on a locked track.".to_owned());
    }
    if flag(args, &["remove"]).unwrap_or(false) {
        let rows = change(session, |project| {
            retime::retime(project, &ids, |edited| edited.ramp = None);
            clip_rows(project, ids.clone())
        })?;
        return Ok(CallToolResult::json(&json!({ "clips": rows })));
    }
    let speed = number(args, &["speed"])
        .ok_or_else(|| "speed is needed (or remove: true).".to_owned())?
        .clamp(0.05, 100.0);
    let s0 = clip.source_start;
    let footage = retime::source_length(&clip).max(1e-6);
    let s1 = s0 + footage;
    let ease = number(args, &["ease"]).map(|value| value.max(0.04)).unwrap_or(0.4);
    let around = number(args, &["around"]).unwrap_or(1.0).clamp(0.05, 100.0);
    let from = number(args, &["from"]).map(|value| value.clamp(s0, s1));
    let to = number(args, &["to"]).map(|value| value.clamp(from.unwrap_or(s0), s1));
    if from.is_none() && to.is_none() && get(args, &["points"]).is_none() {
        return Err(
            "Give from and/or to (seconds in the file), points, or remove: true. For one speed throughout, use set_speed."
                .to_owned(),
        );
    }
    let fraction = |seconds: f64| ((seconds - s0) / footage).clamp(0.0, 1.0);
    let mut points = (0.0_f64, 0.0_f64, 1.0_f64, 1.0_f64);
    if let Some(from) = from {
        if from > s0 + 1e-3 {
            points.0 = fraction(from - ease);
            points.1 = fraction(from);
        }
    }
    if let Some(to) = to {
        if to < s1 - 1e-3 {
            points.2 = fraction(to);
            points.3 = fraction(to + ease);
        }
    }
    if let Some(four) = get(args, &["points"]).and_then(Value::as_array) {
        if four.len() != 4 {
            return Err("points is four fractions across the clip, like [0, 0.25, 0.75, 1].".to_owned());
        }
        let at = |index: usize| four[index].as_f64().map(|value| value.clamp(0.0, 1.0));
        if let (Some(p1), Some(p2), Some(p3), Some(p4)) = (at(0), at(1), at(2), at(3)) {
            points = (p1, p2, p3, p4);
        }
    }
    if points.1 - points.0 < 0.001 && points.3 - points.2 < 0.001 {
        return Err(format!(
            "That ramp would sit outside the clip: from and to should be inside its part of the file ({:.2}–{:.2}s).",
            s0, s1
        ));
    }
    let start_speed = number(args, &["start_speed", "startSpeed"])
        .unwrap_or(around)
        .clamp(0.05, 100.0);
    let end_speed = number(args, &["end_speed", "endSpeed"])
        .unwrap_or(around)
        .clamp(0.05, 100.0);
    let rows = change(session, |project| {
        retime::retime(project, &ids, |edited| {
            // Each clip ramps over its own footage, so the points are measured per clip.
            let begin = edited.source_start;
            let end = begin + retime::source_length(edited).max(1e-6);
            edited.speed = speed;
            edited.ramp = retime::drawn_ramp(begin, end, points, start_speed, end_speed, edited.speed);
        });
        clip_rows(project, ids.clone())
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

// ---------------------------------------------------------------------------------------------
// Look

/// A transform that changes nothing: the whole frame, centred (Swift's `ClipTransform()`).
///
/// Written out here because the model's `Default` is the decode-time fallback (scale 0) rather than
/// the app's own starting point (`ZoomMove.swift:159`).
fn whole_frame() -> ClipTransform {
    ClipTransform {
        scale: 1.0,
        x: 0.0,
        y: 0.0,
        zoom: None,
        x_move: None,
        y_move: None,
    }
}

fn is_whole_frame(transform: &ClipTransform) -> bool {
    transform.scale == 1.0
        && transform.x == 0.0
        && transform.y == 0.0
        && transform.zoom.is_none()
        && transform.x_move.is_none()
        && transform.y_move.is_none()
}

/// A colour grade that changes nothing, with its look at full strength (Swift's `ColorGrade()`).
fn no_grade() -> ColorGrade {
    let mut grade = ColorGrade::default();
    grade.look_intensity = 1.0;
    grade
}

fn zoom_mode_of(text: &str) -> Option<ZoomMode> {
    match text.trim() {
        "in" => Some(ZoomMode::ZoomIn),
        "in_out" | "inOut" | "inout" => Some(ZoomMode::InOut),
        "out" => Some(ZoomMode::ZoomOut),
        _ => None,
    }
}

/// A zoom of `mode` over a clip `length` seconds long: each move a quarter of the clip, between half
/// a second and two (`ZoomMove.swift:34`).
fn zoom_starter(mode: ZoomMode, length: f64) -> ZoomMove {
    let span = (length * 0.25).max(0.5).min(2.0).min(length / 2.0);
    let (p1, p2, p3, p4) = match mode {
        ZoomMode::ZoomIn => (0.0, span, length, length),
        ZoomMode::ZoomOut => (0.0, 0.0, length - span, length),
        ZoomMode::InOut => (0.0, span, length - span, length),
    };
    ZoomMove {
        mode,
        from: None,
        p1,
        p2,
        p3,
        p4,
        smooth: true,
    }
}

/// Keeps a zoom inside its clip and in order (`ZoomMove.swift:69`).
fn fit_zoom(zoom: &mut ZoomMove, length: f64) {
    let keep = |value: f64| value.clamp(0.0, length);
    zoom.p1 = keep(zoom.p1);
    zoom.p2 = keep(zoom.p2).max(zoom.p1);
    zoom.p3 = keep(zoom.p3).max(zoom.p2);
    zoom.p4 = keep(zoom.p4).max(zoom.p3);
}

fn fit_axis(axis: &mut AxisMove, length: f64) {
    let keep = |value: f64| value.clamp(0.0, length);
    axis.p1 = keep(axis.p1);
    axis.p2 = keep(axis.p2).max(axis.p1);
    axis.p3 = keep(axis.p3).max(axis.p2);
    axis.p4 = keep(axis.p4).max(axis.p3);
}

/// Keeps a picture bigger than the frame inside it (`ZoomMove.swift:216`).
fn clamp_offsets(transform: &mut ClipTransform) {
    if transform.scale <= 1.001 {
        return;
    }
    let reach = (transform.scale - 1.0) / 2.0;
    transform.x = transform.x.clamp(-reach, reach);
    transform.y = transform.y.clamp(-reach, reach);
    if let Some(mut axis) = transform.x_move {
        axis.from = axis.from.clamp(-reach, reach);
        transform.x_move = Some(axis);
    }
    if let Some(mut axis) = transform.y_move {
        axis.from = axis.from.clamp(-reach, reach);
        transform.y_move = Some(axis);
    }
}

/// One axis move, from the `x_…` / `y_…` arguments (`MCPTools.swift:1319`).
fn parse_axis_move(
    args: &Value,
    prefix: &str,
    focus_key: &str,
    existing: Option<AxisMove>,
    scale: f64,
    length: f64,
) -> Result<Option<AxisMove>, String> {
    let key = |suffix: &str| format!("{prefix}_{suffix}");
    let explicit_mode = text_arg(args, &[key("move").as_str()]);
    let from_start = number(args, &[key("from").as_str()]);
    let from_focus = number(args, &[focus_key])
        .map(|value| (-(value.clamp(0.0, 1.0) - 0.5) * scale).clamp(-5.0, 5.0));
    let from = from_focus.or(from_start).map(|value| value.clamp(-5.0, 5.0));
    let smooth = flag(args, &[key("smooth").as_str()]);
    let seconds = number(args, &[key("seconds").as_str()]);
    let start = number(args, &[key("start").as_str()]);
    let mode_text = explicit_mode.clone().or_else(|| {
        (from.is_some() && existing.is_none()).then(|| "in".to_owned())
    });
    let span_of = |mode: ZoomMode, wanted: Option<f64>, fallback: f64| match wanted {
        Some(value) => value.clamp(
            0.05,
            if mode == ZoomMode::InOut {
                length / 2.0
            } else {
                length
            },
        ),
        None => fallback,
    };
    if let Some(mode_text) = mode_text {
        if mode_text.trim() == "off" {
            return Ok(None);
        }
        let Some(mode) = zoom_mode_of(&mode_text) else {
            return Err(format!(
                "{prefix}_move is in, in_out, out or off, not {mode_text}."
            ));
        };
        let start_offset = from.or(existing.map(|move_| move_.from)).unwrap_or(0.0);
        let template = zoom_starter(mode, length);
        let mut move_ = AxisMove {
            mode,
            from: start_offset,
            p1: template.p1,
            p2: template.p2,
            p3: template.p3,
            p4: template.p4,
            smooth: template.smooth,
        };
        // A move begun from an explicit `from` in `in` mode runs the whole clip by default.
        let fallback = if explicit_mode.is_none() && mode == ZoomMode::ZoomIn {
            length
        } else if move_.p2 - move_.p1 > 0.0 {
            move_.p2 - move_.p1
        } else {
            move_.p4 - move_.p3
        };
        let span = span_of(mode, seconds, fallback);
        match mode {
            ZoomMode::ZoomIn => {
                move_.p1 = start.unwrap_or(0.0);
                move_.p2 = move_.p1 + span;
                move_.p3 = length;
                move_.p4 = length;
            }
            ZoomMode::ZoomOut => {
                move_.p1 = 0.0;
                move_.p2 = 0.0;
                move_.p3 = start.unwrap_or(length - span);
                move_.p4 = move_.p3 + span;
            }
            ZoomMode::InOut => {
                move_.p1 = start.unwrap_or(0.0);
                move_.p2 = move_.p1 + span;
                move_.p3 = move_.p2.max(length - span);
                move_.p4 = length;
            }
        }
        move_.smooth = smooth.or(existing.map(|move_| move_.smooth)).unwrap_or(true);
        fit_axis(&mut move_, length);
        return Ok(Some(move_));
    }
    let Some(mut current) = existing else {
        return Ok(None);
    };
    if let Some(from) = from {
        current.from = from;
    }
    if let Some(smooth) = smooth {
        current.smooth = smooth;
    }
    if seconds.is_some() || start.is_some() {
        let fallback = if current.mode == ZoomMode::ZoomOut {
            current.p4 - current.p3
        } else {
            current.p2 - current.p1
        };
        let span = span_of(current.mode, seconds, fallback);
        match current.mode {
            ZoomMode::ZoomIn => {
                current.p1 = start.unwrap_or(current.p1);
                current.p2 = current.p1 + span;
                current.p3 = length;
                current.p4 = length;
            }
            ZoomMode::ZoomOut => {
                current.p1 = 0.0;
                current.p2 = 0.0;
                current.p3 = start.unwrap_or(length - span);
                current.p4 = current.p3 + span;
            }
            ZoomMode::InOut => {
                current.p1 = start.unwrap_or(current.p1);
                current.p2 = current.p1 + span;
                current.p3 = current.p2.max(length - span);
                current.p4 = length;
            }
        }
        fit_axis(&mut current, length);
    }
    Ok(Some(current))
}

/// `set_transform`: scale, position, a push-in, and X/Y moves (`MCPTools.swift:1269`).
fn set_transform(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if !clip.is_transformable() {
        return Err(match clip.kind {
            ClipKind::Text => "Titles are placed with set_title_style.".to_owned(),
            ClipKind::Audio => "Sound has no picture to move.".to_owned(),
            _ => format!("{} has no picture to move.", clip_name(&session.project, &clip)),
        });
    }
    let length = clip.duration;
    let mut transform = if flag(args, &["reset"]).unwrap_or(false) {
        whole_frame()
    } else {
        clip.transform.unwrap_or_else(whole_frame)
    };
    if let Some(scale) = number(args, &["scale"]) {
        transform.scale = scale.clamp(0.05, 10.0);
    }
    if let Some(x) = number(args, &["x"]) {
        transform.x = x.clamp(-5.0, 5.0);
    }
    if let Some(y) = number(args, &["y"]) {
        transform.y = y.clamp(-5.0, 5.0);
    }
    match text_arg(args, &["zoom"]).as_deref().map(str::trim) {
        Some("off") => transform.zoom = None,
        Some(text) => {
            let mode = zoom_mode_of(text)
                .ok_or_else(|| format!("zoom is in, in_out, out or off, not {text}."))?;
            if number(args, &["scale"]).is_none() && transform.scale <= 1.01 {
                // A push-in with nowhere to push from: two-to-one is the inspector's own guess.
                transform.scale = 2.0;
            }
            let mut move_ = zoom_starter(mode, length);
            let default_span = if move_.p2 - move_.p1 > 0.0 {
                move_.p2 - move_.p1
            } else {
                move_.p4 - move_.p3
            };
            let span = match number(args, &["zoom_seconds"]) {
                Some(value) => value.clamp(
                    0.05,
                    if mode == ZoomMode::InOut {
                        length / 2.0
                    } else {
                        length
                    },
                ),
                None => default_span,
            };
            let start = number(args, &["zoom_start"]);
            match mode {
                ZoomMode::ZoomIn => {
                    move_.p1 = start.unwrap_or(0.0);
                    move_.p2 = move_.p1 + span;
                    move_.p3 = length;
                    move_.p4 = length;
                }
                ZoomMode::ZoomOut => {
                    move_.p1 = 0.0;
                    move_.p2 = 0.0;
                    move_.p3 = start.unwrap_or(length - span);
                    move_.p4 = move_.p3 + span;
                }
                ZoomMode::InOut => {
                    move_.p1 = start.unwrap_or(0.0);
                    move_.p2 = move_.p1 + span;
                    move_.p3 = move_.p2.max(length - span);
                    move_.p4 = length;
                }
            }
            if let Some(smooth) = flag(args, &["zoom_smooth"]) {
                move_.smooth = smooth;
            }
            if let Some(from) = number(args, &["zoom_from"]) {
                let from = from.clamp(0.05, 10.0);
                move_.from = if (from - 1.0).abs() < 1e-4 { None } else { Some(from) };
            }
            fit_zoom(&mut move_, length);
            transform.zoom = Some(move_);
        }
        None => {
            if let (Some(smooth), Some(mut zoom)) = (flag(args, &["zoom_smooth"]), transform.zoom) {
                zoom.smooth = smooth;
                transform.zoom = Some(zoom);
            }
            if let (Some(from), Some(mut zoom)) = (number(args, &["zoom_from"]), transform.zoom) {
                let from = from.clamp(0.05, 10.0);
                zoom.from = if (from - 1.0).abs() < 1e-4 { None } else { Some(from) };
                transform.zoom = Some(zoom);
            }
        }
    }
    // A point to frame: the picture moves so that point is centred.
    if let Some(focus) = number(args, &["focus_x"]) {
        transform.x = (-(focus.clamp(0.0, 1.0) - 0.5) * transform.scale).clamp(-5.0, 5.0);
    }
    if let Some(focus) = number(args, &["focus_y"]) {
        transform.y = (-(focus.clamp(0.0, 1.0) - 0.5) * transform.scale).clamp(-5.0, 5.0);
    }
    transform.x_move = parse_axis_move(args, "x", "from_focus_x", transform.x_move, transform.scale, length)?;
    transform.y_move = parse_axis_move(args, "y", "from_focus_y", transform.y_move, transform.scale, length)?;
    clamp_offsets(&mut transform);
    let stored = if is_whole_frame(&transform) { None } else { Some(transform) };
    let rows = change(session, |project| {
        if let Some(editing) = project.clip_mut(id) {
            editing.transform = stored;
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `set_grade`: a look, five basic adjustments and the three levels, on one or more picture clips
/// (`MCPTools.swift:457`).
///
/// This build records the grade; the export does not bake it into the file yet, which is why the
/// answer says `"baked": false` rather than pretending the pictures changed.
fn set_grade(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let ids = listed_ids(args, &["clip_ids", "clipIds", "clip_id", "clipId"])?;
    let look = match text_arg(args, &["look"]) {
        Some(text) => Some(retime::look_name(&text).ok_or_else(|| {
            format!("No look called {text}. list_looks has the built-in ones, and a .cube file's path works too.")
        })?),
        None => None,
    };
    let intensity = number(args, &["look_intensity", "lookIntensity"]).map(|v| v.clamp(0.0, 1.0));
    let exposure = number(args, &["exposure"]).map(|v| v.clamp(-2.0, 2.0));
    let contrast = number(args, &["contrast"]).map(|v| v.clamp(-50.0, 50.0));
    let saturation = number(args, &["saturation"]).map(|v| v.clamp(-100.0, 100.0));
    let temperature = number(args, &["temperature"]).map(|v| v.clamp(-50.0, 50.0));
    let tint = number(args, &["tint"]).map(|v| v.clamp(-50.0, 50.0));
    let shadows_level = number(args, &["shadows_level"]).map(|v| v.clamp(-100.0, 100.0));
    let midtones_level = number(args, &["midtones_level"]).map(|v| v.clamp(-100.0, 100.0));
    let highlights_level = number(args, &["highlights_level"]).map(|v| v.clamp(-100.0, 100.0));
    let enabled = flag(args, &["enabled"]);
    if look.is_none()
        && intensity.is_none()
        && exposure.is_none()
        && contrast.is_none()
        && saturation.is_none()
        && temperature.is_none()
        && tint.is_none()
        && shadows_level.is_none()
        && midtones_level.is_none()
        && highlights_level.is_none()
        && enabled.is_none()
    {
        return Err(
            "Nothing to change: give clip_ids and at least one of look, look_intensity, exposure, contrast, saturation, temperature, tint or a level."
                .to_owned(),
        );
    }
    for id in &ids {
        let clip = session
            .project
            .clip(*id)
            .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
        let name = clip_name(&session.project, clip);
        match clip.kind {
            ClipKind::Audio => return Err(format!("{name} is sound; it has no color.")),
            ClipKind::Text => {
                return Err(format!(
                    "{name} is a title: its color, outline and shadow are set with set_title_style."
                ));
            }
            ClipKind::Solid => {
                return Err(format!(
                    "{name} is a solid: its color is set with set_solid_color."
                ));
            }
            ClipKind::Video | ClipKind::Image => {}
        }
    }
    let rows = change(session, |project| {
        for id in &ids {
            let Some(clip) = project.clip_mut(*id) else {
                continue;
            };
            let mut grade = clip.grade.clone().unwrap_or_else(no_grade);
            if let Some(look) = &look {
                grade.look = if look.is_empty() { None } else { Some(look.clone()) };
            }
            if let Some(value) = intensity {
                grade.look_intensity = value;
            }
            if let Some(value) = exposure {
                grade.exposure = value;
            }
            if let Some(value) = contrast {
                grade.contrast = value;
            }
            if let Some(value) = saturation {
                grade.saturation = value;
            }
            if let Some(value) = temperature {
                grade.temperature = value;
            }
            if let Some(value) = tint {
                grade.tint = value;
            }
            if let Some(value) = shadows_level {
                grade.shadows_level = value;
            }
            if let Some(value) = midtones_level {
                grade.midtones_level = value;
            }
            if let Some(value) = highlights_level {
                grade.highlights_level = value;
            }
            if let Some(enabled) = enabled {
                grade.off = !enabled;
            }
            // A look's strength means nothing without a look.
            if grade.look.is_none() {
                grade.look_intensity = 1.0;
            }
            clip.grade = if grade.is_neutral() { None } else { Some(grade) };
        }
        clip_rows(project, ids.clone())
    })?;
    Ok(CallToolResult::json(&json!({
        "clips": rows,
        "baked": false,
        "note": "The grade is stored on the clip; this build's exporter does not bake it into the file yet.",
    })))
}

/// `set_title_style`: a title's words, font, size, colour, position, outline and shadow
/// (`MCPTools.swift:1381`).
fn set_title_style(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    if clip.kind != ClipKind::Text {
        return Err(format!(
            "{} isn't a title; add one with add_title.",
            clip_name(&session.project, &clip)
        ));
    }
    let font = text_arg(args, &["font"]).map(|font| {
        let font = font.trim().to_owned();
        if font.eq_ignore_ascii_case("system") || font.eq_ignore_ascii_case("default") {
            String::new()
        } else {
            font
        }
    });
    let colour = match text_arg(args, &["color", "colour"]) {
        Some(text) => Some(
            colour_of(&text).ok_or_else(|| format!("color is a hex colour like #FFFFFF, not {text}."))?,
        ),
        None => None,
    };
    let words = text_arg(args, &["text"]);
    let size = number(args, &["size"]).map(|value| value.clamp(12.0, 600.0));
    let bold = flag(args, &["bold"]);
    let x = number(args, &["x"]).map(|value| value.clamp(0.0, 1.0));
    let y = number(args, &["y"]).map(|value| value.clamp(0.0, 1.0));
    let outline_on = flag(args, &["outline"]);
    let outline_colour = match text_arg(args, &["outline_color", "outlineColour"]) {
        Some(text) => Some(colour_of(&text).ok_or_else(|| {
            format!("outline_color is a hex colour like #000000, not {text}.")
        })?),
        None => None,
    };
    let outline_width = number(args, &["outline_width"]).map(|value| value.clamp(1.0, 40.0));
    let shadow_on = flag(args, &["shadow"]);
    let shadow_colour = match text_arg(args, &["shadow_color", "shadowColour"]) {
        Some(text) => Some(colour_of(&text).ok_or_else(|| {
            format!("shadow_color is a hex colour like #000000, not {text}.")
        })?),
        None => None,
    };
    let shadow_opacity = number(args, &["shadow_opacity"]).map(|value| value.clamp(0.0, 1.0));
    let shadow_blur = number(args, &["shadow_blur"]).map(|value| value.clamp(0.0, 60.0));
    let shadow_distance = number(args, &["shadow_distance"]).map(|value| value.clamp(0.0, 60.0));
    let outline_set = outline_on.is_some() || outline_colour.is_some() || outline_width.is_some();
    let shadow_set = shadow_on.is_some()
        || shadow_colour.is_some()
        || shadow_opacity.is_some()
        || shadow_blur.is_some()
        || shadow_distance.is_some();
    if font.is_none()
        && colour.is_none()
        && words.is_none()
        && size.is_none()
        && bold.is_none()
        && x.is_none()
        && y.is_none()
        && !outline_set
        && !shadow_set
    {
        return Err("Give at least one of text, font, size, bold, color, x, y, outline…, shadow….".to_owned());
    }
    let rows = change(session, |project| {
        if let Some(editing) = project.clip_mut(id) {
            if let Some(words) = &words {
                editing.text.string = words.clone();
            }
            if let Some(font) = &font {
                editing.text.font_name = font.clone();
            }
            if let Some(colour) = colour {
                editing.text.color = colour;
            }
            if let Some(size) = size {
                editing.text.size = size;
            }
            if let Some(bold) = bold {
                editing.text.bold = bold;
            }
            if let Some(x) = x {
                editing.text.x = x;
            }
            if let Some(y) = y {
                editing.text.y = y;
            }
            if outline_set {
                let mut outline = editing.text.outline.unwrap_or(TextOutline {
                    on: true,
                    color: Rgba::BLACK,
                    width: 6.0,
                });
                outline.on = outline_on.unwrap_or(true);
                if let Some(colour) = outline_colour {
                    outline.color = colour;
                }
                if let Some(width) = outline_width {
                    outline.width = width;
                }
                editing.text.outline = Some(outline);
            }
            if shadow_set {
                let mut shadow = editing.text.shadow.unwrap_or(TextShadow {
                    on: true,
                    color: Rgba::BLACK,
                    opacity: 0.6,
                    blur: 14.0,
                    distance: 5.0,
                });
                shadow.on = shadow_on.unwrap_or(true);
                if let Some(colour) = shadow_colour {
                    shadow.color = colour;
                }
                if let Some(opacity) = shadow_opacity {
                    shadow.opacity = opacity;
                }
                if let Some(blur) = shadow_blur {
                    shadow.blur = blur;
                }
                if let Some(distance) = shadow_distance {
                    shadow.distance = distance;
                }
                editing.text.shadow = Some(shadow);
            }
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

// ---------------------------------------------------------------------------------------------
// Sound

/// `set_audio`: a clip's level and fades (`MCPTools.swift:511`), and — because the model keeps
/// ducking on the track (`Project.swift:29`) — which track this one ducks under and by how much.
fn set_audio(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let gain = number(args, &["gain_db", "gainDB", "gain"]);
    let fade_in = number(args, &["fade_in", "fadeIn"]);
    let fade_out = number(args, &["fade_out", "fadeOut"]);
    let duck_under = text_arg(args, &["duck_under", "duckUnder"]);
    let duck_db = number(args, &["duck_db", "duckDB"]);
    if gain.is_none() && fade_in.is_none() && fade_out.is_none() && duck_under.is_none() && duck_db.is_none() {
        return Err("Give gain_db, fade_in, fade_out, duck_under or duck_db.".to_owned());
    }
    if let Some(gain) = gain {
        if !(-60.0..=12.0).contains(&gain) {
            return Err("gain_db is −60…12.".to_owned());
        }
    }
    if let Some(duck_db) = duck_db {
        if !(-60.0..=0.0).contains(&duck_db) {
            return Err("duck_db is −60…0 (how far the track drops under the other).".to_owned());
        }
    }
    // `duck_under` is a track: "A1"… or "none" to stop ducking.
    let duck_track: Option<Option<Uuid>> = match &duck_under {
        Some(text) if text.trim().is_empty() || text.trim().eq_ignore_ascii_case("none") => Some(None),
        Some(text) => {
            let track = track_by_name(&session.project, text)
                .ok_or_else(|| format!("There's no {text}."))?;
            if track == clip.track_id {
                return Err("A track cannot duck under itself.".to_owned());
            }
            Some(Some(track))
        }
        None => None,
    };
    let rows = change(session, |project| {
        if let Some(editing) = project.clip_mut(id) {
            if let Some(gain) = gain {
                editing.gain_db = gain;
            }
            if let Some(fade) = fade_in {
                editing.fade_in = fade.max(0.0);
            }
            if let Some(fade) = fade_out {
                editing.fade_out = fade.max(0.0);
            }
            editing.clamp_fades();
        }
        if duck_track.is_some() || duck_db.is_some() {
            let track_id = project.clip(id).map(|clip| clip.track_id);
            if let Some(track_id) = track_id {
                let track = project
                    .video_tracks
                    .iter_mut()
                    .chain(project.audio_tracks.iter_mut())
                    .find(|track| track.id == track_id);
                if let Some(track) = track {
                    if let Some(duck) = duck_track {
                        track.duck_under = duck;
                    }
                    if let Some(duck_db) = duck_db {
                        track.duck_db = duck_db;
                    }
                }
            }
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

/// `set_transition`: a dissolve, dip or wipe into a clip (`MCPTools.swift:521`). Something has to end
/// where the clip starts for there to be anything to transition from, and that is what it says when
/// there is not.
fn set_transition(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let kind_text = text_arg(args, &["kind"]).unwrap_or_else(|| "dissolve".to_owned());
    let kind_text = kind_text.trim().to_owned();
    if kind_text.eq_ignore_ascii_case("none") {
        let rows = change(session, |project| {
            if let Some(editing) = project.clip_mut(id) {
                editing.transition_in = None;
            }
            clip_rows(project, vec![id])
        })?;
        return Ok(CallToolResult::json(&json!({ "clips": rows })));
    }
    let kind = match kind_text.to_lowercase().as_str() {
        "dissolve" => TransitionKind::Dissolve,
        "diptoblack" | "dip_to_black" => TransitionKind::DipToBlack,
        "wipe" => TransitionKind::Wipe,
        other => {
            return Err(format!(
                "kind is dissolve, dipToBlack, wipe or none, not {other}."
            ));
        }
    };
    let abuts = session.project.clips.iter().any(|other| {
        other.track_id == clip.track_id && other.id != id && (other.end() - clip.start).abs() < 1e-3
    });
    if !abuts {
        return Err(
            "Nothing ends where this clip starts on its track, so there's nothing to transition from."
                .to_owned(),
        );
    }
    let duration = number(args, &["duration"]).unwrap_or(0.5).max(0.04);
    let rows = change(session, |project| {
        if let Some(editing) = project.clip_mut(id) {
            editing.transition_in = Some(Transition { kind, duration });
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({ "clips": rows })))
}

// ---------------------------------------------------------------------------------------------
// Markers and the in/out range

/// `set_marker`: a marker made, or one that is already there changed (`MCPTools.swift:1135`).
fn set_marker(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let tint = match text_arg(args, &["color", "colour"]) {
        Some(text) => Some(tint_of(&text).ok_or_else(|| {
            format!("color is white, yellow, green, blue, purple or red, not {text}.")
        })?),
        None => None,
    };
    let time = number(args, &["time"]).map(|time| session.project.snap_frame(time.max(0.0)));
    let name = text_arg(args, &["name"]);
    match text_arg(args, &["marker_id", "markerId"]) {
        Some(text) => {
            let id = Uuid::parse(text.trim())
                .ok_or_else(|| format!("{text} isn't a marker id; list_markers lists them."))?;
            if !session.project.marker_list().iter().any(|marker| marker.id == id) {
                return Err(format!("No marker {text}; list_markers lists them."));
            }
            let row = change(session, |project| {
                if let Some(markers) = project.markers.as_mut() {
                    if let Some(marker) = markers.iter_mut().find(|marker| marker.id == id) {
                        if let Some(time) = time {
                            marker.time = time;
                        }
                        if let Some(name) = &name {
                            marker.name = name.clone();
                        }
                        if let Some(tint) = tint {
                            marker.tint = tint;
                        }
                    }
                }
                project
                    .marker_list()
                    .iter()
                    .find(|marker| marker.id == id)
                    .map(|marker| marker_json(marker))
                    .unwrap_or(Value::Null)
            })?;
            Ok(CallToolResult::json(&row))
        }
        None => {
            let Some(time) = time else {
                return Err("time is needed for a new marker.".to_owned());
            };
            let existing = session.project.markers.as_ref().map(Vec::len).unwrap_or(0);
            let name = name.unwrap_or_else(|| format!("Marker {}", existing + 1));
            let tint = tint.unwrap_or(MarkerTint::Yellow);
            let row = change(session, |project| {
                let marker = Marker {
                    id: Uuid::new(),
                    time,
                    name: name.clone(),
                    tint,
                };
                project
                    .markers
                    .get_or_insert_with(Vec::new)
                    .push(marker.clone());
                marker_json(&marker)
            })?;
            Ok(CallToolResult::json(&row))
        }
    }
}

/// `delete_markers`: markers off the ruler, by id or all of them (`MCPTools.swift:1160`).
fn delete_markers(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let all = flag(args, &["all"]).unwrap_or(false);
    let mut ids = Vec::new();
    for text in list_arg(args, &["marker_ids", "markerIds", "marker_id", "markerId"]) {
        ids.push(
            Uuid::parse(text.trim())
                .ok_or_else(|| format!("{text} isn't a marker id; list_markers lists them."))?,
        );
    }
    if all {
        ids = session
            .project
            .marker_list()
            .iter()
            .map(|marker| marker.id)
            .collect();
    } else if ids.is_empty() {
        return Err("Give marker_ids, or all: true.".to_owned());
    }
    let left = change(session, |project| {
        if let Some(markers) = project.markers.as_mut() {
            markers.retain(|marker| !ids.contains(&marker.id));
        }
        if project
            .markers
            .as_ref()
            .is_some_and(|markers| markers.is_empty())
        {
            project.markers = None;
        }
        project.marker_list().len()
    })?;
    Ok(CallToolResult::text(format!(
        "{left} marker{} left.",
        if left == 1 { "" } else { "s" }
    )))
}

/// `set_in_out`: the range an export writes (`MCPTools.swift:1170`).
fn set_in_out(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    if flag(args, &["clear"]).unwrap_or(false) {
        change(session, |project| {
            project.in_point = None;
            project.out_point = None;
        })?;
        return Ok(CallToolResult::json(&json!({ "in": null, "out": null })));
    }
    let start = number(args, &["in", "start"]).map(|time| session.project.snap_frame(time.max(0.0)));
    let end = number(args, &["out", "end"]).map(|time| session.project.snap_frame(time.max(0.0)));
    if start.is_none() && end.is_none() {
        return Err("Give in and/or out, or clear: true.".to_owned());
    }
    if let (Some(start), Some(end)) = (start, end) {
        if end <= start {
            return Err("out has to be after in.".to_owned());
        }
    }
    let points = change(session, |project| {
        if let Some(start) = start {
            project.in_point = Some(start);
            if project.out_point.is_some_and(|out| out <= start) {
                project.out_point = None;
            }
        }
        if let Some(end) = end {
            project.out_point = Some(end);
            if project.in_point.is_some_and(|inside| inside >= end) {
                project.in_point = None;
            }
        }
        (project.in_point, project.out_point)
    })?;
    Ok(CallToolResult::json(&json!({
        "in": points.0.map(round3),
        "out": points.1.map(round3),
    })))
}

// ---------------------------------------------------------------------------------------------
// The file, the history, and the playhead

/// `save_project`: the project written to its file now (`MCPTools.swift:611`). Every change already
/// saves itself, so this is for an agent that wants to be sure — and for saying so when the session
/// was started without a file, where saving is the person's job.
fn save_project(session: &mut EditorSession) -> Result<CallToolResult, String> {
    if session.path.is_none() {
        return Err(
            "This project has never been saved; start the server with a .room file to save it."
                .to_owned(),
        );
    }
    session.save()?;
    let path = session
        .path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    Ok(CallToolResult::text(format!("Saved {path}.")))
}

/// `history`: undo or redo, as one tool (`MCPTools.swift:579`).
fn history_tool(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let action = needs_text(args, &["action"], "action")?;
    match action.trim() {
        "undo" => history_step(session, false),
        "redo" => history_step(session, true),
        other => Err(format!("action is undo or redo, not {other}.")),
    }
}

/// `playback`: play, pause or move the playhead (`MCPTools.swift:565`).
///
/// There is no viewer in this process, so nothing is drawn: the clock is the state, and the answer is
/// where it stands. `get_frame` is how an agent sees what a time looks like.
fn playback(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let action = needs_text(args, &["action"], "action")?;
    session.clock.set_fps(session.project.fps);
    match action.trim() {
        "play" => session.clock.play(),
        "pause" => session.clock.pause(),
        "seek" => {
            let time = needs_number(args, &["time"], "time")?;
            session.clock.seek(time.max(0.0));
        }
        other => return Err(format!("action is play, pause or seek, not {other}.")),
    }
    Ok(CallToolResult::text(format!(
        "Playhead at {:.3}s, {}.",
        session.clock.time(),
        if session.clock.is_playing() {
            "playing"
        } else {
            "paused"
        }
    )))
}

// ---------------------------------------------------------------------------------------------
// The media itself: what an asset is, what it says, what it looks like, and what was noticed

/// The asset a tool was pointed at, by `asset_id` or by the clip that plays it.
///
/// The file is not looked at: `note_media` may be about footage on a drive that is not plugged in.
fn asset_for(session: &EditorSession, args: &Value, tool: &str) -> Result<(Uuid, String), String> {
    let id = if let Some(text) = text_arg(args, &["asset_id", "assetId"]) {
        Uuid::parse(text.trim())
            .ok_or_else(|| format!("asset_id isn't an id from this project: {text}"))?
    } else if let Some(text) = text_arg(args, &["clip_id", "clipId"]) {
        let clip_id = Uuid::parse(text.trim())
            .ok_or_else(|| format!("clip_id isn't an id from this project: {text}"))?;
        let clip = session
            .project
            .clip(clip_id)
            .ok_or_else(|| format!("No clip with id {clip_id}; list_clips lists them."))?;
        clip.asset_id.ok_or_else(|| {
            format!("The clip {clip_id} has no file behind it, so there is nothing to {tool}.")
        })?
    } else {
        return Err(format!("asset_id (or clip_id) is needed: {tool} is about one piece of media."));
    };
    let asset = session
        .project
        .asset(id)
        .ok_or_else(|| format!("No asset with id {id}; list_assets lists them."))?;
    Ok((id, asset.name.clone()))
}

/// The file behind that asset, and it has to be there — these tools read the file itself, not the
/// project's idea of it.
fn media_file(
    session: &EditorSession,
    args: &Value,
    tool: &str,
) -> Result<(Uuid, PathBuf, String), String> {
    let (id, name) = asset_for(session, args, tool)?;
    let Some(asset) = session.project.asset(id) else {
        return Err(format!("No asset with id {id}; list_assets lists them."));
    };
    let path = PathBuf::from(asset.url());
    if !path.is_file() {
        return Err(format!(
            "{} isn't where the project says: {}",
            asset.name,
            path.display()
        ));
    }
    Ok((id, path, name))
}

/// A hex colour argument, refused by name when it is not one.
fn colour_arg(args: &Value, names: &[&str]) -> Result<Option<Rgba>, String> {
    match text_arg(args, names) {
        Some(text) => colour_of(&text)
            .ok_or_else(|| {
                format!("{} is a hex colour like #FFFFFF, not {text}.", names[0])
            })
            .map(Some),
        None => Ok(None),
    }
}

/// Ids a caller listed, parsed but not yet checked against the project; empty when none were given.
fn id_list(args: &Value, names: &[&str]) -> Result<Vec<Uuid>, String> {
    let mut ids = Vec::new();
    for text in list_arg(args, names) {
        let id = Uuid::parse(text.trim())
            .ok_or_else(|| format!("{text} isn't an id from this project."))?;
        ids.push(id);
    }
    Ok(ids)
}

/// A moment in a file, kept inside the file: `frame_at` past the end has nothing to decode.
fn inside(length: f64, time: f64) -> f64 {
    let time = if time.is_finite() { time.max(0.0) } else { 0.0 };
    if length > 0.0 {
        time.min((length - 0.001).max(0.0))
    } else {
        time
    }
}

/// `get_transcript`: what is said in a file, word by word, with the time of each word in the file.
///
/// The transcript kept beside the footage (`<name>.mp4.transcript.json`) is used when it is there;
/// otherwise the file is heard with `faster-whisper` and the result written into the same cache, so
/// the next call — and the caption lane — is free. `model` is a `faster-whisper` size (`base` by
/// default) or the path of a converted model directory.
fn get_transcript(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let (asset_id, path, name) = media_file(session, args, "get_transcript")?;
    let model = text_arg(args, &["model"]).unwrap_or_else(|| "base".to_owned());
    let (transcript, source) = match engine::transcribe::load_cached(&path) {
        Some(cached) => (cached, "cache"),
        None => {
            eprintln!("editroom mcp: hearing {name} with the {model} model");
            let heard = engine::transcribe::transcribe(&path, &model)
                .map_err(|error| format!("Couldn't hear {name}: {error}"))?;
            // A cache that cannot be written is not a failure: the words are already in hand.
            let _ = engine::transcribe::save_cached(&path, &heard);
            (heard, "transcribed")
        }
    };
    let words: Vec<Value> = transcript
        .words
        .iter()
        .map(|word| {
            json!({
                "start": round3(word.start),
                "end": round3(word.end),
                "text": word.text,
            })
        })
        .collect();
    let mut body = json!({
        "asset_id": asset_id.to_string(),
        "asset": name,
        "language": transcript.language,
        "words": words,
        "count": transcript.words.len(),
        "text": transcript.text(),
        "source": source,
        "cache": engine::transcribe::cache_path(&path).display().to_string(),
    });
    if transcript.is_empty() {
        body["note"] = json!(format!(
            "Nothing was heard in {name}: no speech in it, or no sound at all."
        ));
    }
    Ok(CallToolResult::json(&body))
}

/// `set_captions`: the caption lane's look, and which clips are captioned at all (§8.4).
///
/// The lane is one track for the whole timeline — `hidden`, the type size, where it sits, the lit
/// word — so its arguments are the whole cut's, and `clip_ids` decides which clips the lane covers.
fn set_captions(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let remove = flag(args, &["remove"]).unwrap_or(false);
    let hidden = flag(args, &["hidden"]);
    let highlight = flag(args, &["highlight"]);
    let outline = flag(args, &["outline"]);
    let size = number(args, &["size"]).map(|value| {
        value.clamp(*CaptionStyle::SIZE_RANGE.start(), *CaptionStyle::SIZE_RANGE.end())
    });
    let position = number(args, &["position", "y"]).map(|value| value.clamp(0.1, 0.95));
    let text_colour = colour_arg(args, &["text_color", "textColor"])?;
    let highlight_colour = colour_arg(args, &["highlight_color", "highlightColor"])?;
    let outline_colour = colour_arg(args, &["outline_color", "outlineColor"])?;
    let captioned = flag(args, &["captioned"]);
    let ids = id_list(args, &["clip_ids", "clipIds", "clip_id", "clipId"])?;
    let styled = hidden.is_some()
        || highlight.is_some()
        || outline.is_some()
        || size.is_some()
        || position.is_some()
        || text_colour.is_some()
        || highlight_colour.is_some()
        || outline_colour.is_some();
    if remove && styled {
        return Err(
            "remove takes the caption lane away, so a size or a colour would have nothing to apply to."
                .to_owned(),
        );
    }
    if captioned.is_some() && ids.is_empty() {
        return Err("clip_ids is needed with captioned: which clips?".to_owned());
    }
    if !remove && !styled && ids.is_empty() {
        return Err(
            "Nothing to change: give hidden, size, position, highlight, outline, a colour, or clip_ids."
                .to_owned(),
        );
    }
    for id in &ids {
        if session.project.clip(*id).is_none() {
            return Err(format!("No clip with id {id}; list_clips lists them."));
        }
    }
    // A project with no captioned clip has no caption lane: `Project::sanitize` clears one nobody
    // asks for, so a style set now would be gone again the moment it was saved.
    let any_captioned = session
        .project
        .clips
        .iter()
        .any(|clip| clip.captioned == Some(true));
    if !remove && styled && ids.is_empty() && !any_captioned {
        return Err(
            "No clip is captioned yet, so the lane would be dropped as soon as it was saved: give clip_ids with the clips the captions are for, and the style goes with them."
                .to_owned(),
        );
    }
    // Naming clips without saying which way means they get captions: that is why a caller names them.
    let wanted = captioned.unwrap_or(true);
    change(session, |project| {
        if remove {
            project.captions = None;
        } else if styled {
            let mut track = project.captions.unwrap_or_else(CaptionTrack::default);
            if let Some(hidden) = hidden {
                track.hidden = hidden;
            }
            let style = &mut track.style;
            if let Some(size) = size {
                style.size = size;
            }
            if let Some(position) = position {
                style.y = position;
            }
            if let Some(highlight) = highlight {
                style.highlight = highlight;
            }
            if let Some(outline) = outline {
                style.outline = outline;
            }
            if let Some(colour) = text_colour {
                style.text_color = colour;
            }
            if let Some(colour) = highlight_colour {
                style.highlight_color = colour;
            }
            if let Some(colour) = outline_colour {
                style.outline_color = colour;
            }
            project.captions = Some(track);
        }
        for id in &ids {
            if let Some(clip) = project.clip_mut(*id) {
                clip.captioned = Some(wanted);
            }
        }
    })?;
    let lane = session.project.captions;
    let covered: Vec<String> = session
        .project
        .clips
        .iter()
        .filter(|clip| clip.captioned == Some(true))
        .map(|clip| clip.id.to_string())
        .collect();
    Ok(CallToolResult::json(&json!({
        "captions": lane.map(|track| json!({
            "hidden": track.hidden,
            "size": round3(track.style.size),
            "position": round3(track.style.y),
            "highlight": track.style.highlight,
            "text_color": colour_hex(track.style.text_color),
            "highlight_color": colour_hex(track.style.highlight_color),
            "outline": track.style.outline,
            "outline_color": colour_hex(track.style.outline_color),
        })),
        "clip_ids": covered,
        "count": covered.len(),
        "note": if remove {
            "The caption lane is gone; the clips named keep whatever captioned flag they were given."
        } else {
            "Captioned clips are the ones the lane speaks for; get_transcript has their words."
        },
    })))
}

/// `search_media`: what is in the library, by name, by path, or by what kind of thing it is.
///
/// §8.4's version searches what the footage *shows* and what is *said* in it; this build has no
/// scene tags, and its words come from `get_transcript` one file at a time — so the library itself
/// is what this searches, which is what an agent actually needs to find an id to work on.
fn search_media(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let query = text_arg(args, &["query", "q", "name"])
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let kind = text_arg(args, &["kind", "type"]).map(|kind| kind.trim().to_lowercase());
    if let Some(kind) = &kind {
        if !matches!(kind.as_str(), "video" | "audio" | "image") {
            return Err(format!("kind is video, audio or image, not {kind}."));
        }
    }
    let limit = integer(args, &["limit"])
        .map(|count| count.clamp(1, 500) as usize)
        .unwrap_or(200);
    let terms: Vec<&str> = query.split_whitespace().collect();
    let matches = |asset: &MediaAsset| {
        if let Some(kind) = &kind {
            if media_kind_name(asset.kind) != kind {
                return false;
            }
        }
        if query.is_empty() {
            return true;
        }
        let file_path = PathBuf::from(asset.url());
        let tags = engine::scene_tags::load_cached(&file_path)
            .unwrap_or_default()
            .join(" ");
        let transcript = engine::transcribe::load_cached(&file_path)
            .map(|tr| {
                tr.words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let notes_text: String = session
            .notes
            .get(&asset.id)
            .cloned()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| load_disk_notes(asset.url()))
            .into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
            .join(" ");
        let hay = format!("{}\n{}\n{}\n{}\n{}", asset.name, asset.path, tags, transcript, notes_text).to_lowercase();
        // The whole phrase where it is one, and otherwise every word of it: "demo speech" finds
        // "demo-captions/speech.mp4" without needing the hyphen.
        hay.contains(&query) || terms.iter().all(|term| hay.contains(term))
    };
    let found: Vec<Value> = session
        .project
        .assets
        .iter()
        .filter(|asset| matches(asset))
        .take(limit)
        .map(|asset| asset_json(&session.project, asset))
        .collect();
    Ok(CallToolResult::json(&json!({
        "query": if query.is_empty() { Value::Null } else { json!(query) },
        "kind": kind,
        "limit": limit,
        "count": found.len(),
        "assets": found,
        "library": session.project.assets.len(),
    })))
}

/// `look_at_media`: a picture of one file at a moment in it — as many moments as `times` names —
/// handed back as PNG image blocks, the way `get_frame` hands back a picture of the cut.
fn look_at_media(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let (asset_id, path, name) = media_file(session, args, "look_at_media")?;
    let length = session
        .project
        .asset(asset_id)
        .map(|asset| asset.duration)
        .unwrap_or(0.0);
    let size = number(args, &["size"])
        .map(|value| value.round().clamp(64.0, 2048.0) as u32)
        .unwrap_or(720);
    let mut times: Vec<f64> = match get(args, &["times"]) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Number(value) => value.as_f64(),
                Value::String(text) => text.trim().parse::<f64>().ok(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if times.is_empty() {
        // `frames` spreads that many moments evenly across the file; `time` is one moment.
        let spread = integer(args, &["frames"])
            .map(|count| count.clamp(1, 12) as usize)
            .unwrap_or(0);
        times = match spread {
            0 => vec![number(args, &["time"]).unwrap_or(0.0)],
            1 => vec![inside(length, 0.0)],
            count if length > 0.0 => (0..count)
                .map(|index| length * (index as f64 + 0.5) / count as f64)
                .collect(),
            _ => vec![number(args, &["time"]).unwrap_or(0.0)],
        };
    }
    times.truncate(12);
    let use_sheet = times.len() > 1
        && get(args, &["contact_sheet", "sheet"])
            .and_then(Value::as_bool)
            .unwrap_or(true);
    let tile_max = if use_sheet {
        size.min(480)
    } else {
        size
    };
    let mut rows: Vec<Value> = Vec::new();
    let mut decoded: Vec<(f64, crate::engine::Rgba)> = Vec::new();
    let mut pictures: Vec<Content> = Vec::new();
    for time in times {
        let time = inside(length, time);
        let picture = engine::frame_at(&path, time, tile_max, tile_max).map_err(|error| {
            format!("Couldn't decode {name} at {:.3}s: {error}", round3(time))
        })?;
        if picture.is_empty() {
            return Err(format!(
                "The frame of {name} at {:.3}s came back empty.",
                round3(time)
            ));
        }
        if use_sheet {
            rows.push(json!({
                "time": round3(time),
                "width": picture.width,
                "height": picture.height,
            }));
            decoded.push((time, picture));
        } else {
            let png = retime::png_bytes(picture.width, picture.height, &picture.pixels);
            rows.push(json!({
                "time": round3(time),
                "width": picture.width,
                "height": picture.height,
                "bytes": png.len(),
            }));
            if png.len() <= 4 << 20 {
                pictures.push(Content::Image {
                    data: retime::base64(&png),
                    mime_type: "image/png".to_owned(),
                });
            }
        }
    }
    if use_sheet && !decoded.is_empty() {
        let (sheet, cols, grid_rows) = build_contact_sheet(&decoded);
        let png = retime::png_bytes(sheet.width, sheet.height, &sheet.pixels);
        if png.len() <= 4 << 20 {
            pictures.push(Content::Image {
                data: retime::base64(&png),
                mime_type: "image/png".to_owned(),
            });
        }
        let mut answer = CallToolResult::json(&json!({
            "asset_id": asset_id.to_string(),
            "asset": name,
            "path": path.display().to_string(),
            "size": tile_max,
            "contact_sheet": true,
            "grid": [cols, grid_rows],
            "sheet_width": sheet.width,
            "sheet_height": sheet.height,
            "frames": rows,
            "count": rows.len(),
        }));
        answer.content.extend(pictures);
        return Ok(answer);
    }
    let mut answer = CallToolResult::json(&json!({
        "asset_id": asset_id.to_string(),
        "asset": name,
        "path": path.display().to_string(),
        "size": size,
        "frames": rows,
        "count": rows.len(),
    }));
    answer.content.extend(pictures);
    Ok(answer)
}

/// Stitches decoded media frames into a single tiled Contact Sheet RGBA image with dark gutters
/// and crisp burned-in timestamp pills (`MM:SS`) in the top-left of every tile (`ContactSheet.swift`).
fn build_contact_sheet(frames: &[(f64, crate::engine::Rgba)]) -> (crate::engine::Rgba, usize, usize) {
    let count = frames.len().max(1);
    let cols = (count as f32).sqrt().ceil() as usize;
    let cols = cols.clamp(2, 4).min(count);
    let rows = count.div_ceil(cols);
    let tile_w = frames.iter().map(|(_, f)| f.width).max().unwrap_or(160);
    let tile_h = frames.iter().map(|(_, f)| f.height).max().unwrap_or(90);
    let pad = 6u32;
    let sheet_w = cols as u32 * tile_w + (cols as u32 + 1) * pad;
    let sheet_h = rows as u32 * tile_h + (rows as u32 + 1) * pad;
    let mut pixels = vec![0u8; (sheet_w * sheet_h * 4) as usize];
    for px in pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&[18, 18, 22, 255]);
    }
    for (idx, (t, img)) in frames.iter().enumerate() {
        let col = (idx % cols) as u32;
        let row = (idx / cols) as u32;
        let ox = pad + col * (tile_w + pad) + (tile_w.saturating_sub(img.width)) / 2;
        let oy = pad + row * (tile_h + pad) + (tile_h.saturating_sub(img.height)) / 2;
        for y in 0..img.height {
            let src_row = (y * img.width * 4) as usize;
            let dst_row = (((oy + y) * sheet_w + ox) * 4) as usize;
            let len = (img.width * 4) as usize;
            pixels[dst_row..dst_row + len].copy_from_slice(&img.pixels[src_row..src_row + len]);
        }
        let secs = t.max(0.0).round() as i64;
        let label = format!("{:02}:{:02}", secs / 60, secs % 60);
        burn_timestamp_pill(&mut pixels, sheet_w, sheet_h, ox + 6, oy + 6, &label);
    }
    (
        crate::engine::Rgba {
            width: sheet_w,
            height: sheet_h,
            pixels,
        },
        cols,
        rows,
    )
}

/// Draws a tiny crisp 3×5 pixel-font timestamp pill (`MM:SS`) onto an RGBA buffer.
fn burn_timestamp_pill(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, text: &str) {
    let scale = 2u32;
    let glyph_w = 4 * scale;
    let pill_w = text.len() as u32 * glyph_w + 8;
    let pill_h = 5 * scale + 6;
    for py in y..(y + pill_h).min(h) {
        for px in x..(x + pill_w).min(w) {
            let i = ((py * w + px) * 4) as usize;
            buf[i] = ((buf[i] as u32 * 70) / 255) as u8;
            buf[i + 1] = ((buf[i + 1] as u32 * 70) / 255) as u8;
            buf[i + 2] = ((buf[i + 2] as u32 * 70) / 255) as u8;
            buf[i + 3] = 255;
        }
    }
    let glyph_rows = |ch: char| -> [u8; 5] {
        match ch {
            '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
            '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
            '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
            '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
            '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
            '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
            ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
            _ => [0; 5],
        }
    };
    let mut cx = x + 4;
    let cy = y + 3;
    for ch in text.chars() {
        let rows = glyph_rows(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..3u32 {
                if (bits >> (2 - rx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + rx * scale + sx;
                            let py = cy + ry as u32 * scale + sy;
                            if px < w && py < h {
                                let i = ((py * w + px) * 4) as usize;
                                buf[i..i + 4].copy_from_slice(&[245, 245, 248, 255]);
                            }
                        }
                    }
                }
            }
        }
        cx += glyph_w;
    }
}

/// `analyze_media`: what one file is, measured — and how much is said in it, when someone has
/// already heard it. (§8.4's version also scores the best moments and finds a song's beat; this
/// build measures the file and reads the transcript cache, and says nothing it has not measured.)
fn analyze_media(session: &EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let (asset_id, path, name) = match text_arg(args, &["path"]) {
        Some(text) => {
            let path = PathBuf::from(text);
            if !path.is_file() {
                return Err(format!("{} isn't a file.", path.display()));
            }
            let name = engine::display_name(&path);
            (None, path, name)
        }
        None => {
            let (id, path, name) = media_file(session, args, "analyze_media")?;
            (Some(id), path, name)
        }
    };
    let info = engine::probe(&path).map_err(|error| error.to_string())?;
    let size_bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    let heard = engine::transcribe::load_cached(&path);
    let tags = engine::scene_tags::load_cached(&path).unwrap_or_default();
    let beat_info = if info.has_audio && info.duration >= 3.0 {
        engine::beats::detect_from_file(&path, info.duration)
    } else {
        None
    };
    let mut body = json!({
        "asset_id": asset_id.map(|id| id.to_string()),
        "name": if name.is_empty() { info.name.clone() } else { name },
        "path": info.path.display().to_string(),
        "kind": media_kind_name(info.kind),
        "duration": round3(info.duration),
        "width": info.width,
        "height": info.height,
        "fps": round3(info.fps),
        "has_audio": info.has_audio,
        "size_bytes": size_bytes,
        "shows": tags,
        "transcript": heard.as_ref().map(|transcript| json!({
            "language": transcript.language,
            "words": transcript.words.len(),
        })),
        "beats": beat_info.as_ref().map(|b| json!({
            "bpm": (b.bpm * 10.0).round() / 10.0,
            "beat_length": round3(60.0 / b.bpm.max(1.0)),
            "beat_count": b.beats.len(),
            "bar_starts": b.beats.iter().step_by(4).take(64).map(|t| round3(*t)).collect::<Vec<_>>(),
        })),
    });
    if heard.is_none() && info.has_audio {
        body["note"] = json!("Nobody has heard this file yet: get_transcript will say what is said in it.");
    }
    Ok(CallToolResult::json(&body))
}

/// `note_media`: what an agent noticed about a file, kept for the rest of the session.
///
/// A note is not part of the cut — the model has nowhere to put it, and writing one into a project
/// file would be an edit nobody asked for — so the notes live in this process, keyed by asset, and
/// last until the server stops. `list_media` hands them back, and the answer says where they are.
fn note_media(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let (asset_id, name) = asset_for(session, args, "note_media")?;
    let notes = list_arg(args, &["notes", "note", "text"]);
    if notes.is_empty() {
        return Err("notes is needed: what to remember about the file.".to_owned());
    }
    let time = number(args, &["time"]).unwrap_or(0.0).max(0.0);
    let asset_url = session
        .project
        .asset(asset_id)
        .map(|a| a.url().to_owned());
    let stored = session.notes.entry(asset_id).or_default();
    if stored.is_empty()
        && let Some(url) = &asset_url
    {
        stored.extend(load_disk_notes(url));
    }
    let mut noted: Vec<Value> = Vec::new();
    for text in notes {
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        stored.push((time, text.clone()));
        noted.push(json!({ "time": round3(time), "text": text }));
    }
    if noted.is_empty() {
        return Err("notes is empty: what to remember about the file.".to_owned());
    }
    if let Some(url) = &asset_url {
        save_disk_notes(url, stored);
    }
    let all: Vec<Value> = session
        .notes
        .get(&asset_id)
        .map(|stored| {
            stored
                .iter()
                .map(|(at, text)| json!({ "time": round3(*at), "text": text }))
                .collect()
        })
        .unwrap_or_default();
    Ok(CallToolResult::json(&json!({
        "asset_id": asset_id.to_string(),
        "asset": name,
        "noted": noted,
        "notes": all,
        "count": all.len(),
        "note": "Kept for this session only: a note is not part of the project, so it is not written to the .room file and a new server starts with none.",
    })))
}

/// The names a download lands under: the stem and extension from `name` when it is given, and from
/// the tail of the link otherwise.
fn download_names(url: &str, name: Option<String>) -> (String, String) {
    let tail = url
        .split('#')
        .next()
        .unwrap_or(url)
        .split('?')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let (tail_stem, tail_ext) = split_extension(tail);
    match name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()) {
        Some(name) => {
            let (stem, ext) = split_extension(&name);
            let ext = if ext.is_empty() { tail_ext } else { ext };
            (file_stem(&stem), ext)
        }
        None => (file_stem(&tail_stem), tail_ext),
    }
}

/// A name split at its last dot, when what follows the dot reads as an extension.
fn split_extension(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty() && (1..=5).contains(&ext.len())
                && ext.chars().all(|character| character.is_ascii_alphanumeric()) =>
        {
            (stem.to_owned(), ext.to_lowercase())
        }
        _ => (name.to_owned(), String::new()),
    }
}

/// A file name that cannot walk out of the folder it is written into.
fn file_stem(name: &str) -> String {
    let stem = sanitize_name(name);
    let stem = stem.trim_matches('.').trim().to_owned();
    if stem.is_empty() {
        "download".to_owned()
    } else {
        stem
    }
}

/// A path in `folder` that does not exist yet, so a download never writes over anything.
fn unused_path(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    let named = |count: usize| {
        let tail = if ext.is_empty() {
            String::new()
        } else {
            format!(".{ext}")
        };
        if count == 0 {
            format!("{stem}{tail}")
        } else {
            format!("{stem}-{count}{tail}")
        }
    };
    let mut path = folder.join(named(0));
    let mut count = 1;
    while path.exists() && count < 1000 {
        path = folder.join(named(count));
        count += 1;
    }
    path
}

/// `download_media`: one file from an http(s) link, saved into the project's export folder, probed,
/// and imported into the library.
///
/// The boundary is the scheme and nothing else: `http://` and `https://` are fetched, and a path on
/// this machine is refused by name — it is already here, and `import_media` is how it comes in.
/// `curl` is run as a child process with the link as one argument of its own, so no part of a link
/// can become an option or a second command, and a link with a space or a control character in it
/// is refused before anything runs.
fn download_media(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let url = needs_text(args, &["url", "link"], "url")?.trim().to_owned();
    let scheme = url.to_lowercase();
    if !(scheme.starts_with("http://") || scheme.starts_with("https://")) {
        return Err(format!(
            "url is an http:// or https:// link, not {url}. A file that is already on this machine is imported with import_media, not downloaded."
        ));
    }
    if url
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(
            "url has a space or a control character in it, and a link has neither. Pass the whole link as one string."
                .to_owned(),
        );
    }
    let (stem, ext) = download_names(&url, text_arg(args, &["name"]));
    let folder = export_folder(&session.project, session.path.as_deref());
    std::fs::create_dir_all(&folder)
        .map_err(|error| format!("cannot make {}: {error}", folder.display()))?;
    let file = unused_path(&folder, &stem, &ext);
    let shown = file.display().to_string();

    let program = if cfg!(windows) { "curl.exe" } else { "curl" };
    eprintln!("editroom mcp: {program} -L -o {shown} {url}");
    let output = std::process::Command::new(program)
        .args(["-L", "--fail", "--silent", "--show-error", "--max-time", "600"])
        .arg("-o")
        .arg(&file)
        .arg(&url)
        .output()
        .map_err(|error| {
            format!(
                "cannot run {program}: {error}. Windows 10 and later ship it as curl.exe; install curl to download."
            )
        })?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let _ = std::fs::remove_file(&file);
        return Err(if why.is_empty() {
            format!("{program} could not download {url}: it stopped with {}.", output.status)
        } else {
            format!("{program} could not download {url}: {why}")
        });
    }
    let bytes = std::fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
    if bytes == 0 {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{url} answered with nothing; there is no file to import."));
    }
    let info = engine::probe(&file).map_err(|error| {
        format!(
            "Downloaded {bytes} bytes to {shown}, but ffprobe cannot read it as media: {error}. The file is there if it is what you wanted."
        )
    })?;

    // Importing is the same step `import_media` does, so a link and a file on disk end up as the
    // same kind of asset, with one undo step and one save.
    let imported = import_media(session, &json!({ "paths": [shown] }))?;
    if imported.is_error == Some(true) {
        return Ok(imported);
    }
    let asset = session
        .project
        .assets
        .iter()
        .find(|asset| asset.path.eq_ignore_ascii_case(&shown))
        .map(|asset| asset_json(&session.project, asset));
    Ok(CallToolResult::json(&json!({
        "asset": asset,
        "saved_to": shown,
        "bytes": bytes,
        "url": url,
        "probed": {
            "name": info.name,
            "kind": media_kind_name(info.kind),
            "duration": round3(info.duration),
            "width": info.width,
            "height": info.height,
            "fps": round3(info.fps),
            "has_audio": info.has_audio,
        },
        "source_page": text_arg(args, &["source_page", "sourcePage"]),
        "licence": text_arg(args, &["licence", "license"]),
        "note": "Saved in the project's export folder, probed and imported, so it is in the library now.",
    })))
}

// ---------------------------------------------------------------------------------------------
// The inspector's effects, and Magic

/// An effect's arguments, refused by name when they are not an object.
fn effect_args<'a>(args: &'a Value, names: &[&str]) -> Result<Option<&'a Value>, String> {
    match get(args, names) {
        None => Ok(None),
        Some(value) if value.is_object() => Ok(Some(value)),
        Some(_) => Err(format!(
            "{} is an object, like {{\"on\": true, \"threshold\": 40}}.",
            names[0]
        )),
    }
}

/// The band a hue-and-saturation shift works on.
fn hue_range_of(text: &str) -> Option<HueRange> {
    match text.trim().to_lowercase().as_str() {
        "master" | "all" => Some(HueRange::Master),
        "red" | "reds" => Some(HueRange::Reds),
        "yellow" | "yellows" => Some(HueRange::Yellows),
        "green" | "greens" => Some(HueRange::Greens),
        "cyan" | "cyans" => Some(HueRange::Cyans),
        "blue" | "blues" => Some(HueRange::Blues),
        "magenta" | "magentas" => Some(HueRange::Magentas),
        _ => None,
    }
}

/// The key a band's shift is stored under, which is the model's own name for it.
fn hue_key(range: HueRange) -> String {
    serde_json::to_value(range)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "master".to_owned())
}

/// The effects as an answer shows them: each one, or null when the clip has none.
fn effects_json(clip: &Clip) -> Value {
    let hue = clip.hue_saturation.as_ref().map(|effect| {
        let mut bands = serde_json::Map::new();
        for range in HueRange::ALL {
            let shift = effect.shift(range);
            bands.insert(
                hue_key(range),
                json!({
                    "hue": round3(shift.hue),
                    "saturation": round3(shift.saturation),
                    "lightness": round3(shift.lightness),
                }),
            );
        }
        json!({ "on": effect.on, "shifts": Value::Object(bands) })
    });
    json!({
        "hue_saturation": hue,
        "levels": clip.levels.map(|levels| json!({
            "on": levels.on,
            "black": round3(levels.black),
            "white": round3(levels.white),
            "midtones": levels.midtones.map(round3),
        })),
        "mask": clip.mask.map(|mask| json!({
            "on": mask.on,
            "x": round3(mask.x),
            "y": round3(mask.y),
            "width": round3(mask.width),
            "height": round3(mask.height),
            "rotation": round3(mask.rotation),
            "feather": round3(mask.feather),
            "corners": round3(mask.corners),
            "keep_outside": mask.keep_outside,
            "shadow": mask.shadow.map(round3),
        })),
        "green_screen": clip.green_screen.map(|key| json!({
            "on": key.on,
            "screen": if key.blue { "blue" } else { "green" },
            "threshold": round3(key.threshold),
            "feather": round3(key.feather),
        })),
        "drop_shadow": clip.drop_shadow.map(|sh| json!({
            "on": sh.on,
            "opacity": round3(sh.opacity),
            "blur": round3(sh.blur),
            "distance": round3(sh.distance),
        })),
        "voice_isolation": clip.voice_isolation.map(|voice| json!({
            "on": voice.on,
            "amount": round3(voice.amount),
        })),
    })
}

/// `set_effects`: hue and saturation, levels, a mask, a chroma key, voice isolation (§8.4).
///
/// Every argument is a group of its own and only what the group carries changes, so a call that
/// sets a mask leaves the grade beside it alone. `remove` inside a group takes that effect off the
/// clip entirely. The answer says which of them the exporter actually draws, because three of them
/// are still only stored.
fn set_effects(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let id = needs_id(args, &["clip_id", "clipId"], "clip_id")?;
    let clip = session
        .project
        .clip(id)
        .cloned()
        .ok_or_else(|| format!("No clip with id {id}; list_clips lists them."))?;
    let name = clip_name(&session.project, &clip);
    let hue = effect_args(args, &["hue_saturation", "hueSaturation", "hue"])?;
    let levels = effect_args(args, &["levels"])?;
    let mask = effect_args(args, &["mask"])?;
    let green = effect_args(args, &["green_screen", "greenScreen", "chroma_key", "chromaKey"])?;
    let drop_shadow = effect_args(args, &["drop_shadow", "dropShadow", "shadow"])?;
    let voice = effect_args(args, &["voice_isolation", "voiceIsolation"])?;
    let visual = hue.is_some() || levels.is_some() || mask.is_some() || green.is_some() || drop_shadow.is_some();
    if !visual && voice.is_none() {
        return Err(
            "Nothing to change: give clip_id and at least one of hue_saturation, levels, mask, green_screen, drop_shadow or voice_isolation."
                .to_owned(),
        );
    }
    if visual {
        match clip.kind {
            ClipKind::Audio => return Err(format!("{name} is sound; it has no picture to work on.")),
            ClipKind::Text => {
                return Err(format!(
                    "{name} is a title: its colour, outline and shadow are set with set_title_style."
                ));
            }
            _ => {}
        }
    }
    if voice.is_some() && !matches!(clip.kind, ClipKind::Audio | ClipKind::Video) {
        return Err(format!("{name} has no sound to isolate."));
    }

    // Read every group into the value it would set before touching the project, so a bad argument
    // leaves the clip exactly as it was.
    let mut next_hue = clip.hue_saturation.clone();
    if let Some(spec) = hue {
        next_hue = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut effect = clip.hue_saturation.clone().unwrap_or_else(HueSaturation::default);
            if let Some(on) = flag(spec, &["on"]) {
                effect.on = on;
            }
            let range = match text_arg(spec, &["range", "band"]) {
                Some(text) => hue_range_of(&text).ok_or_else(|| {
                    format!(
                        "range is master, reds, yellows, greens, cyans, blues or magentas, not {text}."
                    )
                })?,
                None => HueRange::Master,
            };
            let mut shift = effect.shift(range);
            if let Some(value) = number(spec, &["hue"]) {
                shift.hue = value.clamp(-180.0, 180.0);
            }
            if let Some(value) = number(spec, &["saturation"]) {
                shift.saturation = value.clamp(-100.0, 100.0);
            }
            if let Some(value) = number(spec, &["lightness"]) {
                shift.lightness = value.clamp(-100.0, 100.0);
            }
            effect.shifts.insert(hue_key(range), shift);
            Some(effect)
        };
    }

    let mut next_levels = clip.levels;
    if let Some(spec) = levels {
        next_levels = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut effect = clip.levels.unwrap_or_else(LevelsAdjust::default);
            if let Some(on) = flag(spec, &["on"]) {
                effect.on = on;
            }
            if let Some(value) = number(spec, &["black"]) {
                effect.black = value.clamp(0.0, 255.0);
            }
            if let Some(value) = number(spec, &["white"]) {
                effect.white = value.clamp(0.0, 255.0);
            }
            if get(spec, &["midtones"]).is_some_and(Value::is_null) {
                effect.midtones = None;
            } else if let Some(value) = number(spec, &["midtones"]) {
                effect.midtones = Some(value.clamp(0.01, 9.99));
            }
            // A levels adjustment that changes nothing is the same as none at all.
            if effect.on && effect.is_neutral() {
                None
            } else {
                Some(effect)
            }
        };
    }

    let mut next_mask = clip.mask;
    if let Some(spec) = mask {
        next_mask = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut effect = clip.mask.unwrap_or_else(ClipMask::default);
            if let Some(on) = flag(spec, &["on"]) {
                effect.on = on;
            }
            if let Some(value) = number(spec, &["x"]) {
                effect.x = value.clamp(0.0, 1.0);
            }
            if let Some(value) = number(spec, &["y"]) {
                effect.y = value.clamp(0.0, 1.0);
            }
            if let Some(value) = number(spec, &["width"]) {
                effect.width = value.clamp(0.0, 1.0);
            }
            if let Some(value) = number(spec, &["height"]) {
                effect.height = value.clamp(0.0, 1.0);
            }
            if let Some(value) = number(spec, &["rotation"]) {
                effect.rotation = value.clamp(-180.0, 180.0);
            }
            if let Some(value) = number(spec, &["feather"]) {
                effect.feather = value.clamp(0.0, 200.0);
            }
            if let Some(value) = number(spec, &["corners"]) {
                effect.corners = value.clamp(0.0, 100.0);
            }
            if let Some(on) = flag(spec, &["keep_outside", "keepOutside"]) {
                effect.keep_outside = on;
            }
            if get(spec, &["shadow"]).is_some_and(Value::is_null) {
                effect.shadow = None;
            } else if let Some(value) = number(spec, &["shadow"]) {
                effect.shadow = Some(value.clamp(0.0, 200.0));
            }
            Some(effect)
        };
    }

    let mut next_green = clip.green_screen;
    if let Some(spec) = green {
        next_green = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut effect = clip.green_screen.unwrap_or(ChromaKey {
                on: true,
                blue: false,
                threshold: 40.0,
                feather: 10.0,
            });
            if let Some(on) = flag(spec, &["on"]) {
                effect.on = on;
            }
            if let Some(screen) = text_arg(spec, &["screen", "color", "colour"]) {
                effect.blue = match screen.trim().to_lowercase().as_str() {
                    "blue" => true,
                    "green" => false,
                    other => {
                        return Err(format!("screen is green or blue, not {other}."));
                    }
                };
            }
            if let Some(value) = number(spec, &["threshold"]) {
                effect.threshold = value.clamp(0.0, 100.0);
            }
            if let Some(value) = number(spec, &["feather"]) {
                effect.feather = value.clamp(0.0, 100.0);
            }
            Some(effect)
        };
    }

    let mut next_drop_shadow = clip.drop_shadow;
    if let Some(spec) = drop_shadow {
        next_drop_shadow = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut sh = clip.drop_shadow.unwrap_or(TextShadow {
                on: true,
                color: Rgba::BLACK,
                opacity: 0.65,
                blur: 24.0,
                distance: 12.0,
            });
            if let Some(on) = flag(spec, &["on"]) {
                sh.on = on;
            }
            if let Some(v) = number(spec, &["opacity"]) {
                sh.opacity = v.clamp(0.0, 1.0);
            }
            if let Some(v) = number(spec, &["blur"]) {
                sh.blur = v.clamp(0.0, 120.0);
            }
            if let Some(v) = number(spec, &["distance"]) {
                sh.distance = v.clamp(0.0, 120.0);
            }
            Some(sh)
        };
    }

    let mut next_voice = clip.voice_isolation;
    if let Some(spec) = voice {
        next_voice = if flag(spec, &["remove"]).unwrap_or(false) {
            None
        } else {
            let mut effect = clip.voice_isolation.unwrap_or(VoiceIsolation {
                on: true,
                amount: 100.0,
            });
            if let Some(on) = flag(spec, &["on"]) {
                effect.on = on;
            }
            if let Some(value) = number(spec, &["amount"]) {
                effect.amount = value.clamp(0.0, 100.0);
            }
            Some(effect)
        };
    }

    let rows = change(session, |project| {
        if let Some(clip) = project.clip_mut(id) {
            clip.hue_saturation = next_hue;
            clip.levels = next_levels;
            clip.mask = next_mask;
            clip.green_screen = next_green;
            clip.drop_shadow = next_drop_shadow;
            clip.voice_isolation = next_voice;
        }
        clip_rows(project, vec![id])
    })?;
    Ok(CallToolResult::json(&json!({
        "clips": rows,
        "note": "Applied clip effects (hue/saturation, levels, mask, green screen, drop shadow, voice isolation) to live preview and export.",
    })))
}

/// `auto_edit`: a request in words, read into edits and played onto the timeline — the entry point
/// that puts Magic in front of an outside AI (`docs/spec-engine.md` §7.4).
///
/// The request reader is the same one `--magic` uses: the Local option's rules, offline and
/// deterministic. Each edit is applied in order through the history, so `undo` takes the whole run
/// back, and what could not be done is answered rather than silently dropped.
fn auto_edit(session: &mut EditorSession, args: &Value) -> Result<CallToolResult, String> {
    let prompt = needs_text(args, &["prompt", "request", "text"], "prompt")?.trim().to_owned();
    if prompt.is_empty() {
        return Err("prompt is empty: what should the cut become?".to_owned());
    }
    let lower = prompt.to_ascii_lowercase();
    if lower.contains("montage")
        || lower.contains("auto edit")
        || prompt.contains("自动剪辑")
        || prompt.contains("一键成片")
    {
        if let Some(summary) = change(session, |project| {
            crate::magic::auto_edit::build_montage(project)
        })? {
            return Ok(CallToolResult::json(&json!({
                "prompt": prompt,
                "mode": "montage",
                "visual_clips": summary.visual_clips,
                "has_music": summary.has_music,
                "clips": session.project.clips.len(),
                "duration": round3(summary.total_duration),
            })));
        }
    }
    let plan = magic::plan(&prompt, &session.project);
    let labels: Vec<String> = plan.edits.iter().map(|edit| edit.label().to_owned()).collect();
    let outcome = magic::apply(&mut session.project, &mut session.history, &plan.edits);
    session.auto_save()?;
    let mut body = json!({
        "prompt": prompt,
        "plan": labels,
        "understood": plan.understood,
        "ignored": plan.ignored,
        "done": outcome.done,
        "skipped": outcome.skipped,
        "clips": session.project.clips.len(),
        "duration": round3(session.project.duration()),
    });
    if plan.edits.is_empty() {
        body["note"] = json!(
            "Nothing in the request named an edit this build can make, so nothing changed. Try naming what to do and what to do it to: \"trim the head 1 second\", \"fade in 0.5\", \"add a title\", \"slow it down 2\"."
        );
    }
    Ok(CallToolResult::json(&body))
}

// ---------------------------------------------------------------------------------------------
// The table

/// Every tool this build lists. All of them answer: there is nothing here that only says it is
/// missing (`docs/spec-engine.md` §8.4's forty-four, plus the ones this build names itself).
pub fn tool_table() -> Vec<Tool> {
    implemented_tools()
}

fn implemented_tools() -> Vec<Tool> {
    vec![
        Tool::new(
            "project_info",
            "Project",
            "The sequence (size, frame rate, length), the tracks with their switches, every clip with its id, track, times and source, the markers, the in/out range, and whether anything can be undone.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "list_tracks",
            "List tracks",
            "The tracks, bottom video track first: V1, V2, … then A1, A2, …, each with hidden, muted, solo, locked, its level and how many clips are on it.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "list_clips",
            "List clips",
            "The clips in time order, or only those on one track or with the given ids.",
            json!({
                "track": prop_string("V1, V2…, A1, A2…; leave out for every track."),
                "clip_ids": prop_strings("Only these clips."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "list_assets",
            "List assets",
            "Everything in the library: id, name, kind (video, audio, image), path, length, size, frame rate, whether it has sound, how many clips use it and whether the file is still where it was.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "list_markers",
            "List markers",
            "The markers in time order: id, time, name and colour.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "add_clip",
            "Add clip",
            "Puts a library item on the timeline. A video with sound brings its audio, linked, so the two move together. Whatever is underneath where it lands is trimmed away.",
            json!({
                "asset_id": prop_string("A library item's id from list_assets."),
                "start": prop_number("Where on the timeline (default: the end of the track)."),
                "track": prop_string("V1, V2… for video and photos; A1, A2… for audio (default V1 or A1)."),
                "source_start": prop_number("Where in the file to start (default 0)."),
                "duration": prop_number("How long (default: the rest of the file; 5 seconds for a photo)."),
            }),
            &["asset_id"],
            false,
        ),
        Tool::new(
            "move_clip",
            "Move clip",
            "Moves a clip and anything linked to it in time, and optionally to another track of the same kind.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "start": prop_number("New start, in seconds."),
                "track": prop_string("Optional new track, V1/A1…, of the same kind."),
            }),
            &["clip_id", "start"],
            false,
        ),
        Tool::new(
            "trim_clip",
            "Trim clip",
            "Moves a clip's start and/or end edge, and its linked clip's. The source moves with the start edge, and a clip cannot be trimmed past the ends of its file.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "start": prop_number("New start edge, in seconds."),
                "end": prop_number("New end edge, in seconds."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "split_clip",
            "Split clip",
            "Cuts a clip, and anything linked to it, in two. Answers the two halves.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "at": prop_number("Timeline time inside the clip, in seconds."),
            }),
            &["clip_id", "at"],
            false,
        ),
        Tool::new(
            "delete_clips",
            "Delete clips",
            "Deletes clips and anything linked to them. ripple closes the gap left behind.",
            json!({
                "clip_ids": prop_strings("The clips to delete."),
                "ripple": prop_boolean("Close the gap left behind (default false)."),
            }),
            &["clip_ids"],
            false,
        ),
        Tool::new(
            "ripple_delete",
            "Ripple delete a range",
            "Takes everything inside a range out and closes the hole, on every unlocked track or only the named ones.",
            json!({
                "from": prop_number("Start of the range, in seconds."),
                "to": prop_number("End of the range, in seconds."),
                "tracks": prop_strings("Only these tracks (default: every unlocked one)."),
            }),
            &["from", "to"],
            false,
        ),
        Tool::new(
            "set_clip_properties",
            "Set clip properties",
            "A clip's speed (which retimes it and slides what follows), sound level, fades, a solid's fill colour, or a title's words.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "speed": prop_number("0.05…100; 1 is normal. Video and sound clips only."),
                "gain_db": prop_number("Sound level, −60…12. Sound clips only."),
                "fade_in": prop_number("Seconds of fade in."),
                "fade_out": prop_number("Seconds of fade out."),
                "color": prop_string("A hex colour for a solid (its fill) or a title (its words)."),
                "text": prop_string("The words of a title."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "add_track",
            "Add track",
            "Adds an empty track on top of the others of its kind. Answers \"Added V3.\"",
            json!({ "kind": prop_choice("Which kind of track.", &["video", "audio"]) }),
            &["kind"],
            false,
        ),
        Tool::new(
            "remove_track",
            "Remove track",
            "Removes a track and everything on it. The last track of a kind stays.",
            json!({ "track": prop_string("V1, V2…, A1, A2…") }),
            &["track"],
            false,
        ),
        Tool::new(
            "set_track",
            "Set track",
            "A track's switches: hidden, muted, solo, locked, and its level.",
            json!({
                "track": prop_string("V1, V2…, A1, A2…"),
                "hidden": prop_boolean("Whether its pictures are hidden."),
                "muted": prop_boolean("Whether its sound is muted."),
                "solo": prop_boolean("Whether it is the only one heard."),
                "locked": prop_boolean("Whether it refuses edits."),
                "gain_db": prop_number("Its level, −60…12 dB."),
            }),
            &["track"],
            false,
        ),
        Tool::new(
            "set_project_settings",
            "Set sequence",
            "The sequence's frame size, frame rate and dynamic range. Refused while the sequence is locked in the app.",
            json!({
                "width": prop_integer("16…8192. Give it with height."),
                "height": prop_integer("16…8192. Give it with width."),
                "fps": prop_number("23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 100, 119.88 or 120."),
                "hdr": prop_boolean("true: HDR; false: SDR (Rec. 709)."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "add_marker",
            "Add marker",
            "Puts a marker on the ruler.",
            json!({
                "time": prop_number("Where, in seconds."),
                "name": prop_string("What to call it (default \"Marker N\")."),
                "color": prop_choice("Its colour.", &["white", "yellow", "green", "blue", "purple", "red"]),
            }),
            &["time"],
            false,
        ),
        Tool::new(
            "remove_marker",
            "Remove markers",
            "Removes the named markers, or every one with all: true.",
            json!({
                "marker_id": prop_string("One marker's id."),
                "marker_ids": prop_strings("Several markers' ids."),
                "all": prop_boolean("Remove every marker."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "import_media",
            "Import media",
            "Adds files to the library, probing each with ffprobe. A folder brings in every media file inside it.",
            json!({ "paths": prop_strings("Absolute paths of files or folders.") }),
            &["paths"],
            false,
        ),
        Tool::new(
            "probe_media",
            "Probe media",
            "What ffprobe makes of a file — length, size, frame rate, whether it has sound — without importing it.",
            json!({
                "path": prop_string("An absolute path to a media file."),
                "asset_id": prop_string("Or a library item's id."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "export",
            "Export",
            "Writes the cut to a file with ffmpeg and waits for it. Answers the file, its size and how long it is.",
            json!({
                "name": prop_string("What to call the file (default: the project's export name, else its own)."),
                "format": prop_choice("Picture and sound, or the mix alone.", &["video", "audio"]),
                "shape": prop_choice("The frame to deliver in.", &["original", "vertical", "square", "portrait"]),
                "height": prop_integer("144…4320 pixels tall."),
                "codec": prop_choice("The picture codec.", &["h264", "hevc"]),
                "quality": prop_choice("How hard the encoder works.", &["high", "web"]),
                "include_audio": prop_boolean("Write the sound (default true)."),
                "loudness": prop_number("A LUFS target, −40…−5 (like −14)."),
                "range_only": prop_boolean("Export only the in/out range."),
                "reframe_x": prop_number("Where a crop's centre sits across the frame, 0…1 (default 0.5)."),
                "reframe_y": prop_number("Where a crop's centre sits down the frame, 0…1 (default 0.5)."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "export_status",
            "Export status",
            "What the last export did in this session.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "undo",
            "Undo",
            "Undoes the last change. One tool call is one step.",
            json!({}),
            &[],
            false,
        ),
        Tool::new(
            "redo",
            "Redo",
            "Redoes the change that was undone last.",
            json!({}),
            &[],
            false,
        ),
        Tool::new(
            "get_project",
            "Get project",
            "The sequence, tracks and every clip, as §8.4's macOS build returns them: the same document project_info answers with.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "list_media",
            "List media",
            "The library, item by item: id, name, kind, path, length, size, frame rate, whether it has sound, the folder it came in, and the analysis fields (notes, shows, speech, says) — which are empty here, because this build does not tag or transcribe media.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "list_looks",
            "List looks",
            "The built-in colour looks a grade can name.",
            json!({}),
            &[],
            true,
        ),
        Tool::new(
            "get_frame",
            "Get frame",
            "A picture of the cut at a time, as PNG: written to a file and returned as an image too. The picture is the frame of the file on screen, so a grade, a transform or a title over it is not in it.",
            json!({
                "time": prop_number("When, in seconds (default: the playhead)."),
                "path": prop_string("Where to write the PNG (default: beside the project)."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "add_title",
            "Add title",
            "Adds typed words as a title above the picture. Answers the clip it made.",
            json!({
                "text": prop_string("What the title says."),
                "start": prop_number("Where it starts, in seconds (default 0)."),
                "duration": prop_number("How long (default 3)."),
                "track": prop_string("A video track to put it on (default: the first free one above V1)."),
            }),
            &["text"],
            false,
        ),
        Tool::new(
            "add_solid",
            "Add solid",
            "A block of colour on a video track, for a background or a fade to colour.",
            json!({
                "color": prop_string("Its fill, a hex colour like #000000 (default black)."),
                "start": prop_number("Where it starts, in seconds (default 0)."),
                "duration": prop_number("How long (default 3)."),
                "track": prop_string("A video track (default: the first unlocked one free there)."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "set_solid_color",
            "Set solid colour",
            "The fill of a solid clip.",
            json!({
                "clip_id": prop_string("A solid clip's id."),
                "color": prop_string("A hex colour like #FF8800."),
            }),
            &["clip_id", "color"],
            false,
        ),
        Tool::new(
            "set_title_style",
            "Set title style",
            "A title's words, font, size, colour, position, outline and shadow.",
            json!({
                "clip_id": prop_string("A title clip's id."),
                "text": prop_string("New words."),
                "font": prop_string("A font family, or \"system\"."),
                "size": prop_number("12…600 points on a 1080-tall frame (default 110)."),
                "bold": prop_boolean("Whether the words are bold."),
                "color": prop_string("The words' colour, #RRGGBB."),
                "x": prop_number("Where the words sit across the frame, 0…1."),
                "y": prop_number("Where the words sit down the frame, 0…1."),
                "outline": prop_boolean("Outline on or off."),
                "outline_color": prop_string("The outline's colour, #RRGGBB."),
                "outline_width": prop_number("1…40 (default 6)."),
                "shadow": prop_boolean("Shadow on or off."),
                "shadow_color": prop_string("The shadow's colour, #RRGGBB."),
                "shadow_opacity": prop_number("0…1 (default 0.6)."),
                "shadow_blur": prop_number("0…60 (default 14)."),
                "shadow_distance": prop_number("0…60 (default 5)."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "set_speed",
            "Set speed",
            "How fast a clip plays, keeping the same part of the file so its length follows; whatever follows on the track slides over to stay butted up.",
            json!({
                "clip_id": prop_string("A video or sound clip's id."),
                "speed": prop_number("0.05…100; 1 is normal."),
            }),
            &["clip_id", "speed"],
            false,
        ),
        Tool::new(
            "set_speed_ramp",
            "Set speed ramp",
            "A speed that changes across a clip: slow at the head, ordinary in the middle and fast at the tail, or whatever from/to/around say. remove takes it away again. For one speed throughout, use set_speed.",
            json!({
                "clip_id": prop_string("A video or sound clip's id."),
                "speed": prop_number("The clip's own speed between the ramps, 0.05…100."),
                "from": prop_number("Where in the file the ramp in ends, in seconds."),
                "to": prop_number("Where in the file the ramp out starts, in seconds."),
                "ease": prop_number("How long each ramp takes, in seconds (default 0.4)."),
                "around": prop_number("The speed outside the ramps, 0.05…100 (default 1)."),
                "start_speed": prop_number("The speed at the head, if not `around`."),
                "end_speed": prop_number("The speed at the tail, if not `around`."),
                "points": prop_string("Four fractions across the clip instead, like [0, 0.25, 0.75, 1]."),
                "remove": prop_boolean("Take the ramp away."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "duplicate_clip",
            "Duplicate clip",
            "A copy of a clip and anything linked to it, laid where asked — right after the original by default. The copy's sound is linked to the copy.",
            json!({
                "clip_id": prop_string("The clip to copy."),
                "start": prop_number("Where the copy starts (default: just after the original)."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "freeze_frame",
            "Freeze frame",
            "Cuts at a frame and holds it for a few seconds, moving the rest of the track over to make room. Answers the new clip.",
            json!({
                "clip_id": prop_string("A video clip's id."),
                "at": prop_number("Which frame, in seconds (default: the middle of the clip)."),
                "seconds": prop_number("How long to hold it (default 2)."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "reverse_clip",
            "Reverse clip",
            "Plays a clip and its linked sound backwards; reversing again plays it forwards.",
            json!({ "clip_id": prop_string("A video or sound clip's id.") }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "detach_audio",
            "Detach audio",
            "Gives a video's sound its own clip. Where the picture and sound are already a linked pair, the link is broken so each can move on its own; where there is no sound clip yet, one is made from the file on a free audio track and linked to the picture.",
            json!({ "clip_id": prop_string("A video clip's id.") }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "set_transform",
            "Set transform",
            "Scale and position in the frame, an optional push-in (zoom in, out or in and back), and X/Y moves over the clip. reset puts the picture back to the whole frame.",
            json!({
                "clip_id": prop_string("A video, photo or solid clip's id."),
                "scale": prop_number("0.05…10; 1 fits the frame."),
                "x": prop_number("Across the frame, −5…5 (a fraction of its width)."),
                "y": prop_number("Down the frame, −5…5."),
                "focus_x": prop_number("A point to frame, 0…1 across (sets x for you)."),
                "focus_y": prop_number("A point to frame, 0…1 down (sets y for you)."),
                "zoom": prop_choice("A push-in.", &["in", "in_out", "out", "off"]),
                "zoom_from": prop_number("The scale it starts from (default the whole frame)."),
                "zoom_seconds": prop_number("How long each half of the move takes."),
                "zoom_start": prop_number("When the move starts, in seconds into the clip."),
                "zoom_smooth": prop_boolean("Eased at both ends (default true)."),
                "x_move": prop_choice("A move across.", &["in", "in_out", "out", "off"]),
                "x_from": prop_number("Where the move starts, −5…5."),
                "from_focus_x": prop_number("Or the point it starts framed on, 0…1."),
                "x_seconds": prop_number("How long the move takes."),
                "x_start": prop_number("When the move starts, in seconds into the clip."),
                "x_smooth": prop_boolean("Eased at both ends."),
                "y_move": prop_choice("A move down the frame.", &["in", "in_out", "out", "off"]),
                "y_from": prop_number("Where the move starts, −5…5."),
                "from_focus_y": prop_number("Or the point it starts framed on, 0…1."),
                "y_seconds": prop_number("How long the move takes."),
                "y_start": prop_number("When the move starts, in seconds into the clip."),
                "y_smooth": prop_boolean("Eased at both ends."),
                "reset": prop_boolean("Back to the whole frame, before anything else here."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "set_grade",
            "Color",
            "A look, exposure, contrast, saturation, temperature, tint and the three levels, on one or more picture clips. The grade is stored on the clip; this build's exporter does not bake it into the file yet.",
            json!({
                "clip_ids": prop_strings("The clips to grade."),
                "look": prop_string("\"none\", a look's name from list_looks, or a .cube file's path."),
                "look_intensity": prop_number("How strong the look is, 0…1."),
                "exposure": prop_number("−2…2."),
                "contrast": prop_number("−50…50."),
                "saturation": prop_number("−100…100."),
                "temperature": prop_number("−50…50, blue to orange."),
                "tint": prop_number("−50…50, green to magenta."),
                "shadows_level": prop_number("−100…100."),
                "midtones_level": prop_number("−100…100."),
                "highlights_level": prop_number("−100…100."),
                "enabled": prop_boolean("false turns the grade off without losing it."),
            }),
            &["clip_ids"],
            false,
        ),
        Tool::new(
            "set_audio",
            "Set level and fades",
            "A clip's level and fades, and — for the track it sits on — which track it ducks under and by how much.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "gain_db": prop_number("−60…12."),
                "fade_in": prop_number("Seconds of fade in."),
                "fade_out": prop_number("Seconds of fade out."),
                "duck_under": prop_string("A track to duck under, A1/V1…, or \"none\"."),
                "duck_db": prop_number("How far it ducks, −60…0 dB (default −12)."),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "set_transition",
            "Set transition",
            "A dissolve, dip to black or wipe into a clip, over the cut that ends where it starts. kind none takes it away.",
            json!({
                "clip_id": prop_string("The clip the transition comes into."),
                "kind": prop_choice("Which one.", &["dissolve", "dipToBlack", "wipe", "none"]),
                "duration": prop_number("Seconds (default 0.5)."),
            }),
            &["clip_id", "kind"],
            false,
        ),
        Tool::new(
            "set_marker",
            "Set marker",
            "A marker made — or one that is already there moved, renamed or recoloured.",
            json!({
                "marker_id": prop_string("The marker to change; leave out to make a new one."),
                "time": prop_number("Where, in seconds (needed for a new one)."),
                "name": prop_string("What to call it."),
                "color": prop_choice("Its colour.", &["white", "yellow", "green", "blue", "purple", "red"]),
            }),
            &[],
            false,
        ),
        Tool::new(
            "delete_markers",
            "Delete markers",
            "Markers taken off the ruler, by id or all of them.",
            json!({
                "marker_ids": prop_strings("The markers to remove."),
                "all": prop_boolean("Remove every marker."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "set_in_out",
            "Set in/out",
            "The range an export writes: an in point, an out point, both, or none.",
            json!({
                "in": prop_number("Start, in seconds."),
                "out": prop_number("End, in seconds."),
                "clear": prop_boolean("Forget the range."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "set_sequence",
            "Set sequence",
            "The sequence's frame size, frame rate and dynamic range, as §8.4 names the tool. Refused while the sequence is locked.",
            json!({
                "width": prop_integer("16…8192. Give it with height."),
                "height": prop_integer("16…8192."),
                "fps": prop_number("23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 100, 119.88 or 120."),
                "hdr": prop_boolean("true: HDR; false: SDR (Rec. 709)."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "save_project",
            "Save project",
            "Writes the project to its file now. Every change already saves itself; this says so, and says plainly when the session has no file to write.",
            json!({}),
            &[],
            false,
        ),
        Tool::new(
            "history",
            "Undo or redo",
            "Undo and redo as one tool, for clients that follow §8.4.",
            json!({ "action": prop_choice("Which way.", &["undo", "redo"]) }),
            &["action"],
            false,
        ),
        Tool::new(
            "playback",
            "Playback",
            "Play, pause or move the playhead. There is no viewer in this process: the clock is the state, and get_frame is how to see a time.",
            json!({
                "action": prop_choice("What to do.", &["play", "pause", "seek"]),
                "time": prop_number("Where to seek, in seconds."),
            }),
            &["action"],
            false,
        ),

        // The media itself. These read a file rather than the cut, so most of them do not change
        // the project at all — `download_media` and `note_media` are the two that do.
        Tool::new(
            "get_transcript",
            "Get transcript",
            "What is said in a clip or an asset's file, word by word, each word with its time in the file. The transcript kept beside the footage is used when there is one; otherwise the file is heard with faster-whisper and the result cached beside it.",
            json!({
                "asset_id": prop_string("A library item's id from list_assets."),
                "clip_id": prop_string("Or a clip's id, whose asset is the file heard."),
                "model": prop_string("A faster-whisper size — tiny, base, small, medium, large-v3 — or a converted model folder (default base)."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "set_captions",
            "Set captions",
            "The caption lane: whether it is hidden, the type size, how far down the frame it sits, whether the word being said lights up, the colours, and which clips it speaks for. remove takes the lane away.",
            json!({
                "clip_ids": prop_strings("The clips the lane speaks for. They are captioned, unless captioned says otherwise."),
                "captioned": prop_boolean("true to caption those clips, false to stop captioning them. Naming clips without this means true."),
                "hidden": prop_boolean("Hide the captions without taking them away."),
                "size": prop_number("Point size against a 1080-pixel frame, 28…140 (default 64)."),
                "position": prop_number("Where the caption's middle sits, 0.1…0.95 down the frame (default 0.78)."),
                "highlight": prop_boolean("Light the word being said."),
                "text_color": prop_string("Hex colour of the words that are not being said, like #FFFFFF."),
                "highlight_color": prop_string("Hex colour of the word being said."),
                "outline": prop_boolean("A dark edge around the letters, so they read over anything."),
                "outline_color": prop_string("Hex colour of that edge."),
                "remove": prop_boolean("Take the caption lane away entirely."),
            }),
            &[],
            false,
        ),
        Tool::new(
            "search_media",
            "Search media",
            "Finds library items by name or path, and/or by kind. Answers the matching assets with their ids, for the tools that need one.",
            json!({
                "query": prop_string("Words to look for in the name or the path; every one of them has to be there."),
                "kind": prop_choice("Only this kind of media.", &["video", "audio", "image"]),
                "limit": prop_integer("How many to answer at most (default 200)."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "look_at_media",
            "Look at media",
            "Pictures of one library file: one moment with time, several with times, or `frames` of them spread evenly across it. Each comes back as a PNG image block, with its time and size in the answer.",
            json!({
                "asset_id": prop_string("A library item's id from list_assets."),
                "clip_id": prop_string("Or a clip's id, whose asset is the file shown."),
                "time": prop_number("The moment in the file, in seconds (default 0)."),
                "times": prop_strings("Several moments in the file, in seconds (at most 12)."),
                "frames": prop_integer("That many moments spread across the file (at most 12), instead of time."),
                "size": prop_integer("The longest side of each picture, 64…2048 pixels (default 720)."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "analyze_media",
            "Analyze media",
            "What one file is, measured: kind, length, size in pixels, frame rate, whether it has sound, how many bytes it takes, and how many words are in its transcript when one has been made.",
            json!({
                "asset_id": prop_string("A library item's id from list_assets."),
                "clip_id": prop_string("Or a clip's id, whose asset is the file measured."),
                "path": prop_string("Or a file on disk, whether or not it is in the library."),
            }),
            &[],
            true,
        ),
        Tool::new(
            "note_media",
            "Note what's in media",
            "Remembers something about a file: what happens in it, what is worth cutting around. Notes are for this session only — they are not part of the project and are not written to the .room file — and list_media hands them back.",
            json!({
                "asset_id": prop_string("A library item's id from list_assets."),
                "notes": prop_strings("One note, or a list of them."),
                "time": prop_number("The moment in the file the notes are about, in seconds (default 0)."),
            }),
            &["asset_id", "notes"],
            false,
        ),
        Tool::new(
            "download_media",
            "Download media",
            "Fetches one file from an http:// or https:// link into the project's export folder with curl, probes it, and imports it into the library. A link is the only thing it takes: a file already on this machine is imported with import_media.",
            json!({
                "url": prop_string("An http:// or https:// link to one media file."),
                "name": prop_string("The name to save it under (default: the name in the link)."),
                "source_page": prop_string("The page the link came from, kept with the answer."),
                "licence": prop_string("The licence it is used under, kept with the answer."),
            }),
            &["url"],
            false,
        ),
        Tool::new(
            "set_effects",
            "Set effects",
            "Hue and saturation, levels, a mask, a chroma key and voice isolation on one clip. Only the groups given change anything, and `remove` inside a group takes that effect off the clip.",
            json!({
                "clip_id": prop_string("A clip's id."),
                "hue_saturation": json!({
                    "type": "object",
                    "description": "on, remove, range (master, reds, yellows, greens, cyans, blues, magentas), and hue (−180…180), saturation (−100…100), lightness (−100…100) for that band.",
                }),
                "levels": json!({
                    "type": "object",
                    "description": "on, remove, black and white (0…255), and midtones (a gamma; null clears it).",
                }),
                "mask": json!({
                    "type": "object",
                    "description": "on, remove, x, y, width and height as fractions of the frame, rotation (degrees), feather, corners (0…100), keep_outside, shadow (null clears it).",
                }),
                "green_screen": json!({
                    "type": "object",
                    "description": "on, remove, screen (green or blue), threshold and feather (0…100).",
                }),
                "voice_isolation": json!({
                    "type": "object",
                    "description": "on, remove, amount (0…100).",
                }),
            }),
            &["clip_id"],
            false,
        ),
        Tool::new(
            "auto_edit",
            "Auto edit",
            "Makes an edit from a request in words — \"trim the head 1 second\", \"fade in 0.5\", \"add a title\", \"slow it down 2\" — and answers the plan, what was understood, what was not, and each edit that landed or was skipped.",
            json!({
                "prompt": prop_string("What the cut should become, in words."),
            }),
            &["prompt"],
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session with one video asset, its clip on V1 and the linked sound on A1 — the shape a
    /// three-second import makes, and the shape `_build/media/demo.room` has.
    fn session_with_a_shot() -> EditorSession {
        let mut session = EditorSession::open(None).unwrap();
        let asset = MediaAsset {
            id: Uuid::new(),
            path: "C:/media/clip.mp4".to_owned(),
            relative_path: None,
            playable_path: None,
            name: "clip".to_owned(),
            kind: MediaKind::Video,
            duration: 3.0,
            width: 640,
            height: 360,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        };
        let id = asset.id;
        session.project.assets.push(asset);
        let placed = call(
            &mut session,
            "add_clip",
            &json!({ "asset_id": id.to_string(), "start": 0.0, "duration": 3.0 }),
        );
        assert!(placed.is_error.is_none(), "{}", placed.joined_text());
        session
    }

    fn body(result: &CallToolResult) -> Value {
        assert!(result.is_error.is_none(), "{}", result.joined_text());
        result
            .json_body()
            .unwrap_or_else(|| panic!("not JSON: {}", result.joined_text()))
    }

    #[test]
    fn project_info_describes_the_sequence_and_the_cut() {
        let mut session = session_with_a_shot();
        let info = body(&call(&mut session, "project_info", &json!({})));
        assert_eq!(info["sequence"]["width"], 1920);
        assert_eq!(info["sequence"]["fps"], 30.0);
        assert_eq!(info["sequence"]["duration"], 3.0);
        assert_eq!(info["tracks"][0]["track"], "V1");
        assert_eq!(info["clips"].as_array().unwrap().len(), 2);
        assert_eq!(info["clips"][0]["track"], "V1");
        assert_eq!(info["markers"], json!([]));
    }

    #[test]
    fn adding_a_clip_with_sound_makes_a_linked_pair() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let clips = clips["clips"].as_array().unwrap();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0]["track"], "V1");
        assert_eq!(clips[1]["track"], "A1");
        assert_eq!(clips[0]["link_id"], clips[1]["link_id"]);
        assert_eq!(clips[0]["start"], 0.0);
        assert_eq!(clips[0]["end"], 3.0);
    }

    #[test]
    fn a_move_takes_the_linked_sound_with_it() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        let moved = body(&call(
            &mut session,
            "move_clip",
            &json!({ "clip_id": video, "start": 1.5 }),
        ));
        for clip in moved["clips"].as_array().unwrap() {
            assert_eq!(clip["start"], 1.5);
        }
    }

    #[test]
    fn a_trim_moves_the_source_with_the_start_edge() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        let trimmed = body(&call(
            &mut session,
            "trim_clip",
            &json!({ "clip_id": video, "start": 0.5, "end": 2.0 }),
        ));
        let clip = &trimmed["clips"].as_array().unwrap()[0];
        assert_eq!(clip["start"], 0.5);
        assert_eq!(clip["duration"], 1.5);
        assert_eq!(clip["source_start"], 0.5);
        // A trim that would leave nothing is refused rather than silently clamped.
        let too_far = call(
            &mut session,
            "trim_clip",
            &json!({ "clip_id": video, "start": 2.95 }),
        );
        assert_eq!(too_far.is_error, Some(true));
    }

    #[test]
    fn a_split_leaves_two_halves_where_the_blade_was() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        let split = body(&call(
            &mut session,
            "split_clip",
            &json!({ "clip_id": video, "at": 1.0 }),
        ));
        assert_eq!(split["left"].as_array().unwrap().len(), 2);
        assert_eq!(split["right"].as_array().unwrap().len(), 2);
        assert_eq!(split["left"][0]["duration"], 1.0);
        assert_eq!(split["right"][0]["start"], 1.0);
        assert_eq!(body(&call(&mut session, "list_clips", &json!({})))["count"], 4);
    }

    #[test]
    fn deleting_closes_the_gap_only_when_rippling() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        // A second shot after the first, so there is a gap to close.
        let asset = session.project.assets[0].id;
        body(&call(
            &mut session,
            "add_clip",
            &json!({ "asset_id": asset.to_string(), "start": 5.0, "duration": 1.0 }),
        ));
        let deleted = call(&mut session, "delete_clips", &json!({ "clip_ids": [video] }));
        assert!(deleted.joined_text().contains("Deleted 2 clips."));
        let left = body(&call(&mut session, "list_clips", &json!({})));
        let starts: Vec<f64> = left["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|clip| clip["start"].as_f64().unwrap())
            .collect();
        assert!(starts.contains(&5.0), "no ripple: {starts:?}");
    }

    #[test]
    fn ripple_delete_removes_a_range_and_closes_it() {
        let mut session = session_with_a_shot();
        let before = session.project.duration();
        let answer = body(&call(
            &mut session,
            "ripple_delete",
            &json!({ "from": 0.0, "to": 1.0 }),
        ));
        assert_eq!(answer["removed"], 1.0);
        let after = session.project.duration();
        assert!((after - (before - 1.0)).abs() < 1e-9, "{before} → {after}");
    }

    #[test]
    fn clip_properties_set_the_level_and_the_speed() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let sound = clips["clips"][1]["id"].as_str().unwrap().to_owned();
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        let set = body(&call(
            &mut session,
            "set_clip_properties",
            &json!({ "clip_id": sound, "gain_db": -6.0, "fade_in": 0.25 }),
        ));
        assert_eq!(set["clips"][0]["gain_db"], -6.0);
        assert_eq!(set["clips"][0]["fade_in"], 0.25);
        let slower = body(&call(
            &mut session,
            "set_clip_properties",
            &json!({ "clip_id": video, "speed": 2.0 }),
        ));
        assert_eq!(slower["clips"][0]["speed"], 2.0);
        assert_eq!(slower["clips"][0]["duration"], 1.5);
        // A title's words on a picture clip is a refusal, not a silent no-op.
        let refused = call(
            &mut session,
            "set_clip_properties",
            &json!({ "clip_id": video, "text": "hello" }),
        );
        assert_eq!(refused.is_error, Some(true));
    }

    #[test]
    fn tracks_can_be_added_set_and_removed() {
        let mut session = session_with_a_shot();
        // The default project opens with V1, V2, A1 and A2, so the new video track is V3.
        assert!(call(&mut session, "add_track", &json!({ "kind": "video" }))
            .joined_text()
            .contains("Added V3"));
        let set = body(&call(
            &mut session,
            "set_track",
            &json!({ "track": "V3", "muted": true, "gain_db": -3.0 }),
        ));
        assert_eq!(set["muted"], true);
        assert_eq!(set["gain_db"], -3.0);
        assert!(call(&mut session, "remove_track", &json!({ "track": "V3" }))
            .joined_text()
            .contains("Removed V3"));
        assert!(call(&mut session, "remove_track", &json!({ "track": "V2" }))
            .joined_text()
            .contains("Removed V2"));
        // The last track of a kind stays: V1 is the only video track left.
        assert_eq!(
            call(&mut session, "remove_track", &json!({ "track": "V1" })).is_error,
            Some(true)
        );
    }

    #[test]
    fn the_sequence_is_refused_when_it_is_locked() {
        let mut session = session_with_a_shot();
        let set = body(&call(
            &mut session,
            "set_project_settings",
            &json!({ "width": 1080, "height": 1920, "fps": 60.0 }),
        ));
        assert_eq!(set["width"], 1080);
        assert_eq!(set["fps"], 60.0);
        session.project.settings_locked = true;
        let refused = call(
            &mut session,
            "set_project_settings",
            &json!({ "fps": 30.0 }),
        );
        assert_eq!(refused.is_error, Some(true));
        assert!(refused.joined_text().contains("locked"));
    }

    #[test]
    fn markers_come_and_go() {
        let mut session = session_with_a_shot();
        let added = body(&call(
            &mut session,
            "add_marker",
            &json!({ "time": 1.2, "name": "beat", "color": "green" }),
        ));
        assert_eq!(added["time"], 1.2);
        assert_eq!(added["color"], "green");
        assert_eq!(
            body(&call(&mut session, "list_markers", &json!({})))["markers"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(call(&mut session, "remove_marker", &json!({ "all": true }))
            .joined_text()
            .contains("0 markers left."));
    }

    #[test]
    fn undo_puts_back_exactly_one_tool_call() {
        let mut session = session_with_a_shot();
        let clips = body(&call(&mut session, "list_clips", &json!({})));
        let video = clips["clips"][0]["id"].as_str().unwrap().to_owned();
        let deleted = call(&mut session, "delete_clips", &json!({ "clip_ids": [video] }));
        assert!(deleted.joined_text().contains("Deleted 2 clips."));
        assert_eq!(session.project.clips.len(), 0);
        assert!(call(&mut session, "undo", &json!({})).joined_text().contains("2 clips"));
        assert_eq!(session.project.clips.len(), 2);
        assert!(call(&mut session, "redo", &json!({})).joined_text().contains("0 clips"));
        assert_eq!(call(&mut session, "undo", &json!({})).is_error, None);
    }

    #[test]
    fn a_name_that_is_not_a_tool_is_a_refusal_with_a_sentence() {
        let mut session = session_with_a_shot();
        let result = call(&mut session, "no_such_tool", &json!({}));
        assert_eq!(result.is_error, Some(true));
        assert!(result.joined_text().contains("No tool called no_such_tool"));
        // A tool that is there, called wrongly, blames the argument rather than the name.
        let bad = call(&mut session, "set_effects", &json!({ "clip_id": "x" }));
        assert_eq!(bad.is_error, Some(true));
        assert!(bad.joined_text().contains("isn't an id"), "{}", bad.joined_text());
    }

    #[test]
    fn the_table_has_every_tool_once() {
        let table = tool_table();
        let mut names: Vec<&str> = table.iter().map(|tool| tool.name.as_str()).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "a tool is listed twice");
        // The 44 §8 tools and the 14 this build answers under its own names: 58 names in all, and
        // every one of them is implemented — there is no list of tools that only say they are
        // missing any more.
        assert_eq!(count, 58);
        for name in [
            "get_transcript",
            "set_captions",
            "search_media",
            "look_at_media",
            "analyze_media",
            "note_media",
            "download_media",
            "set_effects",
            "auto_edit",
        ] {
            assert!(names.contains(&name), "{name} is missing from the table");
        }
        assert!(names.contains(&"project_info"));
        assert!(names.contains(&"save_project"));
        for tool in &table {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            assert!(!tool.description.is_empty(), "{}", tool.name);
        }

        // And every one of them answers. Called with no arguments, most of them refuse — but a
        // refusal names the argument it wanted, never the tool as missing, which is what an
        // unimplemented one used to say.
        let mut session = EditorSession::open(None).unwrap();
        for tool in &table {
            let said = call(&mut session, &tool.name, &json!({})).joined_text();
            assert!(
                !said.contains("No tool called"),
                "{} is listed but does not answer: {said}",
                tool.name
            );
        }
    }

    // ——— The tools added for §8.4, called the way a client calls them ———

    /// One tool call as a client sends it: JSON-RPC through `dispatch`, not the pipe.
    fn rpc(session: &mut EditorSession, name: &str, arguments: Value) -> Value {
        let line = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        })
        .to_string();
        let reply = crate::mcp::server::dispatch(session, &line).expect("every call is answered");
        let answer: Value = serde_json::from_str(&reply).expect("the answer is JSON");
        assert!(answer.get("error").is_none(), "a protocol error: {answer}");
        answer["result"].clone()
    }

    /// An answer that worked, read as the JSON document it holds.
    fn ok_json(session: &mut EditorSession, name: &str, args: Value) -> Value {
        let text = ok_text(session, name, args);
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name} answered no JSON ({error}): {text}"))
    }

    /// An answer that worked, as the sentence or document it holds.
    fn ok_text(session: &mut EditorSession, name: &str, args: Value) -> String {
        let result = rpc(session, name, args);
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        assert_ne!(result["isError"], json!(true), "{name} failed: {text}");
        text.to_owned()
    }

    /// The sentence a call that could not do the job answers with.
    fn refusal(session: &mut EditorSession, name: &str, args: Value) -> String {
        let result = rpc(session, name, args);
        assert_eq!(result["isError"], json!(true), "{name} was expected to fail: {result}");
        result["content"][0]["text"].as_str().unwrap_or_default().to_owned()
    }

    /// The id of the picture on V1, and of the sound on A1, in `session_with_a_shot`.
    fn picture_and_sound(session: &EditorSession) -> (String, String) {
        let clips = clip_rows(&session.project, session.project.clips.iter().map(|clip| clip.id).collect());
        let picture = clips
            .iter()
            .find(|row| row["track"] == "V1")
            .expect("a picture on V1");
        let sound = clips
            .iter()
            .find(|row| row["track"] == "A1")
            .expect("sound on A1");
        (
            picture["id"].as_str().unwrap().to_owned(),
            sound["id"].as_str().unwrap().to_owned(),
        )
    }

    #[test]
    fn get_project_answers_what_project_info_does() {
        let mut session = session_with_a_shot();
        let short = ok_json(&mut session, "project_info", json!({}));
        let named = ok_json(&mut session, "get_project", json!({}));
        assert_eq!(short["sequence"], named["sequence"]);
        assert_eq!(short["clips"], named["clips"]);
        assert_eq!(named["in_out"], json!({ "in": null, "out": null }));
    }

    #[test]
    fn list_media_has_the_folder_and_the_empty_analysis_fields() {
        let mut session = session_with_a_shot();
        let listed = ok_json(&mut session, "list_media", json!({}));
        let asset = &listed["assets"][0];
        assert_eq!(asset["name"], "clip");
        assert_eq!(asset["folder"], "media");
        assert_eq!(asset["shows"], json!([]));
        assert_eq!(asset["notes"], Value::Null);
        assert_eq!(asset["speech"], Value::Null);
        assert_eq!(asset["says"], Value::Null);
    }

    #[test]
    fn list_looks_names_the_built_in_looks() {
        let mut session = session_with_a_shot();
        let looks = ok_json(&mut session, "list_looks", json!({}));
        let names: Vec<&str> = looks.as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(names.len(), 8);
        assert!(names.contains(&"Mono"));
        assert!(names.contains(&"Teal and orange"));
    }

    #[test]
    fn get_frame_needs_a_picture_and_a_file() {
        let mut session = EditorSession::open(None).unwrap();
        assert!(refusal(&mut session, "get_frame", json!({})).contains("empty"));
        let mut session = session_with_a_shot();
        // Fixture's file is not on disk, so the frame cannot be decoded — and it says which file.
        let said = refusal(&mut session, "get_frame", json!({ "time": 1.0 }));
        assert!(said.contains("isn't where the project says"), "{said}");
        // Past the end of the cut there is nothing on screen.
        let said = refusal(&mut session, "get_frame", json!({ "time": 90.0 }));
        assert!(said.contains("Nothing is on screen"), "{said}");
    }

    #[test]
    fn a_title_can_be_added_and_styled() {
        let mut session = session_with_a_shot();
        let added = ok_json(&mut session, "add_title", json!({ "text": "Hello", "start": 0.5, "duration": 2.0 }));
        assert_eq!(added["added"]["track"], "V2");
        let title = added["added"]["id"].as_str().unwrap().to_owned();
        let styled = ok_json(
            &mut session,
            "set_title_style",
            json!({
                "clip_id": title,
                "size": 200.0,
                "color": "#FF0000",
                "bold": false,
                "outline": true,
                "outline_width": 10.0,
                "shadow": true,
                "shadow_opacity": 0.4,
            }),
        );
        assert_eq!(styled["clips"][0]["kind"], "text");
        assert_eq!(styled["clips"][0]["text"], "Hello");
        assert_eq!(styled["clips"][0]["style"]["size"], 200.0);
        assert_eq!(styled["clips"][0]["style"]["color"], "#FF0000");
        assert_eq!(styled["clips"][0]["style"]["bold"], false);
        assert_eq!(styled["clips"][0]["style"]["outline"]["width"], 10.0);
        assert_eq!(styled["clips"][0]["style"]["shadow"]["opacity"], 0.4);
        // A title needs words, and only a title takes a style.
        assert!(refusal(&mut session, "add_title", json!({ "text": "  " })).contains("needs some text"));
        let (picture, _) = picture_and_sound(&session);
        assert!(refusal(&mut session, "set_title_style", json!({ "clip_id": picture }))
            .contains("isn't a title"));
        assert!(refusal(
            &mut session,
            "add_title",
            json!({ "text": "x", "track": "A1" })
        )
        .contains("sound track"));
    }

    #[test]
    fn a_solid_is_a_block_of_colour_that_can_be_recoloured() {
        let mut session = session_with_a_shot();
        let added = ok_json(&mut session, "add_solid", json!({ "color": "#102030", "start": 5.0, "duration": 1.0 }));
        assert_eq!(added["clips"][0]["kind"], "solid");
        assert_eq!(added["clips"][0]["color"], "#102030");
        assert_eq!(added["clips"][0]["start"], 5.0);
        let solid = added["clips"][0]["id"].as_str().unwrap().to_owned();
        let painted = ok_json(&mut session, "set_solid_color", json!({ "clip_id": solid, "color": "#00FF00" }));
        assert_eq!(painted["clips"][0]["color"], "#00FF00");
        // A picture is graded, not filled, and the refusal says so.
        let (picture, _) = picture_and_sound(&session);
        assert!(refusal(&mut session, "set_solid_color", json!({ "clip_id": picture, "color": "#000000" }))
            .contains("isn't a solid"));
        // No colour is a refusal with the shape a colour has.
        assert!(refusal(&mut session, "set_solid_color", json!({ "clip_id": solid, "color": "green" }))
            .contains("hex colour"));
    }

    #[test]
    fn set_speed_keeps_the_footage_and_slides_the_track() {
        let mut session = session_with_a_shot();
        let (picture, sound) = picture_and_sound(&session);
        // A second shot butted up against the first, to see the track slide.
        let asset = session.project.assets[0].id.to_string();
        ok_json(&mut session, "add_clip", json!({ "asset_id": asset, "start": 3.0, "duration": 1.0 }));
        let faster = ok_json(&mut session, "set_speed", json!({ "clip_id": picture, "speed": 2.0 }));
        // The picture and the sound it is linked to both retime; three seconds of file play in 1.5.
        assert_eq!(faster["clips"].as_array().unwrap().len(), 2);
        for row in faster["clips"].as_array().unwrap() {
            assert_eq!(row["speed"], 2.0);
            assert_eq!(row["duration"], 1.5);
        }
        // What followed on the track slid over to stay butted up.
        let clips = ok_json(&mut session, "list_clips", json!({ "track": "V1" }));
        let starts: Vec<f64> = clips["clips"].as_array().unwrap().iter().map(|row| row["start"].as_f64().unwrap()).collect();
        assert_eq!(starts, vec![0.0, 1.5]);
        // The ends of the range are clamped rather than refused.
        let slow = ok_json(&mut session, "set_speed", json!({ "clip_id": picture, "speed": 0.0 }));
        assert_eq!(slow["clips"][0]["speed"], 0.05);
        let quick = ok_json(&mut session, "set_speed", json!({ "clip_id": picture, "speed": 1000.0 }));
        assert_eq!(quick["clips"][0]["speed"], 100.0);
        // Only things with a source have a speed.
        let solid = ok_json(&mut session, "add_solid", json!({ "start": 20.0, "duration": 1.0 }));
        let solid = solid["clips"][0]["id"].as_str().unwrap().to_owned();
        assert!(refusal(&mut session, "set_speed", json!({ "clip_id": solid, "speed": 2.0 }))
            .contains("only video and sound"));
        // The sound's own id works the same way.
        assert_eq!(ok_json(&mut session, "set_speed", json!({ "clip_id": sound, "speed": 1.0 }))["clips"][0]["speed"], 1.0);
    }

    #[test]
    fn a_speed_ramp_is_four_points_and_two_speeds() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        let ramped = ok_json(
            &mut session,
            "set_speed_ramp",
            json!({ "clip_id": picture, "speed": 1.0, "from": 0.5, "to": 2.5, "around": 0.5 }),
        );
        let row = &ramped["clips"][0];
        assert_eq!(row["ramp"]["start_speed"], 0.5);
        assert_eq!(row["ramp"]["end_speed"], 0.5);
        // Half speed at both ends makes the clip longer, with the same footage.
        assert!(row["duration"].as_f64().unwrap() > 3.0, "{row}");
        assert_eq!(row["speed"], 1.0);
        // The four points can be given outright.
        let points = ok_json(
            &mut session,
            "set_speed_ramp",
            json!({ "clip_id": picture, "speed": 1.0, "points": [0.0, 0.25, 0.75, 1.0], "around": 2.0 }),
        );
        assert_eq!(points["clips"][0]["ramp"]["start_speed"], 2.0);
        assert_eq!(points["clips"][0]["ramp"]["end_speed"], 2.0);
        // Removing the ramp puts the clip back to one speed.
        let plain = ok_json(&mut session, "set_speed_ramp", json!({ "clip_id": picture, "remove": true }));
        assert_eq!(plain["clips"][0]["ramp"], Value::Null);
        assert_eq!(plain["clips"][0]["duration"], 3.0);
        // A ramp with nothing to ramp on is refused.
        let nowhere = refusal(&mut session, "set_speed_ramp", json!({ "clip_id": picture, "speed": 1.0 }));
        assert!(nowhere.contains("Give from and/or to"), "{nowhere}");
        let outside = refusal(
            &mut session,
            "set_speed_ramp",
            json!({ "clip_id": picture, "speed": 1.0, "from": 0.0 }),
        );
        assert!(outside.contains("outside the clip"), "{outside}");
    }

    #[test]
    fn a_duplicate_brings_its_own_link_and_lands_after_the_original() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        let before = ok_json(&mut session, "list_clips", json!({}));
        let original_link = before["clips"][0]["link_id"].clone();
        let copy = ok_json(&mut session, "duplicate_clip", json!({ "clip_id": picture }));
        let rows = copy["clips"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["track"], "V1");
        assert_eq!(rows[1]["track"], "A1");
        assert_eq!(rows[0]["start"], 3.0);
        // The copy's picture and sound are linked to each other, not to the original's.
        assert_eq!(rows[0]["link_id"], rows[1]["link_id"]);
        assert_ne!(rows[0]["link_id"], original_link);
        assert_eq!(ok_json(&mut session, "list_clips", json!({}))["count"], 4);
        // A place can be asked for.
        let elsewhere = ok_json(&mut session, "duplicate_clip", json!({ "clip_id": picture, "start": 10.0 }));
        assert_eq!(elsewhere["clips"][0]["start"], 10.0);
    }

    #[test]
    fn a_freeze_frame_is_held_and_the_rest_of_the_track_moves_over() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        let frozen = ok_json(&mut session, "freeze_frame", json!({ "clip_id": picture, "at": 1.0, "seconds": 2.0 }));
        let row = &frozen["clips"][0];
        assert_eq!(row["freeze"], true);
        assert_eq!(row["start"], 1.0);
        assert_eq!(row["duration"], 2.0);
        assert_eq!(row["source_start"], 1.0);
        // The picture after the freeze starts where the freeze ends, without losing a frame.
        let clips = ok_json(&mut session, "list_clips", json!({ "track": "V1" }));
        let starts: Vec<f64> = clips["clips"].as_array().unwrap().iter().map(|row| row["start"].as_f64().unwrap()).collect();
        assert_eq!(starts, vec![0.0, 1.0, 3.0]);
        // Two seconds of held frame were put into a three-second clip, so the cut is five long.
        assert_eq!(session.project.duration(), 5.0);
        // Only a video clip can be frozen.
        let solid = ok_json(&mut session, "add_solid", json!({ "start": 20.0, "duration": 1.0 }));
        let solid = solid["clips"][0]["id"].as_str().unwrap().to_owned();
        assert!(refusal(&mut session, "freeze_frame", json!({ "clip_id": solid }))
            .contains("made from a video clip"));
        // And at has to be inside the clip.
        assert!(refusal(&mut session, "freeze_frame", json!({ "clip_id": picture, "at": 9.0 }))
            .contains("inside the clip"));
    }

    #[test]
    fn reversing_takes_the_source_from_the_other_end() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        // Trimmed first, so the source start has somewhere to move to.
        ok_json(&mut session, "trim_clip", json!({ "clip_id": picture, "start": 0.5, "end": 2.0 }));
        let reversed = ok_json(&mut session, "reverse_clip", json!({ "clip_id": picture }));
        for row in reversed["clips"].as_array().unwrap() {
            assert_eq!(row["reversed"], true);
            // 3 s file, playing 0.5…2.0: backwards that is 1.0…2.5.
            assert_eq!(row["source_start"], 1.0);
        }
        // Reversing again plays it forwards.
        let forwards = ok_json(&mut session, "reverse_clip", json!({ "clip_id": picture }));
        assert_eq!(forwards["clips"][0]["reversed"], false);
        assert_eq!(forwards["clips"][0]["source_start"], 0.5);
    }

    #[test]
    fn detaching_audio_breaks_the_link_then_makes_the_sound_again() {
        let mut session = session_with_a_shot();
        let (picture, sound) = picture_and_sound(&session);
        // A linked pair: detaching breaks the link, and each clip is free.
        let apart = ok_json(&mut session, "detach_audio", json!({ "clip_id": picture }));
        assert_eq!(apart["clips"].as_array().unwrap().len(), 2);
        for row in apart["clips"].as_array().unwrap() {
            assert_eq!(row["link_id"], Value::Null);
        }
        assert!(apart["note"].as_str().unwrap().contains("link is broken"));
        // With no sound beside it, detaching makes one from the file, sharing the picture's link.
        session.project.clips.retain(|clip| clip.id.to_string() != sound);
        let made = ok_json(&mut session, "detach_audio", json!({ "clip_id": picture }));
        let rows = made["clips"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let kind = rows[1]["kind"].as_str().unwrap();
        assert_eq!(kind, "audio");
        assert_eq!(rows[1]["track"], "A1");
        assert_eq!(rows[1]["start"], rows[0]["start"]);
        assert_eq!(rows[1]["source_start"], rows[0]["source_start"]);
        assert!(rows[0]["link_id"].as_str().is_some(), "the two should be linked");
        assert_eq!(rows[0]["link_id"], rows[1]["link_id"]);
        // Sound has nothing to detach.
        let sound = rows[1]["id"].as_str().unwrap().to_owned();
        assert!(refusal(&mut session, "detach_audio", json!({ "clip_id": sound }))
            .contains("is sound already"));
    }

    #[test]
    fn a_transform_places_the_picture_and_a_zoom_moves_it() {
        let mut session = session_with_a_shot();
        let (picture, sound) = picture_and_sound(&session);
        let placed = ok_json(&mut session, "set_transform", json!({ "clip_id": picture, "scale": 2.0, "x": 0.2, "y": -0.1 }));
        let transform = &placed["clips"][0]["transform"];
        assert_eq!(transform["scale"], 2.0);
        assert_eq!(transform["x"], 0.2);
        assert_eq!(transform["y"], -0.1);
        let zoomed = ok_json(&mut session, "set_transform", json!({ "clip_id": picture, "zoom": "in" }));
        assert_eq!(zoomed["clips"][0]["transform"]["zoom"]["mode"], "in");
        assert_eq!(zoomed["clips"][0]["transform"]["zoom"]["p1"], 0.0);
        assert_eq!(zoomed["clips"][0]["transform"]["scale"], 2.0);
        let moved = ok_json(&mut session, "set_transform", json!({ "clip_id": picture, "x_move": "out", "x_from": 0.3 }));
        assert_eq!(moved["clips"][0]["transform"]["x_move"]["mode"], "out");
        assert_eq!(moved["clips"][0]["transform"]["x_move"]["from"], 0.3);
        // reset puts the whole frame back.
        let reset = ok_json(&mut session, "set_transform", json!({ "clip_id": picture, "reset": true }));
        assert_eq!(reset["clips"][0]["transform"], Value::Null);
        // Sound has no picture to move, and a zoom is one of four things.
        assert!(refusal(&mut session, "set_transform", json!({ "clip_id": sound }))
            .contains("no picture to move"));
        assert!(refusal(&mut session, "set_transform", json!({ "clip_id": picture, "zoom": "around" }))
            .contains("zoom is in"));
    }

    #[test]
    fn a_grade_stores_a_look_and_its_adjustments() {
        let mut session = session_with_a_shot();
        let (picture, sound) = picture_and_sound(&session);
        let graded = ok_json(
            &mut session,
            "set_grade",
            json!({ "clip_ids": [picture], "look": "Mono", "exposure": 0.5, "contrast": 10.0 }),
        );
        let grade = &graded["clips"][0]["grade"];
        assert_eq!(grade["look"], "Mono");
        assert_eq!(grade["exposure"], 0.5);
        assert_eq!(grade["contrast"], 10.0);
        assert_eq!(grade["enabled"], true);
        assert_eq!(graded["baked"], false);
        // The look can be taken away and the adjustments kept.
        let plain = ok_json(&mut session, "set_grade", json!({ "clip_ids": [picture], "look": "none" }));
        assert_eq!(plain["clips"][0]["grade"]["look"], Value::Null);
        assert_eq!(plain["clips"][0]["grade"]["exposure"], 0.5);
        // A look that is not one of them is refused by name.
        assert!(refusal(&mut session, "set_grade", json!({ "clip_ids": [picture], "look": "Sunset" }))
            .contains("No look called Sunset"));
        // Sound has no colour, and a grade needs something to change.
        assert!(refusal(&mut session, "set_grade", json!({ "clip_ids": [sound], "exposure": 1.0 }))
            .contains("has no color"));
        assert!(refusal(&mut session, "set_grade", json!({ "clip_ids": [picture] }))
            .contains("Nothing to change"));
    }

    #[test]
    fn set_audio_sets_level_fades_and_ducking() {
        let mut session = session_with_a_shot();
        let (_, sound) = picture_and_sound(&session);
        let set = ok_json(
            &mut session,
            "set_audio",
            json!({ "clip_id": sound, "gain_db": -6.0, "fade_in": 0.25, "fade_out": 0.5 }),
        );
        assert_eq!(set["clips"][0]["gain_db"], -6.0);
        assert_eq!(set["clips"][0]["fade_in"], 0.25);
        assert_eq!(set["clips"][0]["fade_out"], 0.5);
        // Ducking is kept on the track the clip sits on.
        let ducked = ok_json(&mut session, "set_audio", json!({ "clip_id": sound, "duck_under": "A2", "duck_db": -9.0 }));
        assert_eq!(ducked["clips"][0]["duck_under"], "A2");
        assert_eq!(ducked["clips"][0]["duck_db"], -9.0);
        let cleared = ok_json(&mut session, "set_audio", json!({ "clip_id": sound, "duck_under": "none" }));
        assert_eq!(cleared["clips"][0]["duck_under"], Value::Null);
        // Out of range is refused, not clamped.
        assert!(refusal(&mut session, "set_audio", json!({ "clip_id": sound, "gain_db": 40.0 }))
            .contains("−60…12"));
        assert!(refusal(&mut session, "set_audio", json!({ "clip_id": sound, "duck_under": "A1" }))
            .contains("duck under itself"));
        assert!(refusal(&mut session, "set_audio", json!({ "clip_id": sound })).contains("Give gain_db"));
    }

    #[test]
    fn a_transition_goes_on_the_cut_it_follows() {
        let mut session = session_with_a_shot();
        let (_, _) = picture_and_sound(&session);
        let asset = session.project.assets[0].id.to_string();
        let second = ok_json(&mut session, "add_clip", json!({ "asset_id": asset, "start": 3.0, "duration": 1.0 }));
        let second = second["added"][0]["id"].as_str().unwrap().to_owned();
        let set = ok_json(
            &mut session,
            "set_transition",
            json!({ "clip_id": second, "kind": "dipToBlack", "duration": 0.75 }),
        );
        assert_eq!(set["clips"][0]["transition"]["kind"], "Dip to Black");
        assert_eq!(set["clips"][0]["transition"]["duration"], 0.75);
        let swept = ok_json(&mut session, "set_transition", json!({ "clip_id": second, "kind": "wipe" }));
        assert_eq!(swept["clips"][0]["transition"]["kind"], "Wipe");
        // A duration shorter than a frame is raised to one.
        assert_eq!(swept["clips"][0]["transition"]["duration"], 0.5);
        let gone = ok_json(&mut session, "set_transition", json!({ "clip_id": second, "kind": "none" }));
        assert_eq!(gone["clips"][0]["transition"], Value::Null);
        // The first clip on the track has nothing to come from.
        let (picture, _) = picture_and_sound(&session);
        assert!(refusal(&mut session, "set_transition", json!({ "clip_id": picture, "kind": "dissolve" }))
            .contains("nothing to transition from"));
        assert!(refusal(&mut session, "set_transition", json!({ "clip_id": second, "kind": "swipe" }))
            .contains("kind is dissolve"));
    }

    #[test]
    fn markers_can_be_made_changed_and_taken_off() {
        let mut session = session_with_a_shot();
        let added = ok_json(&mut session, "set_marker", json!({ "time": 1.0, "name": "intro", "color": "green" }));
        let id = added["id"].as_str().unwrap().to_owned();
        assert_eq!(added["name"], "intro");
        assert_eq!(added["color"], "green");
        // The same tool moves and renames it.
        let moved = ok_json(&mut session, "set_marker", json!({ "marker_id": id, "time": 2.5, "name": "verse" }));
        assert_eq!(moved["time"], 2.5);
        assert_eq!(moved["name"], "verse");
        assert_eq!(moved["color"], "green");
        // A second one, then one goes by id.
        ok_json(&mut session, "set_marker", json!({ "time": 3.0 }));
        let left = ok_text(&mut session, "delete_markers", json!({ "marker_ids": [id] }));
        assert!(left.contains("1 marker left"), "{left}");
        // And all of them, or a complaint about being told nothing.
        assert!(ok_text(&mut session, "delete_markers", json!({ "all": true })).contains("0 markers left"));
        assert!(refusal(&mut session, "delete_markers", json!({})).contains("marker_ids"));
        assert!(refusal(&mut session, "set_marker", json!({})).contains("time is needed"));
        assert!(refusal(&mut session, "set_marker", json!({ "time": 1.0, "color": "puce" })).contains("white"));
    }

    #[test]
    fn set_in_out_keeps_the_range_in_order() {
        let mut session = session_with_a_shot();
        let both = ok_json(&mut session, "set_in_out", json!({ "in": 0.5, "out": 2.0 }));
        assert_eq!(both["in"], 0.5);
        assert_eq!(both["out"], 2.0);
        // Moving the in point past the out point drops the out point rather than looping.
        let after = ok_json(&mut session, "set_in_out", json!({ "in": 2.5 }));
        assert_eq!(after["in"], 2.5);
        assert_eq!(after["out"], Value::Null);
        // An export of the range now writes the range.
        let cleared = ok_json(&mut session, "set_in_out", json!({ "clear": true }));
        assert_eq!(cleared["in"], Value::Null);
        assert!(refusal(&mut session, "set_in_out", json!({})).contains("clear: true"));
        assert!(refusal(&mut session, "set_in_out", json!({ "in": 2.0, "out": 1.0 }))
            .contains("after in"));
    }

    #[test]
    fn set_sequence_is_the_same_change_under_its_own_name() {
        let mut session = session_with_a_shot();
        let set = ok_json(&mut session, "set_sequence", json!({ "width": 1080, "height": 1920, "fps": 60.0, "hdr": true }));
        assert_eq!(set["width"], 1080);
        assert_eq!(set["height"], 1920);
        assert_eq!(set["fps"], 60.0);
        assert_eq!(set["hdr"], true);
        // Locked means locked, whatever the tool is called.
        session.project.settings_locked = true;
        assert!(refusal(&mut session, "set_sequence", json!({ "fps": 30.0 })).contains("locked"));
    }

    #[test]
    fn save_project_writes_the_file_or_says_there_is_none() {
        let mut fresh = EditorSession::open(None).unwrap();
        assert!(refusal(&mut fresh, "save_project", json!({})).contains("never been saved"));
        // With a file, it writes it and says where.
        let folder = std::env::temp_dir().join(format!("editroom-save-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("saved.room");
        let document = crate::model::SavedDocument::new(Project::default());
        std::fs::write(&path, document.to_json().unwrap()).unwrap();
        let mut session = EditorSession::open(Some(path.clone())).unwrap();
        let said = ok_text(&mut session, "save_project", json!({}));
        assert!(said.starts_with("Saved "), "{said}");
        assert!(path.is_file());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn history_undoes_and_redoes_as_one_tool() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        ok_text(&mut session, "delete_clips", json!({ "clip_ids": [picture] }));
        assert_eq!(session.project.clips.len(), 0);
        assert!(ok_text(&mut session, "history", json!({ "action": "undo" })).contains("2 clips"));
        assert_eq!(session.project.clips.len(), 2);
        assert!(ok_text(&mut session, "history", json!({ "action": "redo" })).contains("0 clips"));
        assert!(refusal(&mut session, "history", json!({ "action": "rewind" })).contains("undo or redo"));
        assert!(refusal(&mut session, "history", json!({})).contains("action is needed"));
    }

    #[test]
    fn playback_moves_the_playhead_without_a_window() {
        let mut session = session_with_a_shot();
        assert!(ok_text(&mut session, "playback", json!({ "action": "seek", "time": 1.5 }))
            .contains("Playhead at 1.500s, paused"));
        assert_eq!(ok_json(&mut session, "project_info", json!({}))["playhead"], 1.5);
        assert!(ok_text(&mut session, "playback", json!({ "action": "play" })).contains("playing"));
        assert!(ok_text(&mut session, "playback", json!({ "action": "pause" })).contains("paused"));
        // A seek is on the frame grid, as the timeline's is.
        ok_text(&mut session, "playback", json!({ "action": "seek", "time": 1.001 }));
        assert_eq!(session.clock.time(), 1.0);
        assert!(refusal(&mut session, "playback", json!({ "action": "rewind" })).contains("play, pause or seek"));
    }

    /// ffmpeg and ffprobe, for the one test that needs a real file to decode.
    fn have_ffmpeg() -> bool {
        ["ffmpeg", "ffprobe"].iter().all(|tool| {
            std::process::Command::new(tool)
                .arg("-version")
                .output()
                .map(|output| output.status.success())
                .unwrap_or(false)
        })
    }

    #[test]
    fn get_frame_writes_a_png_of_the_picture_on_screen() {
        if !have_ffmpeg() {
            eprintln!("get_frame: no ffmpeg here, so no frame to decode");
            return;
        }
        let folder = std::env::temp_dir().join(format!("editroom-frame-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let shot = folder.join("shot.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error", "-f", "lavfi", "-i", "color=c=red:s=160x90:d=1:r=10",
                "-pix_fmt", "yuv420p",
            ])
            .arg(&shot)
            .status()
            .expect("ffmpeg runs");
        assert!(made.success(), "ffmpeg did not write the shot");
        let mut session = EditorSession::open(None).unwrap();
        let imported = ok_json(&mut session, "import_media", json!({ "paths": [shot.to_string_lossy()] }));
        let asset = imported["imported"][0]["id"].as_str().unwrap().to_owned();
        ok_json(&mut session, "add_clip", json!({ "asset_id": asset, "start": 0.0, "duration": 0.5 }));

        let frame = ok_json(
            &mut session,
            "get_frame",
            json!({ "time": 0.2, "path": folder.join("frame.png").to_string_lossy() }),
        );
        assert_eq!(frame["time"], 0.2);
        assert_eq!(frame["width"], 160);
        assert_eq!(frame["height"], 90);
        let png = std::fs::read(frame["file"].as_str().unwrap()).expect("the PNG was written");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        // cpui reads it back at the size the answer claims.
        let bitmap = cpui::Bitmap::from_png(&png).expect("a readable PNG");
        assert_eq!(bitmap.size(), (160, 90));
        // The picture is handed back as an image block as well, for a client that shows one.
        let result = rpc(
            &mut session,
            "get_frame",
            json!({ "time": 0.2, "path": folder.join("frame-2.png").to_string_lossy() }),
        );
        assert_eq!(result["content"][1]["type"], "image");
        assert_eq!(result["content"][1]["mimeType"], "image/png");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn export_status_starts_empty() {
        let mut session = session_with_a_shot();
        let status = body(&call(&mut session, "export_status", &json!({})));
        assert_eq!(status["exports"], json!([]));
        assert!(status["note"].as_str().unwrap().contains("Nothing exported"));
    }

    #[test]
    fn a_missing_argument_is_a_refusal_with_a_sentence() {
        let mut session = session_with_a_shot();
        let result = call(&mut session, "add_clip", &json!({}));
        assert_eq!(result.is_error, Some(true));
        assert!(result.joined_text().contains("asset_id is needed"));
        let unknown = call(
            &mut session,
            "move_clip",
            &json!({ "clip_id": "not-a-uuid", "start": 1.0 }),
        );
        assert!(unknown.joined_text().contains("isn't an id"));
        let nowhere = call(&mut session, "add_track", &json!({ "kind": "data" }));
        assert!(nowhere.joined_text().contains("video or audio"));
    }

    // ——— The nine that read the media itself ———

    /// A folder of this test's own, so nothing it writes is left where the next run would find it.
    fn a_folder(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("editroom-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// The kind a file's extension says it is: a fixture is not probed, so nothing else would say.
    fn kind_of(file: &Path) -> MediaKind {
        match file
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_lowercase()
            .as_str()
        {
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "aiff" => MediaKind::Audio,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "tif" | "tiff" => MediaKind::Image,
            _ => MediaKind::Video,
        }
    }

    /// An asset for a file that is on disk, shelved without asking ffprobe: these tools read the
    /// file, and a test that only reads bytes does not need ffmpeg to be installed.
    fn shelved(session: &mut EditorSession, file: &Path) -> String {
        let asset = MediaAsset {
            id: Uuid::new(),
            path: file.display().to_string(),
            relative_path: None,
            playable_path: None,
            name: crate::engine::display_name(file),
            kind: kind_of(file),
            duration: 7.0,
            width: 640,
            height: 360,
            fps: 25.0,
            has_audio: true,
            bookmark: None,
        };
        let id = asset.id.to_string();
        session.project.assets.push(asset);
        id
    }

    /// A red 160×90 shot, made with ffmpeg, in a folder of its own.
    fn a_shot(folder: &Path) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let shot = folder.join("shot.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error", "-f", "lavfi", "-i", "color=c=red:s=160x90:d=1:r=10",
                "-pix_fmt", "yuv420p",
            ])
            .arg(&shot)
            .status()
            .expect("ffmpeg runs");
        assert!(made.success(), "ffmpeg did not write the shot");
        shot
    }

    /// A server on a loopback port that answers one request with `body` and then stops. A download
    /// test does not need the internet, only a link that is a link.
    fn serve_once(tail: &str, body: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 2048];
                let _ = stream.read(&mut request);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/{tail}")
    }

    #[test]
    fn get_transcript_answers_the_words_kept_beside_the_footage() {
        let folder = a_folder("transcript");
        let media = folder.join("talk.mp4");
        std::fs::write(&media, b"not really a video").unwrap();
        // The cache the transcriber leaves beside the media. Reading it needs no Python at all,
        // which is what makes this test runnable on a machine with no faster-whisper.
        std::fs::write(
            crate::engine::transcribe::cache_path(&media),
            r#"{"words":[{"start":0.0,"end":0.4,"text":"Hello"},{"start":0.4,"end":0.9,"text":"there"}],"language":"en"}"#,
        )
        .unwrap();
        let mut session = EditorSession::open(None).unwrap();
        let asset = shelved(&mut session, &media);
        ok_json(
            &mut session,
            "add_clip",
            json!({ "asset_id": asset.clone(), "start": 0.0, "duration": 1.0 }),
        );

        let heard = ok_json(&mut session, "get_transcript", json!({ "asset_id": asset }));
        assert_eq!(heard["language"], "en");
        assert_eq!(heard["count"], 2);
        assert_eq!(heard["words"][0]["text"], "Hello");
        assert_eq!(heard["words"][1]["start"], 0.4);
        assert_eq!(heard["text"], "Hello there");
        assert_eq!(heard["source"], "cache", "the cache was there, so nothing was heard again");
        assert_eq!(heard["cache"], crate::engine::transcribe::cache_path(&media).display().to_string());

        // Named by the clip that plays it, the same file answers the same words.
        let clip = session
            .project
            .clips
            .iter()
            .find(|clip| clip.kind == ClipKind::Video)
            .expect("the picture clip")
            .id
            .to_string();
        let by_clip = ok_json(&mut session, "get_transcript", json!({ "clip_id": clip }));
        assert_eq!(by_clip["words"], heard["words"]);

        // A title has no file behind it, and an asset whose file is gone says which.
        let title = ok_json(&mut session, "add_title", json!({ "text": "Hi" }));
        let title = title["added"]["id"].as_str().unwrap().to_owned();
        assert!(
            refusal(&mut session, "get_transcript", json!({ "clip_id": title }))
                .contains("has no file behind it")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn set_captions_sets_the_lane_and_the_clips_it_speaks_for() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        // A style with nothing captioned would be dropped by the model the moment it was saved,
        // so it is refused rather than pretended.
        let said = refusal(&mut session, "set_captions", json!({ "size": 90.0 }));
        assert!(said.contains("No clip is captioned yet"), "{said}");
        assert!(session.project.captions.is_none());

        // Naming the clip captions it, and the style goes with it in the same step.
        let set = ok_json(
            &mut session,
            "set_captions",
            json!({
                "clip_ids": [picture.clone()],
                "size": 90.0,
                "position": 0.6,
                "highlight": false,
                "text_color": "#FF0000",
                "outline": true,
                "outline_color": "#0000FF",
            }),
        );
        assert_eq!(set["captions"]["size"], 90.0);
        assert_eq!(set["captions"]["position"], 0.6);
        assert_eq!(set["captions"]["highlight"], false);
        assert_eq!(set["captions"]["text_color"], "#FF0000");
        assert_eq!(set["captions"]["outline_color"], "#0000FF");
        assert_eq!(set["count"], 1);
        assert_eq!(set["clip_ids"], json!([picture]));
        assert_eq!(ok_json(&mut session, "project_info", json!({}))["captions"]["size"], 90.0);

        // A style on its own now lands, because a clip is captioned.
        let restyled = ok_json(&mut session, "set_captions", json!({ "size": 40.0, "hidden": true }));
        assert_eq!(restyled["captions"]["size"], 40.0);
        assert_eq!(restyled["captions"]["hidden"], true);
        assert!(session.project.captions.unwrap().hidden);

        // remove takes the lane away and lets the clip stop being captioned.
        let removed = ok_json(
            &mut session,
            "set_captions",
            json!({ "remove": true, "clip_ids": [picture.clone()], "captioned": false }),
        );
        assert_eq!(removed["captions"], Value::Null);
        assert_eq!(removed["count"], 0);
        assert!(session.project.captions.is_none());

        // Every argument is checked, and a contradiction is a sentence.
        assert!(refusal(&mut session, "set_captions", json!({})).contains("Nothing to change"));
        assert!(refusal(&mut session, "set_captions", json!({ "remove": true, "size": 60.0 }))
            .contains("caption lane away"));
        assert!(refusal(&mut session, "set_captions", json!({ "captioned": false }))
            .contains("clip_ids is needed"));
        assert!(
            refusal(&mut session, "set_captions", json!({ "clip_ids": [picture], "text_color": "red" }))
                .contains("hex colour")
        );
    }

    #[test]
    fn search_media_finds_by_name_path_and_kind() {
        let mut session = session_with_a_shot();
        // The shot's asset is "clip", at C:/media/clip.mp4.
        let found = ok_json(&mut session, "search_media", json!({ "query": "clip" }));
        assert_eq!(found["count"], 1);
        assert_eq!(found["assets"][0]["name"], "clip");
        assert_eq!(found["library"], 1);
        // The path counts as well as the name, in either case.
        assert_eq!(ok_json(&mut session, "search_media", json!({ "query": "MEDIA" }))["count"], 1);
        assert_eq!(ok_json(&mut session, "search_media", json!({ "query": "nothing" }))["count"], 0);
        // A file of another kind is found by kind, and not by the other one's words.
        let song = shelved(&mut session, Path::new("C:/media/song.wav"));
        assert!(session.project.assets.iter().any(|asset| asset.id.to_string() == song));
        assert_eq!(ok_json(&mut session, "search_media", json!({ "kind": "audio" }))["count"], 1);
        assert_eq!(
            ok_json(&mut session, "search_media", json!({ "query": "song", "kind": "video" }))["count"],
            0
        );
        // Several words all have to be there.
        assert_eq!(ok_json(&mut session, "search_media", json!({ "query": "song wav" }))["count"], 1);
        assert_eq!(ok_json(&mut session, "search_media", json!({ "query": "song clip" }))["count"], 0);
        // No query at all is the whole library, and limit cuts it short.
        assert_eq!(ok_json(&mut session, "search_media", json!({}))["count"], 2);
        assert_eq!(ok_json(&mut session, "search_media", json!({ "limit": 1 }))["count"], 1);
        assert!(refusal(&mut session, "search_media", json!({ "kind": "text" }))
            .contains("video, audio or image"));
    }

    #[test]
    fn look_at_media_shows_a_picture_of_the_file_at_a_moment() {
        if !have_ffmpeg() {
            eprintln!("look_at_media: no ffmpeg here, so there is no frame to decode");
            return;
        }
        let folder = a_folder("look");
        let shot = a_shot(&folder);
        let mut session = EditorSession::open(None).unwrap();
        let asset = ok_json(&mut session, "import_media", json!({ "paths": [shot.to_string_lossy()] }));
        let asset = asset["imported"][0]["id"].as_str().unwrap().to_owned();

        let look = ok_json(
            &mut session,
            "look_at_media",
            json!({ "asset_id": asset.clone(), "time": 0.4, "size": 160 }),
        );
        assert_eq!(look["count"], 1);
        assert_eq!(look["frames"][0]["time"], 0.4);
        assert_eq!(look["frames"][0]["width"], 160);
        assert_eq!(look["frames"][0]["height"], 90);

        // The picture is an image block beside the JSON, the way get_frame's is.
        let result = rpc(&mut session, "look_at_media", json!({ "asset_id": asset.clone(), "time": 0.4 }));
        assert_eq!(result["content"][0]["type"], "text");
        assert_eq!(result["content"][1]["type"], "image");
        assert_eq!(result["content"][1]["mimeType"], "image/png");

        // Several moments in one answer, in order, and kept inside a one-second file.
        let many = ok_json(
            &mut session,
            "look_at_media",
            json!({ "asset_id": asset, "frames": 3, "size": 64 }),
        );
        assert_eq!(many["count"], 3);
        let times: Vec<f64> = many["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame["time"].as_f64().unwrap())
            .collect();
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]), "{times:?}");
        assert!(times[2] < 1.0, "{times:?}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn analyze_media_measures_one_file() {
        let mut session = session_with_a_shot();
        // The fixture's file is not on disk, and that is worth a sentence of its own.
        let missing = session.project.assets[0].id.to_string();
        assert!(refusal(&mut session, "analyze_media", json!({ "asset_id": missing }))
            .contains("isn't where the project says"));
        assert!(refusal(&mut session, "analyze_media", json!({ "path": "C:/nowhere/none.mp4" }))
            .contains("isn't a file"));
        if !have_ffmpeg() {
            eprintln!("analyze_media: no ffmpeg here, so there is nothing to measure");
            return;
        }
        let folder = a_folder("analyze");
        let shot = a_shot(&folder);
        let imported = ok_json(&mut session, "import_media", json!({ "paths": [shot.to_string_lossy()] }));
        let asset = imported["imported"][0]["id"].as_str().unwrap().to_owned();

        let measured = ok_json(&mut session, "analyze_media", json!({ "asset_id": asset.clone() }));
        assert_eq!(measured["kind"], "video");
        assert_eq!(measured["width"], 160);
        assert_eq!(measured["height"], 90);
        assert!(measured["duration"].as_f64().unwrap() > 0.5);
        assert!(measured["size_bytes"].as_u64().unwrap() > 0);
        // Nobody has heard it, so there is no word count to give.
        assert_eq!(measured["transcript"], Value::Null);

        // The same file by path, whether or not it is in the library.
        let by_path = ok_json(&mut session, "analyze_media", json!({ "path": shot.to_string_lossy() }));
        assert_eq!(by_path["kind"], "video");
        assert_eq!(by_path["size_bytes"], measured["size_bytes"]);
        assert_eq!(by_path["asset_id"], Value::Null);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn note_media_keeps_what_an_agent_saw_for_the_session() {
        let mut session = session_with_a_shot();
        let asset = session.project.assets[0].id.to_string();
        let noted = ok_json(
            &mut session,
            "note_media",
            json!({
                "asset_id": asset.clone(),
                "notes": ["a door slams at 2s", "the light changes at 5s"],
                "time": 2.0,
            }),
        );
        assert_eq!(noted["count"], 2);
        assert_eq!(noted["noted"][0]["time"], 2.0);
        assert_eq!(noted["notes"][1]["text"], "the light changes at 5s");
        // The answer has to say where the note went, or an agent thinks it saved it.
        assert!(noted["note"].as_str().unwrap().contains("session only"));

        // A second call adds to the first, and list_media hands the notes back.
        ok_json(
            &mut session,
            "note_media",
            json!({ "asset_id": asset.clone(), "notes": "the same door again" }),
        );
        let listed = ok_json(&mut session, "list_media", json!({}));
        assert_eq!(listed["assets"][0]["notes"].as_array().unwrap().len(), 3);
        assert_eq!(listed["assets"][0]["notes"][2]["time"], 0.0);
        // A note is not part of the cut: nothing was written and nothing was changed.
        assert!(session.path.is_none());
        assert!(session.project.captions.is_none());

        assert!(refusal(&mut session, "note_media", json!({ "asset_id": asset.clone() }))
            .contains("notes is needed"));
        assert!(refusal(
            &mut session,
            "note_media",
            json!({ "asset_id": "6F1D8C64-0000-4000-8000-000000000001", "notes": "x" })
        )
        .contains("No asset with id"));
    }

    #[test]
    fn download_media_takes_a_link_and_refuses_a_path() {
        let folder = a_folder("download");
        let mut session = session_with_a_shot();

        // A file that is already here is not a download: it is an import.
        for refused in ["file:///C:/media/clip.mp4", "C:\\media\\clip.mp4", "ftp://x/y.mp3"] {
            let said = refusal(&mut session, "download_media", json!({ "url": refused }));
            assert!(said.contains("http:// or https://"), "{refused}: {said}");
        }
        assert!(refusal(&mut session, "download_media", json!({})).contains("url is needed"));
        // A link with a space in it is refused before any program is started.
        assert!(
            refusal(&mut session, "download_media", json!({ "url": "http://127.0.0.1/a b.mp3" }))
                .contains("space")
        );

        // A real fetch from a server on this machine. The bytes are not media, so the answer says
        // the file arrived and ffprobe could not read it — which is the honest answer.
        session.project.export_dir = Some(folder.to_string_lossy().into_owned());
        let url = serve_once("song.mp3", b"not media at all".to_vec());
        let result = call(&mut session, "download_media", &json!({ "url": url }));
        assert_eq!(result.is_error, Some(true), "{}", result.joined_text());
        let said = result.joined_text();
        assert!(said.contains("ffprobe cannot read it as media"), "{said}");
        let landed = folder.join("song.mp3");
        assert!(landed.is_file(), "the file landed where the answer says: {said}");
        assert_eq!(std::fs::read(&landed).unwrap(), b"not media at all");
        // Nothing was added to the library, because nothing readable came down.
        assert_eq!(session.project.assets.len(), 1);

        if !have_ffmpeg() {
            eprintln!("download_media: no ffmpeg here, so nothing can be probed and imported");
            let _ = std::fs::remove_dir_all(&folder);
            return;
        }
        // The same way round with real media: fetched, probed, and in the library.
        let shot = a_shot(&folder);
        let bytes = std::fs::read(&shot).unwrap();
        let _ = std::fs::remove_file(&shot);
        let url = serve_once("shot.mp4", bytes);
        let fetched = ok_json(
            &mut session,
            "download_media",
            json!({ "url": url, "name": "coast", "licence": "CC0" }),
        );
        assert_eq!(fetched["probed"]["kind"], "video");
        assert_eq!(fetched["licence"], "CC0");
        assert_eq!(fetched["bytes"].as_u64().unwrap() > 0, true);
        assert_eq!(fetched["asset"]["name"], "coast");
        let saved = fetched["saved_to"].as_str().unwrap().to_owned();
        assert!(Path::new(&saved).is_file(), "{saved}");
        assert_eq!(session.project.assets.len(), 2);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn set_effects_sets_only_the_groups_it_is_given() {
        let mut session = session_with_a_shot();
        let (picture, sound) = picture_and_sound(&session);
        let set = ok_json(
            &mut session,
            "set_effects",
            json!({
                "clip_id": picture.clone(),
                "mask": { "x": 0.25, "width": 0.5, "corners": 40.0 },
                "green_screen": { "screen": "blue", "threshold": 60.0 },
            }),
        );
        let effects = &set["clips"][0]["effects"];
        assert_eq!(effects["mask"]["x"], 0.25);
        assert_eq!(effects["mask"]["width"], 0.5);
        assert_eq!(effects["mask"]["corners"], 40.0);
        assert_eq!(effects["mask"]["on"], true, "a mask made now starts on");
        assert_eq!(effects["green_screen"]["screen"], "blue");
        assert_eq!(effects["green_screen"]["threshold"], 60.0);
        assert_eq!(effects["green_screen"]["feather"], 10.0);
        // The groups nobody named are still nobody's.
        assert_eq!(effects["levels"], Value::Null);
        assert_eq!(effects["hue_saturation"], Value::Null);
        assert_eq!(effects["voice_isolation"], Value::Null);

        // A second call changes its own group and leaves the others exactly as they were.
        let hue = ok_json(
            &mut session,
            "set_effects",
            json!({
                "clip_id": picture.clone(),
                "hue_saturation": { "range": "reds", "saturation": 40.0, "hue": -20.0 },
            }),
        );
        let shifts = &hue["clips"][0]["effects"]["hue_saturation"]["shifts"];
        assert_eq!(shifts["reds"]["saturation"], 40.0);
        assert_eq!(shifts["reds"]["hue"], -20.0);
        assert_eq!(hue["clips"][0]["effects"]["mask"]["x"], 0.25);
        assert_eq!(hue["clips"][0]["effects"]["green_screen"]["on"], true);

        // Levels is the one the exporter draws.
        let levels = ok_json(
            &mut session,
            "set_effects",
            json!({ "clip_id": picture.clone(), "levels": { "black": 16.0, "white": 235.0 } }),
        );
        assert_eq!(levels["clips"][0]["effects"]["levels"]["black"], 16.0);
        assert!(levels["note"].as_str().unwrap().contains("Levels is drawn"));

        // remove takes one effect off and leaves its neighbours alone.
        let off = ok_json(
            &mut session,
            "set_effects",
            json!({ "clip_id": picture.clone(), "mask": { "remove": true } }),
        );
        assert_eq!(off["clips"][0]["effects"]["mask"], Value::Null);
        assert_eq!(off["clips"][0]["effects"]["green_screen"]["on"], true);

        // The effects are part of what a clip is, so list_clips shows them too.
        let listed = ok_json(&mut session, "list_clips", json!({}));
        let row = listed["clips"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == json!(picture))
            .expect("the picture clip");
        assert_eq!(row["effects"]["levels"]["black"], 16.0);

        // Sound has no picture to work on, and every argument is checked.
        assert!(refusal(&mut session, "set_effects", json!({ "clip_id": sound.clone(), "mask": {} }))
            .contains("is sound"));
        assert!(refusal(&mut session, "set_effects", json!({ "clip_id": picture.clone() }))
            .contains("Nothing to change"));
        assert!(refusal(
            &mut session,
            "set_effects",
            json!({ "clip_id": picture.clone(), "hue_saturation": { "range": "purple" } })
        )
        .contains("master, reds"));
        assert!(refusal(
            &mut session,
            "set_effects",
            json!({ "clip_id": picture, "green_screen": { "screen": "magenta" } })
        )
        .contains("green or blue"));
    }

    #[test]
    fn auto_edit_turns_a_request_into_edits() {
        let mut session = session_with_a_shot();
        let (picture, _) = picture_and_sound(&session);
        let made = ok_json(&mut session, "auto_edit", json!({ "prompt": "fade in 0.5" }));
        assert_eq!(made["plan"], json!(["Fade in"]));
        assert_eq!(made["done"].as_array().unwrap().len(), 1);
        assert_eq!(made["skipped"], json!([]));
        assert!(made["understood"].as_array().unwrap().iter().any(|line| line
            .as_str()
            .unwrap()
            .contains("fade in")));
        let clip = session.project.clip(Uuid::parse(&picture).unwrap()).unwrap();
        assert!((clip.fade_in - 0.5).abs() < 1e-9, "fade_in is {}", clip.fade_in);

        // A title lands on its own track, and the run is undoable like any other edit.
        let titled = ok_json(&mut session, "auto_edit", json!({ "prompt": "add a title saying \"The Coast\"" }));
        assert_eq!(titled["plan"], json!(["Add a title"]));
        assert_eq!(titled["done"].as_array().unwrap().len(), 1);
        assert!(session.project.clips.iter().any(|clip| clip.text.string == "The Coast"));
        assert_eq!(call(&mut session, "undo", &json!({})).is_error, None);
        assert!(!session.project.clips.iter().any(|clip| clip.text.string == "The Coast"));

        // A request that names nothing this build can do changes nothing, and says why.
        let nothing = ok_json(&mut session, "auto_edit", json!({ "prompt": "make it pop" }));
        assert_eq!(nothing["plan"], json!([]));
        assert_eq!(nothing["done"], json!([]));
        assert!(nothing["note"].as_str().unwrap().contains("Nothing in the request"));
        assert!(refusal(&mut session, "auto_edit", json!({})).contains("prompt is needed"));
        assert!(refusal(&mut session, "auto_edit", json!({ "prompt": "  " })).contains("prompt is empty"));
    }
}
