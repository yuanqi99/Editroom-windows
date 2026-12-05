//! Reading a request into edits.
//!
//! The grammar is the one people actually type at an editor — "cut to the beat", "add a title",
//! "slow this down", "fade in" — matched against the project so the edits can name real clips.
//! Editroom's AI does this with a language model and the MCP tools; this does it with rules, which
//! is what its Local option falls back to when the on-device model is unavailable
//! (`Magic/LocalBrain.swift`).

use crate::model::clip::TransitionKind;
use crate::model::edit::clips_on;
use crate::model::project::Project;
use crate::model::id::Uuid;

/// One thing to do to the edit. The list is what Magic plays back on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Take a named moment out: everything before `at` goes.
    TrimHead { clip: Uuid, at: f64 },
    /// Cut everything after `at`.
    TrimTail { clip: Uuid, at: f64 },
    /// Slide a clip along its track.
    Move { clip: Uuid, by: f64 },
    /// Take clips out, closing the gaps.
    Remove { clips: Vec<Uuid> },
    /// Split at a timeline second.
    Blade { clip: Uuid, at: f64 },
    /// Play a clip faster or slower.
    SetSpeed { clip: Uuid, speed: f64 },
    /// Trim the level, in dB.
    Gain { clip: Uuid, db: f64 },
    FadeIn { clip: Uuid, seconds: f64 },
    FadeOut { clip: Uuid, seconds: f64 },
    /// Put a title on the top video track.
    Title { text: String, at: f64, duration: f64 },
    /// Fade one clip into the next.
    Transition {
        clip: Uuid,
        kind: TransitionKind,
        duration: f64,
    },
}

impl Edit {
    /// What the request reader calls this edit, for the plan the panel shows.
    pub fn label(&self) -> &'static str {
        match self {
            Edit::TrimHead { .. } => "Trim the head",
            Edit::TrimTail { .. } => "Trim the tail",
            Edit::Move { .. } => "Move",
            Edit::Remove { .. } => "Remove",
            Edit::Blade { .. } => "Blade",
            Edit::SetSpeed { .. } => "Change the speed",
            Edit::Gain { .. } => "Change the level",
            Edit::FadeIn { .. } => "Fade in",
            Edit::FadeOut { .. } => "Fade out",
            Edit::Title { .. } => "Add a title",
            Edit::Transition { .. } => "Add a transition",
        }
    }
}

/// What a request turned into, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub edits: Vec<Edit>,
    /// The parts of the request that were understood, in the request's own words.
    pub understood: Vec<String>,
    /// The parts that were not.
    pub ignored: Vec<String>,
}

/// Reads `request` against `project`.
pub fn plan(request: &str, project: &Project) -> Plan {
    let mut plan = Plan {
        edits: Vec::new(),
        understood: Vec::new(),
        ignored: Vec::new(),
    };
    let text = request.to_lowercase();
    let words: Vec<&str> = request.split_whitespace().collect();
    let duration = project.duration();

    // The clips a bare request acts on: everything on the bottom video track, in order.
    let bottom = project.video_tracks.first().map(|track| track.id);
    let pictures: Vec<Uuid> = bottom
        .map(|track| {
            clips_on(project, track)
                .into_iter()
                .map(|clip| clip.id)
                .collect()
        })
        .unwrap_or_default();
    let first = pictures.first().copied();
    let last = pictures.last().copied();

    // Fades: "fade in", "fade out", "fade to black between the shots".
    if text.contains("fade in") || text.contains("fade-in") {
        let seconds = seconds_after(&text, "fade in").unwrap_or(0.5);
        for clip in pictures.iter().take(1) {
            plan.edits.push(Edit::FadeIn {
                clip: *clip,
                seconds,
            });
        }
        plan.understood.push("fade in".into());
    }
    if text.contains("fade out") || text.contains("fade-out") {
        let seconds = seconds_after(&text, "fade out").unwrap_or(0.5);
        if let Some(clip) = last {
            plan.edits.push(Edit::FadeOut { clip, seconds });
        }
        plan.understood.push("fade out".into());
    }
    if text.contains("fade to black") || text.contains("dissolve") || text.contains("crossfade") {
        let seconds = seconds_after(&text, "dissolve").unwrap_or(0.5);
        // Every cut gets one, except the first clip which has nothing before it.
        for clip in pictures.iter().skip(1) {
            plan.edits.push(Edit::Transition {
                clip: *clip,
                kind: if text.contains("black") {
                    TransitionKind::DipToBlack
                } else {
                    TransitionKind::Dissolve
                },
                duration: seconds,
            });
        }
        plan.understood.push("a transition at each cut".into());
    }

    // Speed: "slow motion", "speed up", "2x", "half speed".
    if text.contains("slow") || text.contains("speed up") || text.contains("faster") || text.contains("slower") {
        let speed = if let Some(factor) = factor_in(&text) {
            if text.contains("slow") || text.contains("slower") {
                1.0 / factor
            } else {
                factor
            }
        } else if text.contains("slow") || text.contains("slower") {
            0.5
        } else {
            2.0
        };
        for clip in &pictures {
            plan.edits.push(Edit::SetSpeed {
                clip: *clip,
                speed,
            });
        }
        plan.understood.push(format!("speed {speed}×"));
    }

    // Level: "quiet", "louder", "-6 db".
    if let Some(db) = decibels_in(&text) {
        for clip in project.clips.iter().filter(|clip| clip.kind == crate::model::ClipKind::Audio) {
            plan.edits.push(Edit::Gain { clip: clip.id, db });
        }
        plan.understood.push(format!("{db:.1} dB"));
    }

    // A title: "add a title", "title: The Coast", or the quoted words.
    if text.contains("title") || text.contains("caption") {
        let words_text = quoted(request)
            .or_else(|| after_colon(request))
            .unwrap_or_else(|| "Title".to_owned());
        plan.edits.push(Edit::Title {
            text: words_text.clone(),
            at: 0.5,
            duration: (duration * 0.4).clamp(1.0, 5.0),
        });
        plan.understood.push(format!("a title saying “{words_text}”"));
    }

    // Cutting: "remove the intro", "cut the first 3 seconds", "drop the last shot".
    if text.contains("remove") || text.contains("cut") || text.contains("drop") || text.contains("delete") {
        if text.contains("first") && text.contains("second") {
            let seconds = seconds_in(&text).unwrap_or(3.0);
            if let Some(clip) = first {
                plan.edits.push(Edit::TrimHead { clip, at: seconds });
            }
            plan.understood.push(format!("cut the first {seconds:.1}s"));
        } else if text.contains("last") {
            let seconds = seconds_in(&text).unwrap_or(3.0);
            if let Some(clip) = last {
                if let Some(model_clip) = project.clip(clip) {
                    plan.edits.push(Edit::TrimTail {
                        clip,
                        at: (model_clip.end() - seconds).max(model_clip.start),
                    });
                }
            }
            plan.understood.push(format!("cut the last {seconds:.1}s"));
        } else if text.contains("intro") {
            if let Some(clip) = first {
                plan.edits.push(Edit::Remove { clips: vec![clip] });
            }
            plan.understood.push("drop the first clip".into());
        } else if text.contains("outro") || text.contains("end") {
            if let Some(clip) = last {
                plan.edits.push(Edit::Remove { clips: vec![clip] });
            }
            plan.understood.push("drop the last clip".into());
        }
    }

    // "Cut to the beat": one blade per marker, which is what Editroom does with a beat-detected
    // music track (`Engine/SceneTags.swift` and the beat grid in `TimelineCanvas`).
    if text.contains("beat") {
        let markers: Vec<f64> = project
            .marker_list()
            .iter()
            .map(|marker| marker.time)
            .collect();
        if markers.is_empty() {
            plan.ignored.push("cut to the beat (no markers to cut on)".into());
        } else {
            for marker in markers {
                for clip in &pictures {
                    if project
                        .clip(*clip)
                        .is_some_and(|c| marker > c.start + 1e-6 && marker < c.end() - 1e-6)
                    {
                        plan.edits.push(Edit::Blade {
                            clip: *clip,
                            at: marker,
                        });
                    }
                }
            }
            plan.understood.push("a cut on every marker".into());
        }
    }

    // Anything with an @mention is film-language this reader does not parse.
    for word in &words {
        if word.starts_with('@') {
            plan.ignored.push((*word).to_string());
        }
    }

    plan
}

/// A number of seconds said in the request: "3 seconds", "2s", "1.5 sec".
fn seconds_in(text: &str) -> Option<f64> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (index, token) in tokens.iter().enumerate() {
        let cleaned = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '.');
        if let Ok(value) = cleaned.parse::<f64>() {
            let next = tokens.get(index + 1).copied().unwrap_or("");
            if next.starts_with("second") || next.starts_with("sec") || token.ends_with('s') {
                return Some(value);
            }
            // A bare number next to "first"/"last" is also seconds.
            if tokens
                .iter()
                .any(|t| *t == "first" || *t == "last" || *t == "final")
            {
                return Some(value);
            }
        }
    }
    None
}

/// The seconds after a phrase: "fade in 2 seconds".
fn seconds_after(text: &str, phrase: &str) -> Option<f64> {
    let at = text.find(phrase)?;
    seconds_in(&text[at..])
}

/// "2x", "1.5x", "2 times".
fn factor_in(text: &str) -> Option<f64> {
    for token in text.split_whitespace() {
        if let Some(number) = token.strip_suffix('x') {
            if let Ok(value) = number.parse::<f64>() {
                return Some(value.clamp(0.05, 100.0));
            }
        }
    }
    None
}

/// "-6 db", "6 db", "-3.5dB".
fn decibels_in(text: &str) -> Option<f64> {
    let lower = text.to_lowercase();
    let at = lower.find("db")?;
    // The number sits before the unit, possibly with a space between them.
    let before = lower[..at].trim_end();
    let number: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    number.parse::<f64>().ok()
}

/// The first quoted run of words: `title "The Coast"`.
fn quoted(text: &str) -> Option<String> {
    for quote in ['"', '“', '\''] {
        let closing = match quote {
            '“' => '”',
            other => other,
        };
        if let Some(start) = text.find(quote) {
            let rest = &text[start + quote.len_utf8()..];
            if let Some(end) = rest.find(closing) {
                let inner = rest[..end].trim();
                if !inner.is_empty() {
                    return Some(inner.to_owned());
                }
            }
        }
    }
    None
}

/// What follows a colon: `title: The Coast`.
fn after_colon(text: &str) -> Option<String> {
    let (_, rest) = text.split_once(':')?;
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::clip::{Clip, ClipKind};

    fn project_with_three_shots() -> Project {
        let mut project = Project::default();
        let track = project.video_tracks[0].id;
        for index in 0..3 {
            let start = index as f64 * 4.0;
            project
                .clips
                .push(Clip::new(track, ClipKind::Video, start, 4.0));
        }
        project
    }

    #[test]
    fn a_fade_request_names_the_ends() {
        let project = project_with_three_shots();
        let planned = plan("fade in over 2 seconds and fade out", &project);
        assert!(matches!(planned.edits[0], Edit::FadeIn { seconds, .. } if (seconds - 2.0).abs() < 1e-9));
        assert!(matches!(planned.edits[1], Edit::FadeOut { .. }));
        assert_eq!(planned.understood.len(), 2);
    }

    #[test]
    fn a_quoted_title_comes_through() {
        let project = project_with_three_shots();
        let plan = plan("add a title \"The Coast\"", &project);
        let title = plan
            .edits
            .iter()
            .find_map(|edit| match edit {
                Edit::Title { text, .. } => Some(text.clone()),
                _ => None,
            })
            .expect("a title");
        assert_eq!(title, "The Coast");
    }

    #[test]
    fn speed_reads_as_a_factor() {
        let project = project_with_three_shots();
        let faster = plan("speed up 2x", &project);
        assert!(faster
            .edits
            .iter()
            .all(|edit| matches!(edit, Edit::SetSpeed { speed, .. } if (speed - 2.0).abs() < 1e-9)));
        let slower = plan("half speed, slow it down", &project);
        assert!(slower
            .edits
            .iter()
            .all(|edit| matches!(edit, Edit::SetSpeed { speed, .. } if (speed - 0.5).abs() < 1e-9)));
    }

    #[test]
    fn cutting_the_intro_drops_the_first_clip() {
        let project = project_with_three_shots();
        let planned = plan("remove the intro", &project);
        assert!(matches!(&planned.edits[0], Edit::Remove { clips } if clips.len() == 1));
    }

    #[test]
    fn the_first_seconds_trim_the_head() {
        let project = project_with_three_shots();
        let planned = plan("cut the first 2.5 seconds", &project);
        assert!(matches!(planned.edits[0], Edit::TrimHead { at, .. } if (at - 2.5).abs() < 1e-9));
    }

    #[test]
    fn an_unreadable_part_is_reported() {
        let project = project_with_three_shots();
        let planned = plan("@birthday-party slow motion", &project);
        assert!(planned.ignored.iter().any(|word| word == "@birthday-party"));
    }

    #[test]
    fn beats_without_markers_are_reported_not_invented() {
        let project = project_with_three_shots();
        let planned = plan("cut to the beat", &project);
        assert!(planned.edits.is_empty());
        assert!(planned.ignored.iter().any(|word| word.contains("beat")));
    }

    #[test]
    fn decibels_and_seconds_parse() {
        assert_eq!(decibels_in("set it to -6 db"), Some(-6.0));
        assert_eq!(decibels_in("louder by 3dB"), Some(3.0));
        assert_eq!(seconds_in("first 3 seconds"), Some(3.0));
        assert_eq!(seconds_in("2.5s"), Some(2.5));
        assert_eq!(factor_in("speed up 1.5x please"), Some(1.5));
    }
}
