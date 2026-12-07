use egui::{
    Button, FontId, Id, Label, Margin, Panel, RichText, ScrollArea, Stroke, Ui, pos2, vec2,
};
use gitrust_core::navigation::{
    BranchBase, Details, HistoryQuery, HistoryRow, Merge, Pagination, SignatureKind,
};

use super::super::repositories::{WorkspaceLayout, single_pane};
use super::{
    Arc, Command, Form, MenuCommand, NavigationIntent, NavigationUi, NavigationView, Pane, intent,
};
use crate::{
    components as c,
    diff::DiffView,
    i18n::{Language, Text},
    theme::{Palette, size, weight},
};

const HISTORY_ROW_HEIGHT: f32 = 48.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Search {
    #[default]
    Closed,
    Open,
    Focus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SearchField {
    #[default]
    Message,
    Author,
    Sha,
    Path,
}

impl SearchField {
    fn label(self, l: Language) -> &'static str {
        match self {
            Self::Message => l.local("Message", "Mensagem"),
            Self::Author => l.local("Author", "Autor"),
            Self::Sha => l.local("Commit SHA", "SHA do commit"),
            Self::Path => l.local("File path", "Caminho do arquivo"),
        }
    }

    fn query(self, text: &str) -> HistoryQuery {
        match self {
            Self::Message => HistoryQuery::Message(text.to_owned()),
            Self::Author => HistoryQuery::Author(text.to_owned()),
            Self::Sha => HistoryQuery::Sha(text.to_owned()),
            Self::Path => HistoryQuery::Path(text.into()),
        }
    }
}

impl NavigationUi {
    pub(in crate::shell) fn history(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        writable: bool,
        l: Language,
        p: Palette,
        layout: &mut WorkspaceLayout,
    ) -> Option<NavigationIntent> {
        let anchor = view
            .root
            .as_ref()
            .map(|root| (view.identity, root.clone(), view.all_refs));
        if self.anchor != anchor || view.pagination == Pagination::Initial {
            self.anchor = anchor;
            self.selected = None;
            self.previewed = None;
            self.pane = Pane::Revisions;
        }
        if view.root.is_none() {
            layout.tabs(ui, l, p);
            if !view.refs.is_empty()
                && ui
                    .button(l.local("Show all branches", "Mostrar todas as branches"))
                    .clicked()
            {
                return Some(intent(view, Command::UseAllRefs(true)));
            }
            ui.label(l.text(Text::NoHistory));
            return None;
        }
        let mut command = None;
        if single_pane(ui) {
            layout.tabs(ui, l, p);
            c::tabs(
                ui,
                &mut self.pane,
                &[
                    (Pane::Revisions, l.local("Commits", "Commits")),
                    (Pane::Details, l.local("Details", "Detalhes")),
                    (Pane::Diff, l.local("Diff", "Diff")),
                ],
                p,
            );
            command = match self.pane {
                Pane::Revisions => self.revisions(ui, view, writable && layout.readable, l, p),
                Pane::Details => self.details(ui, view, writable, l),
                Pane::Diff => self.patch(ui, view, l, p),
            };
        } else {
            layout.sidebar_width = Some(c::repository_sidebar(ui, p, layout.delta, |ui| {
                layout.tabs(ui, l, p);
                command = self.revisions(ui, view, writable && layout.readable, l, p);
            }));
            let inspector = if ui.available_width() >= 590.0 && ui.available_height() >= 245.0 {
                c::panel(p.background, 0)
                    .show(ui, |ui| {
                        self.inspector(
                            ui,
                            view,
                            writable,
                            l,
                            p,
                            layout.readable && command.is_none(),
                        )
                    })
                    .inner
            } else {
                let mut show_patch = self.pane == Pane::Diff;
                c::tabs(
                    ui,
                    &mut show_patch,
                    &[
                        (false, l.local("Commit details", "Detalhes do commit")),
                        (true, "Diff"),
                    ],
                    p,
                );
                if show_patch {
                    self.pane = Pane::Diff;
                    self.patch(ui, view, l, p)
                } else {
                    self.details(ui, view, writable, l)
                }
            };
            command = command.or(inspector);
        }
        if !layout.readable || view.busy {
            return None;
        }
        if command.is_none() {
            if view.search_results.is_none() && view.pagination == Pagination::Initial {
                command = Some(Command::More);
            } else if self.selected.is_none() && view.details.is_none() {
                let rows = view
                    .search_results
                    .as_ref()
                    .map_or(&view.history, |results| &results.rows);
                if let Some(entry) = rows.first() {
                    let revision = &entry.revision;
                    self.selected = Some(revision.id.clone());
                    command = Some(Command::Details(revision.id.clone(), None));
                }
            }
        }
        if let Some(Command::Details(id, _)) = &command {
            self.selected = Some(id.clone());
        }
        command.map(|command| intent(view, command))
    }

    fn revisions(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        writable: bool,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        if let Some(command) = self.history_controls(ui, view, l, p) {
            self.selected = None;
            return Some(command);
        }
        let rows = view
            .search_results
            .as_ref()
            .map_or(&view.history, |results| &results.rows);
        let changed_rows = self.rows.as_ref().is_none_or(|old| !Arc::ptr_eq(old, rows));
        if changed_rows {
            self.rows = Some(rows.clone());
            let lanes = rows
                .iter()
                .map(|row| {
                    row.edges
                        .iter()
                        .fold(row.node, |index, &(from, to)| index.max(from).max(to))
                })
                .max()
                .unwrap_or(0);
            self.graph_width = match lanes {
                0 => 18.0,
                1..=3 => 32.0,
                _ => 66.0,
            };
        }
        let mut action = None;
        if let Some(results) = &view.search_results {
            if results.rows.is_empty() {
                ui.label(l.local("No matching commits", "Nenhum commit encontrado"));
            } else if results.truncated {
                ui.colored_label(
                    p.muted,
                    l.local(
                        "Showing the first 200 matches. Refine your search.",
                        "Mostrando os primeiros 200 resultados. Refine a busca.",
                    ),
                );
            }
        } else if view.pagination == Pagination::More {
            action = Panel::bottom("history-pagination")
                .frame(c::panel(p.surface, 0))
                .show(ui, |ui| {
                    ui.add_enabled(
                        !view.busy,
                        Button::new(l.local("Load more commits", "Carregar mais commits")),
                    )
                    .clicked()
                    .then_some(Command::More)
                })
                .inner;
        } else if view.pagination == Pagination::Limit {
            ui.colored_label(
                p.muted,
                l.local(
                    "History limit reached for this view",
                    "Limite de histórico atingido nesta visão",
                ),
            );
        }
        self.revision_list(ui, view, rows, writable, l, p)
            .or(action)
    }

    #[allow(clippy::too_many_arguments)]
    fn revision_list(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        rows: &[HistoryRow],
        writable: bool,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        let mut action = None;
        let mut target = None;
        if !view.busy
            && let Some((focus, key)) = self.list_focus.as_ref()
            && let Some(pressed) = c::list_key(ui, *focus)
            && let Some(old) = rows.iter().position(|row| row.revision.id == *key)
        {
            let index = c::keyboard_target(old, rows.len(), pressed);
            let id = rows[index].revision.id.clone();
            self.selected = Some(id.clone());
            if pressed == egui::Key::Enter {
                self.pane = Pane::Details;
            }
            action = Some(Command::Details(id, None));
            target = Some(index);
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut scroll = ScrollArea::vertical()
                .id_salt("real-history-rows")
                .auto_shrink([false; 2]);
            if let Some(index) = target {
                scroll = c::reveal_list_index(
                    ui,
                    scroll,
                    "real-history-rows",
                    index,
                    HISTORY_ROW_HEIGHT,
                );
            }
            scroll.show_rows(ui, HISTORY_ROW_HEIGHT, rows.len(), |ui, range| {
                for index in range {
                    let entry = &rows[index];
                    ui.push_id(&entry.revision.id, |ui| {
                        let previous = index.checked_sub(1).and_then(|previous| rows.get(previous));
                        let row = self.revision_row(ui, view, entry, previous, l, p);
                        if c::list_focus(&row, target == Some(index)) {
                            self.list_focus = Some((row.id, entry.revision.id.clone()));
                        }
                        if row.clicked() && !view.busy {
                            action = Some(Command::Details(entry.revision.id.clone(), None));
                            self.pane = Pane::Details;
                        }
                        row.context_menu(|ui| {
                            if ui
                                .button(l.local("Copy commit SHA", "Copiar SHA do commit"))
                                .clicked()
                            {
                                ui.ctx().copy_text(entry.revision.id.clone());
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    !view.busy,
                                    Button::new(
                                        l.local("Open commit details", "Abrir detalhes do commit"),
                                    ),
                                )
                                .clicked()
                            {
                                action = Some(Command::Details(entry.revision.id.clone(), None));
                                self.pane = Pane::Details;
                                ui.close();
                            }
                            if let Some(selected) = revision_actions(ui, view, entry, writable, l) {
                                action = Some(selected);
                            }
                            self.commit_actions(ui, view, entry, writable, l);
                        });
                    });
                }
            });
        });
        action
    }

    fn commit_actions(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        entry: &HistoryRow,
        writable: bool,
        l: Language,
    ) {
        ui.separator();
        let enabled = writable && !view.busy && view.merge == Merge::None;
        ui.add_enabled_ui(enabled, |ui| {
            let id = &entry.revision.id;
            if ui
                .button(l.local("Check out commit…", "Abrir commit…"))
                .clicked()
            {
                self.open(view, Form::CheckoutDetached(id.clone()));
                ui.close();
            }
            if ui.button(l.local("Create tag…", "Criar tag…")).clicked() {
                self.open(view, Form::CreateTag(id.clone()));
                ui.close();
            }
            if let Some(tags) = view.tags.get(id) {
                for tag in tags {
                    ui.push_id(tag.name.as_ref(), |ui| {
                        let text =
                            format!("{} {}…", l.local("Delete tag", "Excluir tag"), tag.label);
                        if ui.button(text).clicked() {
                            self.open(view, Form::DeleteTag(tag.clone()));
                            ui.close();
                        }
                    });
                }
            }
        });
    }

    fn history_controls(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        let mut all_refs = view.all_refs;
        let (compare, ()) = egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| {
                ui.add_enabled(
                    Self::menu_available(Some(view), MenuCommand::Compare),
                    Button::new(l.local("Compare with branch…", "Comparar com branch…"))
                        .fill(p.background)
                        .stroke(Stroke::new(1.0, p.divider))
                        .min_size(vec2(ui.available_width(), 0.0))
                        .truncate(),
                )
                .clicked()
            },
            |ui| {
                let tools = c::icon_button(
                    ui,
                    c::Icon::Settings,
                    l.local("History options", "Opções do histórico"),
                    p,
                );
                egui::Popup::menu(&tools).show(|ui| {
                    if ui
                        .button(l.local(
                            "Search repository history…",
                            "Pesquisar histórico do repositório…",
                        ))
                        .clicked()
                    {
                        self.search = Search::Focus;
                        ui.close();
                    }
                    if ui
                        .checkbox(&mut all_refs, l.local("All branches", "Todas as branches"))
                        .changed()
                    {
                        ui.close();
                    }
                });
            },
        );
        if compare {
            self.open_menu(view, MenuCommand::Compare);
        }
        if all_refs != view.all_refs && !view.busy {
            return Some(Command::UseAllRefs(all_refs));
        }
        self.full_history_search(ui, view, l, p)
    }

    fn full_history_search(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        let id = Id::unique("history-search");
        if self.search == Search::Focus {
            self.search = Search::Open;
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        if self.search == Search::Closed {
            return None;
        }
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("history-search-field")
                .selected_text(self.search_field.label(l))
                .show_ui(ui, |ui| {
                    for field in [
                        SearchField::Message,
                        SearchField::Author,
                        SearchField::Sha,
                        SearchField::Path,
                    ] {
                        ui.selectable_value(&mut self.search_field, field, field.label(l));
                    }
                });
            if c::icon_button(
                ui,
                c::Icon::Close,
                l.local("Close search", "Fechar busca"),
                p,
            )
            .clicked()
                && !view.busy
            {
                self.search = Search::Closed;
                self.query.clear();
            }
        });
        if self.search == Search::Closed {
            return Some(Command::ClearSearch);
        }
        let field = c::search(ui, id, l, p, &mut self.query);
        let needle = if self.search_field == SearchField::Path {
            self.query.as_str()
        } else {
            self.query.trim()
        };
        let enabled = !view.busy && !needle.is_empty();
        let enter = (field.has_focus() || field.lost_focus())
            && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let submit = ui
            .add_enabled(
                enabled,
                Button::new(l.local("Search all refs", "Buscar em todas as referências")),
            )
            .clicked();
        (enabled && (enter || submit)).then(|| Command::Search(self.search_field.query(needle)))
    }

    fn revision_row(
        &self,
        ui: &mut Ui,
        view: &NavigationView,
        entry: &HistoryRow,
        previous: Option<&HistoryRow>,
        l: Language,
        p: Palette,
    ) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), HISTORY_ROW_HEIGHT),
            egui::Sense::click(),
        );
        let commit = &entry.revision;
        let selected = self.selected.as_ref() == Some(&commit.id);
        let summary = if view.head.as_ref() == Some(&commit.id) {
            format!("HEAD · {}", commit.subject)
        } else if commit.parents.len() > 1 {
            format!("{} · {}", l.local("Merge", "Merge"), commit.subject)
        } else {
            commit.subject.clone()
        };
        let painter = ui.painter_at(rect);
        if selected || response.hovered() {
            painter.rect_filled(rect, 0.0, if selected { p.selected } else { p.hover });
        }
        if selected {
            painter.vline(
                rect.left() + 1.0,
                rect.y_range(),
                Stroke::new(2.0, p.accent),
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, p.focus),
                egui::StrokeKind::Inside,
            );
        }
        painter.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, p.divider),
        );
        let unfiltered = view.search_results.is_none();
        draw_graph(
            ui,
            egui::Rect::from_min_size(rect.min, vec2(self.graph_width, rect.height())),
            previous.filter(|_| unfiltered),
            entry,
            unfiltered,
            p,
        );
        let mut meta = format!(
            "{} · {}",
            commit.author.name,
            commit.author.time.split(' ').next().unwrap_or("")
        );
        if let Some(reference) = view
            .refs
            .iter()
            .find(|reference| reference.commit == commit.id)
        {
            meta.push_str(" · ");
            meta.push_str(&reference.label);
        }
        let tags = view.tags.get(&commit.id).map_or(&[][..], Vec::as_slice);
        let (accessible_summary, reserved) = history_tag_badge(&painter, rect, tags, &summary, p);
        let x = rect.left() + self.graph_width + 2.0;
        for (caption, y, font, color) in [
            (&summary, 4.0, FontId::new(14.0, weight()), p.text),
            (&meta, 25.0, FontId::proportional(13.0), p.muted),
        ] {
            let mut job = egui::text::LayoutJob::simple(
                caption.clone(),
                font,
                color,
                (rect.right() - x - 6.0 - if y < 10.0 { reserved } else { 0.0 }).max(0.0),
            );
            job.wrap.max_rows = 1;
            painter.galley(pos2(x, rect.top() + y), painter.layout_job(job), color);
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                ui.is_enabled(),
                selected,
                &accessible_summary,
            )
        });
        response.on_hover_ui(|ui| {
            ui.strong(&commit.subject);
            ui.label(format!("{} · {}", commit.author.name, commit.author.time));
            ui.monospace(&commit.id);
            for tag in tags.iter().take(8) {
                ui.colored_label(p.accent, &tag.label);
            }
            for reference in view
                .refs
                .iter()
                .filter(|reference| reference.commit == commit.id)
            {
                ui.colored_label(p.accent, &reference.label);
            }
        })
    }

    fn details(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        writable: bool,
        l: Language,
    ) -> Option<Command> {
        let Some(detail) = &view.details else {
            ui.label(l.local(
                "Select a commit to inspect it",
                "Selecione um commit para inspecionar",
            ));
            return None;
        };
        ScrollArea::vertical()
            .id_salt("real-commit-details")
            .show(ui, |ui| {
                let mut action = commit_metadata(ui, detail, l);
                self.branch_from_commit(ui, view, detail, writable, l);
                ui.separator();
                let p = Palette::for_theme(ui.ctx().theme());
                if let Some(patch) = commit_files(ui, detail, view, l, 195.0, p) {
                    action = Some(patch);
                    self.pane = Pane::Diff;
                }
                if view.busy {
                    c::loading(ui, l.local("Loading…", "Carregando…"), None);
                }
                action
            })
            .inner
    }

    fn inspector(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        writable: bool,
        l: Language,
        p: Palette,
        allow_initial_patch: bool,
    ) -> Option<Command> {
        let Some(detail) = &view.details else {
            return self.details(ui, view, writable, l);
        };
        if self
            .diff_stats
            .as_ref()
            .is_none_or(|stats| !Arc::ptr_eq(&stats.source, detail))
        {
            let stats =
                detail.files.iter().filter_map(|file| file.lines).reduce(
                    |(a, r), (plus, minus)| (a.saturating_add(plus), r.saturating_add(minus)),
                );
            self.diff_stats = Some(super::DiffStats {
                source: detail.clone(),
                totals: stats,
            });
        }
        let metadata = self.inspector_header(ui, view, detail, writable, l, p);
        let files = Panel::left("history-files")
            .resizable(true)
            .default_size(250.0)
            .size_range(143.0..=(ui.available_width() * 0.46))
            .frame(c::panel(p.surface, 0))
            .show(ui, |ui| {
                commit_files(ui, detail, view, l, ui.available_height(), p)
            })
            .inner;
        let advanced = ui
            .scope(|ui| {
                if detail.files.is_empty() {
                    ui.label(l.local(
                        "No changed files in this comparison",
                        "Nenhum arquivo alterado nesta comparação",
                    ));
                } else if view.busy && view.patch.is_none() {
                    c::loading(ui, l.local("Loading…", "Carregando…"), None);
                } else {
                    return self.patch(ui, view, l, p);
                }
                None
            })
            .inner;
        let action = metadata.or(files).or(advanced);
        if allow_initial_patch
            && action.is_none()
            && !view.busy
            && view.patch.is_none()
            && self
                .previewed
                .as_ref()
                .is_none_or(|previous| !Arc::ptr_eq(previous, detail))
            && let Some(file) = detail.files.first()
        {
            self.previewed = Some(detail.clone());
            return Some(Command::Patch(
                detail.revision.id.clone(),
                detail.parent.clone(),
                file.path.clone(),
            ));
        }
        action
    }

    fn inspector_header(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        detail: &Details,
        writable: bool,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        Panel::top("history-commit-header")
            .frame(c::panel(p.surface, 0).inner_margin(Margin::symmetric(10, 4)))
            .show(ui, |ui| {
                egui::Sides::new().shrink_left().truncate().show(
                    ui,
                    |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(&detail.revision.subject)
                                    .family(weight())
                                    .size(16.0),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&detail.revision.subject);
                    },
                    |ui| {
                        let label = l.local("Commit details", "Detalhes do commit");
                        if c::icon_button(ui, c::Icon::Chevron, label, p).clicked() {
                            self.show_details = !self.show_details;
                        }
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&detail.revision.author.name).small());
                    ui.label(
                        RichText::new(&detail.revision.author.time)
                            .small()
                            .color(p.muted),
                    );
                    let hash = &detail.revision.id[..detail.revision.id.len().min(8)];
                    ui.label(RichText::new(hash).small().monospace())
                        .on_hover_text(&detail.revision.id);
                    if c::icon_button(ui, c::Icon::Copy, l.local("Copy hash", "Copiar hash"), p)
                        .clicked()
                    {
                        ui.ctx().copy_text(detail.revision.id.clone());
                    }
                    if let Some((added, removed)) =
                        self.diff_stats.as_ref().and_then(|stats| stats.totals)
                    {
                        ui.label(RichText::new(format!("+{added}")).small().color(p.success));
                        ui.label(RichText::new(format!("−{removed}")).small().color(p.error));
                    }
                });
                if self.show_details {
                    ScrollArea::vertical()
                        .max_height(130.0)
                        .show(ui, |ui| {
                            let action = commit_metadata(ui, detail, l);
                            self.branch_from_commit(ui, view, detail, writable, l);
                            action
                        })
                        .inner
                } else {
                    None
                }
            })
            .inner
    }

    fn branch_from_commit(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        detail: &Details,
        writable: bool,
        l: Language,
    ) {
        if ui
            .add_enabled(
                writable && !view.busy && view.merge == Merge::None,
                Button::new(l.local("New branch from commit", "Nova branch a partir do commit")),
            )
            .clicked()
        {
            self.open(
                view,
                Form::Create(BranchBase::Commit(detail.revision.id.clone())),
            );
        }
    }

    fn patch(
        &mut self,
        ui: &mut Ui,
        view: &NavigationView,
        l: Language,
        p: Palette,
    ) -> Option<Command> {
        let Some(patch) = &view.patch else {
            ui.label(l.local(
                "Select a changed file in commit details",
                "Selecione um arquivo alterado nos detalhes do commit",
            ));
            return None;
        };
        if let Some(options) = DiffView::option_controls(ui, patch, l)
            && let Some(detail) = &view.details
        {
            return Some(Command::PatchOptions(
                detail.revision.id.clone(),
                detail.parent.clone(),
                patch.key.path.clone(),
                options,
            ));
        }
        self.diff.show_commit(
            ui,
            Id::unique(("history-patch", &patch.key)),
            patch,
            &mut self.mode,
            l,
            p,
        );
        None
    }
}

fn history_tag_badge(
    painter: &egui::Painter,
    row: egui::Rect,
    tags: &[gitrust_core::navigation::Tag],
    summary: &str,
    p: Palette,
) -> (String, f32) {
    let Some(first) = tags.first() else {
        return (summary.to_owned(), 0.0);
    };
    let label = if tags.len() > 1 {
        format!("{} +{}", first.label, tags.len() - 1)
    } else {
        first.label.clone()
    };
    let accessible = format!("{summary} · Tag: {label}");
    let mut job = egui::text::LayoutJob::simple(
        label,
        FontId::proportional(12.0),
        p.accent,
        row.width() * 0.35,
    );
    job.wrap.max_rows = 1;
    let galley = painter.layout_job(job);
    let width = galley.size().x + 12.0;
    let badge = egui::Rect::from_min_size(
        pos2(row.right() - width - 5.0, row.top() + 5.0),
        vec2(width, 18.0),
    );
    painter.rect_filled(badge, 4.0, p.background);
    painter.galley(badge.min + vec2(6.0, 1.0), galley, p.accent);
    (accessible, width + 4.0)
}

fn revision_actions(
    ui: &mut Ui,
    view: &NavigationView,
    entry: &HistoryRow,
    writable: bool,
    l: Language,
) -> Option<Command> {
    let (pick, revert) = if entry.revision.parents.len() > 1 {
        (
            l.local(
                "Cherry-pick using first parent",
                "Aplicar cherry-pick pelo primeiro pai",
            ),
            l.local("Revert using first parent", "Reverter pelo primeiro pai"),
        )
    } else {
        (
            l.local("Cherry-pick commit", "Aplicar cherry-pick"),
            l.local("Revert commit", "Reverter commit"),
        )
    };
    let enabled = writable && !view.busy && view.merge == Merge::None && view.head.is_some();
    let attached = view.refs.iter().any(|branch| branch.current);
    if view.head.as_ref() == Some(&entry.revision.id)
        && ui
            .add_enabled(
                enabled && attached,
                Button::new(l.local("Amend commit…", "Alterar commit…")),
            )
            .clicked()
    {
        ui.close();
        return Some(Command::Amend(entry.revision.id.clone()));
    }
    if ui.add_enabled(enabled, Button::new(pick)).clicked() {
        ui.close();
        return Some(Command::CherryPick(entry.revision.id.clone()));
    }
    ui.add_enabled(enabled, Button::new(revert))
        .clicked()
        .then(|| {
            ui.close();
            Command::Revert(entry.revision.id.clone())
        })
}

fn commit_files(
    ui: &mut Ui,
    detail: &Details,
    view: &NavigationView,
    l: Language,
    max_height: f32,
    p: Palette,
) -> Option<Command> {
    c::panel(p.elevated, 0).show(ui, |ui| {
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), size::HISTORY_BAR),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
            |ui| {
                ui.label(if detail.files.len() == 1 {
                    l.local("1 changed file", "1 arquivo alterado").to_owned()
                } else {
                    format!(
                        "{} {}",
                        detail.files.len(),
                        l.local("changed files", "arquivos alterados")
                    )
                });
            },
        );
    });
    let mut action = None;
    ScrollArea::vertical()
        .id_salt("commit-paths")
        .max_height(max_height.min(ui.available_height()).max(0.0))
        .show_rows(
            ui,
            crate::theme::size::CONTROL,
            detail.files.len(),
            |ui, visible| {
                for index in visible {
                    let file = &detail.files[index];
                    let stats = file.lines.map_or_else(
                        || l.text(Text::Binary).to_owned(),
                        |(add, remove)| format!("+{add} −{remove}"),
                    );
                    let path = file.path.to_string_lossy();
                    let title = file.previous.as_ref().map_or_else(
                        || path.to_string(),
                        |old| format!("{} → {path}", old.display()),
                    );
                    let selected = view
                        .patch
                        .as_ref()
                        .is_some_and(|patch| patch.key.path == file.path);
                    if ui
                        .add_enabled_ui(!view.busy, |ui| {
                            c::workspace_row(ui, &title, Some(&stats), selected, p)
                        })
                        .inner
                        .on_hover_text(title)
                        .clicked()
                    {
                        action = Some(Command::Patch(
                            detail.revision.id.clone(),
                            detail.parent.clone(),
                            file.path.clone(),
                        ));
                    }
                }
            },
        );
    action
}

fn commit_metadata(ui: &mut Ui, detail: &Details, l: Language) -> Option<Command> {
    let commit = &detail.revision;
    ui.heading(&commit.subject);
    ui.horizontal_wrapped(|ui| {
        ui.monospace(&commit.id);
        if ui.button(l.local("Copy hash", "Copiar hash")).clicked() {
            ui.ctx().copy_text(commit.id.clone());
        }
    });
    for (label, person) in [
        (l.local("Author", "Autor"), &commit.author),
        (l.local("Committer", "Autor do commit"), &detail.committer),
    ] {
        ui.label(format!(
            "{label} · {} <{}> · {}",
            person.name, person.email, person.time
        ));
    }
    if let Some(signature) = detail.signature {
        let kind = match signature {
            SignatureKind::OpenPgp => "OpenPGP",
            SignatureKind::Ssh => "SSH",
            SignatureKind::Other => l.local("Other", "Outro"),
        };
        ui.label(format!(
            "{kind} · {}",
            l.local(
                "Signature present, unverified",
                "Assinatura presente, sem verificação"
            )
        ));
    }
    ui.add(egui::Label::new(&detail.message).wrap().selectable(true));
    let mut action = None;
    if !commit.parents.is_empty() {
        ui.strong(l.local("Compare with parent", "Comparar com o pai"));
        for parent in &commit.parents {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(detail.parent.as_ref() == Some(parent), &parent[..12])
                    .clicked()
                {
                    action = Some(Command::Details(commit.id.clone(), Some(parent.clone())));
                }
                if ui.button(l.local("Open parent", "Abrir pai")).clicked() {
                    action = Some(Command::Details(parent.clone(), None));
                }
            });
        }
    }
    action
}

fn draw_graph(
    ui: &Ui,
    rect: egui::Rect,
    previous: Option<&HistoryRow>,
    row: &HistoryRow,
    show_edges: bool,
    p: Palette,
) {
    let canvas = ui.painter_at(rect);
    let point = |lane: usize, y| {
        pos2(
            rect.left() + 7.0 + f32::from(u16::try_from(lane.min(8)).unwrap_or(8)) * 7.0,
            y,
        )
    };
    let colors = [p.accent, p.info, p.success, p.warning, p.muted];
    let center = rect.center().y;
    if let Some(previous) = previous {
        for &(_, to) in previous.edges.iter().filter(|&&(_, to)| to < 9) {
            canvas.line_segment(
                [point(to, rect.top()), point(to, center)],
                Stroke::new(1.5, colors[to % colors.len()]),
            );
        }
    }
    if show_edges {
        for &(from, to) in row.edges.iter().filter(|&&(from, to)| from < 9 && to < 9) {
            canvas.line_segment(
                [point(from, center), point(to, rect.bottom())],
                Stroke::new(1.5, colors[to % colors.len()]),
            );
        }
    }
    if row.node < 9 {
        canvas.circle_filled(
            point(row.node, center),
            if row.revision.parents.len() > 1 {
                4.5
            } else {
                3.2
            },
            colors[row.node % colors.len()],
        );
    } else {
        canvas.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "…",
            egui::FontId::monospace(12.0),
            p.muted,
        );
    }
}
