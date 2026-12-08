//! 根目录内的回收站：删除即移动到根目录下的隐藏目录，可恢复或彻底清除。

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use nas_protocol::{FileKind, TrashEntry};
use serde::{Deserialize, Serialize};

use crate::{FileError, Root, TRASH_DIR};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Metadata {
    id: String,
    original_path: String,
    name: String,
    kind: FileKind,
    size: u64,
    deleted_at: i64,
}

pub(crate) fn move_in(root: &Root, path: &Path) -> io::Result<TrashEntry> {
    let directory = root.path().join(TRASH_DIR);
    fs::create_dir_all(&directory)?;
    let deleted_at = now();
    let id = format!("{deleted_at}-{:08x}", std::process::id());
    let container = unique_container(&directory, &id)?;
    let entry = root
        .entry_for(path)
        .map_err(|error| io::Error::other(error.to_string()))?;
    fs::rename(path, container.join("entry"))?;
    let metadata = Metadata {
        id: container
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        original_path: entry.path.clone(),
        name: entry.name.clone(),
        kind: entry.kind,
        size: entry.size,
        deleted_at: entry.modified.max(deleted_at),
    };
    fs::write(container.join("meta.json"), serde_json::to_vec(&metadata)?)?;
    Ok(to_entry(
        metadata,
        container
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref(),
    ))
}

fn unique_container(directory: &Path, id: &str) -> io::Result<PathBuf> {
    for attempt in 0..1000u32 {
        let candidate = directory.join(if attempt == 0 {
            id.to_owned()
        } else {
            format!("{id}-{attempt}")
        });
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "回收站条目过多",
    ))
}

pub(crate) fn list(root: &Root) -> io::Result<Vec<TrashEntry>> {
    let directory = root.path().join(TRASH_DIR);
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut items = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| read_metadata(&entry.path()).ok())
        .map(|metadata| to_entry(metadata.clone(), &metadata.id))
        .collect::<Vec<_>>();
    items.sort_by_key(|item| std::cmp::Reverse(item.deleted_at));
    Ok(items)
}

fn read_metadata(container: &Path) -> io::Result<Metadata> {
    serde_json::from_slice(&fs::read(container.join("meta.json"))?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(crate) fn restore(root: &Root, id: &str) -> Result<PathBuf, FileError> {
    let container = container(root, id)?;
    let metadata = read_metadata(&container).map_err(FileError::Io)?;
    let target = root.path().join(&metadata.original_path);
    let parent = target.parent().ok_or(FileError::InvalidPath)?;
    if parent != root.path() {
        let metadata = fs::symlink_metadata(parent)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(FileError::NotDirectory);
        }
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err(FileError::Exists);
    }
    fs::rename(container.join("entry"), &target).map_err(FileError::Io)?;
    fs::remove_dir_all(&container).map_err(FileError::Io)?;
    Ok(target)
}

pub(crate) fn purge(root: &Root, id: &str) -> Result<(), FileError> {
    fs::remove_dir_all(container(root, id)?).map_err(FileError::Io)
}

fn container(root: &Root, id: &str) -> Result<PathBuf, FileError> {
    if id.is_empty() || id.contains('/') || id.contains('\0') || matches!(id, "." | "..") {
        return Err(FileError::InvalidPath);
    }
    let path = root.path().join(TRASH_DIR).join(id);
    if !path.is_dir() {
        return Err(FileError::NotFound);
    }
    Ok(path)
}

fn to_entry(metadata: Metadata, id: &str) -> TrashEntry {
    TrashEntry {
        id: id.to_owned(),
        original_path: metadata.original_path,
        name: metadata.name,
        kind: metadata.kind,
        size: metadata.size,
        deleted_at: metadata.deleted_at,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}
