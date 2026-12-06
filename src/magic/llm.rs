//! Asking a language model to plan the edit.
//!
//! Editroom's Magic hands the request to Claude or ChatGPT and lets them drive the editor through
//! MCP tools (`Magic/MagicAgent.swift`). This is the same idea with one seam: the model is asked
//! for the same [`Edit`] list the local reader produces, so everything after the reply — applying,
//! undoing, playing back — is shared, and the app works with no model at all.
//!
//! Everything here is optional. With no `EDITROOM_LLM_URL` set, [`Config::from_env`] returns `None`
//! and the caller falls back to [`super::planner::plan`].

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::model::clip::TransitionKind;
use crate::model::project::Project;
use crate::model::id::Uuid;

use super::planner::{Edit, Plan};

/// Where the model lives, and what to call it.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// An OpenAI-compatible chat-completions endpoint, e.g. `https://api.openai.com/v1/chat/completions`.
    pub url: String,
    /// The bearer token. Never logged.
    pub key: String,
    pub model: String,
}

impl Config {
    /// Reads the three variables Magic needs. `None` when there is no endpoint, which is the
    /// normal case for the offline build.
    pub fn from_env() -> Option<Config> {
        let url = std::env::var("EDITROOM_LLM_URL").ok()?;
        if url.trim().is_empty() {
            return None;
        }
        Some(Config {
            url: url.trim().to_owned(),
            key: std::env::var("EDITROOM_LLM_KEY").unwrap_or_default(),
            model: std::env::var("EDITROOM_LLM_MODEL")
                .unwrap_or_else(|_| "gpt-4o-mini".to_owned()),
        })
    }

    /// Whether a key is set, which an OpenAI-style endpoint needs and a local one may not.
    pub fn has_key(&self) -> bool {
        !self.key.is_empty()
    }
}

/// What went wrong asking the model.
#[derive(Debug)]
pub enum LlmError {
    /// `curl` is not on the path, or could not be started.
    Unavailable(String),
    /// The endpoint answered with an error.
    Refused(String),
    /// The reply was not the JSON we asked for.
    Unreadable(String),
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Unavailable(why) => write!(f, "cannot reach the model: {why}"),
            LlmError::Refused(why) => write!(f, "the model refused: {why}"),
            LlmError::Unreadable(why) => write!(f, "the reply was not a plan: {why}"),
        }
    }
}

impl std::error::Error for LlmError {}

/// The instructions the model is given. It has to answer in the same shape the local reader does,
/// so a reply can be applied and undone like any other plan.
const SYSTEM: &str = r#"You are the editing brain of a video editor. You are given an edit and a request.
Answer with ONE json object and nothing else, in this shape:
{"edits":[{"kind":"...", "clip":"<clip id>", ...}], "understood":["..."], "ignored":["..."]}
The kinds and their fields:
  fade_in     {"clip":"id","seconds":0.5}
  fade_out    {"clip":"id","seconds":0.5}
  trim_head   {"clip":"id","at":1.5}          // timeline seconds
  trim_tail   {"clip":"id","at":8.0}
  move        {"clip":"id","by":2.0}          // seconds, negative is earlier
  remove      {"clips":["id", ...]}           // closes the gaps
  blade       {"clip":"id","at":3.0}
  set_speed   {"clip":"id","speed":2.0}
  gain        {"clip":"id","db":-6.0}
  title       {"text":"The Coast","at":0.5,"duration":2.0}
  transition  {"clip":"id","kind":"dissolve"|"dipToBlack"|"wipe","duration":0.5}
Use only clip ids from the edit. Put anything you could not do in "ignored". No prose."#;

/// Describes the project to the model: its sequence, its clips and their places.
pub fn describe(project: &Project) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "Sequence: {}x{} at {:.3} fps, {:.3}s long.\nTracks: ",
        project.width,
        project.height,
        project.fps,
        project.duration()
    ));
    let names: Vec<String> = project
        .video_tracks
        .iter()
        .enumerate()
        .map(|(index, _)| format!("V{}", index + 1))
        .chain(
            project
                .audio_tracks
                .iter()
                .enumerate()
                .map(|(index, _)| format!("A{}", index + 1)),
        )
        .collect();
    text.push_str(&names.join(", "));
    text.push_str("\nClips:\n");
    for clip in &project.clips {
        let track = project
            .video_tracks
            .iter()
            .position(|track| track.id == clip.track_id)
            .map(|index| format!("V{}", index + 1))
            .or_else(|| {
                project
                    .audio_tracks
                    .iter()
                    .position(|track| track.id == clip.track_id)
                    .map(|index| format!("A{}", index + 1))
            })
            .unwrap_or_else(|| "?".to_owned());
        let asset = clip
            .asset_id
            .and_then(|id| project.asset(id))
            .map(|asset| asset.name.as_str())
            .unwrap_or("-");
        text.push_str(&format!(
            "  {} {:.3}-{:.3}s {:?} \"{}\" speed {:.2}\n",
            clip.id,
            clip.start,
            clip.end(),
            clip.kind,
            asset,
            clip.speed
        ));
        let _ = track;
    }
    if !project.marker_list().is_empty() {
        let markers: Vec<String> = project
            .marker_list()
            .iter()
            .map(|marker| format!("{:.2}s {}", marker.time, marker.name))
            .collect();
        text.push_str(&format!("Markers: {}\n", markers.join(", ")));
    }
    text
}

/// Sends `request` to the model with the project's description, and returns its JSON reply.
pub fn complete(config: &Config, project: &Project, request: &str) -> Result<String, LlmError> {
    let body = json!({
        "model": config.model,
        "temperature": 0.0,
        "messages": [
            {"role": "system", "content": SYSTEM},
            {"role": "user", "content": format!("{}\nRequest: {}", describe(project), request)}
        ]
    });
    let body = serde_json::to_string(&body).map_err(|e| LlmError::Unreadable(e.to_string()))?;

    // `curl` rather than an HTTP crate: it is on every Windows since 10 and every Linux, and the
    // app already shells out to ffmpeg for everything else. The body goes in on stdin, so a long
    // plan never has to fit on a command line.
    let mut args: Vec<String> = vec![
        "-s".into(),
        "-S".into(),
        "--max-time".into(),
        "120".into(),
        "-X".into(),
        "POST".into(),
        config.url.clone(),
        "-H".into(),
        "Content-Type: application/json".into(),
    ];
    if config.has_key() {
        args.push("-H".into());
        args.push(format!("Authorization: Bearer {}", config.key));
    }
    args.push("-d".into());
    args.push("@-".into());

    let child = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| LlmError::Unavailable(error.to_string()))?;
    finish(child, body)
}

fn finish(mut child: std::process::Child, body: String) -> Result<String, LlmError> {
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|error| LlmError::Unavailable(error.to_string()))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| LlmError::Unavailable(error.to_string()))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(LlmError::Refused(why));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| LlmError::Unreadable(format!("{error}: {}", truncate(&text))))?;
    // OpenAI-style envelope, or a bare reply.
    let content = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| text.clone());
    // The reply is asked to be JSON only; be forgiving about a fenced code block.
    Ok(strip_fence(&content))
}

fn truncate(text: &str) -> String {
    text.chars().take(200).collect()
}

fn strip_fence(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.trim_start_matches("json").trim_start();
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim().to_owned();
        }
        return rest.trim().to_owned();
    }
    trimmed.to_owned()
}

/// Turns the model's reply into edits against `project`. Edits that name a clip the project does
/// not have are dropped and reported in `ignored`, never applied.
pub fn to_plan(reply: &str, project: &Project) -> Result<Plan, LlmError> {
    let value: Value = serde_json::from_str(reply)
        .map_err(|error| LlmError::Unreadable(format!("{error}: {}", truncate(reply))))?;
    let mut plan = Plan {
        edits: Vec::new(),
        understood: Vec::new(),
        ignored: Vec::new(),
    };
    if let Some(list) = value.get("understood").and_then(Value::as_array) {
        plan.understood
            .extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    if let Some(list) = value.get("ignored").and_then(Value::as_array) {
        plan.ignored
            .extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    let Some(edits) = value.get("edits").and_then(Value::as_array) else {
        return Ok(plan);
    };
    for entry in edits {
        match parse_edit(entry, project) {
            Ok(edit) => plan.edits.push(edit),
            Err(why) => plan.ignored.push(why),
        }
    }
    Ok(plan)
}

/// One entry of the reply's `edits` array.
fn parse_edit(entry: &Value, project: &Project) -> Result<Edit, String> {
    let kind = entry
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("an edit without a kind")?;
    let number = |field: &str| entry.get(field).and_then(Value::as_f64);
    let clip = |field: &str| -> Result<Uuid, String> {
        let text = entry
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{kind}: no clip"))?;
        let id = Uuid::parse(text).ok_or_else(|| format!("{kind}: {text} is not an id"))?;
        if project.clip(id).is_none() {
            return Err(format!("{kind}: the edit has no clip {id}"));
        }
        Ok(id)
    };

    match kind {
        "fade_in" => Ok(Edit::FadeIn {
            clip: clip("clip")?,
            seconds: number("seconds").unwrap_or(0.5),
        }),
        "fade_out" => Ok(Edit::FadeOut {
            clip: clip("clip")?,
            seconds: number("seconds").unwrap_or(0.5),
        }),
        "trim_head" => Ok(Edit::TrimHead {
            clip: clip("clip")?,
            at: number("at").ok_or("trim_head: no at")?,
        }),
        "trim_tail" => Ok(Edit::TrimTail {
            clip: clip("clip")?,
            at: number("at").ok_or("trim_tail: no at")?,
        }),
        "move" => Ok(Edit::Move {
            clip: clip("clip")?,
            by: number("by").ok_or("move: no by")?,
        }),
        "remove" => {
            let ids = entry
                .get("clips")
                .and_then(Value::as_array)
                .ok_or("remove: no clips")?;
            let mut clips = Vec::new();
            for id in ids {
                if let Some(id) = id.as_str().and_then(Uuid::parse) {
                    if project.clip(id).is_some() {
                        clips.push(id);
                    }
                }
            }
            if clips.is_empty() {
                return Err("remove: none of those clips exist".into());
            }
            Ok(Edit::Remove { clips })
        }
        "blade" => Ok(Edit::Blade {
            clip: clip("clip")?,
            at: number("at").ok_or("blade: no at")?,
        }),
        "set_speed" => Ok(Edit::SetSpeed {
            clip: clip("clip")?,
            speed: number("speed").ok_or("set_speed: no speed")?,
        }),
        "gain" => Ok(Edit::Gain {
            clip: clip("clip")?,
            db: number("db").ok_or("gain: no db")?,
        }),
        "title" => Ok(Edit::Title {
            text: entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("Title")
                .to_owned(),
            at: number("at").unwrap_or(0.5),
            duration: number("duration").unwrap_or(2.0),
        }),
        "transition" => {
            // The style is carried under its own key, because `kind` already says "transition".
            let style = entry
                .get("style")
                .or_else(|| entry.get("transition"))
                .and_then(Value::as_str)
                .unwrap_or("dissolve");
            let transition = match style {
                "dipToBlack" | "dip_to_black" | "dip-to-black" => TransitionKind::DipToBlack,
                "wipe" => TransitionKind::Wipe,
                _ => TransitionKind::Dissolve,
            };
            Ok(Edit::Transition {
                clip: clip("clip")?,
                kind: transition,
                duration: number("duration").unwrap_or(0.5),
            })
        }
        "grade" | "look" => Ok(Edit::Grade {
            clip: clip("clip")?,
            look: entry
                .get("look")
                .or_else(|| entry.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("Warm film")
                .to_owned(),
        }),
        other => Err(format!("{other} is not something this editor does")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::{Clip, ClipKind};

    fn project() -> (Project, Uuid) {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        let clip = Clip::new(track, ClipKind::Video, 0.0, 4.0);
        let id = clip.id;
        project.clips.push(clip);
        (project, id)
    }

    #[test]
    fn no_endpoint_means_no_model() {
        // The test process has no EDITROOM_LLM_URL unless the runner sets one.
        if std::env::var("EDITROOM_LLM_URL").is_err() {
            assert!(Config::from_env().is_none());
        }
    }

    #[test]
    fn a_reply_becomes_edits() {
        let (project, id) = project();
        let reply = format!(
            r#"{{"edits":[{{"kind":"fade_in","clip":"{id}","seconds":1.0}},
               {{"kind":"title","text":"The Coast","at":0.5,"duration":2.0}}],
               "understood":["a fade"],"ignored":[]}}"#
        );
        let plan = to_plan(&reply, &project).unwrap();
        assert_eq!(plan.edits.len(), 2);
        assert!(matches!(plan.edits[0], Edit::FadeIn { seconds, .. } if (seconds - 1.0).abs() < 1e-9));
        assert!(matches!(&plan.edits[1], Edit::Title { text, .. } if text == "The Coast"));
        assert_eq!(plan.understood, vec!["a fade".to_owned()]);
    }

    #[test]
    fn an_edit_naming_a_clip_that_is_gone_is_dropped() {
        let (project, _) = project();
        let reply = format!(
            r#"{{"edits":[{{"kind":"fade_in","clip":"{}","seconds":1.0}}]}}"#,
            Uuid::new()
        );
        let plan = to_plan(&reply, &project).unwrap();
        assert!(plan.edits.is_empty());
        assert_eq!(plan.ignored.len(), 1);
    }

    #[test]
    fn an_unknown_kind_is_reported() {
        let (project, id) = project();
        let reply = format!(r#"{{"edits":[{{"kind":"explode","clip":"{id}"}}]}}"#);
        let plan = to_plan(&reply, &project).unwrap();
        assert!(plan.edits.is_empty());
        assert!(plan.ignored[0].contains("explode"));
    }

    #[test]
    fn a_fenced_reply_is_unwrapped() {
        assert_eq!(strip_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_fence("```\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_fence("{\"a\":1}"), "{\"a\":1}");
    }

    #[test]
    fn the_description_names_the_clips_the_model_may_use() {
        let (project, id) = project();
        let text = describe(&project);
        assert!(text.contains(&id.to_string()));
        assert!(text.contains("Sequence: 1920x1080"));
        assert!(text.contains("Clips:"));
    }
}
