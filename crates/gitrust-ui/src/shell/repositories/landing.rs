use egui::{Align, Button, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui, vec2};
use gitrust_core::workspaces::{Activity, RepositoryAction, RepositoryView};

use super::{Command, FormKind, Language, ManagerUi, Palette, Text, c, weight};

const CARD_WIDTH: f32 = 600.0;

fn centered_column<R>(
    ui: &mut Ui,
    max_width: f32,
    content: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let width = ui.available_width().min(max_width);
    ui.vertical_centered(|ui| {
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            content(ui)
        })
    })
    .inner
}

fn shortcut_keys(ui: &mut Ui, command: Command, p: Palette) {
    if let Some(shortcut) = command.shortcut() {
        let shortcut = ui.ctx().format_shortcut(&shortcut);
        for (i, key) in shortcut.split('+').enumerate() {
            if i > 0 {
                ui.label(RichText::new("+").small().color(p.muted));
            }
            Frame::new()
                .fill(p.elevated)
                .stroke(Stroke::new(1.0, p.divider))
                .corner_radius(3)
                .inner_margin(Margin::symmetric(4, 0))
                .show(ui, |ui| ui.label(RichText::new(key).small().color(p.text)));
        }
    }
}

fn outlined_button(label: &str, p: Palette) -> Button<'_> {
    Button::new(label)
        .frame(true)
        .fill(egui::Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, p.border))
}

pub(super) fn clean_workspace(
    ui: &mut Ui,
    p: Palette,
    l: Language,
    view: &RepositoryView,
    pending_push: Option<(&str, u64, bool)>,
) -> Option<Command> {
    let top = (ui.available_height() * 0.07).clamp(4.0, 48.0);
    ScrollArea::vertical()
        .id_salt("clean-workspace")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(top);
            centered_column(ui, CARD_WIDTH, |ui| {
                let width = ui.available_width();
                // Leave room on wide layouts for a future project-owned worktree illustration.
                ui.allocate_ui_with_layout(
                    vec2(if width >= 450.0 { width - 80.0 } else { width }, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.heading(RichText::new(l.local("No local changes", "Sem alterações locais"))
                            .family(egui::FontFamily::Proportional).size(32.0));
                        ui.colored_label(p.muted, l.local(
                            "There are no uncommitted changes in this repository. Here are a few things you can do next.",
                            "Não há alterações não commitadas neste repositório. Veja algumas sugestões do que fazer a seguir.",
                        ));
                    },
                );
                ui.add_space(24.0);
                let mut clicked = None;
                if let Some((remote, count, enabled)) = pending_push {
                    Frame::new().fill(p.selected).stroke(Stroke::new(1.0, p.accent))
                        .corner_radius(6).inner_margin(12).show(ui, |ui| {
                            ui.set_width((width - 26.0).max(0.0));
                            ui.strong(l.local("Commits ready to push", "Commits prontos para enviar"));
                            ui.label(match (l, count) {
                                (Language::English, 1) => format!("1 local commit to push to {remote}."),
                                (Language::Portuguese, 1) => format!("1 commit local para enviar a {remote}."),
                                (Language::English, _) => format!("{count} local commits to push to {remote}."),
                                (Language::Portuguese, _) => format!("{count} commits locais para enviar a {remote}."),
                            });
                            ui.horizontal_wrapped(|ui| {
                                if ui.add_enabled_ui(enabled, |ui| c::primary(ui, &format!("{} {remote}", Command::Push.label(l)), p)).inner.clicked() {
                                    clicked = Some(Command::Push);
                                }
                                shortcut_keys(ui, Command::Push, p);
                            });
                        });
                    ui.add_space(8.0);
                }
                Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.divider))
                    .corner_radius(6)
                    .show(ui, |ui| {
                        ui.set_width((width - 2.0).max(0.0));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (index, (action, title, available, tool)) in [
                            (Command::Editor, l.local("Open the repository in your external editor", "Abrir o repositório no seu editor externo"), view.integrations.editor.is_some(), view.integrations.editor.as_deref()),
                            (Command::Terminal, l.local("Open a terminal in this repository", "Abrir um terminal neste repositório"), view.integrations.terminal.is_some(), view.integrations.terminal.as_deref()),
                            (Command::FileManager, l.local("Browse the repository in your file manager", "Ver os arquivos do repositório no gerenciador de arquivos"), true, None),
                            (Command::Github, l.local("Open the repository page on GitHub in your browser", "Abrir a página do repositório no GitHub no navegador"), view.github.workspace_repo.is_some(), None),
                        ].into_iter().enumerate() {
                            if index > 0 {
                                ui.add(egui::Separator::default().spacing(1.0));
                            }
                            if let Some(command) = suggestion(ui, action, title, (available, tool), l, p) {
                                clicked = Some(command);
                            }
                        }
                    });
                clicked
            })
            .inner
        })
        .inner
}

fn suggestion(
    ui: &mut Ui,
    action: Command,
    title: &str,
    (available, tool): (bool, Option<&str>),
    l: Language,
    p: Palette,
) -> Option<Command> {
    Frame::new()
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut clicked = None;
            let mut copy = |ui: &mut Ui| {
                ui.label(RichText::new(title).family(weight()));
                if matches!(action, Command::Editor | Command::Terminal) {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            p.muted,
                            tool.unwrap_or_else(|| {
                                l.local("Application not detected", "Aplicativo não detectado")
                            }),
                        );
                        ui.visuals_mut().hyperlink_color = p.accent;
                        if c::link(ui, l.local("Options", "Opções")).clicked() {
                            clicked = Some(Command::Settings);
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.label(
                        RichText::new(l.local("Repository menu or", "Menu Repositório ou"))
                            .small()
                            .color(p.muted),
                    );
                    shortcut_keys(ui, action, p);
                });
            };
            let button = |ui: &mut Ui| {
                ui.add_enabled(available, outlined_button(action.label(l), p))
                    .clicked()
            };
            let pressed = if ui.available_width() >= 448.0 {
                let width = ui.available_width();
                let height = if matches!(action, Command::Editor | Command::Terminal) {
                    64.0
                } else {
                    50.0
                };
                ui.allocate_ui_with_layout(
                    vec2(width, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(width - 214.0, 0.0),
                            Layout::top_down(Align::Min),
                            copy,
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), button)
                            .inner
                    },
                )
                .inner
            } else {
                copy(ui);
                ui.add_space(5.0);
                button(ui)
            };
            if pressed { Some(action) } else { clicked }
        })
        .inner
}

impl ManagerUi {
    pub(super) fn empty_landing(&mut self, ui: &mut Ui, p: Palette, l: Language) {
        let height_id = ui.make_persistent_id("empty-landing-height");
        let previous_height = ui.data(|data| data.get_temp::<f32>(height_id));
        if let Some(height) = previous_height {
            // On short viewports the surrounding scroll area keeps the whole block reachable.
            ui.add_space((ui.available_height() - height).max(0.0) * 0.34);
        }
        let compact = ui.ctx().content_rect().height() < 460.0;
        let block = centered_column(ui, if compact { 350.0 } else { 440.0 }, |ui| {
            ui.vertical_centered(|ui| {
                c::Icon::Repo.show(ui, if compact { 28.0 } else { 32.0 }, p.accent);
                if compact {
                    ui.heading(l.text(Text::NoRepository));
                } else {
                    ui.heading(RichText::new(l.text(Text::NoRepository)).size(30.0));
                }
            });
            ui.add_space(if compact { 6.0 } else { 8.0 });
            if self.view.activity != Activity::Starting && !self.view.git_available {
                if ui
                    .button(l.local("Retry Git discovery", "Buscar Git novamente"))
                    .clicked()
                {
                    self.send(RepositoryAction::RetryGit);
                }
            } else {
                self.empty_landing_actions(ui, compact, p, l);
            }
            if !self.view.recent.paths.is_empty() {
                ui.add_space(16.0);
                ui.separator();
                ui.label(
                    RichText::new(l.local("Recent repositories", "Repositórios recentes"))
                        .family(weight()),
                );
                self.recents(ui, "", p, l, 190.0);
            }
        });
        let height = block.response.rect.height();
        if previous_height.is_none_or(|previous| (previous - height).abs() > 0.5) {
            ui.data_mut(|data| data.insert_temp(height_id, height));
            ui.ctx()
                .request_discard("center the empty repository workspace");
        }
    }

    fn empty_landing_actions(&mut self, ui: &mut Ui, compact: bool, p: Palette, l: Language) {
        ui.add_enabled_ui(self.usable(), |ui| {
            let button_width = if compact {
                (ui.available_width() * 0.56).min(198.0)
            } else {
                (ui.available_width() * 0.56).min(240.0)
            };
            let control_height = if compact {
                ui.spacing().interact_size.y
            } else {
                (ui.spacing().interact_size.y + 8.0).max(36.0)
            };
            if !compact {
                ui.spacing_mut().interact_size.y = control_height;
                ui.spacing_mut().button_padding = vec2(12.0, 5.0);
            }
            for (kind, command, icon, label) in [
                (
                    FormKind::Create,
                    Command::NewRepository,
                    c::Icon::Branch,
                    l.local("Create a new repository", "Criar novo repositório"),
                ),
                (
                    FormKind::Open,
                    Command::Open,
                    c::Icon::Repo,
                    l.local("Add local repository", "Adicionar repositório local"),
                ),
                (
                    FormKind::Clone,
                    Command::CloneRepository,
                    c::Icon::Remote,
                    l.local("Clone a repository", "Clonar repositório"),
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    icon.show(ui, 20.0, p.muted);
                    let clicked = ui
                        .allocate_ui_with_layout(
                            vec2(button_width, control_height),
                            Layout::top_down_justified(Align::Min),
                            |ui| {
                                if kind == FormKind::Open {
                                    c::primary(ui, label, p)
                                } else {
                                    ui.add(outlined_button(label, p))
                                }
                                .clicked()
                            },
                        )
                        .inner;
                    if clicked {
                        self.open_form(kind);
                    }
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.horizontal(|ui| shortcut_keys(ui, command, p));
                });
                if !compact {
                    ui.add_space(2.0);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_landing_displays_the_detected_editor_and_terminal() {
        fn contains(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text.contains(needle),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains(shape, needle)),
                _ => false,
            }
        }
        let ctx = egui::Context::default();
        let view = RepositoryView {
            integrations: gitrust_core::workspaces::IntegrationView {
                editor: Some("Configured editor".into()),
                terminal: Some("Configured terminal".into()),
                ..gitrust_core::workspaces::IntegrationView::default()
            },
            ..RepositoryView::default()
        };
        let mut matches = [false; 2];
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1000.0, 700.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ui| {
                    clean_workspace(
                        ui,
                        Palette::for_theme(egui::Theme::Dark),
                        Language::English,
                        &view,
                        None,
                    );
                },
            );
            for (found, label) in matches
                .iter_mut()
                .zip(["Configured editor", "Configured terminal"])
            {
                *found |= output
                    .shapes
                    .iter()
                    .any(|shape| contains(&shape.shape, label));
            }
            output.textures_delta.clear();
        }
        assert_eq!(matches, [true, true]);
    }
}
