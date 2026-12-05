use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use gitrust_core::{
    changes::CommitAuthor,
    remotes::{Auth, Credential, Integration, Remote, RemoteAction, RemoteNotice},
    workspaces::TransferProgress,
};

use crate::{
    AbortProof, GitError, HeadState, NavigationOutcome, ObjectId, ReferenceName, RemoteEndpoint,
    RepositoryCandidate, RepositoryStatus, TaskValue, TrustedRepository,
    model::{path_from_bytes, records, split_once},
    transport::{Network, network_notice},
};

use super::{
    Builtin, GitCommandSpec, Runner, checked, navigation, process, status_spec, strip_line_end,
    write,
};

const REMOTE_STDERR_MIN: usize = 1024 * 1024;

/// Observed local remote configuration and tracking state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RemoteSnapshot {
    /// Credential-free endpoints. Unsupported endpoints are absent.
    pub entries: Vec<Remote>,
    /// Configured remote and upstream branch.
    pub upstream: Option<(String, String)>,
    /// Last-fetched object ID of the remote-tracking upstream ref (`refs/remotes/<remote>/<branch>`).
    pub upstream_oid: Option<ObjectId>,
    /// Current branch display name (lossy UTF-8 when raw branch bytes are non-UTF-8).
    pub current: Option<String>,
    /// Exact byte representation of the current local branch name (`refs/heads/<bytes>`).
    pub current_bytes: Option<Vec<u8>>,
    /// Local divergence against the last known upstream.
    pub divergence: Option<(u64, u64)>,
    /// Whether status has staged, unstaged, untracked or conflicted changes.
    pub worktree_dirty: bool,
    /// Whether the current worktree has an interrupted rebase.
    pub rebase: bool,
    /// Preferred integration strategy from allowlisted local configuration.
    pub preference: Integration,
}

/// An action bound to the inspected repository and its expected state.
#[derive(Clone, Debug)]
pub struct RemoteRequest {
    /// Configuration snapshot shown at confirmation.
    pub expected: RemoteSnapshot,
    /// Reviewed porcelain status when a worktree is present.
    pub status: Option<Arc<RepositoryStatus>>,
    /// Reviewed command and authentication.
    pub action: RemoteAction,
    /// Native binary providing the restricted SSH entry point.
    pub bridge: Option<PathBuf>,
    /// Bounded transfer notifications.
    pub progress: Option<mpsc::SyncSender<TransferProgress>>,
    /// Engine-created proof for an interrupted app rebase.
    pub rebase: Option<Arc<RebaseProof>>,
}

/// Result of an app-started operation. It exposes no command output.
#[derive(Debug)]
pub struct RemoteResult {
    /// Sanitized outcome.
    pub notice: RemoteNotice,
    /// Successfully fetched remotes, including partial batches.
    pub fetched: Vec<String>,
    /// Confirmable merge abort proof where applicable.
    pub merge: Option<Arc<AbortProof>>,
    /// Rebase state eligible for explicit continuation or abort.
    pub rebase: Option<Arc<RebaseProof>>,
}

impl RemoteResult {
    fn new(notice: RemoteNotice) -> Self {
        Self {
            notice,
            fetched: Vec::new(),
            merge: None,
            rebase: None,
        }
    }
}

/// Opaque proof for an app-owned, non-interactive rebase.
#[derive(Eq, PartialEq)]
pub struct RebaseProof {
    repository: RepositoryCandidate,
    original: Vec<u8>,
    branch: Vec<u8>,
    onto: Vec<u8>,
    instructions: [Vec<u8>; 2],
    status: RepositoryStatus,
    files: Option<navigation::WorktreeBytes>,
}

impl fmt::Debug for RebaseProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RebaseProof(<private repository state>)")
    }
}

#[derive(Default)]
struct Endpoints {
    fetch: Vec<Option<RemoteEndpoint>>,
    push: Vec<Option<RemoteEndpoint>>,
}

struct ParsedRemoteConfig {
    entries: Vec<Remote>,
    upstream: Option<(String, String)>,
    preference: Integration,
}

fn parse_remote_config(
    stdout: &[u8],
    current_bytes: Option<&[u8]>,
) -> Result<ParsedRemoteConfig, GitError> {
    let mut entries: BTreeMap<String, Endpoints> = BTreeMap::new();
    let mut branch_remote = None;
    let mut branch_merge = None;
    let mut preference = Integration::FastForward;
    let mut only_ff = false;
    let branch_key = current_bytes.map(|bytes| {
        let mut prefix = Vec::with_capacity(b"branch.".len() + bytes.len() + 1);
        prefix.extend_from_slice(b"branch.");
        prefix.extend_from_slice(bytes);
        prefix.push(b'.');
        prefix
    });
    for record in records(stdout)? {
        let (raw_key, raw_value) = split_once(record, b'\n').unwrap_or((record, &[]));
        if let Some(field) = branch_key
            .as_deref()
            .and_then(|prefix| raw_key.strip_prefix(prefix))
        {
            let value = std::str::from_utf8(raw_value).ok();
            match field {
                b"remote" => {
                    branch_remote = value
                        .filter(|name| remote_name(name).is_ok())
                        .map(str::to_owned);
                }
                b"merge" => {
                    branch_merge = value
                        .and_then(|value| value.strip_prefix("refs/heads/"))
                        .filter(|name| branch_name(name).is_ok())
                        .map(str::to_owned);
                }
                _ => {}
            }
        }
        let Ok(key) = std::str::from_utf8(raw_key) else {
            continue;
        };
        let value = std::str::from_utf8(raw_value).ok();
        if let Some((name, field)) = key
            .strip_prefix("remote.")
            .and_then(|key| key.rsplit_once('.'))
            && remote_name(name).is_ok()
        {
            let entry = entries.entry(name.to_owned()).or_default();
            let endpoint = value.and_then(|value| RemoteEndpoint::new(value).ok());
            match field {
                "url" => entry.fetch.push(endpoint),
                "pushurl" => entry.push.push(endpoint),
                _ => {}
            }
        }
        match (key, value) {
            ("pull.rebase", Some("true")) => preference = Integration::Rebase,
            ("pull.rebase", Some("false")) => preference = Integration::Merge,
            ("pull.ff", Some(value)) => only_ff = value == "only",
            _ => {}
        }
    }
    let entries = entries
        .into_iter()
        .map(|(name, urls)| {
            let fetch = single_url(&urls.fetch);
            let push = if urls.push.is_empty() {
                fetch.clone()
            } else {
                single_url(&urls.push)
            };
            Remote { name, fetch, push }
        })
        .collect();
    Ok(ParsedRemoteConfig {
        entries,
        upstream: branch_remote.zip(branch_merge),
        preference: if only_ff {
            Integration::FastForward
        } else {
            preference
        },
    })
}

impl Runner<'_> {
    pub(super) fn remotes(
        &self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<RemoteSnapshot, GitError> {
        let cwd = repo.repository().location();
        let output = self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::Config).args([
                "--local",
                "--no-includes",
                "--null",
                "--list",
            ]),
        )?;
        let current_bytes = match self.head(repo, width)? {
            HeadState::Attached(name, _) | HeadState::Unborn(name) => name
                .as_bytes()
                .strip_prefix(b"refs/heads/")
                .map(<[u8]>::to_vec),
            HeadState::Detached(_) => None,
        };
        let parsed = parse_remote_config(&output.stdout, current_bytes.as_deref())?;
        let current = current_bytes
            .as_deref()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        let status = if repo.repository().worktree().is_some() {
            Some(self.fresh_status(repo, width, false)?)
        } else {
            None
        };
        let upstream_oid = parsed.upstream.as_ref().and_then(|(remote, branch)| {
            let tracking = format!("refs/remotes/{remote}/{branch}^{{commit}}");
            let out = self
                .run(
                    Some(cwd),
                    GitCommandSpec::new(Builtin::RevParse).args([
                        "--verify",
                        "--end-of-options",
                        &tracking,
                    ]),
                    &[],
                    self.limits,
                )
                .ok()?;
            if !out.status.success() {
                return None;
            }
            super::object(strip_line_end(&out.stdout).ok()?, width).ok()
        });
        Ok(RemoteSnapshot {
            entries: parsed.entries,
            current,
            current_bytes,
            upstream: parsed.upstream,
            upstream_oid,
            divergence: status.as_ref().and_then(|status| status.branch.divergence),
            worktree_dirty: status.is_some_and(|status| !status.entries.is_empty()),
            rebase: rebase_path(repo)?.is_some(),
            preference: parsed.preference,
        })
    }

    fn fresh_status(
        &self,
        repo: &TrustedRepository,
        width: usize,
        ignored: bool,
    ) -> Result<RepositoryStatus, GitError> {
        let output = self.checked_local(repo.repository().location(), status_spec(ignored))?;
        let reference = repo.head_reference()?;
        RepositoryStatus::parse_with_head(&output.stdout, reference.as_ref(), Some(width))
    }

    pub(super) fn remote_request(
        &mut self,
        repo: &TrustedRepository,
        request: &RemoteRequest,
    ) -> Result<TaskValue, GitError> {
        let prepared = self.prepare(repo)?;
        let width = prepared.width;
        if prepared.safety.has_lfs
            && matches!(
                request.action,
                RemoteAction::Pull(..)
                    | RemoteAction::Push { .. }
                    | RemoteAction::PushTags(..)
                    | RemoteAction::ForcePushWithLease { .. }
                    | RemoteAction::Publish { .. }
                    | RemoteAction::RebaseLocal(_)
                    | RemoteAction::CheckoutReview { .. }
                    | RemoteAction::ContinueRebase
                    | RemoteAction::ContinueRebaseOnDisk
                    | RemoteAction::SkipRebase
                    | RemoteAction::AbortRebase
                    | RemoteAction::AbortRebaseConfirmed
            )
        {
            return Err(GitError::UnsupportedRepositoryFeature(
                "Git LFS mutations and pushes are disabled to prevent pointer corruption",
            ));
        }
        let snapshot = self.remotes(repo, width)?;
        if snapshot != request.expected {
            return Err(GitError::StaleSnapshot);
        }
        if let Some(expected) = &request.status
            && self.fresh_status(repo, width, false)? != **expected
        {
            return Err(GitError::StaleSnapshot);
        }
        self.execute_remote_action(repo, width, request, &snapshot)
    }

    fn execute_remote_action(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        snapshot: &RemoteSnapshot,
    ) -> Result<TaskValue, GitError> {
        let result = match &request.action {
            RemoteAction::Fetch(names, auth) => {
                self.fetch_all(repo, request, snapshot, names, auth)?
            }
            RemoteAction::FetchTags(name, auth) | RemoteAction::PushTags(name, auth) => {
                self.transfer_tags(repo, request, selected(snapshot, name)?, auth)?
            }
            RemoteAction::DeleteRemoteBranch {
                remote,
                branch,
                auth,
            } => self.delete_remote_branch(repo, width, request, remote, branch, auth)?,
            RemoteAction::Pull(name, integration, auth) => {
                self.pull(repo, width, request, name, *integration, auth)?
            }
            RemoteAction::Push {
                remote,
                branch,
                track,
                auth,
            } => self.push(repo, width, request, remote, branch, *track, None, auth)?,
            RemoteAction::ForcePushWithLease {
                remote,
                branch,
                expected_remote_oid,
                auth,
            } => self.push(
                repo,
                width,
                request,
                remote,
                branch,
                false,
                Some(expected_remote_oid.as_str()),
                auth,
            )?,
            RemoteAction::Publish {
                remote,
                url,
                branch,
                auth,
            } => self.publish_existing(repo, width, request, remote, url, branch, auth)?,
            RemoteAction::CheckoutReview {
                endpoint,
                revision,
                branch,
                auth,
            } => self.checkout_review(repo, width, request, endpoint, revision, branch, auth)?,
            RemoteAction::RebaseLocal(branch) => self.rebase_local(repo, width, request, branch)?,
            RemoteAction::ContinueRebase | RemoteAction::AbortRebase => {
                self.recover_rebase(repo, width, request)?
            }
            RemoteAction::ContinueRebaseOnDisk
            | RemoteAction::SkipRebase
            | RemoteAction::AbortRebaseConfirmed => {
                self.recover_rebase_on_disk(repo, width, request)?
            }
            operation => {
                if snapshot.rebase
                    || navigation::incompatible(repo)?
                    || navigation::merge_source(repo, width)?.is_some()
                {
                    return Err(GitError::UnsupportedRepositoryFeature(
                        "operation in progress",
                    ));
                }
                self.edit_remote(repo, snapshot, operation)?;
                RemoteResult::new(RemoteNotice::Updated)
            }
        };
        Ok(TaskValue::RemoteResult(result))
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_existing(
        &self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        name: &str,
        url: &str,
        branch: &str,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        remote_name(name)?;
        branch_name(branch)?;
        if request.expected.current_bytes.as_deref() != Some(branch.as_bytes())
            || request
                .status
                .as_ref()
                .and_then(|status| status.branch.oid.as_ref())
                .is_none()
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::StaleSnapshot);
        }
        RemoteEndpoint::new(url)?;
        if let Some(found) = request
            .expected
            .entries
            .iter()
            .find(|remote| remote.name == name)
        {
            if found.fetch.as_deref() != Some(url) || found.push.as_deref() != Some(url) {
                return Err(GitError::DestinationExists);
            }
        } else {
            self.edit_remote(
                repo,
                &request.expected,
                &RemoteAction::Add(name.into(), url.into(), None),
            )?;
        }
        let mut updated = request.clone();
        updated.expected = self.remotes(repo, width)?;
        if selected(&updated.expected, name)?.push.as_deref() != Some(url) {
            return Err(GitError::StaleSnapshot);
        }
        self.push(repo, width, &updated, name, branch, true, None, auth)
    }

    #[allow(clippy::too_many_arguments)]
    fn checkout_review(
        &self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        url: &str,
        revision: &str,
        branch: &str,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        branch_name(branch)?;
        let expected = request.status.as_ref().ok_or(GitError::StaleSnapshot)?;
        if !expected.entries.is_empty()
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::MergeDirty);
        }
        let revision = super::object(revision.as_bytes(), width)?;
        let endpoint = RemoteEndpoint::new(url)?;
        let cwd = repo
            .repository()
            .worktree()
            .ok_or(GitError::InvalidReference)?;
        let command = GitCommandSpec::new(Builtin::Fetch).args([
            "--no-write-fetch-head",
            "--no-tags",
            "--no-prune",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
            "--refmap=",
            "--progress",
            "--",
            endpoint.as_str(),
            revision.as_str(),
        ]);
        self.transfer(cwd, command, &endpoint, auth, request, false)?;
        self.prepare(repo)?;
        if self.fresh_status(repo, width, false)? != **expected
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::StaleSnapshot);
        }
        self.require_commit(cwd, &revision, width)?;
        repo.validate_worktrees(self.control)?;
        repo.validate_reflogs(self.control)?;
        self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::Switch).args([
                "--no-overwrite-ignore",
                "--no-guess",
                "-c",
                branch,
                "--",
                revision.as_str(),
            ]),
        )
        .map_err(sanitized)?;
        Ok(RemoteResult::new(RemoteNotice::Updated))
    }

    fn edit_remote(
        &self,
        repo: &TrustedRepository,
        snapshot: &RemoteSnapshot,
        operation: &RemoteAction,
    ) -> Result<(), GitError> {
        let cwd = repo.repository().location();
        let command = match operation {
            RemoteAction::Add(name, fetch, push) => {
                remote_name(name)?;
                if snapshot.entries.iter().any(|remote| remote.name == *name) {
                    return Err(GitError::DestinationExists);
                }
                let fetch = RemoteEndpoint::new(fetch)?;
                let push = push.as_deref().map(RemoteEndpoint::new).transpose()?;
                self.checked_local(
                    cwd,
                    GitCommandSpec::new(Builtin::Remote).args(["add", "--", name, fetch.as_str()]),
                )
                .map_err(sanitized)?;
                if let Some(push) = push {
                    self.config(cwd, &format!("remote.{name}.pushurl"), Some(push.as_str()))?;
                }
                return Ok(());
            }
            RemoteAction::Edit(name, fetch, push) => {
                selected(snapshot, name)?;
                let fetch = RemoteEndpoint::new(fetch)?;
                let push = push.as_deref().map(RemoteEndpoint::new).transpose()?;
                self.config(cwd, &format!("remote.{name}.url"), Some(fetch.as_str()))?;
                self.config(
                    cwd,
                    &format!("remote.{name}.pushurl"),
                    push.as_ref().map(RemoteEndpoint::as_str),
                )?;
                return Ok(());
            }
            RemoteAction::Rename(old, name) => {
                selected(snapshot, old)?;
                remote_name(name)?;
                if snapshot.entries.iter().any(|remote| remote.name == *name) {
                    return Err(GitError::DestinationExists);
                }
                self.validate_tracking(cwd, old)?;
                self.validate_tracking_refs(repo, old)?;
                self.validate_tracking_refs(repo, name)?;
                repo.validate_reflogs(self.control)?;
                GitCommandSpec::new(Builtin::Remote).args(["rename", "--", old, name])
            }
            RemoteAction::Remove(name) => {
                selected(snapshot, name)?;
                self.validate_tracking(cwd, name)?;
                self.validate_tracking_refs(repo, name)?;
                repo.validate_reflogs(self.control)?;
                GitCommandSpec::new(Builtin::Remote).args(["remove", "--", name])
            }
            RemoteAction::Upstream(remote, branch) => {
                selected(snapshot, remote)?;
                return self.upstream(cwd, snapshot, remote, branch);
            }
            _ => return Err(GitError::InvalidArgument("remote operation")),
        };
        self.checked_local(cwd, command).map_err(sanitized)?;
        Ok(())
    }

    fn validate_tracking(&self, cwd: &Path, name: &str) -> Result<(), GitError> {
        let key = format!("remote.{name}.fetch");
        let output = self.run(
            Some(cwd),
            GitCommandSpec::new(Builtin::Config).args([
                "--local",
                "--null",
                "--get-all",
                "--",
                &key,
            ]),
            &[],
            self.limits,
        )?;
        if output.status.code() == Some(1) {
            return Ok(());
        }
        let output = checked(output, false).map_err(sanitized)?;
        let allowed = format!("refs/heads/*:refs/remotes/{name}/*");
        if records(&output.stdout)?
            .any(|value| value.strip_prefix(b"+").unwrap_or(value) != allowed.as_bytes())
        {
            return Err(GitError::UnsupportedRepositoryFeature(
                "custom remote fetch mapping",
            ));
        }
        Ok(())
    }

    fn config(&self, cwd: &Path, key: &str, value: Option<&str>) -> Result<(), GitError> {
        let command = GitCommandSpec::new(Builtin::Config).arg("--local");
        if let Some(value) = value {
            self.checked_local(cwd, command.args(["--replace-all", "--", key, value]))
                .map_err(sanitized)?;
        } else {
            let output = self.run(
                Some(cwd),
                command.args(["--unset-all", "--", key]),
                &[],
                self.limits,
            )?;
            if output.status.code() != Some(5) {
                checked(output, false).map_err(sanitized)?;
            }
        }
        Ok(())
    }

    fn config_bytes(&self, cwd: &Path, key: &[u8], value: Option<&str>) -> Result<(), GitError> {
        let key_os = path_from_bytes(key)?.into_os_string();
        let command = GitCommandSpec::new(Builtin::Config).arg("--local");
        if let Some(value) = value {
            self.checked_local(
                cwd,
                command.args(["--replace-all", "--"]).arg(key_os).arg(value),
            )
            .map_err(sanitized)?;
        } else {
            let output = self.run(
                Some(cwd),
                command.args(["--unset-all", "--"]).arg(key_os),
                &[],
                self.limits,
            )?;
            if output.status.code() != Some(5) {
                checked(output, false).map_err(sanitized)?;
            }
        }
        Ok(())
    }

    fn upstream(
        &self,
        cwd: &Path,
        snapshot: &RemoteSnapshot,
        remote: &str,
        branch: &str,
    ) -> Result<(), GitError> {
        branch_name(branch)?;
        let current = snapshot
            .current_bytes
            .as_deref()
            .ok_or(GitError::InvalidReference)?;
        let mut remote_key = Vec::with_capacity(b"branch..remote".len() + current.len());
        remote_key.extend_from_slice(b"branch.");
        remote_key.extend_from_slice(current);
        remote_key.extend_from_slice(b".remote");
        let mut merge_key = Vec::with_capacity(b"branch..merge".len() + current.len());
        merge_key.extend_from_slice(b"branch.");
        merge_key.extend_from_slice(current);
        merge_key.extend_from_slice(b".merge");
        self.config_bytes(cwd, &remote_key, Some(remote))?;
        self.config_bytes(cwd, &merge_key, Some(&format!("refs/heads/{branch}")))
    }

    fn transfer(
        &self,
        cwd: &Path,
        command: GitCommandSpec,
        endpoint: &RemoteEndpoint,
        auth: &Auth,
        request: &RemoteRequest,
        writing: bool,
    ) -> Result<Vec<u8>, GitError> {
        let network = Network::prepare(endpoint, auth, request.bridge.as_deref())?;
        let output = self.run_policy(
            Some(cwd),
            command,
            &[],
            process::ProcessLimits {
                stderr: self.limits.stderr.max(REMOTE_STDERR_MIN),
                ..self.limits
            },
            process::Policy::Network(&network, request.progress.as_ref()),
            &network.options,
        );
        match output {
            Ok(output) if output.status.success() => Ok(output.stdout),
            Ok(output) => {
                let bytes: Vec<_> = output.stderr.into_iter().chain(output.stdout).collect();
                Err(GitError::Remote(network_notice(&bytes, writing)))
            }
            Err(GitError::Cancelled | GitError::Timeout | GitError::OutputLimitExceeded(_))
                if writing =>
            {
                Err(GitError::Remote(RemoteNotice::Uncertain))
            }
            Err(error) => Err(error),
        }
    }

    fn fetch(
        &self,
        repo: &TrustedRepository,
        remote: &Remote,
        auth: &Auth,
        request: &RemoteRequest,
    ) -> Result<(), GitError> {
        let endpoint = endpoint(remote.fetch.as_deref())?;
        self.validate_tracking_refs(repo, &remote.name)?;
        let refspec = format!("+refs/heads/*:refs/remotes/{}/*", remote.name);
        let command = GitCommandSpec::new(Builtin::Fetch).args([
            "--atomic",
            "--no-write-fetch-head",
            "--no-tags",
            "--prune",
            "--no-prune-tags",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
            "--refmap=",
            "--progress",
            "--",
            endpoint.as_str(),
            &refspec,
        ]);
        self.transfer(
            repo.repository().location(),
            command,
            &endpoint,
            auth,
            request,
            false,
        )?;
        Ok(())
    }

    fn delete_remote_branch(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        name: &str,
        branch: &gitrust_core::navigation::Reference,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        remote_name(name)?;
        let location = repo.repository().location();
        let remote = selected(&request.expected, name)?;
        let endpoint = endpoint(remote.push.as_deref())?;
        let prefix = format!("refs/remotes/{name}/");
        let short = branch
            .name
            .strip_prefix(prefix.as_bytes())
            .ok_or(GitError::InvalidReference)?;
        if !branch.remote || short == b"HEAD" {
            return Err(GitError::InvalidReference);
        }
        let mut target = b"refs/heads/".to_vec();
        target.extend_from_slice(short);
        ReferenceName::new(&target)?;
        let tip = crate::RefTip {
            name: ReferenceName::new(&branch.name)?,
            id: ObjectId::new(&branch.commit)?,
        };
        let refs = self.branches(repo, width)?;
        let reviewed = navigation::tip_in(&refs, &tip)?;
        if !reviewed.remote_tracking || reviewed.symbolic {
            return Err(GitError::InvalidReference);
        }
        self.validate_tracking_refs(repo, name)?;
        repo.validate_reflogs(self.control)?;

        let mut lease = b"--force-with-lease=".to_vec();
        lease.extend_from_slice(&target);
        lease.push(b':');
        lease.extend_from_slice(tip.id.as_str().as_bytes());
        target.insert(0, b':');
        let command = GitCommandSpec::new(Builtin::Push)
            .args([
                "--porcelain",
                "--no-verify",
                "--no-follow-tags",
                "--recurse-submodules=no",
            ])
            .arg(path_from_bytes(&lease)?.into_os_string())
            .args(["--", endpoint.as_str()])
            .arg(path_from_bytes(&target)?.into_os_string());
        self.transfer(location, command, &endpoint, auth, request, true)?;

        let tracking = GitCommandSpec::new(Builtin::UpdateRef)
            .args(["--no-deref", "-d", "--"])
            .arg(path_from_bytes(tip.name.as_bytes())?.into_os_string())
            .arg(tip.id.as_str());
        let updated = self.checked_local(location, tracking).is_ok()
            || self
                .run(
                    Some(location),
                    GitCommandSpec::new(Builtin::ShowRef)
                        .args(["--verify", "--quiet", "--"])
                        .arg(path_from_bytes(tip.name.as_bytes())?.into_os_string()),
                    &[],
                    self.limits,
                )
                .is_ok_and(|out| out.status.code() == Some(1));
        Ok(RemoteResult::new(if updated {
            RemoteNotice::BranchDeleted
        } else {
            RemoteNotice::BranchDeletedRefreshRequired
        }))
    }

    fn transfer_tags(
        &self,
        repo: &TrustedRepository,
        request: &RemoteRequest,
        remote: &Remote,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        let push = matches!(request.action, RemoteAction::PushTags(..));
        let endpoint = endpoint(if push {
            remote.push.as_deref()
        } else {
            remote.fetch.as_deref()
        })?;
        self.validate_ref_namespace(repo, "refs/tags", None)?;
        if push {
            self.check_push_size(repo.repository().location(), &remote.name, "--tags", auth)?;
        }
        let command = if push {
            GitCommandSpec::new(Builtin::Push).args([
                "--atomic",
                "--porcelain",
                "--no-verify",
                "--no-follow-tags",
                "--recurse-submodules=no",
                "--progress",
            ])
        } else {
            GitCommandSpec::new(Builtin::Fetch).args([
                "--atomic",
                "--no-tags",
                "--no-prune",
                "--no-prune-tags",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--no-recurse-submodules",
                "--refmap=",
                "--progress",
            ])
        };
        self.transfer(
            repo.repository().location(),
            command.args(["--", endpoint.as_str(), "refs/tags/*:refs/tags/*"]),
            &endpoint,
            auth,
            request,
            push,
        )?;
        Ok(RemoteResult::new(if push {
            RemoteNotice::Pushed
        } else {
            RemoteNotice::Fetched
        }))
    }

    fn validate_tracking_refs(
        &self,
        repo: &TrustedRepository,
        remote: &str,
    ) -> Result<(), GitError> {
        let namespace = format!("refs/remotes/{remote}");
        self.validate_ref_namespace(repo, &namespace, Some(&format!("{namespace}/")))
    }

    pub(super) fn validate_ref_namespace(
        &self,
        repo: &TrustedRepository,
        namespace: &str,
        symbolic_prefix: Option<&str>,
    ) -> Result<(), GitError> {
        let mut pending = vec![repo.repository().identity().common_dir().join(namespace)];
        while let Some(path) = pending.pop() {
            self.control.check()?;
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(GitError::io(error)),
            };
            if meta.is_dir() {
                for entry in fs::read_dir(&path).map_err(GitError::io)? {
                    self.control.check()?;
                    pending.push(entry.map_err(GitError::io)?.path());
                }
            } else if meta.is_file() {
                if let Some(target) = bounded(&path)?.strip_prefix(b"ref: ")
                    && symbolic_prefix.is_none_or(|prefix| !target.starts_with(prefix.as_bytes()))
                {
                    return Err(GitError::security("unsafe symbolic reference"));
                }
            } else {
                return Err(GitError::security("unsafe reference file"));
            }
        }
        Ok(())
    }

    fn fetch_all(
        &self,
        repo: &TrustedRepository,
        request: &RemoteRequest,
        snapshot: &RemoteSnapshot,
        names: &[String],
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        if names.is_empty()
            || names.len() > 64
            || (names.len() > 1
                && matches!(
                    auth.credential,
                    Credential::Password { .. } | Credential::ScopedToken { .. }
                ))
        {
            return Err(GitError::InvalidArgument("remote selection"));
        }
        let urls: Vec<_> = names
            .iter()
            .map(|name| selected(snapshot, name))
            .collect::<Result<_, _>>()?;
        let mut outcome = RemoteResult::new(RemoteNotice::Fetched);
        for remote in urls {
            let ssh = endpoint(remote.fetch.as_deref()).is_ok_and(|endpoint| endpoint.is_ssh());
            let auth = if ssh {
                Auth {
                    known_hosts: auth.known_hosts.clone(),
                    identity: auth.identity.clone(),
                    ssh_interaction: auth.ssh_interaction.clone(),
                    ..Auth::default()
                }
            } else {
                Auth {
                    credential: auth.credential.clone(),
                    ca: auth.ca.clone(),
                    ..Auth::default()
                }
            };
            match self.fetch(repo, remote, &auth, request) {
                Ok(()) => outcome.fetched.push(remote.name.clone()),
                Err(error) => {
                    outcome.notice = failure(&error);
                    break;
                }
            }
        }
        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        remote: &str,
        target: &str,
        track: bool,
        force_with_lease_oid: Option<&str>,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        branch_name(target)?;
        let cwd = repo.repository().location();
        let snapshot = &request.expected;
        let remote = selected(snapshot, remote)?;
        let endpoint = endpoint(remote.push.as_deref())?;
        if navigation::incompatible(repo)? || navigation::merge_source(repo, width)?.is_some() {
            return Err(GitError::UnsupportedRepositoryFeature(
                "operation in progress",
            ));
        }
        let HeadState::Attached(reference, head) = self.head(repo, width)? else {
            return Err(GitError::InvalidReference);
        };
        if request
            .status
            .as_ref()
            .and_then(|status| status.branch.oid.as_ref())
            != Some(&head)
            || snapshot
                .current_bytes
                .as_deref()
                .is_none_or(|name| reference.as_bytes().strip_prefix(b"refs/heads/") != Some(name))
        {
            return Err(GitError::StaleSnapshot);
        }
        self.check_push_size(cwd, &remote.name, head.as_str(), auth)?;
        let refspec = format!("{}:refs/heads/{target}", head.as_str());
        let mut command = GitCommandSpec::new(Builtin::Push).args([
            "--porcelain",
            "--no-verify",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--progress",
        ]);
        if let Some(expected_oid) = force_with_lease_oid {
            let expected = super::object(expected_oid.as_bytes(), width)?;
            if snapshot.upstream_oid.as_ref() != Some(&expected) {
                return Err(GitError::StaleSnapshot);
            }
            command = command.arg(format!(
                "--force-with-lease=refs/heads/{target}:{}",
                expected.as_str()
            ));
        }
        let command = command.args(["--", endpoint.as_str(), &refspec]);
        let lines = self.transfer(cwd, command, &endpoint, auth, request, true)?;
        if track
            && (self.prepare(repo).is_err()
                || self.head(repo, width).ok() != Some(HeadState::Attached(reference, head))
                || self.upstream(cwd, snapshot, &remote.name, target).is_err())
        {
            return Ok(RemoteResult::new(RemoteNotice::PushedWithoutTracking));
        }
        Ok(RemoteResult::new(
            if lines
                .split(|&byte| byte == b'\n')
                .any(|line| line.starts_with(b"=\t"))
            {
                RemoteNotice::UpToDate
            } else {
                RemoteNotice::Pushed
            },
        ))
    }

    fn check_push_size(
        &self,
        cwd: &Path,
        remote: &str,
        source: &str,
        auth: &Auth,
    ) -> Result<(), GitError> {
        if auth.allow_large_objects {
            return Ok(());
        }
        remote_name(remote)?;
        let tracking = format!("--remotes={remote}");
        let command = GitCommandSpec::new(Builtin::RevList).args([
            "--objects",
            "--no-object-names",
            source,
            "--not",
            &tracking,
            "--",
        ]);
        let objects = self.checked_local(cwd, command)?;
        self.check_object_sizes(cwd, &objects.stdout)
    }

    fn pull(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        name: &str,
        integration: Integration,
        auth: &Auth,
    ) -> Result<RemoteResult, GitError> {
        repo.repository()
            .worktree()
            .ok_or(GitError::InvalidReference)?;
        let prior = request.status.as_ref().ok_or(GitError::StaleSnapshot)?;
        let snapshot = &request.expected;
        if snapshot.rebase
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::UnsupportedRepositoryFeature(
                "operation in progress",
            ));
        }
        let (_, branch) = snapshot
            .upstream
            .as_ref()
            .filter(|(remote, _)| remote == name)
            .ok_or(GitError::Remote(RemoteNotice::NoUpstream))?;
        if !prior.entries.is_empty() {
            return Err(GitError::MergeDirty);
        }
        let HeadState::Attached(reference, head) = self.head(repo, width)? else {
            return Err(GitError::InvalidReference);
        };
        let remote = selected(snapshot, name)?;
        self.fetch(repo, remote, auth, request)?;
        let mut result = self
            .integrate_fetched(
                repo,
                width,
                request,
                (name, branch),
                integration,
                (reference, head),
            )
            .unwrap_or_else(|error| RemoteResult::new(failure(&error)));
        result.fetched.push(name.to_owned());
        Ok(result)
    }

    fn integrate_fetched(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        upstream: (&str, &str),
        integration: Integration,
        (reference, head): (ReferenceName, ObjectId),
    ) -> Result<RemoteResult, GitError> {
        let (name, branch) = upstream;
        let cwd = repo.repository().location();
        self.prepare(repo)?;
        let prior = request.status.as_ref().ok_or(GitError::StaleSnapshot)?;
        let current = self.remotes(repo, width)?;
        let after = self.fresh_status(repo, width, false)?;
        if prior.entries != after.entries
            || self.head(repo, width)? != HeadState::Attached(reference, head.clone())
            || current.upstream != request.expected.upstream
            || current.entries != request.expected.entries
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::StaleSnapshot);
        }
        let branch = format!("refs/remotes/{name}/{branch}");
        let output = self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::RevParse).args([
                "--verify",
                "--end-of-options",
                &format!("{branch}^{{commit}}"),
            ]),
        )?;
        let tip = super::object(strip_line_end(&output.stdout)?, width)?;
        let (draft, _) = self.draft(repo, width, false)?;
        let merge_first = integration != Integration::Rebase
            || self.ancestor(cwd, &head, &tip)?
            || self.ancestor(cwd, &tip, &head)?;
        if merge_first {
            let merge = self.merge_object(
                repo,
                width,
                &head,
                &tip,
                &after,
                &draft.author,
                if integration == Integration::FastForward {
                    navigation::MergeMode::FastForward
                } else {
                    navigation::MergeMode::Standard
                },
            )?;
            let mut result = RemoteResult::new(match merge.outcome {
                NavigationOutcome::MergePending => RemoteNotice::MergePending,
                NavigationOutcome::Integrated => RemoteNotice::UpToDate,
                _ => RemoteNotice::Integrated,
            });
            result.merge = merge.abort;
            Ok(result)
        } else {
            self.rebase_start(repo, width, &head, &tip, &draft.author)
        }
    }

    fn rebase_local(
        &mut self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
        branch: &gitrust_core::navigation::Reference,
    ) -> Result<RemoteResult, GitError> {
        let status = request.status.as_ref().ok_or(GitError::StaleSnapshot)?;
        let head = status.branch.oid.as_ref().ok_or(GitError::StaleSnapshot)?;
        if !status.entries.is_empty()
            || navigation::incompatible(repo)?
            || navigation::merge_source(repo, width)?.is_some()
        {
            return Err(GitError::MergeDirty);
        }
        repo.validate_worktrees(self.control)?;
        repo.validate_reflogs(self.control)?;
        let refs = self.branches(repo, width)?;
        if !matches!(&refs.head, HeadState::Attached(_, id) if id == head) {
            return Err(GitError::StaleSnapshot);
        }
        let target = crate::RefTip {
            name: ReferenceName::full(&branch.name)?,
            id: super::object(branch.commit.as_bytes(), width)?,
        };
        let branch = navigation::local_tip(&refs, &target)?;
        if branch.current {
            return Err(GitError::InvalidReference);
        }
        let (draft, _) = self.draft(repo, width, false)?;
        self.rebase_start(repo, width, head, &branch.id, &draft.author)
    }

    fn rebase_start(
        &self,
        repo: &TrustedRepository,
        width: usize,
        head: &ObjectId,
        tip: &ObjectId,
        author: &CommitAuthor,
    ) -> Result<RemoteResult, GitError> {
        let cwd = repo.repository().location();
        let range = format!("{}..{}", tip.as_str(), head.as_str());
        let merges = self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::RevList).args([
                "--max-count=1",
                "--min-parents=2",
                "--end-of-options",
                &range,
                "--",
            ]),
        )?;
        if !merges.stdout.is_empty() {
            return Err(GitError::UnsupportedRepositoryFeature(
                "rebase needs a clean worktree and linear commits",
            ));
        }
        if !self.fresh_status(repo, width, false)?.entries.is_empty()
            || self.tree_additions_collide_with_worktree(repo, head, tip)?
        {
            return Err(GitError::MergeDirty);
        }
        let rewritten = self.checked_local(
            cwd,
            GitCommandSpec::new(Builtin::RevList).args(["--end-of-options", &range, "--"]),
        )?;
        let ids = super::terminated_lines(&rewritten.stdout)?
            .map(|id| super::object(id, width))
            .collect::<Result<Vec<_>, _>>()?;
        for chunk in ids.chunks(500) {
            let mut input = Vec::with_capacity(chunk.len() * (width + 1));
            for id in chunk {
                input.extend_from_slice(id.as_str().as_bytes());
                input.push(b'\n');
            }
            let output = self.run(
                Some(cwd),
                GitCommandSpec::new(Builtin::CatFile).arg("--batch"),
                &input,
                self.limits,
            )?;
            let output = checked(output, false)?;
            for commit in crate::history::commits(&output.stdout, chunk.to_vec())? {
                if commit.signing.is_some() {
                    return Err(GitError::Remote(RemoteNotice::SignedRebase));
                }
            }
        }
        let command = GitCommandSpec::new(Builtin::Rebase).args([
            "--merge",
            "--no-autostash",
            "--no-update-refs",
            "--no-rebase-merges",
            "--no-fork-point",
            "--reapply-cherry-picks",
            "--empty=keep",
            "--",
            tip.as_str(),
        ]);
        self.rebase_command(repo, width, command, author, None)
    }

    pub(super) fn tree_additions_collide_with_worktree(
        &self,
        repo: &TrustedRepository,
        head: &ObjectId,
        tip: &ObjectId,
    ) -> Result<bool, GitError> {
        let Some(worktree) = repo.repository().worktree() else {
            return Ok(false);
        };
        let output = self.checked_local(
            worktree,
            GitCommandSpec::new(Builtin::Diff).args([
                "--name-only",
                "--diff-filter=AR",
                "-z",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-relative",
                "--ignore-submodules=all",
                head.as_str(),
                tip.as_str(),
                "--",
            ]),
        )?;
        for raw_path in records(&output.stdout)? {
            if raw_path.is_empty() {
                continue;
            }
            let relative = crate::RepoPath::new(path_from_bytes(raw_path)?)?;
            let candidate = worktree.join(relative.as_path());
            match fs::symlink_metadata(&candidate) {
                Ok(_) => return Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::io(error)),
            }
        }
        Ok(false)
    }

    fn recover_rebase(
        &self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
    ) -> Result<RemoteResult, GitError> {
        let expected = request.rebase.as_ref().ok_or(GitError::StaleSnapshot)?;
        let proof = self.rebase_proof(repo, width)?;
        if proof.repository != expected.repository
            || proof.original != expected.original
            || proof.branch != expected.branch
            || proof.onto != expected.onto
            || proof.instructions != expected.instructions
        {
            return Err(GitError::StaleSnapshot);
        }
        let abort = matches!(request.action, RemoteAction::AbortRebase);
        if abort && (proof.files.is_none() || proof != **expected) {
            return Err(GitError::StaleSnapshot);
        }
        if !abort
            && proof
                .status
                .entries
                .iter()
                .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
        {
            return Err(GitError::MergeDirty);
        }
        let command =
            GitCommandSpec::new(Builtin::Rebase).arg(if abort { "--abort" } else { "--continue" });
        let (draft, _) = self.draft(repo, width, false)?;
        self.rebase_command(
            repo,
            width,
            command,
            &draft.author,
            Some(if abort {
                RemoteNotice::RebaseAborted
            } else {
                RemoteNotice::Integrated
            }),
        )
    }

    fn recover_rebase_on_disk(
        &self,
        repo: &TrustedRepository,
        width: usize,
        request: &RemoteRequest,
    ) -> Result<RemoteResult, GitError> {
        let Some(rebase_dir) = rebase_path(repo)? else {
            return Err(GitError::StaleSnapshot);
        };
        repo.validate_rebase_metadata(self.control)?;
        let (flag, success) = match request.action {
            RemoteAction::ContinueRebaseOnDisk => ("--continue", RemoteNotice::Integrated),
            RemoteAction::SkipRebase => ("--skip", RemoteNotice::Integrated),
            RemoteAction::AbortRebaseConfirmed => ("--abort", RemoteNotice::RebaseAborted),
            _ => return Err(GitError::InvalidArgument("rebase recovery action")),
        };
        if flag != "--abort" {
            if rebase_dir.file_name().is_some_and(|n| n == "rebase-merge") {
                validate_rebase_merge_instructions(&rebase_dir, width)?;
            }
            if flag == "--continue" {
                let current = self.fresh_status(repo, width, false)?;
                if current
                    .entries
                    .iter()
                    .any(|entry| matches!(entry.kind, crate::EntryKind::Unmerged { .. }))
                {
                    return Err(GitError::MergeDirty);
                }
            }
        }
        let (draft, _) = self.draft(repo, width, false)?;
        self.rebase_command(
            repo,
            width,
            GitCommandSpec::new(Builtin::Rebase).arg(flag),
            &draft.author,
            Some(success),
        )
    }

    fn rebase_command(
        &self,
        repo: &TrustedRepository,
        width: usize,
        command: GitCommandSpec,
        author: &CommitAuthor,
        success: Option<RemoteNotice>,
    ) -> Result<RemoteResult, GitError> {
        let identity = write::identity(author, None)?;
        let output = self.run_policy(
            Some(repo.repository().location()),
            command,
            &[],
            self.limits,
            process::Policy::Author(&identity, process::SigningEnv::None),
            &[
                "-c".into(),
                "core.editor=true".into(),
                "-c".into(),
                "maintenance.auto=false".into(),
                "-c".into(),
                "rerere.enabled=false".into(),
                "-c".into(),
                "commit.gpgSign=false".into(),
            ],
        )?;
        if !output.status.success() && rebase_path(repo)?.is_some() {
            let mut result = RemoteResult::new(RemoteNotice::RebasePending);
            result.rebase = self.rebase_proof(repo, width).ok().map(Arc::new);
            return Ok(result);
        }
        checked(output, false)?;
        Ok(RemoteResult::new(
            success.unwrap_or(RemoteNotice::Integrated),
        ))
    }

    fn rebase_proof(
        &self,
        repo: &TrustedRepository,
        width: usize,
    ) -> Result<RebaseProof, GitError> {
        let path = rebase_path(repo)?.ok_or(GitError::StaleSnapshot)?;
        repo.validate_rebase_metadata(self.control)?;
        for file in [
            "autostash",
            "update-refs",
            "strategy",
            "strategy_opts",
            "gpg_sign_opt",
            "signoff",
            "refs-to-delete",
        ] {
            match fs::symlink_metadata(path.join(file)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(GitError::io(error)),
                Ok(_) => return Err(GitError::StaleSnapshot),
            }
        }
        let instructions = [
            bounded(&path.join("git-rebase-todo"))?,
            bounded(&path.join("done"))?,
        ];
        for bytes in &instructions {
            for line in bytes.split(|&byte| byte == b'\n') {
                if line.is_empty() || line.starts_with(b"#") {
                    continue;
                }
                let Some(id) = line
                    .strip_prefix(b"pick ")
                    .and_then(|line| line.split(|&byte| byte == b' ').next())
                else {
                    return Err(GitError::UnsupportedRepositoryFeature(
                        "rebase contains non-pick instructions",
                    ));
                };
                if id.len() < 4 || id.len() > width || !id.iter().all(u8::is_ascii_hexdigit) {
                    return Err(GitError::StaleSnapshot);
                }
            }
        }
        let original = bounded(&path.join("orig-head"))?;
        let branch = bounded(&path.join("head-name"))?;
        let onto = bounded(&path.join("onto"))?;
        super::object(strip_line_end(&original)?, width)?;
        super::object(strip_line_end(&onto)?, width)?;
        let reference = strip_line_end(&branch)?;
        if !reference.starts_with(b"refs/heads/") {
            return Err(GitError::InvalidReference);
        }
        ReferenceName::new(reference)?;
        let status = self.fresh_status(repo, width, false)?;
        let files = self.worktree_bytes(repo, &status).ok();
        Ok(RebaseProof {
            repository: repo.repository().clone(),
            original,
            branch,
            onto,
            instructions,
            status,
            files,
        })
    }
}

fn bounded(path: &Path) -> Result<Vec<u8>, GitError> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(GitError::io)?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(GitError::io)?;
    if bytes.len() > 1_048_576 {
        return Err(GitError::ParsedLimitExceeded("rebase metadata"));
    }
    Ok(bytes)
}

fn validate_rebase_merge_instructions(path: &Path, width: usize) -> Result<(), GitError> {
    for file in ["git-rebase-todo", "done"] {
        let entry = path.join(file);
        if matches!(fs::symlink_metadata(&entry), Err(err) if err.kind() == io::ErrorKind::NotFound)
        {
            continue;
        }
        let bytes = bounded(&entry)?;
        for line in bytes.split(|&byte| byte == b'\n') {
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            let Some(id) = line
                .strip_prefix(b"pick ")
                .and_then(|line| line.split(|&byte| byte == b' ').next())
            else {
                return Err(GitError::UnsupportedRepositoryFeature(
                    "rebase contains non-pick instructions",
                ));
            };
            if id.len() < 4 || id.len() > width || !id.iter().all(u8::is_ascii_hexdigit) {
                return Err(GitError::StaleSnapshot);
            }
        }
    }
    Ok(())
}

fn rebase_path(repo: &TrustedRepository) -> Result<Option<PathBuf>, GitError> {
    for name in ["rebase-merge", "rebase-apply"] {
        let path = repo.repository().git_dir().join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => return Ok(Some(path)),
            Ok(_) => return Err(GitError::security("redirected rebase metadata")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(GitError::io(error)),
        }
    }
    Ok(None)
}

fn single_url(values: &[Option<RemoteEndpoint>]) -> Option<String> {
    if let [Some(endpoint)] = values {
        Some(endpoint.as_str().to_owned())
    } else {
        None
    }
}

fn endpoint(value: Option<&str>) -> Result<RemoteEndpoint, GitError> {
    RemoteEndpoint::new(value.ok_or(GitError::InvalidArgument("remote endpoint"))?)
}

fn selected<'a>(snapshot: &'a RemoteSnapshot, name: &str) -> Result<&'a Remote, GitError> {
    remote_name(name)?;
    snapshot
        .entries
        .iter()
        .find(|entry| entry.name == name)
        .ok_or(GitError::StaleSnapshot)
}

fn remote_name(name: &str) -> Result<(), GitError> {
    if name.is_empty()
        || name.len() > 64
        || !name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err(GitError::InvalidReference);
    }
    ReferenceName::new(format!("refs/remotes/{name}/branch"))?;
    Ok(())
}

fn branch_name(name: &str) -> Result<(), GitError> {
    if name.len() > 255 || matches!(name, "HEAD" | "@") || name.starts_with('-') {
        return Err(GitError::InvalidReference);
    }
    ReferenceName::new(format!("refs/heads/{name}"))?;
    Ok(())
}

fn failure(error: &GitError) -> RemoteNotice {
    match error {
        GitError::Remote(notice) => *notice,
        GitError::Cancelled => RemoteNotice::Cancelled,
        GitError::Timeout => RemoteNotice::Timeout,
        GitError::StaleSnapshot => RemoteNotice::Stale,
        GitError::InvalidArgument(_) | GitError::InvalidReference => RemoteNotice::Invalid,
        GitError::MergeDirty => RemoteNotice::Dirty,
        _ => RemoteNotice::Failed,
    }
}

fn sanitized(error: GitError) -> GitError {
    if matches!(error, GitError::CommandFailed(_)) {
        GitError::Remote(RemoteNotice::Failed)
    } else {
        error
    }
}
