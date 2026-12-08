#[path = "workspace_changes.rs"]
mod changes;
#[path = "workspace_navigation.rs"]
mod navigation;
#[path = "workspace_remotes.rs"]
mod remotes;

#[path = "workspace_github.rs"]
mod github;
pub(crate) use github::launch_browser;

use std::{
    collections::{BTreeMap, VecDeque},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, Sender, TrySendError, after, bounded, never, select};
use gitrust_core::workspaces::{
    Activity, ChangeCounts, Checkout, DesktopTool, Preferences, ProvisionKind, RepositoryAction,
    RepositoryView, TransferProgress, Workspace, WorkspaceIssue,
};
use gitrust_git::{
    CloneRepository, CreateRepository, EngineOptions, EntryKind, FileChange, GitEngine, GitError,
    GitExecutable, GitTask, GitTaskId, HeadState, Inspection, RepositoryCandidate, RepositoryInfo,
    RepositoryStatus, Request, TaskValue, TrustedRepository,
};
use gitrust_storage::Store;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

#[derive(Default)]
pub(crate) struct ViewUpdate {
    pub(crate) view: Option<RepositoryView>,
    pub(crate) preferences: Option<Preferences>,
    pub(crate) directory: Option<PathBuf>,
}

pub(crate) struct Workspaces {
    commands: Option<Sender<RepositoryAction>>,
    updates: Arc<Mutex<ViewUpdate>>,
    worker: Option<JoinHandle<()>>,
}

impl Workspaces {
    pub(crate) fn start(ctx: &egui::Context, oauth: Option<crate::browser_oauth::Inbox>) -> Self {
        Self::start_with_oauth(ctx, || Store::discover().ok(), oauth)
    }

    #[cfg(test)]
    fn start_with(
        ctx: &egui::Context,
        profile: impl FnOnce() -> Option<Store> + Send + 'static,
    ) -> Self {
        Self::start_with_oauth(ctx, profile, None)
    }

    fn start_with_oauth(
        ctx: &egui::Context,
        profile: impl FnOnce() -> Option<Store> + Send + 'static,
        oauth: Option<crate::browser_oauth::Inbox>,
    ) -> Self {
        let (commands, incoming) = bounded(32);
        let updates = Arc::new(Mutex::new(ViewUpdate::default()));
        let mailbox = updates.clone();
        let mut worker = None;
        let wake = ctx.clone();
        if let Ok(thread) = thread::Builder::new()
            .name("gitrust-workspaces".into())
            .spawn(move || Coordinator::run(&incoming, profile(), mailbox, wake, oauth))
        {
            worker = Some(thread);
        } else if let Ok(mut update) = updates.lock() {
            update.view = Some(RepositoryView {
                activity: Activity::Idle,
                issue: Some(WorkspaceIssue::OperationFailed),
                ..RepositoryView::default()
            });
        }
        Self {
            commands: Some(commands),
            updates,
            worker,
        }
    }

    pub(crate) fn send(&self, action: RepositoryAction) {
        if let Some(commands) = &self.commands {
            let _ = commands.try_send(action);
        }
    }

    pub(crate) fn take_update(&self) -> Option<ViewUpdate> {
        self.updates
            .try_lock()
            .ok()
            .map(|mut view| std::mem::take(&mut *view))
    }
}

impl Drop for Workspaces {
    fn drop(&mut self) {
        drop(self.commands.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) enum WorkerEvent {
    GithubCode(gitrust_core::github::DevicePrompt),
    GithubBrowser(gitrust_core::github::BrowserState, Option<String>),
    Github(Box<crate::github_actor::Message>),
    GithubDisconnected,
    Folder(std::io::Result<Option<PathBuf>>, bool),
    Reveal(std::io::Result<()>),
    Progress(u64, TransferProgress),
    SshPrompt(u64, gitrust_core::remotes::SshPrompt, SshAnswer),
}

enum Operation {
    Identify(PathBuf),
    Inspect {
        trust: TrustedRepository,
        refresh: bool,
    },
    Provision(ProvisionKind),
    ChangesRead,
    ChangesWrite(TrustedRepository),
    Identity(gitrust_core::workspaces::IdentityScope, bool),
    NavigationRead(navigation::Read),
    NavigationWrite(TrustedRepository),
    RemoteWrite(TrustedRepository),
}

struct Pending {
    task: GitTask,
    operation: Operation,
}

struct RevealWorker {
    sender: Sender<PathBuf>,
    cancel: Sender<()>,
    worker: JoinHandle<()>,
}

impl RevealWorker {
    fn start(
        events: Sender<WorkerEvent>,
        open: impl Fn(&Path, &Receiver<()>) -> std::io::Result<()> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, incoming) = bounded::<PathBuf>(4);
        let (cancel, cancelled) = bounded(0);
        let worker = thread::Builder::new()
            .name("gitrust-reveal".into())
            .spawn(move || {
                while let Ok(path) = incoming.recv() {
                    if events
                        .send(WorkerEvent::Reveal(open(&path, &cancelled)))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            sender,
            cancel,
            worker,
        })
    }

    fn shutdown(self) {
        drop(self.cancel);
        drop(self.sender);
        let _ = self.worker.join();
    }
}

#[derive(Default)]
struct TrackedView {
    state: RepositoryView,
    dirty: bool,
}

impl Deref for TrackedView {
    type Target = RepositoryView;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl DerefMut for TrackedView {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.dirty = true;
        &mut self.state
    }
}

#[derive(Default)]
struct TrustedRepositories(VecDeque<(PathBuf, TrustedRepository)>);

impl TrustedRepositories {
    const CAPACITY: usize = 64;

    fn get(&mut self, path: &Path) -> Option<&TrustedRepository> {
        let index = self.0.iter().position(|(stored, _)| stored == path)?;
        let entry = self.0.remove(index)?;
        self.0.push_back(entry);
        self.0.back().map(|(_, repository)| repository)
    }

    fn insert(&mut self, path: PathBuf, repository: TrustedRepository) {
        self.remove(&path);
        if self.0.len() == Self::CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back((path, repository));
    }

    fn remove(&mut self, path: &Path) {
        self.0.retain(|(stored, _)| stored != path);
    }
}

#[derive(Default)]
struct Debounce(Option<(Instant, Instant)>);

impl Debounce {
    fn record(&mut self, now: Instant) {
        let first = self.0.map_or(now, |(first, _)| first);
        let deadline = (now + Duration::from_millis(300)).min(first + Duration::from_secs(2));
        self.0 = Some((first, deadline));
    }

    fn timer(&self, ready: bool) -> Receiver<Instant> {
        if let Some((_, deadline)) = self.0.filter(|_| ready) {
            after(deadline.saturating_duration_since(Instant::now()))
        } else {
            never()
        }
    }
}

#[derive(Default)]
struct AutoFetch {
    minutes: u16,
    focused: bool,
    next: Option<Instant>,
    running: bool,
}

impl AutoFetch {
    fn schedule(&mut self, now: Instant) {
        self.next = (self.focused && self.minutes != 0)
            .then(|| now + Duration::from_secs(60 * u64::from(self.minutes)));
    }

    fn timer(&self, ready: bool) -> Receiver<Instant> {
        self.next.filter(|_| ready).map_or_else(never, |next| {
            after(next.saturating_duration_since(Instant::now()))
        })
    }
}

type SshAnswer = mpsc::SyncSender<Option<gitrust_core::secrets::SecretString>>;

struct Coordinator {
    engine: Option<GitEngine>,
    store: Option<Store>,
    view: TrackedView,
    candidate: Option<RepositoryCandidate>,
    ownership_candidate: Option<TrustedRepository>,
    changes: changes::ChangesState,
    navigation: navigation::State,
    remotes: remotes::State,
    github: github::State,
    approvals: BTreeMap<PathBuf, Vec<u8>>,
    trusted: TrustedRepositories,
    pending: Option<Pending>,
    events: Sender<WorkerEvent>,
    complete: Sender<GitTaskId>,
    watched: Option<RecommendedWatcher>,
    watch_epoch: u64,
    watch_events: Sender<(u64, bool)>,
    debounce: Debounce,
    unfocused_since: Option<Instant>,
    auto_fetch: AutoFetch,
    operation_epoch: u64,
    ssh_answer: Option<SshAnswer>,
    ssh_sequence: Arc<AtomicU64>,
    dialog: Option<(Sender<()>, JoinHandle<()>)>,
    reveal_worker: Option<RevealWorker>,
    mailbox: Arc<Mutex<ViewUpdate>>,
    wake: egui::Context,
}

impl Coordinator {
    fn new(
        store: Option<Store>,
        mailbox: Arc<Mutex<ViewUpdate>>,
        wake: egui::Context,
        events: Sender<WorkerEvent>,
        watch_events: Sender<(u64, bool)>,
        complete: Sender<GitTaskId>,
    ) -> Self {
        Self {
            engine: None,
            store,
            view: TrackedView::default(),
            candidate: None,
            ownership_candidate: None,
            changes: changes::ChangesState::default(),
            navigation: navigation::State::default(),
            remotes: remotes::State::default(),
            github: github::State::default(),
            approvals: BTreeMap::new(),
            trusted: TrustedRepositories::default(),
            pending: None,
            events,
            complete,
            watched: None,
            watch_epoch: 0,
            watch_events,
            debounce: Debounce::default(),
            unfocused_since: None,
            auto_fetch: AutoFetch::default(),
            operation_epoch: 0,
            ssh_answer: None,
            ssh_sequence: Arc::new(AtomicU64::new(0)),
            dialog: None,
            reveal_worker: None,
            mailbox,
            wake,
        }
    }

    fn run(
        commands: &Receiver<RepositoryAction>,
        store: Option<Store>,
        mailbox: Arc<Mutex<ViewUpdate>>,
        wake: egui::Context,
        oauth: Option<crate::browser_oauth::Inbox>,
    ) {
        let (events, replies) = bounded(32);
        let (watch_events, changes) = bounded(64);
        let (complete, completions) = bounded(1);
        let mut service = Self::new(store, mailbox, wake, events, watch_events, complete);
        let preferences = service.load_profile();
        service.auto_fetch.minutes = preferences.auto_fetch_minutes;
        let integrations = service
            .store
            .as_ref()
            .map(Store::load_integrations)
            .transpose();
        match integrations {
            Ok(value) => service.set_integrations(value.unwrap_or_default()),
            Err(_) => service.view.storage_issue = true,
        }
        service.discover_git();
        service.initialize_github(oauth);
        service.initialize_welcome();
        if service.view.git_available
            && let Some(path) = service.view.recent.last.clone()
        {
            service.view.offer_welcome = false;
            service.open(path);
        }
        service.publish(Some(preferences), None);
        loop {
            let ready = service.pending.is_none()
                && service.candidate.is_none()
                && service.ownership_candidate.is_none();
            let timer = service.debounce.timer(ready);
            let fetch = service.auto_fetch.timer(
                ready
                    && service.view.activity == Activity::Idle
                    && service.view.active.is_some()
                    && !service.view.github.busy,
            );
            let directory = select! {
                recv(commands) -> action => {
                    let Ok(action) = action else { break; };
                    service.on_action(action);
                    None
                }
                recv(replies) -> event => event.ok().and_then(|event| service.on_reply(event)),
                recv(completions) -> _ => { service.complete(); None }
                recv(changes) -> event => { if let Ok(event) = event { service.on_watch(event); } None }
                recv(timer) -> _ => { service.debounce.0 = None; service.refresh(); None }
                recv(fetch) -> _ => { service.background_fetch(); None }
            };
            if service.auto_fetch.running
                && !service.view.github.busy
                && !matches!(
                    service.pending.as_ref().map(|job| &job.operation),
                    Some(Operation::RemoteWrite(_))
                )
            {
                service.auto_fetch.running = false;
            }
            if service.view.dirty || directory.is_some() {
                service.publish(None, directory);
            }
        }
        drop(replies);
        service.shutdown_github();
        if let Some(worker) = service.reveal_worker.take() {
            worker.shutdown();
        }
        service.join_dialog();
        service.watched.take();
        service.invalidate();
        if let Some(engine) = service.engine.take() {
            engine.shutdown();
        }
    }

    fn publish(&mut self, preferences: Option<Preferences>, directory: Option<PathBuf>) {
        if let Ok(mut update) = self.mailbox.lock() {
            update.view = Some(self.view.state.clone());
            self.view.dirty = false;
            if preferences.is_some() {
                update.preferences = preferences;
            }
            if directory.is_some() {
                update.directory = directory;
            }
        }
        self.wake.request_repaint();
    }

    fn load_profile(&mut self) -> Preferences {
        if let Some(store) = &self.store {
            match store.load_recent() {
                Ok(recent) => self.view.recent = recent,
                Err(_) => self.view.storage_issue = true,
            }
            match store.load_workspace_approvals() {
                Ok(approvals) => self.approvals = approvals,
                Err(_) => self.view.storage_issue = true,
            }
            if let Ok(prefs) = store.load_preferences() {
                return prefs;
            }
        }
        self.view.storage_issue = true;
        Preferences::default()
    }

    fn discover_git(&mut self) {
        self.engine = GitExecutable::discover()
            .and_then(|exe| {
                GitEngine::new(
                    exe,
                    EngineOptions {
                        timeout: Duration::from_secs(300),
                        ..EngineOptions::default()
                    },
                )
            })
            .ok();
        self.view.git_available = self.engine.is_some();
        self.view.issue = self
            .engine
            .is_none()
            .then_some(WorkspaceIssue::GitUnavailable);
        self.view.issue_detail = None;
        self.view.activity = Activity::Idle;
    }

    fn invalidate(&mut self) {
        self.clear_ssh_prompt();
        self.ownership_candidate = None;
        self.view.ownership_path = None;
        self.operation_epoch = self.operation_epoch.wrapping_add(1);
        if let Some(pending) = self.pending.take() {
            pending.task.cancel();
        }
        if let Some(view) = &mut self.view.changes {
            view.busy = false;
        }
        if let Some(view) = &mut self.view.navigation {
            view.busy = false;
        }
        if let Some(view) = &mut self.view.remotes {
            view.busy = false;
        }
        self.candidate = None;
        self.view.candidate = None;
        self.view.progress = None;
        self.view.destination = None;
        self.view.provisioned = None;
    }

    fn start(&mut self, request: Request, operation: Operation, phase: Activity) {
        self.invalidate();
        let result = self
            .engine
            .as_ref()
            .ok_or(GitError::GitNotFound)
            .and_then(|engine| engine.submit_notifying(request, self.complete.clone()));
        match result {
            Ok(task) => {
                self.pending = Some(Pending { task, operation });
                self.view.issue = None;
                self.view.issue_detail = None;
                self.view.activity = phase;
            }
            Err(error) => self.issue_with_detail(issue(&error), issue_detail(&error)),
        }
    }

    fn issue(&mut self, issue: WorkspaceIssue) {
        self.issue_with_detail(issue, None);
    }

    fn issue_with_detail(&mut self, issue: WorkspaceIssue, detail: Option<String>) {
        self.view.activity = Activity::Idle;
        self.view.progress = None;
        self.view.destination = None;
        self.view.provisioned = None;
        self.view.issue = Some(issue);
        self.view.issue_detail = detail;
    }

    fn open(&mut self, path: PathBuf) {
        self.start(
            Request::Identify(path.clone()),
            Operation::Identify(path),
            Activity::Identifying,
        );
    }

    fn inspect(&mut self, trust: TrustedRepository, refresh: bool) {
        self.start(
            Request::Inspect(trust.clone(), Inspection::Workspace),
            Operation::Inspect { trust, refresh },
            Activity::Inspecting,
        );
    }

    fn refresh(&mut self) {
        if self.pending.is_some() || self.candidate.is_some() || self.ownership_candidate.is_some()
        {
            return;
        }
        if let Some(active) = &self.view.active
            && let Some(trust) = self.trusted.get(&active.path).cloned()
        {
            self.inspect(trust, true);
        }
    }

    fn cancel_auto_fetch(&mut self) {
        if self.auto_fetch.running {
            self.cancel_github();
            if let Some(job) = self
                .pending
                .as_ref()
                .filter(|job| matches!(job.operation, Operation::RemoteWrite(_)))
            {
                job.task.cancel();
            }
        }
    }

    fn on_action(&mut self, action: RepositoryAction) {
        if matches!(
            self.pending.as_ref().map(|job| &job.operation),
            Some(
                Operation::ChangesWrite(_)
                    | Operation::NavigationWrite(_)
                    | Operation::RemoteWrite(_)
            )
        ) && !matches!(
            action,
            RepositoryAction::Cancel
                | RepositoryAction::AnswerSsh(..)
                | RepositoryAction::Focus(_)
                | RepositoryAction::SavePreferences(_)
                | RepositoryAction::DismissWelcome
        ) {
            return;
        }
        match action {
            RepositoryAction::AnswerSsh(id, answer) => self.answer_ssh(id, answer),
            RepositoryAction::GitIdentity(scope, edit) => self.edit_identity(scope, edit),
            RepositoryAction::SaveIntegrations(preferences) => self.save_integrations(preferences),
            RepositoryAction::DismissWelcome => {
                self.cancel_github();
                self.complete_welcome();
            }
            RepositoryAction::Github(action) => self.github_action(action),
            RepositoryAction::Changes(intent) => self.on_changes(intent),
            RepositoryAction::Remote(intent) => self.on_remote(intent),
            RepositoryAction::Navigate(intent) => self.on_navigation(intent),
            RepositoryAction::Browse => self.folder_dialog(false),
            RepositoryAction::BrowseDestination => self.folder_dialog(true),
            RepositoryAction::RetryGit if self.engine.is_none() => self.discover_git(),
            RepositoryAction::RetryGit => {}
            RepositoryAction::Open(path) => self.open(path),
            RepositoryAction::Authorize { path, accepted } => self.authorize(&path, accepted),
            RepositoryAction::AuthorizeOwnership { path, accepted } => {
                self.authorize_ownership(&path, accepted);
            }
            RepositoryAction::Forget(path) => self.forget(&path),
            RepositoryAction::Reveal(_)
            | RepositoryAction::OpenDesktopTool { .. }
            | RepositoryAction::ShowRuntimeLog(_) => self.desktop_action(action),
            RepositoryAction::Refresh => {
                // Preserve an explicit refresh if the previous inspection is still
                // reading the workspace's navigation or remote state.
                let now = Instant::now();
                self.debounce.0 = Some((now, now));
            }
            RepositoryAction::Focus(focused) => self.focus_changed(focused),
            RepositoryAction::Create {
                destination,
                branch,
                templates,
            } => {
                let request = std::path::absolute(&destination)
                    .map_err(GitError::Io)
                    .and_then(|path| CreateRepository::new(path, branch))
                    .map(|request| request.with_templates(templates));
                match request {
                    Ok(request) => {
                        self.start(
                            Request::Create(request),
                            Operation::Provision(ProvisionKind::Create),
                            Activity::Creating,
                        );
                        if self.pending.is_some() {
                            self.view.destination = Some(destination);
                        }
                    }
                    Err(error) => self.issue_with_detail(issue(&error), issue_detail(&error)),
                }
            }
            RepositoryAction::Clone { destination, url } => {
                self.clone(&destination, &url, gitrust_core::remotes::Auth::default());
            }
            RepositoryAction::CloneRemote {
                destination,
                url,
                auth,
            } => self.clone(&destination, &url, auth),
            RepositoryAction::Cancel => {
                self.cancel_github();
                self.clear_ssh_prompt();
                if let Some(job) = &self.pending {
                    job.task.cancel();
                    self.view.activity = Activity::Cancelling;
                }
            }
            RepositoryAction::SavePreferences(prefs) => self.save_preferences(prefs),
        }
    }

    fn focus_changed(&mut self, focused: bool) {
        self.focus_changed_at(focused, Instant::now());
    }

    fn focus_changed_at(&mut self, focused: bool, now: Instant) {
        const FOCUS_REFRESH_MIN_AWAY: Duration = Duration::from_secs(3);
        if self.auto_fetch.focused != focused {
            self.auto_fetch.focused = focused;
            self.auto_fetch.schedule(now);
        }
        if focused {
            let away = self
                .unfocused_since
                .take()
                .map(|since| now.saturating_duration_since(since));
            let should_refresh = self.view.active.is_some()
                && (!self.view.watching
                    || away.is_some_and(|duration| duration >= FOCUS_REFRESH_MIN_AWAY));
            if should_refresh {
                self.debounce.record(now);
            }
        } else {
            self.unfocused_since.get_or_insert(now);
            self.cancel_auto_fetch();
        }
    }

    fn save_preferences(&mut self, prefs: Preferences) {
        if self.auto_fetch.minutes != prefs.auto_fetch_minutes {
            self.auto_fetch.minutes = prefs.auto_fetch_minutes.min(Preferences::MAX_AUTO_FETCH);
            self.auto_fetch.schedule(Instant::now());
            if self.auto_fetch.minutes == 0 {
                self.cancel_auto_fetch();
            }
        }
        if self
            .store
            .as_ref()
            .is_none_or(|store| store.save_preferences(prefs).is_err())
        {
            self.view.storage_issue = true;
        }
    }

    fn set_integrations(&mut self, preferences: gitrust_core::workspaces::IntegrationPreferences) {
        let editor =
            crate::integrations::tool_name(DesktopTool::Editor, preferences.editor.as_deref());
        let terminal =
            crate::integrations::tool_name(DesktopTool::Terminal, preferences.terminal.as_deref());
        self.view.integrations = gitrust_core::workspaces::IntegrationView {
            preferences,
            editor,
            terminal,
        };
        self.view.dirty = true;
    }

    fn save_integrations(&mut self, preferences: gitrust_core::workspaces::IntegrationPreferences) {
        if self
            .store
            .as_ref()
            .is_some_and(|store| store.save_integrations(&preferences).is_ok())
        {
            self.set_integrations(preferences);
        } else {
            self.view.storage_issue = true;
            self.view.dirty = true;
        }
    }

    fn edit_identity(
        &mut self,
        scope: gitrust_core::workspaces::IdentityScope,
        edit: Option<Box<gitrust_core::workspaces::IdentityEdit>>,
    ) {
        use gitrust_core::workspaces::{IdentityResult, IdentityScope};
        if self.pending.is_some() {
            return;
        }
        let trust = match &scope {
            IdentityScope::Global => None,
            IdentityScope::Repository(path) => {
                let Some(trust) = self.trusted.get(path).filter(|_| {
                    self.view
                        .active
                        .as_ref()
                        .is_some_and(|active| active.path == *path)
                }) else {
                    self.view.identity = Some(IdentityResult {
                        scope,
                        value: None,
                        saved: false,
                    });
                    self.view.dirty = true;
                    return;
                };
                Some(trust.clone())
            }
        };
        let saving = edit.is_some();
        self.view.identity = None;
        self.start(
            Request::Identity(trust, edit),
            Operation::Identity(scope, saving),
            Activity::Inspecting,
        );
    }

    fn desktop_action(&mut self, action: RepositoryAction) {
        match action {
            RepositoryAction::Reveal(path) => {
                self.queue_reveal(path);
            }
            RepositoryAction::OpenDesktopTool { tool, path } => {
                if self
                    .view
                    .active
                    .as_ref()
                    .is_some_and(|active| active.path == path)
                {
                    self.view.issue = crate::integrations::launch(
                        tool,
                        &path,
                        self.view.integrations.preferences.path(tool),
                    )
                    .err()
                    .map(|_| WorkspaceIssue::DesktopToolFailed);
                    self.view.issue_detail = None;
                }
            }
            RepositoryAction::ShowRuntimeLog(log) => {
                if let Some(path) = self
                    .store
                    .as_ref()
                    .and_then(|store| store.save_runtime_log(&log).ok())
                {
                    self.view.issue = None;
                    self.view.issue_detail = None;
                    self.queue_reveal(path);
                } else {
                    self.folder_action_failed();
                }
            }
            _ => {}
        }
    }

    pub(super) fn reveal_workspace_file(&mut self, worktree: &Path, relative: &Path) {
        if let Some(file) = workspace_file(worktree, relative) {
            self.queue_reveal(file);
        } else {
            self.folder_action_failed();
        }
    }

    pub(super) fn open_editor_file(&mut self, worktree: &Path, target: &Path) {
        let allowed = worktree
            .canonicalize()
            .ok()
            .zip(target.canonicalize().ok())
            .filter(|(root, file)| file.starts_with(root) && file.is_file());
        let Some((_, file)) = allowed else {
            self.view.issue = Some(WorkspaceIssue::DesktopToolFailed);
            self.view.issue_detail = None;
            return;
        };
        if crate::integrations::launch(
            DesktopTool::Editor,
            &file,
            self.view.integrations.preferences.editor.as_deref(),
        )
        .is_err()
        {
            self.view.issue = Some(WorkspaceIssue::DesktopToolFailed);
            self.view.issue_detail = None;
        }
    }

    fn folder_dialog(&mut self, for_destination: bool) {
        if self.dialog.is_some() {
            return;
        }
        let events = self.events.clone();
        let (cancel, cancelled) = bounded(0);
        match thread::Builder::new()
            .name("gitrust-folder-dialog".into())
            .spawn(move || {
                let folder = std::panic::catch_unwind(|| {
                    crate::desktop_processes::select_folder(&cancelled)
                })
                .unwrap_or_else(|_| Err(std::io::Error::other("folder dialog worker unavailable")));
                let _ = events.send(WorkerEvent::Folder(folder, for_destination));
            }) {
            Ok(dialog) => self.dialog = Some((cancel, dialog)),
            Err(_) => self.folder_action_failed(),
        }
    }

    fn join_dialog(&mut self) {
        if let Some((cancel, dialog)) = self.dialog.take() {
            drop(cancel);
            let _ = dialog.join();
        }
    }

    fn folder_action_failed(&mut self) {
        self.view.issue = Some(WorkspaceIssue::FolderActionFailed);
        self.view.issue_detail = None;
    }

    fn queue_reveal(&mut self, path: PathBuf) {
        if self.reveal_worker.is_none() {
            let Ok(worker) = RevealWorker::start(self.events.clone(), reveal) else {
                self.folder_action_failed();
                return;
            };
            self.reveal_worker = Some(worker);
        }
        if let Some(worker) = &self.reveal_worker {
            match worker.sender.try_send(path) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => self.folder_action_failed(),
                Err(TrySendError::Disconnected(_)) => {
                    if let Some(worker) = self.reveal_worker.take() {
                        worker.shutdown();
                    }
                    self.folder_action_failed();
                }
            }
        }
    }

    fn clear_ssh_prompt(&mut self) {
        self.ssh_answer = None;
        self.view.ssh_prompt = None;
    }

    fn answer_ssh(&mut self, id: u64, answer: Option<gitrust_core::secrets::SecretString>) {
        if self
            .view
            .ssh_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.id == id)
        {
            if let Some(send) = self.ssh_answer.take() {
                let _ = send.try_send(answer);
            }
            self.clear_ssh_prompt();
        }
    }

    fn ssh_interaction(&self) -> gitrust_core::remotes::SshInteraction {
        let epoch = self.operation_epoch.wrapping_add(1);
        let events = self.events.clone();
        let sequence = self.ssh_sequence.clone();
        gitrust_core::remotes::SshInteraction::new(move |host, kind, stopped| {
            let id = sequence.fetch_add(1, Ordering::Relaxed);
            let (send, receive) = mpsc::sync_channel(1);
            events
                .try_send(WorkerEvent::SshPrompt(
                    epoch,
                    gitrust_core::remotes::SshPrompt { id, host, kind },
                    send,
                ))
                .ok()?;
            let deadline = Instant::now() + Duration::from_secs(110);
            while !stopped.load(Ordering::Acquire) && Instant::now() < deadline {
                match receive.recv_timeout(Duration::from_millis(40)) {
                    Ok(answer) => return answer,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                }
            }
            None
        })
    }

    fn clone(&mut self, destination: &Path, url: &str, mut auth: gitrust_core::remotes::Auth) {
        let request = gitrust_git::RemoteEndpoint::new(url).and_then(|source| {
            if source.is_ssh() {
                auth.ssh_interaction = Some(self.ssh_interaction());
            }
            let path = std::path::absolute(destination).map_err(GitError::Io)?;
            CloneRepository::remote(path, source, auth, std::env::current_exe().ok())
        });
        match request {
            Ok(request) => {
                let (tx, rx) = mpsc::sync_channel(2);
                self.start(
                    Request::Clone(request.with_progress(tx)),
                    Operation::Provision(ProvisionKind::Clone),
                    Activity::Cloning,
                );
                if self.pending.is_some() {
                    self.view.destination = Some(destination.to_owned());
                    self.transfer_progress(rx);
                }
            }
            Err(error) => self.issue_with_detail(issue(&error), issue_detail(&error)),
        }
    }

    fn transfer_progress(&self, rx: mpsc::Receiver<TransferProgress>) {
        let events = self.events.clone();
        let epoch = self.operation_epoch;
        let _ = thread::Builder::new()
            .name("gitrust-transfer-progress".into())
            .spawn(move || {
                while let Ok(progress) = rx.recv() {
                    if matches!(
                        events.try_send(WorkerEvent::Progress(epoch, progress)),
                        Err(TrySendError::Disconnected(_))
                    ) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(80));
                }
            });
    }

    fn on_reply(&mut self, event: WorkerEvent) -> Option<PathBuf> {
        match event {
            WorkerEvent::SshPrompt(epoch, prompt, answer) => {
                if epoch == self.operation_epoch
                    && self.pending.is_some()
                    && self.view.activity != Activity::Cancelling
                {
                    self.ssh_answer = Some(answer);
                    self.view.ssh_prompt = Some(prompt);
                }
            }
            WorkerEvent::GithubCode(code) => self.github_code(code),
            WorkerEvent::GithubBrowser(state, url) => self.github_browser(state, url),
            WorkerEvent::Github(result) => self.complete_github(*result),
            WorkerEvent::GithubDisconnected => self.github_disconnected(),
            WorkerEvent::Folder(path, for_destination) => {
                self.join_dialog();
                match path {
                    Err(_) => self.folder_action_failed(),
                    Ok(path) if for_destination => return path,
                    Ok(Some(path)) => self.open(path),
                    Ok(None) => {}
                }
            }
            WorkerEvent::Reveal(Err(_)) => self.folder_action_failed(),
            WorkerEvent::Reveal(Ok(())) => {}
            WorkerEvent::Progress(epoch, progress) => {
                if epoch == self.operation_epoch
                    && (self.view.activity == Activity::Cloning
                        || self.view.remotes.as_ref().is_some_and(|view| view.busy))
                    && self.view.progress != Some(progress)
                {
                    self.view.progress = Some(progress);
                }
            }
        }
        None
    }

    fn complete(&mut self) {
        let Some(report) = self
            .pending
            .as_ref()
            .and_then(|pending| pending.task.try_take())
        else {
            return;
        };
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.clear_ssh_prompt();
        self.view.progress = None;
        self.view.destination = None;
        if matches!(
            pending.operation,
            Operation::ChangesRead | Operation::ChangesWrite(_)
        ) {
            self.complete_changes(pending.operation, report.result);
            return;
        }
        if matches!(
            pending.operation,
            Operation::NavigationRead(_) | Operation::NavigationWrite(_)
        ) {
            self.complete_navigation(pending.operation, report.result);
            return;
        }
        if let Operation::Identity(scope, saving) = pending.operation {
            let value = match report.result {
                Ok(TaskValue::Identity(value)) => Some(value),
                _ => None,
            };
            self.view.identity = Some(gitrust_core::workspaces::IdentityResult {
                scope,
                saved: saving && value.is_some(),
                value,
            });
            self.view.activity = Activity::Idle;
            self.view.dirty = true;
            return;
        }
        if let Operation::RemoteWrite(trust) = pending.operation {
            self.complete_remote(trust, report.result);
            return;
        }
        match report.result {
            Ok(TaskValue::Identified(candidate)) => self.offer(candidate, false),
            Ok(TaskValue::Provisioned(candidate)) => {
                if let Operation::Provision(kind) = pending.operation {
                    self.view.provisioned = Some(kind);
                    self.offer(candidate, true);
                }
            }
            Ok(TaskValue::Workspace(info, status)) => {
                if let Operation::Inspect { trust, refresh } = pending.operation {
                    self.opened(info, status, trust, refresh);
                }
            }
            Err(error) => {
                if matches!(
                    pending.operation,
                    Operation::Provision(ProvisionKind::Clone)
                ) {
                    self.github_clone_failed();
                }
                self.failed(pending.operation, &error);
            }
            Ok(_) => self.issue(WorkspaceIssue::OperationFailed),
        }
    }

    fn offer(&mut self, candidate: RepositoryCandidate, new: bool) {
        let path = repo_path(&candidate);
        if !new
            && let Some(trust) = self.trusted.get(path).cloned()
            && trust.repository() == &candidate
        {
            self.inspect(trust, false);
            return;
        }
        if !new
            && self.view.recent.paths.iter().any(|recent| recent == path)
            && let Some(record) = candidate.approval_record()
            && self.approvals.get(path) == Some(&record)
        {
            self.inspect(candidate.authorize_local_metadata(), false);
            return;
        }
        self.view.candidate = Some(path.to_owned());
        self.candidate = Some(candidate);
        self.view.activity = Activity::Trust;
    }

    fn authorize(&mut self, path: &Path, accepted: bool) {
        if self.view.candidate.as_deref() != Some(path) {
            return;
        }
        self.verify_github_clone(path, accepted);
        self.view.candidate = None;
        if let Some(candidate) = self.candidate.take() {
            if accepted {
                self.inspect(candidate.authorize_local_metadata(), false);
            } else {
                self.issue(WorkspaceIssue::Security);
            }
        }
    }

    fn authorize_ownership(&mut self, path: &Path, accepted: bool) {
        if self.view.ownership_path.as_deref() != Some(path) {
            return;
        }
        self.view.ownership_path = None;
        if let Some(repo) = self.ownership_candidate.take().filter(|_| accepted) {
            match repo.with_confirmed_ownership() {
                Ok(trust) => self.inspect(trust, false),
                Err(error) => self.issue_with_detail(issue(&error), issue_detail(&error)),
            }
        }
    }

    fn opened(
        &mut self,
        info: RepositoryInfo,
        status: Option<RepositoryStatus>,
        trust: TrustedRepository,
        refresh: bool,
    ) {
        let path = repo_path(&info.repository).to_owned();
        let changed_workspace = self
            .view
            .active
            .as_ref()
            .is_none_or(|active| active.path != path)
            || self
                .trusted
                .get(&path)
                .is_none_or(|current| current != &trust);
        let workspace = Workspace {
            path: path.clone(),
            checkout: checkout(info.head),
            has_remote: info.has_remote,
            changes: status.as_ref().map(counts),
            safety: info.safety,
        };
        self.view.unavailable.retain(|entry| entry != &path);
        self.view.active = Some(workspace);
        self.set_changes(status, changed_workspace);
        self.trusted.insert(path.clone(), trust.clone());
        self.view.activity = Activity::Idle;
        self.view.issue = None;
        self.view.issue_detail = None;
        if !refresh {
            if let Some(record) = info.repository.approval_record() {
                self.approvals.insert(path.clone(), record);
            }
            self.view.recent.open(path);
            self.save_recent();
        }
        if changed_workspace {
            self.watch(&info.repository);
        }
        if changed_workspace {
            self.clear_remotes();
        }
        self.load_navigation(trust, changed_workspace);
    }

    fn failed(&mut self, operation: Operation, error: &GitError) {
        if matches!(operation, Operation::Inspect { .. }) {
            self.cancel_commit_push();
        }
        tracing::debug!(%error, "workspace inspection ended with an error");
        if matches!(error, GitError::RepositoryNotTrusted)
            && let Operation::Inspect { trust, .. } = &operation
        {
            self.view.ownership_path = Some(repo_path(trust.repository()).to_owned());
            self.ownership_candidate = Some(trust.clone());
        }
        let problem = issue(error);
        let path = match operation {
            Operation::Identify(path) => Some(path),
            Operation::Inspect { trust, .. } => Some(repo_path(trust.repository()).to_owned()),
            Operation::Provision(_)
            | Operation::Identity(..)
            | Operation::ChangesRead
            | Operation::ChangesWrite(_)
            | Operation::NavigationRead(_)
            | Operation::NavigationWrite(_)
            | Operation::RemoteWrite(_) => None,
        };
        if matches!(
            problem,
            WorkspaceIssue::Unavailable
                | WorkspaceIssue::NotRepository
                | WorkspaceIssue::PermissionDenied
        ) && let Some(path) = path
        {
            if self.view.recent.paths.contains(&path) && !self.view.unavailable.contains(&path) {
                self.view.unavailable.push(path.clone());
            }
            self.trusted.remove(&path);
            if self
                .view
                .active
                .as_ref()
                .is_some_and(|workspace| workspace.path == path)
            {
                self.view.active = None;
                self.set_changes(None, true);
                self.clear_navigation();
                self.clear_remotes();
                self.unwatch();
            }
        }
        self.issue_with_detail(problem, issue_detail(error));
    }

    fn forget(&mut self, path: &Path) {
        self.view.recent.forget(path);
        self.prune_github_workspace(path);
        self.approvals.remove(path);
        self.view.unavailable.retain(|entry| entry != path);
        self.trusted.remove(path);
        let active = self
            .view
            .active
            .as_ref()
            .is_some_and(|workspace| workspace.path == path);
        let pending_for_path =
            self.pending
                .as_ref()
                .is_some_and(|pending| match &pending.operation {
                    Operation::Identify(target) => target == path,
                    Operation::Inspect { trust, .. } => repo_path(trust.repository()) == path,
                    Operation::Provision(_)
                    | Operation::Identity(..)
                    | Operation::ChangesRead
                    | Operation::ChangesWrite(_)
                    | Operation::NavigationRead(_)
                    | Operation::NavigationWrite(_)
                    | Operation::RemoteWrite(_) => false,
                });
        if pending_for_path || self.view.candidate.as_deref() == Some(path) {
            self.invalidate();
            self.view.activity = Activity::Idle;
        }
        if active {
            self.view.active = None;
            self.set_changes(None, true);
            self.clear_navigation();
            self.clear_remotes();
            self.unwatch();
        }
        self.save_recent();
    }

    fn save_recent(&mut self) {
        self.approvals
            .retain(|path, _| self.view.recent.paths.contains(path));
        if self.store.as_ref().is_none_or(|store| {
            let recent = store.save_recent(&self.view.recent);
            let approvals = store.save_workspace_approvals(&self.approvals);
            recent.is_err() || approvals.is_err()
        }) {
            self.view.storage_issue = true;
        }
    }

    fn unwatch(&mut self) {
        self.watched = None;
        self.watch_epoch = self.watch_epoch.wrapping_add(1);
        self.view.watching = false;
        self.debounce.0 = None;
    }

    fn watch(&mut self, candidate: &RepositoryCandidate) {
        self.unwatch();
        let epoch = self.watch_epoch;
        let events = self.watch_events.clone();
        let watcher =
            notify::recommended_watcher(
                move |result: notify::Result<notify::Event>| match result {
                    Ok(event) if !matches!(event.kind, notify::EventKind::Access(_)) => {
                        let _ = events.try_send((epoch, false));
                    }
                    Err(_) => {
                        let _ = events.try_send((epoch, true));
                    }
                    Ok(_) => {}
                },
            );
        if let Ok(mut watcher) = watcher {
            let root = repo_path(candidate);
            let common = candidate.identity().common_dir();
            if watcher.watch(root, RecursiveMode::Recursive).is_ok()
                && (common.starts_with(root)
                    || watcher.watch(common, RecursiveMode::Recursive).is_ok())
            {
                self.watched = Some(watcher);
                self.view.watching = true;
            }
        }
    }

    fn on_watch(&mut self, (epoch, failed): (u64, bool)) {
        if epoch != self.watch_epoch {
            return;
        }
        if failed {
            self.unwatch();
        }
        if self.view.active.is_some() {
            self.debounce.record(Instant::now());
        }
    }
}

fn repo_path(candidate: &RepositoryCandidate) -> &Path {
    candidate.worktree().unwrap_or_else(|| candidate.git_dir())
}

fn issue_detail(error: &GitError) -> Option<String> {
    match error {
        GitError::SecurityPolicyViolation(rule) => Some(rule.to_string()),
        GitError::UnsupportedRepositoryFeature(feature) => Some((*feature).to_owned()),
        _ => None,
    }
}

fn issue(error: &GitError) -> WorkspaceIssue {
    match error {
        GitError::Remote(notice) => WorkspaceIssue::Transport(*notice),
        GitError::GitNotFound
        | GitError::UnsupportedGitVersion(_)
        | GitError::InvalidExecutable => WorkspaceIssue::GitUnavailable,
        GitError::InvalidRepository => WorkspaceIssue::NotRepository,
        GitError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
            WorkspaceIssue::Unavailable
        }
        GitError::PermissionDenied => WorkspaceIssue::PermissionDenied,
        GitError::SecurityPolicyViolation(_) | GitError::UnsupportedRepositoryFeature(_) => {
            WorkspaceIssue::Security
        }
        GitError::RepositoryNotTrusted => WorkspaceIssue::DubiousOwnership,
        GitError::InvalidArgument(_) | GitError::InvalidReference => WorkspaceIssue::InvalidInput,
        GitError::NestedRepository => WorkspaceIssue::NestedRepository,
        GitError::DestinationExists => WorkspaceIssue::DestinationExists,
        GitError::Cancelled => WorkspaceIssue::Cancelled,
        _ => WorkspaceIssue::OperationFailed,
    }
}

fn checkout(head: HeadState) -> Checkout {
    fn name(reference: &gitrust_git::ReferenceName) -> String {
        let bytes = reference.as_bytes();
        String::from_utf8_lossy(bytes.strip_prefix(b"refs/heads/").unwrap_or(bytes)).into_owned()
    }
    match head {
        HeadState::Attached(reference, _) => Checkout::Branch(name(&reference)),
        HeadState::Unborn(reference) => Checkout::Unborn(name(&reference)),
        HeadState::Detached(id) => Checkout::Detached(id.abbreviated().to_owned()),
    }
}

fn counts(status: &RepositoryStatus) -> ChangeCounts {
    let mut counts = ChangeCounts::default();
    for entry in &status.entries {
        match entry.kind {
            EntryKind::Untracked => counts.untracked += 1,
            EntryKind::Unmerged { .. } => counts.conflicted += 1,
            _ => {
                counts.staged += usize::from(
                    entry
                        .index
                        .is_some_and(|change| change != FileChange::Unchanged),
                );
                counts.unstaged += usize::from(
                    entry
                        .worktree
                        .is_some_and(|change| change != FileChange::Unchanged),
                );
            }
        }
    }
    counts
}

fn workspace_file(worktree: &Path, relative: &Path) -> Option<PathBuf> {
    let root = worktree.canonicalize().ok()?;
    let path = root.join(relative).canonicalize().ok()?;
    (path.starts_with(&root) && path.is_file()).then_some(path)
}

fn reveal(path: &Path, cancel: &Receiver<()>) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let path = std::fs::canonicalize(path)?;
    let argument = path.clone().into_os_string();
    #[cfg(any(target_os = "linux", windows))]
    let mut argument = argument;
    if !path.is_dir() && !path.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    #[cfg(target_os = "linux")]
    let mut command = if path.is_file() {
        if let Some(manager) = ["/usr/bin/nautilus", "/usr/bin/dolphin"]
            .into_iter()
            .find(|manager| Path::new(manager).is_file())
        {
            let mut command = Command::new(manager);
            command.args(["--select", "--"]);
            command
        } else {
            path.parent()
                .ok_or(std::io::ErrorKind::NotFound)?
                .as_os_str()
                .clone_into(&mut argument);
            let mut command = Command::new("/usr/bin/gio");
            command.args(["open", "--"]);
            command
        }
    } else {
        let mut command = Command::new("/usr/bin/gio");
        command.args(["open", "--"]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/open");
        if path.is_file() {
            command.arg("-R");
        }
        command.arg("--");
        command
    };
    #[cfg(windows)]
    let mut command = Command::new(
        std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .ok_or(std::io::ErrorKind::NotFound)?
            .join("explorer.exe"),
    );
    #[cfg(windows)]
    if path.is_file() {
        argument = std::ffi::OsString::from("/select,");
        argument.push(path);
    }
    let child = command
        .arg(argument)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if crate::desktop_processes::wait_child(child, cancel)?.is_none_or(|status| status.success()) {
        Ok(())
    } else {
        Err(std::io::Error::other("native folder opener failed"))
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn reveal_only_resolves_regular_files_inside_the_workspace() {
        let temp = tempfile::tempdir().expect("fixture");
        let root = temp.path().join("repository");
        std::fs::create_dir(&root).expect("workspace directory");
        std::fs::write(root.join("tracked.txt"), "tracked").expect("workspace file");
        let outside = temp.path().join("outside");
        std::fs::write(&outside, "outside").expect("outside file");
        assert_eq!(
            workspace_file(&root, Path::new("tracked.txt")),
            root.join("tracked.txt").canonicalize().ok()
        );
        assert!(workspace_file(&root, Path::new("../outside")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");
            assert!(workspace_file(&root, Path::new("link")).is_none());
        }
    }

    #[test]
    fn automatic_fetch_is_opt_in_and_reschedules_after_focus_loss() {
        let now = Instant::now();
        let mut fetch = AutoFetch {
            focused: true,
            ..AutoFetch::default()
        };
        assert_eq!(Preferences::default().auto_fetch_minutes, 0);
        fetch.schedule(now);
        assert_eq!(fetch.next, None);
        fetch.minutes = 5;
        fetch.schedule(now);
        assert_eq!(fetch.next, Some(now + Duration::from_secs(300)));
        fetch.focused = false;
        fetch.schedule(now + Duration::from_secs(180));
        assert_eq!(fetch.next, None);
        fetch.focused = true;
        fetch.schedule(now + Duration::from_secs(240));
        assert_eq!(fetch.next, Some(now + Duration::from_secs(540)));
        fetch.next = Some(now);
        assert!(fetch.timer(false).try_recv().is_err());
        assert!(
            fetch
                .timer(true)
                .recv_timeout(Duration::from_millis(100))
                .is_ok()
        );
    }

    #[test]
    fn transient_focus_blips_do_not_trigger_refresh_when_watching() {
        let (events, _) = bounded(1);
        let (watch, _) = bounded(1);
        let (complete, _) = bounded(1);
        let mailbox = Arc::new(Mutex::new(ViewUpdate::default()));
        let mut service = Coordinator::new(
            None,
            mailbox,
            egui::Context::default(),
            events,
            watch,
            complete,
        );
        service.view.active = Some(Workspace {
            path: PathBuf::from("/tmp/example-repo"),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: None,
            safety: gitrust_core::workspaces::RepositorySafety::default(),
        });
        service.view.watching = true;

        let t0 = Instant::now();
        // Initial focus when already watching must not schedule a duplicate refresh.
        service.focus_changed_at(true, t0);
        assert!(service.debounce.0.is_none());

        // A brief focus loss/regain (e.g. window manager grab while dragging the titlebar)
        // must not trigger a redundant Git refresh while filesystem watching is active.
        service.focus_changed_at(false, t0 + Duration::from_millis(500));
        service.focus_changed_at(true, t0 + Duration::from_millis(2_000));
        assert!(service.debounce.0.is_none());

        // Returning after being away for >= 3s schedules a legitimate refresh.
        service.focus_changed_at(false, t0 + Duration::from_secs(3));
        service.focus_changed_at(true, t0 + Duration::from_secs(6));
        assert!(service.debounce.0.is_some());

        // When filesystem watching is unavailable, focus regain remains the refresh fallback.
        service.debounce.0 = None;
        service.view.watching = false;
        service.focus_changed_at(true, t0 + Duration::from_secs(7));
        assert!(service.debounce.0.is_some());
    }

    #[test]
    fn coordinator_publishes_worker_failures_and_keeps_no_ops_silent() {
        let (events, _) = bounded(1);
        let (watch, _) = bounded(1);
        let (complete, _) = bounded(1);
        let mailbox = Arc::new(Mutex::new(ViewUpdate::default()));
        let mut service = Coordinator::new(
            None,
            mailbox.clone(),
            egui::Context::default(),
            events,
            watch,
            complete,
        );
        service.view.github.busy = true;
        service.publish(None, None);
        mailbox.lock().expect("mailbox").view.take();
        assert!(!service.view.dirty);

        service.on_reply(WorkerEvent::Reveal(Ok(())));
        service.complete();
        assert!(!service.view.dirty);
        assert!(mailbox.lock().expect("mailbox").view.is_none());

        service.on_reply(WorkerEvent::GithubDisconnected);
        assert!(service.view.dirty);
        assert!(!service.view.github.busy);
        assert_eq!(
            service.view.github.notice,
            Some(gitrust_core::github::Notice::Unavailable)
        );

        let (cancel, _) = bounded(0);
        service.dialog = Some((cancel, thread::spawn(|| {})));
        service.on_reply(WorkerEvent::Folder(
            Err(std::io::Error::other("fixture")),
            true,
        ));
        assert!(service.dialog.is_none());
        assert_eq!(service.view.issue, Some(WorkspaceIssue::FolderActionFailed));
        service.publish(None, None);
        assert!(!service.view.dirty);
        assert!(mailbox.lock().expect("mailbox").view.is_some());
    }

    #[test]
    fn reveal_queue_remains_bounded_while_a_launcher_is_busy() {
        let (events, replies) = bounded(1);
        let (started, ready) = bounded(1);
        let worker = RevealWorker::start(events, move |_, cancel| {
            let _ = started.try_send(());
            let _ = cancel.recv_timeout(Duration::from_secs(3));
            Ok(())
        })
        .expect("reveal worker");
        worker
            .sender
            .try_send("first".into())
            .expect("first reveal");
        ready
            .recv_timeout(Duration::from_secs(3))
            .expect("launcher entered");
        for number in 0..4 {
            worker
                .sender
                .try_send(format!("queued-{number}").into())
                .expect("queue capacity");
        }
        assert!(matches!(
            worker.sender.try_send("overflow".into()),
            Err(TrySendError::Full(_))
        ));
        assert!(replies.try_recv().is_err());
        drop(replies);
        worker.shutdown();
    }

    #[test]
    fn trusted_repository_cache_evicts_the_least_recent_entry() {
        let fixture = tempfile::tempdir().expect("repository fixture");
        let git = GitExecutable::discover().expect("native Git");
        let engine = GitEngine::new(git, EngineOptions::default()).expect("Git engine");
        let root = fixture.path().join("repo");
        let request = CreateRepository::new(root, "main".into()).expect("create request");
        let result = engine
            .submit(Request::Create(request))
            .expect("submit")
            .wait()
            .expect("report")
            .result;
        let Ok(TaskValue::Provisioned(candidate)) = result else {
            panic!("expected repository");
        };
        let trust = candidate.authorize_local_metadata();
        let mut cache = TrustedRepositories::default();
        for number in 0..TrustedRepositories::CAPACITY {
            cache.insert(format!("repo-{number}").into(), trust.clone());
        }
        assert!(cache.get(Path::new("repo-0")).is_some());
        cache.insert("new".into(), trust);
        assert_eq!(cache.0.len(), TrustedRepositories::CAPACITY);
        assert!(cache.get(Path::new("repo-1")).is_none());
        assert!(cache.get(Path::new("repo-0")).is_some());
    }

    #[test]
    fn debounce_coalesces_and_has_a_maximum_delay() {
        let mut debounce = Debounce::default();
        let start = Instant::now();
        debounce.record(start);
        assert_eq!(
            debounce.0,
            Some((start, start + Duration::from_millis(300)))
        );
        debounce.record(start + Duration::from_millis(250));
        assert_eq!(
            debounce.0,
            Some((start, start + Duration::from_millis(550)))
        );
        debounce.record(start + Duration::from_millis(1900));
        assert_eq!(debounce.0, Some((start, start + Duration::from_secs(2))));
    }
}

#[cfg(test)]
mod integration_tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[track_caller]
    fn until(service: &Workspaces, check: impl Fn(&RepositoryView) -> bool) -> RepositoryView {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(view) = service.take_update().and_then(|update| update.view)
                && check(&view)
            {
                return view;
            }
            assert!(Instant::now() < end, "expected coordinator transition");
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn open(service: &Workspaces, input: &Path, expected: &Path, accept: bool) {
        service.send(RepositoryAction::Open(input.to_owned()));
        until(service, |view| {
            view.activity == Activity::Trust && view.candidate.as_deref() == Some(expected)
        });
        service.send(RepositoryAction::Authorize {
            path: expected.to_owned(),
            accepted: accept,
        });
    }

    fn prepare(service: &Workspaces, path: &Path) -> RepositoryView {
        service.send(RepositoryAction::Create {
            destination: path.to_owned(),
            branch: "main".into(),
            templates: gitrust_core::workspaces::RepositoryTemplates::default(),
        });
        let view = until(service, |view| view.activity == Activity::Trust);
        let candidate = view.candidate.expect("a prepared candidate");
        service.send(RepositoryAction::Authorize {
            path: candidate.clone(),
            accepted: true,
        });
        until(service, |view| {
            view.active
                .as_ref()
                .is_some_and(|current| current.path == candidate)
        })
    }

    #[test]
    fn skipping_optional_welcome_survives_restart_without_opening_github() {
        let fixture = tempfile::tempdir().expect("isolated profile");
        let make_service = || {
            let path = fixture.path().to_owned();
            Workspaces::start_with(&egui::Context::default(), move || {
                Some(Store::at(&path, &path))
            })
        };
        let service = make_service();
        let is_ready = |view: &RepositoryView| view.activity == Activity::Idle;
        let initial = until(&service, is_ready);
        assert!(initial.offer_welcome && !initial.github.busy && initial.github.active.is_none());
        service.send(RepositoryAction::DismissWelcome);
        let skipped = until(&service, |view| !view.offer_welcome);
        assert!(!skipped.github.busy && skipped.github.active.is_none());
        drop(service);
        let restart = make_service();
        let view = until(&restart, is_ready);
        assert!(!view.offer_welcome && !view.github.busy && view.github.active.is_none());
    }

    #[test]
    fn active_workspace_refresh_observes_external_index_commit_checkout_and_move() {
        let fixture = tempfile::tempdir().expect("isolated workspace");
        let base = fixture.path().canonicalize().expect("native path");
        let profile = base.join("profile");
        let service = Workspaces::start_with(&egui::Context::default(), move || {
            Some(Store::at(&profile, &profile))
        });
        until(&service, |view| view.git_available);
        let repo = base.join("external-workspace");
        prepare(&service, &repo);
        let executable = GitExecutable::discover().expect("native Git fixture");
        let external = |args: &[&str]| {
            let mut command = std::process::Command::new(executable.path());
            let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
            command
                .current_dir(&repo)
                .env_clear()
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", null)
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ]);
            #[cfg(windows)]
            if let Some(value) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", value);
            }
            let output = command.args(args).output().expect("disposable Git fixture");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            service.send(RepositoryAction::Refresh);
        };
        std::fs::write(repo.join("index.txt"), "outside edit").expect("working file");
        external(&["add", "--", "index.txt"]);
        until(&service, |view| {
            view.active
                .as_ref()
                .and_then(|workspace| workspace.changes)
                .is_some_and(|counts| counts.staged == 1)
        });
        external(&["commit", "-m", "External commit"]);
        until(&service, |view| {
            view.changes
                .as_ref()
                .is_some_and(|changes| changes.rows.is_empty())
                && view
                    .navigation
                    .as_ref()
                    .is_some_and(|navigation| navigation.head.is_some())
        });
        external(&["switch", "-c", "external-branch"]);
        until(&service, |view| {
            view.active
                .as_ref()
                .is_some_and(|active| active.checkout == Checkout::Branch("external-branch".into()))
        });
        std::fs::rename(&repo, base.join("moved")).expect("move while active");
        service.send(RepositoryAction::Refresh);
        until(&service, |view| {
            view.active.is_none() && view.unavailable.contains(&repo)
        });
    }

    #[test]
    fn explicit_trust_switching_refresh_and_restart_use_real_repository_state() {
        let fixture = tempfile::tempdir().expect("isolated profile");
        let base = fixture.path().canonicalize().expect("native path");
        let profile = base.join("profile");
        let make_service = || {
            let profile = profile.clone();
            Workspaces::start_with(&egui::Context::default(), move || {
                Some(Store::at(&profile, &profile))
            })
        };
        let service = make_service();
        until(&service, |view| view.git_available);
        let first = base.join("first");
        let second = base.join("second");
        let first_view = prepare(&service, &first);
        assert!(
            matches!(first_view.active.expect("opened workspace").checkout, Checkout::Unborn(ref branch) if branch == "main")
        );
        prepare(&service, &second);

        // Both actions run through the same queue. A superseded Git result must
        // never replace the latest selection.
        service.send(RepositoryAction::Open(second.clone()));
        service.send(RepositoryAction::Open(first.clone()));
        let view = until(&service, |v| {
            v.active
                .as_ref()
                .is_some_and(|current| current.path == first)
                && v.activity == Activity::Idle
        });
        assert_eq!(view.recent.paths, [first.clone(), second.clone()]);
        std::fs::write(first.join("external"), b"real change")
            .expect("external working tree event");
        if !view.watching {
            service.send(RepositoryAction::Focus(true));
        }
        until(&service, |view| {
            view.active
                .as_ref()
                .and_then(|active| active.changes)
                .is_some_and(|c| c.untracked == 1)
        });

        let preferences = Preferences {
            scale_percent: 125,
            ..Preferences::default()
        };
        service.send(RepositoryAction::SavePreferences(preferences));
        drop(service);
        let store = Store::at(&profile, &profile);
        assert_eq!(
            store.load_preferences().expect("saved profile"),
            preferences
        );
        let service = make_service();
        let view = until(&service, |view| {
            view.active
                .as_ref()
                .is_some_and(|active| active.path == first)
        });
        assert_eq!(view.recent.last.as_deref(), Some(first.as_path()));
        assert!(view.candidate.is_none());
        service.send(RepositoryAction::Forget(first.clone()));
        until(&service, |view| {
            view.active.is_none() && !view.recent.paths.contains(&first)
        });
        assert!(first.join("external").exists());
        drop(service);
        std::fs::rename(&second, base.join("moved")).expect("repository moved externally");
        let service = make_service();
        until(&service, |view| view.git_available);
        service.send(RepositoryAction::Open(second.clone()));
        until(&service, |view| {
            view.unavailable.contains(&second) && view.issue == Some(WorkspaceIssue::Unavailable)
        });
        let replacement = base.join("moved");
        std::fs::rename(&replacement, &second).expect("restore original repository");
        std::fs::rename(second.join(".git"), base.join("old-metadata"))
            .expect("move approved metadata aside");
        std::fs::create_dir(second.join(".git")).expect("replacement metadata");
        std::fs::write(second.join(".git/HEAD"), "ref: refs/heads/main\n")
            .expect("replacement HEAD");
        std::fs::copy(base.join("old-metadata/config"), second.join(".git/config"))
            .expect("replacement config");
        std::fs::create_dir(second.join(".git/objects")).expect("replacement objects");
        std::fs::create_dir(second.join(".git/refs")).expect("replacement refs");
        open(&service, &second, &second, false);
        until(&service, |view| {
            view.issue == Some(WorkspaceIssue::Security)
        });
        let ordinary = base.join("ordinary-directory");
        std::fs::create_dir(&ordinary).expect("directory without repository metadata");
        service.send(RepositoryAction::Open(ordinary));
        until(&service, |view| {
            view.issue == Some(WorkspaceIssue::NotRepository)
        });
    }
}
