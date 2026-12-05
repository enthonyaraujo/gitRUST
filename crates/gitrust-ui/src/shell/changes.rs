mod composer;

use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
    sync::Arc,
};

use egui::{Id, Panel, RichText, ScrollArea, TextEdit, Ui};
use gitrust_core::{
    changes::{
        ChangeKey, ChangeSide, ChangedPath, ChangesCommand, ChangesIntent, ChangesNotice,
        ChangesView, CommitDraft, CommitSigning, ConflictInfo, ConflictKind, ConflictResolution,
        DiscardMode, DiscardReview, LastCommitSummary, PartialActions, PatchSelection,
    },
    workspaces::{Checkout, Workspace},
};

use crate::{
    components as c,
    diff::{Diff, DiffMode, DiffView},
    i18n::{Language, Text},
    theme::Palette,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Pane {
    #[default]
    Files,
    Diff,
    Commit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Signing {
    #[default]
    None,
    OpenPgp,
    Ssh,
}

#[derive(Debug, Default)]
#[allow(clippy::struct_excessive_bools)] // Independent filter, dialog and submission states.
pub(super) struct ChangesUi {
    identity: Option<u64>,
    rows: Option<Arc<[ChangedPath]>>,
    signed: Signing,
    key: String,
    pane: Pane,
    query: String,
    query_dirty: bool,
    filtered: Vec<usize>,
    counts: [usize; 4],
    file_count: usize,
    filtered_staged: usize,
    filtered_eligible: usize,
    focus: Option<Id>,
    reveal_filter: bool,
    selected: HashSet<ChangeKey>,
    current: Option<ChangeKey>,
    list_focus: Option<(Id, ChangeKey)>,
    pub(super) diff_mode: DiffMode,
    diff: DiffView,
    partial: BTreeSet<PatchSelection>,
    draft: CommitDraft,
    prefill: Option<Arc<CommitDraft>>,
    restored_message: Option<Arc<(String, String)>>,
    seen_version: Option<u64>,
    author_dialog: bool,
    coauthor: Option<composer::Coauthor>,
    amend_confirmation: Option<u64>,
    undo_confirmation: Option<(u64, LastCommitSummary)>,
    partial_confirmation: Option<(u64, ChangeKey, Vec<PatchSelection>)>,
    submitted: bool,
    large_commit: bool,
    ignore_open: bool,
    ignore_draft: Option<String>,
}

impl ChangesUi {
    #[allow(clippy::too_many_lines)] // Keep the two workspace layouts and action priority together.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        workspace: &Workspace,
        view: &ChangesView,
        enabled: bool,
        layout: &mut super::repositories::WorkspaceLayout,
        clean: impl FnOnce(&mut Ui),
    ) -> Option<ChangesIntent> {
        let (l, p) = (layout.language, layout.palette);
        if view.notice != Some(ChangesNotice::LargeObject) {
            self.large_commit = false;
        }
        let action = self.synchronize(view);
        let enabled = enabled && !view.busy;
        let compact = super::repositories::single_pane(ui);
        let mut command = None;
        if compact {
            layout.tabs(ui, l, p);
            c::tabs(
                ui,
                &mut self.pane,
                &[
                    (Pane::Files, l.local("Files", "Arquivos")),
                    (Pane::Diff, l.local("Diff", "Diff")),
                    (Pane::Commit, l.local("Commit", "Commit")),
                ],
                p,
            );
            match self.pane {
                Pane::Files | Pane::Diff
                    if view.rows.is_empty() && (self.pane == Pane::Diff || !self.reveal_filter) =>
                {
                    if self.pane == Pane::Files {
                        self.files(ui, view, l, p);
                    }
                    c::panel(p.background, 8).show(ui, clean);
                }
                Pane::Files => {
                    command = ui
                        .add_enabled_ui(enabled, |ui| self.files(ui, view, l, p))
                        .inner;
                }
                Pane::Diff => {
                    command = ui
                        .add_enabled_ui(enabled, |ui| self.preview(ui, view, l, p))
                        .inner;
                }
                Pane::Commit => {
                    command = self.composer(ui, workspace, view, l, p, enabled);
                }
            }
        } else {
            layout.sidebar_width = Some(c::repository_sidebar(ui, p, layout.delta, |ui| {
                layout.tabs(ui, l, p);
                let height = ui.available_height();
                let max = (height * 0.5).clamp(105.0, 290.0);
                let has_undo = view
                    .last_commit
                    .as_ref()
                    .is_some_and(|commit| commit.can_undo);
                let min_composer = if has_undo { 132.0 } else { 98.0 };
                let default_composer = if has_undo {
                    (height * 0.36).clamp(138.0, 218.0).min(max)
                } else {
                    (height * 0.32).clamp(105.0, 184.0).min(max)
                };
                Panel::bottom("changes-composer")
                    .default_size(default_composer)
                    .resizable(true)
                    .size_range(min_composer..=max)
                    .frame(c::panel(p.surface, 4))
                    .show(ui, |ui| {
                        command = self.composer(ui, workspace, view, l, p, enabled);
                    });
                command = ui
                    .add_enabled_ui(enabled, |ui| self.files(ui, view, l, p))
                    .inner
                    .or(command.take());
            }));
            c::panel(p.background, 8).show(ui, |ui| {
                if view.rows.is_empty() {
                    clean(ui);
                } else {
                    command = ui
                        .add_enabled_ui(enabled, |ui| self.preview(ui, view, l, p))
                        .inner
                        .or(command.take());
                }
            });
        }
        command = self
            .show_modals(ui, workspace, view, enabled, layout.github_profile, l, p)
            .or(command);
        let mut command = command.or(action.filter(|_| enabled))?;
        if let ChangesCommand::Commit(draft) | ChangesCommand::CommitReviewed(draft) = &mut command
        {
            if let Some(profile) = layout.github_profile {
                fill_missing_author(&mut draft.author, profile);
            }
            if !draft.author.is_valid() {
                self.author_dialog = true;
                ui.ctx().request_repaint();
                return None;
            }
            self.submitted = true;
            self.large_commit = false;
        }
        Some(ChangesIntent {
            version: view.version,
            command,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn show_modals(
        &mut self,
        ui: &Ui,
        workspace: &Workspace,
        view: &ChangesView,
        enabled: bool,
        github_profile: Option<&gitrust_core::github::Profile>,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let mut command = self.ignore_modal(ui, view, enabled, l, p);
        if let Some(review) = &view.discard {
            command = discard_dialog(ui, review, enabled, l, p).or(command);
        }
        if self.author_dialog {
            command = self
                .show_author(ui, workspace, github_profile, l, p)
                .or(command);
        }
        if self.coauthor.is_some() {
            self.show_coauthor(ui, l, p);
        }
        if self.amend_confirmation == Some(view.version) {
            command = self
                .confirm_amend(
                    ui,
                    view.last_commit.as_ref().is_some_and(|last| last.pushed),
                    enabled,
                    l,
                    p,
                )
                .or(command);
        }
        if let Some((version, key, selection)) = self.partial_confirmation.as_ref()
            && *version == view.version
            && view.preview.as_ref().is_some_and(|preview| {
                preview.key == *key && preview.partial == PartialActions::Worktree
            })
        {
            let modal = c::destructive_dialog(
                ui,
                "confirm-partial-discard",
                p,
                l.local("Discard selected lines?", "Descartar linhas selecionadas?"),
                (
                    l.text(Text::Cancel),
                    l.local("Discard selection", "Descartar seleção"),
                ),
                enabled,
                |ui| {
                    ui.label(key.path.to_string_lossy());
                    ui.label(l.local("This permanently removes the selected working-tree changes.", "Isso remove permanentemente as alterações selecionadas do diretório de trabalho."));
                },
            );
            if modal.inner.0 {
                command = Some(ChangesCommand::DiscardPartial(
                    key.clone(),
                    selection.clone(),
                ));
            }
            if modal.inner.0 || modal.inner.1 || modal.should_close() {
                self.partial_confirmation = None;
            }
        }
        if self
            .undo_confirmation
            .as_ref()
            .is_some_and(|(version, _)| *version == view.version)
        {
            command = self
                .confirm_undo(ui, !view.rows.is_empty(), enabled, l, p)
                .or(command);
        }
        command
    }

    pub(super) fn focus(&mut self, summary: bool) {
        if !summary && self.pane == Pane::Diff && self.diff.open_search() {
            return;
        }
        self.pane = if summary { Pane::Commit } else { Pane::Files };
        self.reveal_filter |= !summary;
        self.focus = Some(Id::unique(if summary {
            "commit-summary"
        } else {
            "changes-search"
        }));
    }

    #[allow(clippy::too_many_lines)] // Reconcile workspace snapshots in one pass.
    fn synchronize(&mut self, view: &ChangesView) -> Option<ChangesCommand> {
        let switched = self.identity != Some(view.identity);
        if switched {
            self.ignore_open = false;
            self.ignore_draft = None;
        }
        if switched {
            let mode = self.diff_mode;
            *self = Self {
                identity: Some(view.identity),
                diff_mode: mode,
                reveal_filter: self.reveal_filter && self.focus.is_some(),
                focus: self.focus.take(),
                ..Self::default()
            };
        }
        if self
            .rows
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &view.rows))
        {
            self.rows = Some(view.rows.clone());
            self.file_count = view
                .rows
                .iter()
                .map(|row| &row.key.path)
                .collect::<HashSet<_>>()
                .len();
            self.counts = [0; 4];
            for row in view.rows.iter() {
                self.counts[side_index(row.key.side)] += 1;
            }
            self.query_dirty = true;
            if !self.selected.is_empty() {
                let keys: HashSet<_> = view.rows.iter().map(|row| &row.key).collect();
                self.selected.retain(|key| keys.contains(key));
            }
            self.current = self
                .current
                .take()
                .filter(|key| view.rows.iter().any(|row| row.key == *key));
        }
        if let Some(draft) = &view.draft
            && self
                .prefill
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, draft))
        {
            self.prefill = Some(draft.clone());
            if draft.amend {
                self.draft.title.clone_from(&draft.title);
                self.draft.description.clone_from(&draft.description);
                self.draft.amend = true;
            }
            if self.draft.author.name.is_empty() {
                self.draft.author.name.clone_from(&draft.author.name);
            }
            if self.draft.author.email.is_empty() {
                self.draft.author.email.clone_from(&draft.author.email);
            }
            if self.signed == Signing::None {
                match &draft.signing {
                    CommitSigning::None => {}
                    CommitSigning::OpenPgp(fingerprint) => {
                        self.signed = Signing::OpenPgp;
                        self.key.clone_from(fingerprint);
                    }
                    CommitSigning::Ssh(path) => {
                        self.signed = Signing::Ssh;
                        self.key = path.to_string_lossy().into_owned();
                    }
                }
            }
        }
        if let Some(restored) = &view.restored_message
            && self
                .restored_message
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, restored))
        {
            self.restored_message = Some(restored.clone());
            self.draft.title.clone_from(&restored.0);
            self.draft.description.clone_from(&restored.1);
            self.draft.amend = false;
        }
        if !view.busy && self.seen_version != Some(view.version) {
            self.seen_version = Some(view.version);
            self.amend_confirmation = None;
            self.undo_confirmation = None;
            self.partial_confirmation = None;
            self.partial.clear();
            if self.submitted && view.notice == Some(ChangesNotice::Committed) {
                self.submitted = false;
                self.draft.title.clear();
                self.draft.description.clear();
                self.draft.amend = false;
                self.draft.options.signoff = false;
                self.draft.options.allow_empty = false;
                self.draft.options.push_after = false;
                self.signed = Signing::None;
                self.key.clear();
            }
            return if switched {
                Some(ChangesCommand::LoadAuthor)
            } else {
                self.current.clone().map(ChangesCommand::Preview)
            };
        }
        None
    }

    fn ignore_modal(
        &mut self,
        ui: &Ui,
        view: &ChangesView,
        enabled: bool,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        if !self.ignore_open {
            return None;
        }
        let dialog = c::modal(
            ui,
            "edit-root-ignore",
            p,
            l.local("Edit .gitignore", "Editar .gitignore"),
            |ui| {
                let mut write = None;
                if let Some(expected) = &view.ignore_text {
                    let draft = self
                        .ignore_draft
                        .get_or_insert_with(|| expected.to_string());
                    ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(draft)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(8),
                        );
                    });
                    if ui
                        .add_enabled(
                            enabled && draft != expected.as_ref(),
                            egui::Button::new(l.local("Save rules", "Salvar regras")),
                        )
                        .clicked()
                    {
                        write = Some(ChangesCommand::Ignore(
                            gitrust_core::changes::IgnoreEdit::Replace {
                                expected: expected.to_string(),
                                text: draft.clone(),
                            },
                        ));
                    }
                } else if view.busy {
                    c::loading(
                        ui,
                        l.local("Reading ignore rules…", "Lendo regras de ignore…"),
                        None,
                    );
                } else {
                    ui.label(l.local(
                        "Could not read the root .gitignore as text.",
                        "Não foi possível ler o .gitignore da raiz como texto.",
                    ));
                }
                (write, ui.button(l.text(Text::Close)).clicked())
            },
        );
        if dialog.inner.0.is_some() || dialog.inner.1 || dialog.should_close() {
            self.ignore_open = false;
            self.ignore_draft = None;
        }
        dialog.inner.0
    }

    fn file_menu(
        &self,
        response: &egui::Response,
        row: &ChangedPath,
        l: Language,
    ) -> Option<ChangesCommand> {
        let mut action = None;
        response.context_menu(|ui| {
            let keys = if self.selected.contains(&row.key) {
                self.rows
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|candidate| self.selected.contains(&candidate.key))
                    .map(|candidate| candidate.key.clone())
                    .collect::<Vec<_>>()
            } else {
                vec![row.key.clone()]
            };
            let staged = keys
                .iter()
                .filter(|key| key.side == ChangeSide::Staged)
                .cloned()
                .collect::<Vec<_>>();
            let other = keys
                .iter()
                .filter(|key| key.side != ChangeSide::Staged)
                .cloned()
                .collect::<Vec<_>>();
            let discard = keys
                .into_iter()
                .filter(|key| key.side != ChangeSide::Conflict)
                .collect::<Vec<_>>();
            for (label, keys, command) in [
                (
                    l.local("Stage selected", "Preparar seleção"),
                    other,
                    ChangesCommand::Stage as fn(Vec<ChangeKey>) -> ChangesCommand,
                ),
                (
                    l.local("Unstage selected", "Retirar seleção"),
                    staged,
                    ChangesCommand::Unstage,
                ),
                (
                    l.local("Review discard…", "Revisar descarte…"),
                    discard,
                    ChangesCommand::ReviewDiscard,
                ),
            ] {
                if ui
                    .add_enabled(!keys.is_empty(), egui::Button::new(label))
                    .clicked()
                {
                    action = Some(command(keys));
                    ui.close();
                }
            }
            if row.key.side != ChangeSide::Staged
                && row.status != 'D'
                && ui
                    .button(l.local("Open in editor", "Abrir no editor"))
                    .clicked()
            {
                action = Some(ChangesCommand::OpenInEditor(row.key.path.clone()));
                ui.close();
            }
            if row.status != 'D'
                && ui
                    .button(l.local(
                        "Show file in file manager",
                        "Mostrar arquivo no gerenciador",
                    ))
                    .clicked()
            {
                action = Some(ChangesCommand::RevealFile(row.key.path.clone()));
                ui.close();
            }
            if row.key.side == ChangeSide::Untracked {
                action = untracked_menu(ui, row, l).or(action.take());
            }
        });
        action
    }

    #[allow(clippy::too_many_lines)] // Keep the file list and its controls in one layout.
    fn files(
        &mut self,
        ui: &mut Ui,
        view: &ChangesView,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let file_count = self.file_count;
        let count = if file_count == 1 {
            l.local("1 changed file", "1 arquivo alterado").to_owned()
        } else {
            format!(
                "{file_count} {}",
                l.local("changed files", "arquivos alterados")
            )
        };
        if std::mem::take(&mut self.query_dirty) {
            self.filter(&view.rows);
        }
        let mut action = self.file_header(ui, view, &count, l, p);
        if ui
            .small_button(l.local("Edit .gitignore…", "Editar .gitignore…"))
            .clicked()
            && !view.busy
        {
            self.ignore_open = true;
            self.ignore_draft = None;
            action = Some(ChangesCommand::LoadIgnore);
        }
        if self.counts[3] > 0 {
            let conflicts = self.counts[3];
            let resolved_markers = view
                .rows
                .iter()
                .filter(|row| {
                    row.key.side == ChangeSide::Conflict
                        && row.conflict.is_some_and(|info| info.markers == Some(0))
                })
                .count();
            let banner = if conflicts == 1 {
                l.local(
                    "1 conflicted file remaining",
                    "1 arquivo em conflito pendente",
                )
                .to_owned()
            } else {
                format!(
                    "{conflicts} {}",
                    l.local(
                        "conflicted files remaining",
                        "arquivos em conflito pendentes"
                    )
                )
            };
            let banner = if resolved_markers > 0 {
                format!(
                    "{banner} ({resolved_markers} {})",
                    l.local(
                        "marker-free, ready to stage",
                        "sem marcadores, pronto para preparar"
                    )
                )
            } else {
                banner
            };
            ui.colored_label(p.warning, banner);
        }
        if view.rows.is_empty() && !self.reveal_filter {
            return action;
        }
        let search = Id::unique("changes-search");
        if self.focus == Some(search) {
            ui.memory_mut(|memory| memory.request_focus(search));
            self.focus = None;
        }
        if c::search(ui, search, l, p, &mut self.query).changed() {
            self.query_dirty = true;
        }
        if std::mem::take(&mut self.query_dirty) {
            self.filter(&view.rows);
        }
        if !view.rows.is_empty() {
            ui.menu_button(l.local("Index actions", "Ações do index"), |ui| {
                self.count_badges(ui, l, p);
                if let Some(command) = self.file_actions(ui, view, l) {
                    action = Some(command);
                    ui.close();
                }
            });
        }
        if self.filtered.is_empty() {
            ui.label(
                RichText::new(if view.rows.is_empty() {
                    l.local("No local changes", "Sem alterações locais")
                } else {
                    l.local("No matching changes", "Nenhuma alteração encontrada")
                })
                .color(p.muted),
            );
        }
        self.file_list(ui, view, l, p).or(action)
    }

    fn file_list(
        &mut self,
        ui: &mut Ui,
        view: &ChangesView,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let mut action = None;
        let mut target = None;
        if ui.is_enabled()
            && let Some((focus, key)) = self.list_focus.as_ref()
            && let Some(pressed) = c::list_key(ui, *focus)
            && let Some(old) = self
                .filtered
                .iter()
                .position(|&index| view.rows[index].key == *key)
        {
            let index = c::keyboard_target(old, self.filtered.len(), pressed);
            let key = view.rows[self.filtered[index]].key.clone();
            if pressed == egui::Key::Space {
                self.select_file(&key, egui::Modifiers::COMMAND);
            } else {
                self.select_file(&key, egui::Modifiers::NONE);
                self.current = Some(key.clone());
                self.partial.clear();
                if pressed == egui::Key::Enter {
                    self.pane = Pane::Diff;
                }
                action = Some(ChangesCommand::Preview(key));
            }
            target = Some(index);
        }
        let mut scroll = ScrollArea::vertical()
            .id_salt("changed-paths")
            .auto_shrink([false, false]);
        if let Some(index) = target {
            scroll = c::reveal_list_index(ui, scroll, "changed-paths", index, 24.0);
        }
        scroll.show_rows(ui, 24.0, self.filtered.len(), |ui, visible| {
            for index in visible {
                let row = &view.rows[self.filtered[index]];
                ui.push_id(&row.key, |ui| {
                    if let Some(command) = self.file_row(ui, row, target == Some(index), l, p) {
                        action = Some(command);
                    }
                });
            }
        });
        action
    }

    fn file_header(
        &self,
        ui: &mut Ui,
        view: &ChangesView,
        count: &str,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let all_staged =
            self.filtered_eligible > 0 && self.filtered_staged == self.filtered_eligible;
        let mut checked = all_staged;
        let label = l.local(
            "Include all filtered files in commit",
            "Incluir todos os arquivos filtrados no commit",
        );
        let header = c::panel(p.elevated, 4).show(ui, |ui| {
            ui.horizontal(|ui| {
                let response = ui
                    .add_enabled(
                        self.filtered_eligible > 0,
                        egui::Checkbox::without_text(&mut checked)
                            .indeterminate(self.filtered_staged > 0 && !all_staged),
                    )
                    .accessible_name(label)
                    .on_hover_text(label);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 24.0),
                    egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                    |ui| ui.colored_label(p.text, count),
                );
                response.changed()
            })
            .inner
        });
        let rect = header.response.rect;
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(1.0, p.divider),
        );
        header.inner.then(|| {
            let keys = self
                .filtered
                .iter()
                .map(|&index| &view.rows[index].key)
                .filter(|key| {
                    key.side != ChangeSide::Conflict
                        && (key.side == ChangeSide::Staged) == all_staged
                })
                .cloned()
                .collect();
            if all_staged {
                ChangesCommand::Unstage(keys)
            } else {
                ChangesCommand::Stage(keys)
            }
        })
    }

    fn count_badges(&self, ui: &mut Ui, l: Language, p: Palette) {
        ui.horizontal_wrapped(|ui| {
            for (side, count) in [
                (ChangeSide::Staged, self.counts[0]),
                (ChangeSide::Unstaged, self.counts[1]),
                (ChangeSide::Untracked, self.counts[2]),
                (ChangeSide::Conflict, self.counts[3]),
            ] {
                if count != 0 {
                    c::badge(
                        ui,
                        &format!("{} {count}", side_name(side, l)),
                        p.text,
                        p.elevated,
                    );
                }
            }
        });
    }

    fn filter(&mut self, rows: &[ChangedPath]) {
        let query = self.query.trim().to_lowercase();
        self.filtered =
            rows.iter()
                .enumerate()
                .filter(|(_, row)| {
                    query.is_empty()
                        || row
                            .key
                            .path
                            .to_string_lossy()
                            .to_lowercase()
                            .contains(&query)
                        || row.from.as_ref().is_some_and(|old| {
                            old.to_string_lossy().to_lowercase().contains(&query)
                        })
                })
                .map(|(index, _)| index)
                .collect();
        self.filtered_staged = self
            .filtered
            .iter()
            .filter(|&&i| rows[i].key.side == ChangeSide::Staged)
            .count();
        self.filtered_eligible = self
            .filtered
            .iter()
            .filter(|&&i| rows[i].key.side != ChangeSide::Conflict)
            .count();
    }

    fn file_row(
        &mut self,
        ui: &mut Ui,
        row: &ChangedPath,
        focus: bool,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let path = row.key.path.to_string_lossy();
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            let mut staged = row.key.side == ChangeSide::Staged;
            let label = match row.key.side {
                ChangeSide::Staged => l.local("Unstage", "Retirar"),
                ChangeSide::Conflict => l.local("Stage resolution", "Preparar resolução"),
                _ => l.local("Stage", "Preparar"),
            };
            let check = ui
                .add(egui::Checkbox::without_text(&mut staged))
                .accessible_name(format!("{label} {path}"))
                .on_hover_text(label);
            if check.changed() {
                let keys = vec![row.key.clone()];
                return Some(if staged {
                    ChangesCommand::Stage(keys)
                } else {
                    ChangesCommand::Unstage(keys)
                });
            }
            ui.label(
                RichText::new(row.status.to_string())
                    .monospace()
                    .color(p.accent),
            );
            let layer = side_name(row.key.side, l);
            let caption = if let Some(info) = row.conflict {
                format!("{layer} · {path} ({})", conflict_badge(info, l))
            } else {
                format!("{layer} · {path}")
            };
            let response = ui
                .add(
                    egui::Button::selectable(self.selected.contains(&row.key), &caption).truncate(),
                )
                .on_hover_text(if let Some(old) = &row.from {
                    format!("{layer} · {} → {path}", old.to_string_lossy())
                } else {
                    caption
                });
            if c::list_focus(&response, focus) {
                self.list_focus = Some((response.id, row.key.clone()));
            }
            if let Some(action) = self.file_menu(&response, row, l) {
                return Some(action);
            }
            if response.clicked() {
                self.select_file(&row.key, ui.input(|input| input.modifiers));
                self.current = Some(row.key.clone());
                self.partial.clear();
                self.pane = Pane::Diff;
                return Some(ChangesCommand::Preview(row.key.clone()));
            }
            None
        })
        .inner
    }

    fn select_file(&mut self, key: &ChangeKey, modifiers: egui::Modifiers) {
        if modifiers.shift
            && let (Some(rows), Some(anchor)) = (&self.rows, &self.current)
        {
            let position = |key: &ChangeKey| {
                self.filtered
                    .iter()
                    .position(|&index| rows[index].key == *key)
            };
            if let Some((from, to)) = position(anchor).zip(position(key)) {
                if !modifiers.command {
                    self.selected.clear();
                }
                self.selected.extend(
                    self.filtered[from.min(to)..=from.max(to)]
                        .iter()
                        .map(|&i| rows[i].key.clone()),
                );
                return;
            }
        }
        if modifiers.command {
            if !self.selected.remove(key) {
                self.selected.insert(key.clone());
            }
        } else {
            self.selected.clear();
            self.selected.insert(key.clone());
        }
    }

    fn file_actions(
        &mut self,
        ui: &mut Ui,
        view: &ChangesView,
        l: Language,
    ) -> Option<ChangesCommand> {
        let eligible_stage = |key: &&ChangeKey| {
            matches!(
                key.side,
                ChangeSide::Unstaged | ChangeSide::Untracked | ChangeSide::Conflict
            )
        };
        let eligible_unstage = |key: &&ChangeKey| key.side == ChangeSide::Staged;
        let selected = || self.selected.iter();
        ui.horizontal_wrapped(|ui| {
            for (label, enabled, stage, all) in [
                (
                    l.local("Stage", "Preparar"),
                    selected().any(|key| eligible_stage(&key)),
                    true,
                    false,
                ),
                (
                    l.local("Unstage", "Retirar"),
                    selected().any(|key| eligible_unstage(&key)),
                    false,
                    false,
                ),
                (
                    l.local("Stage all", "Preparar todos"),
                    view.rows.iter().any(|row| {
                        eligible_stage(&&row.key) && row.key.side != ChangeSide::Conflict
                    }),
                    true,
                    true,
                ),
                (
                    l.local("Unstage all", "Retirar todos"),
                    self.counts[0] != 0,
                    false,
                    true,
                ),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    let keys = view
                        .rows
                        .iter()
                        .map(|row| &row.key)
                        .filter(|key| {
                            (all || self.selected.contains(key))
                                && (if stage {
                                    eligible_stage(key)
                                } else {
                                    eligible_unstage(key)
                                })
                                && (!all || key.side != ChangeSide::Conflict)
                        })
                        .cloned()
                        .collect();
                    return Some(if stage {
                        ChangesCommand::Stage(keys)
                    } else {
                        ChangesCommand::Unstage(keys)
                    });
                }
            }
            if ui
                .add_enabled(
                    selected().any(|key| key.side != ChangeSide::Conflict),
                    egui::Button::new(l.local("Review discard", "Revisar descarte")),
                )
                .clicked()
            {
                return Some(ChangesCommand::ReviewDiscard(
                    view.rows
                        .iter()
                        .map(|row| &row.key)
                        .filter(|key| {
                            key.side != ChangeSide::Conflict && self.selected.contains(key)
                        })
                        .cloned()
                        .collect(),
                ));
            }
            if ui
                .add_enabled(
                    view.rows
                        .iter()
                        .any(|row| row.key.side != ChangeSide::Conflict),
                    egui::Button::new(l.local("Discard all…", "Descartar tudo…")),
                )
                .clicked()
            {
                return Some(ChangesCommand::ReviewDiscard(
                    view.rows
                        .iter()
                        .map(|row| &row.key)
                        .filter(|key| key.side != ChangeSide::Conflict)
                        .cloned()
                        .collect(),
                ));
            }
            None
        })
        .inner
    }

    fn preview(
        &mut self,
        ui: &mut Ui,
        view: &ChangesView,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let Some(patch) = &view.preview else {
            ui.label(
                RichText::new(l.local(
                    "Select a file to inspect its changes.",
                    "Selecione um arquivo para inspecionar as alterações.",
                ))
                .color(p.muted),
            );
            return None;
        };
        ui.label(RichText::new(patch.key.path.to_string_lossy()).strong());
        let side = patch.key.side;
        if let Some(options) = DiffView::option_controls(ui, patch, l) {
            self.partial.clear();
            return Some(ChangesCommand::PreviewOptions(patch.key.clone(), options));
        }
        if patch.binary
            && side != ChangeSide::Staged
            && ui
                .small_button(l.local("Open binary file", "Abrir arquivo binário"))
                .clicked()
        {
            return Some(ChangesCommand::OpenInEditor(patch.key.path.clone()));
        }
        ui.colored_label(p.muted, side_description(side, l));
        if patch.binary {
            ui.colored_label(p.warning, l.text(Text::Binary));
        }
        let action = if side == ChangeSide::Conflict {
            let info = view
                .rows
                .iter()
                .find(|row| row.key == patch.key)
                .and_then(|row| row.conflict);
            conflict_resolution_bar(ui, &patch.key, info, l, p)
        } else if patch.partial != PartialActions::None {
            let label = if side == ChangeSide::Staged {
                l.local("Unstage selection", "Retirar seleção")
            } else {
                l.local("Stage selection", "Preparar seleção")
            };
            ui.horizontal_wrapped(|ui| {
                let selected = !self.partial.is_empty();
                if patch.partial == PartialActions::Worktree
                    && ui
                        .add_enabled(
                            selected,
                            egui::Button::new(l.local("Discard selection…", "Descartar seleção…")),
                        )
                        .clicked()
                {
                    self.partial_confirmation = Some((
                        view.version,
                        patch.key.clone(),
                        self.partial.iter().copied().collect(),
                    ));
                }
                ui.add_enabled(selected, egui::Button::new(label))
                    .clicked()
                    .then(|| {
                        ChangesCommand::Partial(
                            patch.key.clone(),
                            self.partial.iter().copied().collect(),
                        )
                    })
            })
            .inner
        } else {
            ui.colored_label(
                p.muted,
                l.local(
                    "Partial staging is unavailable for this content, mode or path change.",
                    "A seleção parcial está indisponível para este conteúdo ou alteração de modo ou caminho.",
                ),
            );
            None
        };
        self.diff.show_with_selection(
            ui,
            Id::unique(("real-change", &patch.key)),
            Diff::Real(patch),
            &mut self.diff_mode,
            l,
            p,
            Some(&mut self.partial),
        );
        if let Some(item) = self.diff.take_discard_request() {
            self.partial_confirmation = Some((view.version, patch.key.clone(), vec![item]));
        }
        action
    }

    fn commit_command(&self) -> ChangesCommand {
        if self.large_commit {
            ChangesCommand::CommitReviewed(self.make_draft())
        } else {
            ChangesCommand::Commit(self.make_draft())
        }
    }

    fn make_draft(&self) -> CommitDraft {
        let mut draft = self.draft.clone();
        draft.options.push_after &= !draft.amend;
        draft.signing = match self.signed {
            Signing::None => CommitSigning::None,
            Signing::OpenPgp => CommitSigning::OpenPgp(self.key.trim().to_owned()),
            Signing::Ssh => CommitSigning::Ssh(PathBuf::from(self.key.trim())),
        };
        draft
    }

    fn show_author(
        &mut self,
        ui: &Ui,
        workspace: &Workspace,
        profile: Option<&gitrust_core::github::Profile>,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let mut action = None;
        let modal = c::modal(
            ui,
            "commit-author",
            p,
            l.local("Author and signing", "Autoria e assinatura"),
            |ui| {
                if let Some(profile) = profile
                    && ui
                        .button(format!(
                            "{} @{}",
                            l.local("Use GitHub identity", "Usar identidade do GitHub"),
                            profile.login
                        ))
                        .clicked()
                {
                    self.draft.author = github_author(profile);
                }
                text_field(
                    ui,
                    l.local("Name", "Nome"),
                    &mut self.draft.author.name,
                    false,
                );
                text_field(
                    ui,
                    l.local("Email", "E-mail"),
                    &mut self.draft.author.email,
                    false,
                );
                ui.label(l.local(
                    "This identity is recorded in the commit. Amend preserves the original author.",
                    "Esta identidade é registrada no commit. A emenda preserva a autoria original.",
                ));
                c::tabs(
                    ui,
                    &mut self.signed,
                    &[
                        (Signing::None, l.local("Unsigned", "Sem assinatura")),
                        (Signing::OpenPgp, "GPG"),
                        (Signing::Ssh, "SSH"),
                    ],
                    p,
                );
                match self.signed {
                    Signing::None => {}
                    Signing::OpenPgp => text_field(
                        ui,
                        l.local("Key fingerprint", "Impressão digital da chave"),
                        &mut self.key,
                        false,
                    ),
                    Signing::Ssh => text_field(
                        ui,
                        l.local("Absolute key path", "Caminho absoluto da chave"),
                        &mut self.key,
                        false,
                    ),
                }
                if matches!(workspace.checkout, Checkout::Branch(_)) {
                    if self.draft.amend {
                        if ui
                            .button(l.local("Leave amend", "Sair da emenda"))
                            .clicked()
                        {
                            self.draft.amend = false;
                        }
                    } else if ui
                        .button(l.local("Edit last commit", "Editar último commit"))
                        .clicked()
                    {
                        action = Some(ChangesCommand::LoadAmend);
                    }
                }
                c::primary(ui, l.local("Done", "Concluir"), p).clicked()
            },
        );
        if action.is_some() || modal.inner || modal.should_close() {
            self.author_dialog = false;
        }
        action
    }

    fn confirm_amend(
        &mut self,
        ui: &Ui,
        pushed: bool,
        enabled: bool,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let modal = c::destructive_dialog(
            ui,
            "confirm-rewrite",
            p,
            l.local("Rewrite last commit?", "Reescrever último commit?"),
            (
                l.text(Text::Cancel),
                l.local("Rewrite commit", "Reescrever commit"),
            ),
            enabled,
            |ui| {
                ui.label(l.local(
                    "This replaces the current branch tip with a new commit ID.",
                    "Isso substitui a ponta da branch atual por um novo ID de commit.",
                ));
                if pushed {
                    ui.colored_label(p.warning, l.local(
                        "This commit is already on the upstream branch. Amending it rewrites shared history.",
                        "Este commit já está na branch upstream. Alterá-lo reescreve o histórico compartilhado.",
                    ));
                }
            },
        );
        if modal.inner.0 || modal.inner.1 || modal.should_close() {
            self.amend_confirmation = None;
        }
        modal.inner.0.then(|| self.commit_command())
    }

    fn confirm_undo(
        &mut self,
        ui: &Ui,
        dirty: bool,
        enabled: bool,
        l: Language,
        p: Palette,
    ) -> Option<ChangesCommand> {
        let (_, summary) = self.undo_confirmation.clone()?;
        let modal = c::destructive_dialog(
            ui,
            "undo-last-commit-confirm",
            p,
            l.local("Confirm undo commit", "Confirmar desfazer commit"),
            (
                l.text(Text::Cancel),
                l.local("Undo commit", "Desfazer commit"),
            ),
            enabled,
            |ui| {
                ui.strong(&summary.subject);
                if summary.pushed {
                    ui.colored_label(
                        p.warning,
                        l.local(
                            "This commit has already been pushed to the remote branch. Undoing it rewrites local history and will require a force push.",
                            "Este commit já foi enviado para a branch remota. Desfazê-lo reescreve o histórico local e exigirá force push.",
                        ),
                    );
                }
                if dirty {
                    ui.label(l.local(
                        "You have uncommitted changes. The undone commit's changes will be combined into the staging area alongside your current edits.",
                        "Você tem alterações não commitadas. As alterações do commit desfeito serão combinadas no index junto às suas edições atuais.",
                    ));
                }
            },
        );
        if modal.inner.0 || modal.inner.1 || modal.should_close() {
            self.undo_confirmation = None;
        }
        modal.inner.0.then_some(ChangesCommand::UndoCommit {
            expected_head: summary.id,
        })
    }
}

fn conflict_badge(info: ConflictInfo, l: Language) -> String {
    match info.kind {
        ConflictKind::ModifyDelete { .. } => {
            l.local("modify/delete", "modificado/excluído").to_owned()
        }
        ConflictKind::Content => match info.markers {
            Some(0) => l
                .local("0 markers · ready", "0 marcadores · pronto")
                .to_owned(),
            Some(1) => l.local("1 conflict", "1 conflito").to_owned(),
            Some(count) => format!("{count} {}", l.local("conflicts", "conflitos")),
            None => l.local("unresolved", "não resolvido").to_owned(),
        },
    }
}

fn conflict_resolution_bar(
    ui: &mut Ui,
    key: &ChangeKey,
    info: Option<ConflictInfo>,
    l: Language,
    p: Palette,
) -> Option<ChangesCommand> {
    let mut action = None;
    let (ours_label, theirs_label) = match info.map(|info| info.kind) {
        Some(ConflictKind::ModifyDelete {
            ours_present,
            theirs_present,
        }) => (
            if ours_present {
                l.local("Keep Ours", "Manter nosso")
            } else {
                l.local("Delete (Ours)", "Excluir (nosso)")
            },
            if theirs_present {
                l.local("Keep Theirs", "Manter deles")
            } else {
                l.local("Delete (Theirs)", "Excluir (deles)")
            },
        ),
        _ => (
            l.local("Use Ours", "Usar nosso"),
            l.local("Use Theirs", "Usar deles"),
        ),
    };
    if let Some(info) = info {
        let status = match (info.kind, info.markers) {
            (ConflictKind::Content, Some(0)) => l.local(
                "No conflict markers left on disk. Review and mark resolved.",
                "Nenhum marcador de conflito restante no disco. Revise e marque como resolvido.",
            ),
            (ConflictKind::Content, Some(_)) => l.local(
                "Resolve conflict markers in your editor or choose one side below.",
                "Resolva os marcadores de conflito no editor ou escolha um lado abaixo.",
            ),
            (ConflictKind::ModifyDelete { .. }, _) => l.local(
                "One side deleted this file while the other modified it. Choose whether to keep or delete.",
                "Um lado excluiu este arquivo enquanto o outro o modificou. Escolha manter ou excluir.",
            ),
            _ => l.local(
                "Choose a resolution strategy or edit the file externally.",
                "Escolha uma estratégia de resolução ou edite o arquivo externamente.",
            ),
        };
        ui.colored_label(
            if info.markers == Some(0) {
                p.success
            } else {
                p.warning
            },
            status,
        );
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(l.local("Open in Editor", "Abrir no editor"))
            .clicked()
        {
            action = Some(ChangesCommand::OpenInEditor(key.path.clone()));
        }
        if ui.button(ours_label).clicked() {
            action = Some(ChangesCommand::ResolveConflict {
                path: key.path.clone(),
                strategy: ConflictResolution::Ours,
            });
        }
        if ui.button(theirs_label).clicked() {
            action = Some(ChangesCommand::ResolveConflict {
                path: key.path.clone(),
                strategy: ConflictResolution::Theirs,
            });
        }
        if c::primary(ui, l.local("Mark Resolved", "Marcar como resolvido"), p).clicked() {
            action = Some(ChangesCommand::Stage(vec![key.clone()]));
        }
    });
    action
}

fn fill_missing_author(
    author: &mut gitrust_core::changes::CommitAuthor,
    profile: &gitrust_core::github::Profile,
) {
    let fallback = github_author(profile);
    if author.name.trim().is_empty() {
        author.name = fallback.name;
    }
    if author.email.trim().is_empty() {
        author.email = fallback.email;
    }
}

fn github_author(profile: &gitrust_core::github::Profile) -> gitrust_core::changes::CommitAuthor {
    gitrust_core::changes::CommitAuthor {
        name: profile
            .name
            .as_ref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&profile.login)
            .clone(),
        email: format!("{}+{}@users.noreply.github.com", profile.id, profile.login),
    }
}

fn text_field(ui: &mut Ui, label: &str, value: &mut String, multiline: bool) {
    let label = ui.label(label);
    let editor = if multiline {
        TextEdit::multiline(value).desired_rows(2)
    } else {
        TextEdit::singleline(value)
    };
    ui.add(editor.desired_width(f32::INFINITY))
        .labelled_by(label.id);
}

fn discard_dialog(
    ui: &Ui,
    review: &DiscardReview,
    enabled: bool,
    l: Language,
    p: Palette,
) -> Option<ChangesCommand> {
    let contains_untracked = review
        .files
        .iter()
        .any(|file| file.key.side == ChangeSide::Untracked);
    let title = if review.trash_failed {
        l.local(
            "OS Trash unavailable — permanent delete?",
            "Lixeira indisponível — excluir permanentemente?",
        )
    } else {
        l.local("Review discard", "Revisar descarte")
    };
    let (label, mode) = if review.trash_failed {
        (
            l.local(
                "Delete untracked files permanently",
                "Excluir arquivos não rastreados permanentemente",
            ),
            DiscardMode::Permanent,
        )
    } else if contains_untracked {
        (
            l.local(
                "Discard and move untracked to Trash",
                "Descartar e mover não rastreados para a Lixeira",
            ),
            DiscardMode::Trash,
        )
    } else {
        (
            l.local("Discard changes", "Descartar alterações"),
            DiscardMode::Trash,
        )
    };
    let modal = c::destructive_dialog(
        ui,
        "discard-real-changes",
        p,
        title,
        (l.text(Text::Cancel), label),
        enabled,
        |ui| {
            if review.trash_failed {
                ui.colored_label(
                p.error,
                l.local(
                    "Moving untracked files to the OS Trash failed. Confirm only if you want to delete them permanently.",
                    "Não foi possível mover arquivos não rastreados para a Lixeira. Confirme apenas se deseja excluí-los permanentemente.",
                ),
            );
            } else {
                ui.colored_label(
                p.warning,
                if contains_untracked {
                    l.local(
                        "Tracked modifications cannot be recovered from Git. Untracked files will be moved to the OS Trash.",
                        "Modificações rastreadas não podem ser recuperadas pelo Git. Arquivos não rastreados serão movidos para a Lixeira.",
                    )
                } else {
                    l.local(
                        "Git cannot recover discarded working-tree content.",
                        "O Git não consegue recuperar o conteúdo descartado da árvore de trabalho.",
                    )
                },
            );
            }
            discard_files(ui, review, l, p);
        },
    );
    if modal.inner.0 {
        Some(ChangesCommand::Discard {
            id: review.id,
            mode,
        })
    } else if modal.inner.1 || modal.should_close() {
        Some(ChangesCommand::DismissDiscard)
    } else {
        None
    }
}

pub(super) fn discard_files(ui: &mut Ui, review: &DiscardReview, l: Language, p: Palette) {
    let id = ui.make_persistent_id(("discard-selection", review.id));
    let mut selected = ui.data(|data| data.get_temp::<usize>(id));
    ScrollArea::vertical()
        .id_salt("discard-file-list")
        .max_height((ui.ctx().content_rect().height() - 250.0).clamp(55.0, 165.0))
        .show_rows(ui, 24.0, review.files.len(), |ui, visible| {
            for index in visible {
                let file = &review.files[index];
                if ui
                    .add(
                        egui::Button::selectable(
                            selected == Some(index),
                            file.key.path.to_string_lossy(),
                        )
                        .truncate(),
                    )
                    .clicked()
                {
                    selected = (selected != Some(index)).then_some(index);
                }
            }
        });
    ui.data_mut(|data| {
        if let Some(index) = selected {
            data.insert_temp(id, index);
        } else {
            data.remove::<usize>(id);
        }
    });
    let Some(file) = selected.and_then(|index| review.files.get(index)) else {
        return;
    };
    if file.binary {
        ui.label(l.text(Text::Binary));
    }
    ScrollArea::vertical()
        .id_salt("discard-file-preview")
        .max_height(90.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&file.text).monospace())
                    .wrap()
                    .selectable(true),
            );
        });
    let trash_failed = review.trash_failed;
    let version = match file.key.side {
        ChangeSide::Staged => l.local(
            "Restore index and working tree from HEAD.",
            "Restaura o index e a árvore de trabalho a partir do HEAD.",
        ),
        ChangeSide::Unstaged => l.local(
            "Restore working tree from the index.",
            "Restaura a árvore de trabalho a partir do index.",
        ),
        ChangeSide::Untracked if trash_failed => l.local(
            "Permanently delete the untracked file.",
            "Exclui permanentemente o arquivo não rastreado.",
        ),
        ChangeSide::Untracked => l.local(
            "Move the untracked file to the OS Trash.",
            "Move o arquivo não rastreado para a Lixeira do sistema.",
        ),
        ChangeSide::Conflict => "",
    };
    ui.colored_label(p.muted, version);
}

pub(super) fn can_save_or_discard(view: &ChangesView) -> bool {
    !view.rows.is_empty()
        && view
            .rows
            .iter()
            .all(|row| row.key.side != ChangeSide::Conflict)
}

pub(super) fn notice(view: &ChangesView, l: Language) -> Option<(bool, &str)> {
    Some(match view.notice? {
        ChangesNotice::Updated => (true, l.local("Changes updated.", "Alterações atualizadas.")),
        ChangesNotice::Committed => (true, l.local("Commit created.", "Commit criado.")),
        ChangesNotice::Undone => (true, l.local("Last commit undone.", "Último commit desfeito.")),
        ChangesNotice::Stale => (false, l.local("Repository changed. Review the refreshed changes and retry.", "O repositório mudou. Revise as alterações atualizadas e tente novamente.")),
        ChangesNotice::AuthorRequired => (false, l.local("Enter a valid name and email under Author and signing.", "Informe nome e e-mail válidos em Autoria e assinatura.")),
        ChangesNotice::LargeObject => (false, l.local("A staged blob exceeds 100 MiB. Confirm before committing.", "Um blob no index excede 100 MiB. Confirme antes do commit.")),
        ChangesNotice::SigningFailed => (false, l.local("Signing failed or was required. Verify the authorized signer and key.", "A assinatura falhou ou era obrigatória. Verifique o assinador autorizado e a chave.")),
        ChangesNotice::TrashUnavailable => (false, l.local("Could not move untracked files to the OS Trash. Confirm permanent deletion or delete manually.", "Não foi possível mover arquivos não rastreados para a Lixeira. Confirme a exclusão permanente ou remova manualmente.")),
        ChangesNotice::Unsupported => (false, l.local("Git rejected this operation for the selected state or message. Review the selection.", "O Git rejeitou a operação para o estado ou mensagem selecionados. Revise a seleção.")),
        ChangesNotice::Failed => (false, l.local("Operation interrupted or failed. Check the current files and index before retrying.", "Operação interrompida ou malsucedida. Confira os arquivos e o index atuais antes de tentar novamente.")),
    })
}

const fn side_index(side: ChangeSide) -> usize {
    match side {
        ChangeSide::Staged => 0,
        ChangeSide::Unstaged => 1,
        ChangeSide::Untracked => 2,
        ChangeSide::Conflict => 3,
    }
}

fn untracked_menu(ui: &mut Ui, row: &ChangedPath, l: Language) -> Option<ChangesCommand> {
    use gitrust_core::changes::{IgnoreEdit, IgnoreKind};
    let mut action = None;
    ui.separator();
    for (kind, available, label) in [
        (
            IgnoreKind::File,
            true,
            l.local("Ignore file", "Ignorar arquivo"),
        ),
        (
            IgnoreKind::Extension,
            row.key.path.extension().is_some(),
            l.local("Ignore *.ext", "Ignorar *.ext"),
        ),
        (
            IgnoreKind::Folder,
            row.key.path.components().count() > 1,
            l.local("Ignore folder", "Ignorar pasta"),
        ),
    ] {
        if ui
            .add_enabled(available, egui::Button::new(label))
            .clicked()
        {
            action = Some(ChangesCommand::Ignore(IgnoreEdit::Append {
                path: row.key.path.clone(),
                kind,
            }));
            ui.close();
        }
    }
    action
}

fn side_name(side: ChangeSide, l: Language) -> &'static str {
    match side {
        ChangeSide::Staged => l.local("Staged", "No index"),
        ChangeSide::Unstaged => l.local("Unstaged", "Fora do index"),
        ChangeSide::Untracked => l.local("Untracked", "Não rastreado"),
        ChangeSide::Conflict => l.local("Conflict", "Conflito"),
    }
}

fn side_description(side: ChangeSide, l: Language) -> &'static str {
    match side {
        ChangeSide::Staged => l.local("Staged · HEAD → index", "No index · HEAD → index"),
        ChangeSide::Unstaged => l.local(
            "Unstaged · index → working tree",
            "Fora do index · index → árvore de trabalho",
        ),
        ChangeSide::Untracked => l.local(
            "Untracked · new working-tree file",
            "Não rastreado · arquivo novo na árvore de trabalho",
        ),
        ChangeSide::Conflict => l.local("Conflict · combined diff", "Conflito · diff combinado"),
    }
}

#[cfg(test)]
mod author_tests {
    use super::*;

    #[test]
    fn connected_profile_completes_only_missing_commit_fields() {
        let profile = gitrust_core::github::Profile {
            id: 42,
            login: "fixture".into(),
            name: None,
        };
        let mut author = gitrust_core::changes::CommitAuthor::default();
        fill_missing_author(&mut author, &profile);
        assert!(author.is_valid());
        assert_eq!(author.name, "fixture");
        assert_eq!(author.email, "42+fixture@users.noreply.github.com");
        author.email = "author@example.invalid".into();
        fill_missing_author(&mut author, &profile);
        assert_eq!(author.email, "author@example.invalid");
    }
}

#[cfg(test)]
mod workflow_tests {
    use super::*;

    #[test]
    fn shift_selects_the_visible_file_range() {
        let rows: Arc<[_]> = (0..5)
            .map(|index| ChangedPath {
                key: ChangeKey {
                    path: format!("file-{index}").into(),
                    side: ChangeSide::Unstaged,
                },
                status: 'M',
                from: None,
                mode_changed: false,
                conflict: None,
            })
            .collect();
        let mut changes = ChangesUi {
            rows: Some(rows.clone()),
            filtered: vec![0, 2, 3, 4],
            current: Some(rows[0].key.clone()),
            selected: HashSet::from([rows[0].key.clone()]),
            ..ChangesUi::default()
        };
        changes.select_file(&rows[3].key, egui::Modifiers::SHIFT);
        assert_eq!(
            changes.selected,
            HashSet::from([
                rows[0].key.clone(),
                rows[2].key.clone(),
                rows[3].key.clone()
            ])
        );
    }

    #[test]
    fn amend_warns_when_the_branch_tip_is_already_pushed() {
        fn contains_warning(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(text) => text
                    .galley
                    .job
                    .text
                    .contains("already on the upstream branch"),
                egui::Shape::Vec(items) => items.iter().any(contains_warning),
                _ => false,
            }
        }
        for pushed in [false, true] {
            let ctx = egui::Context::default();
            let mut changes = ChangesUi::default();
            let mut observed = false;
            for _ in 0..3 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    assert!(
                        changes
                            .confirm_amend(
                                ui,
                                pushed,
                                true,
                                Language::English,
                                Palette::for_theme(egui::Theme::Dark),
                            )
                            .is_none()
                    );
                });
                observed |= output
                    .shapes
                    .iter()
                    .any(|shape| contains_warning(&shape.shape));
                output.textures_delta.clear();
            }
            assert_eq!(observed, pushed);
        }
    }
}
