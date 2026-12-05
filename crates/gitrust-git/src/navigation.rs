use std::{
    collections::BTreeSet,
    ffi::OsString,
    fmt::{self, Write as _},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use gitrust_core::{
    changes::{ChangeKey, ChangeSide, CommitAuthor, CommitDraft, CommitSigning},
    navigation::SequencerKind,
};

use crate::{
    BranchInfo, BranchList, ChangePatch, CommitInfo, GitError, HeadState, Inspection, ObjectId,
    ReferenceName, RepoPath, RepositoryDiff, RepositoryStatus, TagInfo, TaskValue,
    TrustedRepository, change_rows, history::object, model::decimal,
};

use super::{
    Builtin, GitCommandSpec, Runner, checked, git_path, path_from_bytes, process, strip_line_end,
    write,
};

/// Reference and object shown at the time of the action.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefTip {
    /// Full local or remote-tracking reference.
    pub name: ReferenceName,
    /// Expected commit object.
    pub id: ObjectId,
}

/// Starting point for a new local branch.
#[derive(Clone, Debug)]
pub enum BranchSource {
    /// Current HEAD as captured in the mutation snapshot.
    Head,
    /// A selected reference and its observed tip.
    Reference(RefTip),
    /// A selected commit object.
    Commit(ObjectId),
}

/// Branch and merge operations accepted by the local engine.
#[derive(Clone, Debug)]
pub enum RefMutation {
    /// Create a local branch and track its source if it is remote-tracking.
    Create(String, BranchSource),
    /// Switch to an existing local branch.
    Switch(RefTip),
    /// Check out the exact commit without changing a branch reference.
    CheckoutDetached(ObjectId),
    /// Save tracked and untracked changes, then switch to the reviewed branch.
    StashAndSwitch(RefTip),
    /// Rename a local branch.
    Rename(RefTip, String),
    /// Delete a branch integrated into HEAD.
    Delete(RefTip),
    /// Explicitly confirmed deletion even when the branch tip is unmerged.
    ForceDelete(RefTip),
    /// Apply a merge with fast-forward allowed and commit creation deferred.
    Merge(RefTip, CommitAuthor),
    /// Merge the remote-tracking tip previously previewed against exact HEAD.
    MergeReviewed(ObjectId, RefTip, CommitAuthor),
    /// Stage a squash merge for a later regular commit.
    Squash(RefTip, CommitAuthor),
    /// Save tracked and untracked work under refs/stash with an optional custom message.
    Stash(Option<String>),
    /// Apply a reviewed stash entry without removing it from refs/stash.
    StashApply {
        /// Zero-based reflog index (`stash@{index}`).
        index: usize,
        /// Expected commit OID at `stash@{index}`.
        expected_id: ObjectId,
    },
    /// Apply a reviewed stash entry and remove it if there are no conflicts.
    StashPop {
        /// Zero-based reflog index (`stash@{index}`).
        index: usize,
        /// Expected commit OID at `stash@{index}`.
        expected_id: ObjectId,
    },
    /// Permanently drop a reviewed stash entry from refs/stash.
    StashDrop {
        /// Zero-based reflog index (`stash@{index}`).
        index: usize,
        /// Expected commit OID at `stash@{index}`.
        expected_id: ObjectId,
    },
    /// Place a lightweight tag or an annotated tag with the given message.
    CreateTag(String, ObjectId, Option<String>, CommitAuthor),
    /// Delete only the reviewed tag object.
    DeleteTag(RefTip),
    /// Create the merge commit from the current index.
    Finish(ObjectId, CommitDraft),
    /// Abort a merge started with a clean worktree and unchanged since start.
    Abort(Arc<AbortProof>),
    /// Explicitly confirmed abort of an on-disk or edited merge (`git merge --abort`).
    AbortConfirmed,
    /// Apply the selected commit to HEAD using its first parent for a merge.
    CherryPick(ObjectId),
    /// Reverse the selected commit on HEAD using its first parent for a merge.
    Revert(ObjectId),
    /// Continue an interrupted cherry-pick or revert after resolving conflicts.
    ContinueSequencer(SequencerKind),
    /// Skip the current commit in an interrupted cherry-pick or revert.
    SkipSequencer(SequencerKind),
    /// Explicitly confirmed abort of an interrupted cherry-pick or revert.
    AbortSequencer(SequencerKind),
}

impl RefMutation {
    fn changes_worktree(&self) -> bool {
        matches!(
            self,
            RefMutation::Switch(_)
                | RefMutation::CheckoutDetached(_)
                | RefMutation::StashAndSwitch(_)
                | RefMutation::Merge(..)
                | RefMutation::MergeReviewed(..)
                | RefMutation::Squash(..)
                | RefMutation::Finish(..)
                | RefMutation::Abort(_)
                | RefMutation::AbortConfirmed
                | RefMutation::CherryPick(_)
                | RefMutation::Revert(_)
                | RefMutation::ContinueSequencer(_)
                | RefMutation::SkipSequencer(_)
                | RefMutation::AbortSequencer(_)
                | RefMutation::Stash(_)
                | RefMutation::StashApply { .. }
                | RefMutation::StashPop { .. }
        )
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum MergeMode {
    Standard,
    FastForward,
    Squash,
}

/// Current native merge state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergeState {
    /// No merge in progress.
    None,
    /// Source and current unresolved file count.
    Active(ObjectId, usize),
    /// Interrupted cherry-pick or revert with unresolved file count.
    Sequencer(SequencerKind, usize),
    /// Another sequencer operation occupies the worktree.
    Other,
}

/// Summary of the current HEAD commit on an attached branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HeadCommitSummary {
    /// Full object ID of HEAD.
    pub id: ObjectId,
    /// First-line commit subject.
    pub subject: String,
    /// Number of parent commits (0 for root commit, >1 for merge commit).
    pub parents: usize,
}

/// State for the branch selector and merge controls.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NavigationSnapshot {
    /// Branches and HEAD.
    pub refs: BranchList,
    /// Local tags.
    pub tags: Vec<TagInfo>,
    /// Current sequencer state.
    pub merge: MergeState,
    /// Local commit identity, if configured.
    pub author: CommitAuthor,
    /// Current HEAD commit summary when attached to a born branch.
    pub head_commit: Option<HeadCommitSummary>,
}

/// Outcome after Git has returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NavigationOutcome {
    /// Branch list or checkout changed.
    BranchUpdated,
    /// Local tags changed.
    TagsUpdated,
    /// Source is already reachable from HEAD.
    Integrated,
    /// Branch advanced without creating a new commit.
    FastForward,
    /// Three-way merge applied, awaiting resolutions or a commit.
    MergePending,
    /// Squashed changes are staged for an ordinary commit.
    SquashStaged,
    /// The squash left conflicts in the index.
    SquashConflicts,
    /// Working changes were saved in a new stash entry.
    Stashed,
    /// Local changes were saved and the branch changed.
    StashedAndSwitched,
    /// The stash was created but the checkout could not be verified.
    StashedSwitchBlocked,
    /// A stash entry was applied cleanly while remaining in the stash list.
    StashApplied,
    /// A stash entry was applied cleanly and removed from the stash list.
    StashPopped,
    /// A stash entry was dropped from the stash list.
    StashDropped,
    /// Applying or popping a stash left conflicts to resolve (stash kept on pop).
    StashConflicts,
    /// Merge commit created.
    MergeCommitted,
    /// Merge aborted.
    MergeAborted,
    /// Cherry-pick or revert created a commit.
    SequencerCompleted(SequencerKind),
    /// Cherry-pick or revert stopped for user input.
    SequencerPending,
    /// Cherry-pick or revert continued cleanly.
    SequencerContinued,
    /// Cherry-pick or revert skipped cleanly.
    SequencerSkipped,
    /// Cherry-pick or revert aborted cleanly.
    SequencerAborted,
}

/// Bounded divergent histories and changed files from HEAD to the selected tip.
#[derive(Debug)]
pub struct ComparisonDetails {
    /// Total commits reachable only from HEAD.
    pub ahead: u64,
    /// Total commits reachable only from the selected tip.
    pub behind: u64,
    /// First 100 HEAD-only commits in topological order.
    pub ahead_commits: Vec<CommitInfo>,
    /// First 100 selected-tip-only commits in topological order.
    pub behind_commits: Vec<CommitInfo>,
    /// Files in the diff between the two tips.
    pub files: Vec<CommitFile>,
}

/// Conflict prediction for two anchored commits.
#[derive(Debug, Eq, PartialEq)]
pub struct MergePreview {
    /// Git produced a clean merge tree.
    pub clean: bool,
    /// Conflicted paths, in Git's native filename encoding.
    pub conflicts: Vec<PathBuf>,
}

/// Result of a local branch or merge operation.
#[derive(Debug)]
pub struct NavigationResult {
    /// Observed outcome.
    pub outcome: NavigationOutcome,
    /// Opaque abort proof for a clean, app-started merge.
    pub abort: Option<Arc<AbortProof>>,
}

pub(super) type WorktreeBytes = Vec<(PathBuf, Option<Vec<u8>>)>;

/// The exact post-merge state checked again during abort.
#[derive(Eq, PartialEq)]
pub struct AbortProof {
    repository: crate::RepositoryCandidate,
    source: ObjectId,
    status: RepositoryStatus,
    files: WorktreeBytes,
}

impl fmt::Debug for AbortProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AbortProof(<private worktree snapshot>)")
    }
}

/// Changed path and statistics for one selected comparison.
#[derive(Debug)]
pub struct CommitFile {
    /// Current path or, for a deletion, its previous path.
    pub path: PathBuf,
    /// Original path of a move.
    pub previous: Option<PathBuf>,
    /// Added and removed lines, absent for binary changes.
    pub lines: Option<(u64, u64)>,
}

/// Commit and selected parent comparison.
#[derive(Debug)]
pub struct CommitDetails {
    /// Commit object metadata.
    pub commit: CommitInfo,
    /// Selected parent, absent for a root commit.
    pub parent: Option<ObjectId>,
    /// Files changed relative to the selected parent.
    pub files: Vec<CommitFile>,
}

impl Runner<'_> {
    pub(super) fn branches(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<BranchList, GitError> {
        let head = self.head(repo, width)?;
        let command = GitCommandSpec::new(Builtin::ForEachRef).args([
            "--format=%(refname)%00%(objectname)%00%(upstream)%00%(upstream:track)%00%(if)%(worktreepath)%(then)1%(end)%00%(symref)%00",
            "--", "refs/heads/", "refs/remotes/",
        ]);
        let output = self.record(repo.repository().location(), command, &[], false)?;
        BranchList::parse(head, &output, width)
    }

    pub(super) fn stashes(
        &self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<Vec<gitrust_core::navigation::StashEntry>, GitError> {
        let output = self.checked_local(
            repo.repository().location(),
            GitCommandSpec::new(Builtin::Stash).args([
                "list",
                "--max-count=500",
                "--format=%H%x00%gs",
                "--",
            ]),
        )?;
        super::terminated_lines(&output.stdout)?
            .map(|line| {
                let (id, subject) = crate::model::split_once(line, 0)
                    .ok_or(GitError::MalformedOutput("stash entry"))?;
                Ok(gitrust_core::navigation::StashEntry {
                    id: object(id, width)?.as_str().to_owned(),
                    subject: String::from_utf8_lossy(subject).into_owned(),
                })
            })
            .collect()
    }

    pub(super) fn compare_branches(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &RefTip,
    ) -> Result<TaskValue, GitError> {
        self.comparison_tip(repo, width, head, tip)?;
        let (ahead, behind) =
            self.comparison_counts(repo.repository().location(), head, &tip.id)?;
        Ok(TaskValue::BranchComparison(ahead, behind))
    }

    fn comparison_tip(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &RefTip,
    ) -> Result<(), GitError> {
        let list = self.branches(repo, width)?;
        if head_id(&list.head)? != head {
            return Err(GitError::StaleSnapshot);
        }
        if tip_in(&list, tip)?.symbolic {
            return Err(GitError::InvalidReference);
        }
        Ok(())
    }

    fn comparison_counts(
        &mut self,
        cwd: &Path,
        head: &ObjectId,
        other: &ObjectId,
    ) -> Result<(u64, u64), GitError> {
        let range = format!("{}...{}", head.as_str(), other.as_str());
        let output = self.record(
            cwd,
            GitCommandSpec::new(Builtin::RevList).args(["--left-right", "--count", &range, "--"]),
            &[],
            false,
        )?;
        let mut counts = strip_line_end(&output)?.split(|byte| *byte == b'\t');
        let (Some(ahead), Some(behind), None) = (counts.next(), counts.next(), counts.next())
        else {
            return Err(GitError::MalformedOutput("branch comparison"));
        };
        Ok((
            decimal(ahead, "ahead count")?,
            decimal(behind, "behind count")?,
        ))
    }

    pub(super) fn inspect_comparison(
        &mut self,
        trusted: &TrustedRepository,
        width: usize,
        operation: &Inspection,
    ) -> Result<TaskValue, GitError> {
        match operation {
            Inspection::CompareBranches(head, tip) => {
                self.compare_branches(trusted, width, head, tip)
            }
            Inspection::CompareDetails(head, tip) => {
                self.compare_details(trusted, width, head, tip)
            }
            Inspection::ComparePatch {
                head,
                tip,
                path,
                previous_path,
            } => self
                .compare_patch(trusted, width, head, tip, (path, previous_path.as_ref()))
                .map(TaskValue::Change),
            Inspection::MergePreview(head, tip) => self
                .merge_preview(trusted, width, head, tip)
                .map(TaskValue::MergePreview),
            _ => Err(GitError::InvalidArgument("comparison inspection")),
        }
    }

    pub(super) fn compare_details(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &RefTip,
    ) -> Result<TaskValue, GitError> {
        self.comparison_tip(repo, width, head, tip)?;
        let cwd = repo.repository().location();
        let (ahead, behind) = self.comparison_counts(cwd, head, &tip.id)?;
        Ok(TaskValue::CompareDetails(ComparisonDetails {
            ahead,
            behind,
            ahead_commits: self.divergent_commits(cwd, width, head, &tip.id)?,
            behind_commits: self.divergent_commits(cwd, width, &tip.id, head)?,
            files: self.tree_files(cwd, head, &tip.id)?,
        }))
    }

    fn divergent_commits(
        &mut self,
        cwd: &Path,
        width: usize,
        include: &ObjectId,
        exclude: &ObjectId,
    ) -> Result<Vec<CommitInfo>, GitError> {
        let excluded = format!("^{}", exclude.as_str());
        let output = self.record(
            cwd,
            GitCommandSpec::new(Builtin::RevList).args([
                "--topo-order",
                "--max-count=100",
                include.as_str(),
                &excluded,
                "--",
            ]),
            &[],
            false,
        )?;
        let ids = super::terminated_lines(&output)?
            .map(|line| object(line, width))
            .collect::<Result<Vec<_>, _>>()?;
        self.read_commits(cwd, ids, width)
    }

    pub(super) fn compare_patch(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &RefTip,
        paths: (&RepoPath, Option<&RepoPath>),
    ) -> Result<ChangePatch, GitError> {
        self.comparison_tip(repo, width, head, tip)?;
        self.tree_patch(
            repo.repository().location(),
            head,
            &tip.id,
            paths,
            width,
            gitrust_core::changes::DiffOptions::default(),
        )
    }

    pub(super) fn merge_preview(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &RefTip,
    ) -> Result<MergePreview, GitError> {
        self.comparison_tip(repo, width, head, tip)?;
        let directory = tempfile::Builder::new()
            .prefix("gitrust-merge-preview-")
            .tempdir()
            .map_err(GitError::io)?;
        let primary = repo.repository().identity().common_dir().join("objects");
        let alternate = quote_alternate(&primary);
        let output = self.run_policy(
            Some(repo.repository().location()),
            GitCommandSpec::new(Builtin::MergeTree).args([
                "--write-tree",
                "--name-only",
                "--no-messages",
                "-z",
                "--",
                head.as_str(),
                tip.id.as_str(),
            ]),
            &[],
            self.limits,
            process::Policy::PreviewObjects(directory.path(), &alternate),
            &[],
        )?;
        let clean = match output.status.code() {
            Some(0) => true,
            Some(1) => false,
            _ => return Err(GitError::InvalidArgument("merge preview")),
        };
        let mut fields = crate::model::records(&output.stdout)?;
        object(
            fields
                .next()
                .ok_or(GitError::MalformedOutput("merge preview"))?,
            width,
        )?;
        let mut conflicts = std::collections::BTreeSet::new();
        for path in fields {
            self.control.check()?;
            conflicts.insert(RepoPath::new(path_from_bytes(path)?)?.as_path().to_owned());
        }
        if clean && !conflicts.is_empty() {
            return Err(GitError::MalformedOutput("merge preview conflicts"));
        }
        Ok(MergePreview {
            clean,
            conflicts: conflicts.into_iter().collect(),
        })
    }

    pub(super) fn navigation(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        include_tags: bool,
    ) -> Result<NavigationSnapshot, GitError> {
        let refs = self.branches(repo, width)?;
        let merge = if repo.repository().worktree().is_none() || blocking_rebase_or_autostash(repo)?
        {
            MergeState::Other
        } else if let Some(kind) = sequencer_kind(repo, width)? {
            let status = self.worktree_status(repo, width, false)?;
            MergeState::Sequencer(
                kind,
                status
                    .entries
                    .iter()
                    .filter(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
                    .count(),
            )
        } else if let Some(source) = merge_source(repo, width)? {
            let status = self.worktree_status(repo, width, false)?;
            MergeState::Active(
                source,
                status
                    .entries
                    .iter()
                    .filter(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
                    .count(),
            )
        } else if incompatible(repo)? {
            MergeState::Other
        } else {
            MergeState::None
        };
        let (draft, _) = self.draft(repo, width, false)?;
        let head_commit = match &refs.head {
            HeadState::Attached(_, id) => self
                .read_commit(repo.repository().location(), id.clone())
                .ok()
                .map(|(commit, _)| HeadCommitSummary {
                    id: id.clone(),
                    subject: String::from_utf8_lossy(&commit.subject).into_owned(),
                    parents: commit.parents.len(),
                }),
            HeadState::Unborn(_) | HeadState::Detached(_) => None,
        };
        Ok(NavigationSnapshot {
            refs,
            tags: if include_tags {
                self.tags(repo, width)?
            } else {
                Vec::new()
            },
            merge,
            author: draft.author,
            head_commit,
        })
    }

    pub(super) fn mutate_navigation(
        &mut self,
        repo: &TrustedRepository,
        expected: &RepositoryStatus,
        operation: &RefMutation,
    ) -> Result<TaskValue, GitError> {
        let prepared = self.prepare(repo)?;
        let width = prepared.width;
        if prepared.safety.has_lfs && operation.changes_worktree() {
            return Err(GitError::UnsupportedRepositoryFeature(
                "Git LFS worktree mutations are disabled to prevent pointer corruption",
            ));
        }
        let cwd = repo
            .repository()
            .worktree()
            .ok_or(GitError::UnsupportedRepositoryFeature(
                "branch mutation in bare repository",
            ))?;
        let (status, snapshot) =
            self.navigation_mutation_status(repo, width, expected, operation)?;
        let result = self.apply_navigation(repo, width, cwd, &status, &snapshot, operation)?;
        Ok(TaskValue::NavigationResult(result))
    }

    #[allow(clippy::too_many_lines)] // Keep the typed navigation mutation dispatch together.
    fn apply_navigation(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        cwd: &Path,
        status: &RepositoryStatus,
        snapshot: &NavigationSnapshot,
        operation: &RefMutation,
    ) -> Result<NavigationResult, GitError> {
        let result = match operation {
            RefMutation::Merge(tip, author) | RefMutation::Squash(tip, author) => {
                let HeadState::Attached(_, head) = &snapshot.refs.head else {
                    return Err(GitError::InvalidReference);
                };
                let source = &local_tip(&snapshot.refs, tip)?.id;
                let mode = if matches!(operation, RefMutation::Squash(..)) {
                    MergeMode::Squash
                } else {
                    MergeMode::Standard
                };
                self.merge_object(repo, width, head, source, status, author, mode)?
            }
            RefMutation::MergeReviewed(reviewed_head, tip, author) => {
                if !matches!(&snapshot.refs.head, HeadState::Attached(_, head) if head == reviewed_head)
                {
                    return Err(GitError::StaleSnapshot);
                }
                let target = tip_in(&snapshot.refs, tip)?;
                if !target.remote_tracking || target.symbolic {
                    return Err(GitError::InvalidReference);
                }
                self.merge_object(
                    repo,
                    width,
                    reviewed_head,
                    &target.id,
                    status,
                    author,
                    MergeMode::Standard,
                )?
            }
            RefMutation::CheckoutDetached(id) => {
                self.require_commit(cwd, id, width)?;
                self.switch_checkout(cwd, id.as_str(), true)?;
                result(NavigationOutcome::BranchUpdated)
            }
            RefMutation::StashAndSwitch(tip) => {
                self.stash_and_switch(repo, width, status, snapshot, tip)?
            }
            RefMutation::Stash(message) => {
                self.stash_worktree(repo, width, status, &snapshot.author, message.as_deref())?
            }
            RefMutation::StashApply { index, expected_id } => {
                self.stash_restore(repo, width, *index, expected_id, false)?
            }
            RefMutation::StashPop { index, expected_id } => {
                self.stash_restore(repo, width, *index, expected_id, true)?
            }
            RefMutation::StashDrop { index, expected_id } => {
                self.stash_drop(repo, width, *index, expected_id)?
            }
            RefMutation::Finish(source, draft) => {
                self.finish_merge(repo, width, snapshot, source, draft)?
            }
            RefMutation::CreateTag(name, id, message, author) => {
                self.validate_ref_namespace(repo, "refs/tags", None)?;
                self.create_tag(cwd, width, name, id, message.as_deref(), author)?;
                result(NavigationOutcome::TagsUpdated)
            }
            RefMutation::DeleteTag(tag) => {
                self.validate_ref_namespace(repo, "refs/tags", None)?;
                self.delete_tag(cwd, &snapshot.tags, tag)?;
                result(NavigationOutcome::TagsUpdated)
            }
            RefMutation::Abort(proof) => {
                if self.abort_proof(repo, width)? != **proof {
                    return Err(GitError::StaleSnapshot);
                }
                self.checked_local(cwd, GitCommandSpec::new(Builtin::Merge).arg("--abort"))?;
                result(NavigationOutcome::MergeAborted)
            }
            RefMutation::AbortConfirmed => {
                validate_merge_files(repo)?;
                self.checked_local(cwd, GitCommandSpec::new(Builtin::Merge).arg("--abort"))?;
                result(NavigationOutcome::MergeAborted)
            }
            RefMutation::CherryPick(id) | RefMutation::Revert(id) => {
                let kind = if matches!(operation, RefMutation::CherryPick(_)) {
                    SequencerKind::CherryPick
                } else {
                    SequencerKind::Revert
                };
                if !status.entries.is_empty() {
                    return Err(GitError::MergeDirty);
                }
                self.start_sequencer(
                    repo,
                    width,
                    head_id(&snapshot.refs.head)?,
                    kind,
                    id,
                    &snapshot.author,
                )?
            }
            RefMutation::ContinueSequencer(kind) => {
                self.recover_sequencer(repo, width, *kind, "--continue", &snapshot.author, status)?
            }
            RefMutation::SkipSequencer(kind) => {
                self.recover_sequencer(repo, width, *kind, "--skip", &snapshot.author, status)?
            }
            RefMutation::AbortSequencer(kind) => {
                self.recover_sequencer(repo, width, *kind, "--abort", &snapshot.author, status)?
            }
            _ => {
                self.change_branch(cwd, &snapshot.refs, operation)?;
                result(NavigationOutcome::BranchUpdated)
            }
        };
        Ok(result)
    }

    fn navigation_mutation_status(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        expected: &RepositoryStatus,
        operation: &RefMutation,
    ) -> Result<(RepositoryStatus, NavigationSnapshot), GitError> {
        repo.validate_reflogs(self.control)?;
        repo.validate_worktrees(self.control)?;
        validate_merge_files(repo)?;
        let status = self.worktree_status(repo, width, false)?;
        if &status != expected {
            return Err(GitError::StaleSnapshot);
        }
        let snapshot =
            self.navigation(repo, width, matches!(operation, RefMutation::DeleteTag(_)))?;
        if !navigation_operation_allowed(&snapshot.merge, operation) {
            return Err(GitError::UnsupportedRepositoryFeature(
                "incompatible repository operation in progress",
            ));
        }
        self.control.check()?;
        Ok((status, snapshot))
    }

    fn tags(&self, repo: &TrustedRepository, width: usize) -> Result<Vec<TagInfo>, GitError> {
        let cwd = repo.repository().location();
        let output = self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::ForEachRef).args([
                "--format=%(refname)%09%(objectname)%09%(objecttype)%09%(*objectname)%09%(*objecttype)%09%(symref)",
                "--",
                "refs/tags/",
            ]),
        )?;
        let mut tags = Vec::new();
        for line in output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            self.control.check()?;
            let fields: Vec<_> = line.split(|byte| *byte == b'\t').collect();
            let [name, id, kind, peeled, peeled_kind, symbolic] = fields.as_slice() else {
                return Err(GitError::MalformedOutput("tag reference"));
            };
            if !symbolic.is_empty() {
                continue;
            }
            let id = object(id, width)?;
            let commit = match (*kind, *peeled_kind) {
                (b"commit", _) => Some(id.clone()),
                (b"tag", b"commit") => Some(object(peeled, width)?),
                (b"tag", b"tag") => {
                    let revision = format!("{}^{{commit}}", id.as_str());
                    let resolved = self.run(
                        Some(cwd),
                        GitCommandSpec::new(Builtin::RevParse).args([
                            "--verify",
                            "--quiet",
                            "--end-of-options",
                            &revision,
                        ]),
                        &[],
                        self.limits,
                    )?;
                    if resolved.status.success() {
                        Some(object(strip_line_end(&resolved.stdout)?, width)?)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            tags.push(TagInfo {
                name: ReferenceName::new(name)?,
                id,
                commit,
            });
        }
        Ok(tags)
    }

    fn create_tag(
        &self,
        cwd: &Path,
        width: usize,
        name: &str,
        id: &ObjectId,
        message: Option<&str>,
        author: &CommitAuthor,
    ) -> Result<(), GitError> {
        self.require_commit(cwd, id, width)?;
        let full_name = format!("refs/tags/{name}");
        if name.starts_with('-')
            || ReferenceName::new(full_name.as_bytes()).is_err()
            || !self
                .run(
                    Some(cwd),
                    GitCommandSpec::new(Builtin::CheckRef).arg(&full_name),
                    &[],
                    self.limits,
                )?
                .status
                .success()
        {
            return Err(GitError::InvalidReference);
        }
        let base = GitCommandSpec::new(Builtin::Tag).arg("--no-sign");
        if let Some(message) = message {
            if message.trim().is_empty() || message.len() > 64 * 1024 || message.contains('\0') {
                return Err(GitError::InvalidArgument("tag annotation"));
            }
            let identity = write::identity(author, None)?;
            let command = base.args([
                "--annotate",
                "--cleanup=verbatim",
                "-F",
                "-",
                "--",
                name,
                id.as_str(),
            ]);
            checked(
                self.run_policy(
                    Some(cwd),
                    command,
                    message.as_bytes(),
                    self.limits,
                    process::Policy::Author(&identity, process::SigningEnv::None),
                    &["-c".into(), "maintenance.auto=false".into()],
                )?,
                false,
            )?;
        } else {
            self.checked_local(cwd, base.args(["--", name, id.as_str()]))?;
        }
        Ok(())
    }

    fn delete_tag(&self, cwd: &Path, tags: &[TagInfo], reviewed: &RefTip) -> Result<(), GitError> {
        if !tags
            .iter()
            .any(|tag| tag.name == reviewed.name && tag.id == reviewed.id)
        {
            return Err(GitError::StaleSnapshot);
        }
        self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::UpdateRef)
                .args(["--no-deref", "-d", "--"])
                .arg(native(reviewed.name.as_bytes())?)
                .arg(reviewed.id.as_str()),
        )?;
        Ok(())
    }

    fn change_branch(
        &self,
        cwd: &Path,
        snapshot: &BranchList,
        operation: &RefMutation,
    ) -> Result<(), GitError> {
        let command = match operation {
            RefMutation::Create(name, source) => {
                self.validate_branch(cwd, name)?;
                let (start, track) = match source {
                    BranchSource::Head => (head_id(&snapshot.head)?.as_str().into(), false),
                    BranchSource::Commit(id) => {
                        self.require_commit(cwd, id, id.as_str().len())?;
                        (id.as_str().into(), false)
                    }
                    BranchSource::Reference(tip) => {
                        let reference = tip_in(snapshot, tip)?;
                        if reference.remote_tracking {
                            (native(reference.name.as_bytes())?, true)
                        } else {
                            (reference.id.as_str().into(), false)
                        }
                    }
                };
                GitCommandSpec::new(Builtin::Branch)
                    .args([
                        if track {
                            "--track=direct"
                        } else {
                            "--no-track"
                        },
                        "--",
                        name,
                    ])
                    .arg(start)
            }
            RefMutation::Switch(tip) => {
                let branch = local_tip(snapshot, tip)?;
                if branch.occupied && !branch.current {
                    return Err(GitError::BranchOccupied);
                }
                return self.switch_checkout(cwd, short_local(&branch.name)?, false);
            }
            RefMutation::Rename(tip, name) => {
                let branch = local_tip(snapshot, tip)?;
                if branch.occupied && !branch.current {
                    return Err(GitError::BranchOccupied);
                }
                self.validate_branch(cwd, name)?;
                GitCommandSpec::new(Builtin::Branch)
                    .args(["--move", "--"])
                    .arg(short_local(&branch.name)?)
                    .arg(name)
            }
            RefMutation::Delete(tip) | RefMutation::ForceDelete(tip) => {
                let branch = local_tip(snapshot, tip)?;
                if branch.occupied || branch.current {
                    return Err(GitError::BranchOccupied);
                }
                let force = matches!(operation, RefMutation::ForceDelete(_));
                if !force && !self.ancestor(cwd, &branch.id, head_id(&snapshot.head)?)? {
                    return Err(GitError::BranchUnmerged);
                }
                GitCommandSpec::new(Builtin::Branch)
                    .args([if force { "-D" } else { "--delete" }, "--"])
                    .arg(short_local(&branch.name)?)
            }
            _ => return Err(GitError::InvalidArgument("branch mutation")),
        };
        self.checked_local(cwd, command)?;
        Ok(())
    }

    fn switch_checkout(
        &self,
        cwd: &Path,
        target: impl AsRef<std::ffi::OsStr>,
        detached: bool,
    ) -> Result<(), GitError> {
        let command = GitCommandSpec::new(Builtin::Switch)
            .args([
                if detached { "--detach" } else { "--no-guess" },
                "--no-overwrite-ignore",
                "--no-recurse-submodules",
                "--",
            ])
            .arg(target.as_ref());
        if !self
            .run(Some(cwd), command, &[], self.limits)?
            .status
            .success()
        {
            return Err(GitError::BranchSwitchBlocked);
        }
        Ok(())
    }

    fn stash_and_switch(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        status: &RepositoryStatus,
        snapshot: &NavigationSnapshot,
        tip: &RefTip,
    ) -> Result<NavigationResult, GitError> {
        let branch = local_tip(&snapshot.refs, tip)?;
        if branch.current || branch.occupied {
            return Err(GitError::BranchOccupied);
        }
        self.stash_worktree(
            repo,
            width,
            status,
            &snapshot.author,
            Some("gitRUST Stash & Switch"),
        )?;
        let switched = self.branches(repo, width).and_then(|refs| {
            if refs.head != snapshot.refs.head {
                return Err(GitError::StaleSnapshot);
            }
            self.change_branch(
                repo.repository().location(),
                &refs,
                &RefMutation::Switch(tip.clone()),
            )
        });
        Ok(result(if switched.is_ok() {
            NavigationOutcome::StashedAndSwitched
        } else {
            NavigationOutcome::StashedSwitchBlocked
        }))
    }

    fn stash_worktree(
        &self,
        repo: &TrustedRepository,
        width: usize,
        status: &RepositoryStatus,
        author: &CommitAuthor,
        message: Option<&str>,
    ) -> Result<NavigationResult, GitError> {
        if status.branch.oid.is_none()
            || status.entries.is_empty()
            || status
                .entries
                .iter()
                .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
        {
            return Err(GitError::StaleSnapshot);
        }
        let label = match message.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => {
                if text.len() > 256 || text.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
                    return Err(GitError::InvalidArgument("stash message"));
                }
                text
            }
            None => "gitRUST",
        };
        let previous = self
            .stashes(repo, width)?
            .into_iter()
            .next()
            .map(|entry| entry.id);
        let identity = write::identity(author, None)?;
        let command = GitCommandSpec::new(Builtin::Stash)
            .args(["push", "--include-untracked"])
            .arg(format!("--message={label}"))
            .arg("--");
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &[],
            self.limits,
            process::Policy::Author(&identity, process::SigningEnv::None),
            &[
                // No caller pathspecs are accepted here. Git's stash cleanup builds
                // its own literal pathspecs for the untracked files it archived.
                "--no-literal-pathspecs".into(),
                "-c".into(),
                "maintenance.auto=false".into(),
                "-c".into(),
                "commit.gpgSign=false".into(),
            ],
        )?;
        checked(output, false)?;
        let next = self
            .stashes(repo, width)?
            .into_iter()
            .next()
            .map(|entry| entry.id);
        if next.is_none() || previous == next {
            return Err(GitError::StaleSnapshot);
        }
        Ok(result(NavigationOutcome::Stashed))
    }

    fn verify_stash_slot(
        &self,
        repo: &TrustedRepository,
        width: usize,
        index: usize,
        expected_id: &ObjectId,
    ) -> Result<String, GitError> {
        let entries = self.stashes(repo, width)?;
        let Some(entry) = entries.get(index) else {
            return Err(GitError::StaleSnapshot);
        };
        if entry.id != expected_id.as_str() {
            return Err(GitError::StaleSnapshot);
        }
        Ok(format!("stash@{{{index}}}"))
    }

    fn stash_restore(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        index: usize,
        expected_id: &ObjectId,
        pop: bool,
    ) -> Result<NavigationResult, GitError> {
        let selector = self.verify_stash_slot(repo, width, index, expected_id)?;
        let command = GitCommandSpec::new(Builtin::Stash)
            .args([if pop { "pop" } else { "apply" }, "--quiet"])
            .arg(selector);
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &[],
            self.limits,
            process::Policy::Local,
            &[
                "--no-literal-pathspecs".into(),
                "-c".into(),
                "maintenance.auto=false".into(),
                "-c".into(),
                "rerere.enabled=false".into(),
            ],
        )?;
        if output.status.success() {
            return Ok(result(if pop {
                NavigationOutcome::StashPopped
            } else {
                NavigationOutcome::StashApplied
            }));
        }
        let after = self.worktree_status(repo, width, false)?;
        if after
            .entries
            .iter()
            .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
        {
            return Ok(result(NavigationOutcome::StashConflicts));
        }
        if output
            .stderr
            .windows(b"would be overwritten".len())
            .any(|window| window == b"would be overwritten")
        {
            return Err(GitError::MergeDirty);
        }
        checked(output, false)?;
        Ok(result(if pop {
            NavigationOutcome::StashPopped
        } else {
            NavigationOutcome::StashApplied
        }))
    }

    fn stash_drop(
        &self,
        repo: &TrustedRepository,
        width: usize,
        index: usize,
        expected_id: &ObjectId,
    ) -> Result<NavigationResult, GitError> {
        let selector = self.verify_stash_slot(repo, width, index, expected_id)?;
        let command = GitCommandSpec::new(Builtin::Stash)
            .args(["drop", "--quiet"])
            .arg(selector);
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &[],
            self.limits,
            process::Policy::Local,
            &["-c".into(), "maintenance.auto=false".into()],
        )?;
        checked(output, false)?;
        Ok(result(NavigationOutcome::StashDropped))
    }

    fn validate_branch(&self, cwd: &Path, name: &str) -> Result<(), GitError> {
        if name.starts_with('-') || matches!(name, "HEAD" | "@") || name.len() > 255 {
            return Err(GitError::InvalidReference);
        }
        ReferenceName::new(format!("refs/heads/{name}"))?;
        self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::CheckRef).args(["--branch", name]),
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn merge_object(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &ObjectId,
        status: &RepositoryStatus,
        author: &CommitAuthor,
        mode: MergeMode,
    ) -> Result<NavigationResult, GitError> {
        let cwd = repo.repository().location();
        validate_merge_files(repo)?;
        repo.validate_reflogs(self.control)?;
        if self.ancestor(cwd, tip, head)? {
            return Ok(result(NavigationOutcome::Integrated));
        }
        if mode == MergeMode::FastForward && !self.ancestor(cwd, head, tip)? {
            return Err(GitError::Remote(
                gitrust_core::remotes::RemoteNotice::Diverged,
            ));
        }
        if !status.entries.is_empty() {
            return Err(GitError::MergeDirty);
        }
        let identity = write::identity(author, None)?;
        let spec = GitCommandSpec::new(Builtin::Merge).args([
            match mode {
                MergeMode::Standard => "--ff",
                MergeMode::FastForward => "--ff-only",
                MergeMode::Squash => "--squash",
            },
            "--no-commit",
            "--no-edit",
            "--no-gpg-sign",
            "--no-autostash",
            "--no-rerere-autoupdate",
            "--no-overwrite-ignore",
            "--no-verify-signatures",
            "--",
            tip.as_str(),
        ]);
        let output = self.run_policy(
            Some(cwd),
            spec,
            &[],
            self.limits,
            process::Policy::Author(&identity, process::SigningEnv::None),
            &[
                "-c".into(),
                "rerere.enabled=false".into(),
                "-c".into(),
                "maintenance.auto=false".into(),
            ],
        )?;
        if mode == MergeMode::Squash {
            if output.status.success() {
                return Ok(result(NavigationOutcome::SquashStaged));
            }
            let status = self.worktree_status(repo, width, false)?;
            if status
                .entries
                .iter()
                .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
            {
                return Ok(result(NavigationOutcome::SquashConflicts));
            }
        }
        if merge_source(repo, width)?.as_ref() == Some(tip) {
            let abort = self.abort_proof(repo, width).ok().map(Arc::new);
            return Ok(NavigationResult {
                outcome: NavigationOutcome::MergePending,
                abort,
            });
        }
        checked(output, false)?;
        Ok(result(NavigationOutcome::FastForward))
    }

    fn finish_merge(
        &self,
        repo: &TrustedRepository,
        width: usize,
        snapshot: &NavigationSnapshot,
        source: &ObjectId,
        draft: &CommitDraft,
    ) -> Result<NavigationResult, GitError> {
        if snapshot.merge != MergeState::Active(source.clone(), 0)
            || draft.amend
            || !matches!(snapshot.refs.head, HeadState::Attached(..))
            || merge_source(repo, width)?.as_ref() != Some(source)
        {
            return Err(GitError::StaleSnapshot);
        }
        let identity = write::identity(&draft.author, None)?;
        let (signature, mut options) = write::signing_options(&draft.signing)?;
        options.extend(["-c".into(), "maintenance.auto=false".into()]);
        let command = GitCommandSpec::new(Builtin::Commit)
            .args(["--cleanup=verbatim", "-F", "-"])
            .arg(signature);
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &write::commit_message(draft)?,
            self.limits,
            process::Policy::Author(&identity, write::signing_env_for(&draft.signing)),
            &options,
        )?;
        if !output.status.success() && !matches!(draft.signing, CommitSigning::None) {
            return Err(GitError::SigningFailed);
        }
        checked(output, false)?;
        Ok(result(NavigationOutcome::MergeCommitted))
    }

    fn start_sequencer(
        &self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        kind: SequencerKind,
        id: &ObjectId,
        author: &CommitAuthor,
    ) -> Result<NavigationResult, GitError> {
        let location = repo.repository().location();
        self.require_commit(location, id, width)?;
        let (commit, _) = self.read_commit(location, id.clone())?;
        let incoming = match kind {
            SequencerKind::CherryPick => Some(id),
            SequencerKind::Revert => commit.parents.first(),
        };
        if let Some(incoming) = incoming
            && self.tree_additions_collide_with_worktree(repo, head, incoming)?
        {
            return Err(GitError::MergeDirty);
        }
        let mut command = GitCommandSpec::new(sequencer_builtin(kind)).arg("--no-edit");
        if commit.parents.len() > 1 {
            command = command.args(["--mainline", "1"]);
        }
        self.run_sequencer(
            repo,
            width,
            kind,
            command.args(["--", id.as_str()]),
            author,
            NavigationOutcome::SequencerCompleted(kind),
        )
    }

    fn recover_sequencer(
        &self,
        repo: &TrustedRepository,
        width: usize,
        kind: SequencerKind,
        flag: &str,
        author: &CommitAuthor,
        status: &RepositoryStatus,
    ) -> Result<NavigationResult, GitError> {
        validate_merge_files(repo)?;
        repo.validate_sequencer_metadata(self.control)?;
        if flag == "--continue"
            && status
                .entries
                .iter()
                .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
        {
            return Err(GitError::MergeDirty);
        }
        self.run_sequencer(
            repo,
            width,
            kind,
            GitCommandSpec::new(sequencer_builtin(kind)).arg(flag),
            author,
            match flag {
                "--continue" => NavigationOutcome::SequencerContinued,
                "--skip" => NavigationOutcome::SequencerSkipped,
                _ => NavigationOutcome::SequencerAborted,
            },
        )
    }

    fn run_sequencer(
        &self,
        repo: &TrustedRepository,
        width: usize,
        kind: SequencerKind,
        command: GitCommandSpec,
        author: &CommitAuthor,
        success: NavigationOutcome,
    ) -> Result<NavigationResult, GitError> {
        let identity = write::identity(author, None)?;
        let mut options = vec![
            "-c".into(),
            "core.editor=true".into(),
            "-c".into(),
            "maintenance.auto=false".into(),
            "-c".into(),
            "rerere.enabled=false".into(),
            "-c".into(),
            "commit.gpgSign=false".into(),
        ];
        if matches!(success, NavigationOutcome::SequencerCompleted(_)) {
            // Prevent implicit moves of paths beyond the incoming tree checked at start.
            options.extend(["-c".into(), "merge.directoryRenames=false".into()]);
        }
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &[],
            self.limits,
            process::Policy::Author(&identity, process::SigningEnv::None),
            &options,
        )?;
        if !output.status.success() && sequencer_kind(repo, width)? == Some(kind) {
            return Ok(result(NavigationOutcome::SequencerPending));
        }
        checked(output, false)?;
        Ok(result(success))
    }

    fn abort_proof(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<AbortProof, GitError> {
        let source = merge_source(repo, width)?.ok_or(GitError::StaleSnapshot)?;
        let status = self.worktree_status(repo, width, false)?;
        let files = self.worktree_bytes(repo, &status)?;
        Ok(AbortProof {
            repository: repo.repository().clone(),
            source,
            status,
            files,
        })
    }

    pub(super) fn worktree_bytes(
        &self,
        repo: &TrustedRepository,
        status: &RepositoryStatus,
    ) -> Result<WorktreeBytes, GitError> {
        let mut remaining = 16 * 1024 * 1024u64;
        let mut files = Vec::new();
        for path in change_rows(status)?
            .into_iter()
            .map(|row| row.key.path)
            .collect::<BTreeSet<_>>()
        {
            let root = repo.repository().location();
            write::inspect_path(root, &path, false)?;
            let path_on_disk = root.join(&path);
            let bytes = match fs::symlink_metadata(&path_on_disk) {
                Ok(meta) if meta.is_file() => {
                    let mut bytes = Vec::new();
                    File::open(path_on_disk)
                        .map_err(GitError::io)?
                        .take(remaining + 1)
                        .read_to_end(&mut bytes)
                        .map_err(GitError::io)?;
                    remaining = remaining
                        .checked_sub(bytes.len() as u64)
                        .ok_or(GitError::ParsedLimitExceeded("abort proof bytes"))?;
                    Some(bytes)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                _ => {
                    return Err(GitError::UnsupportedRepositoryFeature(
                        "abort proof requires regular files",
                    ));
                }
            };
            self.control.check()?;
            files.push((path, bytes));
        }
        Ok(files)
    }

    pub(super) fn ancestor(
        &self,
        cwd: &Path,
        old: &ObjectId,
        new: &ObjectId,
    ) -> Result<bool, GitError> {
        let out = self.run(
            Some(cwd),
            GitCommandSpec::new(Builtin::MergeBase).args([
                "--is-ancestor",
                "--",
                old.as_str(),
                new.as_str(),
            ]),
            &[],
            self.limits,
        )?;
        if out.status.code() == Some(1) {
            Ok(false)
        } else {
            checked(out, false).map(|_| true)
        }
    }

    pub(super) fn checked_local(
        &self,
        cwd: &Path,
        command: GitCommandSpec,
    ) -> Result<crate::ProcessOutput, GitError> {
        checked(self.run(Some(cwd), command, &[], self.limits)?, false)
    }
}

fn navigation_operation_allowed(merge: &MergeState, operation: &RefMutation) -> bool {
    if matches!(
        operation,
        RefMutation::CreateTag(..) | RefMutation::DeleteTag(_)
    ) {
        return *merge == MergeState::None;
    }
    match (merge, operation) {
        (
            MergeState::None,
            RefMutation::Create(..)
            | RefMutation::Switch(_)
            | RefMutation::CheckoutDetached(_)
            | RefMutation::StashAndSwitch(_)
            | RefMutation::Rename(..)
            | RefMutation::Delete(_)
            | RefMutation::ForceDelete(_)
            | RefMutation::Merge(..)
            | RefMutation::MergeReviewed(..)
            | RefMutation::Squash(..)
            | RefMutation::CherryPick(_)
            | RefMutation::Revert(_)
            | RefMutation::Stash(_)
            | RefMutation::StashApply { .. }
            | RefMutation::StashPop { .. }
            | RefMutation::StashDrop { .. },
        )
        | (
            MergeState::Active(_, _),
            RefMutation::Finish(..) | RefMutation::Abort(_) | RefMutation::AbortConfirmed,
        ) => true,
        (
            MergeState::Sequencer(active, _),
            RefMutation::ContinueSequencer(target)
            | RefMutation::SkipSequencer(target)
            | RefMutation::AbortSequencer(target),
        ) => active == target,
        _ => false,
    }
}

fn quote_alternate(path: &Path) -> String {
    // Git accepts a C-quoted entry in GIT_ALTERNATE_OBJECT_DIRECTORIES.
    let mut quoted = String::from("\"");
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b' '..=b'~' if !matches!(byte, b'\\' | b'\"') => quoted.push(char::from(byte)),
            _ => write!(quoted, "\\{byte:03o}").expect("writing to a string cannot fail"),
        }
    }
    quoted.push('"');
    quoted
}

fn sequencer_builtin(kind: SequencerKind) -> Builtin {
    match kind {
        SequencerKind::CherryPick => Builtin::CherryPick,
        SequencerKind::Revert => Builtin::Revert,
    }
}

fn result(outcome: NavigationOutcome) -> NavigationResult {
    NavigationResult {
        outcome,
        abort: None,
    }
}

pub(super) fn tip_in<'a>(list: &'a BranchList, tip: &RefTip) -> Result<&'a BranchInfo, GitError> {
    list.branches
        .iter()
        .find(|reference| {
            reference.name == tip.name && reference.id == tip.id && !reference.symbolic
        })
        .ok_or(GitError::StaleSnapshot)
}

pub(super) fn local_tip<'a>(
    list: &'a BranchList,
    tip: &RefTip,
) -> Result<&'a BranchInfo, GitError> {
    let branch = tip_in(list, tip)?;
    if branch.remote_tracking {
        return Err(GitError::InvalidReference);
    }
    Ok(branch)
}

fn native(bytes: &[u8]) -> Result<OsString, GitError> {
    path_from_bytes(bytes).map(PathBuf::into_os_string)
}

fn short_local(name: &ReferenceName) -> Result<OsString, GitError> {
    let short = name
        .as_bytes()
        .strip_prefix(b"refs/heads/")
        .ok_or(GitError::InvalidReference)?;
    if short.starts_with(b"-") || short == b"HEAD" || short == b"@" {
        return Err(GitError::InvalidReference);
    }
    native(short)
}

fn head_id(head: &HeadState) -> Result<&ObjectId, GitError> {
    match head {
        HeadState::Attached(_, id) | HeadState::Detached(id) => Ok(id),
        HeadState::Unborn(_) => Err(GitError::InvalidReference),
    }
}

pub(super) fn merge_source(
    repo: &TrustedRepository,
    width: usize,
) -> Result<Option<ObjectId>, GitError> {
    let path = repo.repository().git_dir().join("MERGE_HEAD");
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 65 => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => {
            return Err(GitError::UnsupportedRepositoryFeature(
                "nonstandard merge state",
            ));
        }
    };
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(GitError::io)?
        .take(66)
        .read_to_end(&mut bytes)
        .map_err(GitError::io)?;
    if bytes.len() as u64 != meta.len() {
        return Err(GitError::StaleSnapshot);
    }
    object(strip_line_end(&bytes)?, width).map(Some)
}

fn validate_merge_files(repo: &TrustedRepository) -> Result<(), GitError> {
    for name in [
        "MERGE_HEAD",
        "MERGE_MSG",
        "MERGE_MODE",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "ORIG_HEAD",
        "AUTO_MERGE",
        "COMMIT_EDITMSG",
    ] {
        match fs::symlink_metadata(repo.repository().git_dir().join(name)) {
            Ok(meta) if meta.is_file() => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt as _;
                    if meta.nlink() != 1 {
                        return Err(GitError::security("hard-linked Git transaction file"));
                    }
                }
            }
            Ok(_) => {
                return Err(GitError::security("redirected Git transaction file"));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::io(error)),
        }
    }
    Ok(())
}

fn blocking_rebase_or_autostash(repo: &TrustedRepository) -> Result<bool, GitError> {
    for name in ["rebase-apply", "rebase-merge", "MERGE_AUTOSTASH"] {
        match fs::symlink_metadata(repo.repository().git_dir().join(name)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::io(error)),
        }
    }
    Ok(false)
}

fn sequencer_kind(
    repo: &TrustedRepository,
    width: usize,
) -> Result<Option<SequencerKind>, GitError> {
    for (file, kind) in [
        ("CHERRY_PICK_HEAD", SequencerKind::CherryPick),
        ("REVERT_HEAD", SequencerKind::Revert),
    ] {
        let path = repo.repository().git_dir().join(file);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= 65 => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt as _;
                    if meta.nlink() != 1 {
                        return Err(GitError::security("hard-linked Git transaction file"));
                    }
                }
                meta
            }
            Ok(_) => return Err(GitError::security("redirected Git transaction file")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(GitError::io(error)),
        };
        let mut bytes = Vec::new();
        File::open(&path)
            .map_err(GitError::io)?
            .take(66)
            .read_to_end(&mut bytes)
            .map_err(GitError::io)?;
        if bytes.len() as u64 != meta.len() {
            return Err(GitError::StaleSnapshot);
        }
        object(strip_line_end(&bytes)?, width)?;
        return Ok(Some(kind));
    }
    Ok(None)
}

pub(super) fn incompatible(repo: &TrustedRepository) -> Result<bool, GitError> {
    for name in [
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "MERGE_AUTOSTASH",
    ] {
        match fs::symlink_metadata(repo.repository().git_dir().join(name)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::io(error)),
        }
    }
    Ok(false)
}

impl Runner<'_> {
    fn comparison(
        &self,
        cwd: &Path,
        id: &ObjectId,
        parent: Option<&ObjectId>,
        width: usize,
    ) -> Result<(CommitInfo, Option<ObjectId>, ObjectId), GitError> {
        self.require_commit(cwd, id, width)?;
        let (commit, _) = self.read_commit(cwd, id.clone())?;
        let parent = match parent {
            Some(parent) if commit.parents.contains(parent) => Some(parent.clone()),
            Some(_) => return Err(GitError::InvalidReference),
            None => commit.parents.first().cloned(),
        };
        let base = if let Some(parent) = &parent {
            parent.clone()
        } else {
            let empty = self.checked_local(
                cwd,
                GitCommandSpec::new(Builtin::HashObject).args(["-t", "tree", "--stdin"]),
            )?;
            object(strip_line_end(&empty.stdout)?, width)?
        };
        Ok((commit, parent, base))
    }

    pub(super) fn details(
        &self,
        cwd: &Path,
        id: &ObjectId,
        parent: Option<&ObjectId>,
        width: usize,
    ) -> Result<CommitDetails, GitError> {
        let (commit, parent, base) = self.comparison(cwd, id, parent, width)?;
        let files = self.tree_files(cwd, &base, id)?;
        Ok(CommitDetails {
            commit,
            parent,
            files,
        })
    }

    fn tree_files(
        &self,
        cwd: &Path,
        base: &ObjectId,
        id: &ObjectId,
    ) -> Result<Vec<CommitFile>, GitError> {
        let spec = GitCommandSpec::new(Builtin::Diff).args([
            "--numstat",
            "-z",
            "--find-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=all",
            "--end-of-options",
            base.as_str(),
            id.as_str(),
            "--",
        ]);
        let output = self.checked_local(cwd, spec)?;
        numstat(&output.stdout)
    }

    pub(super) fn commit_patch(
        &mut self,
        cwd: &Path,
        id: &ObjectId,
        parent: Option<&ObjectId>,
        paths: (&RepoPath, Option<&RepoPath>),
        width: usize,
        options: gitrust_core::changes::DiffOptions,
    ) -> Result<ChangePatch, GitError> {
        let (_, _, base) = self.comparison(cwd, id, parent, width)?;
        self.tree_patch(cwd, &base, id, paths, width, options)
    }

    fn tree_patch(
        &mut self,
        cwd: &Path,
        base: &ObjectId,
        id: &ObjectId,
        paths: (&RepoPath, Option<&RepoPath>),
        width: usize,
        options: gitrust_core::changes::DiffOptions,
    ) -> Result<ChangePatch, GitError> {
        let (path, previous_path) = paths;
        let mut spec = Self::patch_with_options(width, options)?
            .args(["--end-of-options", base.as_str(), id.as_str(), "--"])
            .arg(git_path(path.as_path()));
        if let Some(previous) = previous_path {
            spec = spec.arg(git_path(previous.as_path()));
        }
        let stdout = self.record(cwd, spec, &[], true)?;
        let mut parsed = RepositoryDiff::parse(&stdout)?;
        let raw = stdout
            .windows(2)
            .position(|window| window == [0, 0])
            .map_or(&[][..], |boundary| &stdout[boundary + 2..]);
        if parsed.files.len() > 1 {
            return Err(GitError::MalformedOutput("ambiguous commit patch"));
        }
        let mut preview = ChangePatch {
            key: ChangeKey {
                path: path.as_path().to_owned(),
                side: ChangeSide::Staged,
            },
            raw: raw.to_vec(),
            file: parsed.files.pop(),
            options,
            media: None,
            worktree_bytes: None,
        };
        self.decorate_binary(cwd, &mut preview, None);
        Ok(preview)
    }
}

fn numstat(bytes: &[u8]) -> Result<Vec<CommitFile>, GitError> {
    let mut records = crate::model::records(bytes)?;
    let mut files = Vec::new();
    while let Some(record) = records.next() {
        if files.len() == crate::model::MAX_RECORDS {
            return Err(GitError::ParsedLimitExceeded("commit files"));
        }
        let mut fields = record.splitn(3, |&byte| byte == b'\t');
        let malformed = || GitError::MalformedOutput("numstat");
        let added = fields.next().ok_or_else(malformed)?;
        let removed = fields.next().ok_or_else(malformed)?;
        let path = fields.next().ok_or_else(malformed)?;
        let lines = if [added, removed] == [b"-", b"-"] {
            None
        } else {
            Some((decimal(added, "added")?, decimal(removed, "removed")?))
        };
        let (path, previous) = if path.is_empty() {
            let previous = path_from_bytes(records.next().ok_or_else(malformed)?)?;
            (records.next().ok_or_else(malformed)?, Some(previous))
        } else {
            (path, None)
        };
        let path = RepoPath::new(path_from_bytes(path)?)?.as_path().to_owned();
        files.push(CommitFile {
            path,
            previous,
            lines,
        });
    }
    Ok(files)
}
