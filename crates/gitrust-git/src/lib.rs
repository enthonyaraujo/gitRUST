//! Local Git inspection and mutation with a bounded background executor.

mod command;
mod creation;
mod diff;
mod engine;
mod executable;
mod history;
mod model;
mod mutation;
mod process;
mod repository;
mod ssh_prompt;
mod status;
mod transport;

pub use command::{DiffTarget, HistoryPage, Inspection, OperationSafetyClass, RepoPath, Request};
pub use creation::{CloneRepository, CloneSource, CreateRepository};
pub use diff::{DiffFile, DiffHunk, DiffLine, DiffLineKind, RepositoryDiff};
pub use engine::{
    AbortProof, BranchSource, CommitDetails, CommitFile, ComparisonDetails, EngineOptions,
    GitEngine, GitTask, GitTaskId, GitTaskState, HeadCommitSummary, MergeState, NavigationOutcome,
    NavigationResult, NavigationSnapshot, RefMutation, RefTip, TaskReport, TaskValue,
};
pub use engine::{MergePreview, RebaseProof, RemoteRequest, RemoteResult, RemoteSnapshot};
pub use executable::{GitExecutable, GitVersion};
pub use history::{
    BranchInfo, BranchList, CommitInfo, CommitSignature, History, Signature, TagInfo,
};
pub use model::{
    FileChange, GitError, GitPath, HeadState, ObjectId, OutputStream, ProcessOutput, ReferenceName,
};
pub use mutation::{
    ChangePatch, Mutation, MutationAction, change_rows, change_rows_with_conflicts,
};
pub use repository::{RepositoryCandidate, RepositoryIdentity, RepositoryInfo, TrustedRepository};
pub use status::{BranchStatus, EntryKind, RepositoryStatus, StatusEntry, SubmoduleState};
pub use transport::{RemoteEndpoint, ssh_bridge};

/// Stage in which this crate becomes functional.
pub const STAGE_STATUS: gitrust_core::CrateStageStatus =
    gitrust_core::CrateStageStatus::Active { stage: 2 };
