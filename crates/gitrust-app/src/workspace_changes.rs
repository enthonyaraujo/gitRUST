use std::sync::Arc;

use gitrust_core::{
    changes::{
        ChangesCommand, ChangesIntent, ChangesNotice, ChangesView, DiscardReview, LastCommitSummary,
    },
    navigation::Merge,
    remotes::{Auth, Credential, RemoteAction, RemoteIntent, RemoteNotice, RemotesView},
    workspaces::Activity,
};
use gitrust_git::{
    ChangePatch, GitError, Inspection, Mutation, MutationAction, ObjectId, RepoPath,
    RepositoryStatus, Request, TaskValue, change_rows_with_conflicts,
};

use super::{Coordinator, Operation};

#[derive(Clone, Debug, Eq, PartialEq)]
struct PushTarget {
    remote: String,
    branch: String,
    endpoint: String,
    local_branch: String,
    account: Option<gitrust_core::github::AccountId>,
}

impl PushTarget {
    fn capture(
        view: &RemotesView,
        account: Option<gitrust_core::github::AccountId>,
    ) -> Option<Self> {
        let (remote, branch) = view.upstream.as_ref()?;
        let endpoint = view
            .entries
            .iter()
            .find(|entry| &entry.name == remote)?
            .push
            .as_ref()?;
        Some(Self {
            remote: remote.clone(),
            branch: branch.clone(),
            endpoint: endpoint.clone(),
            local_branch: view.current.clone()?,
            account: account
                .filter(|_| gitrust_core::github::RepositoryKey::from_https(endpoint).is_some()),
        })
    }

    fn intent(self, view: &RemotesView) -> RemoteIntent {
        RemoteIntent {
            version: view.version,
            action: RemoteAction::Push {
                remote: self.remote,
                branch: self.branch,
                track: false,
                auth: Auth {
                    credential: if self.account.is_some() {
                        Credential::LinkedAccount
                    } else {
                        Credential::Anonymous
                    },
                    ..Auth::default()
                },
            },
        }
    }
}

#[derive(Default)]
enum PushRequest {
    #[default]
    Skip,
    Configured(PushTarget),
    NoUpstream,
}

#[derive(Default)]
pub(super) struct ChangesState {
    identity: u64,
    version: u64,
    amend_head: Option<ObjectId>,
    review_id: u64,
    pub(super) status: Option<Arc<RepositoryStatus>>,
    patch: Option<Arc<ChangePatch>>,
    review: Option<(u64, Vec<ChangePatch>)>,
    pending_discard: Option<(u64, Vec<ChangePatch>)>,
    trash_failed_review: Option<(u64, Vec<ChangePatch>)>,
    restored_message: Option<Arc<(String, String)>>,
    head_commit: Option<gitrust_git::HeadCommitSummary>,
    requested_push: PushRequest,
    pending_push: Option<(ObjectId, PushRequest)>,
    result: Option<ChangesNotice>,
}

impl ChangesState {
    fn record_commit_result(&mut self, result: &Result<TaskValue, GitError>) {
        let push = std::mem::take(&mut self.requested_push);
        if let Ok(TaskValue::Changed(Some(id))) = result
            && !matches!(push, PushRequest::Skip)
        {
            self.pending_push = Some((id.clone(), push));
        }
    }
}

impl Coordinator {
    pub(super) fn set_changes(&mut self, status: Option<RepositoryStatus>, switched: bool) {
        if switched {
            self.changes.result = None;
            self.changes.amend_head = None;
            self.changes.pending_discard = None;
            self.changes.trash_failed_review = None;
            self.changes.restored_message = None;
            self.changes.head_commit = None;
            self.changes.requested_push = PushRequest::Skip;
            self.changes.pending_push = None;
            self.changes.identity = self.changes.identity.wrapping_add(1);
        }
        self.changes.version = self.changes.version.wrapping_add(1);
        self.changes.patch = None;
        self.changes.review = None;
        let discard = if let Some((id, patches)) = self.changes.trash_failed_review.take() {
            let review = Arc::new(DiscardReview {
                id,
                files: patches.iter().map(ChangePatch::display).collect(),
                trash_failed: true,
            });
            self.changes.review = Some((id, patches));
            Some(review)
        } else {
            None
        };
        let worktree = self
            .view
            .active
            .as_ref()
            .map(|workspace| workspace.path.clone());
        let has_conflicts = status.as_ref().is_some_and(|st| {
            st.entries
                .iter()
                .any(|entry| matches!(entry.kind, gitrust_git::EntryKind::Unmerged { .. }))
        });
        let shared_rows =
            if !switched && !has_conflicts && self.changes.status.as_deref() == status.as_ref() {
                self.view.changes.as_ref().map(|view| view.rows.clone())
            } else {
                None
            };
        self.changes.status = status.map(Arc::new);
        if let Some(navigation) = &mut self.view.navigation {
            navigation.worktree_dirty = self
                .changes
                .status
                .as_ref()
                .is_some_and(|status| !status.entries.is_empty());
        }
        let notice = self.changes.result.take().or_else(|| {
            self.view
                .changes
                .as_ref()
                .filter(|_| !switched)
                .and_then(|view| view.notice)
        });
        let restored_message = self.changes.restored_message.take().or_else(|| {
            self.view
                .changes
                .as_ref()
                .filter(|_| !switched)
                .and_then(|view| view.restored_message.clone())
        });
        self.view.changes = self.changes.status.as_ref().and_then(|status| {
            let rows = shared_rows.or_else(|| {
                change_rows_with_conflicts(worktree.as_deref(), status)
                    .ok()
                    .map(Into::into)
            })?;
            Some(ChangesView {
                identity: self.changes.identity,
                version: self.changes.version,
                rows,
                discard,
                restored_message,
                notice,
                ..ChangesView::default()
            })
        });
        self.sync_last_commit();
    }

    pub(super) fn set_head_commit(&mut self, head_commit: Option<gitrust_git::HeadCommitSummary>) {
        self.changes.head_commit = head_commit;
        self.sync_last_commit();
    }

    pub(super) fn sync_last_commit(&mut self) {
        let Some(view) = &mut self.view.state.changes else {
            return;
        };
        let Some(head) = &self.changes.head_commit else {
            self.view.dirty |= view.last_commit.take().is_some();
            return;
        };
        let active = self.view.state.active.as_ref();
        let nav = self.view.state.navigation.as_ref();
        let remotes = self.view.state.remotes.as_ref();
        let has_lfs = active.is_some_and(|w| w.safety.has_lfs);
        let has_conflicts = view
            .rows
            .iter()
            .any(|row| row.key.side == gitrust_core::changes::ChangeSide::Conflict);
        let merge_idle = nav.is_none_or(|n| n.merge == Merge::None);
        let rebase_idle = remotes.is_none_or(|r| !r.rebase.in_progress());
        let pushed = remotes.is_some_and(|r| {
            r.upstream.is_some() && r.ahead_behind.is_some_and(|(ahead, _)| ahead == 0)
        });
        let summary = Some(LastCommitSummary {
            id: head.id.as_str().to_owned(),
            subject: head.subject.clone(),
            can_undo: head.parents <= 1 && merge_idle && rebase_idle && !has_conflicts && !has_lfs,
            pushed,
        });
        if view.last_commit != summary {
            view.last_commit = summary;
            self.view.dirty = true;
        }
    }

    pub(super) fn on_changes(&mut self, intent: ChangesIntent) {
        if self.view.activity != Activity::Idle || self.pending.is_some() {
            return;
        }
        let Some(view) = self
            .view
            .state
            .changes
            .as_mut()
            .filter(|view| view.version == intent.version)
        else {
            return;
        };
        let Some(status) = self.changes.status.clone() else {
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
        self.view.dirty = true;
        if !matches!(intent.command, ChangesCommand::Preview(_)) {
            view.notice = None;
        }
        let write = match intent.command {
            ChangesCommand::LoadIgnore => {
                view.ignore_text = None;
                return self.read_changes(Request::Inspect(trust, Inspection::IgnoreFile));
            }
            ChangesCommand::PreviewOptions(key, options) => {
                self.changes.patch = None;
                view.preview = None;
                return self.read_changes(Request::Inspect(
                    trust,
                    Inspection::ChangeOptions(key, options),
                ));
            }
            ChangesCommand::Preview(key) => {
                self.changes.patch = None;
                view.preview = None;
                return self.read_changes(Request::Inspect(trust, Inspection::Change(key)));
            }
            ChangesCommand::ReviewDiscard(keys) => {
                return self.read_changes(Request::Inspect(trust, Inspection::DiscardReview(keys)));
            }
            ChangesCommand::DismissDiscard => {
                self.changes.review = None;
                view.discard = None;
                return;
            }
            ChangesCommand::LoadAuthor | ChangesCommand::LoadAmend => {
                let amend = matches!(intent.command, ChangesCommand::LoadAmend);
                return self
                    .read_changes(Request::Inspect(trust, Inspection::CommitDraft { amend }));
            }
            command @ (ChangesCommand::OpenInEditor(_) | ChangesCommand::RevealFile(_)) => {
                self.worktree_file_action(&trust, command);
                return;
            }
            command => match prepare_changes_write(&mut self.changes, command, &status) {
                Ok(write) => write,
                Err(notice) => {
                    view.notice = Some(notice);
                    return;
                }
            },
        };
        if matches!(write, MutationAction::Discard { .. }) {
            view.discard = None;
        }
        let requested_push = self.commit_push_request(&write);
        let request = Request::Mutate(
            trust.clone(),
            Box::new(Mutation {
                expected: status,
                action: write,
            }),
        );
        self.start(request, Operation::ChangesWrite(trust), Activity::Idle);
        if self.pending.is_some() {
            self.changes.requested_push = requested_push;
        }
        self.mark_changes_busy();
    }

    fn worktree_file_action(
        &mut self,
        trust: &gitrust_git::TrustedRepository,
        command: ChangesCommand,
    ) {
        let Some(worktree) = trust.repository().worktree() else {
            return;
        };
        let (relative, reveal) = match command {
            ChangesCommand::OpenInEditor(path) => (path, false),
            ChangesCommand::RevealFile(path) => (path, true),
            _ => return,
        };
        if let Ok(safe) = RepoPath::new(relative) {
            if reveal {
                self.reveal_workspace_file(worktree, safe.as_path());
            } else {
                self.open_editor_file(worktree, &worktree.join(safe.as_path()));
            }
        }
    }

    fn commit_push_request(&self, action: &MutationAction) -> PushRequest {
        if !matches!(action, MutationAction::Commit(draft) | MutationAction::CommitReviewed(draft)
            if draft.options.push_after && !draft.amend)
        {
            return PushRequest::Skip;
        }
        let account = self.view.github.workspace_account;
        self.view
            .remotes
            .as_ref()
            .and_then(|view| PushTarget::capture(view, account))
            .map_or(PushRequest::NoUpstream, PushRequest::Configured)
    }

    pub(super) fn cancel_commit_push(&mut self) {
        if self.changes.pending_push.take().is_some()
            && let Some(view) = &mut self.view.remotes
        {
            view.notice = Some(RemoteNotice::Stale);
            self.view.dirty = true;
        }
    }

    pub(super) fn complete_commit_push(&mut self) {
        let Some((id, target)) = self.changes.pending_push.take() else {
            return;
        };
        let account = self.view.github.workspace_account;
        let current_head = self
            .view
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.head.as_deref())
            == Some(id.as_str());
        let status_head = self
            .changes
            .status
            .as_ref()
            .and_then(|status| status.branch.oid.as_ref());
        let Some(view) = self.view.remotes.as_mut() else {
            return;
        };
        let PushRequest::Configured(target) = target else {
            view.notice = Some(RemoteNotice::NoUpstream);
            return;
        };
        if PushTarget::capture(view, account).as_ref() != Some(&target)
            || status_head != Some(&id)
            || !current_head
        {
            view.notice = Some(RemoteNotice::Stale);
            return;
        }
        let intent = target.intent(view);
        self.on_remote(intent);
    }

    fn read_changes(&mut self, request: Request) {
        self.start(request, Operation::ChangesRead, Activity::Idle);
        self.mark_changes_busy();
    }

    fn mark_changes_busy(&mut self) {
        if let Some(view) = &mut self.view.changes {
            view.busy = self.pending.is_some();
        }
    }

    pub(super) fn complete_changes(
        &mut self,
        operation: Operation,
        result: Result<TaskValue, GitError>,
    ) {
        if let Operation::ChangesWrite(trust) = operation {
            let pending_discard = self.changes.pending_discard.take();
            self.changes.record_commit_result(&result);
            self.changes.result = Some(match result {
                Ok(TaskValue::Changed(Some(_))) => ChangesNotice::Committed,
                Ok(TaskValue::Changed(None)) => ChangesNotice::Updated,
                Ok(TaskValue::UndoneCommit { title, description }) => {
                    self.changes.restored_message = Some(Arc::new((title, description)));
                    ChangesNotice::Undone
                }
                Err(GitError::TrashUnavailable) => {
                    self.changes.trash_failed_review = pending_discard;
                    ChangesNotice::TrashUnavailable
                }
                Err(ref error) => failure(error),
                Ok(_) => ChangesNotice::Failed,
            });
            self.debounce.0 = None;
            self.inspect(trust, true);
            return;
        }
        self.view.activity = Activity::Idle;
        let Some(view) = &mut self.view.changes else {
            return;
        };
        view.busy = false;
        match result {
            Ok(TaskValue::IgnoreFile(body)) => view.ignore_text = Some(body.into()),
            Ok(TaskValue::Change(patch)) => {
                view.preview = Some(Arc::new(patch.display()));
                self.changes.patch = Some(Arc::new(patch));
            }
            Ok(TaskValue::DiscardReview(patches)) => {
                self.changes.review_id = self.changes.review_id.wrapping_add(1);
                let id = self.changes.review_id;
                view.discard = Some(Arc::new(DiscardReview {
                    id,
                    files: patches.iter().map(ChangePatch::display).collect(),
                    trash_failed: false,
                }));
                self.changes.review = Some((id, patches));
            }
            Ok(TaskValue::CommitDraft(draft, head)) => {
                if draft.amend {
                    self.changes.amend_head = head;
                }
                view.draft = Some(Arc::new(draft));
            }
            Err(error) => view.notice = Some(failure(&error)),
            Ok(_) => view.notice = Some(ChangesNotice::Failed),
        }
    }
}

fn prepare_changes_write(
    state: &mut ChangesState,
    command: ChangesCommand,
    status: &RepositoryStatus,
) -> Result<MutationAction, ChangesNotice> {
    match command {
        ChangesCommand::Ignore(edit) => Ok(MutationAction::Ignore(edit)),
        ChangesCommand::Stage(keys) => Ok(MutationAction::Stage(keys)),
        ChangesCommand::Unstage(keys) => Ok(MutationAction::Unstage(keys)),
        command @ (ChangesCommand::Partial(..) | ChangesCommand::DiscardPartial(..)) => {
            let (key, selection, discard) = match command {
                ChangesCommand::Partial(key, selection) => (key, selection, false),
                ChangesCommand::DiscardPartial(key, selection) => (key, selection, true),
                _ => unreachable!(),
            };
            let Some(patch) = state.patch.as_ref().filter(|patch| *patch.key() == key) else {
                return Err(ChangesNotice::Stale);
            };
            Ok(if discard {
                MutationAction::DiscardPartial {
                    patch: patch.clone(),
                    selection,
                }
            } else {
                MutationAction::Partial {
                    patch: patch.clone(),
                    selection,
                }
            })
        }
        ChangesCommand::Discard { id, mode } => {
            let Some((_, patches)) = state.review.take().filter(|(shown, _)| *shown == id) else {
                return Err(ChangesNotice::Stale);
            };
            state.pending_discard = Some((id, patches.clone()));
            Ok(MutationAction::Discard { patches, mode })
        }
        ChangesCommand::Commit(draft) => {
            prepare_commit(state, status, draft).map(MutationAction::Commit)
        }
        ChangesCommand::CommitReviewed(draft) => {
            prepare_commit(state, status, draft).map(MutationAction::CommitReviewed)
        }
        ChangesCommand::UndoCommit { expected_head } => {
            let expected_head = ObjectId::new(&expected_head).map_err(|_| ChangesNotice::Stale)?;
            if status.branch.oid.as_ref() != Some(&expected_head) {
                return Err(ChangesNotice::Stale);
            }
            Ok(MutationAction::UndoLastCommit { expected_head })
        }
        ChangesCommand::ResolveConflict { path, strategy } => {
            Ok(MutationAction::ResolveConflict { path, strategy })
        }
        _ => Err(ChangesNotice::Unsupported),
    }
}

fn prepare_commit(
    state: &ChangesState,
    status: &RepositoryStatus,
    draft: gitrust_core::changes::CommitDraft,
) -> Result<gitrust_core::changes::CommitDraft, ChangesNotice> {
    if draft.amend && (state.amend_head.is_none() || state.amend_head != status.branch.oid) {
        return Err(ChangesNotice::Stale);
    }
    Ok(draft)
}

fn failure(error: &GitError) -> ChangesNotice {
    match error {
        GitError::StaleSnapshot | GitError::RepositoryNotTrusted => ChangesNotice::Stale,
        GitError::AuthorRequired => ChangesNotice::AuthorRequired,
        GitError::LargeObject => ChangesNotice::LargeObject,
        GitError::SigningFailed => ChangesNotice::SigningFailed,
        GitError::TrashUnavailable => ChangesNotice::TrashUnavailable,
        GitError::UnsupportedRepositoryFeature(_) | GitError::InvalidArgument(_) => {
            ChangesNotice::Unsupported
        }
        _ => ChangesNotice::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrust_core::remotes::Remote;

    #[test]
    fn push_after_commit_is_one_shot_and_bound_to_the_confirmed_upstream() {
        let view = RemotesView {
            version: 10,
            upstream: Some(("origin".into(), "target".into())),
            current: Some("source".into()),
            entries: vec![Remote {
                name: "origin".into(),
                fetch: None,
                push: Some("https://example.invalid/project.git".into()),
            }]
            .into(),
            ..RemotesView::default()
        };
        let captured = PushTarget::capture(&view, None).expect("configured push target");
        let mut state = ChangesState {
            requested_push: PushRequest::Configured(captured.clone()),
            ..ChangesState::default()
        };
        state.record_commit_result(&Err(GitError::LargeObject));
        assert!(state.pending_push.is_none());
        state.requested_push = PushRequest::Configured(captured.clone());
        let commit = ObjectId::new(&"a".repeat(40)).expect("commit");
        state.record_commit_result(&Ok(TaskValue::Changed(Some(commit.clone()))));
        let (new_head, PushRequest::Configured(target)) =
            state.pending_push.take().expect("one push")
        else {
            panic!("expected configured upstream");
        };
        assert_eq!(commit, new_head);
        assert_eq!(target, captured);
        let mut updated = view.clone();
        updated.version = 11;
        assert_eq!(PushTarget::capture(&updated, None), Some(target.clone()));
        let intent = target.intent(&updated);
        assert_eq!(intent.version, 11);
        assert!(
            matches!(intent.action, RemoteAction::Push { remote, branch, track: false, auth }
            if remote == "origin" && branch == "target" && matches!(auth.credential, Credential::Anonymous))
        );
        updated.current = Some("different".into());
        assert_ne!(PushTarget::capture(&updated, None), Some(captured));
        state.record_commit_result(&Ok(TaskValue::Changed(Some(commit))));
        assert!(state.pending_push.is_none());
    }
}
