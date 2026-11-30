//! The recently opened project folders, newest first. They are saved beside
//! the user's settings.

use cudots_core::Config;
use std::path::{Path, PathBuf};

/// Most folders remembered.
const LIMIT: usize = 10;

fn list_path() -> PathBuf {
    Config::default_config_path().with_file_name("recent_projects.json")
}

/// Remembered folders that still exist.
pub fn recent_projects() -> Vec<PathBuf> {
    let mut projects = read(&list_path());
    projects.retain(|folder| folder.is_dir());
    projects
}

/// Moves a folder to the front of the list.
pub fn remember_project(folder: &Path) -> std::io::Result<()> {
    remember(&list_path(), folder)
}

/// Removes a folder from the list. The folder itself is not touched.
pub fn forget_project(folder: &Path) -> std::io::Result<()> {
    let path = list_path();
    let mut projects = read(&path);
    projects.retain(|known| known != folder);
    write(&path, &projects)
}

/// A missing or damaged list reads as empty.
fn read(path: &Path) -> Vec<PathBuf> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn remember(path: &Path, folder: &Path) -> std::io::Result<()> {
    let mut projects = read(path);
    projects.retain(|known| known != folder);
    projects.insert(0, folder.to_path_buf());
    projects.truncate(LIMIT);
    write(path, &projects)
}

fn write(path: &Path, projects: &[PathBuf]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(projects)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_folder_comes_first_without_duplicates() {
        let dir = std::env::temp_dir().join(format!("cudots-recents-{}", std::process::id()));
        let list = dir.join("recent_projects.json");
        assert!(read(&list).is_empty());

        for index in 0..LIMIT + 2 {
            remember(&list, Path::new(&format!("/project-{index}"))).unwrap();
        }
        remember(&list, Path::new("/project-5")).unwrap();

        let projects = read(&list);
        assert_eq!(projects.len(), LIMIT);
        assert_eq!(projects[0], Path::new("/project-5"));
        assert_eq!(projects.iter().filter(|p| **p == projects[0]).count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
