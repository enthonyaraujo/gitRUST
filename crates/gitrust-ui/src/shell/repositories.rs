mod clone_picker;
mod landing;

use clone_picker::{Picker as ClonePicker, Source as CloneSource};

use std::path::{Component, Path, PathBuf};

use egui::{Button, Id, RichText, ScrollArea, Ui};
use gitrust_core::github::{self, RepositoryKey};
use gitrust_core::remotes::{Auth, Credential, Remote, RemoteAction, RemoteIntent};
use gitrust_core::workspaces::{
    Activity, Checkout, DesktopTool, Locale, Preferences, ProvisionKind, RepositoryAction,
    RepositoryView, TransferPhase, WorkspaceIssue,
};

use super::{
    Desktop, UiOptions, commands::Command, navigation::Tab, remotes::Dialog as RemoteDialog,
};
use crate::{
    components as c,
    i18n::{Language, Text},
    theme::{Palette, weight},
};

#[derive(Clone, Copy, Debug)]
pub(super) enum ToolbarRemote<'a> {
    Push(&'a Remote, u64),
    Pull(&'a Remote, u64),
    Diverged(&'a Remote, u64, u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FormKind {
    Open,
    Create,
    Clone,
}

struct Form {
    kind: FormKind,
    path: String,
    chosen: Option<PathBuf>,
    name: String,
    suggested: String,
    branch: String,
    url: String,
    auth: super::remotes::AuthFields,
    templates: gitrust_core::workspaces::RepositoryTemplates,
    clone_picker: Option<ClonePicker>,
    clone_pending: bool,
}

impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Form")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Form {
    fn new(kind: FormKind) -> Self {
        Self {
            kind,
            path: String::new(),
            chosen: None,
            name: String::new(),
            suggested: String::new(),
            branch: String::new(),
            url: String::new(),
            auth: super::remotes::AuthFields::default(),
            templates: gitrust_core::workspaces::RepositoryTemplates::default(),
            clone_picker: None,
            clone_pending: false,
        }
    }

    fn destination(&self) -> Option<PathBuf> {
        if self.path.is_empty() {
            return None;
        }
        let path = self
            .chosen
            .clone()
            .unwrap_or_else(|| PathBuf::from(&self.path));
        if self.kind == FormKind::Open
            || (self.kind == FormKind::Clone && !self.github_source() && self.name.is_empty())
        {
            return Some(path);
        }
        let name = Path::new(&self.name);
        if !matches!(name.components().next(), Some(Component::Normal(_)))
            || name.components().count() != 1
            || name.file_name().and_then(|value| value.to_str()) != Some(self.name.as_str())
        {
            return None;
        }
        Some(path.join(name))
    }

    fn action(&self, github: &github::View) -> Option<RepositoryAction> {
        let destination = self.destination()?;
        match self.kind {
            FormKind::Open => Some(RepositoryAction::Open(destination)),
            FormKind::Create => Some(RepositoryAction::Create {
                destination,
                branch: self.branch.clone(),
                templates: self.templates.clone(),
            }),
            FormKind::Clone if self.github_source() => self
                .clone_picker
                .as_ref()?
                .action(destination, github)
                .map(RepositoryAction::Github),
            FormKind::Clone => (!self.url.trim().is_empty()).then(|| RepositoryAction::Clone {
                destination,
                url: self.url.trim().to_owned(),
            }),
        }
    }

    fn github_source(&self) -> bool {
        self.clone_picker
            .as_ref()
            .is_some_and(|picker| picker.source == CloneSource::Github)
    }

    fn suggest_name(&mut self, name: &str) {
        if self.name.is_empty() || self.name == self.suggested {
            name.clone_into(&mut self.name);
            self.suggested.clone_from(&self.name);
        }
    }

    fn suggest(&mut self) {
        let url = self.url.trim().trim_end_matches('/');
        let name = url.rsplit(['/', ':']).next().unwrap_or("");
        let name = name.strip_suffix(".git").unwrap_or(name);
        if name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            let suggested = name.to_owned();
            self.suggest_name(&suggested);
        }
    }
}

pub(super) struct WorkspaceLayout<'a> {
    pub(super) github_profile: Option<&'a gitrust_core::github::Profile>,
    pub tab: Tab,
    pub has_changes: bool,
    pub readable: bool,
    pub sidebar_width: Option<f32>,
    pub delta: f32,
    pub language: Language,
    pub palette: Palette,
}

impl WorkspaceLayout<'_> {
    pub(super) fn tabs(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        let tabs = [
            (Tab::Changes, l.text(Text::Changes)),
            (Tab::History, l.text(Text::History)),
        ];
        c::full_width_tabs(
            ui,
            &mut self.tab,
            if self.has_changes { &tabs } else { &tabs[1..] },
            p,
        );
        ui.separator();
    }
}

pub(super) fn single_pane(ui: &Ui) -> bool {
    ui.available_width() < 500.0 || ui.available_height() < 223.0
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum BranchTab {
    #[default]
    Branches,
    PullRequests,
}

#[derive(Default)]
struct BranchPulls {
    context: Option<(github::AccountId, RepositoryKey)>,
    check_scope: Option<(RepositoryKey, String)>,
}

impl std::fmt::Debug for BranchPulls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BranchPulls")
    }
}

impl BranchPulls {
    fn show(
        &mut self,
        ui: &mut Ui,
        view: &github::View,
        l: Language,
        p: Palette,
    ) -> Option<github::Action> {
        let (account, repo) = view.active.zip(view.workspace_repo.as_ref())?;
        let context = Some((account, repo.clone()));
        let scoped = view.pull_repository.as_ref() == Some(repo)
            && view.pull_filter == github::PullFilter::Open;
        if self.context != context && !view.busy {
            self.context = context;
            self.check_scope = None;
            if !scoped {
                return Some(github::Action::Pulls {
                    repository: repo.clone(),
                    state: github::PullFilter::Open,
                    page: 1,
                });
            }
        }
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            let load = |page| github::Action::Pulls {
                repository: repo.clone(),
                state: github::PullFilter::Open,
                page,
            };
            if ui
                .add_enabled(!view.busy, Button::new(l.local("Refresh", "Atualizar")))
                .clicked()
            {
                action = Some(load(1));
            }
            if let Some(page) = view.pull_page.filter(|_| scoped)
                && ui
                    .add_enabled(
                        !view.busy,
                        Button::new(l.local("Next page", "Próxima página")),
                    )
                    .clicked()
            {
                action = Some(load(page));
            }
        });
        if view.busy {
            c::loading(ui, l.local("Loading GitHub…", "Carregando GitHub…"), None);
        } else if scoped {
            if view.pulls.is_empty() {
                ui.label(l.local("No open pull requests.", "Nenhum pull request aberto."));
            }
            action = self.rows(ui, view, repo, l, p).or(action);
        } else if let Some(notice) = view.notice {
            ui.label(super::github::notice(notice, l));
        }
        action
    }

    fn rows(
        &mut self,
        ui: &mut Ui,
        view: &github::View,
        repo: &RepositoryKey,
        l: Language,
        p: Palette,
    ) -> Option<github::Action> {
        let mut action = None;
        ScrollArea::vertical()
            .id_salt("branch-pull-requests")
            .max_height(185.0)
            .show_rows(ui, 28.0, view.pulls.len(), |ui, rows| {
                for index in rows {
                    let pull = &view.pulls[index];
                    ui.push_id(pull.number, |ui| {
                        ui.horizontal(|ui| {
                            let repository =
                                pull.head_repository.clone().unwrap_or_else(|| repo.clone());
                            let current = view.check_scope.as_ref().is_some_and(|(key, sha)| {
                                key == &repository && sha == &pull.revision
                            });
                            let (label, color) = view
                                .checks
                                .as_deref()
                                .filter(|_| current)
                                .map_or(("CI", p.text), |checks| ci_status(checks, l, p));
                            if ui
                                .button(RichText::new(label).color(color))
                                .on_hover_text(l.local("Load CI checks", "Consultar checks de CI"))
                                .clicked()
                            {
                                self.check_scope =
                                    Some((repository.clone(), pull.revision.clone()));
                                action = Some(github::Action::Checks {
                                    repository,
                                    revision: pull.revision.clone(),
                                });
                            }
                            if c::link(ui, l.local("Open on GitHub", "Abrir no GitHub")).clicked() {
                                action = Some(github::Action::Open(repo.pull_browser(pull.number)));
                                ui.close();
                            }
                            ui.add(
                                egui::Label::new(format!("#{} {}", pull.number, pull.title))
                                    .truncate(),
                            );
                        });
                    });
                }
            });
        action
    }

    fn checks<'a>(&self, view: &'a github::View) -> Option<&'a [github::Check]> {
        view.checks.as_deref().filter(|_| {
            view.check_scope.is_some() && view.check_scope == self.check_scope && !view.workflows
        })
    }
}

fn ci_status(checks: &[github::Check], l: Language, p: Palette) -> (&'static str, egui::Color32) {
    if checks.is_empty() {
        (l.local("No CI checks", "Sem checks de CI"), p.muted)
    } else if checks.iter().any(|check| {
        matches!(
            check.conclusion.as_deref(),
            Some(
                "failure"
                    | "error"
                    | "cancelled"
                    | "timed_out"
                    | "action_required"
                    | "startup_failure"
                    | "stale"
            )
        )
    }) {
        (l.local("CI failed", "CI falhou"), p.warning)
    } else if checks.iter().any(|check| check.conclusion.is_none()) {
        (l.local("CI pending", "CI pendente"), p.muted)
    } else {
        (l.local("CI passed", "CI passou"), p.success)
    }
}

#[derive(Debug, Default)]
pub(super) struct ManagerUi {
    pub(super) view: RepositoryView,
    pub(super) sidebar_width: Option<f32>,
    pub(super) saved_sidebar: Option<f32>,
    shared_diff: crate::diff::DiffMode,
    pub(super) fetch: super::fetch::FetchState,
    pub(super) reduce_motion: bool,
    query: String,
    changes: super::changes::ChangesUi,
    pub(super) navigation: super::navigation::NavigationUi,
    pub(super) remotes: super::remotes::RemoteUi,
    pub(super) github: super::github::GithubUi,
    branch_tab: BranchTab,
    branch_pulls: BranchPulls,
    form: Option<Form>,
    clone_generation: u64,
    forget: Option<PathBuf>,
    action: Option<RepositoryAction>,
    ssh_passphrase: gitrust_core::secrets::SecretString,
    ssh_prompt_id: Option<u64>,
    local_busy_since: Option<f64>,
}

impl ManagerUi {
    #[cfg(test)]
    pub(super) fn is_clone_form(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| form.kind == FormKind::Clone)
    }

    pub(super) fn open_form(&mut self, kind: FormKind) {
        let mut form = Form::new(kind);
        if kind == FormKind::Clone {
            self.clone_generation = self.clone_generation.wrapping_add(1);
            form.clone_picker = Some(ClonePicker::new(&self.view.github, self.clone_generation));
        }
        self.form = Some(form);
    }

    pub(super) fn send(&mut self, message: RepositoryAction) {
        self.action = Some(message);
    }

    pub(super) fn usable(&self) -> bool {
        self.view.git_available
            && self.view.remotes.as_ref().is_none_or(|view| !view.busy)
            && matches!(self.view.activity, Activity::Idle | Activity::Inspecting)
            && self
                .view
                .changes
                .as_ref()
                .is_none_or(|changes| !changes.busy)
    }

    pub(super) fn idle(&self) -> bool {
        self.usable() && self.view.activity == Activity::Idle
    }

    pub(super) fn title(&self, l: Language) -> String {
        self.view.active.as_ref().map_or_else(
            || l.text(Text::NoRepositoryShort).to_owned(),
            |workspace| filename(&workspace.path),
        )
    }

    pub(super) fn popup(&mut self, ui: &mut Ui, p: Palette, l: Language) {
        ui.set_width((ui.ctx().content_rect().width() - 24.0).clamp(160.0, 310.0));
        c::search(ui, Id::unique("repository-search"), l, p, &mut self.query);
        ui.separator();
        let search = self.query.trim().to_lowercase();
        self.recents(
            ui,
            &search,
            p,
            l,
            (ui.ctx().content_rect().height() * 0.42).clamp(50.0, 220.0),
        );
        ui.separator();
        self.form_buttons(ui, l);
    }

    pub(super) fn workspace(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        l: Language,
        delta: f32,
    ) -> Option<Command> {
        let mut command = None;
        if self.real_changes(ui, p, l, delta, &mut command) {
            return command;
        }
        ScrollArea::vertical()
            .id_salt("repository-workspace")
            .show(ui, |ui| {
                if let Some(issue) = self.view.issue {
                    let message = match &self.view.issue_detail {
                        Some(detail) => format!("{} ({detail})", issue_text(l, issue)),
                        None => issue_text(l, issue).to_owned(),
                    };
                    c::notice(
                        ui,
                        l.local("Repository management", "Gerenciamento de repositórios"),
                        &message,
                        if issue == WorkspaceIssue::Cancelled {
                            p.muted
                        } else {
                            p.error
                        },
                        p,
                    );
                }
                if self.view.storage_issue {
                    ui.colored_label(
                        p.warning,
                        l.local(
                            "Local preferences or recents could not be loaded or saved.",
                            "Não foi possível ler ou salvar preferências ou recentes.",
                        ),
                    );
                }
                if Self::activity(ui, &self.view, l) {
                    self.send(RepositoryAction::Cancel);
                }
                if let Some(workspace) = self.view.active.clone() {
                    if self.view.activity != Activity::Idle {
                        ui.separator();
                    }
                    self.summary(ui, p, l, &workspace);
                } else {
                    self.empty_landing(ui, p, l);
                }
            });
        None
    }

    pub(super) fn pending_push(&self) -> Option<(&Remote, u64)> {
        match self.toolbar_remote()? {
            ToolbarRemote::Push(remote, ahead) => Some((remote, ahead)),
            ToolbarRemote::Pull(..) | ToolbarRemote::Diverged(..) => None,
        }
    }

    pub(super) fn toolbar_remote(&self) -> Option<ToolbarRemote<'_>> {
        let view = self.view.remotes.as_ref()?;
        let (ahead, behind) = view.ahead_behind?;
        let (upstream, _) = view.upstream.as_ref()?;
        if (ahead == 0 && behind == 0)
            || view.current.is_none()
            || view.rebase.in_progress()
            || self.view.active.as_ref()?.changes.is_none()
        {
            return None;
        }
        let remote = view
            .entries
            .iter()
            .find(|remote| &remote.name == upstream)?;
        match (ahead > 0, behind > 0) {
            (true, false) if remote.push.is_some() => Some(ToolbarRemote::Push(remote, ahead)),
            (false, true) if remote.fetch.is_some() => Some(ToolbarRemote::Pull(remote, behind)),
            (true, true) if remote.fetch.is_some() => {
                Some(ToolbarRemote::Diverged(remote, ahead, behind))
            }
            _ => None,
        }
    }

    pub(super) fn remote_dialog(&self, action: Command) -> Option<RemoteDialog> {
        let view = self.view.remotes.as_ref()?;
        let active = self.view.active.as_ref()?;
        if !self.usable() || self.view.activity != Activity::Idle {
            return None;
        }
        let remote = match (action, self.toolbar_remote()) {
            (Command::Push, Some(ToolbarRemote::Push(remote, _)))
            | (
                Command::Pull,
                Some(ToolbarRemote::Pull(remote, _) | ToolbarRemote::Diverged(remote, ..)),
            ) => Some(remote),
            _ => None,
        }
        .or_else(|| self.remotes.selected(view))?;
        let tracked = view
            .upstream
            .as_ref()
            .is_some_and(|(name, _)| name == &remote.name);
        match action {
            Command::Pull
                if active.changes.is_some()
                    && !view.rebase.in_progress()
                    && tracked
                    && remote.fetch.is_some() =>
            {
                Some(RemoteDialog::Pull(remote.clone()))
            }
            Command::Push
                if active.changes.is_some()
                    && !view.rebase.in_progress()
                    && view.current.is_some()
                    && remote.push.is_some() =>
            {
                Some(RemoteDialog::Push(remote.clone()))
            }
            _ => None,
        }
    }

    pub(super) fn fetch_target(&self) -> Option<&Remote> {
        let view = self.view.remotes.as_ref()?;
        view.entries
            .iter()
            .find(|remote| remote.name == "origin")
            .or_else(|| self.remotes.selected(view))
    }

    pub(super) fn can_fetch(&self) -> bool {
        !matches!(self.fetch, super::fetch::FetchState::Fetching { .. })
            && self.idle()
            && self.view.active.is_some()
            && !self.view.github.busy
            && self
                .fetch_target()
                .is_some_and(|remote| remote.fetch.is_some())
    }

    pub(super) fn fetch_intent(&self) -> Option<RemoteIntent> {
        if !self.can_fetch() {
            return None;
        }
        let view = self.view.remotes.as_ref()?;
        let remote = self.fetch_target()?;
        let endpoint = remote.fetch.as_deref()?;
        Some(RemoteIntent {
            version: view.version,
            action: RemoteAction::Fetch(vec![remote.name.clone()], self.endpoint_auth(endpoint)),
        })
    }

    fn endpoint_auth(&self, endpoint: &str) -> Auth {
        let github = &self.view.github;
        let linked = github.workspace_account.is_some()
            && RepositoryKey::from_https(endpoint)
                .as_ref()
                .is_some_and(|repo| Some(repo) == github.workspace_repo.as_ref());
        Auth {
            credential: if linked {
                Credential::LinkedAccount
            } else {
                Credential::Anonymous
            },
            ..Auth::default()
        }
    }

    pub(super) fn start_remote(&mut self, command: Command) {
        let Some(dialog) = self.remote_dialog(command) else {
            return;
        };
        let Some(view) = self.view.remotes.as_ref() else {
            return;
        };
        if let RemoteDialog::Push(remote) = &dialog
            && let Some((name, branch)) = &view.upstream
            && name == &remote.name
            && let Some(endpoint) = &remote.push
        {
            self.send(RepositoryAction::Remote(RemoteIntent {
                version: view.version,
                action: RemoteAction::Push {
                    remote: name.clone(),
                    branch: branch.clone(),
                    track: false,
                    auth: self.endpoint_auth(endpoint),
                },
            }));
        } else {
            self.remotes.open(view, dialog);
        }
    }

    pub(super) fn can_publish(&self) -> bool {
        self.view.remotes.is_some()
            && self.view.github.workspace.is_some()
            && !self.view.github.busy
            && self
                .view
                .active
                .as_ref()
                .is_some_and(|active| active.changes.is_some())
    }

    pub(super) fn focus(&mut self, action: Command) {
        if (action, self.navigation.tab) == (Command::Find, Tab::History) {
            self.navigation.focus_search();
        } else {
            self.navigation.tab = Tab::Changes;
            self.changes.focus(action == Command::Summary);
        }
    }

    pub(super) fn confirm_forget(&mut self) {
        self.forget = self.view.active.as_ref().map(|active| active.path.clone());
    }

    pub(super) fn discard_all(&mut self) {
        if let Some(view) = &self.view.changes {
            use gitrust_core::changes::{ChangeSide, ChangesCommand, ChangesIntent};
            let keys: Vec<_> = view
                .rows
                .iter()
                .filter(|row| row.key.side != ChangeSide::Conflict)
                .map(|row| row.key.clone())
                .collect();
            if !keys.is_empty() {
                self.navigation.tab = Tab::Changes;
                self.send(RepositoryAction::Changes(ChangesIntent {
                    version: view.version,
                    command: ChangesCommand::ReviewDiscard(keys),
                }));
            }
        }
    }

    pub(super) fn open_desktop_target(&mut self, action: Command) {
        if let Some(workspace) = &self.view.active {
            let path = workspace.path.clone();
            let action = match action {
                Command::Terminal => RepositoryAction::OpenDesktopTool {
                    tool: DesktopTool::Terminal,
                    path,
                },
                Command::Editor => RepositoryAction::OpenDesktopTool {
                    tool: DesktopTool::Editor,
                    path,
                },
                _ => RepositoryAction::Reveal(path),
            };
            self.send(action);
        }
    }

    pub(super) fn remote_popup(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        if let Some(view) = &self.view.remotes {
            self.remotes
                .popup(ui, view, self.view.changes.is_some(), l, p);
        } else {
            ui.label(l.local("Loading remotes…", "Carregando remotes…"));
        }
    }

    pub(super) fn branch_popup(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        ui.set_width((ui.ctx().content_rect().width() - 24.0).clamp(175.0, 410.0));
        let github = &self.view.github;
        if github.workspace_repo.is_some() && github.active.is_some() {
            c::tabs(
                ui,
                &mut self.branch_tab,
                &[
                    (BranchTab::Branches, l.local("Branches", "Branches")),
                    (
                        BranchTab::PullRequests,
                        l.local("Pull Requests", "Pull requests"),
                    ),
                ],
                p,
            );
            if self.branch_tab == BranchTab::PullRequests {
                let request = self.branch_pulls.show(ui, github, l, p);
                if let Some(checks) = self.branch_pulls.checks(github) {
                    self.github.check_rows(ui, checks, l);
                }
                self.action = request
                    .map(RepositoryAction::Github)
                    .or_else(|| self.github.take_action())
                    .or(self.action.take());
                return;
            }
        }
        if let Some(view) = self.view.navigation.as_ref() {
            if let Some(action) = self.navigation.branch_picker(
                ui,
                view,
                self.view.changes.is_some() && self.idle(),
                l,
                p,
            ) {
                self.action = Some(RepositoryAction::Navigate(action));
            }
        } else {
            ui.label(l.local("Loading local branches…", "Carregando branches locais…"));
        }
        if let Some(branch) = self.navigation.remote_delete.take()
            && let Some(view) = self.view.remotes.as_ref()
            && let Some(remote) = view.entries.iter().find(|remote| {
                let prefix = format!("refs/remotes/{}/", remote.name);
                remote.push.is_some() && branch.name.starts_with(prefix.as_bytes())
            })
        {
            self.remotes.open(
                view,
                super::remotes::Dialog::DeleteBranch(remote.clone(), branch),
            );
        }
        if let Some(url) = self
            .view
            .github
            .workspace_repo
            .as_ref()
            .zip(self.view.github.workspace_branch.as_deref())
            .and_then(|(repo, branch)| repo.branch_browser(branch))
            && c::link(ui, l.local("View branch on GitHub", "Ver branch no GitHub")).clicked()
        {
            self.send(RepositoryAction::Github(github::Action::Open(url)));
            ui.close();
        }
    }

    #[allow(clippy::too_many_lines)] // Keep workspace action priority and tab rendering together.
    fn real_changes(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        l: Language,
        delta: f32,
        command: &mut Option<Command>,
    ) -> bool {
        if self.view.active.is_none() {
            return false;
        }
        let changes = self.view.changes.as_ref();
        let navigation = self.view.navigation.as_ref();
        if changes.is_none() && navigation.is_none() {
            return false;
        }
        if changes.is_none() && self.navigation.tab == Tab::Changes {
            self.navigation.tab = Tab::History;
        }
        self.workspace_operations(ui, p, l);
        if let Some(account) = self.remotes.reconnect.take() {
            self.github.reconnect(&self.view.github, account);
            *command = Some(Command::GithubWorkspace);
        }
        let Some(workspace) = self.view.active.as_ref() else {
            return false;
        };
        let changes = self.view.changes.as_ref();
        let navigation = self.view.navigation.as_ref();
        let priority = self.action.take();
        let github = &self.view.github;
        let account_id = github.workspace_account.or(github.active);
        let mut layout = WorkspaceLayout {
            github_profile: github
                .accounts
                .iter()
                .find(|account| Some(account.id) == account_id)
                .filter(|account| account.connection != gitrust_core::github::Connection::Reconnect)
                .map(|account| &account.profile),
            tab: self.navigation.tab,
            has_changes: changes.is_some(),
            readable: self.idle() && priority.is_none(),
            sidebar_width: None,
            delta,
            language: l,
            palette: p,
        };
        let shown_tab = self.navigation.tab;
        self.changes.diff_mode = self.shared_diff;
        self.navigation.mode = self.shared_diff;
        match shown_tab {
            Tab::Overview => {
                self.action = priority;
                return false;
            }
            Tab::History => {
                if let Some(view) = navigation {
                    if let Some(url) = view
                        .details
                        .as_ref()
                        .zip(github.workspace_repo.as_ref())
                        .and_then(|(details, repo)| repo.commit_browser(&details.revision.id))
                        && c::link(ui, l.local("View commit on GitHub", "Ver commit no GitHub"))
                            .clicked()
                    {
                        self.action = Some(RepositoryAction::Github(github::Action::Open(url)));
                    }
                    if let Some(action) =
                        self.navigation
                            .history(ui, view, changes.is_some(), l, p, &mut layout)
                    {
                        if matches!(
                            action.command,
                            gitrust_core::navigation::NavigationCommand::Amend(_)
                        ) {
                            self.navigation.tab = Tab::Changes;
                        }
                        self.action = Some(RepositoryAction::Navigate(action));
                    }
                } else {
                    layout.tabs(ui, l, p);
                    c::loading(
                        ui,
                        l.local("Loading history…", "Carregando histórico…"),
                        None,
                    );
                }
            }
            Tab::Changes => {
                let pending_push = self.pending_push().map(|(remote, count)| {
                    (
                        remote.name.clone(),
                        count,
                        self.remote_dialog(Command::Push).is_some(),
                    )
                });
                if let Some(changes) = changes
                    && let Some(intent) = self.changes.show(
                        ui,
                        workspace,
                        changes,
                        self.view.activity == Activity::Idle
                            && navigation.is_none_or(|view| !view.busy)
                            && self.view.remotes.as_ref().is_none_or(|view| !view.busy),
                        &mut layout,
                        |ui| {
                            *command = landing::clean_workspace(
                                ui,
                                p,
                                l,
                                &self.view,
                                pending_push.as_ref().map(|(name, count, enabled)| {
                                    (name.as_str(), *count, *enabled)
                                }),
                            );
                        },
                    )
                {
                    self.action = Some(RepositoryAction::Changes(intent));
                }
            }
        }
        self.shared_diff = if shown_tab == Tab::Changes {
            self.changes.diff_mode
        } else {
            self.navigation.mode
        };
        if priority.is_some() {
            *command = None;
            self.action = priority;
        }
        if self.navigation.tab != layout.tab {
            self.navigation.tab = layout.tab;
            ui.ctx().request_repaint();
        }
        self.sync_sidebar_width(ui, layout.sidebar_width);
        true
    }

    fn sync_sidebar_width(&mut self, ui: &Ui, width: Option<f32>) {
        self.saved_sidebar = width.or(self.saved_sidebar);
        if self.sidebar_width.zip(width).map_or(
            self.sidebar_width.is_some() != width.is_some(),
            |(previous, current)| (previous - current).abs() > 0.5,
        ) {
            self.sidebar_width = width;
            ui.ctx()
                .request_discard("align toolbar with resized sidebar");
        }
    }

    fn show_local_busy(&mut self, ui: &Ui, local_busy: bool) -> bool {
        const LOCAL_BUSY_SHOW_DELAY_SECS: f64 = 0.25;
        if !local_busy {
            self.local_busy_since = None;
            return false;
        }
        let now = ui.ctx().input(|input| input.time);
        let since = *self.local_busy_since.get_or_insert(now);
        let elapsed = (now - since).max(0.0);
        if elapsed >= LOCAL_BUSY_SHOW_DELAY_SECS {
            true
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    LOCAL_BUSY_SHOW_DELAY_SECS - elapsed,
                ));
            false
        }
    }

    fn workspace_operations(&mut self, ui: &mut Ui, p: Palette, l: Language) {
        let Some(safety) = self.view.active.as_ref().map(|workspace| workspace.safety) else {
            self.local_busy_since = None;
            return;
        };
        let local_busy = self.view.changes.as_ref().is_some_and(|view| view.busy)
            || self.view.navigation.as_ref().is_some_and(|view| view.busy);
        let show_local_busy = self.show_local_busy(ui, local_busy);
        let Some(workspace) = &self.view.active else {
            return;
        };
        let navigation = self.view.navigation.as_ref();
        let remotes = self.view.remotes.as_ref();
        let changes_warning = (self.navigation.tab == Tab::Changes && !show_local_busy)
            .then(|| super::changes::notice(self.view.changes.as_ref()?, l))
            .flatten()
            .and_then(|(success, message)| (!success).then_some(message));
        let provisioning = self.navigation.tab != Tab::Overview
            && self.view.destination.is_some()
            && !matches!(self.view.activity, Activity::Idle | Activity::Trust);
        let show_safety = safety.has_lfs || safety.has_submodules || safety.skipped_hooks > 0;
        let show_remote_status = remotes.is_some_and(|view| {
            super::remotes::has_status(view)
                && !(view.busy && matches!(self.fetch, super::fetch::FetchState::Fetching { .. }))
        });
        if show_local_busy
            || provisioning
            || changes_warning.is_some()
            || self.view.issue.is_some()
            || show_safety
            || navigation.is_some_and(super::navigation::has_status)
            || show_remote_status
        {
            egui::Panel::bottom("workspace-operation-status")
                .resizable(false)
                .exact_size(76.0)
                .frame(c::panel(p.surface, 4))
                .show(ui, |ui| {
                    ScrollArea::vertical().show(ui, |ui| {
                        if show_local_busy {
                            ui.horizontal_wrapped(|ui| {
                                c::loading(ui, l.local("Working…", "Processando…"), None);
                                if ui.button(l.text(Text::Cancel)).clicked() {
                                    self.action = Some(RepositoryAction::Cancel);
                                }
                            });
                        }
                        if provisioning && Self::activity(ui, &self.view, l) {
                            self.action = Some(RepositoryAction::Cancel);
                        }
                        if let Some(message) = changes_warning {
                            ui.colored_label(p.warning, message);
                        }
                        if let Some(issue) = self.view.issue {
                            let message = match &self.view.issue_detail {
                                Some(detail) => format!("{} ({detail})", issue_text(l, issue)),
                                None => issue_text(l, issue).to_owned(),
                            };
                            ui.colored_label(p.error, message);
                        }
                        Self::safety_notices(ui, safety, p, l);
                        if let Some(view) = navigation
                            && let Some(action) = self.navigation.status(ui, view, l, p)
                        {
                            self.action = Some(RepositoryAction::Navigate(action));
                        }
                        if let Some(view) = remotes.filter(|_| show_remote_status)
                            && let Some(action) = self.remotes.status(
                                ui,
                                view,
                                self.view.progress,
                                &self.view.github,
                                l,
                                p,
                            )
                        {
                            self.action = Some(action);
                        }
                    });
                });
        }
        if let Some(view) = navigation
            && let Some(action) = self.navigation.dialog(ui, view, &workspace.checkout, l, p)
        {
            self.action = Some(RepositoryAction::Navigate(action));
        }
        if let Some(view) = remotes
            && let Some(action) =
                self.remotes
                    .dialog(ui, view, self.view.github.workspace_account.is_some(), l, p)
        {
            self.action = Some(action);
        }
    }

    fn safety_notices(
        ui: &mut Ui,
        safety: gitrust_core::workspaces::RepositorySafety,
        p: Palette,
        l: Language,
    ) {
        if safety.has_lfs {
            ui.colored_label(
                p.warning,
                l.local(
                    "Git LFS detected: write operations and pushes are disabled to prevent pointer corruption.",
                    "Git LFS detectado: gravações e envios estão desabilitados para evitar corrupção de ponteiros.",
                ),
            );
        }
        if safety.has_submodules {
            ui.colored_label(
                p.warning,
                l.local(
                    "Git submodules detected: submodule entries are read-only.",
                    "Submódulos Git detectados: entradas de submódulo estão em modo somente leitura.",
                ),
            );
        }
        if safety.skipped_hooks > 0 {
            let count = safety.skipped_hooks;
            let message = match l {
                Language::English => {
                    if count == 1 {
                        "1 local Git hook detected and skipped for security.".to_owned()
                    } else {
                        format!("{count} local Git hooks detected and skipped for security.")
                    }
                }
                Language::Portuguese => {
                    if count == 1 {
                        "1 hook Git local detectado e ignorado por segurança.".to_owned()
                    } else {
                        format!("{count} hooks Git locais detectados e ignorados por segurança.")
                    }
                }
            };
            ui.colored_label(p.muted, message);
        }
    }

    fn summary(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        l: Language,
        workspace: &gitrust_core::workspaces::Workspace,
    ) {
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(filename(&workspace.path)).heading()).wrap());
        ui.add(
            egui::Label::new(RichText::new(workspace.path.to_string_lossy()).color(p.muted)).wrap(),
        );
        let checkout = match &workspace.checkout {
            Checkout::Branch(name) => format!("{} {name}", l.text(Text::Branch)),
            Checkout::Unborn(name) => {
                format!("{name} · {}", l.local("No commits yet", "Sem commits"))
            }
            Checkout::Detached(id) => {
                format!("{} · {id}", l.local("Detached HEAD", "HEAD destacado"))
            }
        };
        ui.add(egui::Label::new(checkout).wrap());
        if self.view.activity == Activity::Inspecting {
            ui.label(l.local(
                "Showing the last completed inspection.",
                "Exibindo a última inspeção concluída.",
            ));
        }
        ui.add_space(10.0);
        if let Some(changes) = workspace.changes {
            ui.label(l.local("Working tree", "Árvore de trabalho"));
            ui.horizontal_wrapped(|ui| {
                for (label, count) in [
                    (l.local("Staged", "No index"), changes.staged),
                    (l.local("Modified", "Modificados"), changes.unstaged),
                    (l.local("Untracked", "Não rastreados"), changes.untracked),
                    (l.local("Conflicted", "Conflitos"), changes.conflicted),
                ] {
                    c::badge(ui, &format!("{label} {count}"), p.text, p.elevated);
                }
                if workspace.safety.is_shallow {
                    c::badge(
                        ui,
                        l.local("Shallow clone", "Clone raso"),
                        p.warning,
                        p.elevated,
                    );
                }
            });
            Self::safety_notices(ui, workspace.safety, p, l);
        } else {
            ui.label(l.local("Bare repository", "Repositório bare"));
            Self::safety_notices(ui, workspace.safety, p, l);
        }
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.view.activity == Activity::Idle,
                    Button::new(l.local("Refresh", "Atualizar")),
                )
                .clicked()
            {
                self.send(RepositoryAction::Refresh);
            }
            if ui
                .button(l.local("Show in file manager", "Mostrar no gerenciador de arquivos"))
                .clicked()
            {
                self.send(RepositoryAction::Reveal(workspace.path.clone()));
            }
            if let Some(repo) = &self.view.github.workspace_repo
                && c::link(
                    ui,
                    l.local("View repository on GitHub", "Ver repositório no GitHub"),
                )
                .clicked()
            {
                self.send(RepositoryAction::Github(github::Action::Open(
                    repo.browser(),
                )));
            }
        });
        if !self.view.watching {
            ui.label(
                RichText::new(l.local(
                    "Updates on window focus or manual refresh.",
                    "Atualiza ao recuperar o foco da janela ou manualmente.",
                ))
                .small()
                .color(p.muted),
            );
        }
    }

    fn recents(&mut self, ui: &mut Ui, search: &str, p: Palette, l: Language, height: f32) {
        let active = self.view.active.as_ref().map(|workspace| &workspace.path);
        let enabled = self.usable();
        let mut clicked = None;
        let remove = l.local("Remove", "Remover");
        let font = egui::TextStyle::Body.resolve(ui.style());
        let remove_width = ui
            .fonts_mut(|fonts| fonts.layout_no_wrap(remove.into(), font, p.text).size().x)
            + 2.0 * ui.spacing().button_padding.x;
        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            let mut matches = 0;
            for (group, paths) in repository_groups(&self.view.recent.paths) {
                let mut heading = Some(group);
                for path in paths {
                    let name = filename(path);
                    let full = path.to_string_lossy();
                    if !search.is_empty()
                        && !name.to_lowercase().contains(search)
                        && !full.to_lowercase().contains(search)
                    {
                        continue;
                    }
                    matches += 1;
                    if let Some(group) = heading.take() {
                        ui.label(RichText::new(group).small().color(p.muted));
                    }
                    ui.horizontal(|ui| {
                        let width =
                            (ui.available_width() - remove_width - ui.spacing().item_spacing.x)
                                .max(0.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(width);
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                let selected = active == Some(path);
                                let label = if selected {
                                    format!("{name} · {}", l.local("Active", "Ativo"))
                                } else if self.view.unavailable.contains(path) {
                                    format!("{name} · {}", l.local("Unavailable", "Indisponível"))
                                } else {
                                    name
                                };
                                ui.add_enabled_ui(enabled, |ui| {
                                    let response = c::menu_choice(ui, &label, selected, p)
                                        .on_hover_text(full.as_ref());
                                    if response.clicked() {
                                        clicked = Some(RepositoryAction::Open(path.clone()));
                                        ui.close_kind(egui::UiKind::Menu);
                                    }
                                    clicked =
                                        recent_context_menu(&response, path, l).or(clicked.take());
                                });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(full.as_ref()).small().color(p.muted),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        if ui
                            .small_button(remove)
                            .on_hover_text(
                                l.local("Remove only the saved entry", "Remover apenas da lista"),
                            )
                            .clicked()
                        {
                            clicked = Some(RepositoryAction::Forget(path.clone()));
                        }
                    });
                }
            }
            if matches == 0 {
                ui.label(l.local("No matching repositories", "Nenhum repositório encontrado"));
            }
        });
        if let Some(action) = clicked {
            self.send(action);
        }
    }

    fn form_buttons(&mut self, ui: &mut Ui, l: Language) {
        ui.add_enabled_ui(self.usable(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = l.local("Add local repository", "Adicionar repositório local");
                for (response, kind) in [
                    (ui.button(label), FormKind::Open),
                    (ui.button(l.local("Create", "Criar")), FormKind::Create),
                    (ui.button(l.local("Clone", "Clonar")), FormKind::Clone),
                ] {
                    if response.clicked() {
                        self.open_form(kind);
                        ui.close_kind(egui::UiKind::Menu);
                    }
                }
            });
        });
    }

    fn activity(ui: &mut Ui, view: &RepositoryView, l: Language) -> bool {
        let message = match view.activity {
            Activity::Starting => l.local("Starting Git services", "Iniciando serviços do Git"),
            Activity::Identifying => l.local("Identifying repository", "Identificando repositório"),
            Activity::Inspecting => l.local("Inspecting repository", "Inspecionando repositório"),
            Activity::Creating => l.local("Creating repository", "Criando repositório"),
            Activity::Cloning => l.local("Cloning repository", "Clonando repositório"),
            Activity::Cancelling => l.local("Cancelling and cleaning up", "Cancelando e limpando"),
            Activity::Idle | Activity::Trust => return false,
        };
        if view.activity == Activity::Inspecting {
            return ui
                .vertical_centered(|ui| {
                    ui.spinner();
                    ui.label(message);
                    ui.button(l.text(Text::Cancel)).clicked()
                })
                .inner;
        }
        let progress = view.progress.map(|progress| {
            let phase = match progress.phase {
                TransferPhase::Counting => l.local("Counting objects", "Contando objetos"),
                TransferPhase::Compressing => l.local("Compressing objects", "Comprimindo objetos"),
                TransferPhase::Receiving => l.local("Receiving objects", "Recebendo objetos"),
                TransferPhase::Resolving => l.local("Resolving deltas", "Resolvendo deltas"),
            };
            (
                format!("{phase} · {}%", progress.percent),
                f32::from(progress.percent) / 100.0,
            )
        });
        c::loading(
            ui,
            progress.as_ref().map_or(message, |(label, _)| label),
            progress.as_ref().map(|(_, value)| *value),
        );
        if let Some(destination) = &view.destination {
            let label = l.local("Destination", "Destino");
            ui.add(egui::Label::new(format!("{label} · {}", destination.display())).wrap());
        }
        matches!(
            view.activity,
            Activity::Identifying | Activity::Creating | Activity::Cloning
        ) && ui.button(l.text(Text::Cancel)).clicked()
    }

    fn ssh_prompt_dialog(&mut self, ui: &Ui, p: Palette, l: Language) -> bool {
        use gitrust_core::remotes::SshPromptKind;

        let prompt_id = self.view.ssh_prompt.as_ref().map(|prompt| prompt.id);
        if self.ssh_prompt_id != prompt_id {
            self.ssh_passphrase = gitrust_core::secrets::SecretString::default();
            self.ssh_prompt_id = prompt_id;
        }
        let Some(prompt) = self.view.ssh_prompt.as_ref() else {
            return false;
        };
        let passphrase = matches!(prompt.kind, SshPromptKind::Passphrase);
        let title = if passphrase {
            l.local("Unlock SSH key", "Desbloquear chave SSH")
        } else {
            l.local("Verify SSH host key", "Verificar chave do servidor SSH")
        };
        let dialog = c::modal(ui, "ssh-approval", p, title, |ui| {
            ui.label(&prompt.host);
            match &prompt.kind {
                SshPromptKind::HostKey { fingerprint } => {
                    ui.monospace(fingerprint);
                    ui.label(l.local(
                        "Verify this fingerprint through a trusted source before saving it to known_hosts.",
                        "Confira esta impressão digital em uma fonte confiável antes de salvá-la em known_hosts.",
                    ));
                }
                SshPromptKind::Passphrase => {
                    ui.add(
                        egui::TextEdit::singleline(&mut *self.ssh_passphrase)
                            .password(true)
                            .hint_text(l.local("SSH key passphrase", "Frase secreta da chave SSH")),
                    );
                }
            }
            ui.horizontal_wrapped(|ui| {
                let cancel = ui.button(l.text(Text::Cancel));
                if ui.memory(|memory| memory.focused().is_none()) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    return Some(false);
                }
                let label = if passphrase {
                    l.local("Unlock", "Desbloquear")
                } else {
                    l.local("Trust and continue", "Confiar e continuar")
                };
                ui.add_enabled(
                    !passphrase || !self.ssh_passphrase.is_empty(),
                    Button::new(label),
                )
                .clicked()
                .then_some(true)
            })
            .inner
        });
        if let Some(accepted) = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false))
        {
            let secret = std::mem::take(&mut self.ssh_passphrase);
            self.send(RepositoryAction::AnswerSsh(
                prompt.id,
                accepted.then_some(secret),
            ));
        }
        true
    }

    fn ownership_dialog(&mut self, ui: &Ui, p: Palette, l: Language) -> bool {
        let Some(path) = self.view.ownership_path.as_ref() else {
            return false;
        };
        let dialog = c::modal(
            ui,
            "git-ownership",
            p,
            l.local(
                "Review repository ownership",
                "Revisar propriedade do repositório",
            ),
            |ui| {
                ui.add(egui::Label::new(path.to_string_lossy()).wrap());
                ui.label(l.local(
                "Git reports dubious ownership. Continue only if you control this exact directory and trust its contents.",
                "O Git detectou propriedade duvidosa. Continue apenas se você controla este diretório e confia no seu conteúdo.",
            ));
                ui.label(l.local(
                    "Approval applies to this gitRUST session and this directory.",
                    "A autorização vale para este diretório durante a sessão do gitRUST.",
                ));
                ui.horizontal_wrapped(|ui| {
                    let cancel = ui.button(l.text(Text::Cancel));
                    if ui.memory(|memory| memory.focused().is_none()) {
                        cancel.request_focus();
                    }
                    if cancel.clicked() {
                        Some(false)
                    } else if c::primary(
                        ui,
                        l.local("Trust this directory", "Confiar neste diretório"),
                        p,
                    )
                    .clicked()
                    {
                        Some(true)
                    } else {
                        None
                    }
                })
                .inner
            },
        );
        if let Some(accepted) = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false))
        {
            self.send(RepositoryAction::AuthorizeOwnership {
                path: path.clone(),
                accepted,
            });
        }
        true
    }

    pub(super) fn dialogs(&mut self, ui: &Ui, p: Palette, l: Language) {
        self.github
            .confirm_external_check(ui, &self.view.github, l, p);
        if let Some(action) = self.github.take_action() {
            self.send(action);
        }
        if self.ssh_prompt_dialog(ui, p, l)
            || self.ownership_dialog(ui, p, l)
            || self.forget_dialog(ui, p, l)
        {
            return;
        }
        if let Some(candidate) = self.view.candidate.clone() {
            let dialog = c::modal(
                ui,
                "workspace-trust",
                p,
                l.local("Trust local metadata?", "Confiar nos metadados locais?"),
                |ui| {
                    let height = (ui.ctx().content_rect().height() - 96.0).max(65.0);
                    ScrollArea::vertical().max_height(height).show(ui, |ui| {
                        if let Some(kind) = self.view.provisioned {
                            ui.label(match kind {
                                ProvisionKind::Create => l.local("Repository created.", "Repositório criado."),
                                ProvisionKind::Clone => l.local("Repository cloned.", "Repositório clonado."),
                            });
                        }
                        ui.add(egui::Label::new(candidate.to_string_lossy()).wrap());
                        ui.label(l.local("Trust this repository only if you control its local Git metadata. Approval is remembered for this repository.",
                    "Confie apenas se você controla os metadados Git locais. A autorização é lembrada para este repositório."));
                        ui.horizontal_wrapped(|ui| {
                        let cancel = ui.button(l.local("Decline", "Recusar"));
                        if ui.memory(|memory| memory.focused().is_none()) {
                            cancel.request_focus();
                        }
                        if cancel.clicked() {
                            return Some(false);
                        }
                        if c::primary(ui, l.local("Trust and open", "Confiar e abrir"), p).clicked()
                        {
                            return Some(true);
                        }
                        None
                        }).inner
                    }).inner
                },
            );
            if let Some(accepted) = dialog
                .inner
                .or_else(|| dialog.should_close().then_some(false))
            {
                self.form = None;
                self.send(RepositoryAction::Authorize {
                    path: candidate,
                    accepted,
                });
            }
        } else if let Some(mut form) = self.form.take() {
            let title = match form.kind {
                FormKind::Open => l.local("Add local repository", "Adicionar repositório local"),
                FormKind::Create => l.local("Create repository", "Criar repositório"),
                FormKind::Clone => l.local("Clone repository", "Clonar repositório"),
            };
            let mut close = false;
            let height = (ui.ctx().content_rect().height() - 96.0).max(65.0);
            let max_width = if form.kind == FormKind::Clone {
                440.0
            } else {
                370.0
            };
            let dialog = c::modal_with_width(ui, "workspace-form", p, title, max_width, |ui| {
                if form.kind == FormKind::Clone {
                    self.form_fields(ui, &mut form, p, l, &mut close);
                } else {
                    ScrollArea::vertical()
                        .id_salt("workspace-form-scroll")
                        .max_height(height)
                        .show(ui, |ui| {
                            self.form_fields(ui, &mut form, p, l, &mut close);
                        });
                }
            });
            if !close && !dialog.should_close() {
                self.form = Some(form);
            } else if form.clone_pending {
                self.send(RepositoryAction::Github(github::Action::Cancel));
            }
        }
    }

    fn forget_dialog(&mut self, ui: &Ui, p: Palette, l: Language) -> bool {
        if let Some(path) = self.forget.take()
            && self
                .view
                .active
                .as_ref()
                .is_some_and(|active| active.path == path)
        {
            let dialog = c::destructive_dialog(
                ui,
                "forget-workspace",
                p,
                l.local("Remove repository?", "Remover repositório?"),
                (
                    l.text(Text::Cancel),
                    l.local("Remove repository", "Remover repositório"),
                ),
                true,
                |ui| {
                    ui.label(filename(&path));
                    ui.label(l.local(
                    "Remove this entry from gitRUST. Its files and Git history stay on disk.",
                    "Remova esta entrada do gitRUST. Os arquivos e o histórico Git ficam no disco.",
                ));
                },
            );
            if dialog.inner.0 {
                self.send(RepositoryAction::Forget(path));
            } else if !dialog.inner.1 && !dialog.should_close() {
                self.forget = Some(path);
            }
            return true;
        }
        false
    }

    fn clone_source(&mut self, ui: &mut Ui, form: &mut Form, l: Language, p: Palette) {
        if let Some(picker) = &mut form.clone_picker {
            picker.tabs(ui, &self.view.github, l, p);
            if picker.source == CloneSource::Github {
                let (request, selection) =
                    picker.github(ui, &self.view.github, &mut self.github, l, p);
                if let Some(selection) = selection {
                    form.suggest_name(&selection);
                }
                if let Some(action) = request
                    .map(RepositoryAction::Github)
                    .or_else(|| self.github.take_action())
                {
                    self.send(action);
                }
                return;
            }
        }
        if field(
            ui,
            "source",
            l.local("HTTPS or SSH URL", "URL HTTPS ou SSH"),
            &mut form.url,
        )
        .changed()
        {
            form.suggest();
        }
    }

    fn form_fields(
        &mut self,
        ui: &mut Ui,
        form: &mut Form,
        p: Palette,
        l: Language,
        close: &mut bool,
    ) {
        if form.kind == FormKind::Clone {
            self.clone_source(ui, form, l, p);
        } else if form.kind == FormKind::Create {
            field(
                ui,
                "branch",
                l.local("Initial branch", "Branch inicial"),
                &mut form.branch,
            );
        }
        let simple_url_clone = form.kind == FormKind::Clone && !form.github_source();
        let path_label = if form.kind == FormKind::Open {
            l.local("Repository or subdirectory", "Repositório ou subdiretório")
        } else if simple_url_clone {
            l.local("Local path", "Caminho local")
        } else {
            l.local("Destination parent directory", "Diretório pai do destino")
        };
        if simple_url_clone {
            if url_clone_path_field(ui, form, path_label, l) {
                self.send(RepositoryAction::BrowseDestination);
            }
        } else if form.kind == FormKind::Clone {
            self.github_clone_path_fields(ui, form, path_label, p, l);
        } else {
            if field(ui, "destination", path_label, &mut form.path).changed() {
                form.chosen = None;
            }
            if ui
                .button(l.local("Browse folders…", "Procurar pastas…"))
                .clicked()
            {
                self.send(if form.kind == FormKind::Open {
                    RepositoryAction::Browse
                } else {
                    RepositoryAction::BrowseDestination
                });
            }
            if form.kind != FormKind::Open {
                field(
                    ui,
                    "project",
                    l.local("New directory name", "Nome do novo diretório"),
                    &mut form.name,
                );
                if let Some(destination) = form.destination() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(destination.to_string_lossy())
                                .small()
                                .color(p.muted),
                        )
                        .wrap(),
                    );
                }
            }
        }
        if form.kind == FormKind::Create {
            template_fields(ui, &mut form.templates, l);
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(l.text(Text::Cancel)).clicked() {
                *close = true;
            }
            let action = (!form.clone_pending)
                .then(|| form.action(&self.view.github))
                .flatten();
            let label = match form.kind {
                FormKind::Open => l.local("Identify", "Identificar"),
                FormKind::Create => l.local("Confirm creation", "Confirmar criação"),
                FormKind::Clone => l.local("Confirm clone", "Confirmar clonagem"),
            };
            if ui
                .add_enabled_ui(action.is_some(), |ui| c::primary(ui, label, p))
                .inner
                .clicked()
                && let Some(action) = action
            {
                form.clone_pending = form.github_source();
                *close = !form.clone_pending;
                self.send(
                    if let RepositoryAction::Clone { destination, url } = action {
                        let auth = form.auth.take(super::remotes::ssh_url(&url));
                        RepositoryAction::CloneRemote {
                            destination,
                            url,
                            auth,
                        }
                    } else {
                        action
                    },
                );
            }
        });
    }

    fn github_clone_path_fields(
        &mut self,
        ui: &mut Ui,
        form: &mut Form,
        path_label: &str,
        p: Palette,
        l: Language,
    ) {
        let label = ui.label(path_label);
        let browse = ui
            .horizontal(|ui| {
                let button_width = 128.0;
                let field_width =
                    (ui.available_width() - button_width - ui.spacing().item_spacing.x).max(120.0);
                let input = ui.add_sized(
                    egui::vec2(field_width, crate::theme::size::CONTROL),
                    egui::TextEdit::singleline(&mut form.path)
                        .id(Id::unique(("workspace-form", "destination")))
                        .hint_text(path_label),
                );
                if input
                    .labelled_by(label.id)
                    .accessible_name(path_label)
                    .on_hover_text(path_label)
                    .changed()
                {
                    form.chosen = None;
                }
                ui.button(l.local("Browse folders…", "Procurar pastas…"))
                    .clicked()
            })
            .inner;
        if browse {
            self.send(RepositoryAction::BrowseDestination);
        }
        field(
            ui,
            "project",
            l.local("New directory name", "Nome do novo diretório"),
            &mut form.name,
        );
        if let Some(destination) = form.destination() {
            ui.add(
                egui::Label::new(
                    RichText::new(destination.to_string_lossy())
                        .small()
                        .color(p.muted),
                )
                .wrap(),
            );
        }
    }
}

fn repository_groups(paths: &[PathBuf]) -> Vec<(String, Vec<&PathBuf>)> {
    let mut groups: Vec<(&Path, Vec<&PathBuf>)> = Vec::new();
    for path in paths {
        let parent = path.parent().unwrap_or(path);
        if let Some((_, entries)) = groups
            .iter_mut()
            .find(|(directory, _)| *directory == parent)
        {
            entries.push(path);
        } else {
            groups.push((parent, vec![path]));
        }
    }
    groups
        .into_iter()
        .map(|(parent, entries)| (filename(parent), entries))
        .collect()
}

fn recent_context_menu(
    response: &egui::Response,
    path: &Path,
    l: Language,
) -> Option<RepositoryAction> {
    let mut action = None;
    response.context_menu(|ui| {
        for (label, command) in [
            (
                l.local("Open repository", "Abrir repositório"),
                RepositoryAction::Open as fn(PathBuf) -> RepositoryAction,
            ),
            (
                l.local("Show in file manager", "Mostrar no gerenciador de arquivos"),
                RepositoryAction::Reveal,
            ),
            (
                l.local("Remove from list", "Remover da lista"),
                RepositoryAction::Forget,
            ),
        ] {
            if ui.button(label).clicked() {
                action = Some(command(path.to_owned()));
                ui.close();
            }
        }
        if ui.button(l.local("Copy path", "Copiar caminho")).clicked() {
            ui.ctx().copy_text(path.to_string_lossy().into_owned());
            ui.close();
        }
    });
    action
}

fn url_clone_path_field(ui: &mut Ui, form: &mut Form, path_label: &str, l: Language) -> bool {
    let label = ui.label(RichText::new(path_label).family(weight()));
    ui.horizontal(|ui| {
        let field_width = (ui.available_width() - 96.0).max(160.0);
        let input = ui.add_sized(
            egui::vec2(field_width, crate::theme::size::CONTROL),
            egui::TextEdit::singleline(&mut form.path).id_salt("destination"),
        );
        if input.labelled_by(label.id).changed() {
            form.chosen = None;
        }
        ui.button(l.local("Choose…", "Escolher…")).clicked()
    })
    .inner
}

fn field(ui: &mut Ui, id: &'static str, label: &str, value: &mut String) -> egui::Response {
    let label_id = ui.label(label).id;
    c::text_field(ui, Id::unique(("workspace-form", id)), label, value).labelled_by(label_id)
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn template_fields(
    ui: &mut Ui,
    templates: &mut gitrust_core::workspaces::RepositoryTemplates,
    l: Language,
) {
    ui.collapsing(
        l.local("Starter files and commit", "Arquivos iniciais e commit"),
        |ui| {
            ui.checkbox(&mut templates.readme, "README.md");
            ui.checkbox(&mut templates.ignore, ".gitignore");
            ui.checkbox(&mut templates.attributes, ".gitattributes");
            let mut mit = templates.license_holder.is_some();
            if ui
                .checkbox(&mut mit, l.local("MIT license", "Licença MIT"))
                .changed()
            {
                templates.license_holder = mit.then(String::new);
            }
            if let Some(holder) = &mut templates.license_holder {
                field(
                    ui,
                    "license-holder",
                    l.local("Copyright holder", "Titular dos direitos autorais"),
                    holder,
                );
            }
            let mut initial = templates.initial_author.is_some();
            if ui
                .checkbox(
                    &mut initial,
                    l.local("Create initial commit", "Criar commit inicial"),
                )
                .changed()
            {
                templates.initial_author =
                    initial.then(gitrust_core::changes::CommitAuthor::default);
            }
            if let Some(author) = &mut templates.initial_author {
                field(
                    ui,
                    "initial-author",
                    l.local("Author name", "Nome do autor"),
                    &mut author.name,
                );
                field(
                    ui,
                    "initial-email",
                    l.local("Author email", "E-mail do autor"),
                    &mut author.email,
                );
            }
        },
    );
}

fn issue_text(l: Language, issue: WorkspaceIssue) -> &'static str {
    match issue {
        WorkspaceIssue::GitUnavailable => l.local("Git 2.45 or newer is required to manage repositories.", "O gerenciamento de repositórios requer Git 2.45 ou superior."),
        WorkspaceIssue::Unavailable => l.local("The directory is missing. Reopen it at its current location.", "O diretório não existe. Abra-o no local atual."),
        WorkspaceIssue::NotRepository => l.local("The directory is outside a Git repository or its metadata is incomplete.", "O diretório está fora de um repositório Git ou os metadados estão incompletos."),
        WorkspaceIssue::PermissionDenied => l.local("The system denied access to this directory.", "O sistema negou acesso a este diretório."),
        WorkspaceIssue::DubiousOwnership => l.local("Git refused the repository because ownership could not be verified.", "O Git recusou o repositório porque não conseguiu verificar a propriedade."),
        WorkspaceIssue::Security => l.local("The repository was declined or its metadata is outside the supported trust policy.", "O repositório foi recusado ou seus metadados não atendem à política de confiança."),
        WorkspaceIssue::InvalidInput => l.local("Check the directory name, initial branch or HTTPS/SSH URL.", "Confira o nome do diretório, a branch inicial ou a URL HTTPS/SSH."),
        WorkspaceIssue::NestedRepository => l.local("The destination is inside another Git repository. Choose a directory outside it.", "O destino está dentro de outro repositório Git. Escolha um diretório fora dele."),
        WorkspaceIssue::DestinationExists => l.local("The destination already exists. Choose a new directory name.", "O destino já existe. Escolha um nome de diretório novo."),
        WorkspaceIssue::Cancelled => l.local("The operation was cancelled.", "A operação foi cancelada."),
        WorkspaceIssue::OperationFailed => l.local("Git could not complete this operation. Check the destination or connection and try again.", "O Git não concluiu a operação. Confira o destino ou a conexão e tente novamente."),
        WorkspaceIssue::Transport(notice) => super::remotes::notice_text(notice, l),
        WorkspaceIssue::DesktopToolFailed => l.local("Could not open the desktop application. Check that it is installed.", "Não foi possível abrir o aplicativo. Confira se ele está instalado."),
        WorkspaceIssue::FolderActionFailed => l.local("The system could not open the folder.", "O sistema não conseguiu abrir a pasta."),
    }
}

impl Desktop {
    /// Enable the real repository workspace for interactive launches.
    pub fn enable_repository_management(&mut self) {
        self.managed = Some(ManagerUi {
            reduce_motion: self.options.reduce_motion,
            ..ManagerUi::default()
        });
    }

    /// Replace the repository presentation snapshot.
    pub fn set_repository_view(&mut self, view: RepositoryView) {
        if self.screen == super::Screen::Github && view.activity == Activity::Cloning {
            self.screen = super::Screen::Workspace;
        }
        if let Some(managed) = &mut self.managed {
            if self.screen == super::Screen::Workspace
                && view.offer_welcome
                && managed.view.activity == Activity::Starting
            {
                self.screen = super::Screen::Welcome;
            }
            if self.screen == super::Screen::Welcome && view.github.active.is_some() {
                managed.github.accounts();
                self.screen = super::Screen::Github;
            }
            if managed.view.navigation.as_ref().map(|nav| nav.identity)
                != view.navigation.as_ref().map(|nav| nav.identity)
            {
                managed.navigation = super::navigation::NavigationUi::default();
            }
            if managed
                .view
                .active
                .as_ref()
                .map(|workspace| &workspace.path)
                != view.active.as_ref().map(|workspace| &workspace.path)
            {
                managed.fetch = super::fetch::FetchState::Idle;
                managed.remotes = super::remotes::RemoteUi::default();
            }
            if view.activity == Activity::Cloning
                && managed
                    .form
                    .as_ref()
                    .is_some_and(|form| form.kind == FormKind::Clone)
            {
                managed.form = None;
            }
            if let Some(form) = &mut managed.form
                && managed.view.github.busy
                && !view.github.busy
            {
                form.clone_pending = false;
            }
            self.toast.observe(&managed.view, &view);
            managed.view = view;
        }
    }

    /// Restore layout choices before the first workspace is shown.
    pub fn restore_layout(&mut self, layout: gitrust_core::workspaces::WorkspaceLayout) {
        if let Some(managed) = &mut self.managed {
            managed.saved_sidebar = layout.sidebar.map(f32::from);
            managed.shared_diff = if layout.split_diff {
                crate::diff::DiffMode::Split
            } else {
                crate::diff::DiffMode::Unified
            };
        }
    }

    /// Snapshot the sidebar width and default diff layout for persistence.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn current_layout(&self) -> (Option<u16>, bool) {
        self.managed.as_ref().map_or((None, false), |ui| {
            (
                ui.saved_sidebar.map(|width| width.round() as u16),
                ui.shared_diff == crate::diff::DiffMode::Split,
            )
        })
    }

    /// Fill the destination from the native picker without losing path bytes.
    pub fn set_repository_destination(&mut self, path: PathBuf) {
        if let Some(managed) = &mut self.managed
            && managed.github.destination(&path)
        {
            return;
        }
        if let Some(form) = self
            .managed
            .as_mut()
            .and_then(|managed| managed.form.as_mut())
            && form.kind != FormKind::Open
        {
            form.path = path.to_string_lossy().into_owned();
            form.chosen = Some(path);
        }
    }

    /// Take the action selected during the most recent rendering pass.
    #[must_use]
    pub fn take_repository_action(&mut self) -> Option<RepositoryAction> {
        self.managed
            .as_mut()
            .and_then(|manager| manager.action.take())
    }

    /// Return the current appearance choices as persistence values.
    #[must_use]
    pub fn preferences(&self) -> Preferences {
        self.options.preferences()
    }

    /// Apply loaded preferences while keeping explicit launch overrides.
    pub fn apply_saved_preferences(
        &mut self,
        ctx: &egui::Context,
        saved: Preferences,
        overridden: [bool; 3],
    ) {
        let [theme, language, zoom] = overridden;
        if !theme {
            self.options.theme = saved.appearance;
            crate::theme::apply(ctx, self.options.theme);
        }
        if !language {
            self.options.language = match saved.locale {
                Locale::English => Language::English,
                Locale::Portuguese => Language::Portuguese,
            };
        }
        self.options.reduce_motion |= saved.reduce_motion;
        self.options.underline_links = saved.underline_links;
        self.options.auto_fetch_minutes = saved.auto_fetch_minutes;
        if !zoom {
            self.options.zoom = f32::from(saved.scale_percent) / 100.0;
            ctx.set_zoom_factor(self.options.zoom);
        }
    }
}

impl UiOptions {
    /// Convert session UI choices into the local storage representation.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn preferences(self) -> Preferences {
        Preferences {
            appearance: self.theme,
            locale: match self.language {
                Language::English => Locale::English,
                Language::Portuguese => Locale::Portuguese,
            },
            scale_percent: (self.zoom * 100.0).round().clamp(100.0, 200.0) as u16,
            reduce_motion: self.reduce_motion,
            underline_links: self.underline_links,
            auto_fetch_minutes: self.auto_fetch_minutes,
        }
    }
}

#[cfg(test)]
mod branch_pull_tests {
    use super::*;

    #[test]
    fn branch_tab_requests_current_repository_and_matches_ci_scope() {
        let Some(repo) = RepositoryKey::new("fixture", "project") else {
            unreachable!()
        };
        let mut managed = ManagerUi {
            branch_tab: BranchTab::PullRequests,
            ..ManagerUi::default()
        };
        managed.view.github.workspace_repo = Some(repo.clone());
        managed.view.github.active = Some(github::AccountId {
            method: github::AuthMethod::Device,
            number: 1,
        });
        let ctx = egui::Context::default();
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            managed.branch_popup(ui, Language::English, Palette::current(ui.ctx()));
        });
        frame.textures_delta.clear();
        assert!(matches!(
            managed.action,
            Some(RepositoryAction::Github(github::Action::Pulls { repository, page: 1, state: github::PullFilter::Open })) if repository == repo
        ));

        let sha = "a".repeat(64);
        managed.view.github.check_scope = Some((repo.clone(), sha.clone()));
        managed.view.github.checks = Some(Vec::new().into());
        assert!(managed.branch_pulls.checks(&managed.view.github).is_none());
        managed.branch_pulls.check_scope = Some((repo, sha));
        assert!(managed.branch_pulls.checks(&managed.view.github).is_some());
    }
}
