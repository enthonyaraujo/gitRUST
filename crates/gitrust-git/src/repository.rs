use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use gitrust_core::workspaces::RepositorySafety;

use crate::{
    GitError, HeadState, ObjectId, ReferenceName,
    command::has_nul,
    model::{allowed_path, path_from_bytes},
    process::Control,
};

#[cfg(target_os = "linux")]
#[path = "repository_cache.rs"]
pub(crate) mod cache;

const POINTER_BYTES: u64 = 16 * 1024;
const CONFIG_BYTES: u64 = 1024 * 1024;
const ATTRIBUTES_BYTES: u64 = 256 * 1024;
const MAX_HOOK_ENTRIES: usize = 256;

/// Canonical common directory shared by a repository's linked worktrees.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RepositoryIdentity(PathBuf);

impl RepositoryIdentity {
    /// Canonical common Git directory.
    #[must_use]
    pub fn common_dir(&self) -> &Path {
        &self.0
    }
}

/// Filesystem identification only. It does not permit a Git invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepositoryCandidate {
    location: PathBuf,
    worktree: Option<PathBuf>,
    git_dir: PathBuf,
    identity: RepositoryIdentity,
    directories: [DirectoryStamp; 3],
}

/// An application decision that the identified metadata is local, controlled
/// by the user and cannot be concurrently changed by an untrusted writer.
/// The engine still validates topology, ownership and configuration.
#[derive(Clone, Debug)]
pub struct TrustedRepository(
    RepositoryCandidate,
    bool,
    #[cfg(target_os = "linux")] std::sync::Arc<std::sync::Mutex<Option<cache::CachedRead>>>,
);

impl PartialEq for TrustedRepository {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl Eq for TrustedRepository {}

/// Verified repository context and the observed HEAD.
#[derive(Debug, Eq, PartialEq)]
pub struct RepositoryInfo {
    /// An endpoint is configured in local metadata. Addresses remain private.
    pub has_remote: bool,
    /// Canonical root, directories and shared identity.
    pub repository: RepositoryCandidate,
    /// Symbolic, detached or unborn state at the time of observation.
    pub head: HeadState,
    /// Storage object format reported by Git.
    pub object_format: String,
    /// Detected safety and compatibility flags (LFS, submodules, shallow, skipped hooks).
    pub safety: RepositorySafety,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ConfigInspection {
    pub has_remote: bool,
    pub has_lfs: bool,
    pub has_submodules: bool,
}

impl ConfigInspection {
    pub(crate) fn merge(&mut self, other: Self) {
        self.has_remote |= other.has_remote;
        self.has_lfs |= other.has_lfs;
        self.has_submodules |= other.has_submodules;
    }
}

#[cfg(unix)]
type DirectoryStamp = (u64, u64);
#[cfg(not(unix))]
type DirectoryStamp = Option<std::time::SystemTime>;

fn directory_stamp(path: &Path) -> Result<DirectoryStamp, GitError> {
    let meta = metadata(path)?
        .filter(|meta| !is_link(meta) && meta.is_dir())
        .ok_or(GitError::InvalidRepository)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok(meta.created().ok())
    }
}

impl RepositoryCandidate {
    /// Working tree root. Bare repositories return `None`.
    #[must_use]
    pub fn worktree(&self) -> Option<&Path> {
        self.worktree.as_deref()
    }

    /// Git directory specific to this worktree.
    #[must_use]
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Shared canonical identity used by the scheduler.
    #[must_use]
    pub const fn identity(&self) -> &RepositoryIdentity {
        &self.identity
    }

    /// Stable local topology record for matching a previously approved candidate.
    #[must_use]
    pub fn approval_record(&self) -> Option<Vec<u8>> {
        #[cfg(not(unix))]
        if self.directories.iter().any(Option::is_none) {
            return None;
        }
        let mut record =
            format!("v1:{:?}:{}", self.directories, self.worktree.is_some()).into_bytes();
        for path in [&self.location, &self.git_dir, &self.identity.0] {
            record.push(0);
            record.extend_from_slice(path.as_os_str().as_encoded_bytes());
        }
        Some(record)
    }

    /// Turn an explicit caller trust decision into a scoped capability.
    ///
    /// Call this only after obtaining authorization to execute local Git in
    /// this repository. This still does not authorize scripts or network use.
    #[must_use]
    pub fn authorize_local_metadata(self) -> TrustedRepository {
        TrustedRepository(
            self,
            false,
            #[cfg(target_os = "linux")]
            std::sync::Arc::default(),
        )
    }

    pub(crate) fn discover(path: &Path, control: Control<'_>) -> Result<Self, GitError> {
        if path.as_os_str().is_empty() || has_nul(path.as_os_str()) {
            return Err(GitError::InvalidArgument("repository path"));
        }
        let path = canonical(path)?;
        if !directory(&path)? {
            return Err(GitError::InvalidRepository);
        }
        for dir in path.ancestors() {
            control.check()?;
            if let Some(meta) = metadata(&dir.join(".git"))? {
                return Self::worktree_at(dir, &meta);
            }
            if metadata(&dir.join("HEAD"))?.is_some()
                && metadata(&dir.join("objects"))?.is_some()
                && metadata(&dir.join("config"))?.is_some()
            {
                validate_layout(dir, dir)?;
                return Ok(Self {
                    location: dir.into(),
                    worktree: None,
                    git_dir: dir.into(),
                    identity: RepositoryIdentity(dir.into()),
                    directories: [directory_stamp(dir)?; 3],
                });
            }
        }
        Err(GitError::InvalidRepository)
    }

    fn worktree_at(root: &Path, marker: &fs::Metadata) -> Result<Self, GitError> {
        let entry = root.join(".git");
        if is_link(marker) {
            return Err(GitError::security("linked .git entry"));
        }
        let (git_dir, common) = if marker.is_dir() {
            (entry.clone(), entry)
        } else if marker.is_file() {
            let bytes = control_file(&entry, POINTER_BYTES)?;
            let bytes = bytes
                .strip_prefix(b"gitdir: ")
                .ok_or(GitError::InvalidRepository)?;
            let git_dir = resolve_pointer(root, bytes)?;
            let common_pointer = git_dir.join("commondir");
            if metadata(&common_pointer)?.is_none() {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "submodule or separate Git directory",
                ));
            }
            let common = resolve_pointer(&git_dir, &control_file(&common_pointer, POINTER_BYTES)?)?;
            let worktrees = common.join("worktrees");
            if git_dir.parent() != Some(worktrees.as_path()) || !directory(&worktrees)? {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "nonstandard worktree metadata",
                ));
            }
            let backlink = resolve_pointer(
                &git_dir,
                &control_file(&git_dir.join("gitdir"), POINTER_BYTES)?,
            )?;
            if backlink != entry {
                return Err(GitError::security("worktree metadata backlink mismatch"));
            }
            (git_dir, common)
        } else {
            return Err(GitError::security("special .git entry"));
        };
        validate_layout(&git_dir, &common)?;
        Ok(Self {
            location: root.into(),
            worktree: Some(root.into()),
            directories: [
                directory_stamp(root)?,
                directory_stamp(&git_dir)?,
                directory_stamp(&common)?,
            ],
            identity: RepositoryIdentity(common),
            git_dir,
        })
    }

    pub(crate) fn published_worktree(&self, location: PathBuf) -> Self {
        let git_dir = location.join(".git");
        Self {
            worktree: Some(location.clone()),
            location,
            identity: RepositoryIdentity(git_dir.clone()),
            directories: self.directories,
            git_dir,
        }
    }

    pub(crate) fn location(&self) -> &Path {
        &self.location
    }
}

impl TrustedRepository {
    /// The candidate for which trust was granted.
    #[must_use]
    pub const fn repository(&self) -> &RepositoryCandidate {
        &self.0
    }

    /// Permit Git to inspect this exact repository for the current session after
    /// the user reviews its ownership. All repository preflight checks still apply.
    ///
    /// # Errors
    /// Rejects paths that Git could interpret as a wildcard.
    pub fn with_confirmed_ownership(mut self) -> Result<Self, GitError> {
        let path = self.0.location().as_os_str().as_encoded_bytes();
        if path.contains(&b'*') || path.contains(&0) {
            return Err(GitError::InvalidArgument("safe.directory path"));
        }
        self.1 = true;
        Ok(self)
    }

    pub(crate) fn confirmed_ownership_path(&self) -> Option<&Path> {
        self.1.then(|| self.0.location())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn read_cache(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<cache::CachedRead>>, GitError> {
        self.2
            .lock()
            .map_err(|_| GitError::security("repository validation cache unavailable"))
    }

    pub(crate) fn preflight(&self, control: Control<'_>) -> Result<Vec<PathBuf>, GitError> {
        let original = &self.0;
        let current = RepositoryCandidate::discover(original.location(), control)?;
        if current != *original {
            return Err(GitError::security("repository topology changed"));
        }
        let common = original.identity.common_dir();
        let git_dir = original.git_dir();
        for locked in [
            git_dir.join("index.lock"),
            git_dir.join("HEAD.lock"),
            common.join("packed-refs.lock"),
            common.join("config.lock"),
        ] {
            if metadata(&locked)?.is_some() {
                return Err(GitError::RepositoryLocked);
            }
        }
        let mut config = vec![common.join("config")];
        for path in [
            common.join("config.worktree"),
            git_dir.join("config.worktree"),
        ] {
            if !config.contains(&path) && metadata(&path)?.is_some() {
                config.push(path);
            }
        }
        for path in &config {
            let meta = required_regular(path)?;
            if meta.len() > CONFIG_BYTES {
                return Err(GitError::security("oversized repository config"));
            }
        }
        for directory_path in [
            common.join("objects/info"),
            common.join("info"),
            git_dir.join("info"),
        ] {
            if metadata(&directory_path)?.is_some() && !directory(&directory_path)? {
                return Err(GitError::InvalidRepository);
            }
        }
        for path in [
            common.join("objects/info/alternates"),
            common.join("objects/info/http-alternates"),
            common.join("info/grafts"),
        ] {
            if metadata(&path)?.is_some() {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "external object source or grafts",
                ));
            }
        }
        for path in [git_dir.join("commondir"), git_dir.join("gitdir")] {
            if git_dir == common && metadata(&path)?.is_some() {
                return Err(GitError::security("unexpected repository indirection"));
            }
        }
        for path in [
            git_dir.join("index"),
            common.join("packed-refs"),
            common.join("shallow"),
            git_dir.join("info/attributes"),
            common.join("info/attributes"),
            common.join("info/exclude"),
        ] {
            if metadata(&path)?.is_some() {
                required_regular(&path)?;
            }
        }
        for base in [common, git_dir] {
            for entry in fs::read_dir(base).map_err(GitError::io)? {
                let entry = entry.map_err(GitError::io)?;
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"sharedindex.")
                {
                    required_regular(&entry.path())?;
                }
            }
        }
        Ok(config)
    }

    pub(crate) fn validate_metadata_trees(
        &self,
        control: Control<'_>,
        mut observe_directory: impl FnMut(&Path),
    ) -> Result<(), GitError> {
        let common = self.0.identity.common_dir();
        let git_dir = self.0.git_dir();
        for path in [
            common.join("objects"),
            common.join("refs"),
            git_dir.join("refs"),
            common.join("info"),
            git_dir.join("info"),
        ] {
            if metadata(&path)?.is_some() {
                validate_tree_with(&path, control, &mut observe_directory)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_rebase_metadata(&self, control: Control<'_>) -> Result<(), GitError> {
        for dir in ["rebase-merge", "rebase-apply"] {
            let path = self.0.git_dir.join(dir);
            if metadata(&path)?.is_some() {
                validate_tree(&path, control)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_sequencer_metadata(&self, control: Control<'_>) -> Result<(), GitError> {
        let path = self.0.git_dir.join("sequencer");
        if metadata(&path)?.is_some() {
            validate_tree(&path, control)?;
        }
        Ok(())
    }

    pub(crate) fn validate_worktrees(&self, control: Control<'_>) -> Result<(), GitError> {
        let worktrees = self.0.identity.common_dir().join("worktrees");
        if metadata(&worktrees)?.is_some() {
            validate_tree(&worktrees, control)?;
        }
        Ok(())
    }

    pub(crate) fn validate_reflogs(&self, control: Control<'_>) -> Result<(), GitError> {
        let git_dir = self.0.git_dir();
        let common = self.0.identity.common_dir();
        for logs in [common, git_dir].into_iter().map(|dir| dir.join("logs")) {
            if metadata(&logs)?.is_some() {
                validate_tree(&logs, control)?;
            }
            if git_dir == common {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn safety_inspection(
        &self,
        config: ConfigInspection,
    ) -> Result<RepositorySafety, GitError> {
        let common = self.0.identity.common_dir();
        let git_dir = self.0.git_dir();
        let is_shallow = metadata(&common.join("shallow"))?.is_some();

        let mut has_submodules = config.has_submodules;
        if let Some(worktree) = self.0.worktree() {
            let gitmodules = worktree.join(".gitmodules");
            if metadata(&gitmodules)?.is_some() {
                required_regular(&gitmodules)?;
                has_submodules = true;
            }
        }
        if !has_submodules && directory(&common.join("modules"))? {
            has_submodules = true;
        }

        let mut has_lfs = config.has_lfs || directory(&common.join("lfs"))?;
        if !has_lfs {
            let mut attr_paths = vec![
                common.join("info/attributes"),
                git_dir.join("info/attributes"),
            ];
            if let Some(worktree) = self.0.worktree() {
                attr_paths.push(worktree.join(".gitattributes"));
            }
            for attr_path in attr_paths {
                if metadata(&attr_path)?.is_some() {
                    let bytes = control_file(&attr_path, ATTRIBUTES_BYTES)?;
                    if attributes_use_lfs(&bytes) {
                        has_lfs = true;
                        break;
                    }
                }
            }
        }

        let skipped_hooks = count_executable_hooks(&common.join("hooks"))?;
        Ok(RepositorySafety {
            has_lfs,
            has_submodules,
            is_shallow,
            skipped_hooks,
        })
    }

    pub(crate) fn head_reference(&self) -> Result<Option<ReferenceName>, GitError> {
        let bytes = control_file(&self.0.git_dir.join("HEAD"), POINTER_BYTES)?;
        let bytes = trim_file_eol(&bytes);
        if let Some(name) = bytes.strip_prefix(b"ref: ") {
            return ReferenceName::full(name).map(Some);
        }
        ObjectId::parse(bytes)?;
        Ok(None)
    }
}

fn canonical(path: &Path) -> Result<PathBuf, GitError> {
    if !allowed_path(path) {
        return Err(GitError::UnsupportedRepositoryFeature(
            "network or device path",
        ));
    }
    let canonical = fs::canonicalize(path).map_err(GitError::io)?;
    if !allowed_path(&canonical) {
        return Err(GitError::UnsupportedRepositoryFeature(
            "network or device path",
        ));
    }
    Ok(canonical)
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, GitError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(GitError::io(e)),
    }
}

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn directory(path: &Path) -> Result<bool, GitError> {
    if let Some(meta) = metadata(path)? {
        if is_link(&meta) {
            return Err(GitError::security("linked metadata directory"));
        }
        Ok(meta.is_dir())
    } else {
        Ok(false)
    }
}

pub(crate) fn open_leaf(path: &Path) -> io::Result<fs::File> {
    open_leaf_with_access(path, false)
}

#[cfg(unix)]
pub(crate) fn open_leaf_with_access(path: &Path, writable: bool) -> io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, open};
    let access = if writable {
        OFlags::RDWR
    } else {
        OFlags::RDONLY
    };
    open(
        path,
        access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(fs::File::from)
    .map_err(io::Error::from)
}

#[cfg(windows)]
pub(crate) fn open_leaf_with_access(path: &Path, writable: bool) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .read(true)
        .write(writable)
        .custom_flags(0x0020_0000)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn open_leaf_with_access(_path: &Path, _writable: bool) -> io::Result<fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}

fn required_regular(path: &Path) -> Result<fs::Metadata, GitError> {
    let meta = metadata(path)?.ok_or(GitError::InvalidRepository)?;
    validate_regular_metadata(&meta)?;
    Ok(meta)
}

fn validate_regular_metadata(meta: &fs::Metadata) -> Result<(), GitError> {
    if is_link(meta) || !meta.is_file() {
        return Err(GitError::security("linked or special metadata file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.nlink() != 1 {
            return Err(GitError::security("hard-linked metadata file"));
        }
    }
    Ok(())
}

fn control_file(path: &Path, max: u64) -> Result<Vec<u8>, GitError> {
    required_regular(path)?;
    let file = open_leaf(path).map_err(GitError::io)?;
    let meta = file.metadata().map_err(GitError::io)?;
    validate_regular_metadata(&meta)?;
    if meta.len() > max {
        return Err(GitError::security("oversized metadata file"));
    }
    let mut buffer = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut buffer)
        .map_err(GitError::io)?;
    if u64::try_from(buffer.len()).unwrap_or(u64::MAX) > max {
        return Err(GitError::security("oversized metadata file"));
    }
    Ok(buffer)
}

fn validate_layout(git: &Path, common: &Path) -> Result<(), GitError> {
    if !directory(git)? || !directory(common)? || !directory(&common.join("objects"))? {
        return Err(GitError::InvalidRepository);
    }
    required_regular(&git.join("HEAD"))?;
    required_regular(&common.join("config"))?;
    if !directory(&common.join("refs"))? {
        return Err(GitError::UnsupportedRepositoryFeature(
            "non-files reference storage",
        ));
    }
    Ok(())
}

fn trim_file_eol(mut bytes: &[u8]) -> &[u8] {
    while let Some(rest) = bytes
        .strip_suffix(b"\n")
        .or_else(|| bytes.strip_suffix(b"\r"))
    {
        bytes = rest;
    }
    bytes
}

fn resolve_pointer(base: &Path, bytes: &[u8]) -> Result<PathBuf, GitError> {
    let bytes = trim_file_eol(bytes);
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(GitError::InvalidRepository);
    }
    let path = base.join(path_from_bytes(bytes)?);
    let actual = canonical(&path)?;
    // Inspect the endpoint itself before accepting a canonical identity.
    if metadata(&path)?.is_some_and(|meta| is_link(&meta)) {
        return Err(GitError::security("linked worktree metadata endpoint"));
    }
    Ok(actual)
}

fn validate_tree(path: &Path, control: Control<'_>) -> Result<(), GitError> {
    validate_tree_with(path, control, &mut |_| {})
}

fn validate_tree_with(
    path: &Path,
    control: Control<'_>,
    observe_directory: &mut impl FnMut(&Path),
) -> Result<(), GitError> {
    fn visit(
        path: &Path,
        depth: u8,
        control: Control<'_>,
        observe_directory: &mut impl FnMut(&Path),
    ) -> Result<(), GitError> {
        control.check()?;
        if depth > 64 {
            return Err(GitError::UnsupportedRepositoryFeature(
                "excessive metadata depth",
            ));
        }
        if !directory(path)? {
            return if depth > 0 && metadata(path)?.is_none() {
                Ok(())
            } else {
                Err(GitError::InvalidRepository)
            };
        }
        observe_directory(path);
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if depth > 0 && error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(GitError::io(error)),
        };
        for entry in entries {
            control.check()?;
            let entry = entry.map_err(GitError::io)?;
            let meta = match fs::symlink_metadata(entry.path()) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(GitError::io(error)),
            };
            if is_link(&meta) || !(meta.is_dir() || meta.is_file()) {
                return Err(GitError::security("linked or special metadata entry"));
            }
            if entry.path().extension() == Some(OsStr::new("promisor")) {
                return Err(GitError::UnsupportedRepositoryFeature("promisor objects"));
            }
            if meta.is_dir() {
                visit(&entry.path(), depth + 1, control, observe_directory)?;
            }
        }
        Ok(())
    }
    visit(path, 0, control, observe_directory)
}

pub(crate) fn validate_config(bytes: &[u8]) -> Result<ConfigInspection, GitError> {
    let mut inspection = ConfigInspection::default();
    for record in crate::model::records(bytes)? {
        let (key, value) = crate::model::split_once(record, b'\n').unwrap_or((record, &[]));
        if key.starts_with(b"include.") || key.starts_with(b"includeif.") {
            return Err(GitError::security("local config include"));
        }
        if key.ends_with(b".promisor")
            || key.ends_with(b".partialclonefilter")
            || key == b"extensions.partialclone"
        {
            return Err(GitError::UnsupportedRepositoryFeature("partial clone"));
        }
        let is_submodule_meta = section_key(
            key,
            b"submodule.",
            &[
                b"url",
                b"active",
                b"branch",
                b"ignore",
                b"fetchrecursesubmodules",
            ],
        );
        let is_lfs_meta = matches!(
            key,
            b"lfs.url"
                | b"lfs.fetchexclude"
                | b"lfs.fetchinclude"
                | b"lfs.locksverify"
                | b"lfs.batch"
                | b"lfs.concurrenttransfers"
                | b"lfs.contenttype"
        );
        let safe = is_submodule_meta || is_lfs_meta || is_benign_config_key(key, value);
        if !safe {
            return Err(GitError::disallowed_config(key));
        }
        inspection.has_remote |=
            !value.is_empty() && section_key(key, b"remote.", &[b"url", b"pushurl"]);
        inspection.has_submodules |= is_submodule_meta;
        inspection.has_lfs |= is_lfs_meta;
    }
    Ok(inspection)
}

const BENIGN_CONFIG_KEYS: &[&[u8]] = &[
    b"core.bare",
    b"core.filemode",
    b"core.logallrefupdates",
    b"core.ignorecase",
    b"core.symlinks",
    b"core.precomposeunicode",
    b"core.autocrlf",
    b"core.eol",
    b"core.safecrlf",
    b"core.trustctime",
    b"core.checkstat",
    b"core.abbrev",
    b"core.sharedrepository",
    b"core.editor",
    b"core.longpaths",
    b"core.quotepath",
    b"core.untrackedcache",
    b"core.splitindex",
    b"core.fscache",
    b"core.preloadindex",
    b"core.ignorestat",
    b"core.commentchar",
    b"core.whitespace",
    b"core.hidendotfiles",
    b"core.bigfilethreshold",
    b"core.compression",
    b"core.packedgitlimit",
    b"core.packedgitwindowsize",
    b"core.deltabasecachelimit",
    b"user.name",
    b"user.email",
    b"user.signingkey",
    b"init.defaultbranch",
    b"commit.gpgsign",
    b"tag.gpgsign",
    b"gpg.format",
    b"merge.conflictstyle",
    b"merge.ff",
    b"merge.renamelimit",
    b"diff.renamelimit",
    b"diff.algorithm",
    b"diff.colormoved",
    b"diff.mnemonicprefix",
    b"diff.renames",
    b"push.default",
    b"push.autosetupremote",
    b"push.followtags",
    b"fetch.prune",
    b"fetch.prunetags",
    b"fetch.parallel",
    b"rebase.autostash",
    b"rebase.autosquash",
    b"rebase.updaterefs",
    b"rebase.stat",
    b"status.showuntrackedfiles",
    b"status.submodulesummary",
    b"log.decorate",
    b"rerere.enabled",
    b"rerere.autoupdate",
];

fn is_benign_config_key(key: &[u8], value: &[u8]) -> bool {
    match key {
        b"pull.rebase" => matches!(value, b"true" | b"false" | b"merges" | b"interactive"),
        b"pull.ff" => matches!(value, b"true" | b"false" | b"only"),
        b"core.repositoryformatversion" => matches!(value, b"0" | b"1"),
        b"lfs.repositoryformatversion" => value == b"0",
        b"extensions.objectformat" => matches!(value, b"sha1" | b"sha256"),
        b"extensions.worktreeconfig" | b"extensions.preciousobjects" => {
            matches!(value, b"true" | b"false")
        }
        b"extensions.refstorage" => value == b"files",
        _ => {
            BENIGN_CONFIG_KEYS.contains(&key)
                || key.starts_with(b"color.")
                || section_key(
                    key,
                    b"remote.",
                    &[
                        b"url",
                        b"fetch",
                        b"pushurl",
                        b"push",
                        b"tagopt",
                        b"prune",
                        b"mirror",
                        b"gh-resolved",
                    ],
                )
                || section_key(
                    key,
                    b"branch.",
                    &[
                        b"remote",
                        b"merge",
                        b"pushremote",
                        b"description",
                        b"rebase",
                        b"autosetupmerge",
                        b"autosetuprebase",
                        b"vscode-merge-base",
                        b"gk-last-accessed",
                        b"gk-last-modified",
                        b"github-pr-base-branch",
                    ],
                )
        }
    }
}

fn attributes_use_lfs(bytes: &[u8]) -> bool {
    for line in bytes.split(|&byte| byte == b'\n') {
        let trimmed = line
            .strip_suffix(b"\r")
            .unwrap_or(line)
            .iter()
            .copied()
            .skip_while(u8::is_ascii_whitespace)
            .collect::<Vec<_>>();
        if trimmed.is_empty() || trimmed.starts_with(b"#") {
            continue;
        }
        // Skip pattern token and inspect attribute tokens for `filter=lfs`.
        let mut tokens = trimmed
            .split(u8::is_ascii_whitespace)
            .filter(|t| !t.is_empty());
        let _pattern = tokens.next();
        if tokens.any(|token| token == b"filter=lfs") {
            return true;
        }
    }
    false
}

fn count_executable_hooks(hooks_dir: &Path) -> Result<usize, GitError> {
    if !directory(hooks_dir)? {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in fs::read_dir(hooks_dir)
        .map_err(GitError::io)?
        .take(MAX_HOOK_ENTRIES)
    {
        let entry = entry.map_err(GitError::io)?;
        let file_name = entry.file_name();
        let name_bytes = file_name.as_encoded_bytes();
        if name_bytes.ends_with(b".sample") {
            continue;
        }
        let meta = match fs::symlink_metadata(entry.path()) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(GitError::io(error)),
        };
        if is_link(&meta) || !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if meta.permissions().mode() & 0o111 != 0 {
                count += 1;
            }
        }
        #[cfg(not(unix))]
        {
            const KNOWN_HOOKS: &[&[u8]] = &[
                b"pre-commit",
                b"prepare-commit-msg",
                b"commit-msg",
                b"post-commit",
                b"pre-rebase",
                b"post-checkout",
                b"post-merge",
                b"pre-push",
                b"post-rewrite",
                b"applypatch-msg",
                b"pre-applypatch",
                b"post-applypatch",
            ];
            if KNOWN_HOOKS.contains(&name_bytes) {
                count += 1;
            }
        }
    }
    Ok(count)
}

fn section_key(key: &[u8], prefix: &[u8], fields: &[&[u8]]) -> bool {
    key.strip_prefix(prefix)
        .and_then(|rest| {
            rest.iter()
                .rposition(|&b| b == b'.')
                .map(|at| (&rest[..at], &rest[at + 1..]))
        })
        .is_some_and(|(name, key)| !name.is_empty() && fields.contains(&key))
}
