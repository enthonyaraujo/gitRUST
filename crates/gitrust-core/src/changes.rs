//! UI-independent workspace intents and display data for changes and commits.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

/// Which copy of a file is being inspected.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ChangeSide {
    /// HEAD to index.
    Staged,
    /// Index to working tree.
    Unstaged,
    /// File outside the index.
    Untracked,
    /// Git reports unresolved index entries.
    Conflict,
}

/// Stable identity within one repository snapshot.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ChangeKey {
    /// Native repository-relative path.
    pub path: PathBuf,
    /// Comparison layer.
    pub side: ChangeSide,
}

/// How to resolve an unmerged conflict entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictResolution {
    /// Keep the local ("ours" / stage 2) version and mark resolved.
    Ours,
    /// Keep the incoming ("theirs" / stage 3) version and mark resolved.
    Theirs,
}

/// Structural classification of an unmerged conflict.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    /// Both sides exist in the index (content conflict).
    Content,
    /// One side modified or added the path while the other deleted it.
    ModifyDelete {
        /// Whether "ours" (stage 2) contains the file.
        ours_present: bool,
        /// Whether "theirs" (stage 3) contains the file.
        theirs_present: bool,
    },
}

/// Guided conflict metadata for one unmerged file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConflictInfo {
    /// Whether both sides exist or one side deleted the file.
    pub kind: ConflictKind,
    /// Number of `<<<<<<<` conflict marker regions currently on disk, when readable as text.
    pub markers: Option<usize>,
}

/// A row in the real changes workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangedPath {
    /// File and comparison layer.
    pub key: ChangeKey,
    /// Git status letter.
    pub status: char,
    /// Previous path for a rename or copy.
    pub from: Option<PathBuf>,
    /// Permission or file type changed.
    pub mode_changed: bool,
    /// Guided conflict metadata when `key.side == ChangeSide::Conflict`.
    pub conflict: Option<ConflictInfo>,
}

/// A changed line or an entire hunk in the selected preview.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PatchSelection {
    /// Zero-based hunk position.
    pub hunk: usize,
    /// Zero-based line within the hunk. None selects the hunk.
    pub line: Option<usize>,
}

/// Display form of a numbered diff line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatchLine {
    /// Base line number if present.
    pub old: Option<u32>,
    /// Target line number if present.
    pub new: Option<u32>,
    /// Display text decoded from the original bytes.
    pub text: String,
    /// Whether the content had a newline.
    pub newline: bool,
}

/// Display form of a hunk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatchHunk {
    /// Unified range and section heading.
    pub header: String,
    /// Numbered lines.
    pub lines: Vec<PatchLine>,
}

/// An indexed display row referencing the preview's text and hunks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatchRow {
    /// A mode, rename, binary, or combined diff header.
    Metadata(usize),
    /// Start of a hunk.
    Hunk(usize),
    /// Old and new line positions within the same hunk.
    Lines(usize, [Option<usize>; 2]),
    /// A missing newline marker for the specified sides.
    NoNewline([bool; 2]),
}

/// Parameters of an advanced diff view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiffOptions {
    /// Ignore all whitespace when Git computes the patch.
    pub ignore_whitespace: bool,
    /// Number of unchanged lines around each hunk.
    pub context: u8,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            context: 3,
        }
    }
}

/// Render-ready pixels decoded off the UI thread.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiffImage {
    pub size: [usize; 2],
    pub rgba: Arc<[u8]>,
}

/// Binary size and optional decoded image for each side.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BinaryDiff {
    pub sizes: [Option<u64>; 2],
    pub images: [Option<DiffImage>; 2],
    pub difference: Option<DiffImage>,
}

/// Bidi controls that can reorder source text.
#[must_use]
pub const fn bidi_control(ch: char) -> bool {
    matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Which operations can use the preview's hunk and line selectors.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PartialActions {
    /// Display only.
    #[default]
    None,
    /// Stage or unstage selected lines.
    Index,
    /// Stage or discard selected working-tree lines.
    Worktree,
}

/// A worker-prepared preview for the selected change.
#[derive(Clone, Debug)]
pub struct ChangePreview {
    /// Selected file.
    pub key: ChangeKey,
    /// Raw diff decoded as text for the clipboard.
    pub text: String,
    /// Binary content.
    pub binary: bool,
    pub media: Option<Arc<BinaryDiff>>,
    pub options: DiffOptions,
    pub has_bidi: bool,
    /// Textual hunks.
    pub hunks: Vec<PatchHunk>,
    /// Textual headers outside regular hunks.
    pub metadata: Vec<String>,
    /// The indexed unified projection.
    pub unified: Vec<PatchRow>,
    /// Cache populated on the first call to `split_rows`.
    pub split: OnceLock<Vec<PatchRow>>,
    /// Maximum approximate monospaced width, in columns.
    pub columns: usize,
    /// The engine can safely apply selected hunks or lines.
    pub partial: PartialActions,
}

impl PartialEq for ChangePreview {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.text == other.text
            && self.binary == other.binary
            && self.media == other.media
            && self.options == other.options
            && self.has_bidi == other.has_bidi
            && self.hunks == other.hunks
            && self.metadata == other.metadata
            && self.unified == other.unified
            && self.columns == other.columns
            && self.partial == other.partial
    }
}

impl Eq for ChangePreview {}

impl ChangePreview {
    /// Build the side-by-side projection once, when the view needs it.
    #[must_use]
    pub fn split_rows(&self) -> &[PatchRow] {
        self.split.get_or_init(|| {
            let mut rows = Vec::new();
            for &row in &self.unified {
                match row {
                    PatchRow::Metadata(_) | PatchRow::Hunk(_) => rows.push(row),
                    PatchRow::Lines(hunk, [Some(primary), counterpart]) => {
                        let lines = &self.hunks[hunk].lines;
                        let pair = if lines[primary].old.is_some() {
                            [Some(primary), counterpart]
                        } else if counterpart.is_none() {
                            [None, Some(primary)]
                        } else {
                            continue;
                        };
                        rows.push(PatchRow::Lines(hunk, pair));
                        let marker = pair.map(|index| index.is_some_and(|i| !lines[i].newline));
                        if marker.into_iter().any(|missing| missing) {
                            rows.push(PatchRow::NoNewline(marker));
                        }
                    }
                    PatchRow::Lines(_, [None, _]) | PatchRow::NoNewline(_) => {}
                }
            }
            rows
        })
    }
}

/// Explicit author information. It is scoped to a commit request.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommitAuthor {
    /// Display name.
    pub name: String,
    /// Email address.
    pub email: String,
}

impl CommitAuthor {
    /// Check whether the identity can be passed to Git for a commit.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let valid = |text: &str| {
            !text.is_empty()
                && text.len() <= 4096
                && !text
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '<' | '>'))
        };
        let email = self.email.trim();
        valid(self.name.trim())
            && valid(email)
            && email.contains('@')
            && !email.chars().any(char::is_whitespace)
    }
}

/// Explicit signing approval for one commit.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum CommitSigning {
    /// Create an unsigned commit.
    #[default]
    None,
    /// Use the trusted system GPG binary with a selected fingerprint.
    OpenPgp(String),
    /// Use the trusted system OpenSSH binary with an explicit key path.
    Ssh(PathBuf),
}

/// Commit text and explicit operation preferences.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct CommitDraft {
    /// One-line summary.
    pub title: String,
    /// Optional longer text.
    pub description: String,
    /// Explicitly selected committer identity.
    pub author: CommitAuthor,
    /// Signer and key selection.
    pub signing: CommitSigning,
    /// Rewrite the current commit after confirmation.
    pub amend: bool,
    /// Options selected for one commit.
    pub options: CommitOptions,
}

/// Independent options for creating a commit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CommitOptions {
    /// Append a DCO sign-off trailer using the committer identity.
    pub signoff: bool,
    /// Permit an unchanged index for a new commit.
    pub allow_empty: bool,
    /// Request a regular push to the configured upstream after a successful new commit.
    pub push_after: bool,
}

impl std::fmt::Debug for CommitDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitDraft")
            .field("amend", &self.amend)
            .finish_non_exhaustive()
    }
}

/// How untracked files are removed during a confirmed discard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DiscardMode {
    /// Move untracked files to the OS Trash / Recycle Bin (safe default).
    #[default]
    Trash,
    /// Permanently delete untracked files after explicit fallback confirmation.
    Permanent,
}

/// Worker-prepared list of the content covered by discard confirmation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscardReview {
    /// Request identity within the workspace.
    pub id: u64,
    /// Every affected path and the corresponding diff.
    pub files: Vec<ChangePreview>,
    /// Set when moving untracked files to the OS Trash failed and explicit permanent fallback is offered.
    pub trash_failed: bool,
}

/// A workspace action tied to the displayed version.
#[derive(Clone)]
pub struct ChangesIntent {
    /// Snapshot version.
    pub version: u64,
    /// Action to perform.
    pub command: ChangesCommand,
}

/// Changes workspace commands.
#[derive(Clone)]
pub enum ChangesCommand {
    /// Read the root ignore file for editing.
    LoadIgnore,
    /// Change the root ignore file.
    Ignore(IgnoreEdit),
    /// Load a file preview.
    Preview(ChangeKey),
    /// Load a display-only patch with advanced options.
    PreviewOptions(ChangeKey, DiffOptions),
    /// Stage selected paths.
    Stage(Vec<ChangeKey>),
    /// Unstage selected paths.
    Unstage(Vec<ChangeKey>),
    /// Apply a subset of bytes from the selected preview.
    Partial(ChangeKey, Vec<PatchSelection>),
    /// Discard the exact selected worktree lines after a destructive confirmation.
    DiscardPartial(ChangeKey, Vec<PatchSelection>),
    /// Read all affected files for confirmation.
    ReviewDiscard(Vec<ChangeKey>),
    /// Confirm a specific destructive review.
    Discard {
        /// Review identifier.
        id: u64,
        /// Safe Trash default or explicit permanent deletion fallback.
        mode: DiscardMode,
    },
    /// Close a destructive review.
    DismissDiscard,
    /// Read the current commit for amend.
    LoadAmend,
    /// Open a new-commit composer and load local author information.
    LoadAuthor,
    /// Save the specified commit draft.
    Commit(CommitDraft),
    /// Commit after confirming the oversized blob warning.
    CommitReviewed(CommitDraft),
    /// Soft-reset the latest commit on the active branch and restore its message.
    UndoCommit {
        /// Expected HEAD commit object ID.
        expected_head: String,
    },
    /// Resolve a conflicted path by choosing ours or theirs and staging the result.
    ResolveConflict {
        /// Repository-relative conflicted path.
        path: PathBuf,
        /// Resolution side.
        strategy: ConflictResolution,
    },
    /// Open a specific repository-relative file in the configured external editor.
    OpenInEditor(PathBuf),
    /// Select a repository-relative file in the system file manager.
    RevealFile(PathBuf),
}

/// An edit of the root ignore file.
#[derive(Clone, Debug)]
pub enum IgnoreEdit {
    /// Replace a previously read file using exact text as a precondition.
    Replace { expected: String, text: String },
    /// Add a literal, repository-relative ignore pattern.
    Append { path: PathBuf, kind: IgnoreKind },
}

/// Pattern generated from a selected file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IgnoreKind {
    File,
    Extension,
    Folder,
}

/// Non-sensitive terminal feedback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangesNotice {
    /// Index or worktree updated.
    Updated,
    /// Commit published.
    Committed,
    /// Latest commit was undone and its changes remain staged.
    Undone,
    /// The operation used a stale snapshot.
    Stale,
    /// No valid author was supplied.
    AuthorRequired,
    /// Explicit signing did not succeed.
    SigningFailed,
    /// An oversized Git blob needs explicit approval.
    LargeObject,
    /// OS Trash could not accept the discarded untracked file(s); permanent deletion requires explicit fallback confirmation.
    TrashUnavailable,
    /// Git rejected an unsupported or unsafe operation.
    Unsupported,
    /// Operation did not complete; refresh before retrying.
    Failed,
}

/// Summary of the latest commit on the active branch for undo controls.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LastCommitSummary {
    /// Full object ID of HEAD.
    pub id: String,
    /// First-line commit summary.
    pub subject: String,
    /// Whether undoing this commit is permitted in the current state.
    pub can_undo: bool,
    /// Whether this commit appears to have been pushed to the upstream branch.
    pub pushed: bool,
}

/// Current active changes workspace projection.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChangesView {
    /// Identity of this authorized repository workspace.
    pub identity: u64,
    /// Workspace snapshot ID.
    pub version: u64,
    /// Actual Git rows.
    pub rows: Arc<[ChangedPath]>,
    /// Worker-prepared patch.
    pub preview: Option<Arc<ChangePreview>>,
    /// Reviewed root ignore file text.
    pub ignore_text: Option<Arc<str>>,
    /// Confirmation content for destructive work.
    pub discard: Option<Arc<DiscardReview>>,
    /// Draft prefill from local Git, if requested.
    pub draft: Option<Arc<CommitDraft>>,
    /// Restored `(title, description)` after undoing the latest commit.
    pub restored_message: Option<Arc<(String, String)>>,
    /// Latest commit metadata for the Undo Last Commit bar.
    pub last_commit: Option<LastCommitSummary>,
    /// Current operation result.
    pub notice: Option<ChangesNotice>,
    /// A request is running for this workspace.
    pub busy: bool,
}

impl std::fmt::Debug for ChangesIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangesIntent")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ChangesCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChangesCommand")
    }
}
