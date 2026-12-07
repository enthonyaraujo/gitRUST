use egui::{Button, Id, RichText, ScrollArea, Ui};
use gitrust_core::workspaces::Appearance;
use gitrust_core::{
    AppState,
    workspaces::{
        Activity, GitIdentity, IdentityEdit, IdentityResult, IdentityScope, RepositoryAction,
    },
};

use super::{BRANCHES, Demo, Desktop, Dialog, Screen, UiOptions};
use crate::components as c;
use crate::i18n::{Language, Text};
use crate::theme::{Palette, size, weight};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum SettingsPage {
    #[default]
    Appearance,
    Git,
    Integrations,
    Accounts,
    Advanced,
}

#[derive(Debug, Default)]
pub(super) struct IntegrationForm {
    last: Option<gitrust_core::workspaces::IntegrationPreferences>,
    editor: String,
    terminal: String,
}

impl IntegrationForm {
    fn show(&mut self, ui: &mut Ui, managed: &mut super::repositories::ManagerUi, l: Language) {
        use gitrust_core::workspaces::IntegrationPreferences;
        let view = &managed.view.integrations;
        let path_text = |path: Option<&std::path::Path>| {
            path.map_or_else(String::new, |path| path.to_string_lossy().into_owned())
        };
        if self.last.as_ref() != Some(&view.preferences) {
            self.editor = path_text(view.preferences.editor.as_deref());
            self.terminal = path_text(view.preferences.terminal.as_deref());
            self.last = Some(view.preferences.clone());
        }
        ui.label(l.local(
            "Leave a path empty to detect an installed application.",
            "Deixe um caminho vazio para detectar um aplicativo instalado.",
        ));
        identity_field(
            ui,
            "editor",
            l.local("Editor executable", "Executável do editor"),
            &mut self.editor,
        );
        if let Some(name) = &view.editor {
            ui.label(name);
        }
        identity_field(
            ui,
            "terminal",
            l.local("Terminal executable", "Executável do terminal"),
            &mut self.terminal,
        );
        if let Some(name) = &view.terminal {
            ui.label(name);
        }
        let configured = |text: &str, current: &Option<std::path::PathBuf>| {
            if text == path_text(current.as_deref()) {
                current.clone()
            } else {
                (!text.is_empty()).then(|| std::path::PathBuf::from(text))
            }
        };
        let preferences = IntegrationPreferences {
            editor: configured(&self.editor, &view.preferences.editor),
            terminal: configured(&self.terminal, &view.preferences.terminal),
        };
        let valid = [&preferences.editor, &preferences.terminal]
            .into_iter()
            .flatten()
            .all(|path| path.is_absolute());
        if !valid {
            ui.label(l.local(
                "Use an absolute application path.",
                "Use um caminho absoluto para o aplicativo.",
            ));
        }
        let enabled =
            valid && preferences != view.preferences && managed.view.activity == Activity::Idle;
        if ui
            .add_enabled(
                enabled,
                Button::new(l.local("Save integrations", "Salvar integrações")),
            )
            .clicked()
        {
            managed.send(RepositoryAction::SaveIntegrations(preferences));
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct IdentityForm {
    local: bool,
    requested: Option<IdentityScope>,
    response: Option<IdentityResult>,
    draft: GitIdentity,
}

impl IdentityForm {
    fn show(&mut self, ui: &mut Ui, managed: &mut super::repositories::ManagerUi, l: Language) {
        let ready = managed.view.activity == Activity::Idle;
        ui.add_enabled_ui(ready, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.local, false, l.local("Global", "Global"));
                ui.add_enabled_ui(managed.view.active.is_some(), |ui| {
                    ui.selectable_value(
                        &mut self.local,
                        true,
                        l.local("Repository", "Repositório"),
                    );
                });
            });
        });
        let scope = if self.local {
            managed
                .view
                .active
                .as_ref()
                .map_or(IdentityScope::Global, |repo| {
                    IdentityScope::Repository(repo.path.clone())
                })
        } else {
            IdentityScope::Global
        };
        if self.requested.as_ref() != Some(&scope) && ready {
            self.requested = Some(scope.clone());
            self.response = None;
            managed.send(RepositoryAction::GitIdentity(scope, None));
            return;
        }
        if !ready {
            ui.label(l.local("Reading Git configuration…", "Lendo configuração do Git…"));
            return;
        }
        let result = managed
            .view
            .identity
            .as_ref()
            .filter(|result| result.scope == scope);
        if self.response.as_ref() != result {
            self.response = result.cloned();
            if let Some(value) = result.and_then(|result| result.value.as_ref()) {
                self.draft.clone_from(value);
            }
        }
        if let Some(result) = result
            && let Some(expected) = &result.value
        {
            identity_field(ui, "name", l.local("Name", "Nome"), &mut self.draft.name);
            identity_field(
                ui,
                "email",
                l.local("Email", "E-mail"),
                &mut self.draft.email,
            );
            if scope == IdentityScope::Global {
                identity_field(
                    ui,
                    "branch",
                    l.local("Default branch", "Branch padrão"),
                    &mut self.draft.branch,
                );
            }
            let saved = result.saved;
            if ui
                .add_enabled(
                    self.draft != *expected,
                    Button::new(l.local("Save Git identity", "Salvar identidade Git")),
                )
                .clicked()
            {
                managed.send(RepositoryAction::GitIdentity(
                    scope,
                    Some(Box::new(IdentityEdit {
                        expected: expected.clone(),
                        value: self.draft.clone(),
                    })),
                ));
            }
            if saved {
                ui.label(l.local("Git configuration saved.", "Configuração do Git salva."));
            }
        } else {
            ui.label(l.local(
                "Git configuration could not be read or saved.",
                "Não foi possível ler ou salvar a configuração do Git.",
            ));
            if ui
                .button(l.local("Reload Git configuration", "Recarregar configuração do Git"))
                .clicked()
            {
                self.requested = None;
            }
        }
    }
}

fn identity_field(ui: &mut Ui, id: &'static str, label: &str, value: &mut String) {
    let label_id = ui.label(label).id;
    c::text_field(ui, Id::unique(("git-identity", id)), label, value).labelled_by(label_id);
}

impl Desktop {
    pub(super) fn dialogs(&mut self, ui: &mut Ui, state: &AppState, p: Palette, l: Language) {
        match self.dialog {
            Dialog::None => {}
            Dialog::Settings => self.settings_dialog(ui, l, p),
            Dialog::Shortcuts => self.shortcuts_dialog(ui, l, p),
            Dialog::About => {
                let r = c::modal(ui, "about", p, l.text(Text::About), |ui| {
                    ui.label(format!(
                        "{}  •  {}",
                        state.metadata.version, state.metadata.license
                    ));
                    ui.separator();
                    ui.label(RichText::new(l.text(Text::Runtime)).family(weight()));
                    ui.label(format!(
                        "{} / {}",
                        state.host.session_protocol.as_str(),
                        state.graphics.backend_api
                    ));
                    ui.label(&state.graphics.adapter_name);
                    ui.label(l.text(Text::Telemetry));
                    ui.button(l.text(Text::Close)).clicked()
                });
                if r.inner || r.should_close() {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Compose => {
                let Some(demo) = &mut self.demo else {
                    return;
                };
                let r = c::modal(ui, "commit-draft", p, l.text(Text::Compose), |ui| {
                    ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 120.0).max(30.0))
                        .show(ui, |ui| {
                            let discard = composer(ui, demo, p, l, "modal-draft");
                            if let Some(id) = self.initial_compose_focus.take() {
                                ui.memory_mut(|memory| memory.request_focus(id));
                                ui.ctx().request_repaint();
                            }
                            if discard {
                                Dialog::Discard {
                                    return_to_compose: true,
                                }
                            } else if ui.button(l.text(Text::Close)).clicked() {
                                Dialog::None
                            } else {
                                Dialog::Compose
                            }
                        })
                        .inner
                });
                self.dialog = if r.should_close() {
                    Dialog::None
                } else {
                    r.inner
                };
            }
            Dialog::Discard { return_to_compose } => {
                if let Some(confirmed) = c::confirmation(ui, p, l) {
                    if confirmed && let Some(demo) = &mut self.demo {
                        demo.summary.clear();
                        demo.description.clear();
                    }
                    self.dialog = if return_to_compose {
                        Dialog::Compose
                    } else {
                        Dialog::None
                    };
                }
            }
        }
    }
    fn settings_dialog(&mut self, ui: &mut Ui, l: Language, p: Palette) {
        let r = c::modal(ui, "settings", p, l.text(Text::Settings), |ui| {
            if self.managed.is_some() {
                c::tabs(
                    ui,
                    &mut self.settings_page,
                    &[
                        (SettingsPage::Appearance, l.local("Appearance", "Aparência")),
                        (SettingsPage::Git, "Git"),
                        (
                            SettingsPage::Integrations,
                            l.local("Integrations", "Integrações"),
                        ),
                        (SettingsPage::Accounts, l.local("Accounts", "Contas")),
                        (SettingsPage::Advanced, l.local("Advanced", "Avançado")),
                    ],
                    p,
                );
            }
            let max_height = (ui.ctx().content_rect().height() - 130.0).max(size::CONTROL);
            let accounts = ScrollArea::vertical()
                .id_salt(self.settings_page as u8)
                .max_height(max_height)
                .show(ui, |ui| {
                    match (self.settings_page, &mut self.managed) {
                        (SettingsPage::Git, Some(managed)) => {
                            self.settings_identity.show(ui, managed, l);
                        }
                        (SettingsPage::Integrations, Some(managed)) => {
                            self.settings_integrations.show(ui, managed, l);
                        }
                        (SettingsPage::Accounts, Some(_)) => {
                            return ui
                                .button(l.local("GitHub Accounts", "Contas do GitHub"))
                                .clicked();
                        }
                        (SettingsPage::Advanced, Some(_)) => {
                            ui.checkbox(
                                &mut self.options.reduce_motion,
                                l.local("Reduce motion", "Reduzir movimento"),
                            );
                            ui.checkbox(
                                &mut self.options.underline_links,
                                l.local("Underline links", "Sublinhar links"),
                            );
                            if ui
                                .button(l.local("View runtime log", "Ver log de execução"))
                                .clicked()
                            {
                                self.show_runtime_log = true;
                            }
                        }
                        _ => preferences(ui, &mut self.options),
                    }
                    false
                })
                .inner;
            ui.separator();
            (ui.button(l.text(Text::Close)).clicked(), accounts)
        });
        if r.inner.1 {
            if let Some(managed) = &mut self.managed {
                managed.github.accounts();
            }
            self.screen = Screen::Github;
        }
        if r.inner.0 || r.inner.1 || r.should_close() {
            self.settings_identity.requested = None;
            self.dialog = Dialog::None;
        }
    }

    fn shortcuts_dialog(&mut self, ui: &Ui, l: Language, p: Palette) {
        let dialog = c::modal(
            ui,
            "desktop-shortcuts",
            p,
            l.local("Keyboard shortcuts", "Atalhos de teclado"),
            |ui| {
                ScrollArea::vertical()
                    .max_height((ui.ctx().content_rect().height() - 120.0).max(55.0))
                    .show(ui, |ui| Self::shortcuts(ui, l));
                ui.button(l.text(Text::Close)).clicked()
            },
        );
        if dialog.inner || dialog.should_close() {
            self.dialog = Dialog::None;
        }
    }
}

pub(super) fn composer(
    ui: &mut Ui,
    demo: &mut Demo,
    p: Palette,
    l: Language,
    scope: &'static str,
) -> bool {
    ui.push_id(scope, |ui| {
        ui.label(
            RichText::new(format!(
                "{} · {}",
                l.text(Text::Branch),
                BRANCHES[demo.branch]
            ))
            .small()
            .color(p.muted),
        );
        c::text_field(
            ui,
            Id::unique((scope, "summary")),
            l.text(Text::Summary),
            &mut demo.summary,
        );
        c::text_area(
            ui,
            Id::unique((scope, "description")),
            l.text(Text::OptionalDescription),
            &mut demo.description,
        );
        let discard = ui
            .horizontal_wrapped(|ui| {
                ui.add_enabled(false, Button::new(l.text(Text::Commit)).frame(true))
                    .on_disabled_hover_text(l.text(Text::NoGit));
                ui.add_enabled(
                    !demo.summary.is_empty() || !demo.description.is_empty(),
                    Button::new(l.text(Text::Discard)),
                )
                .accessible_name(l.text(Text::DiscardDraft))
                .on_hover_text(l.text(Text::DiscardDraft))
                .clicked()
            })
            .inner;
        ui.label(
            RichText::new(l.text(Text::DraftOnly))
                .small()
                .color(p.muted),
        );
        discard
    })
    .inner
}

pub(crate) fn preferences(ui: &mut Ui, options: &mut UiOptions) {
    let l = options.language;
    let previous = *options;
    egui::Grid::new("preferences-grid")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            let label = ui.label(RichText::new(l.text(Text::Theme)).family(weight()));
            c::dropdown(
                ui,
                "theme-preference",
                &mut options.theme,
                &[
                    (Appearance::System, l.text(Text::System)),
                    (Appearance::Light, l.text(Text::Light)),
                    (Appearance::Dark, l.text(Text::Dark)),
                    (Appearance::GitHubDesktop, "GitHub Desktop"),
                ],
            )
            .labelled_by(label.id);
            ui.end_row();
            let label = ui.label(RichText::new(l.text(Text::Language)).family(weight()));
            c::dropdown(
                ui,
                "interface-language",
                &mut options.language,
                &[
                    (Language::English, "English"),
                    (Language::Portuguese, "Português (Brasil)"),
                ],
            )
            .labelled_by(label.id);
            ui.end_row();
            let label = ui.label(RichText::new(l.text(Text::Scale)).family(weight()));
            c::dropdown(
                ui,
                "interface-scale",
                &mut options.zoom,
                &[(1.0, "100%"), (1.25, "125%"), (1.5, "150%"), (2.0, "200%")],
            )
            .labelled_by(label.id);
            ui.end_row();
            let label =
                ui.label(RichText::new(l.local("Auto-fetch", "Fetch automático")).family(weight()));
            ui.horizontal_wrapped(|ui| {
                c::dropdown(
                    ui,
                    "auto-fetch-minutes",
                    &mut options.auto_fetch_minutes,
                    &[
                        (0, l.local("Off", "Desligado")),
                        (1, l.local("Every minute", "A cada minuto")),
                        (5, l.local("Every 5 minutes", "A cada 5 minutos")),
                        (15, l.local("Every 15 minutes", "A cada 15 minutos")),
                        (30, l.local("Every 30 minutes", "A cada 30 minutos")),
                        (60, l.local("Every hour", "A cada hora")),
                    ],
                )
                .labelled_by(label.id);
                ui.label(l.local(
                    "While this window is focused",
                    "Enquanto esta janela estiver em foco",
                ));
            });
            ui.end_row();
        });
    if previous.theme != options.theme {
        crate::theme::apply(ui.ctx(), options.theme);
    }
    if (previous.zoom - options.zoom).abs() > f32::EPSILON {
        ui.ctx().set_zoom_factor(options.zoom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrust_core::workspaces::RepositoryView;

    #[test]
    fn settings_tabs_open_real_integration_fields() {
        fn contains(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text.contains(needle),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains(shape, needle)),
                _ => false,
            }
        }
        let ctx = egui::Context::default();
        let mut desktop = Desktop::new(&ctx, UiOptions::default());
        desktop.enable_repository_management();
        desktop.set_repository_view(RepositoryView::default());
        desktop.settings_page = SettingsPage::Integrations;
        let mut render = || {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ui| {
                    desktop.settings_dialog(
                        ui,
                        Language::English,
                        Palette::for_theme(egui::Theme::Dark),
                    );
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let _ = render();
        let shapes = render();
        let labels = [
            "Appearance",
            "Git",
            "Integrations",
            "Accounts",
            "Advanced",
            "Editor executable",
            "Terminal executable",
        ];
        for label in labels {
            assert!(
                shapes.iter().any(|shape| contains(&shape.shape, label)),
                "missing {label}"
            );
        }
    }
}
