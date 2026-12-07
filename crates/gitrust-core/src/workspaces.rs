//! Repository management state shared by the native view and coordinator.

use std::path::{Path, PathBuf};

/// Values stored directly in one Git configuration file.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct GitIdentity {
    /// Explicit author name, or an empty field when unset.
    pub name: String,
    /// Explicit author email, or an empty field when unset.
    pub email: String,
    /// Initial branch, applicable to the global file.
    pub branch: String,
}

impl std::fmt::Debug for GitIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitIdentity").finish_non_exhaustive()
    }
}

/// Configuration scope chosen in Settings.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum IdentityScope {
    /// The current user's Git configuration.
    #[default]
    Global,
    /// The shared local configuration of the selected repository.
    Repository(PathBuf),
}

/// A compare-and-swap edit of identity fields.
#[derive(Clone, Debug)]
pub struct IdentityEdit {
    /// Values originally shown.
    pub expected: GitIdentity,
    /// Replacement fields. Empty fields remove the corresponding entries.
    pub value: GitIdentity,
}

/// Result of an identity read or write for an explicit scope.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdentityResult {
    /// The configuration file selected by the user.
    pub scope: IdentityScope,
    /// Current fields, or no value when Git rejected the operation.
    pub value: Option<GitIdentity>,
    /// Whether this response confirms a save.
    pub saved: bool,
}

/// Maximum number of entries in the local repository catalog.
pub const MAX_RECENT_REPOSITORIES: usize = 64;

/// Saved appearance choice.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Appearance {
    /// Use the platform appearance.
    #[default]
    System,
    /// Light palette.
    Light,
    /// Dark palette.
    Dark,
    /// GitHub Desktop dark palette (cool slate and Primer blue).
    GitHubDesktop,
}

/// Saved interface language.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Locale {
    /// English.
    #[default]
    English,
    /// Brazilian Portuguese.
    Portuguese,
}

/// Local UI preferences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preferences {
    /// Appearance choice.
    pub appearance: Appearance,
    /// Interface language.
    pub locale: Locale,
    /// Interface scale, normally between 100 and 200.
    pub scale_percent: u16,
    /// Use reduced motion for interface controls.
    pub reduce_motion: bool,
    /// Underline links even when they are not hovered.
    pub underline_links: bool,
    /// Minutes between focused-window background fetches. Zero disables them.
    pub auto_fetch_minutes: u16,
}

impl Preferences {
    /// Maximum supported background fetch interval in minutes.
    pub const MAX_AUTO_FETCH: u16 = 120;
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            locale: Locale::English,
            scale_percent: 100,
            reduce_motion: false,
            underline_links: false,
            auto_fetch_minutes: 0,
        }
    }
}

/// Restorable window and workspace layout in logical points.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspaceLayout {
    /// Last non-maximized inner width.
    pub width: u16,
    /// Last non-maximized inner height.
    pub height: u16,
    /// Restores maximization where supported.
    pub maximized: bool,
    /// Last reported desktop position when the compositor exposes it.
    pub position: Option<[u16; 2]>,
    /// Explicit sidebar width, or the default when unset.
    pub sidebar: Option<u16>,
    /// Whether the default diff layout is split.
    pub split_diff: bool,
}

impl Default for WorkspaceLayout {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 644,
            maximized: false,
            position: None,
            sidebar: None,
            split_diff: false,
        }
    }
}

impl WorkspaceLayout {
    /// Clamp input from disk or viewport callbacks before use.
    #[must_use]
    pub fn clamped(mut self) -> Self {
        self.width = self.width.clamp(1024, 7680);
        self.height = self.height.clamp(644, 4320);
        self.sidebar = self.sidebar.map(|width| width.clamp(150, 450));
        self.position = self.position.map(|[x, y]| [x.min(7680), y.min(4320)]);
        self
    }
}

/// Most recently used workspaces, keyed by canonical worktree root or bare directory.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RecentRepositories {
    /// Paths in most-recent-first order. Authorization is stored separately.
    pub paths: Vec<PathBuf>,
    /// Last selected path, if it still belongs to the catalog.
    pub last: Option<PathBuf>,
}

impl RecentRepositories {
    /// Move an opened workspace to the front and remember it.
    pub fn open(&mut self, path: PathBuf) {
        self.paths.retain(|entry| entry != &path);
        self.paths.insert(0, path.clone());
        self.paths.truncate(MAX_RECENT_REPOSITORIES);
        self.last = Some(path);
    }

    /// Remove only the saved reference.
    pub fn forget(&mut self, path: &Path) {
        self.paths.retain(|entry| entry != path);
        if self.last.as_deref() == Some(path) {
            self.last = None;
        }
    }
}

/// Current checked-out reference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Checkout {
    /// Attached branch, as a display label.
    Branch(String),
    /// Detached commit, as a short display label.
    Detached(String),
    /// Initial branch with no commits.
    Unborn(String),
}

/// Basic Stage 03 status summary.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ChangeCounts {
    /// Paths with staged changes.
    pub staged: usize,
    /// Paths with unstaged changes.
    pub unstaged: usize,
    /// Untracked paths.
    pub untracked: usize,
    /// Conflicted paths.
    pub conflicted: usize,
}

/// Safe, read-only repository feature and security flags detected without executing repo hooks or filters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct RepositorySafety {
    /// Repository uses Git LFS (`filter=lfs` in `.gitattributes` or LFS metadata).
    /// Mutating operations are blocked to prevent pointer corruption until full LFS support ships.
    pub has_lfs: bool,
    /// Repository declares Git submodules (`.gitmodules` or `submodule.*` metadata).
    /// Submodule entries remain read-only to prevent corrupting submodule state.
    pub has_submodules: bool,
    /// Repository is a shallow clone (`.git/shallow`).
    pub is_shallow: bool,
    /// Number of executable local Git hooks found in `.git/hooks/` and intentionally skipped for security.
    pub skipped_hooks: usize,
}

/// Information from the last successful inspection of the active workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Workspace {
    /// Canonical root or bare path.
    pub path: PathBuf,
    /// Current checked-out reference.
    pub checkout: Checkout,
    /// Whether an endpoint is configured, without retaining the address.
    pub has_remote: bool,
    /// Working tree summary, absent for a bare repository.
    pub changes: Option<ChangeCounts>,
    /// Detected repository safety/compatibility flags (LFS, submodules, shallow, skipped hooks).
    pub safety: RepositorySafety,
}

/// Phase of a foreground repository operation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Activity {
    /// Waiting for the initial local services.
    #[default]
    Starting,
    /// Ready to accept requests.
    Idle,
    /// Resolving a candidate without inspecting it.
    Identifying,
    /// Waiting for explicit authorization.
    Trust,
    /// Refreshing workspace information.
    Inspecting,
    /// Initializing a new repository.
    Creating,
    /// Cloning a repository.
    Cloning,
    /// Waiting for cancellation and cleanup.
    Cancelling,
}

/// The kind of repository published by a provisioning operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProvisionKind {
    /// A new repository was initialized.
    Create,
    /// A public repository was cloned.
    Clone,
}

/// A reported phase of Git's clone progress.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferPhase {
    /// Counting objects.
    Counting,
    /// Compressing objects.
    Compressing,
    /// Receiving objects.
    Receiving,
    /// Resolving deltas.
    Resolving,
}

/// Percentage within a named phase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransferProgress {
    /// Current phase.
    pub phase: TransferPhase,
    /// Percentage in this phase.
    pub percent: u8,
}

/// A localized issue category. Private subprocess output stays out of the view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceIssue {
    /// Missing or incompatible Git.
    GitUnavailable,
    /// The specified directory no longer exists.
    Unavailable,
    /// The directory does not resolve to a Git repository.
    NotRepository,
    /// Access denied.
    PermissionDenied,
    /// Policy rejection or denied authorization.
    Security,
    /// Git rejected this repository as being owned by another user.
    DubiousOwnership,
    /// Invalid path, project name, branch or URL.
    InvalidInput,
    /// A creation destination is occupied.
    DestinationExists,
    /// The destination would nest a repository.
    NestedRepository,
    /// The operation was cancelled.
    Cancelled,
    /// An operation failed and can be retried.
    OperationFailed,
    /// A credential-free failure from an explicit transport.
    Transport(crate::remotes::RemoteNotice),
    /// Native folder action failed.
    FolderActionFailed,
    /// External desktop tool is unavailable or could not be opened.
    DesktopToolFailed,
}

/// Optional starter files and explicit initial commit identity.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RepositoryTemplates {
    pub readme: bool,
    pub ignore: bool,
    pub attributes: bool,
    pub license_holder: Option<String>,
    pub initial_author: Option<crate::changes::CommitAuthor>,
}

/// Data consumed by the repository workspace view.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // Independent onboarding, storage, Git availability and watcher status.
pub struct RepositoryView {
    /// GitHub account and repository views.
    pub github: crate::github::View,
    /// A fresh local profile can start with optional GitHub onboarding.
    pub offer_welcome: bool,
    /// Configured remote endpoints and transport status.
    pub remotes: Option<crate::remotes::RemotesView>,
    /// Branches, history and merge state for the active workspace.
    pub navigation: Option<crate::navigation::NavigationView>,
    /// Active changes workspace, after a real inspection.
    pub changes: Option<crate::changes::ChangesView>,
    /// Saved catalog and selected history.
    pub recent: RecentRepositories,
    /// A known unavailable path in the catalog.
    pub unavailable: Vec<PathBuf>,
    /// Last inspected active workspace.
    pub active: Option<Workspace>,
    /// Canonical path awaiting authorization.
    pub candidate: Option<PathBuf>,
    /// Current operation.
    pub activity: Activity,
    /// Requested destination while provisioning or cancelling.
    pub destination: Option<PathBuf>,
    /// Successful publication awaiting the separate trust decision.
    pub provisioned: Option<ProvisionKind>,
    /// Most recent recoverable operation issue.
    pub issue: Option<WorkspaceIssue>,
    /// Sanitized diagnostic detail for policy or feature rejections (never contains secrets or raw stderr).
    pub issue_detail: Option<String>,
    /// Native Git is available.
    pub git_available: bool,
    /// Most recent Settings identity operation.
    pub identity: Option<IdentityResult>,
    /// Resolved desktop integrations.
    pub integrations: IntegrationView,
    /// Preferences or recents could not be loaded or saved.
    pub storage_issue: bool,
    /// Native watcher is active. Focus and manual refresh remain available.
    pub watching: bool,
    /// Transfer status of the current clone.
    pub progress: Option<TransferProgress>,
    /// Active OpenSSH host or private key prompt.
    pub ssh_prompt: Option<crate::remotes::SshPrompt>,
    /// Canonical directory awaiting explicit Git ownership approval.
    pub ownership_path: Option<PathBuf>,
}

/// Per-user external tool overrides. An unset path selects automatic discovery.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IntegrationPreferences {
    /// Absolute path to the editor executable or application bundle.
    pub editor: Option<PathBuf>,
    /// Absolute path to the terminal executable or application bundle.
    pub terminal: Option<PathBuf>,
}

impl IntegrationPreferences {
    /// Access the configured path for a tool.
    #[must_use]
    pub fn path(&self, tool: DesktopTool) -> Option<&Path> {
        match tool {
            DesktopTool::Editor => self.editor.as_deref(),
            DesktopTool::Terminal => self.terminal.as_deref(),
        }
    }
}

/// The preferences and resolved application names available to the UI.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IntegrationView {
    /// Explicit per-user overrides.
    pub preferences: IntegrationPreferences,
    /// Detected editor display name.
    pub editor: Option<String>,
    /// Detected terminal display name.
    pub terminal: Option<String>,
}

/// Native application to launch for the active workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopTool {
    /// The system terminal at the active workspace.
    Terminal,
    /// The configured editor at the active workspace.
    Editor,
}

/// Intent sent by the native view to the worker coordinator.
#[derive(Clone)]
pub enum RepositoryAction {
    /// Respond once to the active SSH prompt. An absent answer declines the request.
    AnswerSsh(u64, Option<crate::secrets::SecretString>),
    /// Dispatch an explicit GitHub action.
    Github(crate::github::Action),
    /// Continue with local Git and remember the first-run choice.
    DismissWelcome,
    /// Apply a reviewed remote operation.
    Remote(crate::remotes::RemoteIntent),
    /// Request a branch, history or merge operation.
    Navigate(crate::navigation::NavigationIntent),
    /// Dispatch an intent for the active changes workspace.
    Changes(crate::changes::ChangesIntent),
    /// Ask the native platform dialog for a folder.
    Browse,
    /// Choose a parent directory for a new workspace.
    BrowseDestination,
    /// Repeat native Git discovery after installation or configuration.
    RetryGit,
    /// Resolve a typed or chosen repository location.
    Open(PathBuf),
    /// Accept or decline the candidate currently shown.
    Authorize { path: PathBuf, accepted: bool },
    /// Approve Git ownership for the exact offered canonical repository for this session.
    AuthorizeOwnership { path: PathBuf, accepted: bool },
    /// Remove a path from the catalog.
    Forget(PathBuf),
    /// Reveal an existing folder.
    Reveal(PathBuf),
    /// Launch a known native tool for the active workspace.
    OpenDesktopTool { tool: DesktopTool, path: PathBuf },
    /// Reinspect the current workspace.
    Refresh,
    /// Persist the current runtime diagnostics and open their folder.
    ShowRuntimeLog(String),
    /// The native window gained or lost focus.
    Focus(bool),
    /// Initialize a repository in a new directory.
    Create {
        destination: PathBuf,
        branch: String,
        templates: RepositoryTemplates,
    },
    /// Clone from an explicitly submitted public URL.
    Clone { destination: PathBuf, url: String },
    /// Clone via an explicitly selected transport and authentication method.
    CloneRemote {
        destination: PathBuf,
        url: String,
        auth: crate::remotes::Auth,
    },
    /// Cancel the current request.
    Cancel,
    /// Save changed local appearance preferences.
    SavePreferences(Preferences),
    /// Save explicit editor and terminal preferences.
    SaveIntegrations(IntegrationPreferences),
    /// Read or edit the selected Git configuration scope.
    GitIdentity(IdentityScope, Option<Box<IdentityEdit>>),
}

impl std::fmt::Debug for RepositoryAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let action = match self {
            Self::AnswerSsh(..) => "AnswerSsh",
            Self::Github(_) => "Github",
            Self::DismissWelcome => "DismissWelcome",
            Self::Browse => "Browse",
            Self::Changes(_) => "Changes",
            Self::Navigate(_) => "Navigate",
            Self::BrowseDestination => "BrowseDestination",
            Self::Open(_) => "Open",
            Self::Authorize { .. } => "Authorize",
            Self::AuthorizeOwnership { .. } => "AuthorizeOwnership",
            Self::Forget(_) => "Forget",
            Self::Reveal(_) => "Reveal",
            Self::OpenDesktopTool { .. } => "OpenDesktopTool",
            Self::Refresh => "Refresh",
            Self::ShowRuntimeLog(_) => "ShowRuntimeLog",
            Self::Focus(_) => "Focus",
            Self::Create { .. } => "Create",
            Self::Clone { .. } | Self::CloneRemote { .. } => "Clone",
            Self::Remote(_) => "Remote",
            Self::Cancel => "Cancel",
            Self::RetryGit => "RetryGit",
            Self::SavePreferences(_) => "SavePreferences",
            Self::SaveIntegrations(_) => "SaveIntegrations",
            Self::GitIdentity(..) => "GitIdentity",
        };
        f.write_str(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_repository_catalog_stays_bounded_and_forget_preserves_other_entries() {
        let mut recent = RecentRepositories::default();
        for index in 0..=MAX_RECENT_REPOSITORIES {
            recent.open(PathBuf::from(format!("repo-{index}")));
        }
        assert_eq!(recent.paths.len(), MAX_RECENT_REPOSITORIES);
        assert!(!recent.paths.contains(&PathBuf::from("repo-0")));
        let old = PathBuf::from("repo-1");
        recent.open(old.clone());
        assert_eq!(recent.paths.first(), Some(&old));
        assert_eq!(recent.last.as_ref(), Some(&old));
        assert_eq!(recent.paths.iter().filter(|path| **path == old).count(), 1);
        recent.forget(&old);
        assert!(recent.last.is_none());
        assert_eq!(recent.paths.len(), MAX_RECENT_REPOSITORIES - 1);
    }

    #[test]
    fn ssh_response_debug_output_never_contains_the_answer() {
        let fixture = "fixture-passphrase";
        let action = RepositoryAction::AnswerSsh(42, Some(fixture.into()));
        assert_eq!(format!("{action:?}"), "AnswerSsh");
        assert_eq!(Preferences::default().auto_fetch_minutes, 0);
    }
}
