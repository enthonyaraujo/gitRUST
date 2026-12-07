mod changes;
mod commands;
mod dialogs;
mod fetch;
mod github;
mod navigation;
mod remotes;
mod repositories;
mod toast;
mod toolbar;
mod welcome;

use repositories::{FormKind, ManagerUi};

pub(crate) use dialogs::preferences;

use egui::{Button, CentralPanel, Id, Key, Label, Modifiers, RichText, ScrollArea, Ui};
use gitrust_core::{AppEvent, AppState};

use crate::components::{self as c, Icon, ListSelection, Row};
use crate::demo::{BRANCHES, COMMITS, FILES, Fixtures};
use crate::diff::{DiffMode, DiffView};
use crate::gallery::Gallery;
use crate::i18n::{Language, Text};
use crate::theme::{self, FileStatus, Palette, code, size, weight};

/// Initial diagnostics screen. Only exposed through explicit binary flags.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DiagnosticView {
    /// Start in the component gallery.
    #[default]
    Gallery,
    /// Open the synthetic working tree in unified mode.
    Unified,
    /// Open the synthetic working tree in split mode.
    Split,
    /// Open the synthetic commit history.
    History,
    /// Open application settings with diagnostic navigation enabled.
    Settings,
    /// Show an actual keyboard focus target in the synthetic working tree.
    Keyboard,
    /// Open the compact draft composer.
    Compose,
    /// Open the compact draft composer with its summary focused.
    ComposeSummary,
    /// Open the compact draft composer with its description focused.
    ComposeDescription,
    /// Show the repository context menu.
    Repository,
    /// Show the branch context menu.
    Branch,
    /// Open a split diff with long, tabbed Unicode lines.
    LongDiff,
    /// Open the binary file fixture.
    Binary,
    /// Open a gallery diff with 100,000 synthetic rows.
    StressDiff,
    /// Open a gallery list with 10,000 synthetic rows.
    StressList,
}

/// Initial window preferences. Changes are kept in memory for this session.
#[derive(Clone, Copy, Debug)]
pub struct UiOptions {
    /// Appearance preference, including the window system's reported color scheme.
    pub theme: gitrust_core::workspaces::Appearance,
    /// Interface language.
    pub language: Language,
    /// User scale, multiplying the monitor scale.
    pub zoom: f32,
    /// Use a static indicator during fetches.
    pub reduce_motion: bool,
    /// Underline links at rest.
    pub underline_links: bool,
    /// Focused background fetch interval. Zero disables network scheduling.
    pub auto_fetch_minutes: u16,
    /// Optional opt-in diagnostics screen.
    pub diagnostics: Option<DiagnosticView>,
}

impl Default for UiOptions {
    fn default() -> Self {
        Self {
            theme: gitrust_core::workspaces::Appearance::System,
            language: Language::English,
            zoom: 1.0,
            reduce_motion: false,
            underline_links: false,
            auto_fetch_minutes: 0,
            diagnostics: None,
        }
    }
}

/// Stack-allocated batch of lifecycle events from a single UI pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameEvents {
    resize: Option<AppEvent>,
    action: Option<AppEvent>,
    show_logs: bool,
}

impl FrameEvents {
    /// Whether the user asked to open the runtime logs folder.
    #[must_use]
    pub fn show_logs(&self) -> bool {
        self.show_logs
    }

    /// Iterates in deterministic window-event order.
    pub fn into_iter_events(self) -> impl Iterator<Item = AppEvent> {
        self.resize.into_iter().chain(self.action)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Screen {
    #[default]
    Workspace,
    Welcome,
    Demo,
    Gallery,
    Github,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Tab {
    #[default]
    Changes,
    History,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Dialog {
    #[default]
    None,
    Settings,
    About,
    Shortcuts,
    Compose,
    Discard {
        return_to_compose: bool,
    },
}

#[derive(Debug, Default)]
struct Demo {
    fixtures: Fixtures,
    files: ListSelection,
    history: ListSelection,
    branch: usize,
    query: String,
    matches: Vec<usize>,
    diff: DiffView,
    summary: String,
    description: String,
}

impl Demo {
    fn count(&self, tab: Tab) -> usize {
        match (self.branch, tab) {
            (0, Tab::Changes) => FILES.len(),
            (0 | 1, Tab::History) => COMMITS.len(),
            _ => 0,
        }
    }

    fn item(tab: Tab, index: usize) -> Row<'static> {
        match tab {
            Tab::Changes => FILES[index].row(),
            Tab::History => Row {
                name: COMMITS[index].subject,
                detail: COMMITS[index].short,
                status: None,
            },
        }
    }

    fn filter(&mut self, tab: Tab) {
        self.matches.clear();
        let query = self.query.trim().to_lowercase();
        for index in 0..self.count(tab) {
            let row = Self::item(tab, index);
            if query.is_empty()
                || row.name.to_lowercase().contains(&query)
                || row.detail.to_lowercase().contains(&query)
            {
                self.matches.push(index);
            }
        }
        match tab {
            Tab::Changes => self.files.retain(&self.matches),
            Tab::History => self.history.retain(&self.matches),
        }
    }
}

/// The application shell and ephemeral presentation state.
#[derive(Debug)]
pub struct Desktop {
    options: UiOptions,
    screen: Screen,
    dialog: Dialog,
    tab: Tab,
    mode: DiffMode,
    compact_detail: bool,
    demo: Option<Demo>,
    gallery: Gallery,
    focus_search: bool,
    initial_popup: Option<DiagnosticView>,
    open_popup: Option<&'static str>,
    sidebar_delta: f32,
    text_focus: Option<Id>,
    initial_compose_focus: Option<Id>,
    managed: Option<ManagerUi>,
    settings_identity: dialogs::IdentityForm,
    settings_page: dialogs::SettingsPage,
    settings_integrations: dialogs::IntegrationForm,
    show_runtime_log: bool,
    toast: toast::Toast,
}

impl Desktop {
    /// Install visual styles and local fonts, then initialize the requested screen.
    #[must_use]
    pub fn new(ctx: &egui::Context, options: UiOptions) -> Self {
        theme::install(ctx);
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        theme::apply(ctx, options.theme);
        ctx.set_zoom_factor(options.zoom);
        let mut view = Self {
            options,
            screen: Screen::Workspace,
            dialog: Dialog::None,
            tab: Tab::Changes,
            mode: DiffMode::Unified,
            compact_detail: false,
            demo: None,
            gallery: Gallery::default(),
            focus_search: false,
            initial_popup: None,
            open_popup: None,
            sidebar_delta: 0.0,
            text_focus: None,
            initial_compose_focus: None,
            managed: None,
            settings_identity: dialogs::IdentityForm::default(),
            settings_page: dialogs::SettingsPage::default(),
            settings_integrations: dialogs::IntegrationForm::default(),
            show_runtime_log: false,
            toast: toast::Toast::default(),
        };
        match options.diagnostics {
            Some(DiagnosticView::Gallery) => view.screen = Screen::Gallery,
            Some(DiagnosticView::Settings) => view.dialog = Dialog::Settings,
            Some(DiagnosticView::StressDiff | DiagnosticView::StressList) => {
                view.screen = Screen::Gallery;
                view.gallery
                    .open_stress(options.diagnostics == Some(DiagnosticView::StressDiff));
            }
            Some(diagnostic) => {
                view.screen = Screen::Demo;
                view.demo = Some(Demo::default());
                view.mode =
                    if matches!(diagnostic, DiagnosticView::Split | DiagnosticView::LongDiff) {
                        DiffMode::Split
                    } else {
                        DiffMode::Unified
                    };
                view.tab = if diagnostic == DiagnosticView::History {
                    Tab::History
                } else {
                    Tab::Changes
                };
                view.reset_demo_list(true);
                view.compact_detail = diagnostic != DiagnosticView::Keyboard;
                view.focus_search = diagnostic == DiagnosticView::Keyboard;
                match diagnostic {
                    DiagnosticView::Compose
                    | DiagnosticView::ComposeSummary
                    | DiagnosticView::ComposeDescription => {
                        view.compact_detail = false;
                        view.dialog = Dialog::Compose;
                        view.initial_compose_focus = match diagnostic {
                            DiagnosticView::ComposeSummary => {
                                Some(Id::unique(("modal-draft", "summary")))
                            }
                            DiagnosticView::ComposeDescription => {
                                Some(Id::unique(("modal-draft", "description")))
                            }
                            _ => None,
                        };
                    }
                    DiagnosticView::Repository | DiagnosticView::Branch => {
                        view.initial_popup = Some(diagnostic);
                    }
                    DiagnosticView::LongDiff | DiagnosticView::Binary => {
                        if let Some(demo) = &mut view.demo {
                            if diagnostic == DiagnosticView::LongDiff {
                                demo.diff.focus_on_open();
                            }
                            demo.files.index = Some(if diagnostic == DiagnosticView::LongDiff {
                                6
                            } else {
                                3
                            });
                        }
                    }
                    _ => {}
                }
            }
            None => {}
        }
        view
    }

    fn reset_demo_list(&mut self, select_first: bool) {
        if let Some(demo) = &mut self.demo {
            demo.query.clear();
            demo.filter(self.tab);
            if select_first && !demo.matches.is_empty() {
                match self.tab {
                    Tab::Changes => demo.files.index = Some(0),
                    Tab::History => demo.history.index = Some(0),
                }
            }
        }
    }

    fn open_demo(&mut self) {
        if self.demo.is_none() {
            self.demo = Some(Demo::default());
            self.reset_demo_list(true);
        }
        self.screen = Screen::Demo;
    }

    /// Render one frame and return any viewport or close events.
    pub fn show(&mut self, ui: &mut Ui, state: &AppState) -> FrameEvents {
        let rect = ui.ctx().content_rect();
        let should_report_size = (rect.width() - state.viewport_size[0]).abs() > 0.5
            || (rect.height() - state.viewport_size[1]).abs() > 0.5;
        let mut events = FrameEvents {
            resize: should_report_size.then_some(AppEvent::ViewportResized {
                width: rect.width(),
                height: rect.height(),
            }),
            action: None,
            show_logs: false,
        };
        let p = Palette::current(ui.ctx());
        let l = self.options.language;
        let compact = rect.width() < size::COMPACT;
        c::set_underlined_links(ui.ctx(), self.options.underline_links);
        if let Some(managed) = &mut self.managed {
            managed.reduce_motion = self.options.reduce_motion;
            if let Some(width) = managed.saved_sidebar {
                ui.data_mut(|data| data.insert_temp(Id::unique("restored-sidebar"), width));
            }
            managed.settle_fetch(ui.ctx());
        }
        self.accelerators(ui, &mut events);
        if self.dialog == Dialog::None && ui.memory(|memory| memory.top_modal_layer().is_none()) {
            if let Some(tab) = tab_shortcut(ui) {
                self.show_tab(tab);
            }
            if self.screen == Screen::Github && shortcut(ui, Modifiers::NONE, Key::Escape) {
                self.screen = Screen::Workspace;
            } else if compact && shortcut(ui, Modifiers::NONE, Key::Escape) {
                self.compact_detail = false;
            }
        }
        self.menu_bar(ui, p, l, &mut events);
        if self.screen != Screen::Welcome
            && (self.screen != Screen::Demo || rect.height() >= size::SHORT)
        {
            self.toolbar(ui, p, l);
        }
        self.workspace(ui, p, l, compact, &mut events);
        self.toast.show(ui, l, p);
        self.dialogs(ui, state, p, l);
        events.show_logs |= std::mem::take(&mut self.show_runtime_log);
        if let Some(managed) = &mut self.managed {
            managed.dialogs(ui, p, l);
        }
        events
    }

    fn switch_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            if let Some(demo) = &mut self.demo {
                demo.filter(tab);
            }
            self.compact_detail = false;
        }
    }

    fn switch_branch(&mut self, index: usize) {
        if let Some(demo) = &mut self.demo {
            if demo.branch == index {
                return;
            }
            demo.branch = index;
            demo.files = ListSelection::default();
            demo.history = ListSelection::default();
            demo.diff = DiffView::default();
            self.reset_demo_list(false);
            self.compact_detail = false;
        }
    }

    fn workspace(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        l: Language,
        compact: bool,
        events: &mut FrameEvents,
    ) {
        if self.screen == Screen::Welcome {
            CentralPanel::default()
                .frame(c::panel(p.background, 0))
                .show(ui, |ui| self.welcome(ui, l, p));
            return;
        }
        if self.screen == Screen::Gallery {
            CentralPanel::default()
                .frame(c::panel(p.background, size::LG))
                .show(ui, |ui| {
                    self.gallery.show(ui, &mut self.options, p);
                });
            return;
        }
        if self.screen == Screen::Demo && !compact {
            let delta = std::mem::take(&mut self.sidebar_delta);
            c::adjust_panel(ui, "workspace-list", delta);
            c::resizable_panel(ui, p, |ui| self.sidebar(ui, p, l, false));
        }
        let padding = if ui.ctx().content_rect().height() < size::SHORT {
            size::SM
        } else {
            size::LG
        };
        let padding = if self.screen == Screen::Workspace
            && self
                .managed
                .as_ref()
                .is_some_and(|managed| managed.view.active.is_some())
        {
            0
        } else {
            padding
        };
        CentralPanel::default()
            .frame(c::panel(p.background, padding))
            .show(ui, |ui| match self.screen {
                Screen::Workspace => {
                    if let Some(managed) = &mut self.managed {
                        if let Some(command) =
                            managed.workspace(ui, p, l, std::mem::take(&mut self.sidebar_delta))
                        {
                            self.run_command(ui, events, command);
                        }
                    } else {
                        self.empty_workspace(ui, p, l);
                    }
                }
                Screen::Github => {
                    if ui
                        .button(l.local("Back to workspace", "Voltar ao workspace"))
                        .clicked()
                    {
                        self.screen = Screen::Workspace;
                        ui.ctx().request_repaint();
                        return;
                    }
                    if let Some(managed) = &mut self.managed
                        && let Some(action) = managed.github.show(ui, &managed.view.github, l, p)
                    {
                        managed.send(action);
                    }
                }
                Screen::Demo if compact && !self.compact_detail => self.sidebar(ui, p, l, true),
                Screen::Demo => self.details(ui, p, l, compact),
                Screen::Gallery | Screen::Welcome => {}
            });
    }

    fn empty_workspace(&mut self, ui: &mut Ui, p: Palette, l: Language) {
        ScrollArea::vertical().id_salt("welcome").show(ui, |ui| {
            ui.add_space((ui.available_height() * 0.19).clamp(12.0, 64.0));
            ui.vertical_centered(|ui| {
                ui.set_max_width(410.0);
                c::empty(
                    ui,
                    Icon::Repo,
                    l.text(Text::NoRepository),
                    l.text(Text::Intro),
                    p,
                );
                ui.add_space(f32::from(size::LG));
                if c::primary(ui, l.text(Text::Settings), p).clicked() {
                    self.dialog = Dialog::Settings;
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, p: Palette, l: Language, compact: bool) {
        let mut tab = self.tab;
        c::tabs(
            ui,
            &mut tab,
            &[
                (Tab::Changes, l.text(Text::Changes)),
                (Tab::History, l.text(Text::History)),
            ],
            p,
        );
        self.switch_tab(tab);
        ui.add_space(f32::from(size::XS));
        let Some(demo) = &mut self.demo else {
            return;
        };
        let filter = c::search(ui, Id::unique("workspace-filter"), l, p, &mut demo.query);
        if self.focus_search {
            filter.request_focus();
            self.focus_search = false;
        }
        if filter.changed() {
            demo.filter(self.tab);
        }
        let count = demo.count(self.tab);
        ui.label(
            RichText::new(list_count(l, self.tab, count, demo))
                .small()
                .color(p.muted),
        );
        ui.separator();
        let list = match self.tab {
            Tab::Changes => &mut demo.files,
            Tab::History => &mut demo.history,
        };
        let has_compose = self.tab == Tab::Changes;
        let show_details = compact && !demo.matches.is_empty();
        let inline = has_compose && ui.available_height() >= 298.0;
        let footer = has_compose || show_details;
        let reserve = if inline {
            170.0 + if show_details { size::CONTROL } else { 0.0 }
        } else if footer {
            size::CONTROL + 12.0
        } else {
            0.0
        };
        let height = (ui.available_height() - reserve).max(0.0);
        if demo.matches.is_empty() {
            let key = if count > 0 {
                Text::NoMatches
            } else if has_compose {
                Text::NoChanges
            } else {
                Text::NoHistory
            };
            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                ui.label(RichText::new(l.text(key)).small().color(p.muted));
            });
        } else {
            list.show(
                ui,
                Id::unique(("demo-list", self.tab as u8, demo.branch)),
                height,
                demo.matches.len(),
                p,
                l,
                |i| demo.matches[i],
                |key| Demo::item(self.tab, key),
            );
        }
        if footer {
            ui.separator();
            if show_details || (has_compose && !inline) {
                ui.horizontal_wrapped(|ui| {
                    if show_details
                        && ui
                            .add_enabled(
                                list.index.is_some(),
                                Button::new(l.text(Text::ShowDetail)),
                            )
                            .clicked()
                    {
                        self.compact_detail = true;
                    }
                    if has_compose && !inline && ui.button(l.text(Text::Compose)).clicked() {
                        self.dialog = Dialog::Compose;
                    }
                });
            }
            if inline && dialogs::composer(ui, demo, p, l, "inline-draft") {
                self.dialog = Dialog::Discard {
                    return_to_compose: false,
                };
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, p: Palette, l: Language, compact: bool) {
        let Some(demo) = &mut self.demo else {
            return;
        };
        let selection = match self.tab {
            Tab::Changes => demo.files.index,
            Tab::History => demo.history.index,
        };
        let index = selection.filter(|key| demo.matches.contains(key));
        let Some(index) = index else {
            if compact && c::icon_button(ui, Icon::Back, l.text(Text::ShowList), p).clicked() {
                self.compact_detail = false;
            }
            let (icon, title, hint) = match self.tab {
                Tab::Changes => (
                    Icon::Files,
                    Text::Changes,
                    if demo.count(self.tab) == 0 {
                        Text::NoChanges
                    } else {
                        Text::PickFile
                    },
                ),
                Tab::History => (
                    Icon::History,
                    Text::History,
                    if demo.count(self.tab) == 0 {
                        Text::NoHistory
                    } else {
                        Text::PickCommit
                    },
                ),
            };
            ui.add_space(f32::from(size::XL));
            c::empty(ui, icon, l.text(title), l.text(hint), p);
            return;
        };
        if self.tab == Tab::History {
            if compact && c::icon_button(ui, Icon::Back, l.text(Text::ShowList), p).clicked() {
                self.compact_detail = false;
            }
            commit_detail(ui, p, l, index);
            return;
        }
        let file = FILES[index];
        ui.horizontal_wrapped(|ui| {
            if compact {
                if c::icon_button(ui, Icon::Back, l.text(Text::ShowList), p).clicked() {
                    self.compact_detail = false;
                }
            } else {
                Icon::Files.show(ui, size::ICON, p.accent);
            }
            ui.add(Label::new(RichText::new(file.name).heading()).truncate())
                .on_hover_text(file.name);
            c::status_indicator(ui, l.text(file.status.label()), p.status(file.status));
        });
        if ui.available_height() > 145.0 {
            c::truncated(ui, file.path, ui.available_width(), egui::TextStyle::Small);
        }
        ui.separator();
        if file.status == FileStatus::Conflicted {
            c::notice(
                ui,
                l.text(Text::Conflict),
                l.text(Text::ConflictDetails),
                p.error,
                p,
            );
            return;
        }
        demo.diff.show(
            ui,
            Id::unique(("file-diff", index)),
            demo.fixtures.file(index),
            &mut self.mode,
            l,
            p,
        );
    }
}

fn list_count(l: Language, tab: Tab, count: usize, demo: &Demo) -> String {
    if !demo.query.trim().is_empty() {
        return format!("{}/{count} {}", demo.matches.len(), l.text(Text::Count));
    }
    let key = match (tab, count) {
        (Tab::Changes, 1) => Text::OneChangedFile,
        (Tab::Changes, _) => Text::ChangedFiles,
        (Tab::History, 1) => Text::OneCommit,
        (Tab::History, _) => Text::CommitCount,
    };
    format!("{count} {}", l.text(key))
}

fn anchored_popup<'a>(
    response: &'a egui::Response,
    name: &'static str,
    open: bool,
) -> egui::Popup<'a> {
    let popup = egui::Popup::menu(response)
        .id(Id::unique(name))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if open {
        popup.open_memory(Some(egui::SetOpenCommand::Bool(true)))
    } else {
        popup
    }
}

fn shortcut(ui: &Ui, modifiers: Modifiers, key: Key) -> bool {
    ui.input_mut(|input| input.consume_key(modifiers, key))
}

fn tab_shortcut(ui: &Ui) -> Option<Tab> {
    ui.input_mut(|input| {
        let mut selected = None;
        let mut discard_text = false;
        input.events.retain(|event| {
            // The native integration can append a text event immediately after an Alt key event.
            if std::mem::take(&mut discard_text) && matches!(event, egui::Event::Text(_)) {
                return false;
            }
            let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.matches_exact(Modifiers::ALT) {
                return true;
            }
            selected = Some(match key {
                Key::Num1 => Tab::Changes,
                Key::Num2 => Tab::History,
                _ => return true,
            });
            discard_text = true;
            false
        });
        selected
    })
}

fn commit_detail(ui: &mut Ui, p: Palette, l: Language, index: usize) {
    let commit = COMMITS[index];
    ScrollArea::vertical()
        .id_salt(("commit", index))
        .show(ui, |ui| {
            c::badge(ui, commit.short, p.accent, p.selected);
            ui.add_space(f32::from(size::XS));
            ui.heading(commit.subject);
            ui.label(RichText::new(commit.message).color(p.muted));
            ui.add_space(f32::from(size::MD));
            ui.separator();
            for (key, value) in [
                (Text::Author, commit.author),
                (Text::Date, commit.date),
                (Text::Revision, commit.hash),
            ] {
                ui.label(
                    RichText::new(l.text(key))
                        .small()
                        .family(weight())
                        .color(p.muted),
                );
                ui.label(RichText::new(value).font(code()));
                ui.add_space(f32::from(size::XS));
            }
        });
}

#[cfg(test)]
mod tests;
