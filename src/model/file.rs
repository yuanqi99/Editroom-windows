//! Reading and writing a `.room` project, and keeping its media findable when the project moves.
//!
//! Two behaviours from the Swift source are reproduced here:
//!
//! - Saving stamps a `relativePath` on every asset and folder, relative to the project's own folder
//!   (`Project.swift:440`).
//! - Opening looks for missing media through that relative path, and rewrites the asset's path and
//!   every clip that uses it when the file is found in its new place (`Project.swift:460`).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use super::clip::Clip;
use super::id::Uuid;
use super::project::{MediaAsset, MediaFolder, Project, SavedDocument};

/// What went wrong reading or writing a project.
#[derive(Debug)]
pub enum FileError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Io(error) => write!(f, "{error}"),
            FileError::Json(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for FileError {}

impl From<std::io::Error> for FileError {
    fn from(error: std::io::Error) -> Self {
        FileError::Io(error)
    }
}

impl From<serde_json::Error> for FileError {
    fn from(error: serde_json::Error) -> Self {
        FileError::Json(error)
    }
}

/// A path relative to `base`, written with `..` where it climbs: what `stampRelativePaths` stores.
pub fn relative_to(path: &Path, base: &Path) -> Option<String> {
    let path: Vec<Component<'_>> = path.components().collect();
    let base: Vec<Component<'_>> = base.components().collect();
    // Windows compares drive letters case-insensitively; keep the comparison the same on both.
    let same = |a: &Component<'_>, b: &Component<'_>| {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    };
    let common = path
        .iter()
        .zip(base.iter())
        .take_while(|(a, b)| same(a, b))
        .count();
    if common == 0 {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base.len() {
        parts.push("..".to_owned());
    }
    for part in &path[common..] {
        parts.push(part.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// Joins a stamped relative path back onto the project's folder.
pub fn resolve_relative(relative: &str, base: &Path) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            other => path.push(other),
        }
    }
    path
}

/// Stamps every asset and folder with its path relative to the project's folder.
/// (`Project.swift:440`.)
pub fn stamp_relative_paths(project: &mut Project, project_dir: &Path) {
    for asset in &mut project.assets {
        asset.relative_path = relative_to(Path::new(&asset.path), project_dir);
    }
    if let Some(folders) = &mut project.folders {
        for folder in folders {
            folder.relative_path = relative_to(Path::new(&folder.path), project_dir);
        }
    }
}

/// How many media files were found again under the project's folder.
/// (`Project.swift:460`.)
pub fn resolve_moved_media(project: &mut Project, project_dir: &Path) -> usize {
    let mut found = 0;
    // Folders first: a folder that moved takes its media with it. The moves are collected before
    // they are applied, so the borrow of the folder list ends first.
    let mut folder_moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    if let Some(folders) = &mut project.folders {
        for folder in folders.iter_mut() {
            if Path::new(&folder.path).exists() {
                continue;
            }
            let Some(relative) = folder.relative_path.clone() else {
                continue;
            };
            let candidate = resolve_relative(&relative, project_dir);
            if candidate.is_dir() {
                let old = PathBuf::from(&folder.path);
                folder.path = candidate.to_string_lossy().into_owned();
                folder_moves.push((old, candidate));
                found += 1;
            }
        }
    }
    for (old, new) in folder_moves {
        move_paths(project, &old, &new);
    }
    let mut moves: Vec<(String, String)> = Vec::new();
    for asset in &mut project.assets {
        if Path::new(&asset.path).exists() {
            continue;
        }
        let Some(relative) = asset.relative_path.clone() else {
            continue;
        };
        let candidate = resolve_relative(&relative, project_dir);
        if candidate.is_file() {
            let old = asset.path.clone();
            asset.path = candidate.to_string_lossy().into_owned();
            asset.relative_path = relative_to(&candidate, project_dir);
            moves.push((old, asset.path.clone()));
            found += 1;
        }
    }
    // Anything else that pointed at the old path follows the file.
    for (old, new) in moves {
        rewrite_paths(project, &old, &new);
    }
    found
}

/// Rewrites every asset and folder under `old` to be under `new`.
fn move_paths(project: &mut Project, old: &Path, new: &Path) {
    let old_prefix = old.to_string_lossy().replace('\\', "/");
    let new_prefix = new.to_string_lossy().replace('\\', "/");
    for asset in &mut project.assets {
        let path = asset.path.replace('\\', "/");
        if let Some(rest) = path.strip_prefix(&old_prefix) {
            asset.path = format!("{new_prefix}{rest}");
        }
    }
    if let Some(folders) = &mut project.folders {
        for folder in folders {
            let path = folder.path.replace('\\', "/");
            if let Some(rest) = path.strip_prefix(&old_prefix) {
                folder.path = format!("{new_prefix}{rest}");
            }
        }
    }
    if let Some(hidden) = &mut project.hidden_media {
        for prefix in hidden {
            let path = prefix.replace('\\', "/");
            if let Some(rest) = path.strip_prefix(&old_prefix) {
                *prefix = format!("{new_prefix}{rest}");
            }
        }
    }
}

fn rewrite_paths(project: &mut Project, old: &str, new: &str) {
    if old == new {
        return;
    }
    if let Some(hidden) = &mut project.hidden_media {
        for prefix in hidden {
            if prefix == old {
                *prefix = new.to_owned();
            }
        }
    }
}

/// Reads a project. Its media is looked for beside it when the saved paths no longer exist.
pub fn load(path: &Path) -> Result<SavedDocument, FileError> {
    let bytes = std::fs::read(path)?;
    let mut document = SavedDocument::from_json(&bytes)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    resolve_moved_media(&mut document.project, dir);
    Ok(document)
}

/// Writes a project, stamping relative paths first so it moves with its media.
pub fn save(path: &Path, project: &mut Project) -> Result<(), FileError> {
    let mut document = SavedDocument::new(project.clone());
    stamp_relative_paths(&mut document.project, parent_dir(path));
    atomic_write(path, document.to_json()?.as_bytes())?;
    *project = document.project;
    Ok(())
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = parent_dir(path).join(format!(".editroom-{}.tmp", Uuid::new()));
    let temp_attempt = (|| -> io::Result<()> {
        let mut file = File::create_new(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // On Windows, Defender / Search Indexer / Explorer can briefly lock a freshly written or
        // target `.room` file for a few milliseconds, causing `MoveFileExW` to fail with
        // `ERROR_ACCESS_DENIED` (os error 5). Retry briefly before giving up.
        let mut last_err = None;
        for attempt in 0..5 {
            match fs::rename(&temp, path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied && attempt < 4 => {
                    last_err = Some(err);
                    thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1)));
                }
                Err(err) => {
                    last_err = Some(err);
                    break;
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
    })();
    match temp_attempt {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            // If temp-file creation or atomic replace hit PermissionDenied (e.g. restricted ACLs
            // that allow modifying the target file but forbid sibling temp creation/delete, or a
            // persistent antivirus rename lock), fall back to direct in-place write.
            if err.kind() == io::ErrorKind::PermissionDenied {
                for attempt in 0..4 {
                    match fs::write(path, bytes) {
                        Ok(()) => return Ok(()),
                        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempt < 3 => {
                            thread::sleep(std::time::Duration::from_millis(30 * (attempt + 1)));
                        }
                        Err(_) => break,
                    }
                }
            }
            Err(err)
        }
    }
}

/// A recovery copy is independent of the manually saved .room file.
#[derive(Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct RecoveryDraft {
    pub id: Uuid,
    pub path: Option<PathBuf>,
    pub label: Option<String>,
    pub document: SavedDocument,
}

impl RecoveryDraft {
    pub fn new(id: Uuid, path: Option<PathBuf>, label: Option<String>, project: Project) -> Self {
        let path = path.map(|path| std::path::absolute(&path).unwrap_or(path));
        Self {
            id,
            path,
            label,
            document: SavedDocument::new(project),
        }
    }
}

enum RecoveryJob {
    Snapshot(Vec<RecoveryDraft>),
    Remove(Uuid),
}

/// Serialises draft writes and deletions off the UI thread. Each draft is locked so a second
/// instance cannot reopen it while its owner is editing it.
pub struct RecoveryWriter {
    jobs: Option<SyncSender<RecoveryJob>>,
    errors: Receiver<String>,
    worker: Option<JoinHandle<()>>,
}

impl RecoveryWriter {
    pub fn directory() -> Option<PathBuf> {
        Self::candidate_directories().into_iter().next()
    }

    /// Ordered recovery directories to try if the primary `%LOCALAPPDATA%` path is read-only or
    /// blocked by Windows Defender Controlled Folder Access / restricted sandbox tokens.
    pub fn candidate_directories() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(p) = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_STATE_HOME"))
            .filter(|p| !p.is_empty())
        {
            dirs.push(PathBuf::from(p).join("Editroom").join("Recovery"));
        }
        if let Some(p) = std::env::var_os("APPDATA").filter(|p| !p.is_empty()) {
            dirs.push(PathBuf::from(p).join("Editroom").join("Recovery"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            dirs.push(parent.join(".editroom-recovery"));
        }
        dirs.push(std::env::temp_dir().join("Editroom-Recovery"));
        dirs
    }

    pub fn open(directory: PathBuf) -> io::Result<(Self, Vec<RecoveryDraft>)> {
        fs::create_dir_all(&directory)?;
        // Verify actual write permission (an existing directory can still be read-only under
        // restricted tokens or Windows Controlled Folder Access).
        let probe = directory.join(format!(".write-probe-{}", std::process::id()));
        fs::write(&probe, b"ok")?;
        let _ = fs::remove_file(&probe);
        let mut leases = HashMap::new();
        let mut drafts = Vec::new();
        for entry in fs::read_dir(&directory)?.filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| Uuid::parse(&stem.to_string_lossy())) else {
                continue;
            };
            match Self::recover(&directory, id, &path) {
                Ok(Some((lease, draft))) => {
                    leases.insert(id, lease);
                    drafts.push(draft);
                }
                Ok(None) => {}
                Err(error) => eprintln!("could not read recovery draft {}: {error}", path.display()),
            }
        }
        drafts.sort_by_key(|draft| draft.id);
        let (jobs, pending) = mpsc::sync_channel(1);
        let (on_error, errors) = mpsc::channel();
        let mut saved: HashMap<_, _> = drafts.iter().map(|draft| (draft.id, draft.clone())).collect();
        let worker = thread::Builder::new().name("editroom-recovery".into()).spawn(move || {
            let mut reported_error = None;
            while let Ok(job) = pending.recv() {
                let mut failure = None;
                match job {
                    RecoveryJob::Snapshot(drafts) => {
                        for draft in drafts {
                            if saved.get(&draft.id) == Some(&draft) {
                                continue;
                            }
                            let id = draft.id;
                            match Self::write_draft(&directory, &mut leases, &draft) {
                                Ok(()) => { saved.insert(id, draft); }
                                Err(error) => { failure = Some(error.to_string()); }
                            }
                        }
                    }
                    RecoveryJob::Remove(id) => {
                        saved.remove(&id);
                        if leases.contains_key(&id) {
                            match Self::remove_file(&Self::draft_path(&directory, id)) {
                                Ok(()) => {
                                    leases.remove(&id);
                                    failure = Self::remove_file(&Self::lease_path(&directory, id))
                                        .err().map(|error| error.to_string());
                                }
                                Err(error) => {
                                    failure = Some(error.to_string());
                                }
                            }
                        }
                    }
                }
                if let Some(error) = failure.as_ref().filter(|_| failure != reported_error) {
                    let _ = on_error.send(error.clone());
                }
                reported_error = failure;
            }
        })?;
        Ok((Self { jobs: Some(jobs), errors, worker: Some(worker) }, drafts))
    }

    fn draft_path(directory: &Path, id: Uuid) -> PathBuf {
        directory.join(format!("{id}.json"))
    }

    fn lease_path(directory: &Path, id: Uuid) -> PathBuf {
        directory.join(format!("{id}.lock"))
    }

    fn lease(directory: &Path, id: Uuid) -> io::Result<Option<File>> {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(Self::lease_path(directory, id))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    fn recover(directory: &Path, id: Uuid, path: &Path) -> Result<Option<(File, RecoveryDraft)>, FileError> {
        let Some(lease) = Self::lease(directory, id)? else { return Ok(None); };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let draft: RecoveryDraft = serde_json::from_slice(&bytes)?;
        if draft.id != id {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "recovery project identifier does not match its file").into());
        }
        Ok(Some((lease, draft)))
    }

    fn write_draft(directory: &Path, leases: &mut HashMap<Uuid, File>, draft: &RecoveryDraft) -> Result<(), FileError> {
        if let std::collections::hash_map::Entry::Vacant(entry) = leases.entry(draft.id) {
            let lease = Self::lease(directory, draft.id)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::WouldBlock, "recovery project is open in another instance")
            })?;
            entry.insert(lease);
        }
        atomic_write(&Self::draft_path(directory, draft.id), &serde_json::to_vec(draft)?)?;
        Ok(())
    }

    fn remove_file(path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn snapshot(&self, drafts: Vec<RecoveryDraft>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(RecoveryJob::Snapshot(drafts));
        }
    }

    pub fn remove(&self, id: Uuid) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(RecoveryJob::Remove(id));
        }
    }

    pub fn error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

impl Drop for RecoveryWriter {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Every clip that plays `asset`, which the timeline needs to know when a file goes away.
pub fn clips_of<'a>(project: &'a Project, asset: &MediaAsset) -> Vec<&'a Clip> {
    let id = asset.id;
    project
        .clips
        .iter()
        .filter(|clip| clip.asset_id == Some(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_survives_restart_without_replacing_the_manual_project() {
        let dir = std::env::temp_dir().join(format!("editroom-recovery-test-{}", super::super::id::Uuid::new()));
        std::fs::create_dir(&dir).unwrap();
        let manual_path = dir.join("manual.room");
        let recovery_dir = dir.join("Recovery");
        let mut manual = Project::default();
        manual.width = 1920;
        save(&manual_path, &mut manual).unwrap();
        let id = super::super::id::Uuid::new();
        let mut edited = manual.clone();
        edited.width = 1080;
        let (writer, drafts) = RecoveryWriter::open(recovery_dir.clone()).unwrap();
        assert!(drafts.is_empty());
        writer.snapshot(vec![RecoveryDraft::new(id, Some(manual_path.clone()), None, edited)]);
        drop(writer);

        let (writer, drafts) = RecoveryWriter::open(recovery_dir.clone()).unwrap();
        assert_eq!(load(&manual_path).unwrap().project.width, 1920);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].document.project.width, 1080);
        assert_eq!(drafts[0].path.as_deref(), Some(manual_path.as_path()));
        let (another, drafts) = RecoveryWriter::open(recovery_dir.clone()).unwrap();
        assert!(drafts.is_empty(), "a draft restored in one instance must stay there");
        drop(another);
        writer.remove(id);
        drop(writer);
        assert!(RecoveryWriter::open(recovery_dir.clone()).unwrap().1.is_empty());
        std::fs::remove_file(&manual_path).unwrap();
        std::fs::remove_dir(recovery_dir).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_failed_save_leaves_the_projects_media_paths_unchanged() {
        let dir = std::env::temp_dir().join(format!("editroom-save-{}", super::super::id::Uuid::new()));
        std::fs::create_dir(&dir).unwrap();
        let mut project = Project::default();
        project.assets.push(MediaAsset {
            id: super::super::id::Uuid::new(),
            path: dir.join("shot.mp4").to_string_lossy().into_owned(),
            relative_path: Some("old/shot.mp4".into()),
            playable_path: None,
            name: "Shot".into(),
            kind: super::super::project::MediaKind::Video,
            duration: 1.0,
            width: 1280,
            height: 720,
            fps: 30.0,
            has_audio: false,
            bookmark: None,
        });
        let result = save(&dir, &mut project);
        std::fs::remove_dir(&dir).unwrap();
        assert!(result.is_err());
        assert_eq!(project.assets[0].relative_path.as_deref(), Some("old/shot.mp4"));
    }

    #[test]
    fn relative_paths_climb_out() {
        let base = Path::new(r"D:\work\project");
        let asset = Path::new(r"D:\work\project\footage\a_main.mp4");
        assert_eq!(
            relative_to(asset, base).as_deref(),
            Some("footage/a_main.mp4")
        );
        let outside = Path::new(r"D:\work\shared\music.wav");
        assert_eq!(
            relative_to(outside, base).as_deref(),
            Some("../shared/music.wav")
        );
        assert_eq!(resolve_relative("../shared/music.wav", base), outside);
    }

    #[test]
    fn stamping_then_resolving_finds_a_moved_project() {
        let mut project = Project::default();
        project.assets.push(MediaAsset {
            id: super::super::id::Uuid::new(),
            path: "/old/place/footage/a.mp4".into(),
            relative_path: None,
            playable_path: None,
            name: "a".into(),
            kind: super::super::project::MediaKind::Video,
            duration: 4.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            bookmark: None,
        });
        let dir = Path::new("/new/place");
        stamp_relative_paths(&mut project, Path::new("/old/place"));
        assert_eq!(
            project.assets[0].relative_path.as_deref(),
            Some("footage/a.mp4")
        );
        // The file is not there, so nothing is found; the relative path still points at it.
        assert_eq!(resolve_moved_media(&mut project, dir), 0);
        assert_eq!(
            resolve_relative(
                project.assets[0].relative_path.as_deref().unwrap(),
                dir
            ),
            Path::new("/new/place/footage/a.mp4")
        );
    }
}
