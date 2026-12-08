//! 共享根目录内的文件操作。
//!
//! 所有外部路径都以「相对共享根目录」的形式传入，逐段校验后解析为绝对路径。
//! 为避免通过符号链接逃逸根目录，路径解析只接受真实目录与文件，任何一级
//! 符号链接都会被拒绝。

mod trash;

use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

use nas_protocol::{
    FileEntry, FileKind, ListOrder, ListSort, PreviewKind, PreviewResponse, TrashEntry,
};
use thiserror::Error;

/// 写入与读取时使用的临时目录名，不对用户展示。
pub(crate) const UPLOAD_DIR: &str = ".nas-uploads";
pub(crate) const TRASH_DIR: &str = ".nas-trash";
const PREVIEW_LIMIT: u64 = 64 * 1024;
const COPY_DEPTH_LIMIT: usize = 32;

#[derive(Debug, Error)]
pub enum FileError {
    #[error("路径无效")]
    InvalidPath,
    #[error("不允许访问符号链接")]
    Symlink,
    #[error("目标不存在")]
    NotFound,
    #[error("目标已存在")]
    Exists,
    #[error("目标不是目录")]
    NotDirectory,
    #[error("目标是目录")]
    IsDirectory,
    #[error("跨设备移动不受支持，请改用复制")]
    CrossDevice,
    #[error("文件系统操作失败")]
    Io(#[source] io::Error),
}

impl From<io::Error> for FileError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::AlreadyExists => Self::Exists,
            io::ErrorKind::PermissionDenied => Self::Io(error),
            _ if error.raw_os_error() == Some(18) => Self::CrossDevice,
            _ => Self::Io(error),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Root {
    path: PathBuf,
}

impl Root {
    /// 根目录必须已存在；配置错误应在启动阶段暴露。
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().canonicalize()?;
        if !path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "共享根目录不是目录",
            ));
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 解析用户提供的相对路径，不触碰磁盘。
    fn checked(&self, relative: &str) -> Result<PathBuf, FileError> {
        let trimmed = relative.trim_start_matches('/');
        let mut path = self.path.clone();
        if trimmed.is_empty() {
            return Ok(path);
        }
        for (depth, segment) in trimmed.split('/').enumerate() {
            if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\0') {
                return Err(FileError::InvalidPath);
            }
            if depth == 0 && matches!(segment, UPLOAD_DIR | TRASH_DIR) {
                return Err(FileError::InvalidPath);
            }
            path.push(segment);
        }
        Ok(path)
    }

    /// 校验已存在的路径：逐级 lstat，拒绝符号链接。
    fn verify_existing(&self, path: &Path) -> Result<(), FileError> {
        let mut current = self.path.clone();
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_| FileError::InvalidPath)?;
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(FileError::InvalidPath);
            };
            current.push(name);
            let metadata = std::fs::symlink_metadata(&current)?;
            if metadata.file_type().is_symlink() {
                return Err(FileError::Symlink);
            }
        }
        Ok(())
    }

    /// 校验父目录：父目录必须存在且逐级不是符号链接。
    fn verify_parent(&self, path: &Path) -> Result<(), FileError> {
        let parent = path.parent().ok_or(FileError::InvalidPath)?;
        if parent != self.path {
            self.verify_existing(parent)?;
        }
        Ok(())
    }

    fn entry(&self, path: &Path) -> Result<FileEntry, FileError> {
        let metadata = std::fs::symlink_metadata(path)?;
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let kind = if metadata.file_type().is_symlink() {
            FileKind::Symlink
        } else if metadata.is_dir() {
            FileKind::Directory
        } else if metadata.is_file() {
            FileKind::File
        } else {
            FileKind::Other
        };
        Ok(FileEntry {
            name,
            path: self.relative(path),
            kind,
            size: if metadata.is_file() {
                metadata.len()
            } else {
                0
            },
            modified: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|elapsed| elapsed.as_secs() as i64)
                .unwrap_or(0),
        })
    }

    fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.path)
            .map(|rest| rest.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn list(
        &self,
        relative: &str,
        sort: ListSort,
        order: ListOrder,
        page: u32,
        page_size: u32,
    ) -> Result<(Vec<FileEntry>, u32), FileError> {
        let directory = self.checked(relative)?;
        self.verify_existing(&directory)?;
        if !directory.is_dir() {
            return Err(FileError::NotDirectory);
        }
        let mut entries = std::fs::read_dir(&directory)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name != UPLOAD_DIR && name != TRASH_DIR
            })
            .filter_map(|entry| self.entry(&entry.path()).ok())
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            let ordering = match sort {
                ListSort::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
                ListSort::Size => left.size.cmp(&right.size),
                ListSort::Modified => left.modified.cmp(&right.modified),
            };
            let ordering = ordering.then_with(|| left.name.cmp(&right.name));
            if order == ListOrder::Descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
        let total = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        let page_size = page_size.clamp(1, 200);
        let start = usize::try_from(page.saturating_sub(1)).unwrap_or(0);
        Ok((
            entries
                .into_iter()
                .skip(start * page_size as usize)
                .take(page_size as usize)
                .collect(),
            total,
        ))
    }

    pub fn preview(&self, relative: &str) -> Result<PreviewResponse, FileError> {
        let path = self.checked(relative)?;
        self.verify_existing(&path)?;
        let entry = self.entry(&path)?;
        if entry.kind != FileKind::File {
            return Ok(PreviewResponse {
                entry,
                kind: PreviewKind::Unsupported,
                text: None,
                truncated: false,
            });
        }
        let mut file = std::fs::File::open(&path)?;
        let mut buffer = Vec::new();
        file.by_ref().take(PREVIEW_LIMIT).read_to_end(&mut buffer)?;
        let truncated = file.metadata()?.len() > PREVIEW_LIMIT;
        if let Ok(text) = String::from_utf8(buffer.clone())
            && !text.contains('\0')
        {
            return Ok(PreviewResponse {
                entry,
                kind: PreviewKind::Text,
                text: Some(text),
                truncated,
            });
        }
        Ok(PreviewResponse {
            entry,
            kind: PreviewKind::Binary,
            text: None,
            truncated,
        })
    }

    pub fn mkdir(&self, relative: &str) -> Result<FileEntry, FileError> {
        let path = self.checked(relative)?;
        self.verify_parent(&path)?;
        std::fs::create_dir(&path)?;
        self.entry(&path)
    }

    pub fn rename(&self, relative: &str, name: &str) -> Result<FileEntry, FileError> {
        let source = self.checked(relative)?;
        self.verify_existing(&source)?;
        let target = self.sibling(&source, name)?;
        std::fs::rename(&source, &target)?;
        self.entry(&target)
    }

    fn sibling(&self, source: &Path, name: &str) -> Result<PathBuf, FileError> {
        if name.is_empty()
            || name.contains('/')
            || name.contains('\0')
            || matches!(name, "." | ".." | UPLOAD_DIR | TRASH_DIR)
        {
            return Err(FileError::InvalidPath);
        }
        let parent = source.parent().ok_or(FileError::InvalidPath)?;
        let target = parent.join(name);
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(FileError::Exists);
        }
        Ok(target)
    }

    pub fn move_to(&self, from: &str, to: &str) -> Result<FileEntry, FileError> {
        let source = self.checked(from)?;
        self.verify_existing(&source)?;
        let target = self.checked(to)?;
        self.verify_parent(&target)?;
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(FileError::Exists);
        }
        if target.starts_with(&source) {
            return Err(FileError::InvalidPath);
        }
        std::fs::rename(&source, &target)?;
        self.entry(&target)
    }

    pub fn copy(&self, from: &str, to: &str) -> Result<FileEntry, FileError> {
        let source = self.checked(from)?;
        self.verify_existing(&source)?;
        let target = self.checked(to)?;
        self.verify_parent(&target)?;
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(FileError::Exists);
        }
        if target.starts_with(&source) {
            return Err(FileError::InvalidPath);
        }
        copy_entry(&source, &target, 0)?;
        self.entry(&target)
    }

    /// 删除移入回收站，原路径可以被同名文件重新使用。
    pub fn delete(&self, relative: &str) -> Result<TrashEntry, FileError> {
        let path = self.checked(relative)?;
        if path == self.path {
            return Err(FileError::InvalidPath);
        }
        self.verify_existing(&path)?;
        trash::move_in(self, &path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => FileError::NotFound,
            _ => FileError::Io(error),
        })
    }

    pub fn trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        trash::list(self).map_err(FileError::Io)
    }

    pub fn restore(&self, id: &str) -> Result<FileEntry, FileError> {
        let entry = trash::restore(self, id)?;
        self.entry(&entry)
    }

    pub fn purge(&self, id: &str) -> Result<(), FileError> {
        trash::purge(self, id)
    }

    /// 校验路径仍在根目录内且不是符号链接，返回其条目信息。
    pub fn entry_for(&self, path: &Path) -> Result<FileEntry, FileError> {
        let relative = path
            .strip_prefix(&self.path)
            .map_err(|_| FileError::InvalidPath)?;
        if relative.as_os_str().is_empty() {
            return Err(FileError::InvalidPath);
        }
        self.verify_existing(path)?;
        self.entry(path)
    }

    /// 上传目标路径预检：父目录必须真实存在且不含符号链接，目标不得已存在。
    pub fn upload_target(&self, relative: &str) -> Result<PathBuf, FileError> {
        let target = self.checked(relative)?;
        if target.file_name().is_none() {
            return Err(FileError::InvalidPath);
        }
        self.verify_parent(&target)?;
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(FileError::Exists);
        }
        Ok(target)
    }

    /// 上传临时目录与目标位于同一文件系统，保证提交时可以原子重命名。
    pub fn upload_dir(&self) -> io::Result<PathBuf> {
        let directory = self.path.join(UPLOAD_DIR);
        std::fs::create_dir_all(&directory)?;
        Ok(directory)
    }
}

/// 提交上传前把临时文件刷到磁盘，避免断电后留下内容不完整的目标文件。
pub fn sync_path(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(path)?
        .sync_all()
}

fn copy_entry(source: &Path, target: &Path, depth: usize) -> io::Result<()> {
    if depth > COPY_DEPTH_LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "目录层级过深"));
    }
    let metadata = std::fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "不允许复制符号链接",
        ));
    }
    if metadata.is_dir() {
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &target.join(entry.file_name()), depth + 1)?;
        }
        Ok(())
    } else if metadata.is_file() {
        let mut input = std::fs::File::open(source)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "不支持的文件类型",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root() -> (tempfile::TempDir, Root) {
        let directory = tempfile::tempdir().expect("临时目录");
        let root = Root::new(directory.path()).expect("根目录");
        (directory, root)
    }

    #[test]
    fn rejects_traversal_absolute_escape_and_reserved_directories() {
        for path in [
            "..",
            "../etc",
            "a/../../b",
            ".nas-trash",
            ".nas-uploads/x",
            "a\0b",
        ] {
            let (_dir, root) = root();
            assert!(
                matches!(
                    root.list(path, ListSort::Name, ListOrder::Ascending, 1, 10),
                    Err(FileError::InvalidPath) | Err(FileError::NotFound)
                ),
                "{path}"
            );
        }
        let (dir, root) = root();
        // 前导斜杠会被剥掉，仍在根目录内解析。
        std::fs::create_dir(dir.path().join("inside")).expect("建目录");
        assert!(
            root.list("/inside", ListSort::Name, ListOrder::Ascending, 1, 10)
                .is_ok()
        );
    }

    #[test]
    fn symbolic_links_are_never_traversed() {
        let outside = tempfile::tempdir().expect("外部目录");
        std::fs::write(outside.path().join("secret"), b"secret").expect("写外部文件");
        let (dir, root) = root();
        symlink(outside.path(), dir.path().join("escape")).expect("建符号链接");
        assert!(matches!(
            root.list("escape", ListSort::Name, ListOrder::Ascending, 1, 10),
            Err(FileError::Symlink)
        ));
        assert!(matches!(
            root.preview("escape/secret"),
            Err(FileError::Symlink)
        ));
        assert!(matches!(root.mkdir("escape/new"), Err(FileError::Symlink)));
    }

    #[test]
    fn listing_pages_sorts_and_hides_internal_directories() {
        let (dir, root) = root();
        for (name, size) in [("b.txt", 20u64), ("a.txt", 10), ("c.txt", 30)] {
            std::fs::write(dir.path().join(name), vec![b'x'; size as usize]).expect("写文件");
        }
        std::fs::create_dir(dir.path().join(UPLOAD_DIR)).expect("临时目录");
        let (page, total) = root
            .list("", ListSort::Size, ListOrder::Descending, 1, 2)
            .expect("列表");
        assert_eq!(total, 3);
        assert_eq!(
            page.iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["c.txt", "b.txt"]
        );
        let (second, _) = root
            .list("", ListSort::Size, ListOrder::Descending, 2, 2)
            .expect("第二页");
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].name, "a.txt");
        assert!(
            root.list("", ListSort::Name, ListOrder::Ascending, 1, 10)
                .expect("列表")
                .0
                .iter()
                .all(|entry| entry.name != UPLOAD_DIR)
        );
    }

    #[test]
    fn rename_move_copy_and_mkdir_refuse_overwrites() {
        let (dir, root) = root();
        std::fs::create_dir(dir.path().join("docs")).expect("建目录");
        std::fs::write(dir.path().join("docs/note.txt"), b"hello").expect("写文件");
        root.mkdir("archive").expect("新建目录");
        let moved = root
            .move_to("docs/note.txt", "archive/note.txt")
            .expect("移动");
        assert_eq!(moved.path, "archive/note.txt");
        let copied = root
            .copy("archive/note.txt", "archive/copy.txt")
            .expect("复制");
        assert_eq!(copied.size, 5);
        let renamed = root
            .rename("archive/copy.txt", "renamed.txt")
            .expect("重命名");
        assert_eq!(renamed.path, "archive/renamed.txt");
        assert!(matches!(
            root.rename("archive/renamed.txt", "note.txt"),
            Err(FileError::Exists)
        ));
        assert!(matches!(
            root.move_to("archive", "archive/nested"),
            Err(FileError::InvalidPath)
        ));
        assert!(matches!(root.mkdir("archive"), Err(FileError::Exists)));
    }

    #[test]
    fn copy_descends_directories_but_refuses_symlinks() {
        let (dir, root) = root();
        std::fs::create_dir_all(dir.path().join("tree/sub")).expect("建目录");
        std::fs::write(dir.path().join("tree/sub/file"), b"data").expect("写文件");
        root.copy("tree", "tree-copy").expect("复制目录");
        assert_eq!(
            std::fs::read(dir.path().join("tree-copy/sub/file")).expect("读取"),
            b"data"
        );
        symlink(
            dir.path().join("tree/sub/file"),
            dir.path().join("tree/link"),
        )
        .expect("建链接");
        assert!(matches!(
            root.copy("tree", "tree-again"),
            Err(FileError::Io(_)) | Err(FileError::Symlink)
        ));
    }

    #[test]
    fn delete_moves_to_trash_and_restore_returns_the_entry() {
        let (dir, root) = root();
        std::fs::write(dir.path().join("report.txt"), b"report").expect("写文件");
        let trashed = root.delete("report.txt").expect("删除");
        assert_eq!(trashed.original_path, "report.txt");
        assert!(!dir.path().join("report.txt").exists());
        let items = root.trash().expect("回收站");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, trashed.id);
        let restored = root.restore(&trashed.id).expect("恢复");
        assert_eq!(restored.path, "report.txt");
        assert!(root.trash().expect("回收站").is_empty());
        std::fs::write(dir.path().join("tmp.bin"), b"x").expect("写文件");
        let trashed = root.delete("tmp.bin").expect("删除");
        root.purge(&trashed.id).expect("清除");
        assert!(root.trash().expect("回收站").is_empty());
        assert!(matches!(root.purge("missing"), Err(FileError::NotFound)));
    }

    #[test]
    fn preview_reports_text_and_binary_without_loading_huge_files() {
        let (dir, root) = root();
        std::fs::write(dir.path().join("note.md"), b"# hello").expect("写文本");
        std::fs::write(dir.path().join("blob.bin"), [0u8, 159, 146, 150]).expect("写二进制");
        let text = root.preview("note.md").expect("预览");
        assert_eq!(text.kind, PreviewKind::Text);
        assert_eq!(text.text.as_deref(), Some("# hello"));
        assert!(!text.truncated);
        let binary = root.preview("blob.bin").expect("预览");
        assert_eq!(binary.kind, PreviewKind::Binary);
        assert!(binary.text.is_none());
        let nested = root.preview("note.md/extra");
        assert!(nested.is_err(), "路径穿过文件时应失败：{nested:?}");
    }
}
