use std::path::PathBuf;

use egui::{Button, Id, ScrollArea, Ui};
use gitrust_core::github::{
    AccountId, Action, CloneCatalog, Connection, Notice, Repository, RepositoryKey, View,
};

use crate::{components as c, i18n::Language, theme::Palette};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Source {
    Github,
    #[default]
    Url,
}

pub(super) struct Picker {
    pub(super) source: Source,
    account: Option<AccountId>,
    connected: Option<AccountId>,
    generation: u64,
    requested: bool,
    query: String,
    selected: Option<RepositoryKey>,
}

#[derive(Debug, Eq, PartialEq)]
enum State<'a> {
    Connect,
    Reconnect(AccountId),
    Loading,
    Failed(Notice),
    Empty,
    Ready(&'a CloneCatalog),
}

impl Picker {
    pub(super) fn new(view: &View, generation: u64) -> Self {
        Self {
            source: if connected(view).is_some() {
                Source::Github
            } else {
                Source::Url
            },
            account: view.active,
            connected: connected(view),
            generation,
            requested: false,
            query: String::new(),
            selected: None,
        }
    }

    fn update_account(&mut self, view: &View) {
        let connection = connected(view);
        if self.account != view.active || self.connected != connection {
            self.account = view.active;
            self.connected = connection;
            self.selected = None;
            self.requested = false;
        }
    }

    fn catalog<'a>(&self, view: &'a View) -> Option<&'a CloneCatalog> {
        view.clone_catalog.as_ref().filter(|catalog| {
            Some(catalog.account) == self.account && catalog.generation == self.generation
        })
    }

    fn state<'a>(&self, view: &'a View) -> State<'a> {
        if view.busy || !self.requested && connected(view).is_some() {
            return State::Loading;
        }
        let Some(account) = self.account else {
            return State::Connect;
        };
        if connected(view).is_none() {
            return State::Reconnect(account);
        }
        match self.catalog(view) {
            None => view
                .notice
                .filter(|notice| {
                    matches!(
                        notice,
                        Notice::Offline | Notice::Timeout | Notice::Unavailable
                    )
                })
                .map_or(State::Loading, State::Failed),
            Some(catalog) if catalog.notice.is_some() => {
                State::Failed(catalog.notice.unwrap_or(Notice::Unavailable))
            }
            Some(catalog) if catalog.repositories.is_empty() => State::Empty,
            Some(catalog) => State::Ready(catalog),
        }
    }

    fn request(&mut self, page: u32) -> Option<Action> {
        if page == 1 {
            self.selected = None;
        }
        self.requested = true;
        Some(Action::CloneCatalog {
            account: self.account?,
            generation: self.generation,
            page,
        })
    }

    pub(super) fn action(&self, destination: PathBuf, view: &View) -> Option<Action> {
        if self.source != Source::Github || !matches!(self.state(view), State::Ready(_)) {
            return None;
        }
        let catalog = self.catalog(view)?;
        let repository = self.selected.as_ref().filter(|selection| {
            catalog
                .repositories
                .iter()
                .any(|repo| &repo.key == *selection)
        })?;
        let account = self.account.filter(|id| connected(view) == Some(*id))?;
        Some(Action::CloneFromCatalog {
            account,
            generation: self.generation,
            repository: repository.clone(),
            destination,
        })
    }

    pub(super) fn tabs(&mut self, ui: &mut Ui, view: &View, l: Language, p: Palette) {
        self.update_account(view);
        c::tabs(
            ui,
            &mut self.source,
            &[
                (Source::Github, "GitHub"),
                (Source::Url, l.local("URL", "URL")),
            ],
            p,
        );
    }

    pub(super) fn github(
        &mut self,
        ui: &mut Ui,
        view: &View,
        accounts: &mut super::super::github::GithubUi,
        l: Language,
        p: Palette,
    ) -> (Option<Action>, Option<String>) {
        let mut action = None;
        let mut selection = None;
        if !self.requested && connected(view).is_some() && !view.busy {
            action = self.request(1);
        }
        let state = self.state(view);
        if self.account.is_none()
            || matches!(state, State::Connect | State::Reconnect(_))
            || view.prompt.is_some()
            || view.browser_state != gitrust_core::github::BrowserState::Idle && view.busy
        {
            accounts.clone_access(ui, view, l, p);
            return (None, None);
        }
        if let Some(active) = view
            .accounts
            .iter()
            .find(|account| Some(account.id) == self.account)
        {
            ui.label(&active.profile.login);
        }
        ui.horizontal(|ui| {
            let label = l.local("Filter by owner/repository", "Filtrar por dono/repositório");
            let button_width = 84.0;
            let field_width =
                (ui.available_width() - button_width - ui.spacing().item_spacing.x).max(120.0);
            ui.add_sized(
                egui::vec2(field_width, crate::theme::size::CONTROL),
                egui::TextEdit::singleline(&mut self.query)
                    .id(Id::unique("clone-github-filter"))
                    .hint_text(label),
            )
            .accessible_name(label)
            .on_hover_text(label);
            if ui
                .add_enabled(!view.busy, Button::new(l.local("Refresh", "Atualizar")))
                .clicked()
            {
                action = self.request(1);
            }
        });
        match state {
            State::Loading => c::loading(
                ui,
                l.local(
                    "Loading GitHub repositories…",
                    "Carregando repositórios do GitHub…",
                ),
                None,
            ),
            State::Empty => {
                ui.label(l.local(
                    "This account has no accessible repositories.",
                    "Esta conta não tem repositórios acessíveis.",
                ));
            }
            State::Failed(notice) => {
                if let Some(catalog) = self
                    .catalog(view)
                    .filter(|catalog| !catalog.repositories.is_empty())
                {
                    self.rows(ui, &catalog.repositories, l);
                }
                ui.colored_label(p.warning, super::super::github::notice(notice, l));
                if ui
                    .button(l.local("Try again", "Tentar novamente"))
                    .clicked()
                {
                    action = self.request(
                        self.catalog(view)
                            .and_then(|catalog| catalog.next)
                            .unwrap_or(1),
                    );
                }
            }
            State::Ready(catalog) => {
                selection = self.rows(ui, &catalog.repositories, l);
                if let Some(page) = catalog.next
                    && ui.button(l.local("Load more", "Carregar mais")).clicked()
                {
                    action = self.request(page);
                }
            }
            State::Connect | State::Reconnect(_) => {}
        }
        if let Some(notice) = view.notice.filter(|notice| {
            matches!(
                notice,
                Notice::LocalGitFailed | Notice::NoAccess | Notice::Forbidden | Notice::SsoRequired
            )
        }) && matches!(state, State::Ready(_))
        {
            ui.colored_label(p.warning, super::super::github::notice(notice, l));
        }
        (action, selection)
    }

    fn rows(&mut self, ui: &mut Ui, entries: &[Repository], l: Language) -> Option<String> {
        let repos = filtered(entries, &self.query);
        let mut picked = None;
        if repos.is_empty() {
            ui.label(l.local(
                "No repositories match this filter.",
                "Nenhum repositório corresponde ao filtro.",
            ));
            return None;
        }
        let max_height = (ui.ctx().content_rect().height() - 380.0).clamp(78.0, 220.0);
        ScrollArea::vertical()
            .id_salt("clone-github-rows")
            .max_height(max_height)
            .auto_shrink([false, true])
            .show_rows(ui, 26.0, repos.len(), |ui, visible| {
                for index in visible {
                    let repo = repos[index];
                    let label = format!(
                        "{}  ·  {}",
                        repo.key.slug(),
                        if repo.private {
                            l.local("Private", "Privado")
                        } else {
                            l.local("Public", "Público")
                        }
                    );
                    if ui
                        .selectable_label(self.selected.as_ref() == Some(&repo.key), label)
                        .clicked()
                    {
                        self.selected = Some(repo.key.clone());
                        picked = Some(repo.key.name().to_owned());
                    }
                }
            });
        picked
    }
}

fn connected(view: &View) -> Option<AccountId> {
    view.active.filter(|id| {
        view.accounts
            .iter()
            .any(|account| account.id == *id && account.connection != Connection::Reconnect)
    })
}

fn filtered<'a>(entries: &'a [Repository], query: &str) -> Vec<&'a Repository> {
    let query = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|repo| query.is_empty() || repo.key.slug().to_ascii_lowercase().contains(&query))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitrust_core::{
        github::{Account, AuthMethod, Profile},
        workspaces::RepositoryAction,
    };

    fn account() -> AccountId {
        AccountId {
            method: AuthMethod::Device,
            number: 42,
        }
    }

    fn view() -> View {
        View {
            active: Some(account()),
            accounts: vec![Account {
                id: account(),
                profile: Profile {
                    id: 42,
                    login: "fixture".into(),
                    name: None,
                },
                connection: Connection::Stored,
                scopes: Vec::new().into(),
            }]
            .into(),
            ..View::default()
        }
    }

    fn repo(owner: &str, name: &str, private: bool) -> Repository {
        Repository {
            key: RepositoryKey::new(owner, name).expect("valid fixture repository"),
            description: None,
            private,
            archived: false,
            fork: false,
            language: None,
            updated: String::new(),
            default_branch: "main".into(),
            can_push: true,
            parent: None,
        }
    }

    #[test]
    fn clone_routes_preserve_manual_url_and_share_destination_validation() {
        use super::super::{Form, FormKind};

        let mut account_view = view();
        let first = repo("Fixture", "Public", false);
        let private = repo("Team", "PrivateProject", true);
        let mut form = Form::new(FormKind::Clone);
        form.clone_picker = Some(Picker::new(&account_view, 8));
        let picker = form.clone_picker.as_mut().expect("clone picker");
        assert!(picker.source == Source::Github);
        picker.request(1);
        account_view.clone_catalog = Some(CloneCatalog {
            account: account(),
            generation: 8,
            repositories: vec![first, private.clone()].into(),
            notice: None,
            next: Some(2),
        });
        let list = &account_view
            .clone_catalog
            .as_ref()
            .expect("test page")
            .repositories;
        assert_eq!(filtered(list, " tEAM/private "), [&private]);
        picker.selected = Some(private.key.clone());
        form.path = "workspace".into();
        form.name = "../invalid".into();
        assert!(form.action(&account_view).is_none());
        form.suggested.clone_from(&form.name);
        form.suggest_name(private.key.name());
        assert!(matches!(
            form.action(&account_view),
            Some(RepositoryAction::Github(Action::CloneFromCatalog { account: selected, generation: 8, repository, destination }))
                if selected == account() && repository == private.key && destination == PathBuf::from("workspace").join("PrivateProject")
        ));
        let picker = form.clone_picker.as_mut().expect("clone picker");
        picker.source = Source::Url;
        let signed_out = View::default();
        for (index, url) in [
            "https://github.com/team/privateproject.git",
            "git@github.com:team/privateproject.git",
        ]
        .into_iter()
        .enumerate()
        {
            form.url = url.into();
            assert!(
                matches!(
                    form.action(&signed_out),
                    Some(RepositoryAction::Clone { destination, url: actual })
                        if actual == url && destination == PathBuf::from("workspace").join("PrivateProject")
                ),
                "URL form {index}"
            );
        }
        assert!(Picker::new(&signed_out, 9).source == Source::Url);
    }

    #[test]
    fn states_render_loading_empty_failure_and_reconnect() {
        let mut view = view();
        let mut picker = Picker::new(&view, 13);
        let context = egui::Context::default();
        let mut accounts = super::super::super::github::GithubUi::default();
        assert!(matches!(picker.state(&view), State::Loading));
        let mut render = |picker: &mut Picker, view: &View, label| {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                picker.github(
                    ui,
                    view,
                    &mut accounts,
                    Language::English,
                    Palette::current(ui.ctx()),
                );
            });
            output.textures_delta.clear();
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| contains(&shape.shape, label)),
                "missing {label}"
            );
        };
        render(&mut picker, &view, "Loading GitHub repositories");
        view.clone_catalog = Some(CloneCatalog {
            account: account(),
            generation: 13,
            repositories: Vec::new().into(),
            next: None,
            notice: None,
        });
        render(&mut picker, &view, "no accessible repositories");
        view.clone_catalog.as_mut().expect("catalog").notice = Some(Notice::Timeout);
        render(&mut picker, &view, "Try again");
        let mut accounts = view.accounts.to_vec();
        accounts[0].connection = Connection::Reconnect;
        view.accounts = accounts.into();
        picker.update_account(&view);
        render(&mut picker, &view, "Reconnect to load");
    }

    #[test]
    fn clone_modal_uses_single_scroll_area_and_fits_viewports() {
        use super::super::{FormKind, ManagerUi};
        use gitrust_core::workspaces::RepositoryView;

        for (viewport_w, viewport_h) in [(1200.0, 800.0), (800.0, 520.0)] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut manager = ManagerUi::default();
            let mut github_view = view();
            let repositories: Vec<Repository> = (0..30)
                .map(|index| repo("team", &format!("project-{index:02}"), index % 2 == 0))
                .collect();
            github_view.clone_catalog = Some(CloneCatalog {
                account: account(),
                generation: 1,
                repositories: repositories.into(),
                notice: None,
                next: Some(2),
            });
            manager.view = RepositoryView {
                github: github_view,
                ..RepositoryView::default()
            };
            manager.open_form(FormKind::Clone);

            let mut confirm_visible = false;
            let mut modal_rect = None;
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(viewport_w, viewport_h),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ui| {
                        manager.dialogs(
                            ui,
                            Palette::for_theme(egui::Theme::Dark),
                            Language::English,
                        );
                    },
                );
                output.textures_delta.clear();
                modal_rect = ctx.memory(|m| m.area_rect(Id::unique("workspace-form")));
                let limit = ctx.content_rect();
                if let Some(update) = output.platform_output.accesskit_update {
                    confirm_visible |= update.nodes.iter().any(|(_, node)| {
                        node.label() == Some("Confirm clone")
                            && node.bounds().is_some_and(|rect| {
                                rect.y0 >= f64::from(limit.top())
                                    && rect.y1 <= f64::from(limit.bottom())
                            })
                    });
                }
            }

            let outer_scroll_id = Id::unique("workspace-form").with("workspace-form-scroll");
            assert!(
                egui::scroll_area::State::load(&ctx, outer_scroll_id).is_none(),
                "clone modal must not wrap form in an outer ScrollArea"
            );
            let modal_rect = modal_rect.expect("workspace-form modal rect must exist");
            assert!(
                modal_rect.height() <= viewport_h,
                "clone modal ({} px) exceeded viewport height ({viewport_h} px)",
                modal_rect.height()
            );
            assert!(
                confirm_visible,
                "Confirm clone button must stay visible at {viewport_w}x{viewport_h}"
            );
        }
    }

    fn contains(shape: &egui::Shape, label: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.job.text.contains(label),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains(shape, label)),
            _ => false,
        }
    }
}
