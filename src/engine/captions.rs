//! The captions: a clip's words laid out on the timeline as an ASS file, and the filter that burns
//! it in.
//!
//! Editroom draws captions itself — `CaptionLayout` decides what a caption says and when
//! (`Model/Captions.swift:155-278`), and `CaptionRenderer` draws the words with the one being said
//! lit (`Engine/CaptionRenderer.swift:22-123`). Nothing in that survives as far as Windows: ffmpeg
//! has no text renderer worth the name, but it has libass, and libass takes subtitles in ASS
//! (`docs/spec-engine.md` §9): "文字/字幕烧录（`TextRenderer`/`CaptionRenderer`） | **libass**
//! (`ass`/`subtitles`)". So the layout is kept — the same `maxChars`, `maxSeconds` and `pause` —
//! and what used to be a draw call becomes a `Dialogue` line.
//!
//! The one idea this file adds is how a lit word is spelled. ASS has no "current word" — but a
//! caption that is on screen from 0.9 to 2.3 with its third word lit is exactly a `Dialogue` line
//! from 0.9 to 2.3 whose text has that one word's colour overridden:
//!
//! ```text
//! Dialogue: 0,0:00:00.40,0:00:00.80,Caption,,0,0,0,,{\an5\pos(320,280.80)}{\c&H00FFFFFF&}Hello {\c&H0040D6FF&}big {\c&H00FFFFFF&}world
//! ```
//!
//! So one caption becomes one line per word — each line drawn from the moment its word starts to
//! the moment the next one does — which is what `CaptionRenderer.layers` does before drawing
//! (`CaptionRenderer.swift:22-38`), and it reads on screen as the words lighting up one at a time.
//!
//! Times. A word's `start` and `end` are seconds **in the file**; a caption needs seconds on the
//! **timeline**. `clip_start` is where the clip sits, `source_start` is the moment of the file the
//! clip begins at, so a word at `w` is heard at `clip_start + (w - source_start)` — or, when the
//! clip plays at another speed, at `clip_start + (w - source_start) / speed`, since a clip twice as
//! fast covers twice the file in the same time on the timeline (`Clip.timelineSpan`,
//! `Captions.swift:219`). Words outside the clip's part of the file are dropped and words over its
//! edges are cut to them, the way `CaptionLayout.blocks(for:)` does with `s0`/`s1` (`:217-240`).
//!
//! Scale. `scale` is the output's height over 1080 — the frame the style's numbers are written
//! against (`CaptionStyle.size` is a point size "relative to a 1080px frame's shorter side",
//! `Captions.swift:13-14`). The play resolution is the output's own, `1920 × 1080` at that scale,
//! so the point size lands at `size × scale` pixels and the caption's middle at `y × height`
//! pixels, which is exactly where `CaptionRenderer.image` puts it (`:69-73`).

use std::path::Path;

use crate::engine::transcribe::Word;
use crate::model::project::CaptionFix;

/// Longest caption, in characters, and longest time on screen (`Captions.swift:157-158`).
pub const MAX_CHARS: usize = 26;
pub const MAX_SECONDS: f64 = 2.6;

/// A pause this long starts a new caption (`Captions.swift:160`).
pub const PAUSE: f64 = 0.5;

/// How long a caption is held after its last word, and how long it is kept at the least
/// (`Captions.swift:274`).
const HOLD: f64 = 0.25;
const LEAST: f64 = 0.6;

/// The frame `CaptionStyle`'s numbers are written for: a 1080p picture (`Captions.swift:13-14`).
const DESIGN_HEIGHT: f64 = 1080.0;
const DESIGN_WIDTH: f64 = 1920.0;

/// The face the captions are set in. Heavy where the font has a heavy cut, and it carries Chinese,
/// which is what most of this editor's speech is transcribed in.
const FONT: &str = "Microsoft YaHei";

/// What a caption looks like: the parts of `CaptionStyle` (`Captions.swift:12-40`) this file needs.
///
/// It is a plain struct rather than the model's own so that captions can be laid out and burned
/// without a project in hand — an export path, a test, or a preview that has only a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptionStyleLike {
    /// Point size at 1080 (`CaptionStyle.size`, `Captions.swift:14`).
    pub size: f64,
    /// Where the caption's middle sits, as a fraction down the frame (`:16`).
    pub y: f64,
    /// The word being said lights up (`:18`).
    pub highlight: bool,
    /// The colour of the words that are not lit, as `#RRGGBB` (`textColor`, `:19`).
    pub text: String,
    /// The colour of the word being said (`highlightColor`, `:20`).
    pub highlight_colour: [u8; 3],
    /// A dark edge around the letters, so they read over anything (`outline`, `:22`).
    pub outline: bool,
    /// Outline colour (`outlineColor`, default black).
    pub outline_colour: [u8; 3],
}

impl Default for CaptionStyleLike {
    fn default() -> Self {
        // `CaptionStyle`'s own defaults: 64 pt at 0.78 down, white, and its warm yellow.
        CaptionStyleLike {
            size: 64.0,
            y: 0.78,
            highlight: true,
            text: "#FFFFFF".to_owned(),
            highlight_colour: [255, 214, 64],
            outline: true,
            outline_colour: [0, 0, 0],
        }
    }
}

/// Builds an ASS subtitle file for a clip's words, placed on the timeline.
///
/// `clip_start`/`clip_end` are timeline seconds; `source_start` shifts the words, which carry their
/// times in the file. `scale` is the output's height over 1080, which sizes the type and places it.
pub fn to_ass(
    words: &[Word],
    clip_start: f64,
    clip_end: f64,
    source_start: f64,
    scale: f64,
    style: &CaptionStyleLike,
) -> String {
    to_ass_at_speed(words, clip_start, clip_end, source_start, 1.0, scale, style)
}

/// The same file for a clip that plays at `speed` — `2.0` covers twice the file in the same
/// timeline seconds, so a word's distance into the file is halved on the timeline.
pub fn to_ass_at_speed(
    words: &[Word],
    clip_start: f64,
    clip_end: f64,
    source_start: f64,
    speed: f64,
    scale: f64,
    style: &CaptionStyleLike,
) -> String {
    let blocks = blocks_with_fixes(words, &[], clip_start, clip_end, source_start, speed);
    ass_for_blocks(&blocks, scale, style)
}

pub fn ass_for_blocks(blocks: &[Block], scale: f64, style: &CaptionStyleLike) -> String {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    ass(&lines(blocks, style.highlight), scale, style)
}

/// The ffmpeg filter that burns an ASS file in: `ass=filename='C\:/out/captions.ass'`.
///
/// The path is escaped twice over, which is what a filtergraph needs: the quotes keep the graph's
/// own splitter from reading the `:` after the drive letter as the end of the option, and the
/// backslash escapes that `:` for the filter's option parser. Windows writes the path with
/// backslashes, which would be escapes themselves, so they are turned into slashes first.
pub fn burn_filter(ass_path: &Path) -> String {
    format!("ass=filename='{}'", escape_path(&ass_path.to_string_lossy()))
}

/// A path as a filtergraph option can carry it.
fn escape_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for character in path.chars() {
        match character {
            '\\' => out.push('/'),
            ':' | '\'' | '[' | ']' | ',' | ';' => {
                out.push('\\');
                out.push(character);
            }
            _ => out.push(character),
        }
    }
    out
}

/// One word, with its time on the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub start: f64,
    pub end: f64,
    pub text: String,
    covered: Vec<f64>,
}

/// One caption: the words shown together, with the times it is on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub start: f64,
    pub end: f64,
    pub words: Vec<Placed>,
}

impl Block {
    pub fn text(&self) -> String {
        self.words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    pub fn covered(&self) -> Vec<f64> {
        let mut covered = Vec::new();
        for source in self.words.iter().flat_map(|word| word.covered.iter().copied()) {
            if !covered.contains(&source) {
                covered.push(source);
            }
        }
        covered
    }
}

/// One `Dialogue` line: a caption with one word lit (or none, when highlighting is off).
#[derive(Debug, Clone, PartialEq)]
struct Line {
    start: f64,
    end: f64,
    lit: Option<usize>,
    words: Vec<String>,
}

/// Every word of the clip that is heard in it, with where it is heard, cut into captions.
///
/// Corrections refer to the original source times so timeline moves and trims retain them.
pub fn blocks_with_fixes(
    words: &[Word],
    fixes: &[CaptionFix],
    clip_start: f64,
    clip_end: f64,
    source_start: f64,
    speed: f64,
) -> Vec<Block> {
    if !(clip_end > clip_start) {
        return Vec::new();
    }
    let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };
    // The part of the file the clip covers, in file seconds.
    let source_end = source_start + (clip_end - clip_start) * speed;
    // A time in the file, as a time on the timeline, kept inside the clip.
    let at = |source: f64| {
        (clip_start + (source - source_start) / speed).clamp(clip_start, clip_end)
    };

    // The words heard in the clip: most of the word has to be inside it (`Captions.swift:225-226`).
    let mut entries: Vec<Placed> = Vec::new();
    let mut previous = None;
    let mut words: Vec<_> = words.iter().collect();
    words.sort_by(|a, b| a.start.total_cmp(&b.start));
    for word in words {
        if !(word.start.is_finite() && word.end.is_finite()) {
            continue;
        }
        let middle = (word.start + word.end) / 2.0;
        if middle < source_start || middle >= source_end {
            continue;
        }
        let previous = previous.replace(word.start);
        let fix = fixes.iter().find(|fix| fix.matches(word.start));
        let start = at(word.start.max(source_start));
        let end = at(word.end.min(source_end));
        if fix.is_some_and(|fix| fix.merged == Some(true)) {
            if let Some(last) = entries.last_mut()
                && last.covered.last().copied() == previous
            {
                last.end = last.end.max(end);
                last.covered.push(word.start);
            }
            continue;
        }
        let text = fix.map_or(word.text.as_str(), |fix| fix.text.as_str()).trim();
        if text.is_empty() || end <= start {
            continue;
        }
        entries.push(Placed { start, end, text: text.to_owned(), covered: vec![word.start] });
    }
    let mut heard = Vec::new();
    for entry in entries {
        let parts: Vec<_> = entry.text.split_whitespace().collect();
        if parts.len() < 2 {
            heard.push(entry);
            continue;
        }
        let weights: Vec<_> = parts.iter().map(|part| part.chars().count() + 1).collect();
        let total = weights.iter().sum::<usize>() as f64;
        let mut start = entry.start;
        for (part, weight) in parts.into_iter().zip(weights) {
            let end = start + (entry.end - entry.start) * weight as f64 / total;
            heard.push(Placed {
                start,
                end,
                text: part.to_owned(),
                covered: entry.covered.clone(),
            });
            start = end;
        }
    }

    // Runs of talking: a pause, or a finished sentence, starts a new one (`:258-266`).
    let mut runs: Vec<Vec<Placed>> = Vec::new();
    for word in heard {
        let joins = runs
            .last()
            .and_then(|run| run.last())
            .is_some_and(|last| {
                word.covered == last.covered
                    || (word.start - last.end < PAUSE && !ends_sentence(&last.text))
            });
        if joins {
            if let Some(run) = runs.last_mut() {
                run.push(word);
            }
        } else {
            runs.push(vec![word]);
        }
    }

    let groups: Vec<Vec<Placed>> = runs.iter().flat_map(|run| phrases(run)).collect();

    let mut out: Vec<Block> = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        // Held a moment after the last word, never into the next caption or past the clip (`:273-275`).
        let next = groups.get(i + 1).map_or(clip_end, |next| next[0].start);
        let end = next
            .min(clip_end)
            .min((last.end + HOLD).max(first.start + LEAST));
        out.push(Block { start: first.start, end: end.max(last.end), words: group.clone() });
    }
    out
}

/// Whether a word finishes a sentence, so the next one starts a fresh caption.
fn ends_sentence(text: &str) -> bool {
    text.ends_with('.') || text.ends_with('?') || text.ends_with('!')
}

/// A run of talking cut into as few even phrases as keep each within [`MAX_CHARS`] and
/// [`MAX_SECONDS`], each cut at the word nearest an even share, a little nearer after a comma
/// (`Captions.swift:178-215`).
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
    let by_chars = (total as f64 / MAX_CHARS as f64).ceil() as usize;
    let by_time = (((last.end - first.start) / MAX_SECONDS).ceil().max(1.0)) as usize;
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
            if run[i].covered == run[i + 1].covered {
                continue;
            }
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

/// Each caption split by word when the word being said lights up (`CaptionRenderer.swift:22-38`).
fn lines(blocks: &[Block], highlight: bool) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for block in blocks {
        let words: Vec<String> = block.words.iter().map(|word| word.text.clone()).collect();
        if !highlight || words.len() <= 1 {
            out.push(Line {
                start: block.start,
                end: block.end,
                lit: highlight.then_some(0),
                words,
            });
            continue;
        }
        for i in 0..block.words.len() {
            let start = if i == 0 { block.start } else { block.words[i].start };
            let end = match block.words.get(i + 1) {
                Some(next) => next.start,
                None => block.end,
            };
            if end <= start {
                continue;
            }
            out.push(Line { start, end, lit: Some(i), words: words.clone() });
        }
    }
    out
}

/// The ASS file itself.
fn ass(lines: &[Line], scale: f64, style: &CaptionStyleLike) -> String {
    let play_w = (DESIGN_WIDTH * scale).round().max(1.0);
    let play_h = (DESIGN_HEIGHT * scale).round().max(1.0);
    let size = (style.size * scale).max(1.0);
    let middle = style.y.clamp(0.0, 1.0) * play_h;
    let centre = play_w / 2.0;
    let base = parse_colour(&style.text).unwrap_or([255, 255, 255]);
    // Swift draws the outline with a 22% stroke (`CaptionRenderer.swift:95`); libass wants a width,
    // and a sixteenth of the point size is what reads the same at caption sizes.
    let border = if style.outline { (size * 0.06).max(1.0) } else { 0.0 };
    let primary = style_colour(base);
    let outline_col = style_colour(style.outline_colour);

    let mut out = String::new();
    out.push_str("[Script Info]\n");
    // The captions are one line each by design: libass must not wrap them into two.
    out.push_str("; Editroom captions: one line per word, the word being said lit.\n");
    out.push_str("Title: Editroom captions\n");
    out.push_str("ScriptType: v4.00+\n");
    out.push_str("WrapStyle: 2\n");
    out.push_str(&format!("PlayResX: {play_w:.0}\n"));
    out.push_str(&format!("PlayResY: {play_h:.0}\n"));
    out.push_str("ScaledBorderAndShadow: yes\n");
    out.push('\n');
    out.push_str("[V4+ Styles]\n");
    out.push_str("Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n");
    // Alignment 5 is the middle of the frame, which is where `\pos` then puts the caption.
    out.push_str(&format!(
        "Style: Caption,{FONT},{size:.1},{primary},&H000000FF,{outline_col},&H00000000,-1,0,0,0,100,100,0,0,1,{border:.1},0,5,0,0,0,1\n",
        FONT = FONT,
    ));
    out.push('\n');
    out.push_str("[Events]\n");
    out.push_str("Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");

    let lit = dialogue_colour(style.highlight_colour);
    let plain = dialogue_colour(base);
    for line in lines {
        let mut text = String::new();
        for (i, word) in line.words.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            // Every word carries its own colour, so the one that moves stays the only lit one.
            let colour = if line.lit == Some(i) { &lit } else { &plain };
            text.push_str(&format!("{{\\c{colour}}}"));
            text.push_str(&ass_text(word));
        }
        out.push_str(&format!(
            "Dialogue: 0,{start},{end},Caption,,0,0,0,,{{\\an5\\pos({centre:.1},{middle:.1})}}{text}\n",
            start = ass_time(line.start),
            end = ass_time(line.end),
        ));
    }
    out
}

/// `#RRGGBB` (or `RRGGBB`, or `#RRGGBBAA`, whose alpha is dropped) as three channels.
fn parse_colour(text: &str) -> Option<[u8; 3]> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if !digits.is_ascii() || digits.len() < 6 {
        return None;
    }
    let channel = |from: usize| u8::from_str_radix(&digits[from..from + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// ASS writes colours as `&HAABBGGRR` — alpha first, then blue, green, red.
fn style_colour(colour: [u8; 3]) -> String {
    format!("&H00{:02X}{:02X}{:02X}", colour[2], colour[1], colour[0])
}

/// The same colour inside a line, where the override is closed with `&`.
fn dialogue_colour(colour: [u8; 3]) -> String {
    format!("{}&", style_colour(colour))
}

/// A time as ASS writes it: `H:MM:SS.cc`, in whole centiseconds.
fn ass_time(seconds: f64) -> String {
    let centis = (seconds.max(0.0) * 100.0).round() as i64;
    let (hours, minutes, secs, hundredths) = (
        centis / 360_000,
        (centis / 6_000) % 60,
        (centis / 100) % 60,
        centis % 100,
    );
    format!("{hours}:{minutes:02}:{secs:02}.{hundredths:02}")
}

/// A word as ASS can carry it: braces and newlines would be read as markup.
fn ass_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '{' => out.push('('),
            '}' => out.push(')'),
            '\n' | '\r' => out.push(' '),
            _ => out.push(character),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(
        words: &[Word],
        clip_start: f64,
        clip_end: f64,
        source_start: f64,
        speed: f64,
    ) -> Vec<Block> {
        blocks_with_fixes(words, &[], clip_start, clip_end, source_start, speed)
    }

    fn word(start: f64, end: f64, text: &str) -> Word {
        Word { start, end, text: text.to_owned() }
    }

    /// The three words the milestone uses: a caption that fits, said in 1.2 seconds.
    fn hello() -> Vec<Word> {
        vec![
            word(0.0, 0.4, "Hello"),
            word(0.4, 0.8, "big"),
            word(0.8, 1.2, "world"),
        ]
    }

    fn style() -> CaptionStyleLike {
        CaptionStyleLike::default()
    }

    #[test]
    fn replacing_a_phrase_redistributes_its_time_and_clearing_it_drops_the_words() {
        let mut project = crate::model::Project::default();
        let asset = crate::model::Uuid::new();
        let spoken = hello();
        let covered = [0.0, 0.4, 0.8];
        project.set_caption_text(asset, &covered, "Hi world");
        let retimed = blocks_with_fixes(
            &spoken, project.caption_fixes_for(asset), 5.0, 7.0, 0.0, 2.0,
        );
        assert_eq!(retimed.len(), 1);
        assert_eq!(retimed[0].text(), "Hi world");
        assert_eq!(retimed[0].covered(), covered);
        assert!((retimed[0].words[0].end - 5.2).abs() < 1e-9);
        assert!((retimed[0].words[1].end - 5.6).abs() < 1e-9);

        project.set_caption_text(asset, &retimed[0].covered(), " \n ");
        assert!(blocks_with_fixes(
            &spoken, project.caption_fixes_for(asset), 5.0, 7.0, 0.0, 2.0,
        ).is_empty());
    }

    #[test]
    fn a_word_lands_where_its_clip_puts_it() {
        // The clip starts at 10 s on the timeline and at 2 s in the file, so the file's 2.4 s is
        // heard 10.4 s in.
        let words = vec![word(2.0, 2.4, "Hello"), word(2.4, 2.8, "big")];
        let heard = blocks(&words, 10.0, 13.0, 2.0, 1.0);
        assert_eq!(heard.len(), 1);
        assert!((heard[0].words[0].start - 10.0).abs() < 1e-9, "{heard:?}");
        assert!((heard[0].words[1].start - 10.4).abs() < 1e-9, "{heard:?}");
        // A word before the clip's part of the file is not heard at all.
        let shifted = vec![word(0.0, 0.9, "gone"), word(2.5, 2.9, "kept")];
        let heard = blocks(&shifted, 10.0, 13.0, 2.0, 1.0);
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].words.len(), 1);
        assert_eq!(heard[0].words[0].text, "kept");
        assert!((heard[0].words[0].start - 10.5).abs() < 1e-9);
    }

    #[test]
    fn a_word_over_the_clip_s_edge_is_cut_to_it() {
        // The clip covers the file from 1.0 to 2.0, so the word that starts before it is cut to the
        // clip's start and the one running past it stops at the clip's end.
        let words = vec![word(0.8, 1.2, "over"), word(1.4, 2.4, "past")];
        let heard = blocks(&words, 0.0, 1.0, 1.0, 1.0);
        assert_eq!(heard.len(), 1);
        let placed = &heard[0].words;
        assert_eq!(placed.len(), 2, "{placed:?}");
        assert!((placed[0].start - 0.0).abs() < 1e-9, "{placed:?}");
        assert!((placed[1].end - 1.0).abs() < 1e-9, "{placed:?}");
    }

    #[test]
    fn a_clip_twice_as_fast_hears_the_file_twice_as_fast() {
        let heard = blocks(&hello(), 5.0, 6.0, 0.0, 2.0);
        let placed = &heard[0].words;
        // The file's 0.8 s is 0.4 s into a clip playing at 2×.
        assert!((placed[2].start - 5.4).abs() < 1e-9, "{placed:?}");
        // And one second of timeline covers two seconds of the file, so all three words are heard.
        assert_eq!(placed.len(), 3);
    }

    #[test]
    fn a_pause_starts_a_new_caption() {
        // 0.6 s of silence between "Hello" and "again": more than `pause`.
        let words = vec![word(0.0, 0.4, "Hello"), word(1.0, 1.4, "again")];
        assert_eq!(blocks(&words, 0.0, 3.0, 0.0, 1.0).len(), 2);
        // Just under it, they are one caption.
        let words = vec![word(0.0, 0.4, "Hello"), word(0.89, 1.4, "again")];
        assert_eq!(blocks(&words, 0.0, 3.0, 0.0, 1.0).len(), 1);
    }

    #[test]
    fn a_finished_sentence_starts_a_new_caption_even_with_no_pause() {
        let words = vec![word(0.0, 0.4, "Hello."), word(0.45, 0.9, "Again")];
        assert_eq!(blocks(&words, 0.0, 3.0, 0.0, 1.0).len(), 2);
        for mark in ['.', '?', '!'] {
            assert!(ends_sentence(&format!("word{mark}")));
        }
        assert!(!ends_sentence("word,"));
    }

    #[test]
    fn a_long_phrase_is_cut_at_26_characters() {
        // Seven words of five characters: 41 characters with the spaces, so two captions.
        let words: Vec<Word> = (0..7)
            .map(|i| word(i as f64 * 0.4, i as f64 * 0.4 + 0.35, "abcde"))
            .collect();
        let blocks = blocks(&words, 0.0, 4.0, 0.0, 1.0);
        assert_eq!(blocks.len(), 2);
        for block in &blocks {
            let characters: usize = block.words.iter().map(|w| w.text.chars().count()).sum::<usize>()
                + block.words.len().saturating_sub(1);
            assert!(characters <= MAX_CHARS, "{characters} in {block:?}");
        }
        // Nothing is left on its own, either.
        assert!(blocks.iter().all(|block| block.words.len() >= 3), "{blocks:?}");
    }

    #[test]
    fn a_phrase_longer_than_2_6_seconds_is_cut() {
        // Four words spread over 4 s, no pause anywhere.
        let words: Vec<Word> = (0..4)
            .map(|i| word(i as f64 * 1.0, i as f64 * 1.0 + 0.9, "word"))
            .collect();
        let blocks = blocks(&words, 0.0, 5.0, 0.0, 1.0);
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        for block in &blocks {
            assert!(block.end - block.start <= MAX_SECONDS + 0.001, "{block:?}");
        }
    }

    #[test]
    fn a_cut_prefers_a_comma() {
        // Four three-letter words over 2.2 s: `by_time` is 1, `by_chars` is 1, so one caption …
        let words = vec![
            word(0.0, 0.5, "one"),
            word(0.5, 1.0, "two,"),
            word(1.0, 1.5, "three"),
            word(1.5, 2.0, "four"),
        ];
        assert_eq!(phrases(&blocks(&words, 0.0, 3.0, 0.0, 1.0)[0].words).len(), 1);
        // … and with twice as many words the cut lands after the comma.
        let words: Vec<Word> = ["one,", "two,", "three,", "four,", "five,", "six,", "seven,", "eight,"]
            .iter()
            .enumerate()
            .map(|(i, text)| word(i as f64 * 0.5, i as f64 * 0.5 + 0.45, text))
            .collect();
        let placed: Vec<Placed> = blocks(&words, 0.0, 5.0, 0.0, 1.0)
            .into_iter()
            .flat_map(|block| block.words)
            .collect();
        let groups = phrases(&placed);
        assert_eq!(groups.len(), 2, "{groups:?}");
        assert!(groups[0].last().unwrap().text.ends_with(','));
    }

    #[test]
    fn a_caption_holds_a_moment_after_its_last_word() {
        let heard = blocks(&hello(), 0.0, 3.0, 0.0, 1.0);
        // The last word ends at 1.2 and the caption is held to 1.45, which is `HOLD`.
        assert!((heard[0].end - 1.45).abs() < 1e-9, "{:?}", heard[0]);
        // But never past the clip.
        let cut = blocks(&hello(), 0.0, 1.3, 0.0, 1.0);
        assert!((cut[0].end - 1.3).abs() < 1e-9, "{:?}", cut[0]);
    }

    #[test]
    fn every_word_gets_its_own_line_and_only_one_is_lit() {
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 1.0, &style());
        let dialogue: Vec<&str> = file.lines().filter(|line| line.starts_with("Dialogue:")).collect();
        assert_eq!(dialogue.len(), 3, "{file}");
        // The first line is up before the first word's end, and runs to the second word's start.
        assert!(dialogue[0].contains(",0:00:00.00,0:00:00.40,"), "{}", dialogue[0]);
        assert!(dialogue[1].contains(",0:00:00.40,0:00:00.80,"), "{}", dialogue[1]);
        assert!(dialogue[2].contains(",0:00:00.80,0:00:01.45,"), "{}", dialogue[2]);
        // Each line carries the whole caption, with exactly one word in the highlight colour.
        for (i, line) in dialogue.iter().enumerate() {
            assert!(line.contains("Hello") && line.contains("big") && line.contains("world"));
            let lit = line.matches("&H0040D6FF&").count();
            assert_eq!(lit, 1, "line {i}: {line}");
        }
        // And the lit one moves rightwards down the lines.
        let at = |line: &str, needle: &str| line.find(needle).unwrap();
        for (i, line) in dialogue.iter().enumerate() {
            let lit = at(line, "&H0040D6FF&");
            let expected = ["Hello", "big", "world"][i];
            assert!(at(line, expected) > lit, "line {i}: {line}");
        }
    }

    #[test]
    fn the_lit_word_is_the_second_one_on_the_second_line() {
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 1.0, &style());
        let second = file.lines().filter(|l| l.starts_with("Dialogue:")).nth(1).unwrap();
        // `… Hello {\c&H0040D6FF&}big {\c&H00FFFFFF&}world` — the tag sits right before its word.
        assert!(second.contains(r"{\c&H0040D6FF&}big "), "{second}");
        assert!(!second.contains(r"{\c&H0040D6FF&}Hello"), "{second}");
    }

    #[test]
    fn without_highlighting_a_caption_is_one_line() {
        let style = CaptionStyleLike { highlight: false, ..CaptionStyleLike::default() };
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 1.0, &style);
        let dialogue: Vec<&str> = file.lines().filter(|line| line.starts_with("Dialogue:")).collect();
        assert_eq!(dialogue.len(), 1);
        assert!(!file.contains("&H0040D6FF&"), "{file}");
        // And a caption of one word has nothing to walk through.
        let one = vec![word(0.0, 0.5, "Solo")];
        let file = to_ass(&one, 0.0, 3.0, 0.0, 1.0, &style);
        assert_eq!(file.lines().filter(|line| line.starts_with("Dialogue:")).count(), 1);
    }

    #[test]
    fn the_header_and_the_style_line_say_where_the_captions_go() {
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 360.0 / 1080.0, &style());
        assert!(file.starts_with("[Script Info]\n"), "{file}");
        assert!(file.contains("\nScriptType: v4.00+\n"));
        assert!(file.contains("\nPlayResX: 640\n"), "{file}");
        assert!(file.contains("\nPlayResY: 360\n"), "{file}");
        assert!(file.contains("\n[V4+ Styles]\n"));
        assert!(file.contains("\n[Events]\n"));
        // 64 pt at a third of 1080 is 21.3 px, a sixth of that is the outline, and the middle of
        // the frame is where `\pos` puts it: 0.78 of 360 down.
        let style_line = file
            .lines()
            .find(|line| line.starts_with("Style: "))
            .expect("a style line");
        assert!(style_line.contains(",21.3,"), "{style_line}");
        assert!(style_line.contains(",&H00FFFFFF,"), "{style_line}");
        assert!(style_line.contains(",1,1.3,0,5,"), "{style_line}");
        assert!(file.contains(r"{\an5\pos(320.0,280.8)}"), "{file}");
        // The outline can be turned off, and then it is not drawn.
        let bare = CaptionStyleLike { outline: false, ..CaptionStyleLike::default() };
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 1.0, &bare);
        assert!(file.contains(",1,0.0,0,5,"), "{file}");
    }

    #[test]
    fn a_colour_is_read_the_way_a_style_writes_it() {
        assert_eq!(parse_colour("#FFFFFF"), Some([255, 255, 255]));
        assert_eq!(parse_colour("FFD640"), Some([255, 214, 64]));
        assert_eq!(parse_colour(" #40D6FF "), Some([64, 214, 255]));
        assert_eq!(parse_colour("#FFD640FF"), Some([255, 214, 64]));
        assert_eq!(parse_colour("#FFF"), None);
        assert_eq!(parse_colour("grey"), None);
        // A style that cannot be read still gets white captions rather than none.
        let odd = CaptionStyleLike { text: "not a colour".into(), ..CaptionStyleLike::default() };
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, 1.0, &odd);
        assert!(file.contains(r"{\c&H00FFFFFF&}Hello"), "{file}");
        assert_eq!(dialogue_colour([255, 214, 64]), "&H0040D6FF&");
    }

    #[test]
    fn a_time_is_written_in_centiseconds() {
        assert_eq!(ass_time(0.0), "0:00:00.00");
        assert_eq!(ass_time(1.234), "0:00:01.23");
        assert_eq!(ass_time(61.5), "0:01:01.50");
        assert_eq!(ass_time(3600.0), "1:00:00.00");
        assert_eq!(ass_time(-4.0), "0:00:00.00");
    }

    #[test]
    fn a_word_with_braces_in_it_cannot_break_the_file() {
        assert_eq!(ass_text("a{b}c"), "a(b)c");
        assert_eq!(ass_text("two\nlines"), "two lines");
    }

    #[test]
    fn no_words_still_makes_a_file_that_ffmpeg_will_take() {
        let file = to_ass(&[], 0.0, 3.0, 0.0, 1.0, &style());
        assert!(file.contains("[Script Info]"));
        assert!(file.contains("[Events]"));
        assert!(!file.contains("Dialogue:"));
        // And a clip with no length has nothing to say either.
        let file = to_ass(&hello(), 2.0, 2.0, 0.0, 1.0, &style());
        assert!(!file.contains("Dialogue:"));
    }

    #[test]
    fn the_burn_filter_escapes_the_path_for_the_filtergraph() {
        assert_eq!(
            burn_filter(Path::new(r"C:\out\cap.ass")),
            r"ass=filename='C\:/out/cap.ass'"
        );
        // A path with a quote in it keeps its quote escaped, and a fraction's drive stays one.
        assert_eq!(
            burn_filter(Path::new(r"D:\剪辑软件\_build\t11\cap's.ass")),
            r"ass=filename='D\:/剪辑软件/_build/t11/cap\'s.ass'"
        );
    }

    /// Where ffmpeg lives: `EDITROOM_FFMPEG_DIR` when it names a folder with one, else the path.
    fn ffmpeg() -> std::path::PathBuf {
        if let Ok(dir) = std::env::var("EDITROOM_FFMPEG_DIR") {
            let candidate = std::path::Path::new(&dir).join(if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            });
            if candidate.exists() {
                return candidate;
            }
        }
        std::path::PathBuf::from(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })
    }

    /// A folder for this test's files: `EDITROOM_TEST_OUT` when it names one, else the temporary
    /// folder. A run with it set leaves the ASS file and the burnt pictures behind to look at.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = match std::env::var("EDITROOM_TEST_OUT") {
            Ok(named) => std::path::PathBuf::from(named),
            Err(_) => std::env::temp_dir(),
        };
        let _ = std::fs::create_dir_all(&dir);
        dir.join(format!("editroom-{name}-{}", std::process::id()))
    }

    /// The black 640 × 360 picture with the captions burnt in, ready to be taken as bytes or as a
    /// picture. One frame a second, so frame `second` is that second of the timeline.
    fn burn_command(ass: &Path, second: usize) -> std::process::Command {
        let filter = format!("{},select=eq(n\\,{second})", burn_filter(ass));
        let mut command = std::process::Command::new(ffmpeg());
        command.args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=640x360:r=1:d=3",
            "-vf",
            &filter,
            "-vsync",
            "0",
            "-frames:v",
            "1",
        ]);
        command
    }

    /// One frame as RGBA bytes.
    fn burn_bytes(ass: &Path, second: usize) -> Vec<u8> {
        let output = burn_command(ass, second)
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .output()
            .expect("ffmpeg runs");
        assert!(
            output.status.success(),
            "ffmpeg refused to burn: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    /// One frame as a PNG, left behind for a person to look at.
    fn burn_png(ass: &Path, second: usize, png: &Path) {
        let output = burn_command(ass, second)
            .arg("-y")
            .arg(png)
            .output()
            .expect("ffmpeg runs");
        assert!(
            output.status.success(),
            "ffmpeg refused to burn: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(png.is_file(), "no picture at {}", png.display());
    }

    /// Bright pixels, and how many of them are one colour the style asks for.
    fn bright(pixels: &[u8]) -> usize {
        pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32 > 90)
            .count()
    }

    fn count(pixels: &[u8], test: impl Fn(u8, u8, u8) -> bool) -> usize {
        pixels
            .chunks_exact(4)
            .filter(|pixel| test(pixel[0], pixel[1], pixel[2]))
            .count()
    }

    /// The captions really burn in: libass draws them where the file says, in the colours the style
    /// says, and only while they are on screen. ffmpeg has to be on the path for this one.
    #[test]
    fn the_captions_burn_into_the_picture() {
        let mut dir = scratch("captions");
        dir.set_extension("ass");
        let scale = 360.0 / 1080.0;
        let file = to_ass(&hello(), 0.0, 3.0, 0.0, scale, &style());
        std::fs::write(&dir, &file).expect("the ASS file");
        eprintln!("ASS: {}\n{file}", dir.display());

        let first = dir.with_extension("png");
        burn_png(&dir, 0, &first);
        eprintln!("PNG: {}", first.display());
        let pixels = burn_bytes(&dir, 0);
        assert_eq!(pixels.len(), 640 * 360 * 4, "one 640 × 360 RGBA frame");

        // White words, and the one that is lit in the style's warm yellow `[255, 214, 64]`.
        assert!(bright(&pixels) > 100, "the first frame has no caption on it");
        assert!(
            count(&pixels, |r, g, b| r > 200 && g > 200 && b > 200) > 30,
            "the words that are not lit are not white"
        );
        let yellow = count(&pixels, |r, g, b| r > 200 && g > 150 && b < 140);
        assert!(yellow > 30, "the word being said is not lit: {yellow} px");
        // The caption's middle is 0.78 of the way down, so nothing is near the top.
        let top = bright(&pixels[..640 * 4 * 100]);
        assert_eq!(top, 0, "{top} px of caption above the first tenth of the frame");

        // One second in, the caption is still up and its last word is the lit one.
        let later = burn_bytes(&dir, 1);
        assert_eq!(later.len(), 640 * 360 * 4);
        assert!(
            count(&later, |r, g, b| r > 200 && g > 150 && b < 140) > 30,
            "the caption is gone a second in"
        );

        // Two seconds in there is no caption at all: it ended at 1.45.
        let empty = burn_bytes(&dir, 2);
        assert_eq!(bright(&empty), 0, "the caption outlived itself");
    }
}
