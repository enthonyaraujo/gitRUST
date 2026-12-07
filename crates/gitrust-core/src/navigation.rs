//! Native branch, history and merge state shared by the coordinator and UI.
#![allow(missing_docs)]

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use crate::changes::{ChangePreview, CommitAuthor, CommitDraft};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub name: Arc<[u8]>,
    pub label: String,
    pub commit: String,
    pub upstream: Option<String>,
    pub divergence: Option<(u64, u64)>,
    pub remote: bool,
    pub current: bool,
    pub occupied: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Person {
    pub name: String,
    pub email: String,
    pub time: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Revision {
    pub id: String,
    pub subject: String,
    pub author: Person,
    pub parents: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryRow {
    pub revision: Revision,
    /// Lane of the commit, using stable lane numbering across pages.
    pub node: usize,
    /// Visible segments for every active lane. Edges end at the next row.
    pub edges: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tag {
    pub name: Arc<[u8]>,
    pub label: String,
    pub object: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryFile {
    pub path: PathBuf,
    pub previous: Option<PathBuf>,
    pub lines: Option<(u64, u64)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureKind {
    OpenPgp,
    Ssh,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Details {
    pub revision: Revision,
    pub committer: Person,
    pub message: String,
    pub signature: Option<SignatureKind>,
    pub parent: Option<String>,
    pub files: Vec<HistoryFile>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequencerKind {
    CherryPick,
    Revert,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Merge {
    #[default]
    None,
    Active {
        source: String,
        unresolved: usize,
        can_abort: bool,
    },
    Sequencer {
        kind: SequencerKind,
        unresolved: usize,
    },
    Incompatible,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavigationNotice {
    BranchUpdated,
    TagsUpdated,
    Integrated,
    FastForward,
    MergePending,
    SquashStaged,
    SquashConflicts,
    Stashed,
    StashedAndSwitched,
    StashedSwitchBlocked,
    StashApplied,
    StashPopped,
    StashDropped,
    StashConflicts,
    MergeCommitted,
    MergeAborted,
    SequencerCompleted(SequencerKind),
    SequencerPending,
    SequencerContinued,
    SequencerSkipped,
    SequencerAborted,
    Stale,
    InvalidRef,
    Occupied,
    Unmerged,
    SwitchBlocked,
    Dirty,
    AuthorRequired,
    SigningFailed,
    Incompatible,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Pagination {
    Initial,
    More,
    #[default]
    End,
    Limit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchComparison {
    pub branch: Reference,
    pub head: String,
    pub ahead: u64,
    pub behind: u64,
    pub ahead_commits: Vec<Revision>,
    pub behind_commits: Vec<Revision>,
    pub files: Vec<HistoryFile>,
    pub patch: Option<Arc<ChangePreview>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchMergePreview {
    pub branch: Reference,
    pub head: String,
    pub clean: bool,
    pub conflicts: Vec<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StashEntry {
    pub id: String,
    pub subject: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HistoryQuery {
    Message(String),
    Author(String),
    Sha(String),
    Path(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryResults {
    pub rows: Arc<Vec<HistoryRow>>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NavigationView {
    pub version: u64,
    pub identity: u64,
    pub head: Option<String>,
    pub root: Option<String>,
    pub refs: Arc<[Reference]>,
    pub history: Arc<Vec<HistoryRow>>,
    pub search_results: Option<HistoryResults>,
    pub tags: Arc<BTreeMap<String, Vec<Tag>>>,
    pub pagination: Pagination,
    pub all_refs: bool,
    pub details: Option<Arc<Details>>,
    pub patch: Option<Arc<ChangePreview>>,
    pub merge: Merge,
    pub author: CommitAuthor,
    pub busy: bool,
    pub worktree_dirty: bool,
    pub notice: Option<NavigationNotice>,
    pub comparison: Option<BranchComparison>,
    pub merge_preview: Option<BranchMergePreview>,
    pub stashes: Option<Arc<[StashEntry]>>,
    pub default_branch: Option<Arc<[u8]>>,
}

#[derive(Clone, Debug)]
pub struct NavigationIntent {
    pub version: u64,
    pub command: NavigationCommand,
}

#[derive(Clone, Debug)]
pub enum BranchBase {
    Head,
    Ref(Reference),
    Commit(String),
}

#[derive(Clone, Debug)]
pub enum NavigationCommand {
    UseAllRefs(bool),
    More,
    Search(HistoryQuery),
    ClearSearch,
    Compare(Reference),
    ComparePatch(PathBuf),
    PreviewMerge(Reference),
    ListStash,
    Stash(Option<String>),
    StashApply {
        index: usize,
        expected_id: String,
    },
    StashPop {
        index: usize,
        expected_id: String,
    },
    StashDrop {
        index: usize,
        expected_id: String,
    },
    Details(String, Option<String>),
    Amend(String),
    Patch(String, Option<String>, PathBuf),
    PatchOptions(String, Option<String>, PathBuf, crate::changes::DiffOptions),
    Create(String, BranchBase),
    Switch(Reference),
    CheckoutDetached(String),
    StashAndSwitch(Reference),
    Rename(Reference, String),
    Delete(Reference),
    ForceDelete(Reference),
    CreateTag {
        name: String,
        commit: String,
        annotation: Option<String>,
        author: CommitAuthor,
    },
    DeleteTag(Tag),
    Merge(Reference, CommitAuthor),
    MergeReviewed(String, Reference, CommitAuthor),
    Squash(Reference, CommitAuthor),
    Rebase(Reference),
    Finish(String, CommitDraft),
    Abort,
    AbortConfirmed,
    CherryPick(String),
    Revert(String),
    ContinueSequencer(SequencerKind),
    SkipSequencer(SequencerKind),
    AbortSequencer(SequencerKind),
}
