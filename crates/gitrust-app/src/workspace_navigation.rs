use std::{path::PathBuf, sync::Arc};

use gitrust_core::{
    navigation::{
        BranchBase, BranchComparison, BranchMergePreview, Details, HistoryFile, HistoryResults,
        HistoryRow, Merge, NavigationCommand, NavigationIntent, NavigationNotice, Pagination,
        Person, Reference, Revision, SignatureKind,
    },
    workspaces::Activity,
};
use gitrust_git::{
    AbortProof, BranchSource, CommitInfo, CommitSignature, GitError, HeadState, HistoryPage,
    Inspection, MergeState, Mutation, MutationAction, NavigationOutcome, NavigationSnapshot,
    ObjectId, RefMutation, RefTip, ReferenceName, RepoPath, Request, Signature, TaskValue,
    TrustedRepository,
};

use super::{Coordinator, Operation};

const PAGE_SIZE: u16 = 80;
const HISTORY_LIMIT: u32 = 8_000;

pub(super) enum Read {
    Summary,
    Page,
    Search,
    Details,
    Patch,
    Stashes,
    Compare(Reference, String),
    ComparePatch,
    MergePreview(Reference, String),
}

#[derive(Default)]
pub(super) struct State {
    version: u64,
    identity: u64,
    offset: Option<u32>,
    lanes: Vec<Option<String>>,
    tips: Arc<[ObjectId]>,
    pub(super) abort: Option<Arc<AbortProof>>,
    message: Option<NavigationNotice>,
}

impl Coordinator {
    pub(super) fn clear_navigation(&mut self) {
        self.navigation.identity = self.navigation.identity.wrapping_add(1);
        self.navigation.abort = None;
        self.navigation.offset = None;
        self.navigation.lanes.clear();
        self.navigation.tips = Arc::default();
        self.navigation.message = None;
        self.view.navigation = None;
    }

    pub(super) fn load_navigation(&mut self, trust: TrustedRepository, switched: bool) {
        if switched {
            self.clear_navigation();
        }
        self.read_navigation(trust, Inspection::WorkspaceNavigation, Read::Summary);
    }

    fn read_navigation(&mut self, trust: TrustedRepository, inspection: Inspection, read: Read) {
        self.start(
            Request::Inspect(trust, inspection),
            Operation::NavigationRead(read),
            Activity::Idle,
        );
        if let Some(view) = &mut self.view.navigation {
            view.busy = self.pending.is_some();
        }
    }

    pub(super) fn on_navigation(&mut self, intent: NavigationIntent) {
        if self.view.activity != Activity::Idle || self.pending.is_some() {
            return;
        }
        if self
            .view
            .navigation
            .as_ref()
            .is_none_or(|view| view.version != intent.version)
            || self.handle_navigation_controls(&intent.command)
        {
            return;
        }
        let Some(view) = self.view.state.navigation.as_mut() else {
            return;
        };
        let Some(trust) = self
            .view
            .state
            .active
            .as_ref()
            .and_then(|active| self.trusted.get(&active.path))
            .cloned()
        else {
            return;
        };
        let command = match intent.command {
            NavigationCommand::Search(query) => {
                Ok((Inspection::HistorySearch(query), Read::Search))
            }
            NavigationCommand::More => {
                let Some((root, offset)) = view.root.as_deref().zip(self.navigation.offset) else {
                    return;
                };
                history_page(root, offset, view.all_refs, &self.navigation.tips)
                    .map(|inspection| (inspection, Read::Page))
            }
            NavigationCommand::ListStash => {
                view.stashes = None;
                view.notice = None;
                Ok((Inspection::Stashes, Read::Stashes))
            }
            command @ (NavigationCommand::Compare(_)
            | NavigationCommand::ComparePatch(_)
            | NavigationCommand::PreviewMerge(_)) => {
                self.view.dirty = true;
                comparison_read(view, command)
            }
            NavigationCommand::Details(id, parent) => {
                view.patch = None;
                pair(&id, parent.as_deref())
                    .map(|(id, parent)| (Inspection::CommitDetails(id, parent), Read::Details))
            }
            NavigationCommand::PatchOptions(id, parent, path, options) => {
                view.patch = None;
                patch_inspection(
                    view.details.as_deref(),
                    &id,
                    parent.as_deref(),
                    path,
                    options,
                )
                .map(|inspection| (inspection, Read::Patch))
            }
            NavigationCommand::Patch(id, parent, path) => {
                view.patch = None;
                patch_inspection(
                    view.details.as_deref(),
                    &id,
                    parent.as_deref(),
                    path,
                    gitrust_core::changes::DiffOptions::default(),
                )
                .map(|inspection| (inspection, Read::Patch))
            }
            write => {
                self.navigate_write(trust, write);
                return;
            }
        };
        match command {
            Ok((inspection, read)) => self.read_navigation(trust, inspection, read),
            Err(error) => {
                view.notice = Some(failure(&error));
                self.view.dirty = true;
            }
        }
    }

    fn handle_navigation_controls(&mut self, command: &NavigationCommand) -> bool {
        let Some(view) = self.view.state.navigation.as_mut() else {
            return false;
        };
        match command {
            NavigationCommand::Amend(id) => {
                if view.head.as_ref() == Some(id)
                    && let Some(changes) = &self.view.state.changes
                {
                    self.on_changes(gitrust_core::changes::ChangesIntent {
                        version: changes.version,
                        command: gitrust_core::changes::ChangesCommand::LoadAmend,
                    });
                }
            }
            NavigationCommand::ClearSearch => {
                view.search_results = None;
                view.details = None;
                view.patch = None;
                self.view.dirty = true;
            }
            NavigationCommand::UseAllRefs(all) => {
                if view.all_refs != *all {
                    view.all_refs = *all;
                    view.root = anchor(view.head.clone(), &self.navigation.tips, *all);
                    reset_history(view, &mut self.navigation);
                    self.view.dirty = true;
                }
            }
            NavigationCommand::Rebase(branch) => {
                if let Some(remotes) = &self.view.remotes {
                    self.on_remote(gitrust_core::remotes::RemoteIntent {
                        version: remotes.version,
                        action: gitrust_core::remotes::RemoteAction::RebaseLocal(branch.clone()),
                    });
                }
            }
            _ => return false,
        }
        true
    }

    fn navigate_write(&mut self, trust: TrustedRepository, write: NavigationCommand) {
        let Some(status) = self.changes.status.clone() else {
            return;
        };
        let command = match write {
            NavigationCommand::Create(name, base) => {
                source(base).map(|base| RefMutation::Create(name, base))
            }
            NavigationCommand::Switch(branch) => tip(&branch).map(RefMutation::Switch),
            NavigationCommand::CheckoutDetached(id) => {
                ObjectId::new(&id).map(RefMutation::CheckoutDetached)
            }
            NavigationCommand::StashAndSwitch(branch) => {
                tip(&branch).map(RefMutation::StashAndSwitch)
            }
            NavigationCommand::Rename(branch, name) => {
                tip(&branch).map(|branch| RefMutation::Rename(branch, name))
            }
            NavigationCommand::Delete(branch) => tip(&branch).map(RefMutation::Delete),
            NavigationCommand::ForceDelete(branch) => tip(&branch).map(RefMutation::ForceDelete),
            NavigationCommand::CreateTag {
                name,
                commit,
                annotation,
                author,
            } => ObjectId::new(&commit)
                .map(|id| RefMutation::CreateTag(name, id, annotation, author)),
            NavigationCommand::DeleteTag(tag) => ObjectId::new(&tag.object).and_then(|id| {
                ReferenceName::new(&tag.name)
                    .map(|name| RefMutation::DeleteTag(RefTip { name, id }))
            }),
            NavigationCommand::Merge(branch, author) => {
                tip(&branch).map(|branch| RefMutation::Merge(branch, author))
            }
            NavigationCommand::MergeReviewed(head, branch, author) => ObjectId::new(&head)
                .and_then(|head| {
                    tip(&branch).map(|branch| RefMutation::MergeReviewed(head, branch, author))
                }),
            NavigationCommand::Stash(message) => Ok(RefMutation::Stash(message)),
            NavigationCommand::StashApply { index, expected_id } => ObjectId::new(&expected_id)
                .map(|expected_id| RefMutation::StashApply { index, expected_id }),
            NavigationCommand::StashPop { index, expected_id } => ObjectId::new(&expected_id)
                .map(|expected_id| RefMutation::StashPop { index, expected_id }),
            NavigationCommand::StashDrop { index, expected_id } => ObjectId::new(&expected_id)
                .map(|expected_id| RefMutation::StashDrop { index, expected_id }),
            NavigationCommand::Squash(branch, author) => {
                tip(&branch).map(|branch| RefMutation::Squash(branch, author))
            }
            NavigationCommand::Finish(source, draft) => {
                ObjectId::new(&source).map(|source| RefMutation::Finish(source, draft))
            }
            NavigationCommand::Abort => self
                .navigation
                .abort
                .clone()
                .map(RefMutation::Abort)
                .ok_or(GitError::StaleSnapshot),
            NavigationCommand::AbortConfirmed => Ok(RefMutation::AbortConfirmed),
            NavigationCommand::CherryPick(id) => ObjectId::new(&id).map(RefMutation::CherryPick),
            NavigationCommand::Revert(id) => ObjectId::new(&id).map(RefMutation::Revert),
            NavigationCommand::ContinueSequencer(kind) => Ok(RefMutation::ContinueSequencer(kind)),
            NavigationCommand::SkipSequencer(kind) => Ok(RefMutation::SkipSequencer(kind)),
            NavigationCommand::AbortSequencer(kind) => Ok(RefMutation::AbortSequencer(kind)),
            _ => return,
        };
        let command = match command {
            Ok(command) => command,
            Err(error) => {
                if let Some(view) = &mut self.view.navigation {
                    view.notice = Some(failure(&error));
                }
                return;
            }
        };
        let request = Request::Mutate(
            trust.clone(),
            Box::new(Mutation {
                expected: status,
                action: MutationAction::Navigate(Box::new(command)),
            }),
        );
        self.start(request, Operation::NavigationWrite(trust), Activity::Idle);
        if let Some(view) = &mut self.view.navigation {
            view.busy = self.pending.is_some();
            view.notice = None;
        }
    }

    pub(super) fn complete_navigation(
        &mut self,
        operation: Operation,
        outcome: Result<TaskValue, GitError>,
    ) {
        if let Operation::NavigationWrite(trust) = operation {
            self.navigation.message = Some(match outcome {
                Ok(TaskValue::NavigationResult(result)) => {
                    self.navigation.abort = result.abort;
                    notice(result.outcome)
                }
                Err(ref error) => failure(error),
                _ => NavigationNotice::Failed,
            });
            if let Some(view) = &mut self.view.navigation {
                view.stashes = None;
            }
            self.debounce.0 = None;
            self.inspect(trust, true);
            return;
        }
        self.view.activity = Activity::Idle;
        if let Ok(TaskValue::WorkspaceNavigation(summary)) = outcome {
            let (navigation, remotes) = *summary;
            let head_commit = navigation.head_commit.clone();
            self.update_summary(navigation);
            self.update_remotes(remotes);
            self.set_head_commit(head_commit);
            self.sync_github_workspace();
            self.finish_github_clone();
            self.complete_commit_push();
            return;
        }
        if matches!(operation, Operation::NavigationRead(Read::Summary)) {
            self.cancel_commit_push();
        }
        let Some(view) = &mut self.view.navigation else {
            return;
        };
        view.busy = false;
        match outcome {
            Ok(TaskValue::History(page))
                if page.root.as_ref().map(ObjectId::as_str) == view.root.as_deref() =>
            {
                let rows = Arc::make_mut(&mut view.history);
                rows.extend(
                    page.commits
                        .into_iter()
                        .map(|commit| graph_row(&mut self.navigation.lanes, &commit)),
                );
                self.navigation.offset = page.next_offset.filter(|&offset| offset < HISTORY_LIMIT);
                view.pagination = match (self.navigation.offset, page.next_offset) {
                    (Some(_), _) => Pagination::More,
                    (None, Some(_)) => Pagination::Limit,
                    (None, None) => Pagination::End,
                };
            }
            Ok(TaskValue::HistorySearch(commits, truncated)) => {
                set_search_results(view, &commits, truncated);
            }
            Ok(TaskValue::Stashes(entries)) => view.stashes = Some(entries.into()),
            Ok(TaskValue::CompareDetails(details)) => {
                set_comparison_details(view, details, operation);
            }
            Ok(TaskValue::MergePreview(preview)) => {
                if let Operation::NavigationRead(Read::MergePreview(branch, head)) = operation {
                    view.merge_preview = Some(BranchMergePreview {
                        branch,
                        head,
                        clean: preview.clean,
                        conflicts: preview.conflicts,
                    });
                }
            }
            Ok(TaskValue::CommitDetails(detail)) => {
                view.details = Some(Arc::new(history_details(detail)));
            }
            Ok(TaskValue::Change(patch)) => {
                let patch = Some(Arc::new(patch.display()));
                if matches!(operation, Operation::NavigationRead(Read::ComparePatch)) {
                    if let Some(comparison) = &mut view.comparison {
                        comparison.patch = patch;
                    }
                } else {
                    view.patch = patch;
                }
            }
            Err(ref error) => {
                view.notice = Some(failure(error));
                if matches!(operation, Operation::NavigationRead(Read::Page)) {
                    view.pagination = Pagination::End;
                }
            }
            _ => view.notice = Some(NavigationNotice::Failed),
        }
    }

    fn update_summary(&mut self, summary: NavigationSnapshot) {
        self.navigation.version = self.navigation.version.wrapping_add(1);
        let head = match &summary.refs.head {
            HeadState::Unborn(_) => None,
            HeadState::Attached(_, id) | HeadState::Detached(id) => Some(id.as_str().to_owned()),
        };
        let tips: Arc<[_]> = summary
            .refs
            .branches
            .iter()
            .filter(|branch| !branch.symbolic)
            .map(|branch| branch.id.clone())
            .collect();
        let mut view = self.view.navigation.take().unwrap_or_default();
        let root = anchor(head.clone(), &tips, view.all_refs);
        view.head = head;
        if view.root != root || (view.all_refs && tips != self.navigation.tips) {
            view.root = root;
            reset_history(&mut view, &mut self.navigation);
        }
        self.navigation.tips = tips;
        view.version = self.navigation.version;
        view.identity = self.navigation.identity;
        view.busy = false;
        view.worktree_dirty = self
            .changes
            .status
            .as_ref()
            .is_some_and(|status| !status.entries.is_empty());
        let upstream = summary
            .refs
            .branches
            .iter()
            .find(|branch| branch.current)
            .and_then(|branch| branch.upstream.as_ref());
        view.default_branch = default_branch(&summary.refs.branches, upstream);
        view.refs = summary
            .refs
            .branches
            .into_iter()
            .filter(|branch| !branch.symbolic)
            .map(|branch| Reference {
                label: String::from_utf8_lossy(
                    branch
                        .name
                        .as_bytes()
                        .strip_prefix(b"refs/heads/")
                        .or_else(|| branch.name.as_bytes().strip_prefix(b"refs/remotes/"))
                        .unwrap_or(branch.name.as_bytes()),
                )
                .into_owned(),
                name: Arc::from(branch.name.as_bytes()),
                commit: branch.id.as_str().to_owned(),
                upstream: branch.upstream.map(|name| {
                    String::from_utf8_lossy(
                        name.as_bytes()
                            .strip_prefix(b"refs/remotes/")
                            .unwrap_or(name.as_bytes()),
                    )
                    .into_owned()
                }),
                divergence: branch.divergence,
                remote: branch.remote_tracking,
                current: branch.current,
                occupied: branch.occupied,
            })
            .collect();
        let mut tags = std::collections::BTreeMap::<String, Vec<_>>::new();
        for tag in summary.tags {
            if let Some(commit) = tag.commit {
                let name = tag.name.as_bytes();
                let label =
                    String::from_utf8_lossy(name.strip_prefix(b"refs/tags/").unwrap_or(name));
                tags.entry(commit.as_str().to_owned()).or_default().push(
                    gitrust_core::navigation::Tag {
                        name: Arc::from(name),
                        label: label.into_owned(),
                        object: tag.id.as_str().to_owned(),
                    },
                );
            }
        }
        view.tags = Arc::new(tags);
        view.comparison = None;
        view.merge_preview = None;
        view.author = summary.author;
        view.merge = match summary.merge {
            MergeState::Active(source, unresolved) => Merge::Active {
                source: source.as_str().to_owned(),
                unresolved,
                can_abort: self.navigation.abort.is_some(),
            },
            MergeState::Sequencer(kind, unresolved) => Merge::Sequencer { kind, unresolved },
            MergeState::Other => Merge::Incompatible,
            MergeState::None => {
                self.navigation.abort = None;
                Merge::None
            }
        };
        view.notice = self.navigation.message.take().or(view.notice);
        self.view.navigation = Some(view);
    }
}

fn comparison_read(
    view: &mut gitrust_core::navigation::NavigationView,
    command: NavigationCommand,
) -> Result<(Inspection, Read), GitError> {
    match command {
        NavigationCommand::Compare(branch) => {
            view.comparison = None;
            view.notice = None;
            let head = view.head.clone().ok_or(GitError::StaleSnapshot)?;
            ObjectId::new(&head).and_then(|id| {
                tip(&branch).map(|tip| {
                    (
                        Inspection::CompareDetails(id, tip),
                        Read::Compare(branch, head),
                    )
                })
            })
        }
        NavigationCommand::ComparePatch(path) => {
            view.notice = None;
            let comparison = view.comparison.as_mut().ok_or(GitError::StaleSnapshot)?;
            comparison.patch = None;
            comparison_patch(comparison, path).map(|inspection| (inspection, Read::ComparePatch))
        }
        NavigationCommand::PreviewMerge(branch) => {
            view.merge_preview = None;
            view.notice = None;
            let head = view.head.clone().ok_or(GitError::StaleSnapshot)?;
            ObjectId::new(&head).and_then(|id| {
                tip(&branch).map(|tip| {
                    (
                        Inspection::MergePreview(id, tip),
                        Read::MergePreview(branch, head),
                    )
                })
            })
        }
        _ => Err(GitError::InvalidArgument("comparison command")),
    }
}

fn set_comparison_details(
    view: &mut gitrust_core::navigation::NavigationView,
    details: gitrust_git::ComparisonDetails,
    operation: Operation,
) {
    if let Operation::NavigationRead(Read::Compare(branch, head)) = operation {
        view.comparison = Some(BranchComparison {
            branch,
            head,
            ahead: details.ahead,
            behind: details.behind,
            ahead_commits: details.ahead_commits.iter().map(revision).collect(),
            behind_commits: details.behind_commits.iter().map(revision).collect(),
            files: details.files.into_iter().map(history_file).collect(),
            patch: None,
        });
    }
}

fn history_details(detail: gitrust_git::CommitDetails) -> Details {
    Details {
        revision: revision(&detail.commit),
        committer: person(&detail.commit.committer),
        message: String::from_utf8_lossy(&detail.commit.message).into_owned(),
        signature: detail.commit.signing.map(|signature| match signature {
            CommitSignature::OpenPgp => SignatureKind::OpenPgp,
            CommitSignature::Ssh => SignatureKind::Ssh,
            CommitSignature::Other => SignatureKind::Other,
        }),
        parent: detail.parent.map(|id| id.as_str().to_owned()),
        files: detail.files.into_iter().map(history_file).collect(),
    }
}

fn set_search_results(
    view: &mut gitrust_core::navigation::NavigationView,
    commits: &[CommitInfo],
    truncated: bool,
) {
    let rows = commits
        .iter()
        .map(|commit| HistoryRow {
            revision: revision(commit),
            node: 0,
            edges: Vec::new(),
        })
        .collect();
    view.search_results = Some(HistoryResults {
        rows: Arc::new(rows),
        truncated,
    });
    view.details = None;
    view.patch = None;
    view.notice = None;
}

fn history_file(file: gitrust_git::CommitFile) -> HistoryFile {
    HistoryFile {
        path: file.path,
        previous: file.previous,
        lines: file.lines,
    }
}

fn comparison_patch(comparison: &BranchComparison, path: PathBuf) -> Result<Inspection, GitError> {
    let file = comparison
        .files
        .iter()
        .find(|file| file.path == path)
        .ok_or(GitError::StaleSnapshot)?;
    Ok(Inspection::ComparePatch {
        head: ObjectId::new(&comparison.head)?,
        tip: tip(&comparison.branch)?,
        path: RepoPath::new(path)?,
        previous_path: file.previous.clone().map(RepoPath::new).transpose()?,
    })
}

fn default_branch(
    branches: &[gitrust_git::BranchInfo],
    upstream: Option<&ReferenceName>,
) -> Option<Arc<[u8]>> {
    let aliases = branches
        .iter()
        .filter_map(|branch| {
            let remote = branch
                .name
                .as_bytes()
                .strip_prefix(b"refs/remotes/")?
                .strip_suffix(b"/HEAD")?;
            let target = branch
                .symbolic_target
                .as_ref()?
                .as_bytes()
                .strip_prefix(b"refs/remotes/")?;
            let target = target.strip_prefix(remote)?.strip_prefix(b"/")?;
            let matches_upstream = upstream.is_some_and(|upstream| {
                upstream
                    .as_bytes()
                    .strip_prefix(b"refs/remotes/")
                    .and_then(|name| name.strip_prefix(remote))
                    .is_some_and(|suffix| suffix.starts_with(b"/"))
            });
            Some((matches_upstream, remote == b"origin", target))
        })
        .filter(|(tracked, origin, _)| *tracked || *origin);
    let local_name = |name: &[u8]| {
        branches
            .iter()
            .find(|branch| {
                !branch.remote_tracking
                    && !branch.symbolic
                    && branch.name.as_bytes().strip_prefix(b"refs/heads/") == Some(name)
            })
            .map(|branch| Arc::from(branch.name.as_bytes()))
    };
    if let Some((_, _, target)) = aliases.max_by_key(|(tracked, origin, _)| (*tracked, *origin)) {
        return local_name(target);
    }
    local_name(b"main").or_else(|| local_name(b"master"))
}

fn anchor(head: Option<String>, tips: &[ObjectId], all: bool) -> Option<String> {
    head.or_else(|| {
        all.then(|| tips.first().map(|tip| tip.as_str().to_owned()))
            .flatten()
    })
}

fn reset_history(view: &mut gitrust_core::navigation::NavigationView, state: &mut State) {
    view.history = Arc::default();
    state.offset = view.root.as_ref().map(|_| 0);
    view.pagination = if state.offset.is_some() {
        Pagination::Initial
    } else {
        Pagination::End
    };
    view.details = None;
    view.patch = None;
    view.search_results = None;
    state.lanes.clear();
}

fn history_page(
    root: &str,
    offset: u32,
    all_refs: bool,
    tips: &Arc<[ObjectId]>,
) -> Result<Inspection, GitError> {
    let root = ObjectId::new(root)?;
    let page = HistoryPage::new(offset, PAGE_SIZE)?;
    Ok(if all_refs {
        Inspection::RelatedHistory(root, tips.clone(), page)
    } else {
        Inspection::AnchoredHistory(root, page)
    })
}

fn patch_inspection(
    details: Option<&Details>,
    id: &str,
    parent: Option<&str>,
    path: PathBuf,
    options: gitrust_core::changes::DiffOptions,
) -> Result<Inspection, GitError> {
    let file = details
        .filter(|details| details.revision.id == id && details.parent.as_deref() == parent)
        .and_then(|details| details.files.iter().find(|file| file.path == path))
        .ok_or(GitError::StaleSnapshot)?;
    let (id, parent) = pair(id, parent)?;
    Ok(Inspection::CommitPatchOptions {
        id,
        parent,
        paths: (
            RepoPath::new(path)?,
            file.previous.clone().map(RepoPath::new).transpose()?,
        ),
        options,
    })
}

fn pair(id: &str, parent: Option<&str>) -> Result<(ObjectId, Option<ObjectId>), GitError> {
    Ok((ObjectId::new(id)?, parent.map(ObjectId::new).transpose()?))
}

fn tip(reference: &Reference) -> Result<RefTip, GitError> {
    Ok(RefTip {
        name: ReferenceName::new(&reference.name)?,
        id: ObjectId::new(&reference.commit)?,
    })
}

fn source(base: BranchBase) -> Result<BranchSource, GitError> {
    match base {
        BranchBase::Head => Ok(BranchSource::Head),
        BranchBase::Ref(reference) => tip(&reference).map(BranchSource::Reference),
        BranchBase::Commit(id) => ObjectId::new(&id).map(BranchSource::Commit),
    }
}

fn revision(commit: &CommitInfo) -> Revision {
    Revision {
        id: commit.id.as_str().to_owned(),
        subject: String::from_utf8_lossy(&commit.subject).into_owned(),
        author: person(&commit.author),
        parents: commit
            .parents
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect(),
    }
}

fn person(value: &Signature) -> Person {
    let seconds = value
        .unix_seconds
        .saturating_add(i64::from(value.offset_minutes) * 60);
    let day = seconds.div_euclid(86400);
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let day_of_year = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let date = day_of_year - (153 * month_position + 2) / 5 + 1;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let hour = seconds.rem_euclid(86400) / 3600;
    let minute = seconds.rem_euclid(3600) / 60;
    let zone = value.offset_minutes.unsigned_abs();
    let sign = if value.offset_minutes < 0 { '-' } else { '+' };
    Person {
        name: String::from_utf8_lossy(&value.name).into_owned(),
        email: String::from_utf8_lossy(&value.email).into_owned(),
        time: format!(
            "{year:04}-{month:02}-{date:02} {hour:02}:{minute:02} {sign}{:02}:{:02}",
            zone / 60,
            zone % 60
        ),
    }
}

fn graph_row(lanes: &mut Vec<Option<String>>, commit: &CommitInfo) -> HistoryRow {
    let revision = revision(commit);
    let find = |lanes: &[Option<String>], id: &str| {
        lanes.iter().position(|slot| slot.as_deref() == Some(id))
    };
    let node = find(lanes, &revision.id).unwrap_or_else(|| empty_lane(lanes));
    lanes[node] = None;
    let mut edges: Vec<_> = lanes
        .iter()
        .enumerate()
        .filter(|(_, lane)| lane.is_some())
        .map(|(i, _)| (i, i))
        .collect();
    for (index, parent) in revision.parents.iter().enumerate() {
        let lane = find(lanes, parent)
            .unwrap_or_else(|| if index == 0 { node } else { empty_lane(lanes) });
        lanes[lane] = Some(parent.clone());
        edges.push((node, lane));
    }
    while lanes.last().is_some_and(Option::is_none) {
        lanes.pop();
    }
    HistoryRow {
        revision,
        node,
        edges,
    }
}

fn empty_lane(lanes: &mut Vec<Option<String>>) -> usize {
    if let Some(lane) = lanes.iter().position(Option::is_none) {
        lane
    } else {
        lanes.push(None);
        lanes.len() - 1
    }
}

fn notice(outcome: NavigationOutcome) -> NavigationNotice {
    match outcome {
        NavigationOutcome::BranchUpdated => NavigationNotice::BranchUpdated,
        NavigationOutcome::TagsUpdated => NavigationNotice::TagsUpdated,
        NavigationOutcome::Integrated => NavigationNotice::Integrated,
        NavigationOutcome::FastForward => NavigationNotice::FastForward,
        NavigationOutcome::MergePending => NavigationNotice::MergePending,
        NavigationOutcome::SquashStaged => NavigationNotice::SquashStaged,
        NavigationOutcome::SquashConflicts => NavigationNotice::SquashConflicts,
        NavigationOutcome::Stashed => NavigationNotice::Stashed,
        NavigationOutcome::StashedAndSwitched => NavigationNotice::StashedAndSwitched,
        NavigationOutcome::StashedSwitchBlocked => NavigationNotice::StashedSwitchBlocked,
        NavigationOutcome::StashApplied => NavigationNotice::StashApplied,
        NavigationOutcome::StashPopped => NavigationNotice::StashPopped,
        NavigationOutcome::StashDropped => NavigationNotice::StashDropped,
        NavigationOutcome::StashConflicts => NavigationNotice::StashConflicts,
        NavigationOutcome::MergeCommitted => NavigationNotice::MergeCommitted,
        NavigationOutcome::MergeAborted => NavigationNotice::MergeAborted,
        NavigationOutcome::SequencerCompleted(kind) => NavigationNotice::SequencerCompleted(kind),
        NavigationOutcome::SequencerPending => NavigationNotice::SequencerPending,
        NavigationOutcome::SequencerContinued => NavigationNotice::SequencerContinued,
        NavigationOutcome::SequencerSkipped => NavigationNotice::SequencerSkipped,
        NavigationOutcome::SequencerAborted => NavigationNotice::SequencerAborted,
    }
}

fn failure(error: &GitError) -> NavigationNotice {
    match error {
        GitError::StaleSnapshot => NavigationNotice::Stale,
        GitError::InvalidReference | GitError::InvalidArgument(_) => NavigationNotice::InvalidRef,
        GitError::BranchOccupied => NavigationNotice::Occupied,
        GitError::BranchUnmerged => NavigationNotice::Unmerged,
        GitError::BranchSwitchBlocked => NavigationNotice::SwitchBlocked,
        GitError::MergeDirty => NavigationNotice::Dirty,
        GitError::AuthorRequired => NavigationNotice::AuthorRequired,
        GitError::SigningFailed => NavigationNotice::SigningFailed,
        GitError::UnsupportedRepositoryFeature(_) => NavigationNotice::Incompatible,
        GitError::Cancelled => NavigationNotice::Cancelled,
        _ => NavigationNotice::Failed,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn commit(label: &str, parents: &[&str]) -> CommitInfo {
        let identity = Signature {
            name: b"Fixture".to_vec(),
            email: b"fixture@example.invalid".to_vec(),
            unix_seconds: 0,
            offset_minutes: -180,
        };
        let object = |label: &str| ObjectId::new(&label.repeat(40)).expect("fixture object");
        CommitInfo {
            id: object(label),
            parents: parents.iter().map(|label| object(label)).collect(),
            subject: b"Commit".to_vec(),
            message: b"Commit\n".to_vec(),
            author: identity.clone(),
            committer: identity,
            signing: None,
        }
    }

    #[test]
    fn graph_keeps_lanes_across_pages_until_real_parents_converge() {
        let mut lanes = Vec::new();
        let merge = graph_row(&mut lanes, &commit("f", &["e", "d"]));
        assert_eq!(merge.edges, [(0, 0), (0, 1)]);
        let first = graph_row(&mut lanes, &commit("e", &["a"]));
        assert_eq!(first.node, 0);
        assert_eq!(first.edges, [(1, 1), (0, 0)]);
        let first_on_next_page = graph_row(&mut lanes, &commit("d", &["a"]));
        assert_eq!(first_on_next_page.node, 1);
        assert_eq!(first_on_next_page.edges, [(0, 0), (1, 0)]);
        let root = graph_row(&mut lanes, &commit("a", &[]));
        assert_eq!(root.node, 0);
        assert_eq!(root.edges, []);
        assert_eq!(lanes, []);
        assert_eq!(root.revision.author.time, "1969-12-31 21:00 -03:00");
    }
}
