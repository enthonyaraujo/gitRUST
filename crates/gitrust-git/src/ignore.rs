use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use gitrust_core::changes::{IgnoreEdit, IgnoreKind};

use crate::{GitError, RepoPath, TaskValue, TrustedRepository};

use super::Runner;

const LIMIT: usize = 1024 * 1024;

impl Runner<'_> {
    pub(super) fn inspect_ignore(&self, repo: &TrustedRepository) -> Result<TaskValue, GitError> {
        self.control.check()?;
        let (bytes, _) = read_ignore(&ignore_path(repo)?)?;
        String::from_utf8(bytes)
            .map(TaskValue::IgnoreFile)
            .map_err(|_| GitError::InvalidArgument("ignore file is not UTF-8"))
    }

    pub(super) fn edit_ignore(
        &self,
        repo: &TrustedRepository,
        edit: &IgnoreEdit,
    ) -> Result<TaskValue, GitError> {
        let path = ignore_path(repo)?;
        let (bytes, metadata) = read_ignore(&path)?;
        let eol = if bytes.windows(2).any(|pair| pair == b"\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let text = match edit {
            IgnoreEdit::Replace { expected, text } => {
                if expected.as_bytes() != bytes {
                    return Err(GitError::StaleSnapshot);
                }
                text.replace("\r\n", "\n").replace('\n', eol).into_bytes()
            }
            IgnoreEdit::Append { path, kind } => {
                let rule = pattern(path, *kind)?;
                if bytes
                    .split(|&byte| byte == b'\n')
                    .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule)
                {
                    return Ok(TaskValue::Changed(None));
                }
                let mut updated = bytes.clone();
                if !updated.is_empty() && !updated.ends_with(b"\n") {
                    updated.extend_from_slice(eol.as_bytes());
                }
                updated.extend_from_slice(&rule);
                updated.extend_from_slice(eol.as_bytes());
                updated
            }
        };
        if text.len() > LIMIT || text.contains(&0) {
            return Err(GitError::InvalidArgument("ignore file contents"));
        }
        if text == bytes {
            return Ok(TaskValue::Changed(None));
        }
        let root = path
            .parent()
            .ok_or(GitError::InvalidArgument("ignore file location"))?;
        let mut draft = tempfile::NamedTempFile::new_in(root).map_err(GitError::io)?;
        draft.write_all(&text).map_err(GitError::io)?;
        if let Some(meta) = &metadata {
            draft
                .as_file()
                .set_permissions(meta.permissions())
                .map_err(GitError::io)?;
        }
        draft.as_file().sync_all().map_err(GitError::io)?;
        self.control.check()?;
        let (live, current) = read_ignore(&path)?;
        if live != bytes || !same_file(metadata.as_ref(), current.as_ref()) {
            return Err(GitError::StaleSnapshot);
        }
        if metadata.is_some() {
            draft
                .persist(&path)
                .map_err(|error| GitError::io(error.error))?;
        } else {
            draft
                .persist_noclobber(&path)
                .map_err(|error| GitError::io(error.error))?;
        }
        Ok(TaskValue::Changed(None))
    }
}

fn ignore_path(repo: &TrustedRepository) -> Result<PathBuf, GitError> {
    repo.repository()
        .worktree()
        .map(|root| root.join(".gitignore"))
        .ok_or(GitError::UnsupportedRepositoryFeature(
            "ignore file requires a worktree",
        ))
}

fn read_ignore(path: &Path) -> Result<(Vec<u8>, Option<Metadata>), GitError> {
    if fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_file()) {
        return Err(GitError::security("unsafe root ignore file"));
    }
    let file = match no_follow(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(error) => return Err(GitError::io(error)),
    };
    let metadata = file.metadata().map_err(GitError::io)?;
    if !metadata.is_file() {
        return Err(GitError::security("unsafe root ignore file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.nlink() != 1 {
            return Err(GitError::security("hard-linked root ignore file"));
        }
    }
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(GitError::io)?;
    if bytes.len() > LIMIT {
        return Err(GitError::ParsedLimitExceeded("ignore file"));
    }
    Ok((bytes, Some(metadata)))
}

#[cfg(unix)]
pub(super) fn no_follow(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(io::Error::from)
}

#[cfg(windows)]
pub(super) fn no_follow(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn no_follow(_path: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn same_file(before: Option<&Metadata>, after: Option<&Metadata>) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(before), Some(after)) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                before.dev() == after.dev() && before.ino() == after.ino()
            }
            #[cfg(not(unix))]
            {
                before.modified().ok() == after.modified().ok()
                    && before.created().ok() == after.created().ok()
            }
        }
        _ => false,
    }
}

fn pattern(path: &Path, kind: IgnoreKind) -> Result<Vec<u8>, GitError> {
    let path = RepoPath::new(path.to_owned())?;
    let input = path.as_path();
    let mut rule = if kind == IgnoreKind::Extension {
        b"*.".to_vec()
    } else {
        b"/".to_vec()
    };
    if kind == IgnoreKind::Extension {
        let extension = input
            .extension()
            .filter(|ext| !ext.is_empty())
            .ok_or(GitError::InvalidArgument("ignore extension"))?;
        escape(extension.as_encoded_bytes(), &mut rule)?;
    } else {
        let work = if kind == IgnoreKind::Folder {
            input
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .ok_or(GitError::InvalidArgument("ignore folder"))?
        } else {
            input
        };
        for (index, component) in work.components().enumerate() {
            if index > 0 {
                rule.push(b'/');
            }
            escape(component.as_os_str().as_encoded_bytes(), &mut rule)?;
        }
        if kind == IgnoreKind::Folder {
            rule.push(b'/');
        }
    }
    Ok(rule)
}

fn escape(input: &[u8], rule: &mut Vec<u8>) -> Result<(), GitError> {
    for &byte in input {
        if matches!(byte, b'\r' | b'\n') {
            return Err(GitError::InvalidArgument("unrepresentable ignore pattern"));
        }
        if matches!(byte, b'\\' | b' ' | b'?' | b'*' | b'[' | b']' | b'#' | b'!') {
            rule.push(b'\\');
        }
        rule.push(byte);
    }
    Ok(())
}
