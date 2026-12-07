mod history;

use std::{path::PathBuf, sync::Arc};

use egui::{Button, Id, ScrollArea, TextEdit, Ui};
use gitrust_core::{
    changes::{CommitAuthor, CommitDraft, CommitSigning},
    navigation::{
        BranchBase, BranchMergePreview, Details, HistoryRow, Merge, NavigationCommand as Command,
        NavigationIntent, NavigationNotice, NavigationView, Reference, SequencerKind, Tag,
    },
    workspaces::Checkout,
};

use super::commands::Command as MenuCommand;

use crate::{
    components as c,
    diff::{DiffMode, DiffView},
    i18n::{Language, Text},
    theme::Palette,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Tab {
    #[default]
    Changes,
    History,
    Overview,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Pane {
    #[default]
    Revisions,
    Details,
    Diff,
}

#[derive(Debug)]
enum Form {
    Create(BranchBase),
    Rename(Reference),
    Delete(Reference),
    ForceDelete(Reference),
    CheckoutDetached(String),
    StashAndSwitch(Reference),
    CreateTag(String),
    DeleteTag(Tag),
    Merge(Reference),
    Squash(Reference),
    Rebase(Reference),
    Stash,
    DropStash {
        index: usize,
        id: String,
        subject: String,
    },
    Finish(String),
    Abort {
        confirmed_discard: bool,
    },
    AbortSequencer(SequencerKind),
    Choose(MenuCommand),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Signing {
    #[default]
    None,
    Gpg,
    Ssh,
}

#[derive(Clone, Copy, Debug)]
enum BranchRow {
    Heading(usize),
    Entry(usize),
}

#[derive(Debug, Default)]
struct BranchRows {
    refs: Arc<[Reference]>,
    default: Option<Arc<[u8]>>,
    query: String,
    rows: Arc<[BranchRow]>,
}

impl BranchRows {
    fn get(&mut self, view: &NavigationView, query: &str) -> Arc<[BranchRow]> {
        if !Arc::ptr_eq(&self.refs, &view.refs)
            || self.default != view.default_branch
            || self.query != query
        {
            self.refs.clone_from(&view.refs);
            self.default.clone_from(&view.default_branch);
            query.clone_into(&mut self.query);
            let needle = query.trim().to_lowercase();
            let mut groups = [Vec::new(), Vec::new(), Vec::new()];
            for (index, item) in self.refs.iter().enumerate() {
                if !needle.is_empty() && !item.label.to_lowercase().contains(&needle) {
                    continue;
                }
                let group = if item.remote {
                    2
                } else {
                    usize::from(self.default.as_ref() != Some(&item.name))
                };
                groups[group].push(BranchRow::Entry(index));
            }
            self.rows = groups
                .into_iter()
                .enumerate()
                .filter(|(_, rows)| !rows.is_empty())
                .flat_map(|(group, rows)| std::iter::once(BranchRow::Heading(group)).chain(rows))
                .collect();
        }
        self.rows.clone()
    }
}

#[derive(Debug)]
struct BranchChoices {
    refs: Arc<[Reference]>,
    query: String,
    command: MenuCommand,
    rows: Vec<usize>,
}

#[derive(Debug)]
struct DiffStats {
    source: Arc<Details>,
    totals: Option<(u64, u64)>,
}

#[derive(Debug, Default)]
pub(super) struct NavigationUi {
    pub tab: Tab,
    pane: Pane,
    branch_query: String,
    branch_rows: BranchRows,
    branch_context: Option<(egui::Id, egui::Pos2)>,
    switch_attempt: Option<(u64, u64, Reference)>,
    pub(super) remote_delete: Option<Reference>,
    choose_query: String,
    choices: Option<BranchChoices>,
    compare_waiting: bool,
    compare_file: Option<PathBuf>,
    preview_requested: Option<u64>,
    stash_waiting: bool,
    search: history::Search,
    show_details: bool,
    form: Option<(u64, Form)>,
    input: String,
    body: String,
    author: CommitAuthor,
    signing: Signing,
    key: String,
    query: String,
    search_field: history::SearchField,
    rows: Option<Arc<Vec<HistoryRow>>>,
    graph_width: f32,
    selected: Option<String>,
    list_focus: Option<(Id, String)>,
    diff: DiffView,
    pub(super) mode: DiffMode,
    anchor: Option<(u64, String, bool)>,
    previewed: Option<Arc<Details>>,
    diff_stats: Option<DiffStats>,
}

impl NavigationUi {
    #[cfg(test)]
    pub(super) fn open_stash_list_for_test(&mut self) {
        self.stash_waiting = true;
    }

    pub(super) fn focus_search(&mut self) {
        if self.pane == Pane::Diff && self.diff.open_search() {
            return;
        }
        self.pane = Pane::Revisions;
        self.search = history::Search::Focus;
    }

    pub(super) fn menu_available(view: Option<&NavigationView>, command: MenuCommand) -> bool {
        let Some(view) = view.filter(|view| !view.busy) else {
            return false;
        };
        match command {
            MenuCommand::NewBranch => view.head.is_some(),
            MenuCommand::Rename => view.refs.iter().any(|branch| branch.current),
            MenuCommand::Delete => candidates(view, command).next().is_some(),
            MenuCommand::Merge | MenuCommand::Squash | MenuCommand::Rebase => {
                view.refs.iter().any(|branch| branch.current)
                    && candidates(view, command).next().is_some()
            }
            MenuCommand::Update => {
                view.refs.iter().any(|branch| branch.current)
                    && view.default_branch.as_ref().is_some_and(|name| {
                        view.refs
                            .iter()
                            .any(|branch| &branch.name == name && !branch.current)
                    })
            }
            MenuCommand::Compare => {
                view.head.is_some() && candidates(view, command).next().is_some()
            }
            _ => false,
        }
    }

    pub(super) fn show_stashes(&mut self, view: &NavigationView) -> NavigationIntent {
        self.stash_waiting = true;
        intent(view, Command::ListStash)
    }

    pub(super) fn open_menu(&mut self, view: &NavigationView, command: MenuCommand) {
        self.choose_query.clear();
        let form = match command {
            MenuCommand::NewBranch => Form::Create(BranchBase::Head),
            MenuCommand::Stash => Form::Stash,
            MenuCommand::Rename => {
                let Some(branch) = view.refs.iter().find(|branch| branch.current) else {
                    return;
                };
                Form::Rename(branch.clone())
            }
            MenuCommand::Update => {
                let Some(branch) = view
                    .refs
                    .iter()
                    .find(|branch| view.default_branch.as_ref() == Some(&branch.name))
                else {
                    return;
                };
                Form::Merge(branch.clone())
            }
            _ => Form::Choose(command),
        };
        self.open(view, form);
    }

    pub(super) fn branch_picker(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        writable: bool,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        ui.set_width((ui.ctx().content_rect().width() - 24.0).clamp(175.0, 410.0));
        let enabled = writable && !view.busy && view.merge == Merge::None;
        ui.horizontal(|ui| {
            let search_width = ui.available_width() * 0.62;
            ui.vertical(|ui| {
                ui.set_width(search_width);
                c::search(
                    ui,
                    Id::unique("branch-filter"),
                    l,
                    p,
                    &mut self.branch_query,
                );
            });
            if ui
                .add_enabled(
                    enabled && view.head.is_some(),
                    Button::new(l.local("New branch", "Nova branch")).truncate(),
                )
                .clicked()
            {
                self.open(view, Form::Create(BranchBase::Head));
                ui.close();
            }
        });
        ui.separator();
        let command = self.branch_rows(ui, view, enabled, l, p);
        ui.separator();
        if enabled
            && Self::menu_available(Some(view), MenuCommand::Merge)
            && ui
                .button(l.local("Choose a branch to merge…", "Escolher branch para merge…"))
                .clicked()
        {
            self.open_menu(view, MenuCommand::Merge);
            ui.close();
        }
        command
    }

    fn branch_rows(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        enabled: bool,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        let rows = self.branch_rows.get(view, &self.branch_query);
        if rows.is_empty() {
            ui.label(l.local("No matching branches", "Nenhuma branch encontrada"));
            return None;
        }
        let headings = [
            l.local("Default branch", "Branch padrão"),
            l.local("Local branches", "Branches locais"),
            l.local("Remote-tracking references", "Referências remotas locais"),
        ];
        let mut switch = None;
        ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() * 0.42).clamp(56.0, 340.0))
            .show_rows(ui, 28.0, rows.len(), |ui, visible| {
                for index in visible {
                    let entry = match rows[index] {
                        BranchRow::Heading(group) => {
                            ui.allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.strong(headings[group]);
                                },
                            );
                            continue;
                        }
                        BranchRow::Entry(index) => &view.refs[index],
                    };
                    let response = ui
                        .push_id(entry.name.as_ref(), |ui| {
                            c::branch_choice(ui, &entry.label, entry.current, entry.current, p)
                        })
                        .inner;
                    if let Some(upstream) = &entry.upstream {
                        let tracking = entry.divergence.map_or_else(
                            || upstream.clone(),
                            |(ahead, behind)| format!("{upstream} · ↑ {ahead} ↓ {behind}"),
                        );
                        response.clone().on_hover_text(tracking);
                    }
                    if response.secondary_clicked() {
                        self.branch_context = response
                            .interact_pointer_pos()
                            .map(|pos| (response.id, pos));
                    }
                    let mut context_open =
                        self.branch_context.is_some_and(|(id, _)| id == response.id);
                    let menu = egui::Popup::menu(&response)
                        .anchor(
                            self.branch_context
                                .map_or(response.rect.center(), |(_, pos)| pos),
                        )
                        .open_bool(&mut context_open)
                        .show(|ui| {
                            self.branch_context_actions(ui, view, entry, enabled, l);
                        });
                    if !context_open && self.branch_context.is_some_and(|(id, _)| id == response.id)
                    {
                        self.branch_context = None;
                    }
                    if menu.is_some() {
                        continue;
                    }
                    if response.clicked() && enabled {
                        if entry.remote {
                            self.open(view, Form::Create(BranchBase::Ref(entry.clone())));
                            ui.close();
                        } else if !entry.current && !entry.occupied {
                            self.switch_attempt =
                                Some((view.identity, view.version, entry.clone()));
                            switch = Some(intent(view, Command::Switch(entry.clone())));
                            ui.close();
                        }
                    }
                }
            });
        switch
    }

    fn branch_context_actions(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        entry: &Reference,
        enabled: bool,
        l: Language,
    ) {
        if !entry.remote
            && ui
                .add_enabled(
                    enabled && (!entry.occupied || entry.current),
                    Button::new(l.local("Rename…", "Renomear…")),
                )
                .clicked()
        {
            self.open(view, Form::Rename(entry.clone()));
            ui.close();
        }
        if ui
            .button(l.local("Copy branch name", "Copiar nome da branch"))
            .clicked()
        {
            ui.ctx().copy_text(entry.label.clone());
            ui.close();
        }
        if !entry.remote
            && ui
                .add_enabled(
                    enabled && !entry.occupied && !entry.current,
                    Button::new(l.local("Delete…", "Excluir…")),
                )
                .clicked()
        {
            self.open(view, Form::Delete(entry.clone()));
            ui.close();
        }
        self.advanced_branch_actions(ui, view, entry, enabled, l);
        if ui
            .add_enabled(
                enabled,
                Button::new(l.local("Create branch from here…", "Criar branch a partir daqui…")),
            )
            .clicked()
        {
            self.open(view, Form::Create(BranchBase::Ref(entry.clone())));
            ui.close();
        }
    }

    fn advanced_branch_actions(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        branch: &Reference,
        enabled: bool,
        l: Language,
    ) {
        if branch.remote {
            if ui
                .add_enabled(
                    enabled && view.refs.iter().any(|reference| reference.current),
                    Button::new(l.local("Preview and merge…", "Revisar e fazer merge…")),
                )
                .clicked()
            {
                self.open(view, Form::Merge(branch.clone()));
                ui.close();
            }
            if ui
                .add_enabled(
                    enabled,
                    Button::new(l.local("Delete remote branch…", "Excluir branch remota…")),
                )
                .clicked()
            {
                self.remote_delete = Some(branch.clone());
                ui.close();
            }
        } else if !branch.current && !branch.occupied {
            if ui
                .add_enabled(
                    enabled,
                    Button::new(l.local("Force delete…", "Forçar exclusão…")),
                )
                .clicked()
            {
                self.open(view, Form::ForceDelete(branch.clone()));
                ui.close();
            }
            if view.worktree_dirty
                && ui
                    .add_enabled(
                        enabled,
                        Button::new(l.local("Stash & Switch…", "Guardar e trocar…")),
                    )
                    .clicked()
            {
                self.open(view, Form::StashAndSwitch(branch.clone()));
                ui.close();
            }
        }
    }

    pub(super) fn status(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        let mut dispatched = None;
        match &view.merge {
            Merge::Active {
                source,
                unresolved,
                can_abort,
            } => {
                ui.horizontal_wrapped(|ui| {
                    if *unresolved == 0 {
                        ui.colored_label(
                            p.success,
                            l.local("Merge ready to finish", "Merge pronto para conclusão"),
                        );
                    } else {
                        ui.colored_label(
                            p.warning,
                            format!(
                                "{} · {unresolved}",
                                l.local(
                                    "Merge in progress, conflicts pending",
                                    "Merge em andamento, conflitos pendentes"
                                )
                            ),
                        );
                    }
                    if ui
                        .add_enabled(
                            !view.busy && *unresolved == 0,
                            Button::new(l.local("Finish merge", "Concluir merge")),
                        )
                        .clicked()
                    {
                        self.open(view, Form::Finish(source.clone()));
                        self.input = l.text(Text::MergeBranches).into();
                    }
                    if ui
                        .add_enabled(
                            !view.busy,
                            Button::new(l.local("Abort merge", "Abortar merge")),
                        )
                        .clicked()
                    {
                        self.open(
                            view,
                            Form::Abort {
                                confirmed_discard: !*can_abort,
                            },
                        );
                    }
                });
            }
            Merge::Sequencer { kind, unresolved } => {
                dispatched = self.sequencer_status(ui, view, *kind, *unresolved, l, p);
            }
            Merge::None | Merge::Incompatible => {}
        }
        if let Some(notice) = view.notice.filter(|notice| actionable_notice(*notice)) {
            ui.label(notice_text(notice, l));
        }
        dispatched
    }

    fn open(&mut self, view: &NavigationView, form: Form) {
        self.input = match &form {
            Form::Rename(branch) => branch.label.clone(),
            _ => String::new(),
        };
        self.body.clear();
        self.preview_requested = None;
        self.author.clone_from(&view.author);
        self.signing = Signing::None;
        self.key.clear();
        self.form = Some((view.version, form));
    }

    fn offer_stash_after_blocked_switch(&mut self, view: &NavigationView) {
        if self
            .switch_attempt
            .as_ref()
            .is_some_and(|(identity, version, _)| {
                *identity != view.identity || *version != view.version
            })
            && let Some((identity, _, branch)) = self.switch_attempt.take()
            && view.identity == identity
            && view.notice == Some(NavigationNotice::SwitchBlocked)
            && view.worktree_dirty
            && view.merge == Merge::None
            && self.form.is_none()
            && view.refs.iter().any(|now| {
                now.name == branch.name
                    && now.commit == branch.commit
                    && !now.occupied
                    && !now.current
            })
        {
            self.open(view, Form::StashAndSwitch(branch));
        }
    }

    pub(super) fn dialog(
        &mut self,
        ui: &Ui,
        view: &NavigationView,
        checkout: &Checkout,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        self.offer_stash_after_blocked_switch(view);
        if self.stash_waiting && self.form.is_none() {
            return self.stash_dialog(ui, view, l, p);
        }
        if self.compare_waiting && self.form.is_none() {
            return self.comparison_dialog(ui, view, l, p);
        }
        let (version, form) = self.form.take()?;
        if version != view.version {
            return None;
        }
        if let Form::Choose(command) = form {
            return self.choose_dialog(ui, view, l, p, command);
        }
        let reviewed = if let Form::Merge(branch) = &form
            && branch.remote
        {
            if self.preview_requested != Some(version) {
                let request = intent(view, Command::PreviewMerge(branch.clone()));
                self.preview_requested = Some(version);
                self.form = Some((version, form));
                return Some(request);
            }
            matching_merge_preview(view, branch)
        } else {
            None
        };
        let remote_merge = matches!(&form, Form::Merge(branch) if branch.remote);
        let heading = form_heading(&form, l);
        let mut content = |ui: &mut Ui| {
            ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 124.0).max(76.0))
                .show(ui, |ui| {
                    if remote_merge {
                        merge_preview_content(ui, view, reviewed, l, p);
                    }
                    self.form_content(ui, &form, checkout, l, p);
                });
            (!matches!(form, Form::CreateTag(_)) || !self.input.trim().is_empty())
                && (!remote_merge || reviewed.is_some())
        };
        let dialog = if matches!(
            form,
            Form::DropStash { .. }
                | Form::Delete(_)
                | Form::ForceDelete(_)
                | Form::DeleteTag(_)
                | Form::Abort { .. }
                | Form::AbortSequencer(_)
        ) {
            c::destructive_dialog(
                ui,
                "navigation-operation",
                p,
                heading,
                (l.text(Text::Cancel), heading),
                !view.busy,
                |ui| {
                    content(ui);
                },
            )
        } else {
            c::modal(ui, "navigation-operation", p, heading, |ui| {
                let ready = content(ui);
                ui.horizontal_wrapped(|ui| {
                    let confirm = ui
                        .add_enabled_ui(!view.busy && ready, |ui| c::primary(ui, heading, p))
                        .inner
                        .clicked();
                    let cancel = ui.button(l.text(Text::Cancel)).clicked();
                    (confirm, cancel)
                })
                .inner
            })
        };
        if dialog.inner.0 {
            return Some(intent(view, self.form_command(form, reviewed)));
        }
        if !dialog.inner.1 && !dialog.should_close() {
            self.form = Some((version, form));
        }
        None
    }

    fn sequencer_status(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        kind: SequencerKind,
        unresolved: usize,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        let mut dispatched = None;
        let op = sequencer_name(kind, l);
        ui.horizontal_wrapped(|ui| {
            if unresolved == 0 {
                ui.colored_label(
                    p.success,
                    format!(
                        "{op}: {}",
                        l.local("ready to continue", "pronto para continuar")
                    ),
                );
            } else {
                ui.colored_label(
                    p.warning,
                    format!(
                        "{op} {} · {unresolved}",
                        l.local(
                            "in progress, conflicts pending",
                            "em andamento, conflitos pendentes"
                        )
                    ),
                );
            }
            if ui
                .add_enabled(
                    !view.busy && unresolved == 0,
                    Button::new(l.local("Continue", "Continuar")),
                )
                .clicked()
            {
                dispatched = Some(intent(view, Command::ContinueSequencer(kind)));
            }
            if ui
                .add_enabled(!view.busy, Button::new(l.local("Skip", "Pular")))
                .clicked()
            {
                dispatched = Some(intent(view, Command::SkipSequencer(kind)));
            }
            if ui
                .add_enabled(!view.busy, Button::new(l.local("Abort…", "Abortar…")))
                .clicked()
            {
                self.open(view, Form::AbortSequencer(kind));
            }
        });
        dispatched
    }

    fn form_command(&self, form: Form, reviewed: Option<&BranchMergePreview>) -> Command {
        match form {
            Form::Create(base) => Command::Create(self.input.trim().to_owned(), base),
            Form::Rename(branch) => Command::Rename(branch, self.input.trim().to_owned()),
            Form::Delete(branch) => Command::Delete(branch),
            Form::ForceDelete(branch) => Command::ForceDelete(branch),
            Form::CheckoutDetached(id) => Command::CheckoutDetached(id),
            Form::StashAndSwitch(branch) => Command::StashAndSwitch(branch),
            Form::Merge(branch) => {
                if let Some(preview) = reviewed {
                    Command::MergeReviewed(preview.head.clone(), branch, self.author.clone())
                } else {
                    Command::Merge(branch, self.author.clone())
                }
            }
            Form::Squash(branch) => Command::Squash(branch, self.author.clone()),
            Form::Rebase(branch) => Command::Rebase(branch),
            Form::Stash => {
                let message = self.input.trim();
                Command::Stash((!message.is_empty()).then(|| message.to_owned()))
            }
            Form::DropStash { index, id, .. } => Command::StashDrop {
                index,
                expected_id: id,
            },
            Form::Finish(source) => Command::Finish(
                source,
                CommitDraft {
                    title: self.input.clone(),
                    description: self.body.clone(),
                    author: self.author.clone(),
                    signing: match self.signing {
                        Signing::None => CommitSigning::None,
                        Signing::Gpg => CommitSigning::OpenPgp(self.key.trim().to_owned()),
                        Signing::Ssh => CommitSigning::Ssh(PathBuf::from(self.key.trim())),
                    },
                    ..CommitDraft::default()
                },
            ),
            Form::Abort { confirmed_discard } => {
                if confirmed_discard {
                    Command::AbortConfirmed
                } else {
                    Command::Abort
                }
            }
            Form::CreateTag(commit) => Command::CreateTag {
                name: self.input.trim().to_owned(),
                commit,
                annotation: (!self.body.trim().is_empty()).then(|| self.body.clone()),
                author: self.author.clone(),
            },
            Form::DeleteTag(tag) => Command::DeleteTag(tag),
            Form::AbortSequencer(kind) => Command::AbortSequencer(kind),
            Form::Choose(_) => unreachable!(),
        }
    }

    fn stash_dialog(
        &mut self,
        ui: &Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        let dialog = c::modal(
            ui,
            "local-stashes",
            p,
            l.local("Stashed changes", "Alterações guardadas"),
            |ui| {
                let mut outcome = StashDialogAction::None;
                if let Some(entries) = &view.stashes {
                    if entries.is_empty() {
                        ui.label(l.local("No stashed changes", "Nenhuma alteração guardada"));
                    } else {
                        ScrollArea::vertical()
                            .max_height((ui.ctx().content_rect().height() - 140.0).max(44.0))
                            .show(ui, |ui| {
                                for (index, entry) in entries.iter().enumerate() {
                                    if let Some(action) = stash_row(ui, index, entry, view.busy, l)
                                    {
                                        outcome = action;
                                    }
                                }
                            });
                    }
                } else if view.busy {
                    c::loading(
                        ui,
                        l.local("Reading local stashes…", "Lendo alterações guardadas…"),
                        None,
                    );
                } else {
                    ui.label(view.notice.map_or(
                        l.local("Stashes unavailable", "Alterações guardadas indisponíveis"),
                        |notice| notice_text(notice, l),
                    ));
                }
                (ui.button(l.text(Text::Close)).clicked(), outcome)
            },
        );
        let should_close = dialog.should_close();
        let (closed, outcome) = dialog.inner;
        match outcome {
            StashDialogAction::Drop { index, id, subject } => {
                self.stash_waiting = false;
                self.open(view, Form::DropStash { index, id, subject });
                return None;
            }
            StashDialogAction::Command(command) => {
                self.stash_waiting = false;
                return Some(intent(view, command));
            }
            StashDialogAction::Inspect(selected) => {
                self.stash_waiting = false;
                self.tab = Tab::History;
                self.pane = Pane::Details;
                self.anchor = view
                    .root
                    .as_ref()
                    .map(|root| (view.identity, root.clone(), view.all_refs));
                self.selected = Some(selected.clone());
                return Some(intent(view, Command::Details(selected, None)));
            }
            StashDialogAction::None => {}
        }
        self.stash_waiting = !closed && !should_close;
        None
    }

    fn comparison_dialog(
        &mut self,
        ui: &Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<NavigationIntent> {
        let dialog = c::modal(
            ui,
            "branch-comparison",
            p,
            l.local("Branch comparison", "Comparação de branches"),
            |ui| {
                let close = ui.button(l.text(Text::Close)).clicked();
                let mut file = None;
                if let Some(result) = &view.comparison {
                    ui.strong(&result.branch.label);
                    if let Some(selected) = &self.compare_file {
                        if ui
                            .button(l.local("Back to comparison", "Voltar à comparação"))
                            .clicked()
                        {
                            self.compare_file = None;
                        } else if let Some(patch) = result
                            .patch
                            .as_ref()
                            .filter(|patch| &patch.key.path == selected)
                        {
                            self.diff.show_commit(
                                ui,
                                Id::unique(("branch-tip-patch", selected)),
                                patch,
                                &mut self.mode,
                                l,
                                p,
                            );
                        } else {
                            comparison_feedback(ui, view, l);
                        }
                    } else {
                        file = comparison_summary(ui, result, l);
                    }
                } else {
                    comparison_feedback(ui, view, l);
                }
                (close, file)
            },
        );
        self.compare_waiting = !dialog.inner.0 && !dialog.should_close();
        if self.compare_waiting
            && let Some(path) = dialog.inner.1
        {
            self.compare_file = Some(path.clone());
            return Some(intent(view, Command::ComparePatch(path)));
        }
        None
    }

    fn choose_dialog(
        &mut self,
        ui: &Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
        command: MenuCommand,
    ) -> Option<NavigationIntent> {
        let dialog = c::modal(ui, "choose-branch", p, command.label(l), |ui| {
            c::search(
                ui,
                Id::unique("choose-local-branch"),
                l,
                p,
                &mut self.choose_query,
            );
            if self.choices.as_ref().is_none_or(|cache| {
                !Arc::ptr_eq(&cache.refs, &view.refs)
                    || cache.command != command
                    || cache.query != self.choose_query
            }) {
                let needle = self.choose_query.to_lowercase();
                let rows = view
                    .refs
                    .iter()
                    .enumerate()
                    .filter(|(_, branch)| {
                        eligible_branch(branch, command)
                            && (needle.is_empty() || branch.label.to_lowercase().contains(&needle))
                    })
                    .map(|(index, _)| index)
                    .collect();
                self.choices = Some(BranchChoices {
                    refs: view.refs.clone(),
                    query: self.choose_query.clone(),
                    command,
                    rows,
                });
            }
            let rows = &self.choices.as_ref()?.rows;
            ScrollArea::vertical()
                .id_salt("branch-choices")
                .max_height((ui.ctx().content_rect().height() - 150.0).clamp(54.0, 310.0))
                .show_rows(ui, 24.0, rows.len(), |ui, visible| {
                    visible
                        .map(|index| &view.refs[rows[index]])
                        .find(|reference| {
                            ui.add(Button::new(&reference.label).truncate()).clicked()
                        })
                        .cloned()
                })
                .inner
        });
        if let Some(branch) = dialog.inner {
            match command {
                MenuCommand::Compare => {
                    self.compare_waiting = true;
                    self.compare_file = None;
                    return Some(intent(view, Command::Compare(branch)));
                }
                MenuCommand::Delete => self.open(view, Form::Delete(branch)),
                MenuCommand::Squash => self.open(view, Form::Squash(branch)),
                MenuCommand::Rebase => self.open(view, Form::Rebase(branch)),
                _ => self.open(view, Form::Merge(branch)),
            }
        } else if !dialog.should_close() {
            self.form = Some((view.version, Form::Choose(command)));
        }
        None
    }

    fn tag_fields(&mut self, ui: &mut Ui, l: Language) {
        let name = ui.label(l.local("Tag name", "Nome da tag"));
        ui.text_edit_singleline(&mut self.input)
            .labelled_by(name.id);
        let annotation = ui.label(l.local("Annotation (optional)", "Anotação (opcional)"));
        ui.text_edit_multiline(&mut self.body)
            .labelled_by(annotation.id);
        if !self.body.trim().is_empty() {
            author(ui, &mut self.author, l);
        }
    }

    #[allow(clippy::too_many_lines)] // Keep the navigation form variants together.
    fn form_content(
        &mut self,
        ui: &mut Ui,
        form: &Form,
        checkout: &Checkout,
        l: Language,
        p: Palette,
    ) {
        match form {
            Form::Create(_) | Form::Rename(_) => field(
                ui,
                l.local("Branch name", "Nome da branch"),
                &mut self.input,
            ),
            Form::Delete(branch) => {
                ui.label(format!(
                    "{} {}",
                    l.local("Delete the integrated branch", "Excluir a branch integrada"),
                    branch.label
                ));
            }
            Form::ForceDelete(branch) => {
                ui.strong(&branch.label);
                ui.colored_label(
                    p.warning,
                    l.local(
                        "Delete this local branch even if it has unmerged commits?",
                        "Excluir esta branch local mesmo se houver commits fora da branch atual?",
                    ),
                );
            }
            Form::CheckoutDetached(id) => {
                ui.monospace(id);
                ui.label(l.local("Check out this commit in detached HEAD. Create a branch to keep any new commits.", "Abra este commit em HEAD destacado. Crie uma branch para guardar novos commits."));
            }
            Form::StashAndSwitch(branch) => {
                ui.strong(&branch.label);
                ui.label(l.local(
                    "Save tracked and untracked changes in a stash and switch to this branch. The stash stays available if checkout fails.",
                    "Guarde alterações rastreadas e não rastreadas em um stash e troque de branch. O stash fica disponível se a troca falhar.",
                ));
            }
            Form::Merge(branch) => {
                let target = match checkout {
                    Checkout::Branch(name) | Checkout::Unborn(name) | Checkout::Detached(name) => {
                        name
                    }
                };
                ui.label(format!("{} → {target}", branch.label));
                ui.label(l.local("Git requires a clean index and worktree. A three-way merge pauses for a commit.", "O Git exige o index e a árvore de trabalho limpos. O merge de três vias pausa para o commit."));
                author(ui, &mut self.author, l);
            }
            Form::CreateTag(_) => self.tag_fields(ui, l),
            Form::DeleteTag(tag) => {
                ui.strong(&tag.label);
                ui.label(l.local(
                    "Delete this tag from the local repository?",
                    "Excluir esta tag do repositório local?",
                ));
            }
            Form::Finish(_) => self.finish_merge_fields(ui, l, p),
            Form::Abort { confirmed_discard } => {
                if *confirmed_discard {
                    ui.colored_label(
                        p.warning,
                        l.local(
                            "This merge was started outside this session or edited since it began. Aborting will discard conflict edits and restore the pre-merge state.",
                            "Este merge foi iniciado fora desta sessão ou editado desde o início. Abortar descartará as edições de conflito e restaurará o estado anterior ao merge.",
                        ),
                    );
                } else {
                    ui.label(l.local(
                        "Restore the pre-merge state. Aborting discards pending merge changes.",
                        "Restaurar o estado anterior ao merge. Abortar descarta as alterações pendentes do merge.",
                    ));
                }
            }
            Form::AbortSequencer(kind) => {
                let op = sequencer_name(*kind, l);
                ui.colored_label(
                    p.warning,
                    format!(
                        "{op}: {}",
                        l.local(
                            "Aborting discards pending conflict edits and restores the branch to its previous commit.",
                            "Abortar descarta edições de conflito pendentes e restaura a branch para o commit anterior."
                        )
                    ),
                );
            }
            Form::Squash(branch) => {
                ui.strong(&branch.label);
                ui.label(l.local(
                    "Squash the selected branch into the current working tree. Review the staged changes before creating a regular commit.",
                    "Combine as alterações da branch selecionada na árvore atual. Revise o index antes de criar um commit normal.",
                ));
            }
            Form::Rebase(branch) => {
                ui.strong(&branch.label);
                ui.label(l.local(
                    "Reapply the current branch on the selected branch. This rewrites commit IDs and requires a clean worktree.",
                    "Reaplique a branch atual sobre a selecionada. Isso reescreve os hashes e exige uma árvore de trabalho limpa.",
                ));
            }
            Form::Stash => {
                ui.label(l.local(
                    "Save staged, unstaged and untracked changes in a local stash. The saved changes are removed from the working tree. Ignored files stay in place.",
                    "Guarde em um stash local as alterações no index, fora do index e os arquivos não rastreados. As alterações guardadas saem da árvore de trabalho. Arquivos ignorados ficam no lugar.",
                ));
                field(
                    ui,
                    l.local("Message (optional)", "Mensagem (opcional)"),
                    &mut self.input,
                );
            }
            Form::DropStash { index, subject, .. } => {
                ui.strong(format!("stash@{{{index}}} · {subject}"));
                ui.label(l.local(
                    "Permanently delete this stash entry? This action cannot be undone from the stash list.",
                    "Excluir permanentemente esta entrada de stash? Esta ação não pode ser desfeita pela lista de stash.",
                ));
            }
            Form::Choose(_) => unreachable!(),
        }
    }

    fn finish_merge_fields(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        field(ui, l.local("Title", "Título"), &mut self.input);
        let label = ui.label(l.local("Description", "Descrição"));
        ui.add(
            TextEdit::multiline(&mut self.body)
                .desired_width(f32::INFINITY)
                .desired_rows(2),
        )
        .labelled_by(label.id);
        author(ui, &mut self.author, l);
        c::tabs(
            ui,
            &mut self.signing,
            &[
                (Signing::None, l.local("Unsigned", "Sem assinatura")),
                (Signing::Gpg, "GPG"),
                (Signing::Ssh, "SSH"),
            ],
            p,
        );
        if self.signing != Signing::None {
            let key = if self.signing == Signing::Gpg {
                l.local("Key fingerprint", "Impressão digital da chave")
            } else {
                l.local("Absolute key path", "Caminho absoluto da chave")
            };
            field(ui, key, &mut self.key);
        }
    }
}

fn form_heading(form: &Form, l: Language) -> &'static str {
    match form {
        Form::Create(_) => l.local("Create branch", "Criar branch"),
        Form::Rename(_) => l.local("Rename branch", "Renomear branch"),
        Form::Delete(_) => l.local("Delete integrated branch", "Excluir branch integrada"),
        Form::ForceDelete(_) => l.local("Force delete branch", "Forçar exclusão da branch"),
        Form::CheckoutDetached(_) => l.local("Check out detached HEAD", "Abrir HEAD destacado"),
        Form::StashAndSwitch(_) => l.local("Stash & Switch", "Guardar e trocar"),
        Form::Merge(branch) if branch.remote => {
            l.local("Merge reviewed branch", "Fazer merge da branch revisada")
        }
        Form::Merge(_) => l.local("Review merge", "Revisar merge"),
        Form::Squash(_) => l.local("Confirm squash merge", "Confirmar merge com squash"),
        Form::Rebase(_) => l.local("Confirm rebase", "Confirmar rebase"),
        Form::Stash => l.local("Stash working changes", "Guardar alterações locais"),
        Form::DropStash { .. } => {
            l.local("Drop stash permanently", "Descartar stash permanentemente")
        }
        Form::Finish(_) => l.local("Create merge commit", "Criar commit de merge"),
        Form::Abort { .. } => l.local("Confirm merge abort", "Confirmar aborto do merge"),
        Form::CreateTag(_) => l.local("Create tag", "Criar tag"),
        Form::DeleteTag(_) => l.local("Delete local tag", "Excluir tag local"),
        Form::AbortSequencer(SequencerKind::CherryPick) => l.local(
            "Confirm cherry-pick abort",
            "Confirmar aborto do cherry-pick",
        ),
        Form::AbortSequencer(SequencerKind::Revert) => {
            l.local("Confirm revert abort", "Confirmar aborto do revert")
        }
        Form::Choose(_) => unreachable!(),
    }
}

enum StashDialogAction {
    None,
    Inspect(String),
    Command(Command),
    Drop {
        index: usize,
        id: String,
        subject: String,
    },
}

fn stash_row(
    ui: &mut Ui,
    index: usize,
    entry: &gitrust_core::navigation::StashEntry,
    busy: bool,
    l: Language,
) -> Option<StashDialogAction> {
    let mut action = None;
    ui.vertical(|ui| {
        if ui
            .add(Button::new(format!("stash@{{{index}}} · {}", entry.subject)).truncate())
            .clicked()
        {
            action = Some(StashDialogAction::Inspect(entry.id.clone()));
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui.small_button(l.local("Apply", "Aplicar")).clicked() {
                    action = Some(StashDialogAction::Command(Command::StashApply {
                        index,
                        expected_id: entry.id.clone(),
                    }));
                }
                if ui
                    .small_button(l.local("Pop", "Aplicar e remover"))
                    .clicked()
                {
                    action = Some(StashDialogAction::Command(Command::StashPop {
                        index,
                        expected_id: entry.id.clone(),
                    }));
                }
                if ui.small_button(l.local("Drop…", "Descartar…")).clicked() {
                    action = Some(StashDialogAction::Drop {
                        index,
                        id: entry.id.clone(),
                        subject: entry.subject.clone(),
                    });
                }
            });
        });
    });
    ui.separator();
    action
}

fn comparison_feedback(ui: &mut Ui, view: &NavigationView, l: Language) {
    if view.busy {
        c::loading(
            ui,
            l.local("Comparing branch tips…", "Comparando pontas das branches…"),
            None,
        );
    } else {
        ui.label(view.notice.map_or(
            l.local("Comparison no longer available", "Comparação indisponível"),
            |notice| notice_text(notice, l),
        ));
    }
}

fn comparison_summary(
    ui: &mut Ui,
    result: &gitrust_core::navigation::BranchComparison,
    l: Language,
) -> Option<PathBuf> {
    ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 162.0).max(80.0))
        .show(ui, |ui| {
            ui.monospace(format!(
                "HEAD {} ↔ {}",
                &result.head[..result.head.len().min(12)],
                &result.branch.commit[..result.branch.commit.len().min(12)]
            ));
            for (label, count, commits) in [
                (
                    l.local("Ahead", "À frente"),
                    result.ahead,
                    &result.ahead_commits,
                ),
                (
                    l.local("Behind", "Atrás"),
                    result.behind,
                    &result.behind_commits,
                ),
            ] {
                ui.collapsing(format!("{label} · {count}"), |ui| {
                    for commit in commits {
                        ui.label(format!(
                            "{} · {}",
                            &commit.id[..commit.id.len().min(12)],
                            commit.subject
                        ));
                    }
                    if count > commits.len() as u64 {
                        ui.label(l.local(
                            "Showing the first 100 commits",
                            "Exibindo os primeiros 100 commits",
                        ));
                    }
                });
            }
            ui.heading(l.local("Diff between tips", "Diff entre as pontas"));
            if result.files.is_empty() {
                ui.label(l.local(
                    "The two tips contain the same files.",
                    "As duas pontas têm os mesmos arquivos.",
                ));
            }
            let row_height = ui.spacing().interact_size.y;
            let mut selected = None;
            ScrollArea::vertical()
                .id_salt("branch-tip-files")
                .max_height(160.0)
                .show_rows(ui, row_height, result.files.len(), |ui, range| {
                    for file in &result.files[range] {
                        if ui
                            .add(Button::new(file.path.to_string_lossy()).truncate())
                            .clicked()
                        {
                            selected = Some(file.path.clone());
                        }
                    }
                });
            selected
        })
        .inner
}

fn matching_merge_preview<'a>(
    view: &'a NavigationView,
    branch: &Reference,
) -> Option<&'a BranchMergePreview> {
    view.merge_preview.as_ref().filter(|preview| {
        preview.branch.name == branch.name
            && preview.branch.commit == branch.commit
            && view.head.as_deref() == Some(preview.head.as_str())
    })
}

fn merge_preview_content(
    ui: &mut Ui,
    view: &NavigationView,
    preview: Option<&BranchMergePreview>,
    l: Language,
    p: Palette,
) {
    if let Some(preview) = preview {
        if preview.clean {
            ui.strong(l.local(
                "Merge preview found no conflicts.",
                "A prévia do merge não encontrou conflitos.",
            ));
        } else {
            ui.colored_label(
                p.warning,
                l.local(
                    "Merge preview found conflicts",
                    "A prévia do merge encontrou conflitos",
                ),
            );
            for path in preview.conflicts.iter().take(12) {
                ui.label(path.to_string_lossy());
            }
            if preview.conflicts.len() > 12 {
                ui.label(format!(
                    "{} {}",
                    preview.conflicts.len(),
                    l.local("conflicted paths in total", "arquivos em conflito no total")
                ));
            }
        }
    } else if view.busy {
        c::loading(
            ui,
            l.local(
                "Checking merge conflicts…",
                "Verificando conflitos do merge…",
            ),
            None,
        );
    } else {
        ui.label(view.notice.map_or(
            l.local("Merge preview unavailable", "Prévia de merge indisponível"),
            |notice| notice_text(notice, l),
        ));
    }
}

fn candidates(view: &NavigationView, command: MenuCommand) -> impl Iterator<Item = &Reference> {
    view.refs
        .iter()
        .filter(move |branch| eligible_branch(branch, command))
}

fn eligible_branch(branch: &Reference, command: MenuCommand) -> bool {
    !branch.current
        && match command {
            MenuCommand::Compare | MenuCommand::Merge => true,
            MenuCommand::Delete => !branch.remote && !branch.occupied,
            _ => !branch.remote,
        }
}

fn intent(view: &NavigationView, command: Command) -> NavigationIntent {
    NavigationIntent {
        version: view.version,
        command,
    }
}

fn field(ui: &mut Ui, name: &str, value: &mut String) {
    let label = ui.label(name);
    ui.add(TextEdit::singleline(value).desired_width(f32::INFINITY))
        .labelled_by(label.id);
}

fn author(ui: &mut Ui, value: &mut CommitAuthor, l: Language) {
    field(ui, l.local("Author name", "Nome do autor"), &mut value.name);
    field(
        ui,
        l.local("Author email", "E-mail do autor"),
        &mut value.email,
    );
}

fn notice_text(notice: NavigationNotice, l: Language) -> &'static str {
    use NavigationNotice as N;
    match notice {
        N::TagsUpdated => l.local("Local tags updated.", "Tags locais atualizadas."),
        N::BranchUpdated => l.local("Branch updated.", "Branch atualizada."),
        N::Integrated => l.local("Branch already integrated.", "Branch já integrada."),
        N::FastForward => l.local("Fast-forward completed.", "Fast-forward concluído."),
        N::SquashStaged => l.local(
            "Squashed changes staged for review",
            "Alterações combinadas no index para revisão",
        ),
        N::SquashConflicts => l.local(
            "Resolve squash conflicts in Changes before committing",
            "Resolva os conflitos do squash em Alterações antes do commit",
        ),
        N::Stashed => l.local(
            "Working changes saved in a local stash",
            "Alterações guardadas em um stash local",
        ),
        N::StashedAndSwitched => l.local("Changes stashed and branch switched.", "Alterações guardadas e branch trocada."),
        N::StashedSwitchBlocked => l.local("Changes were stashed. Check the current branch before retrying checkout.", "As alterações foram guardadas. Confira a branch atual antes de tentar a troca de novo."),
        N::StashApplied => l.local(
            "Stash applied to the working tree.",
            "Stash aplicado na árvore de trabalho.",
        ),
        N::StashPopped => l.local(
            "Stash applied and removed from the list.",
            "Stash aplicado e removido da lista.",
        ),
        N::StashDropped => l.local("Stash dropped.", "Stash descartado."),
        N::StashConflicts => l.local(
            "Resolve stash conflicts in Changes. The stash entry was preserved.",
            "Resolva os conflitos do stash em Alterações. A entrada de stash foi mantida.",
        ),
        N::MergePending => l.local(
            "Merge applied. Review the state before finishing.",
            "Merge aplicado. Revise o estado antes de concluir.",
        ),
        N::MergeCommitted => l.local("Merge commit created.", "Commit de merge criado."),
        N::MergeAborted => l.local("Merge aborted.", "Merge abortado."),
        N::SequencerCompleted(SequencerKind::CherryPick) => {
            l.local("Commit cherry-picked.", "Commit aplicado via cherry-pick.")
        }
        N::SequencerCompleted(SequencerKind::Revert) => {
            l.local("Revert commit created.", "Commit de reversão criado.")
        }
        N::SequencerPending => l.local(
            "Operation paused. Resolve conflicts in Changes or skip the commit.",
            "Operação pausada. Resolva os conflitos em Alterações ou pule o commit.",
        ),
        N::SequencerContinued => l.local("Operation continued.", "Operação continuada."),
        N::SequencerSkipped => l.local("Commit skipped.", "Commit pulado."),
        N::SequencerAborted => l.local("Operation aborted.", "Operação abortada."),
        N::Stale => l.local(
            "Repository changed. Refresh and review the current state.",
            "O repositório mudou. Atualize e revise o estado atual.",
        ),
        N::InvalidRef => l.local("Invalid branch or commit.", "Branch ou commit inválido."),
        N::Occupied => l.local(
            "The branch is checked out in a worktree.",
            "A branch está aberta em uma árvore de trabalho.",
        ),
        N::Unmerged => l.local(
            "The branch has commits outside the current history.",
            "A branch contém commits fora do histórico atual.",
        ),
        N::SwitchBlocked => l.local(
            "Git refused to switch branches to protect local data.",
            "O Git recusou a troca de branch para proteger dados locais.",
        ),
        N::Dirty => l.local(
            "Git could not proceed without disturbing local files.",
            "O Git não pôde continuar sem interferir nos arquivos locais.",
        ),
        N::AuthorRequired => l.local(
            "Enter a valid author name and email.",
            "Informe nome e e-mail de autor válidos.",
        ),
        N::SigningFailed => l.local(
            "The requested signer failed.",
            "O assinador selecionado falhou.",
        ),
        N::Incompatible => l.local(
            "Another Git operation or repository feature blocks this action.",
            "Outra operação Git ou recurso do repositório impede esta ação.",
        ),
        N::Cancelled => l.local(
            "Operation cancelled. Review the refreshed state.",
            "Operação cancelada. Revise o estado atualizado.",
        ),
        N::Failed => l.local(
            "Git refused the operation. Review the branch name and repository state.",
            "O Git recusou a operação. Revise o nome da branch e o estado do repositório.",
        ),
    }
}

fn sequencer_name(kind: SequencerKind, l: Language) -> &'static str {
    match kind {
        SequencerKind::CherryPick => l.local("Cherry-pick", "Cherry-pick"),
        SequencerKind::Revert => l.local("Revert", "Revert"),
    }
}

pub(super) fn has_status(view: &NavigationView) -> bool {
    matches!(view.merge, Merge::Active { .. } | Merge::Sequencer { .. })
        || view.notice.is_some_and(actionable_notice)
}

fn actionable_notice(notice: NavigationNotice) -> bool {
    !matches!(
        notice,
        NavigationNotice::BranchUpdated
            | NavigationNotice::TagsUpdated
            | NavigationNotice::Integrated
            | NavigationNotice::FastForward
            | NavigationNotice::SquashStaged
            | NavigationNotice::Stashed
            | NavigationNotice::StashedAndSwitched
            | NavigationNotice::StashApplied
            | NavigationNotice::StashPopped
            | NavigationNotice::StashDropped
            | NavigationNotice::MergeCommitted
            | NavigationNotice::MergeAborted
            | NavigationNotice::SequencerCompleted(_)
            | NavigationNotice::SequencerContinued
            | NavigationNotice::SequencerSkipped
            | NavigationNotice::SequencerAborted
    )
}
