//! Reading and writing a `.room` project, and keeping its media findable when the project moves.
//!
//! Two behaviours from the Swift source are reproduced here:
//!
//! - Saving stamps a `relativePath` on every asset and folder, relative to the project's own folder
//!   (`Project.swift:440`).
//! - Opening looks for missing media through that relative path, and rewrites the asset's path and
//!   every clip that uses it when the file is found in its new place (`Project.swift:460`).

use std::path::{Component, Path, PathBuf};

use super::clip::Clip;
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
    let dir = path.parent().unwrap_or(Path::new("."));
    stamp_relative_paths(project, dir);
    let document = SavedDocument::new(project.clone());
    let text = document.to_json()?;
    std::fs::write(path, text)?;
    Ok(())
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
