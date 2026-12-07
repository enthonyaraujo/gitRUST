use std::{collections::BTreeSet, fmt, path::PathBuf};

use egui::{Button, ComboBox, RichText, ScrollArea, TextEdit, Ui};
use gitrust_core::{
    remotes::{
        Auth, Credential, Integration, RebaseState, Remote, RemoteAction as Action, RemoteIntent,
        RemoteNotice, RemotesView,
    },
    workspaces::{RepositoryAction, TransferPhase, TransferProgress},
};

use crate::{
    components as c,
    i18n::{Language, Text},
    theme::Palette,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum CredentialChoice {
    #[default]
    Anonymous,
    Account,
    Memory,
    SecretService,
    LinkedAccount,
}

#[derive(Default)]
pub(super) struct AuthFields {
    credential: CredentialChoice,
    user: String,
    password: gitrust_core::secrets::SecretString,
    ca: String,
    known_hosts: String,
    identity: String,
}

impl fmt::Debug for AuthFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthFields(<private>)")
    }
}

impl AuthFields {
    pub(super) fn show(&mut self, ui: &mut Ui, ssh: bool, linked: bool, l: Language) {
        if ssh {
            ui.label(l.local(
                "OpenSSH verifies the host. Select a private key or use your SSH agent.",
                "O OpenSSH verifica o host. Selecione uma chave privada ou use o agente SSH.",
            ));
            ui.collapsing(
                l.local(
                    "SSH trust and identity files",
                    "Arquivos de confiança e identidade SSH",
                ),
                |ui| {
                    field(
                        ui,
                        l.local("Known hosts file", "Arquivo known_hosts"),
                        &mut self.known_hosts,
                        false,
                    );
                    field(
                        ui,
                        l.local("SSH identity file", "Arquivo de identidade SSH"),
                        &mut self.identity,
                        false,
                    );
                },
            );
            return;
        }
        let label = l.local("HTTPS authentication", "Autenticação HTTPS");
        let previous = self.credential;
        ComboBox::from_label(label)
            .selected_text(credential_label(self.credential, l))
            .show_ui(ui, |ui| {
                for choice in [
                    CredentialChoice::Anonymous,
                    CredentialChoice::Account,
                    CredentialChoice::Memory,
                    CredentialChoice::SecretService,
                    CredentialChoice::LinkedAccount,
                ]
                .into_iter()
                .filter(|choice| linked || *choice != CredentialChoice::LinkedAccount)
                {
                    if ui
                        .selectable_value(&mut self.credential, choice, credential_label(choice, l))
                        .clicked()
                    {
                        ui.close();
                    }
                }
            });
        if self.credential == CredentialChoice::Account {
            field(ui, l.local("Username", "Usuário"), &mut self.user, false);
            field(
                ui,
                l.local("Password or token", "Senha ou token"),
                &mut self.password,
                true,
            );
            if previous != self.credential {
                ui.scroll_to_cursor(Some(egui::Align::Center));
            }
        } else if previous == CredentialChoice::Account {
            self.password = gitrust_core::secrets::SecretString::default();
        }
        ui.collapsing(l.local("TLS trust", "Confiança TLS"), |ui| {
            field(
                ui,
                l.local(
                    "Trusted CA bundle file",
                    "Arquivo de autoridades certificadoras",
                ),
                &mut self.ca,
                false,
            );
        });
    }

    pub(super) fn take(&mut self, ssh: bool) -> Auth {
        let path = |value: &str| (!value.is_empty()).then(|| PathBuf::from(value));
        if ssh {
            self.password = gitrust_core::secrets::SecretString::default();
            return Auth {
                known_hosts: path(&self.known_hosts),
                identity: path(&self.identity),
                ..Auth::default()
            };
        }
        let password = std::mem::take(&mut self.password);
        Auth {
            credential: match self.credential {
                CredentialChoice::Anonymous => Credential::Anonymous,
                CredentialChoice::Account => Credential::Password {
                    user: self.user.clone(),
                    secret: password,
                },
                CredentialChoice::Memory => Credential::MemoryCache,
                CredentialChoice::SecretService => Credential::SecretService,
                CredentialChoice::LinkedAccount => Credential::LinkedAccount,
            },
            ca: path(&self.ca),
            ..Auth::default()
        }
    }
}

fn credential_label(choice: CredentialChoice, l: Language) -> &'static str {
    match choice {
        CredentialChoice::LinkedAccount => {
            l.local("Linked GitHub account", "Conta GitHub vinculada")
        }
        CredentialChoice::Anonymous => l.local("Anonymous", "Anônima"),
        CredentialChoice::Account => l.local(
            "Password or token for this operation",
            "Senha ou token para esta operação",
        ),
        CredentialChoice::Memory => l.local("Git memory cache", "Cache Git em memória"),
        CredentialChoice::SecretService => l.local(
            "System credential helper",
            "Gerenciador de credenciais do sistema",
        ),
    }
}

pub(super) fn ssh_url(value: &str) -> bool {
    value.starts_with("ssh://") || (!value.contains("://") && value.contains('@'))
}

#[derive(Debug)]
pub(super) enum Dialog {
    Add,
    Edit(Remote),
    Rename(Remote),
    Remove(Remote),
    Upstream(Remote),
    Fetch(Vec<Remote>),
    FetchTags(Remote),
    PushTags(Remote),
    DeleteBranch(Remote, gitrust_core::navigation::Reference),
    Pull(Remote),
    Push(Remote),
    ForcePush {
        remote: Remote,
        branch: String,
        expected_oid: String,
    },
    Abort,
}

#[derive(Default)]
pub(super) struct RemoteUi {
    selected: Option<String>,
    batch: BTreeSet<String>,
    dialog: Option<(u64, Dialog)>,
    name: String,
    fetch: String,
    push: String,
    branch: String,
    track: bool,
    large_push: bool,
    strategy: Integration,
    auth: AuthFields,
    pub(super) reconnect: Option<gitrust_core::github::AccountId>,
}

impl fmt::Debug for RemoteUi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RemoteUi(<private remote form>)")
    }
}

pub(super) const REMOTE_POPUP: &str = "desktop-remote-settings";

impl RemoteUi {
    pub(super) fn selected<'a>(&self, view: &'a RemotesView) -> Option<&'a Remote> {
        self.selected
            .as_ref()
            .and_then(|name| view.entries.iter().find(|remote| remote.name == *name))
            .or_else(|| Self::default_remote(view))
    }

    fn default_remote(view: &RemotesView) -> Option<&Remote> {
        view.upstream
            .as_ref()
            .and_then(|(name, _)| view.entries.iter().find(|remote| remote.name == *name))
            .or_else(|| view.entries.iter().find(|remote| remote.name == "origin"))
            .or_else(|| view.entries.first())
    }

    pub(super) fn popup(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        writable: bool,
        l: Language,
        p: Palette,
    ) {
        ui.set_min_width(295.0);
        ui.strong(l.local("Configured remotes", "Remotes configurados"));
        if let Some(remote) = Self::default_remote(view) {
            ui.label(format!(
                "{} · {}",
                l.local("Default remote", "Remote padrão"),
                remote.name
            ));
        }
        ScrollArea::vertical().max_height(168.0).show(ui, |ui| {
            for remote in view.entries.iter() {
                ui.horizontal(|ui| {
                    let mut checked = self.batch.contains(&remote.name);
                    if ui
                        .checkbox(&mut checked, "")
                        .accessible_name(format!(
                            "{} {}",
                            l.local("Select fetch source", "Selecionar origem de fetch"),
                            remote.name
                        ))
                        .changed()
                    {
                        if checked {
                            self.batch.insert(remote.name.clone());
                        } else {
                            self.batch.remove(&remote.name);
                        }
                    }
                    if c::menu_choice(ui, &remote.name, self.selected(view) == Some(remote), p)
                        .clicked()
                    {
                        self.selected = Some(remote.name.clone());
                    }
                });
            }
        });
        let selected = self.selected(view).cloned();
        if let Some(remote) = &selected {
            endpoint_line(
                ui,
                l.local("Fetch URL", "URL de fetch"),
                remote.fetch.as_deref(),
                l,
            );
            endpoint_line(
                ui,
                l.local("Push URL", "URL de push"),
                remote.push.as_deref(),
                l,
            );
            if let Some((_, time)) = view
                .last_fetch
                .iter()
                .find(|(name, _)| name == &remote.name)
            {
                ui.label(format!(
                    "{} · {}",
                    l.local(
                        "Last successful fetch (UTC)",
                        "Último fetch bem-sucedido (UTC)"
                    ),
                    utc(*time)
                ));
            }
        }
        Self::tracking(ui, view, l);
        ui.add_enabled_ui(!view.busy, |ui| {
            if let Some(remote) = selected {
                self.actions(ui, view, &remote, writable, l);
            }
            let batch = view
                .entries
                .iter()
                .filter(|remote| remote.fetch.is_some() && self.batch.contains(&remote.name))
                .cloned()
                .collect::<Vec<_>>();
            if ui
                .add_enabled(
                    !batch.is_empty(),
                    Button::new(l.local("Fetch checked remotes", "Buscar remotes marcados")),
                )
                .clicked()
            {
                self.open(view, Dialog::Fetch(batch));
                ui.close();
            }
            if ui
                .add_enabled(
                    !view.rebase.in_progress(),
                    Button::new(l.local("Add remote", "Adicionar remote")),
                )
                .clicked()
            {
                self.open(view, Dialog::Add);
                ui.close();
            }
        });
    }

    fn tracking(ui: &mut Ui, view: &RemotesView, l: Language) {
        if let Some((name, branch)) = &view.upstream {
            ui.label(format!("Upstream · {name}/{branch}"));
            if let Some((ahead, behind)) = view.ahead_behind {
                ui.label(format!(
                    "{} · {}",
                    l.local("Local tracking data", "Referências locais"),
                    divergence(ahead, behind, l)
                ));
            }
        } else {
            ui.label(l.local("No upstream", "Sem upstream"));
        }
    }

    fn tag_actions(&mut self, ui: &mut Ui, view: &RemotesView, remote: &Remote, l: Language) {
        ui.horizontal_wrapped(|ui| {
            for (enabled, label, dialog) in [
                (
                    remote.fetch.is_some(),
                    l.local("Fetch tags…", "Buscar tags…"),
                    Dialog::FetchTags(remote.clone()),
                ),
                (
                    remote.push.is_some() && !view.rebase.in_progress(),
                    l.local("Push tags…", "Enviar tags…"),
                    Dialog::PushTags(remote.clone()),
                ),
            ] {
                if ui.add_enabled(enabled, Button::new(label)).clicked() {
                    self.open(view, dialog);
                    ui.close();
                }
            }
        });
    }

    fn actions(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        remote: &Remote,
        writable: bool,
        l: Language,
    ) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    remote.fetch.is_some(),
                    Button::new(format!("{} {}", l.text(Text::Fetch), remote.name)),
                )
                .clicked()
            {
                self.open(view, Dialog::Fetch(vec![remote.clone()]));
                ui.close();
            }
            let tracked = view
                .upstream
                .as_ref()
                .is_some_and(|(upstream, _)| upstream == &remote.name);
            if ui
                .add_enabled(
                    writable && !view.rebase.in_progress() && tracked && remote.fetch.is_some(),
                    Button::new(l.text(Text::Pull)),
                )
                .clicked()
            {
                self.open(view, Dialog::Pull(remote.clone()));
                ui.close();
            }
            let label = if tracked {
                l.text(Text::Push)
            } else {
                l.local("Publish branch", "Publicar branch")
            };
            if ui
                .add_enabled(
                    writable
                        && !view.rebase.in_progress()
                        && view.current.is_some()
                        && remote.push.is_some(),
                    Button::new(label),
                )
                .clicked()
            {
                self.open(view, Dialog::Push(remote.clone()));
                ui.close();
            }
            if let Some(dialog) = force_push_dialog(view, remote, tracked && writable)
                && ui
                    .button(l.local("Force push with lease…", "Force push seguro…"))
                    .clicked()
            {
                self.open(view, dialog);
                ui.close();
            }
        });
        self.tag_actions(ui, view, remote, l);
        ui.horizontal_wrapped(|ui| {
            for (label, mode) in [
                (
                    l.local("Edit remote", "Editar remote"),
                    Dialog::Edit(remote.clone()),
                ),
                (
                    l.local("Rename remote", "Renomear remote"),
                    Dialog::Rename(remote.clone()),
                ),
                (
                    l.local("Remove remote", "Remover remote"),
                    Dialog::Remove(remote.clone()),
                ),
            ] {
                if ui
                    .add_enabled(!view.rebase.in_progress(), Button::new(label))
                    .clicked()
                {
                    self.open(view, mode);
                    ui.close();
                }
            }
            if ui
                .add_enabled(
                    writable && !view.rebase.in_progress() && view.current.is_some(),
                    Button::new(l.local("Set upstream", "Configurar upstream")),
                )
                .clicked()
            {
                self.open(view, Dialog::Upstream(remote.clone()));
                ui.close();
            }
        });
    }

    pub(super) fn status(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        progress: Option<TransferProgress>,
        github: &gitrust_core::github::View,
        l: Language,
        p: Palette,
    ) -> Option<RepositoryAction> {
        if view.busy {
            let text = progress.map_or(
                l.local(
                    "Remote operation in progress…",
                    "Operação remota em andamento…",
                ),
                |progress| match progress.phase {
                    TransferPhase::Counting => l.local("Counting objects", "Contando objetos"),
                    TransferPhase::Compressing => {
                        l.local("Compressing objects", "Compactando objetos")
                    }
                    TransferPhase::Receiving => {
                        l.local("Transferring objects", "Transferindo objetos")
                    }
                    TransferPhase::Resolving => l.local("Resolving deltas", "Resolvendo deltas"),
                },
            );
            c::loading(
                ui,
                text,
                progress.map(|progress| f32::from(progress.percent) / 100.0),
            );
            return ui
                .button(l.text(Text::Cancel))
                .clicked()
                .then_some(RepositoryAction::Cancel);
        }
        if let Some(notice) = view.notice.filter(|notice| actionable_notice(*notice))
            && let Some(action) = self.recovery(ui, view, notice, github, l, p)
        {
            return Some(action);
        }
        if view.rebase.in_progress() {
            ui.colored_label(
                p.warning,
                if view.rebase == RebaseState::Recoverable {
                    l.local(
                        "Rebase in progress. Resolve and stage conflicts in Changes.",
                        "Rebase em andamento. Resolva e prepare os conflitos em Alterações.",
                    )
                } else {
                    l.local(
                        "Interrupted rebase detected on disk. Resolve conflicts in Changes, then continue, skip, or abort.",
                        "Rebase interrompido detectado em disco. Resolva os conflitos em Alterações e continue, pule ou aborte.",
                    )
                },
            );
            return ui
                .horizontal_wrapped(|ui| {
                    let mut action = None;
                    if ui
                        .button(l.local("Continue rebase", "Continuar rebase"))
                        .clicked()
                    {
                        action = Some(send(
                            view,
                            if view.rebase == RebaseState::Recoverable {
                                Action::ContinueRebase
                            } else {
                                Action::ContinueRebaseOnDisk
                            },
                        ));
                    }
                    if ui.button(l.local("Skip commit", "Pular commit")).clicked() {
                        action = Some(send(view, Action::SkipRebase));
                    }
                    if ui
                        .button(l.local("Abort rebase", "Abortar rebase"))
                        .clicked()
                    {
                        self.open(view, Dialog::Abort);
                    }
                    action
                })
                .inner;
        }
        None
    }

    fn recovery(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        notice: RemoteNotice,
        github: &gitrust_core::github::View,
        l: Language,
        p: Palette,
    ) -> Option<RepositoryAction> {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(p.muted, notice_text(notice, l));
            if notice == RemoteNotice::SsoRequired
                && let Some(repo) = &github.workspace_repo
                && ui
                    .small_button(l.local("Authorize SAML SSO", "Autorizar SAML SSO"))
                    .clicked()
            {
                return Some(RepositoryAction::Github(
                    gitrust_core::github::Action::Open(format!(
                        "https://github.com/orgs/{}/sso",
                        repo.owner()
                    )),
                ));
            }
            if matches!(
                notice,
                RemoteNotice::Authentication | RemoteNotice::Reconnect
            ) && let Some(account) = github.workspace_account.or(github.active)
                && ui
                    .add_enabled(
                        !github.busy,
                        Button::new(l.local("Reconnect", "Reconectar")).small(),
                    )
                    .clicked()
            {
                self.reconnect = Some(account);
            }
            if matches!(
                notice,
                RemoteNotice::NonFastForward | RemoteNotice::Stale | RemoteNotice::Diverged
            ) && !view.rebase.in_progress()
                && view.current.is_some()
                && let Some((name, branch)) = &view.upstream
                && let Some(remote) = view.entries.iter().find(|remote| &remote.name == name)
            {
                if remote.fetch.is_some()
                    && ui
                        .small_button(l.local("Pull first…", "Fazer pull primeiro…"))
                        .clicked()
                {
                    self.open(view, Dialog::Pull(remote.clone()));
                }
                if notice == RemoteNotice::NonFastForward
                    && let Some(expected_oid) = &view.upstream_oid
                    && remote.push.is_some()
                    && ui
                        .small_button(l.local("Force push with lease…", "Force push seguro…"))
                        .clicked()
                {
                    self.open(
                        view,
                        Dialog::ForcePush {
                            remote: remote.clone(),
                            branch: branch.clone(),
                            expected_oid: expected_oid.clone(),
                        },
                    );
                }
            }
            None
        })
        .inner
    }

    pub(super) fn open(&mut self, view: &RemotesView, dialog: Dialog) {
        self.name.clear();
        self.fetch.clear();
        self.push.clear();
        if let Dialog::Edit(remote) = &dialog {
            self.fetch = remote.fetch.clone().unwrap_or_default();
            if remote.push != remote.fetch {
                self.push = remote.push.clone().unwrap_or_default();
            }
        }
        self.branch = view
            .upstream
            .as_ref()
            .map(|(_, branch)| branch)
            .or(view.current.as_ref())
            .cloned()
            .unwrap_or_default();
        self.strategy = view.preference;
        self.auth = AuthFields::default();
        self.track = false;
        self.large_push = false;
        self.dialog = Some((view.version, dialog));
    }

    pub(super) fn dialog(
        &mut self,
        ui: &Ui,
        view: &RemotesView,
        linked: bool,
        l: Language,
        p: Palette,
    ) -> Option<RepositoryAction> {
        let (version, dialog) = self.dialog.take()?;
        if version != view.version {
            self.auth = AuthFields::default();
            return None;
        }
        let label = dialog_title(&dialog, l);
        let mut content = |ui: &mut Ui| {
            ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 130.0).max(70.0))
                .show(ui, |ui| {
                    if view.notice == Some(RemoteNotice::LargeObject)
                        && matches!(
                            dialog,
                            Dialog::Push(_) | Dialog::PushTags(_) | Dialog::ForcePush { .. }
                        )
                    {
                        ui.checkbox(
                            &mut self.large_push,
                            l.local("Push blobs over 100 MiB", "Enviar blobs acima de 100 MiB"),
                        );
                    }
                    self.form(ui, view, &dialog, linked, l, p);
                });
        };
        let modal = if matches!(
            dialog,
            Dialog::ForcePush { .. } | Dialog::Remove(_) | Dialog::DeleteBranch(..) | Dialog::Abort
        ) {
            c::destructive_dialog(
                ui,
                "remote-confirmation",
                p,
                label,
                (l.text(Text::Cancel), label),
                !view.busy,
                content,
            )
        } else {
            c::modal(ui, "remote-confirmation", p, label, |ui| {
                content(ui);
                ui.horizontal_wrapped(|ui| {
                    let submit = ui
                        .add_enabled_ui(!view.busy, |ui| c::primary(ui, label, p))
                        .inner
                        .clicked();
                    let cancel = ui.button(l.text(Text::Cancel)).clicked();
                    (submit, cancel)
                })
                .inner
            })
        };
        if modal.inner.0 {
            return Some(send(view, self.action(dialog)));
        }
        if !modal.inner.1 && !modal.should_close() {
            self.dialog = Some((version, dialog));
        } else {
            self.auth = AuthFields::default();
        }
        None
    }

    fn tag_transfer_fields(
        &mut self,
        ui: &mut Ui,
        remote: &Remote,
        pushing: bool,
        linked: bool,
        l: Language,
    ) {
        let url = if pushing {
            remote.push.as_deref()
        } else {
            remote.fetch.as_deref()
        };
        endpoint_line(ui, &remote.name, url, l);
        ui.label(if pushing {
            l.local(
                "Push all local tags to this remote.",
                "Enviar todas as tags locais para este remoto.",
            )
        } else {
            l.local(
                "Fetch tags from this remote into the local repository.",
                "Buscar as tags deste remoto para o repositório local.",
            )
        });
        self.auth.show(
            ui,
            url.is_some_and(ssh_url),
            linked && url.is_some_and(github_https),
            l,
        );
    }

    fn delete_fields(
        &mut self,
        ui: &mut Ui,
        remote: &Remote,
        branch: &gitrust_core::navigation::Reference,
        linked: bool,
        l: Language,
    ) {
        ui.strong(&branch.label);
        endpoint_line(ui, &remote.name, remote.push.as_deref(), l);
        ui.label(l.local(
            "Delete this branch from the remote if its reviewed tip is unchanged.",
            "Exclua a branch do remoto se a ponta revisada continuar igual.",
        ));
        self.auth.show(
            ui,
            remote.push.as_deref().is_some_and(ssh_url),
            linked && remote.push.as_deref().is_some_and(github_https),
            l,
        );
    }

    #[allow(clippy::too_many_lines)] // Keep dialog variants and their fields together.
    fn form(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        dialog: &Dialog,
        linked: bool,
        l: Language,
        p: Palette,
    ) {
        match dialog {
            Dialog::Add | Dialog::Edit(_) | Dialog::Rename(_) => {
                if !matches!(dialog, Dialog::Edit(_)) {
                    field(
                        ui,
                        l.local("Remote name", "Nome do remote"),
                        &mut self.name,
                        false,
                    );
                }
                if !matches!(dialog, Dialog::Rename(_)) {
                    field(
                        ui,
                        l.local("Fetch URL", "URL de fetch"),
                        &mut self.fetch,
                        false,
                    );
                    field(
                        ui,
                        l.local("Push URL (optional)", "URL de push (opcional)"),
                        &mut self.push,
                        false,
                    );
                }
            }
            Dialog::Remove(remote) => {
                ui.label(format!(
                    "{} {}?",
                    l.local("Remove remote", "Remover remote"),
                    remote.name
                ));
            }
            Dialog::Upstream(remote) => {
                ui.label(&remote.name);
                field(
                    ui,
                    l.local("Remote branch", "Branch remota"),
                    &mut self.branch,
                    false,
                );
            }
            Dialog::Fetch(remotes) => {
                for remote in remotes {
                    endpoint_line(ui, &remote.name, remote.fetch.as_deref(), l);
                }
                let endpoints = || remotes.iter().filter_map(|remote| remote.fetch.as_deref());
                if endpoints().any(ssh_url) {
                    self.auth.show(ui, true, false, l);
                }
                if endpoints().any(|url| !ssh_url(url)) {
                    self.auth.show(
                        ui,
                        false,
                        linked && remotes.len() == 1 && endpoints().any(github_https),
                        l,
                    );
                }
            }
            Dialog::FetchTags(remote) => self.tag_transfer_fields(ui, remote, false, linked, l),
            Dialog::PushTags(remote) => self.tag_transfer_fields(ui, remote, true, linked, l),
            Dialog::DeleteBranch(remote, branch) => {
                self.delete_fields(ui, remote, branch, linked, l);
            }
            Dialog::Pull(remote) => {
                endpoint_line(ui, &remote.name, remote.fetch.as_deref(), l);
                if let Some(current) = &view.current {
                    ui.label(format!(
                        "{} · {current}",
                        l.local("Local branch", "Branch local")
                    ));
                }
                Self::tracking(ui, view, l);
                if view.worktree_dirty {
                    ui.colored_label(p.warning, notice_text(RemoteNotice::Dirty, l));
                } else {
                    ui.label(l.local("Clean worktree", "Árvore de trabalho limpa"));
                }
                self.integration_options(ui, l, p);
                self.auth.show(
                    ui,
                    remote.fetch.as_deref().is_some_and(ssh_url),
                    linked && remote.fetch.as_deref().is_some_and(github_https),
                    l,
                );
            }
            Dialog::Push(remote) => self.push_fields(ui, view, remote, linked, l),
            Dialog::ForcePush {
                remote,
                branch,
                expected_oid,
            } => self.force_push_fields(ui, remote, branch, expected_oid, linked, l, p),
            Dialog::Abort => {
                ui.colored_label(
                    p.warning,
                    l.local(
                        "Abort the rebase, discard any conflict edits, and restore the branch to its pre-rebase commit.",
                        "Abortar o rebase, descartar edições de conflito e restaurar a branch para o commit anterior ao rebase.",
                    ),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn force_push_fields(
        &mut self,
        ui: &mut Ui,
        remote: &Remote,
        branch: &str,
        expected_oid: &str,
        linked: bool,
        l: Language,
        p: Palette,
    ) {
        ui.colored_label(
            p.error,
            l.local(
                "This rewrites remote history using --force-with-lease. Commits on the remote branch not in your local history will be overwritten. Fails safely if someone else pushed since your last fetch.",
                "Isto reescreve o histórico remoto usando --force-with-lease. Commits na branch remota fora do histórico local serão sobrescritos. Falha com segurança se outra pessoa enviou commits desde o último fetch.",
            ),
        );
        endpoint_line(ui, &remote.name, remote.push.as_deref(), l);
        ui.label(format!(
            "{} · {}/{branch} ({})",
            l.local("Target pinned to", "Alvo fixado em"),
            remote.name,
            &expected_oid[..expected_oid.len().min(12)]
        ));
        self.auth.show(
            ui,
            remote.push.as_deref().is_some_and(ssh_url),
            linked && remote.push.as_deref().is_some_and(github_https),
            l,
        );
    }

    fn push_fields(
        &mut self,
        ui: &mut Ui,
        view: &RemotesView,
        remote: &Remote,
        linked: bool,
        l: Language,
    ) {
        endpoint_line(ui, &remote.name, remote.push.as_deref(), l);
        if let Some(current) = &view.current {
            ui.label(format!(
                "{} · {current}",
                l.local("Local branch", "Branch local")
            ));
        }
        Self::tracking(ui, view, l);
        field(
            ui,
            l.local("Remote branch", "Branch remota"),
            &mut self.branch,
            false,
        );
        ui.checkbox(
            &mut self.track,
            l.local(
                "Set as upstream after push",
                "Configurar como upstream após push",
            ),
        );
        self.auth.show(
            ui,
            remote.push.as_deref().is_some_and(ssh_url),
            linked && remote.push.as_deref().is_some_and(github_https),
            l,
        );
    }

    fn integration_options(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        c::tabs(
            ui,
            &mut self.strategy,
            &[
                (Integration::FastForward, "Fast-forward"),
                (Integration::Merge, "Merge"),
                (Integration::Rebase, "Rebase"),
            ],
            p,
        );
        if self.strategy == Integration::Rebase {
            ui.colored_label(
                p.warning,
                l.local(
                    "Rebase rewrites local commits and requires a clean worktree.",
                    "O rebase reescreve commits locais e exige árvore de trabalho limpa.",
                ),
            );
        }
    }

    fn push_auth(&mut self, remote: &Remote) -> Auth {
        let mut auth = self.auth.take(remote.push.as_deref().is_some_and(ssh_url));
        auth.allow_large_objects = self.large_push;
        auth
    }

    fn action(&mut self, dialog: Dialog) -> Action {
        let push = (!self.push.trim().is_empty()).then(|| self.push.trim().to_owned());
        match dialog {
            Dialog::Add => Action::Add(
                self.name.trim().to_owned(),
                self.fetch.trim().to_owned(),
                push,
            ),
            Dialog::Edit(remote) => Action::Edit(remote.name, self.fetch.trim().to_owned(), push),
            Dialog::Rename(remote) => Action::Rename(remote.name, self.name.trim().to_owned()),
            Dialog::Remove(remote) => Action::Remove(remote.name),
            Dialog::Upstream(remote) => {
                Action::Upstream(remote.name, self.branch.trim().to_owned())
            }
            Dialog::Fetch(remotes) => {
                let https = remotes
                    .iter()
                    .filter_map(|remote| remote.fetch.as_deref())
                    .any(|url| !ssh_url(url));
                let mut auth = if https {
                    self.auth.take(false)
                } else {
                    Auth::default()
                };
                let ssh = self.auth.take(true);
                auth.known_hosts = ssh.known_hosts;
                auth.identity = ssh.identity;
                Action::Fetch(
                    remotes.into_iter().map(|remote| remote.name).collect(),
                    auth,
                )
            }
            Dialog::FetchTags(remote) => Action::FetchTags(
                remote.name,
                self.auth.take(remote.fetch.as_deref().is_some_and(ssh_url)),
            ),
            Dialog::PushTags(remote) => {
                let auth = self.push_auth(&remote);
                Action::PushTags(remote.name, auth)
            }
            Dialog::DeleteBranch(remote, branch) => Action::DeleteRemoteBranch {
                remote: remote.name,
                branch,
                auth: self.auth.take(remote.push.as_deref().is_some_and(ssh_url)),
            },
            Dialog::Pull(remote) => Action::Pull(
                remote.name,
                self.strategy,
                self.auth.take(remote.fetch.as_deref().is_some_and(ssh_url)),
            ),
            Dialog::Push(remote) => {
                let auth = self.push_auth(&remote);
                Action::Push {
                    remote: remote.name,
                    branch: self.branch.trim().to_owned(),
                    track: self.track,
                    auth,
                }
            }
            Dialog::ForcePush {
                remote,
                branch,
                expected_oid,
            } => {
                let auth = self.push_auth(&remote);
                Action::ForcePushWithLease {
                    remote: remote.name,
                    branch,
                    expected_remote_oid: expected_oid,
                    auth,
                }
            }
            Dialog::Abort => Action::AbortRebaseConfirmed,
        }
    }
}

fn force_push_dialog(view: &RemotesView, remote: &Remote, enabled: bool) -> Option<Dialog> {
    if !enabled || view.rebase.in_progress() || view.current.is_none() || remote.push.is_none() {
        return None;
    }
    let (_, branch) = view.upstream.as_ref()?;
    let expected_oid = view.upstream_oid.as_ref()?;
    Some(Dialog::ForcePush {
        remote: remote.clone(),
        branch: branch.clone(),
        expected_oid: expected_oid.clone(),
    })
}

fn github_https(endpoint: &str) -> bool {
    gitrust_core::github::RepositoryKey::from_https(endpoint).is_some()
}

fn send(view: &RemotesView, action: Action) -> RepositoryAction {
    RepositoryAction::Remote(RemoteIntent {
        version: view.version,
        action,
    })
}

fn field(ui: &mut Ui, label: &str, text: &mut String, secret: bool) -> egui::Response {
    let label = ui.label(label);
    ui.add(
        TextEdit::singleline(text)
            .desired_width(f32::INFINITY)
            .password(secret),
    )
    .labelled_by(label.id)
}

fn endpoint_line(ui: &mut Ui, label: &str, endpoint: Option<&str>, l: Language) {
    ui.label(
        RichText::new(format!(
            "{label} · {}",
            endpoint.unwrap_or(l.text(Text::Unavailable))
        ))
        .small(),
    );
}

fn divergence(ahead: u64, behind: u64, l: Language) -> String {
    let value = match (ahead > 0, behind > 0) {
        (true, true) => l.local("Diverged", "Divergente"),
        (true, false) => l.local("Ahead", "À frente"),
        (false, true) => l.local("Behind", "Atrás"),
        (false, false) => l.local("Matches cached upstream", "Igual ao upstream local"),
    };
    format!("{value} · ↑ {ahead} ↓ {behind}")
}

pub(super) fn last_fetch_text(ctx: &egui::Context, seconds: u64, l: Language) -> String {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let age = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(seconds);
    let delay = fetch_timestamp_repaint(age);
    if delay != Duration::MAX {
        ctx.request_repaint_after(delay);
    }
    let suffix = match age {
        0..60 => l.local("just now", "agora mesmo").to_owned(),
        60..120 => l.local("1 minute ago", "há 1 minuto").to_owned(),
        120..3600 => match l {
            Language::English => format!("{} minutes ago", age / 60),
            Language::Portuguese => format!("há {} minutos", age / 60),
        },
        3600..86400 => match l {
            Language::English => format!("{} h ago", age / 3600),
            Language::Portuguese => format!("há {} h", age / 3600),
        },
        _ => format!("{} UTC", utc(seconds)),
    };
    format!("{} {suffix}", l.local("Last fetch:", "Última busca:"))
}

fn fetch_timestamp_repaint(age: u64) -> std::time::Duration {
    use std::time::Duration;
    let seconds = match age {
        0..60 => 30.min(60 - age),
        60..3600 => 60 - age % 60,
        3600..86400 => 3600 - age % 3600,
        _ => return Duration::MAX,
    };
    Duration::from_secs(seconds)
}

fn utc(seconds: u64) -> String {
    let day = seconds / 86400;
    let shifted = day + 719_468;
    let era = shifted / 146_097;
    let cycle = shifted % 146_097;
    let year = (cycle - cycle / 1460 + cycle / 36_524 - cycle / 146_096) / 365;
    let ordinal = cycle - (365 * year + year / 4 - year / 100);
    let month = (5 * ordinal + 2) / 153;
    let date = ordinal - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{date:02} {:02}:{:02}",
        (seconds % 86400) / 3600,
        (seconds % 3600) / 60
    )
}

fn dialog_title(dialog: &Dialog, l: Language) -> &'static str {
    match dialog {
        Dialog::Add => l.local("Add remote", "Adicionar remote"),
        Dialog::Edit(_) => l.local("Save remote", "Salvar remote"),
        Dialog::Rename(_) => l.local("Rename remote", "Renomear remote"),
        Dialog::Remove(_) => l.local("Confirm remote removal", "Confirmar remoção do remote"),
        Dialog::Upstream(_) => l.local("Set upstream", "Configurar upstream"),
        Dialog::Fetch(_) => l.local("Confirm fetch", "Confirmar fetch"),
        Dialog::FetchTags(_) => l.local("Fetch tags", "Buscar tags"),
        Dialog::PushTags(_) => l.local("Push tags", "Enviar tags"),
        Dialog::DeleteBranch(..) => l.local("Delete remote branch", "Excluir branch remota"),
        Dialog::Pull(_) => l.local("Confirm pull", "Confirmar pull"),
        Dialog::Push(_) => l.local("Confirm push", "Confirmar push"),
        Dialog::ForcePush { .. } => l.local("Force push with lease", "Forçar envio com lease"),
        Dialog::Abort => l.local("Confirm rebase abort", "Confirmar aborto do rebase"),
    }
}

pub(super) fn notice_text(notice: RemoteNotice, l: Language) -> &'static str {
    use RemoteNotice as N;
    match notice {
        N::Updated => l.local(
            "Remote configuration updated.",
            "Configuração remota atualizada.",
        ),
        N::LargeObject => l.local("A Git blob exceeds 100 MiB. Review the warning in Push to continue.", "Um blob Git excede 100 MiB. Revise o aviso na janela de push para continuar."),
        N::Fetched => l.local("Fetch completed.", "Fetch concluído."),
        N::BranchDeleted => l.local("Remote branch deleted.", "Branch remota excluída."),
        N::BranchDeletedRefreshRequired => l.local("Remote branch deleted. Fetch to refresh local tracking references.", "Branch remota excluída. Faça fetch para atualizar as referências locais."),
        N::Pushed => l.local("Push completed.", "Push concluído."),
        N::PushedWithoutTracking => l.local(
            "Push completed. Upstream could not be configured.",
            "Push concluído. Não foi possível configurar o upstream.",
        ),
        N::UpToDate => l.local(
            "Already up to date for this operation.",
            "Já atualizado para esta operação.",
        ),
        N::Integrated => l.local("Pull integrated.", "Pull integrado."),
        N::MergePending => l.local(
            "Pull paused for merge completion.",
            "Pull pausado para concluir o merge.",
        ),
        N::RebasePending => l.local("Rebase paused.", "Rebase pausado."),
        N::RebaseAborted => l.local("Rebase aborted.", "Rebase abortado."),
        N::NoUpstream => l.local(
            "Set an upstream before pulling.",
            "Configure um upstream antes do pull.",
        ),
        N::Diverged => l.local(
            "Histories diverged. Review merge or rebase.",
            "Os históricos divergiram. Revise merge ou rebase.",
        ),
        N::Dirty => l.local(
            "The operation requires a clean worktree or staged resolutions.",
            "A operação exige uma árvore limpa ou resoluções no index.",
        ),
        N::SignedRebase => l.local(
            "Rebase would replace signed commits. Choose merge to preserve them.",
            "O rebase substituiria commits assinados. Escolha merge para preservá-los.",
        ),
        N::Authentication => l.local(
            "Authentication required. Check credentials or permissions.",
            "Autenticação necessária. Confira credenciais ou permissões.",
        ),
        N::Reconnect => l.local(
            "Reconnect the linked GitHub account before retrying.",
            "Reconecte a conta GitHub vinculada antes de tentar novamente.",
        ),
        N::SsoRequired => l.local(
            "This organization requires SAML single sign-on. Authorize your credential on GitHub and retry.",
            "Esta organização exige autenticação única SAML. Autorize sua credencial no GitHub e tente novamente.",
        ),
        N::Agent => l.local(
            "SSH key rejected. Check the SSH agent or identity.",
            "Chave SSH rejeitada. Confira o agente SSH ou a identidade.",
        ),
        N::HostKey => l.local(
            "Unknown SSH host key. Verify its fingerprint before adding it to known_hosts.",
            "Chave SSH desconhecida. Confira a impressão digital antes de adicioná-la ao known_hosts.",
        ),
        N::ChangedHostKey => l.local(
            "The SSH host key changed. Verify the new fingerprint with the server administrator.",
            "A chave do host SSH mudou. Confirme a nova impressão digital com o administrador do servidor.",
        ),
        N::Certificate => l.local(
            "TLS certificate verification failed.",
            "A verificação do certificado TLS falhou.",
        ),
        N::Offline => l.local(
            "Could not connect to the remote.",
            "Não foi possível conectar ao remote.",
        ),
        N::NonFastForward => l.local(
            "Push rejected because the remote branch moved.",
            "Push rejeitado porque a branch remota avançou.",
        ),
        N::Rejected => l.local(
            "The server rejected the push. Review access and branch rules.",
            "O servidor rejeitou o push. Confira acesso e regras da branch.",
        ),
        N::Invalid => l.local(
            "Check the remote name, URL or branch.",
            "Confira o nome do remote, a URL ou a branch.",
        ),
        N::Stale => l.local(
            "Repository changed. Review the refreshed state.",
            "O repositório mudou. Confira o estado atualizado.",
        ),
        N::Uncertain => l.local(
            "Push interrupted. The server outcome is unknown.",
            "Push interrompido. O resultado no servidor é desconhecido.",
        ),
        N::Cancelled => l.local("Transfer cancelled.", "Transferência cancelada."),
        N::Timeout => l.local("The operation timed out.", "A operação excedeu o tempo limite."),
        N::Failed => l.local("Remote operation failed.", "A operação remota falhou."),
    }
}

pub(super) fn has_status(view: &RemotesView) -> bool {
    view.busy || view.rebase.in_progress() || view.notice.is_some_and(actionable_notice)
}

fn actionable_notice(notice: RemoteNotice) -> bool {
    !matches!(
        notice,
        RemoteNotice::Updated
            | RemoteNotice::Fetched
            | RemoteNotice::BranchDeleted
            | RemoteNotice::Pushed
            | RemoteNotice::UpToDate
            | RemoteNotice::Integrated
            | RemoteNotice::RebaseAborted
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_fetch_timestamp_stops_repainting_after_one_day() {
        use std::time::Duration;
        assert_eq!(fetch_timestamp_repaint(0), Duration::from_secs(30));
        assert_eq!(fetch_timestamp_repaint(60), Duration::from_secs(60));
        assert_eq!(fetch_timestamp_repaint(3600), Duration::from_secs(3600));
        assert_eq!(fetch_timestamp_repaint(86399), Duration::from_secs(1));
        assert_eq!(fetch_timestamp_repaint(86400), Duration::MAX);
        assert_eq!(fetch_timestamp_repaint(u64::MAX), Duration::MAX);
    }

    #[test]
    fn stale_confirmation_clears_credentials() {
        let ctx = egui::Context::default();
        let mut remote = RemoteUi {
            dialog: Some((1, Dialog::Abort)),
            auth: AuthFields {
                password: "fixture-secret".into(),
                ..AuthFields::default()
            },
            ..RemoteUi::default()
        };
        let view = RemotesView {
            version: 2,
            ..RemotesView::default()
        };
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let theme = Palette::for_theme(egui::Theme::Dark);
            assert!(
                remote
                    .dialog(ui, &view, false, Language::English, theme)
                    .is_none()
            );
        });
        output.textures_delta.clear();
        assert!(remote.dialog.is_none());
        assert!(remote.auth.password.is_empty());
    }

    #[test]
    fn protected_credential_field_accepts_keyboard_input_and_keeps_it_out_of_debug() {
        let context = egui::Context::default();
        let mut form = AuthFields {
            credential: CredentialChoice::Account,
            user: "fixture".into(),
            ..AuthFields::default()
        };
        let mut first = context.run_ui(egui::RawInput::default(), |ui| {
            field(ui, "Password or token", &mut form.password, true).request_focus();
        });
        first.textures_delta.clear();
        let input = egui::RawInput {
            events: vec![egui::Event::Text("fixture-protected-input".into())],
            ..egui::RawInput::default()
        };
        let mut second = context.run_ui(input, |ui| {
            field(ui, "Password or token", &mut form.password, true);
        });
        second.textures_delta.clear();
        assert_eq!(form.password.as_str(), "fixture-protected-input");
        assert!(!format!("{form:?}").contains("fixture-protected-input"));
        let auth = form.take(false);
        assert!(matches!(auth.credential, Credential::Password { .. }));
        assert!(form.password.is_empty());
    }
}

#[cfg(test)]
mod workspace_switch_tests {
    use gitrust_core::workspaces::{Checkout, RepositorySafety, RepositoryView, Workspace};

    #[test]
    fn switching_repositories_clears_the_checked_remote_batch() {
        let mut shell = crate::Desktop::new(&egui::Context::default(), crate::UiOptions::default());
        shell.enable_repository_management();
        let view = |path: &str| RepositoryView {
            active: Some(Workspace {
                path: path.into(),
                checkout: Checkout::Branch("main".into()),
                has_remote: true,
                changes: None,
                safety: RepositorySafety::default(),
            }),
            ..RepositoryView::default()
        };
        shell.set_repository_view(view("/first"));
        shell
            .managed
            .as_mut()
            .expect("managed")
            .remotes
            .batch
            .insert("origin".into());
        shell.set_repository_view(view("/second"));
        assert_eq!(
            shell.managed.as_ref().expect("managed").remotes.batch.len(),
            0
        );
    }
}
