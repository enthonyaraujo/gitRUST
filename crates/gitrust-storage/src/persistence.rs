use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use directories::ProjectDirs;
use gitrust_core::{
    github::{AccountId, AuthMethod},
    workspaces::{
        Appearance, IntegrationPreferences, Locale, MAX_RECENT_REPOSITORIES, Preferences,
        RecentRepositories, WorkspaceLayout,
    },
};

const MAGIC: &[u8; 4] = b"GTRS";
const VERSION: u8 = 1;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RUNTIME_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 16 * 1024;
const PLATFORM: u8 = if cfg!(windows) { 2 } else { 1 };

/// Failure to load or persist preferences or workspace history.
#[derive(Debug)]
pub enum StorageError {
    /// The platform did not supply a user directory.
    NoUserDirectory,
    /// Filesystem access or atomic replacement failed.
    Io(io::Error),
    /// The file uses a format this build cannot migrate.
    Version,
    /// The file is malformed, too big or for a different platform.
    Invalid,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoUserDirectory => f.write_str("user directory unavailable"),
            Self::Io(e) => write!(f, "storage access failed: {e}"),
            Self::Version => f.write_str("unsupported storage version"),
            Self::Invalid => f.write_str("invalid storage data"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for StorageError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Public numeric account associations keyed by canonical local workspace path.
pub type GithubBindings = std::collections::BTreeMap<PathBuf, AccountId>;

fn valid_client(client: &str) -> bool {
    client.len() <= 100
        && client
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn take_client(input: &mut &[u8]) -> Result<String, StorageError> {
    let size = usize::from(take_u16(input)?);
    let (client, tail) = input.split_at_checked(size).ok_or(StorageError::Invalid)?;
    *input = tail;
    let client = std::str::from_utf8(client).map_err(|_| StorageError::Invalid)?;
    if !valid_client(client) {
        return Err(StorageError::Invalid);
    }
    Ok(client.to_owned())
}

fn push_github_path(output: &mut Vec<u8>, bytes: &[u8]) -> Result<(), StorageError> {
    if bytes.len() > MAX_PATH_BYTES {
        return Err(StorageError::Invalid);
    }
    output.extend(
        u16::try_from(bytes.len())
            .map_err(|_| StorageError::Invalid)?
            .to_le_bytes(),
    );
    output.extend(bytes);
    Ok(())
}

/// Summary of a safe per-user `gitRUST` data and credential purge.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PurgeReport {
    /// Number of validated `gitRUST`-owned directories removed.
    pub removed_directories: usize,
    /// Number of validated `gitRUST`-owned auxiliary files removed (such as the Linux OAuth handler).
    pub removed_files: usize,
    /// Number of OS keychain/vault records removed, or `None` if the vault was unreachable.
    pub removed_credentials: Option<usize>,
    /// Number of candidate paths skipped because they failed strict safety checks.
    pub skipped_unsafe_paths: usize,
}

/// Native per-user local settings and workspace storage.
#[derive(Debug)]
pub struct Store {
    preferences: PathBuf,
    recent: PathBuf,
}

impl Store {
    /// Find the platform's native config and local data locations.
    ///
    /// # Errors
    /// Returns an error if user directories are unavailable.
    pub fn discover() -> Result<Self, StorageError> {
        let dirs =
            ProjectDirs::from("io", "gitRUST", "gitRUST").ok_or(StorageError::NoUserDirectory)?;
        Ok(Self::at(dirs.config_dir(), dirs.data_local_dir()))
    }

    /// Construct paths for a selected local profile.
    #[must_use]
    pub fn at(config: &Path, data: &Path) -> Self {
        Self {
            preferences: config.join("preferences.bin"),
            recent: data.join("recent.bin"),
        }
    }

    /// Report whether onboarding was previously completed.
    ///
    /// # Errors
    /// Returns an error if the marker cannot be read.
    pub fn welcome_completed(&self) -> Result<bool, StorageError> {
        let Some(marker) = read(&self.preferences.with_file_name("welcome-v1"))? else {
            return Ok(false);
        };
        if marker == b"1" {
            Ok(true)
        } else {
            Err(StorageError::Invalid)
        }
    }

    /// Record completion without changing appearance, recents or account settings.
    ///
    /// # Errors
    /// Returns a filesystem error if the marker cannot be saved.
    pub fn complete_welcome(&self) -> Result<(), StorageError> {
        replace_file(&self.preferences.with_file_name("welcome-v1"), b"1")
    }

    /// Save a sanitized runtime log in the local application data folder.
    /// # Errors
    /// Returns a storage error if the log cannot be saved.
    pub fn save_runtime_log(&self, log: &str) -> Result<PathBuf, StorageError> {
        static RUNTIME_LOG_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = RUNTIME_LOG_WRITE
            .try_lock()
            .map_err(|_| io::Error::from(io::ErrorKind::WouldBlock))?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        profile_directory(self.recent.parent().ok_or(StorageError::Invalid)?, true)?;
        let folder = self.recent.with_file_name("logs");
        let current = folder.join("runtime.log");
        let mut previous = read_prefix(&current, MAX_RUNTIME_LOG_BYTES + 1)?.unwrap_or_default();
        let entry = &log.as_bytes()[..log.floor_char_boundary(MAX_RUNTIME_LOG_BYTES)];
        if previous.len() + entry.len() > MAX_RUNTIME_LOG_BYTES {
            previous.truncate(MAX_RUNTIME_LOG_BYTES);
            replace_file(&folder.join("runtime.log.1"), &previous)?;
            previous.clear();
        }
        previous.extend_from_slice(entry);
        replace_file(&current, &previous)?;
        Ok(folder)
    }

    /// Load preferences, using defaults on first run.
    ///
    /// # Errors
    /// Returns typed errors for unreadable, malformed or unsupported files.
    pub fn load_preferences(&self) -> Result<Preferences, StorageError> {
        let Some(bytes) = read(&self.preferences)? else {
            return Ok(Preferences::default());
        };
        let [appearance, language, first, second, flags @ ..] = body(&bytes, b'P')? else {
            return Err(StorageError::Invalid);
        };
        let (reduce_motion, underline_links, auto_fetch_minutes) = match flags {
            [] => (false, false, 0),
            [motion @ (0 | 1), links @ (0 | 1)] => (*motion == 1, *links == 1, 0),
            [motion @ (0 | 1), links @ (0 | 1), lo, hi] => {
                (*motion == 1, *links == 1, u16::from_le_bytes([*lo, *hi]))
            }
            _ => return Err(StorageError::Invalid),
        };
        let appearance = match appearance {
            0 => Appearance::System,
            1 => Appearance::Light,
            2 => Appearance::Dark,
            3 => Appearance::GitHubDesktop,
            _ => return Err(StorageError::Invalid),
        };
        let locale = match language {
            0 => Locale::English,
            1 => Locale::Portuguese,
            _ => return Err(StorageError::Invalid),
        };
        let scale_percent = u16::from_le_bytes([*first, *second]);
        if !(100..=200).contains(&scale_percent) || auto_fetch_minutes > Preferences::MAX_AUTO_FETCH
        {
            return Err(StorageError::Invalid);
        }
        Ok(Preferences {
            appearance,
            locale,
            scale_percent,
            reduce_motion,
            underline_links,
            auto_fetch_minutes,
        })
    }

    /// Atomically save the supplied preferences.
    ///
    /// # Errors
    /// Rejects invalid preferences or an unsupported existing format.
    pub fn save_preferences(&self, value: Preferences) -> Result<(), StorageError> {
        if !(100..=200).contains(&value.scale_percent)
            || value.auto_fetch_minutes > Preferences::MAX_AUTO_FETCH
        {
            return Err(StorageError::Invalid);
        }
        let mut bytes = header(b'P');
        bytes.push(match value.appearance {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
            Appearance::GitHubDesktop => 3,
        });
        bytes.push(match value.locale {
            Locale::English => 0,
            Locale::Portuguese => 1,
        });
        bytes.extend(value.scale_percent.to_le_bytes());
        bytes.extend([
            u8::from(value.reduce_motion),
            u8::from(value.underline_links),
        ]);
        bytes.extend(value.auto_fetch_minutes.to_le_bytes());
        write_atomic(&self.preferences, &bytes)
    }

    /// Load clamped layout values for the previous interactive window.
    ///
    /// # Errors
    /// Rejects unsupported or malformed records.
    pub fn load_layout(&self) -> Result<WorkspaceLayout, StorageError> {
        let Some(bytes) = read(&self.preferences.with_file_name("layout.bin"))? else {
            return Ok(WorkspaceLayout::default());
        };
        let mut raw = body(&bytes, b'L')?;
        let width = take_u16(&mut raw)?;
        let height = take_u16(&mut raw)?;
        let sidebar = take_u16(&mut raw)?;
        let [maximized @ (0 | 1), split @ (0 | 1), position @ ..] = raw else {
            return Err(StorageError::Invalid);
        };
        let position = match position {
            [] => None,
            [a, b, c, d] => Some([u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d])]),
            _ => return Err(StorageError::Invalid),
        };
        Ok(WorkspaceLayout {
            width,
            height,
            sidebar: (sidebar != 0).then_some(sidebar),
            maximized: *maximized == 1,
            position,
            split_diff: *split == 1,
        }
        .clamped())
    }

    /// Atomically save the last interactive window and workspace layout.
    ///
    /// # Errors
    /// Returns a profile or filesystem error.
    pub fn save_layout(&self, layout: WorkspaceLayout) -> Result<(), StorageError> {
        let layout = layout.clamped();
        let mut bytes = header(b'L');
        bytes.extend(layout.width.to_le_bytes());
        bytes.extend(layout.height.to_le_bytes());
        bytes.extend(layout.sidebar.unwrap_or(0).to_le_bytes());
        bytes.extend([u8::from(layout.maximized), u8::from(layout.split_diff)]);
        if let Some([x, y]) = layout.position {
            bytes.extend(x.to_le_bytes());
            bytes.extend(y.to_le_bytes());
        }
        write_atomic(&self.preferences.with_file_name("layout.bin"), &bytes)
    }

    /// Load external tool overrides. Profiles created before integrations use discovery.
    ///
    /// # Errors
    /// Rejects malformed paths or an unsupported profile.
    pub fn load_integrations(&self) -> Result<IntegrationPreferences, StorageError> {
        let Some(bytes) = read(&self.preferences.with_file_name("integrations.bin"))? else {
            return Ok(IntegrationPreferences::default());
        };
        let mut raw = body(&bytes, b'I')?;
        let mut take = || {
            let len = usize::from(take_u16(&mut raw)?);
            let (data, rest) = raw.split_at_checked(len).ok_or(StorageError::Invalid)?;
            raw = rest;
            if data.is_empty() {
                return Ok(None);
            }
            let path = decode_path(data)?;
            if !path.is_absolute() || data.len() > MAX_PATH_BYTES {
                return Err(StorageError::Invalid);
            }
            Ok(Some(path))
        };
        let editor = take()?;
        let terminal = take()?;
        if !raw.is_empty() {
            return Err(StorageError::Invalid);
        }
        Ok(IntegrationPreferences { editor, terminal })
    }

    /// Atomically save explicit desktop integrations alongside appearance preferences.
    ///
    /// # Errors
    /// Rejects relative, oversized or invalid application paths.
    pub fn save_integrations(&self, value: &IntegrationPreferences) -> Result<(), StorageError> {
        let mut bytes = header(b'I');
        for path in [&value.editor, &value.terminal] {
            if let Some(path) = path {
                if !path.is_absolute() {
                    return Err(StorageError::Invalid);
                }
                let encoded = encode_path(path)?;
                decode_path(&encoded)?;
                push_github_path(&mut bytes, &encoded)?;
            } else {
                bytes.extend([0, 0]);
            }
        }
        write_atomic(&self.preferences.with_file_name("integrations.bin"), &bytes)
    }

    /// Read whether the profile has a saved PAT account.
    ///
    /// # Errors
    /// Returns a profile error for malformed markers.
    pub fn pat_saved(&self) -> Result<bool, StorageError> {
        let Some(raw) = read(&self.recent.with_file_name("pat.bin"))? else {
            return Ok(false);
        };
        match body(&raw, b'T')? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(StorageError::Invalid),
        }
    }

    /// Persist a public restoration marker without writing any secret.
    ///
    /// # Errors
    /// Returns a profile error when the marker cannot be written.
    pub fn save_pat_marker(&self, saved: bool) -> Result<(), StorageError> {
        let mut bytes = header(b'T');
        bytes.push(u8::from(saved));
        write_atomic(&self.recent.with_file_name("pat.bin"), &bytes)
    }

    /// Read public client identifiers and method-specific workspace associations.
    ///
    /// # Errors
    /// Rejects malformed data and unsupported versions.
    pub fn load_github(&self) -> Result<(String, String, GithubBindings), StorageError> {
        let Some(bytes) = read(&self.recent.with_file_name("github.bin"))? else {
            return Ok((String::new(), String::new(), GithubBindings::new()));
        };
        // G is the original Device Flow-only record. H adds the browser client and method.
        let legacy = bytes.get(6) == Some(&b'G');
        let mut input = body(&bytes, if legacy { b'G' } else { b'H' })?;
        let device = take_client(&mut input)?;
        let browser = if legacy {
            String::new()
        } else {
            take_client(&mut input)?
        };
        let count = usize::from(take_u16(&mut input)?);
        let mut bindings = GithubBindings::new();
        for _ in 0..count {
            let size = usize::from(take_u16(&mut input)?);
            let (path, tail) = input.split_at_checked(size).ok_or(StorageError::Invalid)?;
            let path = decode_path(path)?;
            let (number, tail) = tail.split_at_checked(8).ok_or(StorageError::Invalid)?;
            let number = u64::from_le_bytes(number.try_into().map_err(|_| StorageError::Invalid)?);
            input = tail;
            let method = if legacy {
                AuthMethod::Device
            } else {
                let (tag, rest) = input.split_first().ok_or(StorageError::Invalid)?;
                input = rest;
                match tag {
                    0 => AuthMethod::Device,
                    1 if !browser.is_empty() => AuthMethod::Browser,
                    2 => AuthMethod::Pat,
                    _ => return Err(StorageError::Invalid),
                }
            };
            if !path.is_absolute()
                || number == 0
                || bindings
                    .insert(path, AccountId { method, number })
                    .is_some()
            {
                return Err(StorageError::Invalid);
            }
        }
        if !input.is_empty() {
            return Err(StorageError::Invalid);
        }
        Ok((device, browser, bindings))
    }

    /// Save public client IDs and account associations in one atomic replacement.
    ///
    /// # Errors
    /// Rejects invalid identifiers or paths and reports filesystem failures.
    pub fn save_github(
        &self,
        device: &str,
        browser: &str,
        bindings: &GithubBindings,
    ) -> Result<(), StorageError> {
        if !valid_client(device) || !valid_client(browser) {
            return Err(StorageError::Invalid);
        }
        let mut bytes = header(b'H');
        push_github_path(&mut bytes, device.as_bytes())?;
        push_github_path(&mut bytes, browser.as_bytes())?;
        bytes.extend(
            u16::try_from(bindings.len())
                .map_err(|_| StorageError::Invalid)?
                .to_le_bytes(),
        );
        for (path, id) in bindings {
            if !path.is_absolute() || id.number == 0 {
                return Err(StorageError::Invalid);
            }
            push_github_path(&mut bytes, &encode_path(path)?)?;
            bytes.extend(id.number.to_le_bytes());
            bytes.push(match id.method {
                AuthMethod::Device => 0,
                AuthMethod::Browser if !browser.is_empty() => 1,
                AuthMethod::Pat => 2,
                AuthMethod::Browser => return Err(StorageError::Invalid),
            });
        }
        if bytes.len() > MAX_BYTES {
            return Err(StorageError::Invalid);
        }
        write_atomic(&self.recent.with_file_name("github.bin"), &bytes)
    }

    /// Load only the repository paths and selection history.
    ///
    /// # Errors
    /// Returns typed errors for unreadable, malformed or unsupported files.
    pub fn load_recent(&self) -> Result<RecentRepositories, StorageError> {
        let Some(bytes) = read(&self.recent)? else {
            return Ok(RecentRepositories::default());
        };
        let mut input = body(&bytes, b'R')?;
        let count = usize::from(take_u16(&mut input)?);
        let last_index = take_u16(&mut input)?;
        if count > MAX_RECENT_REPOSITORIES {
            return Err(StorageError::Invalid);
        }
        let mut paths = Vec::with_capacity(count);
        for _ in 0..count {
            let n = usize::from(take_u16(&mut input)?);
            if n == 0 || n > MAX_PATH_BYTES {
                return Err(StorageError::Invalid);
            }
            let (value, tail) = input.split_at_checked(n).ok_or(StorageError::Invalid)?;
            input = tail;
            let path = decode_path(value)?;
            if !path.is_absolute() || paths.contains(&path) {
                return Err(StorageError::Invalid);
            }
            paths.push(path);
        }
        if !input.is_empty() {
            return Err(StorageError::Invalid);
        }
        let last = if last_index == u16::MAX {
            None
        } else {
            Some(
                paths
                    .get(usize::from(last_index))
                    .ok_or(StorageError::Invalid)?
                    .clone(),
            )
        };
        Ok(RecentRepositories { paths, last })
    }

    /// Read approval records kept separately from recent workspace paths.
    ///
    /// # Errors
    /// Returns an error for unreadable or invalid storage.
    pub fn load_workspace_approvals(&self) -> Result<BTreeMap<PathBuf, Vec<u8>>, StorageError> {
        let Some(bytes) = read(&self.recent.with_file_name("workspace-approvals.bin"))? else {
            return Ok(BTreeMap::new());
        };
        let mut input = body(&bytes, b'T')?;
        let count = usize::from(take_u16(&mut input)?);
        if count > MAX_RECENT_REPOSITORIES {
            return Err(StorageError::Invalid);
        }
        let mut approvals = BTreeMap::new();
        for _ in 0..count {
            let path_len = usize::from(take_u16(&mut input)?);
            let (path, tail) = input
                .split_at_checked(path_len)
                .ok_or(StorageError::Invalid)?;
            let path = decode_path(path)?;
            input = tail;
            let len = usize::from(take_u16(&mut input)?);
            let (record, tail) = input.split_at_checked(len).ok_or(StorageError::Invalid)?;
            input = tail;
            if !path.is_absolute()
                || record.is_empty()
                || approvals.insert(path, record.to_vec()).is_some()
            {
                return Err(StorageError::Invalid);
            }
        }
        if !input.is_empty() {
            return Err(StorageError::Invalid);
        }
        Ok(approvals)
    }

    /// Atomically save the repository topology records approved by the user.
    ///
    /// # Errors
    /// Returns an error for invalid records or a failed write.
    pub fn save_workspace_approvals(
        &self,
        approvals: &BTreeMap<PathBuf, Vec<u8>>,
    ) -> Result<(), StorageError> {
        if approvals.len() > MAX_RECENT_REPOSITORIES {
            return Err(StorageError::Invalid);
        }
        let mut bytes = header(b'T');
        let count = u16::try_from(approvals.len()).map_err(|_| StorageError::Invalid)?;
        bytes.extend(count.to_le_bytes());
        for (path, record) in approvals {
            if !path.is_absolute() || record.is_empty() {
                return Err(StorageError::Invalid);
            }
            for field in [&encode_path(path)?[..], record.as_slice()] {
                let length = u16::try_from(field.len()).map_err(|_| StorageError::Invalid)?;
                bytes.extend(length.to_le_bytes());
                bytes.extend(field);
            }
            if bytes.len() > MAX_BYTES {
                return Err(StorageError::Invalid);
            }
        }
        write_atomic(
            &self.recent.with_file_name("workspace-approvals.bin"),
            &bytes,
        )
    }

    /// Atomically save recent workspace paths without authorizations.
    ///
    /// # Errors
    /// Rejects invalid paths, excessive size and unsupported existing formats.
    pub fn save_recent(&self, value: &RecentRepositories) -> Result<(), StorageError> {
        let paths = &value.paths;
        if paths.len() > MAX_RECENT_REPOSITORIES {
            return Err(StorageError::Invalid);
        }
        let count = u16::try_from(paths.len()).map_err(|_| StorageError::Invalid)?;
        let last = value
            .last
            .as_ref()
            .map(|path| {
                paths
                    .iter()
                    .position(|entry| entry == path)
                    .and_then(|idx| u16::try_from(idx).ok())
                    .ok_or(StorageError::Invalid)
            })
            .transpose()?
            .unwrap_or(u16::MAX);
        let mut bytes = header(b'R');
        bytes.extend(count.to_le_bytes());
        bytes.extend(last.to_le_bytes());
        for (index, path) in paths.iter().enumerate() {
            if !path.is_absolute() || paths[..index].contains(path) {
                return Err(StorageError::Invalid);
            }
            let encoded = encode_path(path)?;
            if encoded.is_empty() || encoded.len() > MAX_PATH_BYTES {
                return Err(StorageError::Invalid);
            }
            let length = u16::try_from(encoded.len()).map_err(|_| StorageError::Invalid)?;
            bytes.extend(length.to_le_bytes());
            bytes.extend(encoded);
            if bytes.len() > MAX_BYTES {
                return Err(StorageError::Invalid);
            }
        }
        write_atomic(&self.recent, &bytes)
    }

    /// Safely remove all per-user `gitRUST` configuration, local data, cache,
    /// auxiliary desktop OAuth handler files, and OS keychain credentials.
    ///
    /// Never removes user Git repositories or paths outside the verified
    /// `gitRUST`-owned directories.
    ///
    /// # Errors
    /// Returns [`StorageError::NoUserDirectory`] if platform user directories
    /// cannot be resolved.
    pub fn purge_user_data(
        extra_device_clients: &[&str],
        extra_browser_clients: &[&str],
    ) -> Result<PurgeReport, StorageError> {
        let dirs =
            ProjectDirs::from("io", "gitRUST", "gitRUST").ok_or(StorageError::NoUserDirectory)?;
        let config_dir = dirs.config_dir();
        let data_dir = dirs.data_local_dir();
        let cache_dir = dirs.cache_dir();

        let mut device_clients: Vec<String> = extra_device_clients
            .iter()
            .filter(|id| !id.is_empty())
            .map(|id| (*id).to_owned())
            .collect();
        let mut browser_clients: Vec<String> = extra_browser_clients
            .iter()
            .filter(|id| !id.is_empty())
            .map(|id| (*id).to_owned())
            .collect();

        if let Ok((saved_device, saved_browser, _)) = Self::at(config_dir, data_dir).load_github() {
            if !saved_device.is_empty() && !device_clients.contains(&saved_device) {
                device_clients.push(saved_device);
            }
            if !saved_browser.is_empty() && !browser_clients.contains(&saved_browser) {
                browser_clients.push(saved_browser);
            }
        }

        let device_refs: Vec<&str> = device_clients.iter().map(String::as_str).collect();
        let browser_refs: Vec<&str> = browser_clients.iter().map(String::as_str).collect();
        let removed_credentials = crate::CredentialVault
            .purge_all(&device_refs, &browser_refs)
            .ok();

        let mut report = Self::purge_profile_dirs(config_dir, data_dir, cache_dir);
        report.removed_credentials = removed_credentials;

        #[cfg(target_os = "linux")]
        purge_linux_auxiliary_paths(&mut report);

        Ok(report)
    }

    /// Safely remove strictly validated `gitRUST` profile directories without touching
    /// symlinks or directories outside the expected application namespace.
    #[must_use]
    pub fn purge_profile_dirs(config: &Path, data: &Path, cache: &Path) -> PurgeReport {
        let mut report = PurgeReport::default();
        let mut seen: Vec<&Path> = Vec::with_capacity(3);
        for candidate in [config, data, cache] {
            if seen.contains(&candidate) {
                continue;
            }
            seen.push(candidate);
            remove_validated_app_dir(candidate, &mut report);
            #[cfg(windows)]
            remove_empty_windows_ancestors(candidate);
        }
        report
    }
}

fn is_expected_app_dir(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        path.file_name() == Some(std::ffi::OsStr::new("gitrust"))
    }
    #[cfg(target_os = "macos")]
    {
        path.file_name() == Some(std::ffi::OsStr::new("io.gitRUST.gitRUST"))
    }
    #[cfg(windows)]
    {
        let tail = path.file_name().and_then(std::ffi::OsStr::to_str);
        let parent = path.parent().and_then(Path::file_name);
        let grandparent = path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name);
        matches!(tail, Some("config" | "data" | "cache"))
            && parent == Some(std::ffi::OsStr::new("gitRUST"))
            && grandparent == Some(std::ffi::OsStr::new("gitRUST"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        path.file_name() == Some(std::ffi::OsStr::new("gitrust"))
    }
}

fn remove_validated_app_dir(path: &Path, report: &mut PurgeReport) {
    if !is_expected_app_dir(path) {
        report.skipped_unsafe_paths += 1;
        return;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            report.skipped_unsafe_paths += 1;
            return;
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        report.skipped_unsafe_paths += 1;
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.uid() != rustix::process::getuid().as_raw() {
            report.skipped_unsafe_paths += 1;
            return;
        }
    }
    if fs::remove_dir_all(path).is_ok() {
        report.removed_directories += 1;
    }
}

#[cfg(windows)]
fn remove_empty_windows_ancestors(path: &Path) {
    for ancestor in [path.parent(), path.parent().and_then(Path::parent)]
        .into_iter()
        .flatten()
    {
        if ancestor.file_name() == Some(std::ffi::OsStr::new("gitRUST"))
            && fs::symlink_metadata(ancestor)
                .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        {
            let _ = fs::remove_dir(ancestor);
        }
    }
}

#[cfg(target_os = "linux")]
fn purge_linux_auxiliary_paths(report: &mut PurgeReport) {
    use std::os::unix::fs::MetadataExt as _;
    let uid = rustix::process::getuid().as_raw();

    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/share"))
                .filter(|path| path.is_absolute())
        })
    {
        let oauth_desktop = data_home
            .join("applications")
            .join("io.github.enthonyaraujo.gitRUST.OAuth.desktop");
        if let Ok(meta) = fs::symlink_metadata(&oauth_desktop) {
            if !meta.file_type().is_symlink() && meta.is_file() && meta.uid() == uid {
                if fs::remove_file(&oauth_desktop).is_ok() {
                    report.removed_files += 1;
                }
            } else {
                report.skipped_unsafe_paths += 1;
            }
        }
    }

    if let Some(runtime_root) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        let runtime_dir = runtime_root.join("gitrust");
        if let Ok(meta) = fs::symlink_metadata(&runtime_dir) {
            if !meta.file_type().is_symlink()
                && meta.is_dir()
                && meta.uid() == uid
                && meta.mode().trailing_zeros() >= 6
            {
                if fs::remove_dir_all(&runtime_dir).is_ok() {
                    report.removed_directories += 1;
                }
            } else {
                report.skipped_unsafe_paths += 1;
            }
        }
    }
}

fn header(kind: u8) -> Vec<u8> {
    let mut result = MAGIC.to_vec();
    result.extend([VERSION, PLATFORM, kind]);
    result
}

fn body(bytes: &[u8], kind: u8) -> Result<&[u8], StorageError> {
    match bytes.strip_prefix(MAGIC) {
        Some([VERSION, PLATFORM, actual, rest @ ..]) if *actual == kind => Ok(rest),
        Some([version, ..]) if *version != VERSION => Err(StorageError::Version),
        _ => Err(StorageError::Invalid),
    }
}

fn take_u16(input: &mut &[u8]) -> Result<u16, StorageError> {
    let [a, b, rest @ ..] = *input else {
        return Err(StorageError::Invalid);
    };
    *input = rest;
    Ok(u16::from_le_bytes([*a, *b]))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, StorageError> {
    let content = read_prefix(path, MAX_BYTES + 1)?;
    if content
        .as_ref()
        .is_some_and(|bytes| bytes.len() > MAX_BYTES)
    {
        return Err(StorageError::Invalid);
    }
    Ok(content)
}

fn read_prefix(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, StorageError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let file = {
        use rustix::fs::{Mode, OFlags, openat};
        let parent = path.parent().ok_or(StorageError::Invalid)?;
        let name = path.file_name().ok_or(StorageError::Invalid)?;
        let directory = match profile_directory(parent, false) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        match openat(&directory, name, flags, Mode::empty()) {
            Ok(file) => fs::File::from(file),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(rustix::io::Errno::LOOP) => return Err(StorageError::Invalid),
            Err(error) => return Err(io::Error::from(error).into()),
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let file = {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !profile_file(&metadata) {
            return Err(StorageError::Invalid);
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(OPEN_REPARSE_POINT);
        }
        options.open(path)?
    };
    if !profile_file(&file.metadata()?) {
        return Err(StorageError::Invalid);
    }
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).map_err(|_| StorageError::Invalid)?)
        .read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn profile_file(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.nlink() != 1 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const REPARSE_POINT: u32 = 0x0000_0400;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_file()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    if let Some(old) = read(path)?
        && matches!(body(&old, bytes[6]), Err(StorageError::Version))
    {
        return Err(StorageError::Version);
    }
    replace_file(path, bytes)
}

fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), StorageError> {
    let parent = path.parent().ok_or(StorageError::Invalid)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let directory = profile_directory(parent, true)?;
    #[cfg(target_os = "linux")]
    let anchored_parent = {
        use std::os::fd::AsRawFd as _;
        PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
    };
    #[cfg(target_os = "linux")]
    let parent = anchored_parent.as_path();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fs::create_dir_all(parent)?;
    let target = parent.join(path.file_name().ok_or(StorageError::Invalid)?);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if !profile_file(&metadata) => return Err(StorageError::Invalid),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|e| e.error)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    directory.sync_all()?;
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn profile_directory(path: &Path, create: bool) -> io::Result<fs::File> {
    use rustix::fs::{Mode, OFlags, fchmod, open};
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};

    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = fs::File::from(open(path, flags, Mode::empty())?);
    let metadata = directory.metadata()?;
    if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o022 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if create && metadata.mode() & 0o777 != 0o700 {
        fchmod(&directory, Mode::RUSR | Mode::WUSR | Mode::XUSR)?;
    }
    Ok(directory)
}

#[cfg(unix)]
fn encode_path(path: &Path) -> Result<Vec<u8>, StorageError> {
    use std::os::unix::ffi::OsStrExt as _;
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) {
        Err(StorageError::Invalid)
    } else {
        Ok(bytes.to_vec())
    }
}

#[cfg(unix)]
fn decode_path(bytes: &[u8]) -> Result<PathBuf, StorageError> {
    use std::os::unix::ffi::OsStrExt as _;
    if bytes.contains(&0) {
        return Err(StorageError::Invalid);
    }
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(windows)]
fn encode_path(path: &Path) -> Result<Vec<u8>, StorageError> {
    use std::os::windows::ffi::OsStrExt as _;
    let wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(StorageError::Invalid);
    }
    Ok(wide.into_iter().flat_map(u16::to_le_bytes).collect())
}

#[cfg(windows)]
fn decode_path(bytes: &[u8]) -> Result<PathBuf, StorageError> {
    use std::os::windows::ffi::OsStringExt as _;
    let (words, tail) = bytes.as_chunks::<2>();
    let wide: Vec<_> = words.iter().copied().map(u16::from_le_bytes).collect();
    if !tail.is_empty() || wide.contains(&0) {
        return Err(StorageError::Invalid);
    }
    Ok(std::ffi::OsString::from_wide(&wide).into())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    #[test]
    fn preferences_migrate_both_legacy_layouts_and_validate_fetch_limits() {
        let parent = tempfile::tempdir().expect("fixture profile");
        let store = Store::at(parent.path(), parent.path());
        let preferences = Preferences {
            appearance: Appearance::Dark,
            locale: Locale::Portuguese,
            scale_percent: 125,
            ..Preferences::default()
        };
        let legacy = header(b'P');
        let fixture = |flags: &[u8]| {
            let mut bytes = legacy.clone();
            bytes.extend([2, 1, 125, 0]);
            bytes.extend(flags);
            fs::write(&store.preferences, &bytes).expect("legacy profile");
        };
        fixture(&[]);
        assert_eq!(
            store.load_preferences().expect("initial format"),
            preferences
        );
        fixture(&[1, 1]);
        let old = Preferences {
            reduce_motion: true,
            underline_links: true,
            ..preferences
        };
        assert_eq!(store.load_preferences().expect("accessibility format"), old);
        let opt_in = Preferences {
            auto_fetch_minutes: Preferences::MAX_AUTO_FETCH,
            ..old
        };
        store
            .save_preferences(opt_in)
            .expect("write supported limit");
        assert_eq!(store.load_preferences().expect("current format"), opt_in);
        assert!(matches!(
            store.save_preferences(Preferences {
                auto_fetch_minutes: Preferences::MAX_AUTO_FETCH + 1,
                ..old
            }),
            Err(StorageError::Invalid)
        ));
        assert_eq!(store.load_preferences().expect("last valid value"), opt_in);
        fixture(&[1, 1, 255, 255]);
        assert!(matches!(
            store.load_preferences(),
            Err(StorageError::Invalid)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn hardlinked_profile_files_are_rejected_on_read_and_replacement() {
        let parent = tempfile::tempdir().expect("isolation");
        let outside = parent.path().join("outside");
        let profile = parent.path().join("profile");
        let store = Store::at(&profile, &profile);
        store
            .save_preferences(Preferences::default())
            .expect("create the profile");
        fs::rename(&store.preferences, &outside).expect("separate fixture data");
        let original = fs::read(&outside).expect("original preference bytes");
        fs::hard_link(&outside, &store.preferences).expect("fixture link");
        assert!(matches!(
            store.load_preferences(),
            Err(StorageError::Invalid)
        ));
        assert!(matches!(
            store.save_preferences(Preferences::default()),
            Err(StorageError::Invalid)
        ));
        assert_eq!(
            fs::read(&outside).expect("unaltered external file"),
            original
        );
    }

    #[test]
    fn workspace_layout_round_trips_clamped_sizes_and_modes() {
        let root = tempfile::tempdir().expect("profile");
        let store = Store::at(root.path(), root.path());
        assert_eq!(
            store.load_layout().expect("default"),
            WorkspaceLayout::default()
        );
        let layout = WorkspaceLayout {
            width: 1,
            height: u16::MAX,
            maximized: true,
            position: Some([120, 80]),
            sidebar: Some(900),
            split_diff: true,
        };
        store.save_layout(layout).expect("saved geometry");
        assert_eq!(
            store.load_layout().expect("restored geometry"),
            WorkspaceLayout {
                width: 1024,
                height: 4320,
                maximized: true,
                position: Some([120, 80]),
                sidebar: Some(450),
                split_diff: true,
            }
        );
    }

    #[test]
    fn integration_overrides_round_trip_alongside_old_preferences() {
        let root = tempfile::tempdir().expect("profile");
        let store = Store::at(root.path(), root.path());
        let prefs = Preferences {
            appearance: Appearance::Dark,
            ..Preferences::default()
        };
        store
            .save_preferences(prefs)
            .expect("legacy preference data");
        assert_eq!(
            store.load_integrations().expect("migration"),
            IntegrationPreferences::default()
        );
        let overrides = IntegrationPreferences {
            editor: Some(root.path().join("editor with spaces")),
            terminal: None,
        };
        store
            .save_integrations(&overrides)
            .expect("persist overrides");
        assert_eq!(store.load_integrations().expect("overrides"), overrides);
        assert_eq!(
            store
                .load_preferences()
                .expect("preserved legacy appearance"),
            prefs
        );
        assert!(matches!(
            store.save_integrations(&IntegrationPreferences {
                editor: Some("relative".into()),
                terminal: None,
            }),
            Err(StorageError::Invalid)
        ));
    }

    #[test]
    fn runtime_log_rotates_at_two_mib_and_replaces_the_previous_archive() {
        let root = tempfile::tempdir().expect("profile");
        let store = Store::at(root.path(), root.path());
        let first = "x".repeat(MAX_RUNTIME_LOG_BYTES);
        let folder = store.save_runtime_log(&first).expect("first log");
        let current = folder.join("runtime.log");
        let archive = folder.join("runtime.log.1");
        assert!(!archive.exists());
        store.save_runtime_log("second\n").expect("rotate log");
        assert_eq!(fs::read(&archive).expect("archive"), first.as_bytes());
        assert_eq!(fs::read(&current).expect("current"), b"second\n");
        let oversized = "✓".repeat(MAX_RUNTIME_LOG_BYTES);
        store
            .save_runtime_log(&oversized)
            .expect("truncate oversized entry");
        let latest = fs::read_to_string(&current).expect("valid UTF-8 log");
        assert!(latest.len() <= MAX_RUNTIME_LOG_BYTES);
        assert_eq!(fs::read(&archive).expect("new archive"), b"second\n");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn profile_files_reject_symlinks_and_profile_directories_are_private() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let root = tempfile::tempdir().expect("fixture profile");
        let profile = root.path().join("profile");
        let store = Store::at(&profile, &profile);
        store
            .save_preferences(Preferences::default())
            .expect("preferences");
        assert_eq!(
            fs::metadata(&profile)
                .expect("profile mode")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let marker = root.path().join("marker");
        fs::write(&marker, b"1").expect("marker");
        symlink(&marker, profile.join("welcome-v1")).expect("file link");
        assert!(matches!(
            store.welcome_completed(),
            Err(StorageError::Invalid)
        ));
        assert!(matches!(
            store.complete_welcome(),
            Err(StorageError::Invalid)
        ));
        let link = root.path().join("profile-link");
        symlink(&profile, &link).expect("directory link");
        assert!(Store::at(&link, &link).load_preferences().is_err());
        assert!(
            Store::at(&link, &link)
                .save_preferences(Preferences::default())
                .is_err()
        );
    }

    #[test]
    fn profile_round_trips_only_local_choices_and_keeps_mru_order() {
        let root = tempfile::tempdir().expect("profile");
        let store = || Store::at(&root.path().join("config"), &root.path().join("data"));
        assert_eq!(
            store().load_preferences().expect("default preferences"),
            Preferences::default()
        );
        assert_eq!(
            store().load_recent().expect("first run"),
            RecentRepositories::default()
        );
        let prefs = Preferences {
            appearance: Appearance::Dark,
            locale: Locale::Portuguese,
            scale_percent: 150,
            reduce_motion: true,
            underline_links: true,
            auto_fetch_minutes: 10,
        };
        let mut recent = RecentRepositories::default();
        for path in ["one", "two", "one"] {
            recent.open(root.path().join(path));
        }
        assert_eq!(
            recent.paths,
            [root.path().join("one"), root.path().join("two")]
        );
        store().save_preferences(prefs).expect("save preferences");
        store().save_recent(&recent).expect("save recent paths");
        assert_eq!(
            store().load_preferences().expect("reopened preferences"),
            prefs
        );
        assert_eq!(store().load_recent().expect("reopened recents"), recent);
        assert!(
            !fs::read(store().recent)
                .expect("native record")
                .windows(5)
                .any(|window| window == b"token")
        );
    }

    #[test]
    fn damaged_file_and_future_version_are_detected_without_overwriting_the_future_file() {
        let root = tempfile::tempdir().expect("profile");
        let store = Store::at(root.path(), root.path());
        fs::write(&store.preferences, b"GTRS\xff").expect("future settings");
        assert!(matches!(
            store.load_preferences(),
            Err(StorageError::Version)
        ));
        assert!(matches!(
            store.save_preferences(Preferences::default()),
            Err(StorageError::Version)
        ));
        assert_eq!(
            fs::read(&store.preferences).expect("unchanged future file"),
            b"GTRS\xff"
        );
        fs::write(&store.recent, b"corrupt").expect("broken catalog");
        assert!(matches!(store.load_recent(), Err(StorageError::Invalid)));
        let blocked = root.path().join("blocked");
        fs::write(&blocked, b"regular file").expect("unusable parent");
        let inaccessible = Store::at(&blocked, &blocked);
        assert!(
            inaccessible
                .save_preferences(Preferences::default())
                .is_err()
        );
    }

    #[test]
    fn legacy_github_workspace_bindings_keep_the_device_account() {
        let root = tempfile::tempdir().expect("profile");
        let store = Store::at(root.path(), root.path());
        let path = root.path().join("repository");
        let legacy = AccountId {
            method: AuthMethod::Device,
            number: 42,
        };
        let mut original = header(b'G');
        push_github_path(&mut original, b"fixtureDeviceApp").expect("client");
        original.extend(1_u16.to_le_bytes());
        push_github_path(&mut original, &encode_path(&path).expect("encoded path")).expect("path");
        original.extend(legacy.number.to_le_bytes());
        let record = store.recent.with_file_name("github.bin");
        fs::write(record, original).expect("legacy profile");

        let (device, browser, mut bindings) = store.load_github().expect("legacy profile restored");
        assert_eq!(device, "fixtureDeviceApp");
        assert_eq!(browser, "");
        assert_eq!(bindings.get(&path), Some(&legacy));
        let other = root.path().join("other");
        let oauth = AccountId {
            method: AuthMethod::Browser,
            number: legacy.number,
        };
        bindings.insert(other, oauth);
        store
            .save_github(&device, "fixtureBrowserApp", &bindings)
            .expect("versioned record");
        assert_eq!(
            store.load_github().expect("versioned record"),
            (device, "fixtureBrowserApp".into(), bindings)
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_paths_retain_arbitrary_filename_bytes() {
        use std::os::unix::ffi::OsStringExt as _;
        let root = tempfile::tempdir().expect("profile");
        let path = root
            .path()
            .join(std::ffi::OsString::from_vec(b"there-\xff".to_vec()));
        let store = Store::at(root.path(), root.path());
        let mut recent = RecentRepositories::default();
        recent.open(path);
        store.save_recent(&recent).expect("save native bytes");
        assert_eq!(store.load_recent().expect("reload native bytes"), recent);
    }

    #[test]
    fn purge_profile_dirs_removes_only_validated_app_directories() {
        let root = tempfile::tempdir().expect("isolated purge root");
        #[cfg(target_os = "linux")]
        let (config, data, cache) = (
            root.path().join("config").join("gitrust"),
            root.path().join("data").join("gitrust"),
            root.path().join("cache").join("gitrust"),
        );
        #[cfg(target_os = "macos")]
        let (config, data, cache) = (
            root.path()
                .join("Application Support")
                .join("io.gitRUST.gitRUST"),
            root.path()
                .join("Application Support")
                .join("io.gitRUST.gitRUST"),
            root.path().join("Caches").join("io.gitRUST.gitRUST"),
        );
        #[cfg(windows)]
        let (config, data, cache) = (
            root.path()
                .join("roaming")
                .join("gitRUST")
                .join("gitRUST")
                .join("config"),
            root.path()
                .join("local")
                .join("gitRUST")
                .join("gitRUST")
                .join("data"),
            root.path()
                .join("local")
                .join("gitRUST")
                .join("gitRUST")
                .join("cache"),
        );

        let user_repo = root.path().join("user-git-repo");
        fs::create_dir_all(user_repo.join(".git")).expect("sentinel repo");
        fs::write(
            user_repo.join(".git").join("HEAD"),
            b"ref: refs/heads/main\n",
        )
        .expect("sentinel HEAD");

        let store = Store::at(&config, &data);
        store.complete_welcome().expect("welcome marker");
        store
            .save_preferences(Preferences {
                scale_percent: 125,
                ..Preferences::default()
            })
            .expect("preferences");
        let mut recents = RecentRepositories::default();
        recents.open(user_repo.clone());
        store.save_recent(&recents).expect("recents");
        store.save_pat_marker(true).expect("pat marker");
        fs::create_dir_all(data.join("logs")).expect("logs dir");
        fs::write(data.join("logs").join("runtime.log"), b"sanitized log\n").expect("log");
        fs::create_dir_all(&cache).expect("cache dir");
        fs::write(cache.join("entry.tmp"), b"cached").expect("cache entry");

        let report = Store::purge_profile_dirs(&config, &data, &cache);
        assert!(report.removed_directories >= 2);
        assert_eq!(report.skipped_unsafe_paths, 0);
        assert!(!config.exists());
        assert!(!data.exists());
        assert!(!cache.exists());

        // Re-opening after purge starts in clean first-run state.
        assert!(!store.welcome_completed().expect("fresh welcome"));
        assert_eq!(
            store.load_recent().expect("fresh recents").paths,
            Vec::<PathBuf>::new()
        );
        assert!(!store.pat_saved().expect("fresh pat"));

        // User Git repository must remain untouched.
        assert!(user_repo.join(".git").join("HEAD").is_file());

        // Refuses non-gitRUST directories (such as a user repository passed by mistake).
        let rejected = Store::purge_profile_dirs(&user_repo, &user_repo, &user_repo);
        assert_eq!(rejected.removed_directories, 0);
        assert_eq!(rejected.skipped_unsafe_paths, 1);
        assert!(user_repo.join(".git").join("HEAD").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn purge_profile_dirs_refuses_symlinks_and_preserves_targets() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().expect("isolated symlink test");
        let victim = root.path().join("victim-repo");
        fs::create_dir_all(&victim).expect("victim dir");
        fs::write(victim.join("important.txt"), b"keep").expect("victim file");

        let app_dir = if cfg!(target_os = "macos") {
            "io.gitRUST.gitRUST"
        } else {
            "gitrust"
        };
        let symlink_config = root.path().join("config").join(app_dir);
        fs::create_dir_all(symlink_config.parent().expect("parent")).expect("config parent");
        symlink(&victim, &symlink_config).expect("create symlink");
        let missing_data = root.path().join("data").join(app_dir);
        let missing_cache = root.path().join("cache").join(app_dir);

        let report = Store::purge_profile_dirs(&symlink_config, &missing_data, &missing_cache);
        assert_eq!(report.removed_directories, 0);
        assert_eq!(report.skipped_unsafe_paths, 1);
        assert!(victim.join("important.txt").is_file());
    }
}
