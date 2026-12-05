//! The tools an agent gets, and what each of them does to the cut.
//!
//! This is the Windows build's tool table (`docs/spec-engine.md` §8.4). The macOS app's 44 tools are
//! all listed here, but only the ones that map onto something this build can already do are
//! implemented: reading the project, cutting (place, move, trim, split, delete, ripple), tracks,
//! clip properties, markers, the sequence, media import and probing, export, and undo. Every other
//! §8 tool is answered with a plain "not implemented in the Windows build yet", naming the tool
//! that covers it here where there is one — never with a made-up success.
//!
//! The tools take the same arguments the macOS ones do. Where the design left both spellings in the
//! air, both are accepted: `gain_db` and `gainDB`, `clip_id` and `clipId`, `fade_in` and `fadeIn`.
//! Answers are a JSON document in a `text` block, with the keys §8 lists.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::engine;
use crate::mcp::protocol::{
    prop_boolean, prop_choice, prop_integer, prop_number, prop_string, prop_strings, CallToolResult,
    Tool,
};
use crate::model::{
    edit, file, Clip, ClipKind, History, Marker, MarkerTint, MediaAsset, MediaKind, Project, Rgba,
    Seconds, Track, TrackKind, Uuid,
};

/// The `initialize` answer's `instructions`: what an agent needs to know before its first call.
/// (`MCPTools.swift:13`, shortened to what this build can honour.)
pub const INSTRUCTIONS: &str = "\
Editroom is a video editor. Times are in seconds. Video tracks are V1, V2, … (V1 is the bottom; \
higher tracks cover lower ones) and audio tracks are A1, A2, …. A video with sound is placed as a \
linked pair: moving, trimming or deleting either moves both. Placing, moving or trimming a clip over \
another on the same track overwrites what's underneath, as on the timeline. Start with project_info \
and list_assets; export writes the cut to a file with ffmpeg. Every change is saved to the project \
file at once and can be undone with undo. Sounds that go wrong come back as isError with a sentence \
to act on; tools that this build has not ported yet say so plainly.";

/// What the session says when a tool is in §8 but not in this build.
const NOT_PORTED: &str = "not implemented in the Windows build yet";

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
    /// What the project is called, taken from its file name.
    pub name: String,
    /// Where the playhead is. Nothing plays here, but a seek is remembered for `project_info`.
    pub playhead: Seconds,
    /// The last export's answer, which `export_status` reports.
    pub last_export: Option<Value>,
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
                Ok(EditorSession {
                    project: document.project,
                    history: History::new(),
                    path: Some(path),
                    name,
                    playhead: 0.0,
                    last_export: None,
                })
            }
            None => {
                eprintln!("editroom mcp: an empty project (no file to write to)");
                Ok(EditorSession {
                    project: Project::default(),
                    history: History::new(),
                    path: None,
                    name: "Untitled".to_owned(),
                    playhead: 0.0,
                    last_export: None,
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
}

/// Runs `step` as one undoable change and writes the project back. Every edit in this module goes
/// through here, which is what makes `undo` put exactly one tool call back.
fn change<R>(session: &mut EditorSession, step: impl FnOnce(&mut Project) -> R) -> Result<R, String> {
    let result = session.history.mutate(&mut session.project, step);
    session.save()?;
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
        "project_info" => Ok(CallToolResult::json(&project_json(session))),
        "list_tracks" => Ok(CallToolResult::json(&json!({ "tracks": track_rows(&session.project) }))),
        "list_clips" => list_clips(session, args),
        "list_assets" => Ok(CallToolResult::json(
            &json!({ "assets": asset_rows(&session.project) }),
        )),
        "list_markers" => Ok(CallToolResult::json(
            &json!({ "markers": marker_rows(&session.project) }),
        )),
        "export_status" => Ok(CallToolResult::json(&export_status(session))),

        // The cut.
        "add_clip" => add_clip(session, args),
        "move_clip" => move_clip(session, args),
        "trim_clip" => trim_clip(session, args),
        "split_clip" => split_clip(session, args),
        "delete_clips" => delete_clips(session, args),
        "ripple_delete" => ripple_delete(session, args),
        "set_clip_properties" => set_clip_properties(session, args),

        // Tracks and the sequence.
        "add_track" => add_track(session, args),
        "remove_track" => remove_track(session, args),
        "set_track" => set_track(session, args),
        "set_project_settings" => set_project_settings(session, args),

        // Markers.
        "add_marker" => add_marker(session, args),
        "remove_marker" => remove_marker(session, args),

        // Media.
        "import_media" => import_media(session, args),
        "probe_media" => probe_media(session, args),

        // Out, and back.
        "export" => export(session, args),
        "undo" => history_step(session, false),
        "redo" => history_step(session, true),

        other => Err(unknown_tool(other)),
    }
}

/// A name that is not in the table at all is a different mistake from a §8 tool this build has not
/// ported, and says so.
fn unknown_tool(name: &str) -> String {
    if UNPORTED.iter().any(|(known, ..)| *known == name) {
        not_ported(name)
    } else {
        format!("No tool called {name}.")
    }
}

/// The sentence a §8 tool that this build has not ported answers with.
fn not_ported(name: &str) -> String {
    let instead = match name {
        "get_project" => Some("project_info"),
        "list_media" => Some("list_assets"),
        "set_sequence" => Some("set_project_settings"),
        "history" => Some("undo and redo"),
        "set_marker" => Some("add_marker"),
        "delete_markers" => Some("remove_marker"),
        "set_speed" | "set_audio" => Some("set_clip_properties"),
        _ => None,
    };
    match instead {
        Some(instead) => format!("{name} is {NOT_PORTED}; use `{instead}`."),
        None => format!("{name} is {NOT_PORTED}."),
    }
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
        "playhead": round3(session.playhead),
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
    for (index, track) in project.video_tracks.iter().enumerate() {
        rows.push(json!({
            "track": format!("V{}", index + 1),
            "kind": "video",
            "hidden": track.hidden,
            "muted": track.muted,
            "solo": track.solo,
            "locked": track.locked,
            "gain_db": round3(track.gain_db),
            "clips": count(track.id),
        }));
    }
    for (index, track) in project.audio_tracks.iter().enumerate() {
        rows.push(json!({
            "track": format!("A{}", index + 1),
            "kind": "audio",
            "hidden": track.hidden,
            "muted": track.muted,
            "solo": track.solo,
            "locked": track.locked,
            "gain_db": round3(track.gain_db),
            "clips": count(track.id),
        }));
    }
    rows
}

fn clip_json(project: &Project, clip: &Clip) -> Value {
    let asset = clip.asset_id.and_then(|id| project.asset(id));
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
        "graded": clip.grade.is_some(),
        "transition": clip.transition_in.map(|transition| json!({
            "kind": transition.kind.label(),
            "duration": round3(transition.duration),
        })),
        "locked": project.is_locked(clip.track_id),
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

fn marker_rows(project: &Project) -> Vec<Value> {
    project
        .marker_list()
        .iter()
        .map(|marker| {
            json!({
                "id": marker.id.to_string(),
                "time": round3(marker.time),
                "name": marker.name,
                "color": tint_name(marker.tint),
            })
        })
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

/// `set_project_settings`: the sequence's size, rate and dynamic range. Refused while the sequence
/// is locked, which is the app's own rule (`settingsLocked`).
fn set_project_settings(
    session: &mut EditorSession,
    args: &Value,
) -> Result<CallToolResult, String> {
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
    Ok(CallToolResult::json(&row))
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
    session.save()?;
    let clips = session.project.clips.len();
    Ok(CallToolResult::text(format!(
        "Done. {clips} clip{} on the timeline.",
        if clips == 1 { "" } else { "s" }
    )))
}

// ---------------------------------------------------------------------------------------------
// The table

/// Every tool this build lists: the ones it implements, then the §8 tools it has not ported — which
/// are listed, and answer plainly that they are not there, rather than being invisible to an agent
/// that goes looking for them.
pub fn tool_table() -> Vec<Tool> {
    let mut tools = implemented_tools();
    tools.extend(unported_tools());
    tools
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
    ]
}

/// The §8 tools this build has not ported: name, title, the first sentence of the macOS
/// description, and whether the macOS one only reads.
const UNPORTED: [(&str, &str, &str, bool); 34] = [
    ("get_project", "Get project", "The sequence, tracks and every clip, as the macOS build returns them.", true),
    ("list_media", "List media", "The library with the notes and speech analysis the macOS app adds.", true),
    ("analyze_media", "Analyze media", "Best moments of a shot, or the beats of a song.", true),
    ("get_transcript", "Get transcript", "What is said in a clip, heard on the machine.", true),
    ("look_at_media", "Look at media", "Frames from across a clip, as a contact sheet.", true),
    ("get_frame", "Get frame", "A picture of the cut at a time.", true),
    ("list_looks", "List looks", "The built-in colour looks.", true),
    ("search_media", "Search media", "Finds shots by what they show or what is said.", true),
    ("download_media", "Download media", "Downloads one music file from a link.", false),
    ("note_media", "Note what's in media", "Saves what an agent saw in a clip.", false),
    ("add_title", "Add title", "Adds a typed title.", false),
    ("set_speed", "Set speed", "Speeds a clip up or slows it down.", false),
    ("set_speed_ramp", "Set speed ramp", "A speed ramp inside a clip.", false),
    ("set_captions", "Set captions", "Captions from what is said.", false),
    ("duplicate_clip", "Duplicate clip", "A copy of a clip, placed where asked.", false),
    ("freeze_frame", "Freeze frame", "Holds one frame for a few seconds.", false),
    ("reverse_clip", "Reverse clip", "Plays a clip backwards.", false),
    ("detach_audio", "Detach audio", "Gives a video's sound its own clip.", false),
    ("set_grade", "Color", "The colour wheels, exposure and looks.", false),
    ("set_audio", "Set level and fades", "A clip's level and fades, as the macOS build sets them.", false),
    ("set_transition", "Set transition", "A dissolve, dip or wipe into a clip.", false),
    ("set_effects", "Set effects", "Hue and saturation, levels, a mask, a chroma key, voice isolation.", false),
    ("set_transform", "Set transform", "Scale, position and a moving push-in.", false),
    ("set_title_style", "Set title style", "A title's font, size, colour, outline and shadow.", false),
    ("add_solid", "Add solid", "A block of colour on the timeline.", false),
    ("set_solid_color", "Set solid colour", "The fill of a solid clip.", false),
    ("set_sequence", "Set sequence", "The frame size, rate and dynamic range, as the macOS build sets them.", false),
    ("set_marker", "Set marker", "A marker, changed after it was made.", false),
    ("delete_markers", "Delete markers", "Markers taken off the ruler.", false),
    ("set_in_out", "Set in/out", "The range an export writes.", false),
    ("playback", "Playback", "Play, pause or move the playhead.", false),
    ("history", "Undo or redo", "Undo and redo, as one tool.", false),
    ("auto_edit", "Auto edit", "Builds a whole cut from the library on its own.", false),
    ("save_project", "Save project", "Saves the project to its file.", false),
];

/// The §8 tools this build has not ported. They are listed so an agent that looks for one is told
/// plainly, instead of guessing why it is missing.
fn unported_tools() -> Vec<Tool> {
    UNPORTED
        .iter()
        .map(|(name, title, description, read_only)| {
            Tool::new(
                name,
                title,
                &format!("{description} {NOT_PORTED}."),
                json!({}),
                &[],
                *read_only,
            )
        })
        .collect()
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
    fn a_tool_that_is_not_ported_says_so_plainly() {
        let mut session = session_with_a_shot();
        let result = call(&mut session, "set_grade", &json!({ "clip_ids": [] }));
        assert_eq!(result.is_error, Some(true));
        assert!(result.joined_text().contains(NOT_PORTED));
        // Where this build has the same thing under another name, the answer says which.
        let project = call(&mut session, "get_project", &json!({}));
        assert!(project.joined_text().contains("project_info"));
        // And an unknown name is the same refusal, not a panic.
        assert_eq!(call(&mut session, "no_such_tool", &json!({})).is_error, Some(true));
    }

    #[test]
    fn the_table_has_every_tool_once() {
        let table = tool_table();
        let mut names: Vec<&str> = table.iter().map(|tool| tool.name.as_str()).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count, "a tool is listed twice");
        // The 24 this build implements, and the 34 it does not: the macOS list is 44 tools, ten of
        // which are implemented here under the same name.
        assert!(count >= 24 + 34);
        assert!(names.contains(&"project_info"));
        assert!(names.contains(&"save_project"));
        for tool in &table {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
            assert!(!tool.description.is_empty(), "{}", tool.name);
        }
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
}
