//! Transport choices and remote workspace state.
#![allow(missing_docs)]

use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use crate::secrets::SecretString;

#[derive(Clone, Default)]
pub enum Credential {
    #[default]
    Anonymous,
    MemoryCache,
    SecretService,
    LinkedAccount,
    ScopedToken {
        method: crate::github::AuthMethod,
        endpoint: String,
        secret: SecretString,
    },
    Password {
        user: String,
        secret: SecretString,
    },
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential(<private>)")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SshPromptKind {
    HostKey { fingerprint: String },
    Passphrase,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SshPrompt {
    pub id: u64,
    pub host: String,
    pub kind: SshPromptKind,
}

type AskSsh = dyn Fn(String, SshPromptKind, &AtomicBool) -> Option<SecretString> + Send + Sync;

#[derive(Clone)]
pub struct SshInteraction(Arc<AskSsh>);

impl SshInteraction {
    pub fn new(
        ask: impl Fn(String, SshPromptKind, &AtomicBool) -> Option<SecretString> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(ask))
    }

    pub fn ask(
        &self,
        host: String,
        kind: SshPromptKind,
        stopped: &AtomicBool,
    ) -> Option<SecretString> {
        (self.0)(host, kind, stopped)
    }
}

impl fmt::Debug for SshInteraction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SshInteraction(<private>)")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Auth {
    pub credential: Credential,
    pub ca: Option<PathBuf>,
    pub known_hosts: Option<PathBuf>,
    pub identity: Option<PathBuf>,
    pub ssh_interaction: Option<SshInteraction>,
    /// Explicit approval to push oversized Git blobs.
    pub allow_large_objects: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Remote {
    pub name: String,
    /// Endpoints rejected by the transport policy are never returned here.
    pub fetch: Option<String>,
    pub push: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Integration {
    #[default]
    FastForward,
    Merge,
    Rebase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteNotice {
    Updated,
    Fetched,
    Pushed,
    PushedWithoutTracking,
    BranchDeleted,
    LargeObject,
    BranchDeletedRefreshRequired,
    UpToDate,
    Integrated,
    MergePending,
    RebasePending,
    RebaseAborted,
    NoUpstream,
    Diverged,
    Dirty,
    SignedRebase,
    Authentication,
    Reconnect,
    SsoRequired,
    Agent,
    HostKey,
    ChangedHostKey,
    Certificate,
    Offline,
    NonFastForward,
    Rejected,
    Invalid,
    Stale,
    Uncertain,
    Cancelled,
    Timeout,
    Failed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RemotesView {
    pub version: u64,
    pub entries: Arc<[Remote]>,
    pub upstream: Option<(String, String)>,
    pub upstream_oid: Option<String>,
    pub current: Option<String>,
    pub ahead_behind: Option<(u64, u64)>,
    pub worktree_dirty: bool,
    pub preference: Integration,
    pub last_fetch: Arc<[(String, u64)]>,
    pub busy: bool,
    pub notice: Option<RemoteNotice>,
    pub rebase: RebaseState,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RebaseState {
    #[default]
    None,
    Recoverable,
    Unverified,
}

impl RebaseState {
    #[must_use]
    pub const fn in_progress(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Debug)]
pub struct RemoteIntent {
    pub version: u64,
    pub action: RemoteAction,
}

#[derive(Clone)]
pub enum RemoteAction {
    Add(String, String, Option<String>),
    Edit(String, String, Option<String>),
    Rename(String, String),
    Remove(String),
    Upstream(String, String),
    Fetch(Vec<String>, Auth),
    FetchTags(String, Auth),
    PushTags(String, Auth),
    DeleteRemoteBranch {
        remote: String,
        branch: crate::navigation::Reference,
        auth: Auth,
    },
    Pull(String, Integration, Auth),
    Push {
        remote: String,
        branch: String,
        track: bool,
        auth: Auth,
    },
    ForcePushWithLease {
        remote: String,
        branch: String,
        expected_remote_oid: String,
        auth: Auth,
    },
    Publish {
        remote: String,
        url: String,
        branch: String,
        auth: Auth,
    },
    CheckoutReview {
        endpoint: String,
        revision: String,
        branch: String,
        auth: Auth,
    },
    RebaseLocal(crate::navigation::Reference),
    ContinueRebase,
    ContinueRebaseOnDisk,
    SkipRebase,
    AbortRebase,
    AbortRebaseConfirmed,
}

impl RemoteAction {
    pub fn auth_mut(&mut self) -> Option<&mut Auth> {
        match self {
            Self::Fetch(_, auth)
            | Self::FetchTags(_, auth)
            | Self::PushTags(_, auth)
            | Self::Pull(_, _, auth)
            | Self::DeleteRemoteBranch { auth, .. }
            | Self::Push { auth, .. }
            | Self::ForcePushWithLease { auth, .. }
            | Self::Publish { auth, .. }
            | Self::CheckoutReview { auth, .. } => Some(auth),
            _ => None,
        }
    }
}

impl fmt::Debug for RemoteAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemoteAction(<private configuration>)")
    }
}
