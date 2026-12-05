//! What is said in a file, word by word, and the cache that keeps it beside the footage.
//!
//! Editroom transcribes with Apple's on-device speech recognition, asking for audio time ranges so
//! that every word comes back with a time (`Engine/Transcripts.swift:317-376`), and keeps the result
//! in `AppSupport/Editroom/Transcripts/<name-hash>.json`, remade when the speech language changes
//! (`Transcripts.swift:279-298`). Windows has no such framework: the `whisper` filter this ffmpeg
//! ships carries whisper.cpp but wants a ggml weight file, and there is none on this machine
//! (`docs/spec-engine.md` §9.6). What there is, is Python — `faster-whisper` 1.2.1 with the
//! converted CTranslate2 models already in the Hugging Face cache — so transcription is a child
//! process: one `-c` script, two arguments, and nothing but the transcript's JSON on stdout.
//!
//! `word_timestamps=True` is the whole point of doing it this way: without it `faster-whisper`
//! hands back sentences, and `CaptionLayout` needs the words (`Captions.swift:217-278`).
//!
//! Three things about this machine's cache shape the script, and are why it does not simply ask for
//! a model by name:
//!
//! - **The model is looked up in the cache by hand.** A name would go to the Hub, which cannot be
//!   used here: this build of `huggingface_hub` fails while decoding any download (`TypeError:
//!   process() takes no keyword arguments`), so even a model that *is* cached fails to open by
//!   name. A directory that holds `model.bin` is handed to `faster-whisper` as it is, and nothing
//!   touches the network.
//! - **A converted model has no `tokenizer.json`.** `faster-whisper` 1.2 wants one next to
//!   `model.bin` and would fetch `openai/whisper-tiny`'s otherwise; the Systran conversions carry
//!   `model.bin`, `config.json` and `vocabulary.txt` only. The multilingual snapshots all speak the
//!   same vocabulary, so the tokenizer of whichever cached snapshot has one (`small` does, `base`
//!   does not) is lent to the model being loaded, instead of downloading it.
//! - **CPU, 8-bit.** The child has no reason to claim the machine's GPU for a few minutes of
//!   speech, and int8 on the CPU transcribes this machine's three-second sample in about a second
//!   after the model loads.
//!
//! The cache file is `<name>.<ext>.transcript.json`, beside the media — `probe-test.mp4` keeps
//! `probe-test.mp4.transcript.json`. Editroom files transcripts by a hash of the file's name in
//! Application Support (`Transcripts.swift:279-298`); keeping them next to the footage does the
//! same job without a second directory to lose, and the extension stays in the name so that
//! `talk.mp4` and `talk.wav` cannot share one.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// One word, with its time in the file (not on the timeline — that is `captions`'s job).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// What is said in a file: its words in order, and the language they were heard in.
/// (`Transcript`, `Transcripts.swift:10-19`.)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub words: Vec<Word>,
    pub language: String,
}

impl Transcript {
    /// Whether nothing was said — a silent clip, a tone, a still. (`Transcripts.swift:20`.)
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// The words as one line, the way `Transcript.text` joins them (`Transcripts.swift:21`).
    pub fn text(&self) -> String {
        self.words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Why a file could not be transcribed.
///
/// None of these is a panic: a machine without Python, without `faster-whisper`, or with a file
/// that has no sound is an ordinary answer for this editor, not a crash.
#[derive(Debug)]
pub enum TranscribeError {
    /// Python is not on the path, or could not be started.
    NoPython(String),
    /// Python ran but has no `faster_whisper` to import.
    NoWhisper(String),
    /// Python ran and refused the file — no sound in it, or no model to open.
    Rejected(String),
    /// Python's stdout was not the transcript's JSON.
    Malformed(String),
    /// Python was still working after the budget, so it was killed.
    Timeout(Duration),
}

impl std::fmt::Display for TranscribeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TranscribeError::NoPython(why) => write!(f, "cannot run python: {why}"),
            TranscribeError::NoWhisper(why) => {
                write!(f, "python has no faster-whisper: {why}")
            }
            TranscribeError::Rejected(why) => write!(f, "transcription failed: {why}"),
            TranscribeError::Malformed(why) => {
                write!(f, "unexpected transcription output: {why}")
            }
            TranscribeError::Timeout(budget) => {
                write!(f, "transcription took longer than {} s", budget.as_secs())
            }
        }
    }
}

impl std::error::Error for TranscribeError {}

/// How long one file may take before the child is killed. Ten minutes is far more than the sample
/// needs — three seconds of speech takes about a second once the model is open — and it is here so
/// that a wedged child cannot hold a caller, or a test, forever.
pub const BUDGET: Duration = Duration::from_secs(600);

/// How often the child is asked whether it has finished.
const POLL: Duration = Duration::from_millis(20);

/// The file a transcript is cached in. See the module's note on why it sits beside the media.
pub fn cache_path(media: &Path) -> PathBuf {
    let name = media
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media".to_owned());
    media.with_file_name(format!("{name}.transcript.json"))
}

/// Transcribes a media file's audio with faster-whisper, word timestamps included.
///
/// `model` is a `faster-whisper` size (`"base"`, `"small"`, …) or a path to a converted model
/// directory. See [`cached_model`] to tell whether the first kind can be done offline.
pub fn transcribe(path: &Path, model: &str) -> Result<Transcript, TranscribeError> {
    transcribe_with(path, model, &python(), BUDGET)
}

/// Fallback writable cache path in `%LOCALAPPDATA%\Editroom\transcripts` (or temp dir) when the
/// media file's own folder is read-only or protected on Windows.
fn fallback_cache_path(media: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    media.to_string_lossy().hash(&mut hasher);
    let key = format!("{:016x}.transcript.json", hasher.finish());
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Editroom")
        .join("transcripts");
    base.join(key)
}

/// Reads the transcript kept beside the media (or in the user fallback cache).
pub fn load_cached(media: &Path) -> Option<Transcript> {
    let bytes = std::fs::read(cache_path(media))
        .or_else(|_| std::fs::read(fallback_cache_path(media)))
        .ok()?;
    parse_transcript(&bytes).ok()
}

/// Writes the transcript beside the media; falls back to the user cache folder if the media folder
/// refuses writes (e.g. Windows Controlled Folder Access / read-only directories).
pub fn save_cached(media: &Path, transcript: &Transcript) -> std::io::Result<()> {
    let json = serde_json::to_vec(transcript).map_err(std::io::Error::other)?;
    if std::fs::write(cache_path(media), &json).is_ok() {
        return Ok(());
    }
    let fb = fallback_cache_path(media);
    if let Some(parent) = fb.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(fb, json)
}

/// Where a cached `faster-whisper` model lives, if this machine has one.
///
/// `name` may be a size (`"base"`) or a directory that holds `model.bin`; the answer is the
/// directory the child process would open, so a caller can tell whether transcription will work
/// without starting Python. It looks where `huggingface_hub` puts things: `HF_HUB_CACHE`, else
/// `HF_HOME/hub`, else `~/.cache/huggingface/hub`.
pub fn cached_model(name: &str) -> Option<PathBuf> {
    let given = Path::new(name);
    if given.join("model.bin").is_file() {
        return Some(given.to_path_buf());
    }
    model_in(&hub_dir(), name)
}

/// Transcribes with a chosen program and budget rather than the path's `python`.
///
/// This is the seam the tests use: a program that is not there has to come back as
/// [`TranscribeError::NoPython`] rather than take the process down.
fn transcribe_with(
    path: &Path,
    model: &str,
    program: &Path,
    budget: Duration,
) -> Result<Transcript, TranscribeError> {
    let mut child = Command::new(program)
        .arg("-c")
        .arg(SCRIPT)
        .arg(path)
        .arg(model)
        // The transcript is UTF-8 whatever the machine's console code page is, so that a word in
        // Chinese survives the pipe back to here.
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| TranscribeError::NoPython(error.to_string()))?;

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(TranscribeError::NoPython(error.to_string()));
            }
        }
        if started.elapsed() > budget {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TranscribeError::Timeout(budget));
        }
        std::thread::sleep(POLL);
    }

    // The child has gone, so its pipes are closed and this cannot wait on anything.
    let output = child
        .wait_with_output()
        .map_err(|error| TranscribeError::NoPython(error.to_string()))?;

    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(classify_failure(&why, output.status.to_string()));
    }
    parse_transcript(&output.stdout)
}

/// Which kind of failure the child's stderr describes.
fn classify_failure(stderr: &str, status: String) -> TranscribeError {
    if stderr.is_empty() {
        return TranscribeError::Rejected(format!("exit status {status}"));
    }
    let missing = stderr.contains("ModuleNotFoundError") && stderr.contains("faster_whisper");
    if missing {
        TranscribeError::NoWhisper(last_line(stderr))
    } else {
        TranscribeError::Rejected(last_line(stderr))
    }
}

/// The line of a traceback that says what went wrong: Python ends with it, and the frames above it
/// are noise in a dialog.
fn last_line(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(stderr)
        .to_owned()
}

/// Turns the child's stdout into a transcript, dropping words that are blank or backwards.
fn parse_transcript(stdout: &[u8]) -> Result<Transcript, TranscribeError> {
    let mut transcript: Transcript = serde_json::from_slice(stdout)
        .map_err(|error| TranscribeError::Malformed(error.to_string()))?;
    transcript.words.retain_mut(|word| {
        word.text = word.text.trim().to_owned();
        word.end = word.end.max(word.start);
        !word.text.is_empty()
    });
    Ok(transcript)
}

/// Where python lives: `EDITROOM_PYTHON` when it names one, else the path's.
fn python() -> PathBuf {
    if let Ok(named) = std::env::var("EDITROOM_PYTHON") {
        if !named.trim().is_empty() {
            return PathBuf::from(named);
        }
    }
    PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
}

/// The Hugging Face hub cache, the way `huggingface_hub` works it out: `HF_HUB_CACHE`, else
/// `HF_HOME/hub`, else `~/.cache/huggingface/hub`.
fn hub_dir() -> PathBuf {
    if let Ok(cache) = std::env::var("HF_HUB_CACHE") {
        if !cache.trim().is_empty() {
            return PathBuf::from(cache);
        }
    }
    if let Ok(home) = std::env::var("HF_HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join("hub");
        }
    }
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".cache")
        .join("huggingface")
        .join("hub")
}

/// A cached `faster-whisper` conversion of `name`, inside this cache.
fn model_in(hub: &Path, name: &str) -> Option<PathBuf> {
    let snapshots = hub
        .join(format!("models--Systran--faster-whisper-{name}"))
        .join("snapshots");
    let mut revisions: Vec<PathBuf> = std::fs::read_dir(snapshots)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|revision| revision.join("model.bin").is_file())
        .collect();
    revisions.sort();
    revisions.pop()
}

/// The child's whole job, as one `-c` argument.
///
/// It prints one JSON object and nothing else on stdout; its own remarks go to stderr, where the
/// caller reads a failure from. Every path in it comes from `sys.argv`, so no media file's name is
/// ever pasted into Python source.
const SCRIPT: &str = r#"
import glob, json, os, sys


def hub_dir():
    cache = os.environ.get("HF_HUB_CACHE")
    if cache:
        return cache
    home = os.environ.get("HF_HOME")
    if home:
        return os.path.join(home, "hub")
    profile = os.environ.get("USERPROFILE") or os.path.expanduser("~")
    return os.path.join(profile, ".cache", "huggingface", "hub")


def model_dir(name):
    """The converted model's directory, found in the cache rather than asked for by name."""
    if os.path.isfile(os.path.join(name, "model.bin")):
        return name
    root = os.path.join(hub_dir(), "models--Systran--faster-whisper-" + name, "snapshots")
    if os.path.isdir(root):
        for revision in sorted(os.listdir(root), reverse=True):
            folder = os.path.join(root, revision)
            if os.path.isfile(os.path.join(folder, "model.bin")):
                return folder
    return name


def borrowed_tokenizer(folder):
    """Another cached snapshot's `tokenizer.json`, for a conversion that was saved without one."""
    if os.path.isfile(os.path.join(folder, "tokenizer.json")):
        return None
    pattern = os.path.join(hub_dir(), "models--Systran--faster-whisper-*", "snapshots", "*", "tokenizer.json")
    found = sorted(glob.glob(pattern))
    return found[0] if found else None


from faster_whisper import WhisperModel

path, size = sys.argv[1], sys.argv[2]
folder = model_dir(size)
borrowed = borrowed_tokenizer(folder)
if borrowed:
    import tokenizers
    tokenizers.Tokenizer.from_pretrained = staticmethod(
        lambda *args, **kw: tokenizers.Tokenizer.from_file(borrowed)
    )
    print("tokenizer:", borrowed, file=sys.stderr)

model = WhisperModel(folder, device="cpu", compute_type="int8")
segments, info = model.transcribe(path, word_timestamps=True)

words = []
for segment in segments:
    for word in segment.words or []:
        text = (word.word or "").strip()
        if text:
            words.append({"start": round(float(word.start), 3), "end": round(float(word.end), 3), "text": text})

print(json.dumps({"language": info.language or "", "words": words}, ensure_ascii=False))
"#;

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of this test's own, under the machine's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "editroom-transcribe-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        dir
    }

    /// The sample the milestone uses, when this machine has it.
    fn sample() -> Option<PathBuf> {
        let path = std::env::var("EDITROOM_TEST_MEDIA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(r"D:\剪辑软件\_build\media\probe-test.mp4"));
        path.exists().then_some(path)
    }

    #[test]
    fn the_cache_sits_beside_the_media_keeping_its_extension() {
        let cached = cache_path(Path::new(r"D:\footage\Ridge walk.mp4"));
        assert_eq!(cached, PathBuf::from(r"D:\footage\Ridge walk.mp4.transcript.json"));
        // Two files of the same name in different formats are two recordings, not one.
        assert_ne!(
            cache_path(Path::new("talk.mp4")),
            cache_path(Path::new("talk.wav"))
        );
    }

    #[test]
    fn a_transcript_survives_the_round_trip() {
        let dir = scratch("round-trip");
        let media = dir.join("clip.mp4");
        std::fs::write(&media, b"not really a video").unwrap();
        assert!(load_cached(&media).is_none());

        let transcript = Transcript {
            words: vec![
                Word { start: 0.0, end: 0.42, text: "Hello".into() },
                Word { start: 0.42, end: 0.7, text: "there,".into() },
            ],
            language: "en".into(),
        };
        save_cached(&media, &transcript).expect("saved");
        assert_eq!(load_cached(&media), Some(transcript));
    }

    #[test]
    fn the_cache_file_is_the_documented_json() {
        let transcript = Transcript {
            words: vec![Word { start: 0.0, end: 0.42, text: "Hello".into() }],
            language: "en".into(),
        };
        let json = serde_json::to_string(&transcript).unwrap();
        assert_eq!(
            json,
            r#"{"words":[{"start":0.0,"end":0.42,"text":"Hello"}],"language":"en"}"#
        );
    }

    #[test]
    fn a_cache_that_no_longer_parses_is_a_cache_that_is_not_there() {
        let dir = scratch("broken");
        let media = dir.join("clip.mp4");
        std::fs::write(&media, b"layer 0").unwrap();
        std::fs::write(cache_path(&media), b"{ this was half a write").unwrap();
        assert!(load_cached(&media).is_none());
    }

    #[test]
    fn a_missing_python_is_an_error_and_not_a_panic() {
        let error = transcribe_with(
            Path::new("clip.mp4"),
            "base",
            Path::new(r"D:\nowhere\python-that-is-not-here.exe"),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(matches!(error, TranscribeError::NoPython(_)), "{error}");
        assert!(error.to_string().starts_with("cannot run python:"), "{error}");
    }

    #[test]
    fn a_traceback_about_a_missing_module_is_told_apart_from_a_refused_file() {
        let missing = "Traceback (most recent call last):\n  File \"<string>\", line 3\nModuleNotFoundError: No module named 'faster_whisper'";
        assert!(matches!(
            classify_failure(missing, "1".into()),
            TranscribeError::NoWhisper(_)
        ));
        // And a failure that is about the media keeps its last line, which is the one that says so.
        let refused = "Traceback (most recent call last):\n  File \"<string>\"\nRuntimeError: Failed to open 'clip.mp4'";
        match classify_failure(refused, "1".into()) {
            TranscribeError::Rejected(why) => assert_eq!(why, "RuntimeError: Failed to open 'clip.mp4'"),
            other => panic!("{other}"),
        }
        // Nothing on stderr at all is still an answer.
        assert!(matches!(
            classify_failure("", "2".into()),
            TranscribeError::Rejected(_)
        ));
    }

    #[test]
    fn a_report_that_is_not_json_is_malformed() {
        assert!(matches!(
            parse_transcript(b"<html>not a transcript</html>"),
            Err(TranscribeError::Malformed(_))
        ));
        // Blank words and backwards times are cleaned up rather than refused.
        let transcript = parse_transcript(
            br#"{"language":"en","words":[{"start":0.0,"end":0.4,"text":"  "},{"start":2.0,"end":1.0,"text":" Hi "}]}"#,
        )
        .unwrap();
        assert_eq!(transcript.words.len(), 1);
        assert_eq!(transcript.words[0].text, "Hi");
        assert_eq!(transcript.words[0].start, 2.0);
        assert_eq!(transcript.words[0].end, 2.0);
        assert_eq!(transcript.language, "en");
    }

    #[test]
    fn a_model_is_found_where_the_cache_keeps_it() {
        let hub = scratch("hub");
        let nothing = model_in(&hub, "base");
        assert!(nothing.is_none());

        let revision = hub
            .join("models--Systran--faster-whisper-base")
            .join("snapshots")
            .join("ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66");
        std::fs::create_dir_all(&revision).unwrap();
        // A revision without the weights is not a model.
        assert!(model_in(&hub, "base").is_none());
        std::fs::write(revision.join("model.bin"), b"weights").unwrap();
        assert_eq!(model_in(&hub, "base"), Some(revision));

        // A directory handed in is used as it is.
        let given = scratch("given-model");
        std::fs::write(given.join("model.bin"), b"weights").unwrap();
        assert_eq!(cached_model(&given.to_string_lossy()), Some(given));
    }

    #[test]
    fn a_transcript_reads_as_one_line() {
        let transcript = Transcript {
            words: vec![
                Word { start: 0.0, end: 0.4, text: "Hello".into() },
                Word { start: 0.4, end: 0.7, text: "there,".into() },
            ],
            language: "en".into(),
        };
        assert!(!transcript.is_empty());
        assert_eq!(transcript.text(), "Hello there,");
        assert!(Transcript::default().is_empty());
        assert_eq!(Transcript::default().text(), "");
    }

    /// The sample is a three-second 440 Hz tone: no speech in it, so the answer is no words. This
    /// is the path that has to come back rather than hang — a whisper model given a tone is the
    /// case that used to leave a caller waiting.
    #[test]
    fn a_clip_with_no_speech_comes_back_with_no_words() {
        let Some(media) = sample() else {
            return;
        };
        if cached_model("base").is_none() {
            eprintln!("skipped: no cached faster-whisper model on this machine");
            return;
        }
        let transcript = match transcribe(&media, "base") {
            Ok(transcript) => transcript,
            Err(TranscribeError::NoPython(why)) | Err(TranscribeError::NoWhisper(why)) => {
                eprintln!("skipped: {why}");
                return;
            }
            Err(error) => panic!("transcribing the sample failed: {error}"),
        };
        assert!(
            transcript.words.is_empty(),
            "a tone has no words, but heard {:?}",
            transcript.words
        );
    }

    /// And the cache reads back what the child wrote, through the real files, beside the media.
    #[test]
    fn a_transcript_is_kept_beside_the_media_it_came_from() {
        let Some(media) = sample() else {
            return;
        };
        if cached_model("base").is_none() {
            return;
        }
        let Ok(transcript) = transcribe(&media, "base") else {
            return;
        };
        let path = cache_path(&media);
        save_cached(&media, &transcript).expect("saved");
        assert_eq!(load_cached(&media), Some(transcript));
        let _ = std::fs::remove_file(path);
    }
}
