use std::{
    fs::{self, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use gitrust_core::{
    changes::CommitAuthor,
    workspaces::{GitIdentity, IdentityEdit},
};

use super::{Builtin, GitCommandSpec, Runner, checked, git_path};
use crate::{GitError, TrustedRepository, model::records};

const MAX_CONFIG: usize = 2 * 1024 * 1024;
const KEYS: [&str; 3] = ["user.name", "user.email", "init.defaultBranch"];

impl Runner<'_> {
    pub(super) fn identity_settings(
        &self,
        local: Option<&TrustedRepository>,
        edit: Option<&IdentityEdit>,
    ) -> Result<GitIdentity, GitError> {
        let path = if let Some(local) = local {
            self.prepare(local)?;
            local.repository().identity().common_dir().join("config")
        } else {
            global_path().ok_or(GitError::InvalidArgument("user home directory"))?
        };
        self.identity_file(&path, local.is_none(), edit)
    }

    pub(super) fn global_identity(&self) -> GitIdentity {
        global_path()
            .and_then(|path| self.identity_file(&path, true, None).ok())
            .unwrap_or_default()
    }

    fn identity_file(
        &self,
        path: &Path,
        global: bool,
        edit: Option<&IdentityEdit>,
    ) -> Result<GitIdentity, GitError> {
        let (bytes, metadata) = read(path)?;
        let current = self.parse_identity(&bytes, global)?;
        let Some(edit) = edit else { return Ok(current) };
        if current != edit.expected {
            return Err(GitError::StaleSnapshot);
        }
        validate(&edit.value, global)?;
        if current == edit.value {
            return Ok(current);
        }
        let lock = ConfigLock::acquire(path)?;
        let parent = path
            .parent()
            .ok_or(GitError::InvalidArgument("identity configuration path"))?;
        let mut scratch = tempfile::NamedTempFile::new_in(parent).map_err(GitError::io)?;
        scratch.write_all(&bytes).map_err(GitError::io)?;
        // Close the original handle before Git replaces the file on Windows.
        let scratch = scratch.into_temp_path();
        let before = values(&current);
        let after = values(&edit.value);
        for ((key, previous), replacement) in KEYS.into_iter().zip(before).zip(after) {
            if previous == replacement {
                continue;
            }
            let spec = GitCommandSpec::new(Builtin::Config)
                .args(["--no-includes", "--file"])
                .arg(git_path(&scratch));
            let spec = if replacement.is_empty() {
                spec.args(["--unset-all", "--", key])
            } else {
                spec.args(["--replace-all", "--", key, replacement])
            };
            checked(self.run(None, spec, &[], self.limits)?, false)?;
        }
        // Git replaces the scratch inode when updating a key. Reopen it to sync
        // the actual replacement rather than the original temporary handle.
        let next =
            crate::repository::open_leaf_with_access(&scratch, true).map_err(GitError::io)?;
        if let Some(metadata) = &metadata {
            next.set_permissions(metadata.permissions())
                .map_err(GitError::io)?;
        }
        next.sync_all().map_err(GitError::io)?;
        drop(next);
        self.control.check()?;
        let (live, stamp) = read(path)?;
        if live != bytes || !super::ignore::same_file(metadata.as_ref(), stamp.as_ref()) {
            return Err(GitError::StaleSnapshot);
        }
        if metadata.is_some() {
            scratch
                .persist(path)
                .map_err(|error| GitError::io(error.error))?;
        } else {
            scratch
                .persist_noclobber(path)
                .map_err(|error| GitError::io(error.error))?;
        }
        drop(lock);
        Ok(edit.value.clone())
    }

    fn parse_identity(&self, bytes: &[u8], global: bool) -> Result<GitIdentity, GitError> {
        let spec = GitCommandSpec::new(Builtin::Config).args([
            "--no-includes",
            "--file",
            "-",
            "--null",
            "--list",
        ]);
        let output = checked(self.run(None, spec, bytes, self.limits)?, false)?;
        let mut value = GitIdentity::default();
        for record in records(&output.stdout)? {
            let Some((key, text)) = crate::model::split_once(record, b'\n') else {
                continue;
            };
            let field = match key {
                b"user.name" => &mut value.name,
                b"user.email" => &mut value.email,
                b"init.defaultbranch" if global => &mut value.branch,
                _ => continue,
            };
            std::str::from_utf8(text)
                .map_err(|_| GitError::InvalidArgument("identity encoding"))?
                .clone_into(field);
        }
        Ok(value)
    }
}

fn global_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let variable = "USERPROFILE";
    #[cfg(not(windows))]
    let variable = "HOME";
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join(".gitconfig"))
}

fn values(identity: &GitIdentity) -> [&str; 3] {
    [&identity.name, &identity.email, &identity.branch]
}

fn validate(identity: &GitIdentity, global: bool) -> Result<(), GitError> {
    let author = CommitAuthor {
        name: if identity.name.is_empty() {
            "Unset".to_owned()
        } else {
            identity.name.clone()
        },
        email: if identity.email.is_empty() {
            "unset@example.invalid".to_owned()
        } else {
            identity.email.clone()
        },
    };
    if !author.is_valid() || values(identity).iter().any(|value| value.trim() != *value) {
        return Err(GitError::InvalidArgument("Git identity"));
    }
    if !identity.branch.is_empty() {
        if !global
            || identity.branch.starts_with('-')
            || matches!(identity.branch.as_str(), "HEAD" | "@")
            || identity.branch.len() > 255
        {
            return Err(GitError::InvalidArgument("initial branch"));
        }
        crate::ReferenceName::new(format!("refs/heads/{}", identity.branch))?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<(Vec<u8>, Option<Metadata>), GitError> {
    let file = match crate::repository::open_leaf(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(error) => return Err(GitError::io(error)),
    };
    let metadata = file.metadata().map_err(GitError::io)?;
    if !metadata.is_file() || crate::repository::is_link(&metadata) {
        return Err(GitError::security("redirected identity configuration"));
    }
    let mut data = Vec::new();
    file.take(MAX_CONFIG as u64 + 1)
        .read_to_end(&mut data)
        .map_err(GitError::io)?;
    if data.len() > MAX_CONFIG {
        return Err(GitError::ParsedLimitExceeded(
            "identity configuration bytes",
        ));
    }
    Ok((data, Some(metadata)))
}

struct ConfigLock(PathBuf);

impl ConfigLock {
    fn acquire(path: &Path) -> Result<Self, GitError> {
        let mut location = path.as_os_str().to_owned();
        location.push(".lock");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&location)
            .map_err(GitError::io)?;
        Ok(Self(location.into()))
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
