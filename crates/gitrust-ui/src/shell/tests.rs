use std::time::Duration;

use egui::{Context, Event, Pos2, RawInput, Rect, Theme, ViewportId, vec2};

use super::*;
use gitrust_core::workspaces::RepositoryAction;

fn state() -> AppState {
    AppState::new(
        gitrust_core::AppMetadata::new("test"),
        gitrust_core::HostDiagnostics::from_protocol(
            gitrust_core::WindowSessionProtocol::HeadlessOrUnknown,
        ),
        gitrust_core::GraphicsDiagnostics::default(),
    )
}

fn render(ctx: &Context, shell: &mut Desktop, input: RawInput) -> egui::FullOutput {
    let mut state = state();
    let mut output = ctx.run_ui(input, |ui| {
        for event in shell.show(ui, &state).into_iter_events() {
            state.apply(event);
        }
    });
    output.textures_delta.clear();
    output
}

fn input(time: f64) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 400.0))),
        time: Some(time),
        ..Default::default()
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn regular_workspace_has_no_fixtures_and_does_not_repaint_after_settling() {
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    assert!(shell.demo.is_none());
    assert_eq!(shell.screen, Screen::Workspace);
    for time in [0.0, 0.1, 0.2, 0.3] {
        let output = render(&ctx, &mut shell, input(time));
        assert_ne!(output.shapes.len(), 0);
    }
    let output = render(&ctx, &mut shell, input(0.4));
    assert_eq!(
        output.viewport_output[&ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );
}

#[test]
fn system_theme_follows_input_and_explicit_theme_overrides_it() {
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    for theme in [Theme::Light, Theme::Dark] {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                system_theme: Some(theme),
                ..input(0.0)
            },
        );
        assert_eq!(ctx.theme(), theme);
    }
    ctx.set_theme(egui::ThemePreference::Light);
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            system_theme: Some(Theme::Dark),
            ..input(0.1)
        },
    );
    assert_eq!(ctx.theme(), Theme::Light);
}

#[test]
fn keyboard_filters_selects_rows_and_opens_settings() {
    let ctx = Context::default();
    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Keyboard),
            ..UiOptions::default()
        },
    );
    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = render(&ctx, &mut shell, input(0.1));
    let filter_id = Id::unique("workspace-filter");
    assert!(ctx.memory(|m| m.has_focus(filter_id)));
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::Tab, Modifiers::NONE)],
            ..input(0.2)
        },
    );
    let _ = render(&ctx, &mut shell, input(0.3));
    let list = shell.demo.as_ref().expect("diagnostic fixture");
    assert_eq!(list.files.index, Some(0));
    assert!(!ctx.memory(|m| m.has_focus(filter_id)));
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::ArrowDown, Modifiers::NONE)],
            ..input(0.4)
        },
    );
    assert_eq!(
        shell.demo.as_ref().and_then(|demo| demo.files.index),
        Some(1)
    );
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::Comma, Modifiers::COMMAND)],
            ..input(0.5)
        },
    );
    assert_eq!(shell.dialog, Dialog::Settings);
}

#[test]
fn diagnostic_composer_focus_targets_the_requested_text_editor() {
    for (view, field) in [
        (DiagnosticView::ComposeSummary, "summary"),
        (DiagnosticView::ComposeDescription, "description"),
    ] {
        let ctx = Context::default();
        let mut shell = Desktop::new(
            &ctx,
            UiOptions {
                diagnostics: Some(view),
                ..UiOptions::default()
            },
        );
        let _ = render(&ctx, &mut shell, input(0.0));
        let output = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![Event::Text("edição 日本語".into())],
                ..input(0.1)
            },
        );
        assert!(ctx.memory(|memory| memory.has_focus(Id::unique(("modal-draft", field)))));
        assert!(output.platform_output.ime.is_some());
        let draft = shell.demo.expect("draft diagnostics");
        match view {
            DiagnosticView::ComposeSummary => {
                assert_eq!(draft.summary, "edição 日本語");
                assert_eq!(draft.description, "");
            }
            DiagnosticView::ComposeDescription => {
                assert_eq!(draft.description, "edição 日本語");
                assert_eq!(draft.summary, "");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn tab_shortcuts_switch_views_without_editing_the_focused_filter() {
    let ctx = Context::default();
    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Keyboard),
            ..UiOptions::default()
        },
    );
    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = render(&ctx, &mut shell, input(0.1));
    assert!(ctx.memory(|m| m.has_focus(Id::unique("workspace-filter"))));
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![Event::Text("processing".into())],
            ..input(0.15)
        },
    );
    let changes_matches = shell
        .demo
        .as_ref()
        .expect("diagnostic fixture")
        .matches
        .clone();
    assert_eq!(changes_matches, [0, 2]);

    for (time, digit, key_code, tab) in [
        (0.2, "2", Key::Num2, Tab::History),
        (0.3, "1", Key::Num1, Tab::Changes),
    ] {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![key(key_code, Modifiers::ALT), Event::Text(digit.into())],
                ..input(time)
            },
        );
        assert_eq!(shell.tab, tab);
        let demo = shell.demo.as_ref().expect("diagnostic fixture");
        assert_eq!(demo.query, "processing");
        if tab == Tab::History {
            assert_eq!(demo.matches.len(), 1);
        } else {
            assert_eq!(demo.matches, changes_matches);
        }
    }

    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::Num2, Modifiers::NONE), Event::Text("2".into())],
            ..input(0.4)
        },
    );
    assert_eq!(shell.tab, Tab::Changes);
    assert_eq!(
        shell.demo.as_ref().expect("diagnostic fixture").query,
        "processing2"
    );
}

#[test]
fn narrow_portuguese_settings_keep_the_close_button_in_view() {
    let ctx = Context::default();
    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            language: Language::Portuguese,
            zoom: 2.0,
            diagnostics: Some(DiagnosticView::Settings),
            ..UiOptions::default()
        },
    );
    ctx.enable_accesskit();
    let mut observed = false;
    for time in [0.0, 0.1, 0.2, 0.3] {
        let output = render(&ctx, &mut shell, input(time));
        let limit = ctx.content_rect();
        if let Some(update) = output.platform_output.accesskit_update {
            observed |= update.nodes.iter().any(|(_, node)| {
                node.label() == Some("Fechar")
                    && node.bounds().is_some_and(|rect| {
                        rect.x0 >= f64::from(limit.left())
                            && rect.x1 <= f64::from(limit.right())
                            && rect.y0 >= f64::from(limit.top())
                            && rect.y1 <= f64::from(limit.bottom())
                    })
            });
        }
    }
    assert!(
        observed,
        "close button must be reachable in the Portuguese dialog"
    );
}

#[test]
#[ignore = "instrumented CPU benchmark; run in release with --ignored --nocapture"]
fn profile_virtualized_views() {
    use crate::diff::{Diff, DiffView};
    use gitrust_core::changes::{
        ChangeKey, ChangePreview, ChangeSide, DiffOptions, PatchHunk, PatchLine, PatchRow,
    };
    use std::time::Instant;

    let ctx = Context::default();
    theme::install(&ctx);
    let palette = Palette::for_theme(Theme::Dark);
    let language = Language::English;
    let patch = ChangePreview {
        key: ChangeKey {
            path: "signal.rs".into(),
            side: ChangeSide::Unstaged,
        },
        hunks: vec![PatchHunk {
            header: "@@ -0,0 +1,100000 @@".to_owned(),
            lines: (1..=100_000)
                .map(|number| PatchLine {
                    old: None,
                    new: Some(number),
                    text: "    let signal = filter(42); // Input".to_owned(),
                    newline: true,
                })
                .collect(),
        }],
        unified: (0..100_000)
            .map(|index| PatchRow::Lines(0, [None, Some(index)]))
            .collect(),
        columns: 36,
        text: String::new(),
        binary: false,
        has_bidi: false,
        media: None,
        options: DiffOptions::default(),
        metadata: Vec::new(),
        split: std::sync::OnceLock::new(),
        partial: gitrust_core::changes::PartialActions::None,
    };
    for count in [100, 1_000, 10_000, 100_000] {
        let mut list = ListSelection::default();
        let mut diff = DiffView::default();
        let mut samples = Vec::with_capacity(100);
        for frame in 0..110 {
            let now = Instant::now();
            let mut output = ctx.run_ui(input(f64::from(frame) / 60.0), |ui| {
                if count == 100_000 {
                    diff.show(
                        ui,
                        Id::unique("benchmark-diff"),
                        Diff::Real(&patch),
                        &mut DiffMode::Unified,
                        language,
                        palette,
                    );
                } else {
                    list.show(
                        ui,
                        Id::unique("benchmark-list"),
                        400.0,
                        count,
                        palette,
                        language,
                        |index| index,
                        |_| Row {
                            name: "signal.rs",
                            detail: "src/processing",
                            status: Some(FileStatus::Modified),
                        },
                    );
                }
            });
            let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
            output.textures_delta.clear();
            if frame >= 10 {
                samples.push(now.elapsed());
            }
        }
        samples.sort_unstable();
        eprintln!(
            "{count:>6} entries: median {:.3} ms; p95 {:.3} ms",
            samples[50].as_secs_f64() * 1_000.0,
            samples[94].as_secs_f64() * 1_000.0
        );
        if count == 100_000 {
            assert!(samples[94].as_secs_f64() < 0.0005, "highlighted diff p95");
        }
    }
}

#[test]
fn view_menu_opens_gallery_when_diagnostics_are_enabled() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Unified),
            ..UiOptions::default()
        },
    );
    let mut time = 0.0;
    let mut frame = |shell: &mut Desktop, events| {
        time += 0.1;
        render(
            &ctx,
            shell,
            RawInput {
                events,
                ..input(time)
            },
        )
    };
    let position = |output: egui::FullOutput, name| {
        let update = output
            .platform_output
            .accesskit_update
            .expect("AccessKit tree update");
        update
            .nodes
            .into_iter()
            .find_map(|(_, node)| {
                let bounds = node.bounds()?;
                if node.label() != Some(name) {
                    return None;
                }
                #[allow(clippy::cast_possible_truncation)]
                Some(egui::pos2(
                    f64::midpoint(bounds.x0, bounds.x1) as f32,
                    f64::midpoint(bounds.y0, bounds.y1) as f32,
                ))
            })
            .expect("label must be visible")
    };
    let menu_pos = position(frame(&mut shell, Vec::new()), "View");
    let mut click = |shell: &mut Desktop, pos| {
        let _ = frame(shell, vec![Event::PointerMoved(pos)]);
        let button = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let _ = frame(shell, vec![button(true)]);
        let _ = frame(shell, vec![button(false)]);
        frame(shell, Vec::new())
    };
    let gallery_pos = position(click(&mut shell, menu_pos), "Component gallery");
    let _ = click(&mut shell, gallery_pos);
    assert_eq!(shell.screen, Screen::Gallery);
}

#[test]
fn filters_keep_a_selected_file_key_only_while_it_is_present() {
    let mut demo = Demo::default();
    demo.filter(Tab::Changes);
    demo.files.index = Some(1);
    demo.query = "fixture.rs".into();
    demo.filter(Tab::Changes);
    assert_eq!(demo.matches, [1]);
    assert_eq!(demo.files.index, Some(1));
    demo.query = "legacy".into();
    demo.filter(Tab::Changes);
    assert_eq!(demo.matches, [2]);
    assert_eq!(demo.files.index, None);
}

#[test]
fn inline_demo_composer_exposes_unavailability() {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Unified),
            language: Language::Portuguese,
            ..UiOptions::default()
        },
    );
    let mut hint_bounds = None;
    let mut commit_disabled = false;
    let mut selected_file = false;
    for time in [0.0, 0.1, 0.2, 0.3] {
        let output = render(
            &ctx,
            &mut shell,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024.0, 768.0))),
                time: Some(time),
                ..Default::default()
            },
        );
        if let Some(update) = output.platform_output.accesskit_update {
            for (_, node) in &update.nodes {
                if node.value() == Some("Rascunho local. Commit indisponível.") {
                    hint_bounds = node.bounds();
                }
                if node.label() == Some("Criar commit") {
                    commit_disabled |= node.is_disabled();
                }
                if node.label() == Some("pipeline.rs src/processing Modificado") {
                    selected_file |= node.is_selected() == Some(true) && node.toggled().is_none();
                }
            }
        }
    }
    assert!(
        hint_bounds.is_some_and(|rect| rect.y1 <= 768.0),
        "{hint_bounds:?}"
    );
    assert!(commit_disabled);
    assert!(selected_file);
}

#[test]
fn demo_views_stop_requesting_frames_at_rest() {
    for view in [
        DiagnosticView::Unified,
        DiagnosticView::Split,
        DiagnosticView::StressList,
        DiagnosticView::StressDiff,
    ] {
        let ctx = Context::default();
        let mut shell = Desktop::new(
            &ctx,
            UiOptions {
                diagnostics: Some(view),
                ..UiOptions::default()
            },
        );
        for step in 0..10 {
            let _ = render(&ctx, &mut shell, input(f64::from(step) * 0.25));
        }
        let output = render(&ctx, &mut shell, input(2.5));
        assert_eq!(
            output.viewport_output[&ViewportId::ROOT].repaint_delay,
            Duration::MAX,
            "{view:?}"
        );
    }
}

#[test]
fn desktop_accelerators_distinguish_shift_and_respect_zoom_limits() {
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.set_repository_view(gitrust_core::workspaces::RepositoryView {
        git_available: true,
        activity: gitrust_core::workspaces::Activity::Idle,
        ..Default::default()
    });
    let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::O, ctrl_shift)],
            ..input(0.0)
        },
    );
    assert!(shell.managed.as_ref().is_some_and(ManagerUi::is_clone_form));
    let ctx = Context::default();

    let mut shell = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Keyboard),
            ..UiOptions::default()
        },
    );
    for (index, (key_code, zoom)) in [
        (Key::Equals, 1.25),
        (Key::Equals, 1.5),
        (Key::Equals, 2.0),
        (Key::Equals, 2.0),
        (Key::Num0, 1.0),
    ]
    .into_iter()
    .enumerate()
    {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![
                    key(key_code, Modifiers::COMMAND),
                    Event::Key {
                        key: key_code,
                        physical_key: Some(key_code),
                        pressed: false,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    },
                ],
                ..input(1.0 + f64::from(u32::try_from(index).expect("small index")))
            },
        );
        assert!((shell.options.zoom - zoom).abs() < f32::EPSILON);
    }
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise the whole fetch lifecycle on one workspace.
fn toolbar_and_keyboard_fetch_origin_without_opening_configuration() {
    use gitrust_core::{
        github::{AccountId, AuthMethod, RepositoryKey},
        remotes::{Credential, Remote, RemoteAction, RemoteNotice, RemotesView},
        workspaces::{Activity, ChangeCounts, Checkout, RepositoryView, Workspace},
    };

    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let mut view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: true,
            changes: Some(ChangeCounts::default()),
            safety: gitrust_core::workspaces::RepositorySafety::default(),
        }),
        remotes: Some(RemotesView {
            version: 27,
            upstream: Some(("upstream".into(), "main".into())),
            ahead_behind: Some((3, 2)),
            entries: [
                Remote {
                    name: "upstream".into(),
                    fetch: Some("https://other.example/repository.git".into()),
                    push: None,
                },
                Remote {
                    name: "origin".into(),
                    fetch: Some("https://github.com/fixture/example.git".into()),
                    push: None,
                },
            ]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    shell.set_repository_view(view.clone());
    assert_fetch_label(
        &ctx,
        &mut shell,
        0.0,
        "Fetch origin, Last fetch: never",
        false,
    );
    let (time, target) = press_fetch_toolbar(&ctx, &mut shell);
    let Some(RepositoryAction::Remote(intent)) = shell.take_repository_action() else {
        panic!("click should submit a remote operation directly");
    };
    assert_eq!(intent.version, 27);
    assert!(matches!(
        intent.action,
        RemoteAction::Fetch(names, auth) if names == ["origin"] && matches!(auth.credential, Credential::Anonymous)
    ));

    assert_fetch_label(
        &ctx,
        &mut shell,
        time + 0.1,
        "Fetching origin, Hang on…",
        true,
    );
    click_fetch_target(&ctx, &mut shell, target, time + 0.11, 0.01);
    assert!(shell.take_repository_action().is_none());

    let last_fetch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("valid clock")
        .as_secs();
    let remotes = view.remotes.as_mut().expect("remote snapshot");
    remotes.last_fetch = [("origin".into(), last_fetch)].into();
    remotes.notice = Some(RemoteNotice::Fetched);
    shell.set_repository_view(view.clone());
    assert_fetch_label(
        &ctx,
        &mut shell,
        time + 0.2,
        "Fetching origin, Hang on…",
        true,
    );
    assert_fetch_label(
        &ctx,
        &mut shell,
        time + 0.6,
        "Fetch origin, Last fetch: just now",
        false,
    );

    view.github.workspace_account = Some(AccountId {
        method: AuthMethod::Browser,
        number: 1,
    });
    view.github.workspace_repo = RepositoryKey::new("fixture", "example");
    shell.set_repository_view(view.clone());
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::T, Modifiers::COMMAND.plus(Modifiers::SHIFT))],
            ..input(time + 0.7)
        },
    );
    let Some(RepositoryAction::Remote(intent)) = shell.take_repository_action() else {
        panic!("shortcut should submit a remote operation directly");
    };
    assert!(matches!(
        intent.action,
        RemoteAction::Fetch(names, auth) if names == ["origin"] && matches!(auth.credential, Credential::LinkedAccount)
    ));
    let remotes = view.remotes.as_mut().expect("remote snapshot");
    remotes.busy = true;
    remotes.notice = None;
    shell.set_repository_view(view.clone());
    assert_fetch_label(
        &ctx,
        &mut shell,
        time + 2.0,
        "Fetching origin, Hang on…",
        true,
    );
    let remotes = view.remotes.as_mut().expect("remote snapshot");
    remotes.busy = false;
    remotes.notice = Some(RemoteNotice::Offline);
    shell.set_repository_view(view);
    assert_fetch_label(
        &ctx,
        &mut shell,
        time + 2.1,
        "Fetch origin, Last fetch: just now",
        false,
    );
    assert!(matches!(
        shell.managed.as_ref().expect("manager").fetch,
        fetch::FetchState::Error
    ));
}

fn assert_fetch_label(ctx: &Context, shell: &mut Desktop, time: f64, label: &str, disabled: bool) {
    // AccessKit updates are incremental. Reset the tree to inspect the complete widget state.
    ctx.disable_accesskit();
    ctx.enable_accesskit();
    let output = render(ctx, shell, input(time));
    let update = output
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let (_, button) = update
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .expect(label);
    assert_eq!(button.is_disabled(), disabled);
}

fn press_fetch_toolbar(ctx: &Context, shell: &mut Desktop) -> (f64, Pos2) {
    let mut target = None;
    let mut time = 0.05;
    for _ in 0..4 {
        let update = render(ctx, shell, input(time))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        target = update
            .nodes
            .iter()
            .find_map(|(_, node)| {
                node.label()
                    .is_some_and(|label| label.starts_with("Fetch origin,"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .or(target);
        time += 0.1;
    }
    let bounds = target.expect("fetch origin toolbar control");
    #[allow(clippy::cast_possible_truncation)]
    let pos = Pos2::new(
        f64::midpoint(bounds.x0, bounds.x1) as f32,
        f64::midpoint(bounds.y0, bounds.y1) as f32,
    );
    (click_fetch_target(ctx, shell, pos, time, 0.1), pos)
}

fn click_fetch_target(
    ctx: &Context,
    shell: &mut Desktop,
    pos: Pos2,
    mut time: f64,
    step: f64,
) -> f64 {
    for pressed in [true, false] {
        let _ = render(
            ctx,
            shell,
            RawInput {
                events: vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..input(time)
            },
        );
        time += step;
    }
    time
}

#[test]
fn clean_workspace_shortcuts_dispatch_the_advertised_actions() {
    use gitrust_core::{
        github::{Action, RepositoryKey},
        workspaces::{Activity, Checkout, DesktopTool, RepositoryView, Workspace},
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let path = std::path::PathBuf::from("/fixture");
    let mut view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: path.clone(),
            checkout: Checkout::Branch("main".into()),
            has_remote: true,
            changes: None,
            safety: gitrust_core::workspaces::RepositorySafety::default(),
        }),
        ..Default::default()
    };
    view.integrations.editor = Some("Configured editor".into());
    view.github.workspace_repo = RepositoryKey::new("fixture", "example");
    shell.set_repository_view(view);
    let _ = render(&ctx, &mut shell, input(0.0));
    let modifiers = Modifiers::CTRL
        .plus(Modifiers::COMMAND)
        .plus(Modifiers::SHIFT);
    let mut press = |key_code| {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![key(key_code, modifiers)],
                ..input(0.0)
            },
        );
        shell.take_repository_action()
    };
    assert!(matches!(
        press(Key::A),
        Some(RepositoryAction::OpenDesktopTool { tool: DesktopTool::Editor, path: actual })
            if actual == path
    ));
    assert!(matches!(press(Key::F), Some(RepositoryAction::Reveal(actual)) if actual == path));
    assert!(matches!(
        press(Key::G),
        Some(RepositoryAction::Github(Action::Open(url))) if url == "https://github.com/fixture/example"
    ));
}

#[test]
fn empty_workspace_centers_the_visible_block_across_scales() {
    use gitrust_core::workspaces::{Activity, RecentRepositories, RepositoryView};

    for zoom in [1.0, 1.25, 1.5, 2.0] {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut shell = Desktop::new(
            &ctx,
            UiOptions {
                zoom,
                ..UiOptions::default()
            },
        );
        shell.enable_repository_management();
        shell.set_repository_view(RepositoryView {
            git_available: true,
            activity: Activity::Idle,
            recent: RecentRepositories {
                paths: vec![format!("/fixture/{}/Workspace", "long-directory/".repeat(8)).into()],
                ..Default::default()
            },
            ..Default::default()
        });
        let mut heading = None;
        let mut bottom = None;
        let mut toolbar = None;
        for time in [0.0, 0.1, 0.2] {
            let output = render(
                &ctx,
                &mut shell,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0))),
                    time: Some(time),
                    ..Default::default()
                },
            );
            if let Some(update) = output.platform_output.accesskit_update {
                for (_, node) in &update.nodes {
                    match node.label().or(node.value()) {
                        Some("No repository open") => heading = node.bounds(),
                        Some("Remove") => bottom = node.bounds(),
                        Some("Current repository, None open") => toolbar = node.bounds(),
                        _ => {}
                    }
                }
            }
        }
        let heading = heading.expect("empty workspace heading");
        let bottom = bottom.expect("recent workspace action");
        let toolbar = toolbar.expect("repository selector");
        let viewport = ctx.content_rect();
        assert!(
            (f64::midpoint(heading.x0, heading.x1) - f64::from(viewport.center().x)).abs() < 2.0,
            "heading is off-center at scale {zoom}: {heading:?}"
        );
        assert!(
            bottom.x1 <= f64::from(viewport.center().x + 221.0),
            "recent action extends beyond the centered block at scale {zoom}: {bottom:?}"
        );
        // The empty landing sits slightly above vertical center for comfortable reach.
        let top_gap = heading.y0 - toolbar.y1;
        let bottom_gap = f64::from(viewport.bottom()) - bottom.y1;
        assert!(
            top_gap >= 0.0 && bottom_gap >= 0.0 && top_gap < bottom_gap + 40.0,
            "block is out of bounds at scale {zoom}: top gap {top_gap}, bottom gap {bottom_gap}"
        );
    }
}

#[test]
fn empty_workspace_scrolls_to_recents_in_a_short_viewport() {
    use gitrust_core::workspaces::{Activity, RecentRepositories, RepositoryView};

    let ctx = Context::default();
    ctx.enable_accesskit();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        recent: RecentRepositories {
            paths: vec!["/fixture/Workspace".into()],
            ..Default::default()
        },
        ..Default::default()
    });
    // This logical size represents a 680 x 420 window at 200% scale.
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(340.0, 210.0)));
    let mut last_remove = None;
    for (time, events) in [
        (0.0, vec![Event::PointerMoved(Pos2::new(200.0, 170.0))]),
        (
            0.1,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -360.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }],
        ),
        (0.2, Vec::new()),
        (0.3, Vec::new()),
        (0.4, Vec::new()),
    ] {
        let output = render(
            &ctx,
            &mut shell,
            RawInput {
                screen_rect,
                time: Some(time),
                events,
                ..Default::default()
            },
        );
        if let Some(update) = output.platform_output.accesskit_update
            && let Some((_, node)) = update
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Remove"))
        {
            last_remove = node.bounds();
        }
    }
    let remove = last_remove.expect("recent workspace action");
    assert!(
        remove.y0 > 84.0 && remove.y1 <= 210.0,
        "recent action did not scroll into the viewport: {remove:?}"
    );
}

#[test]
fn right_click_on_branch_opens_actions_without_switching() {
    use gitrust_core::{
        navigation::{NavigationView, Reference},
        workspaces::{Activity, ChangeCounts, Checkout, RepositoryView, Workspace},
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: gitrust_core::workspaces::RepositorySafety::default(),
        }),
        navigation: Some(NavigationView {
            refs: [Reference {
                name: (&b"refs/heads/topic"[..]).into(),
                label: "topic".into(),
                commit: "1".repeat(40),
                upstream: None,
                divergence: None,
                remote: false,
                current: false,
                occupied: false,
            }]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    shell.open_popup = Some(commands::BRANCH_POPUP);
    let _ = render(&ctx, &mut shell, input(0.0));
    let target = |shell: &mut Desktop, time, label: &str| {
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect(label);
        #[allow(clippy::cast_possible_truncation)]
        Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        )
    };
    let click = |shell: &mut Desktop, pos, button, time| {
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time)
            },
        );
        for (pressed, offset) in [(true, 0.01), (false, 0.02)] {
            let output = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + offset)
                },
            );
            if !pressed {
                return output.platform_output.commands;
            }
        }
        unreachable!()
    };
    let row = target(&mut shell, 0.1, "topic");
    let _ = click(&mut shell, row, egui::PointerButton::Secondary, 0.2);
    assert!(shell.take_repository_action().is_none());
    let _ = target(&mut shell, 0.3, "Rename…");
    let _ = target(&mut shell, 0.4, "Delete…");
    let copy = target(&mut shell, 0.5, "Copy branch name");
    let commands = click(&mut shell, copy, egui::PointerButton::Primary, 0.6);
    assert!(commands.contains(&egui::OutputCommand::CopyText("topic".into())));
    assert!(shell.take_repository_action().is_none());
}

fn setup_history_menu_fixture(ctx: &Context, selected: &str) -> Desktop {
    use gitrust_core::{
        changes::ChangesView,
        navigation::{HistoryRow, NavigationView, Person, Revision},
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let mut shell = Desktop::new(ctx, UiOptions::default());
    shell.enable_repository_management();
    let head = "1".repeat(40);
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView::default()),
        navigation: Some(NavigationView {
            version: 17,
            head: Some(head.clone()),
            root: Some(head),
            history: vec![HistoryRow {
                node: 0,
                edges: Vec::new(),
                revision: Revision {
                    id: selected.into(),
                    subject: "Join topic".into(),
                    author: Person {
                        name: "Fixture".into(),
                        email: "fixture@example.invalid".into(),
                        time: String::new(),
                    },
                    parents: vec!["3".repeat(40), "4".repeat(40)],
                },
            }]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    let _ = render(ctx, &mut shell, input(0.0));
    shell
        .managed
        .as_mut()
        .expect("managed workspace")
        .navigation
        .tab = navigation::Tab::History;
    shell
}

fn history_widget(ctx: &Context, shell: &mut Desktop, time: f64, label: &str) -> Pos2 {
    ctx.disable_accesskit();
    ctx.enable_accesskit();
    let tree = render(ctx, shell, input(time))
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let bounds = tree
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })
        .unwrap_or_else(|| {
            let labels = tree
                .nodes
                .iter()
                .filter_map(|(_, node)| node.label())
                .collect::<Vec<_>>();
            panic!("Missing {label} in {labels:?}");
        });
    #[allow(clippy::cast_possible_truncation)]
    Pos2::new(
        f64::midpoint(bounds.x0, bounds.x1) as f32,
        f64::midpoint(bounds.y0, bounds.y1) as f32,
    )
}

fn history_click(
    ctx: &Context,
    shell: &mut Desktop,
    pos: Pos2,
    button: egui::PointerButton,
    time: f64,
) {
    let _ = render(
        ctx,
        shell,
        RawInput {
            events: vec![Event::PointerMoved(pos)],
            ..input(time)
        },
    );
    for (pressed, dt) in [(true, 0.01), (false, 0.02)] {
        let _ = render(
            ctx,
            shell,
            RawInput {
                events: vec![Event::PointerButton {
                    pos,
                    pressed,
                    button,
                    modifiers: Modifiers::NONE,
                }],
                ..input(time + dt)
            },
        );
    }
}

#[test]
fn history_context_menu_dispatches_cherry_pick_and_revert_for_the_selected_commit() {
    use gitrust_core::navigation::NavigationCommand;

    let ctx = Context::default();
    let selected = "2".repeat(40);
    let mut shell = setup_history_menu_fixture(&ctx, &selected);
    for (time, label) in [
        (0.1, "Cherry-pick using first parent"),
        (0.7, "Revert using first parent"),
    ] {
        let row = history_widget(&ctx, &mut shell, time, "Merge · Join topic");
        let _ = shell.take_repository_action();
        history_click(
            &ctx,
            &mut shell,
            row,
            egui::PointerButton::Secondary,
            time + 0.1,
        );
        let background = shell.take_repository_action();
        assert!(
            !matches!(background, Some(RepositoryAction::Navigate(ref intent))
                if matches!(intent.command, NavigationCommand::CherryPick(_) | NavigationCommand::Revert(_))),
            "context-menu opening ran a mutation: {background:?}"
        );
        let action = history_widget(&ctx, &mut shell, time + 0.3, label);
        history_click(
            &ctx,
            &mut shell,
            action,
            egui::PointerButton::Primary,
            time + 0.4,
        );
        let Some(RepositoryAction::Navigate(intent)) = shell.take_repository_action() else {
            panic!("expected a navigation intent");
        };
        assert_eq!(intent.version, 17);
        match (label, intent.command) {
            ("Cherry-pick using first parent", NavigationCommand::CherryPick(id))
            | ("Revert using first parent", NavigationCommand::Revert(id)) => {
                assert_eq!(id, selected);
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }
}

#[test]
fn workspace_hides_success_notices_and_keeps_failures_below_tabs() {
    use gitrust_core::{
        changes::ChangesView,
        navigation::{NavigationNotice, NavigationView},
        remotes::{RemoteNotice, RemotesView},
        workspaces::{Activity, ChangeCounts, Checkout, RepositoryView, Workspace},
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let mut view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: true,
            changes: Some(ChangeCounts::default()),
            safety: gitrust_core::workspaces::RepositorySafety::default(),
        }),
        changes: Some(ChangesView::default()),
        navigation: Some(NavigationView {
            notice: Some(NavigationNotice::BranchUpdated),
            ..Default::default()
        }),
        remotes: Some(RemotesView {
            notice: Some(RemoteNotice::Pushed),
            ..Default::default()
        }),
        ..Default::default()
    };
    for (time, failure) in [(0.0, false), (0.1, true)] {
        if failure {
            view.remotes.as_mut().expect("remotes").notice = Some(RemoteNotice::Offline);
        }
        shell.set_repository_view(view.clone());
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, &mut shell, input(time))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = |label| {
            tree.nodes.iter().find_map(|(_, node)| {
                (node.label() == Some(label) || node.value() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        assert!(bounds("Push completed.").is_none());
        assert!(bounds("Branch updated.").is_none());
        let changes = bounds("Changes").expect("Changes tab");
        if failure {
            let remote_error = remotes::notice_text(RemoteNotice::Offline, Language::English);
            assert!(bounds(remote_error).expect("remote error").y0 > changes.y1);
        }
    }
}

#[test]
fn welcome_dispatches_device_sign_in_and_can_return_to_local_work() {
    use gitrust_core::{
        github::Action,
        workspaces::{Activity, RepositoryView},
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let mut view = RepositoryView {
        offer_welcome: true,
        git_available: true,
        activity: Activity::Idle,
        ..RepositoryView::default()
    };
    view.github.client_id = "fixture-client".into();
    shell.set_repository_view(view);
    assert_eq!(shell.screen, Screen::Welcome);
    let _ = render(&ctx, &mut shell, input(0.0));
    let sign_in = history_widget(&ctx, &mut shell, 0.1, "Sign in to GitHub.com");
    history_click(&ctx, &mut shell, sign_in, egui::PointerButton::Primary, 0.2);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Github(Action::SignIn { client_id, reconnect: None })) if client_id == "fixture-client"
    ));
    let skip = history_widget(&ctx, &mut shell, 0.3, "Continue without an account");
    history_click(&ctx, &mut shell, skip, egui::PointerButton::Primary, 0.4);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::DismissWelcome)
    ));
    assert_eq!(shell.screen, Screen::Workspace);
}

#[test]
fn escape_returns_to_workspace_from_github() {
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.screen = Screen::Github;
    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::Escape, Modifiers::NONE)],
            ..input(0.1)
        },
    );
    assert_eq!(shell.screen, Screen::Workspace);
}

#[test]
fn workspace_renders_safety_notices_and_sanitized_issue_detail() {
    use gitrust_core::{
        changes::ChangesView,
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
            WorkspaceIssue,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety {
                has_lfs: true,
                has_submodules: true,
                is_shallow: true,
                skipped_hooks: 2,
            },
        }),
        changes: Some(ChangesView::default()),
        issue: Some(WorkspaceIssue::Security),
        issue_detail: Some("disallowed local config key: core.fsmonitor".into()),
        ..Default::default()
    });
    ctx.enable_accesskit();
    let tree = render(&ctx, &mut shell, input(0.0))
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let labels: Vec<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or(node.value()))
        .collect();
    assert!(
        labels
            .iter()
            .any(|text| text.contains("Git LFS detected: write operations and pushes are disabled")),
        "missing LFS notice: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|text| text.contains("Git submodules detected: submodule entries are read-only.")),
        "missing submodule notice: {labels:?}"
    );
    assert!(
        labels
            .iter()
            .any(|text| text.contains("2 local Git hooks detected and skipped for security.")),
        "missing skipped hooks notice: {labels:?}"
    );
    assert!(
        labels.iter().any(|text| text.contains("core.fsmonitor")),
        "missing sanitized issue detail: {labels:?}"
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise apply and confirmed drop modal flow.
fn stash_dialog_dispatches_apply_pop_and_confirmed_drop() {
    use gitrust_core::{
        navigation::{NavigationCommand, NavigationView, StashEntry},
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let oid = "a".repeat(40);
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        navigation: Some(NavigationView {
            version: 9,
            stashes: Some(
                [StashEntry {
                    id: oid.clone(),
                    subject: "On main: custom work".into(),
                }]
                .into(),
            ),
            ..Default::default()
        }),
        ..Default::default()
    });

    let click_label = |shell: &mut Desktop, label: &str, time: f64| {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| {
                let seen: Vec<_> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
                panic!("missing control {label}; seen={seen:?}")
            });
        #[allow(clippy::cast_possible_truncation)]
        let pos = Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        );
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time + 0.02)
            },
        );
        for (pressed, dt) in [(true, 0.03), (false, 0.04)] {
            let _ = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + dt)
                },
            );
        }
    };

    shell
        .managed
        .as_mut()
        .expect("managed")
        .navigation
        .open_stash_list_for_test();
    click_label(&mut shell, "Apply", 0.1);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent))
            if intent.version == 9
                && matches!(
                    intent.command,
                    NavigationCommand::StashApply { index: 0, ref expected_id } if expected_id == &oid
                )
    ));

    shell
        .managed
        .as_mut()
        .expect("managed")
        .navigation
        .open_stash_list_for_test();
    click_label(&mut shell, "Drop…", 0.3);
    assert!(
        shell.take_repository_action().is_none(),
        "dropping a stash must require confirmation"
    );
    click_label(&mut shell, "Drop stash permanently", 0.5);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent))
            if intent.version == 9
                && matches!(
                    intent.command,
                    NavigationCommand::StashDrop { index: 0, ref expected_id } if expected_id == &oid
                )
    ));
}

#[test]
fn commit_composer_hides_undo_and_restores_supplied_draft() {
    use gitrust_core::{
        changes::{ChangesNotice, ChangesView, LastCommitSummary},
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let head = "b".repeat(40);
    let mut view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: true,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView {
            identity: 1,
            version: 4,
            last_commit: Some(LastCommitSummary {
                id: head.clone(),
                subject: "Oops commit".into(),
                can_undo: true,
                pushed: true,
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    shell.set_repository_view(view.clone());

    let _ = render(&ctx, &mut shell, input(0.0));
    ctx.enable_accesskit();
    let tree = render(&ctx, &mut shell, input(0.1))
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    assert!(!tree.nodes.iter().any(|(_, node)| matches!(
        node.label(),
        Some("Undo" | "Sign off" | "Allow empty commit" | "Push after commit")
    )));

    // Restored message populates the composer fields after refresh.
    let changes = view.changes.as_mut().expect("changes");
    changes.version = 5;
    changes.notice = Some(ChangesNotice::Undone);
    changes.restored_message = Some(std::sync::Arc::new((
        "Oops commit".into(),
        "Detailed body".into(),
    )));
    shell.set_repository_view(view);
    ctx.disable_accesskit();
    ctx.enable_accesskit();
    let tree = render(&ctx, &mut shell, input(0.5))
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let values: Vec<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.value())
        .collect();
    assert!(
        values.contains(&"Oops commit"),
        "missing restored summary: {values:?}"
    );
    assert!(
        values.contains(&"Detailed body"),
        "missing restored body: {values:?}"
    );
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise Trash default and permanent fallback modal states.
fn discard_dialog_uses_trash_by_default_and_offers_permanent_fallback_only_after_failure() {
    use gitrust_core::{
        changes::{
            ChangeKey, ChangePreview, ChangeSide, ChangesCommand, ChangesView, DiscardMode,
            DiscardReview,
        },
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let preview = ChangePreview {
        key: ChangeKey {
            path: "untracked.txt".into(),
            side: ChangeSide::Untracked,
        },
        text: "+hello\n".into(),
        binary: false,
        hunks: Vec::new(),
        metadata: Vec::new(),
        unified: Vec::new(),
        split: std::sync::OnceLock::new(),
        columns: 10,
        partial: gitrust_core::changes::PartialActions::None,
        media: None,
        options: gitrust_core::changes::DiffOptions::default(),
        has_bidi: false,
    };
    let mut view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView {
            identity: 1,
            version: 7,
            discard: Some(std::sync::Arc::new(DiscardReview {
                id: 11,
                files: vec![preview.clone()],
                trash_failed: false,
            })),
            ..Default::default()
        }),
        ..Default::default()
    };
    shell.set_repository_view(view.clone());

    let click_label = |shell: &mut Desktop, label: &str, time: f64| {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing control {label}"));
        #[allow(clippy::cast_possible_truncation)]
        let pos = Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        );
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time + 0.02)
            },
        );
        for (pressed, dt) in [(true, 0.03), (false, 0.04)] {
            let _ = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + dt)
                },
            );
        }
    };

    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = shell.take_repository_action();
    click_label(&mut shell, "Discard and move untracked to Trash", 0.1);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Changes(intent))
            if intent.version == 7
                && matches!(
                    intent.command,
                    ChangesCommand::Discard {
                        id: 11,
                        mode: DiscardMode::Trash
                    }
                )
    ));

    // After Trash failure, modal switches to explicit permanent fallback.
    view.changes.as_mut().expect("changes").discard = Some(std::sync::Arc::new(DiscardReview {
        id: 11,
        files: vec![preview],
        trash_failed: true,
    }));
    shell.set_repository_view(view);
    click_label(&mut shell, "Delete untracked files permanently", 0.3);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Changes(intent))
            if intent.version == 7
                && matches!(
                    intent.command,
                    ChangesCommand::Discard {
                        id: 11,
                        mode: DiscardMode::Permanent
                    }
                )
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise toolbar Pull/Diverged promotion and ForcePushWithLease confirmation.
fn toolbar_promotes_pull_diverged_and_force_push_with_lease_confirmation() {
    use gitrust_core::{
        changes::ChangesView,
        remotes::{Remote, RemoteAction, RemoteNotice, RemotesView},
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let pinned = "c".repeat(40);
    let make_view = |ahead_behind, notice| RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: true,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView::default()),
        remotes: Some(RemotesView {
            version: 14,
            upstream: Some(("origin".into(), "main".into())),
            upstream_oid: Some(pinned.clone()),
            current: Some("main".into()),
            ahead_behind,
            notice,
            entries: [Remote {
                name: "origin".into(),
                fetch: Some("https://github.com/fixture/example.git".into()),
                push: Some("https://github.com/fixture/example.git".into()),
            }]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    let labels = |shell: &mut Desktop, time: f64| -> Vec<String> {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree")
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect()
    };

    // Behind-only promotes Pull origin (↓ 2 commits).
    shell.set_repository_view(make_view(Some((0, 2)), None));
    let seen = labels(&mut shell, 0.0);
    assert!(
        seen.iter()
            .any(|label| label.contains("Pull origin") && label.contains("↓ 2 commits")),
        "missing Pull promotion: {seen:?}"
    );

    // Diverged promotes Pull origin with ↓ 2 ↑ 3 indicator.
    shell.set_repository_view(make_view(Some((3, 2)), Some(RemoteNotice::NonFastForward)));
    let seen = labels(&mut shell, 0.1);
    assert!(
        seen.iter()
            .any(|label| label.contains("Pull origin") && label.contains("↓ 2 ↑ 3")),
        "missing Diverged promotion: {seen:?}"
    );
    assert!(
        seen.iter().any(|label| label == "Force push with lease…"),
        "missing force-push recovery button: {seen:?}"
    );

    assert!(
        seen.iter().any(|label| label == "Pull first…"),
        "missing pull recovery: {seen:?}"
    );

    // Click "Force push with lease…" -> opens confirmation modal, then confirm dispatches OID-pinned ForcePushWithLease.
    let click = |shell: &mut Desktop, target: &str, time: f64| {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(target))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing button {target}"));
        #[allow(clippy::cast_possible_truncation)]
        let pos = Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        );
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time + 0.02)
            },
        );
        for (pressed, dt) in [(true, 0.03), (false, 0.04)] {
            let _ = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + dt)
                },
            );
        }
    };

    let _ = shell.take_repository_action();
    click(&mut shell, "Force push with lease…", 0.2);
    assert!(
        shell.take_repository_action().is_none(),
        "force push must require confirmation modal"
    );
    click(&mut shell, "Force push with lease", 0.4);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Remote(intent))
            if intent.version == 14
                && matches!(
                    intent.action,
                    RemoteAction::ForcePushWithLease {
                        ref remote,
                        ref branch,
                        ref expected_remote_oid,
                        ..
                    } if remote == "origin" && branch == "main" && expected_remote_oid == &pinned
                )
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise conflict banner, marker count badge, Use Theirs, and Open in Editor.
fn guided_conflict_bar_displays_marker_counts_and_dispatches_ours_theirs_and_editor() {
    use gitrust_core::{
        changes::{
            ChangeKey, ChangePreview, ChangeSide, ChangedPath, ChangesCommand, ChangesView,
            ConflictInfo, ConflictKind, ConflictResolution,
        },
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let conflict_key = ChangeKey {
        path: "conflict.txt".into(),
        side: ChangeSide::Conflict,
    };
    let view = RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts {
                conflicted: 1,
                ..Default::default()
            }),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView {
            identity: 1,
            version: 6,
            rows: [ChangedPath {
                key: conflict_key.clone(),
                status: 'U',
                from: None,
                mode_changed: false,
                conflict: Some(ConflictInfo {
                    kind: ConflictKind::Content,
                    markers: Some(2),
                }),
            }]
            .into(),
            preview: Some(std::sync::Arc::new(ChangePreview {
                key: conflict_key,
                text: "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> topic\n".into(),
                binary: false,
                hunks: Vec::new(),
                metadata: Vec::new(),
                unified: Vec::new(),
                split: std::sync::OnceLock::new(),
                columns: 20,
                partial: gitrust_core::changes::PartialActions::None,
                media: None,
                options: gitrust_core::changes::DiffOptions::default(),
                has_bidi: false,
            })),
            ..Default::default()
        }),
        ..Default::default()
    };
    shell.set_repository_view(view);

    let click = |shell: &mut Desktop, target: &str, time: f64| {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(target))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing control {target}"));
        #[allow(clippy::cast_possible_truncation)]
        let pos = Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        );
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time + 0.02)
            },
        );
        for (pressed, dt) in [(true, 0.03), (false, 0.04)] {
            let _ = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + dt)
                },
            );
        }
    };

    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = shell.take_repository_action();
    ctx.disable_accesskit();
    ctx.enable_accesskit();
    let tree = render(&ctx, &mut shell, input(0.05))
        .platform_output
        .accesskit_update
        .expect("accessibility tree");
    let labels: Vec<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().or(node.value()))
        .collect();
    assert!(
        labels
            .iter()
            .any(|text| text.contains("1 conflicted file remaining")),
        "missing conflict banner: {labels:?}"
    );
    assert!(
        labels.iter().any(|text| text.contains("2 conflicts")),
        "missing conflict marker count badge: {labels:?}"
    );

    click(&mut shell, "Use Theirs", 0.1);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Changes(intent))
            if intent.version == 6
                && matches!(
                    intent.command,
                    ChangesCommand::ResolveConflict {
                        ref path,
                        strategy: ConflictResolution::Theirs,
                    } if path == std::path::Path::new("conflict.txt")
                )
    ));

    click(&mut shell, "Open in Editor", 0.3);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Changes(intent))
            if intent.version == 6
                && matches!(
                    intent.command,
                    ChangesCommand::OpenInEditor(ref path) if path == std::path::Path::new("conflict.txt")
                )
    ));
}

#[test]
#[allow(clippy::too_many_lines)] // Exercise on-disk rebase and sequencer recovery banners.
fn on_disk_recovery_banners_offer_continue_skip_and_confirmed_abort() {
    use gitrust_core::{
        changes::ChangesView,
        navigation::{Merge, NavigationCommand, NavigationView, SequencerKind},
        remotes::{RebaseState, RemoteAction, RemotesView},
        workspaces::{
            Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
        },
    };

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();

    let click = |shell: &mut Desktop, target: &str, time: f64| {
        let _ = render(&ctx, shell, input(time));
        ctx.disable_accesskit();
        ctx.enable_accesskit();
        let tree = render(&ctx, shell, input(time + 0.01))
            .platform_output
            .accesskit_update
            .expect("accessibility tree");
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(target))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing button {target}"));
        #[allow(clippy::cast_possible_truncation)]
        let pos = Pos2::new(
            f64::midpoint(bounds.x0, bounds.x1) as f32,
            f64::midpoint(bounds.y0, bounds.y1) as f32,
        );
        let _ = render(
            &ctx,
            shell,
            RawInput {
                events: vec![Event::PointerMoved(pos)],
                ..input(time + 0.02)
            },
        );
        for (pressed, dt) in [(true, 0.03), (false, 0.04)] {
            let _ = render(
                &ctx,
                shell,
                RawInput {
                    events: vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                    ..input(time + dt)
                },
            );
        }
    };

    // 1. Unverified on-disk rebase offers Continue (on-disk), Skip, and confirmed Abort.
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Detached("1234567".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView::default()),
        remotes: Some(RemotesView {
            version: 11,
            rebase: RebaseState::Unverified,
            ..Default::default()
        }),
        ..Default::default()
    });
    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = shell.take_repository_action();
    click(&mut shell, "Continue rebase", 0.1);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Remote(intent))
            if intent.version == 11 && matches!(intent.action, RemoteAction::ContinueRebaseOnDisk)
    ));
    click(&mut shell, "Skip commit", 0.2);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Remote(intent))
            if intent.version == 11 && matches!(intent.action, RemoteAction::SkipRebase)
    ));
    click(&mut shell, "Abort rebase", 0.3);
    assert!(shell.take_repository_action().is_none());
    click(&mut shell, "Confirm rebase abort", 0.5);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Remote(intent))
            if intent.version == 11 && matches!(intent.action, RemoteAction::AbortRebaseConfirmed)
    ));

    // 2. Interrupted cherry-pick offers Continue, Skip, and confirmed Abort.
    shell.set_repository_view(RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts::default()),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView::default()),
        navigation: Some(NavigationView {
            version: 12,
            merge: Merge::Sequencer {
                kind: SequencerKind::CherryPick,
                unresolved: 0,
            },
            ..Default::default()
        }),
        ..Default::default()
    });
    let _ = render(&ctx, &mut shell, input(0.6));
    let _ = shell.take_repository_action();
    click(&mut shell, "Continue", 0.7);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent))
            if intent.version == 12
                && matches!(
                    intent.command,
                    NavigationCommand::ContinueSequencer(SequencerKind::CherryPick)
                )
    ));
}

#[test]
fn history_tag_badge_offers_creation_and_confirms_deletion() {
    use gitrust_core::navigation::{NavigationCommand, Tag};

    let ctx = Context::default();
    let selected = "2".repeat(40);
    let tag = Tag {
        name: (&b"refs/tags/v1"[..]).into(),
        label: "v1".into(),
        object: "a".repeat(40),
    };
    let mut shell = setup_history_menu_fixture(&ctx, &selected);
    let view = shell
        .managed
        .as_mut()
        .expect("managed workspace")
        .view
        .navigation
        .as_mut()
        .expect("history view");
    view.tags = [(selected.clone(), vec![tag.clone()])]
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>()
        .into();

    let row = history_widget(&ctx, &mut shell, 0.1, "Merge · Join topic · Tag: v1");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, row, egui::PointerButton::Secondary, 0.2);
    let _ = shell.take_repository_action();
    let _ = history_widget(&ctx, &mut shell, 0.3, "Create tag…");
    let delete = history_widget(&ctx, &mut shell, 0.4, "Delete tag v1…");
    history_click(&ctx, &mut shell, delete, egui::PointerButton::Primary, 0.5);
    assert!(!matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if matches!(intent.command, NavigationCommand::DeleteTag(_))
    ));
    let _ = render(&ctx, &mut shell, input(0.7));
    let _ = history_widget(&ctx, &mut shell, 0.8, "Cancel");
    let confirm = history_widget(&ctx, &mut shell, 0.9, "Delete local tag");
    history_click(&ctx, &mut shell, confirm, egui::PointerButton::Primary, 1.0);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(intent.command, NavigationCommand::DeleteTag(ref reviewed) if reviewed == &tag)
    ));
}

#[test]
fn history_checkout_detached_dispatches_only_after_confirmation() {
    use gitrust_core::navigation::NavigationCommand;

    let ctx = Context::default();
    let selected = "2".repeat(40);
    let mut shell = setup_history_menu_fixture(&ctx, &selected);
    let row = history_widget(&ctx, &mut shell, 0.1, "Merge · Join topic");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, row, egui::PointerButton::Secondary, 0.2);
    let _ = shell.take_repository_action();
    let checkout = history_widget(&ctx, &mut shell, 0.3, "Check out commit…");
    history_click(
        &ctx,
        &mut shell,
        checkout,
        egui::PointerButton::Primary,
        0.4,
    );
    assert!(!matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if matches!(intent.command, NavigationCommand::CheckoutDetached(_))
    ));
    let _ = render(&ctx, &mut shell, input(0.5));
    let confirm = history_widget(&ctx, &mut shell, 0.6, "Check out detached HEAD");
    history_click(&ctx, &mut shell, confirm, egui::PointerButton::Primary, 0.7);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(&intent.command, NavigationCommand::CheckoutDetached(id) if id == &selected)
    ));
}

#[test]
fn branch_force_delete_is_confirmed_and_dirty_checkout_offers_a_stash() {
    use gitrust_core::navigation::{NavigationCommand, Reference};

    let ctx = Context::default();
    let mut shell = setup_history_menu_fixture(&ctx, &"2".repeat(40));
    let branch = Reference {
        name: (&b"refs/heads/topic"[..]).into(),
        label: "topic".into(),
        commit: "3".repeat(40),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    let view = shell
        .managed
        .as_mut()
        .expect("managed workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation view");
    view.refs = [branch.clone()].into();
    view.worktree_dirty = true;
    shell.open_popup = Some(commands::BRANCH_POPUP);
    let _ = render(&ctx, &mut shell, input(0.1));
    let row = history_widget(&ctx, &mut shell, 0.2, "topic");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, row, egui::PointerButton::Secondary, 0.3);
    let _ = shell.take_repository_action();
    let _ = history_widget(&ctx, &mut shell, 0.4, "Stash & Switch…");
    let force = history_widget(&ctx, &mut shell, 0.5, "Force delete…");
    history_click(&ctx, &mut shell, force, egui::PointerButton::Primary, 0.6);
    assert!(!matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if matches!(intent.command, NavigationCommand::ForceDelete(_))
    ));
    let _ = render(&ctx, &mut shell, input(0.7));
    let _ = history_widget(&ctx, &mut shell, 0.8, "Cancel");
    let confirm = history_widget(&ctx, &mut shell, 0.9, "Force delete branch");
    history_click(&ctx, &mut shell, confirm, egui::PointerButton::Primary, 1.0);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(&intent.command, NavigationCommand::ForceDelete(tip) if tip == &branch)
    ));
}

#[test]
fn remote_tracking_merge_waits_for_and_displays_the_reviewed_preview() {
    use gitrust_core::navigation::{BranchMergePreview, NavigationCommand, Reference};

    let ctx = Context::default();
    let mut shell = setup_history_menu_fixture(&ctx, &"2".repeat(40));
    let head = "1".repeat(40);
    let current = Reference {
        name: (&b"refs/heads/main"[..]).into(),
        label: "main".into(),
        commit: head.clone(),
        upstream: None,
        divergence: None,
        remote: false,
        current: true,
        occupied: true,
    };
    let target = Reference {
        name: (&b"refs/remotes/origin/topic"[..]).into(),
        label: "origin/topic".into(),
        commit: "3".repeat(40),
        remote: true,
        current: false,
        occupied: false,
        ..current.clone()
    };
    let view = shell
        .managed
        .as_mut()
        .expect("workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation");
    view.refs = [current, target.clone()].into();
    shell.open_popup = Some(commands::BRANCH_POPUP);
    let _ = render(&ctx, &mut shell, input(0.1));
    let row = history_widget(&ctx, &mut shell, 0.2, "origin/topic");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, row, egui::PointerButton::Secondary, 0.3);
    let _ = shell.take_repository_action();
    let merge = history_widget(&ctx, &mut shell, 0.4, "Preview and merge…");
    history_click(&ctx, &mut shell, merge, egui::PointerButton::Primary, 0.5);
    let mut requested = shell.take_repository_action();
    if requested.is_none() {
        let _ = render(&ctx, &mut shell, input(0.6));
        requested = shell.take_repository_action();
    }
    assert!(matches!(
        requested,
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(&intent.command, NavigationCommand::PreviewMerge(branch) if branch == &target)
    ));
    let _ = render(&ctx, &mut shell, input(0.7));
    assert_fetch_label(&ctx, &mut shell, 0.8, "Merge reviewed branch", true);
    let view = shell
        .managed
        .as_mut()
        .expect("workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation");
    view.merge_preview = Some(BranchMergePreview {
        head: head.clone(),
        branch: target.clone(),
        clean: false,
        conflicts: vec!["shared.txt".into()],
    });
    ctx.disable_accesskit();
    ctx.enable_accesskit();
    let tree = render(&ctx, &mut shell, input(0.9))
        .platform_output
        .accesskit_update
        .expect("preview tree");
    for label in ["Merge preview found conflicts", "shared.txt"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.value().or(node.label()) == Some(label))
        );
    }
    let confirm = history_widget(&ctx, &mut shell, 1.0, "Merge reviewed branch");
    history_click(&ctx, &mut shell, confirm, egui::PointerButton::Primary, 1.1);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(&intent.command, NavigationCommand::MergeReviewed(id, branch, _)
                if id == &head && branch == &target)
    ));
}

#[test]
fn branch_comparison_lists_both_directions_and_opens_the_selected_tip_patch() {
    use gitrust_core::navigation::{BranchComparison, HistoryFile, NavigationCommand, Reference};

    let ctx = Context::default();
    let mut shell = setup_history_menu_fixture(&ctx, &"2".repeat(40));
    let branch = Reference {
        name: (&b"refs/heads/topic"[..]).into(),
        label: "topic".into(),
        commit: "3".repeat(40),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    let manager = shell.managed.as_mut().expect("workspace");
    let view = manager.view.navigation.as_mut().expect("navigation");
    view.refs = [branch.clone()].into();
    manager
        .navigation
        .open_menu(view, commands::Command::Compare);
    let _ = render(&ctx, &mut shell, input(0.1));
    let topic = history_widget(&ctx, &mut shell, 0.2, "topic");
    history_click(&ctx, &mut shell, topic, egui::PointerButton::Primary, 0.3);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if matches!(&intent.command, NavigationCommand::Compare(tip) if tip == &branch)
    ));

    let view = shell
        .managed
        .as_mut()
        .expect("workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation");
    let revision = view.history[0].revision.clone();
    view.comparison = Some(BranchComparison {
        branch,
        head: "1".repeat(40),
        ahead: 1,
        behind: 1,
        ahead_commits: vec![revision.clone()],
        behind_commits: vec![revision],
        files: vec![HistoryFile {
            path: "new.txt".into(),
            previous: Some("old.txt".into()),
            lines: Some((0, 0)),
        }],
        patch: None,
    });
    let _ = render(&ctx, &mut shell, input(0.4));
    let _ = history_widget(&ctx, &mut shell, 0.5, "Ahead · 1");
    let _ = history_widget(&ctx, &mut shell, 0.6, "Behind · 1");
    let file = history_widget(&ctx, &mut shell, 0.7, "new.txt");
    history_click(&ctx, &mut shell, file, egui::PointerButton::Primary, 0.8);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if matches!(&intent.command,
            NavigationCommand::ComparePatch(path) if path == std::path::Path::new("new.txt"))
    ));
}

#[test]
fn blocked_branch_switch_prompts_with_the_same_reviewed_destination() {
    use gitrust_core::navigation::{NavigationCommand, NavigationNotice, Reference};

    let ctx = Context::default();
    let mut shell = setup_history_menu_fixture(&ctx, &"2".repeat(40));
    let branch = Reference {
        name: (&b"refs/heads/topic"[..]).into(),
        label: "topic".into(),
        commit: "3".repeat(40),
        upstream: None,
        divergence: None,
        remote: false,
        current: false,
        occupied: false,
    };
    let view = shell
        .managed
        .as_mut()
        .expect("workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation");
    view.refs = [branch.clone()].into();
    view.worktree_dirty = true;
    shell.open_popup = Some(commands::BRANCH_POPUP);
    let _ = render(&ctx, &mut shell, input(0.1));
    let row = history_widget(&ctx, &mut shell, 0.2, "topic");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, row, egui::PointerButton::Primary, 0.3);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 17
            && matches!(&intent.command, NavigationCommand::Switch(tip) if tip == &branch)
    ));

    let view = shell
        .managed
        .as_mut()
        .expect("workspace")
        .view
        .navigation
        .as_mut()
        .expect("navigation");
    view.version = 18;
    view.notice = Some(NavigationNotice::SwitchBlocked);
    let _ = render(&ctx, &mut shell, input(0.4));
    let confirm = history_widget(&ctx, &mut shell, 0.5, "Stash & Switch");
    history_click(&ctx, &mut shell, confirm, egui::PointerButton::Primary, 0.6);
    assert!(matches!(
        shell.take_repository_action(),
        Some(RepositoryAction::Navigate(intent)) if intent.version == 18
            && matches!(&intent.command, NavigationCommand::StashAndSwitch(tip) if tip == &branch)
    ));
}

#[test]
fn history_keyboard_moves_between_real_commit_rows() {
    use gitrust_core::navigation::NavigationCommand;
    let ctx = Context::default();
    let first = "2".repeat(40);
    let last = "5".repeat(40);
    let mut shell = setup_history_menu_fixture(&ctx, &first);
    let managed = shell.managed.as_mut().expect("managed");
    let history = &mut managed
        .view
        .navigation
        .as_mut()
        .expect("navigation")
        .history;
    let mut second = history[0].clone();
    second.revision.id.clone_from(&last);
    second.revision.subject = "Older commit".into();
    std::sync::Arc::make_mut(history).push(second);
    let row = history_widget(&ctx, &mut shell, 0.1, "Merge · Join topic");
    history_click(&ctx, &mut shell, row, egui::PointerButton::Primary, 0.2);
    let _ = shell.take_repository_action();
    for (input_key, expected, time) in [
        (Key::End, &last, 0.3),
        (Key::ArrowUp, &first, 0.4),
        (Key::ArrowDown, &last, 0.5),
        (Key::Home, &first, 0.6),
        (Key::Space, &first, 0.7),
        (Key::Enter, &first, 0.8),
    ] {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![key(input_key, Modifiers::NONE)],
                ..input(time)
            },
        );
        let actual = shell.take_repository_action();
        let actual = match actual {
            Some(RepositoryAction::Navigate(intent)) => Some(intent.command),
            _ => None,
        };
        assert!(
            matches!(
                actual, Some(NavigationCommand::Details(ref id, None)) if id == expected
            ),
            "{input_key:?} got {actual:?} focus {:?}",
            ctx.memory(egui::Memory::focused)
        );
    }
}

#[test]
fn changes_context_menu_and_keyboard_operate_on_real_files() {
    use gitrust_core::changes::{ChangeKey, ChangeSide, ChangedPath, ChangesCommand, ChangesView};
    use gitrust_core::workspaces::{
        Activity, ChangeCounts, Checkout, RepositorySafety, RepositoryView, Workspace,
    };
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let rows = ["alpha", "beta"]
        .map(|path| ChangedPath {
            key: ChangeKey {
                path: path.into(),
                side: ChangeSide::Unstaged,
            },
            status: 'M',
            from: None,
            mode_changed: false,
            conflict: None,
        })
        .into();
    shell.set_repository_view(RepositoryView {
        activity: Activity::Idle,
        git_available: true,
        active: Some(Workspace {
            path: "/fixture".into(),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: Some(ChangeCounts {
                unstaged: 2,
                ..ChangeCounts::default()
            }),
            safety: RepositorySafety::default(),
        }),
        changes: Some(ChangesView {
            rows,
            ..ChangesView::default()
        }),
        ..RepositoryView::default()
    });
    let alpha = history_widget(&ctx, &mut shell, 0.1, "Unstaged · alpha");
    let _ = shell.take_repository_action();
    history_click(&ctx, &mut shell, alpha, egui::PointerButton::Secondary, 0.2);
    let _ = history_widget(&ctx, &mut shell, 0.3, "Stage selected");
    let _ = render(
        &ctx,
        &mut shell,
        RawInput {
            events: vec![key(Key::Escape, Modifiers::NONE)],
            ..input(0.4)
        },
    );
    history_click(&ctx, &mut shell, alpha, egui::PointerButton::Primary, 0.5);
    let _ = shell.take_repository_action();
    for (input_key, expected, time) in [
        (Key::End, "beta", 0.6),
        (Key::ArrowUp, "alpha", 0.7),
        (Key::ArrowDown, "beta", 0.8),
        (Key::Home, "alpha", 0.9),
        (Key::Enter, "alpha", 1.0),
    ] {
        let _ = render(
            &ctx,
            &mut shell,
            RawInput {
                events: vec![key(input_key, Modifiers::NONE)],
                ..input(time)
            },
        );
        assert!(
            matches!(
                shell.take_repository_action(),
                Some(RepositoryAction::Changes(intent))
                    if matches!(intent.command, ChangesCommand::Preview(ref k) if k.path == std::path::Path::new(expected))
            ),
            "{input_key:?}"
        );
    }
}

#[test]
fn recent_repository_context_menu_exposes_folder_actions() {
    use gitrust_core::workspaces::{Activity, RecentRepositories, RepositoryView};
    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    shell.set_repository_view(RepositoryView {
        activity: Activity::Idle,
        git_available: true,
        recent: RecentRepositories {
            paths: vec!["/fixture/sample".into()],
            last: None,
        },
        ..RepositoryView::default()
    });
    let _ = render(&ctx, &mut shell, input(0.0));
    let _ = render(&ctx, &mut shell, input(0.05));
    let row = history_widget(&ctx, &mut shell, 0.1, "sample");
    history_click(&ctx, &mut shell, row, egui::PointerButton::Secondary, 0.2);
    let _ = history_widget(&ctx, &mut shell, 0.3, "Copy path");
}

#[test]
#[ignore = "instrumented CPU benchmark; run in release with --ignored --nocapture"]
fn profile_large_workspace_lists() {
    use gitrust_core::{
        changes::{
            ChangeKey, ChangePreview, ChangeSide, DiffOptions, DiscardReview, PartialActions,
        },
        github::Check,
        navigation::{NavigationView, Reference},
    };
    use std::{sync::OnceLock, time::Instant};

    fn sample(label: &str, mut show: impl FnMut(&mut Ui)) {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut times = Vec::with_capacity(100);
        for frame in 0..110 {
            let start = Instant::now();
            let mut output = ctx.run_ui(input(f64::from(frame) / 60.0), |ui| show(ui));
            let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
            output.textures_delta.clear();
            if frame >= 10 {
                times.push(start.elapsed());
            }
        }
        times.sort_unstable();
        eprintln!(
            "{label}: median {:.3} ms; p95 {:.3} ms",
            times[50].as_secs_f64() * 1_000.0,
            times[94].as_secs_f64() * 1_000.0
        );
        assert!(times[94] < Duration::from_millis(5));
    }

    let p = Palette::for_theme(Theme::Dark);
    let l = Language::English;
    let branches = NavigationView {
        refs: (0..1_024)
            .map(|index| Reference {
                name: format!("refs/heads/branch-{index}").into_bytes().into(),
                label: format!("branch-{index}"),
                commit: "1".repeat(40),
                upstream: None,
                divergence: None,
                remote: false,
                current: index == 0,
                occupied: false,
            })
            .collect(),
        ..NavigationView::default()
    };
    let mut navigation = navigation::NavigationUi::default();
    sample("1,024 branches", |ui| {
        navigation.branch_picker(ui, &branches, true, l, p);
    });
    let checks: Vec<_> = (0..512)
        .map(|index| Check {
            name: format!("CI check {index}"),
            state: "completed".into(),
            conclusion: Some("success".into()),
            details: Some("https://example.invalid/check".into()),
        })
        .collect();
    let mut github = github::GithubUi::default();
    sample("512 GitHub checks", |ui| github.check_rows(ui, &checks, l));
    let review = DiscardReview {
        id: 1,
        files: (0..1_024)
            .map(|index| ChangePreview {
                key: ChangeKey {
                    path: format!("file-{index}.rs").into(),
                    side: ChangeSide::Unstaged,
                },
                text: "diff".into(),
                binary: false,
                media: None,
                options: DiffOptions::default(),
                has_bidi: false,
                metadata: Vec::new(),
                unified: Vec::new(),
                split: OnceLock::new(),
                columns: 0,
                partial: PartialActions::None,
                hunks: Vec::new(),
            })
            .collect(),
        trash_failed: false,
    };
    sample("1,024 files in discard review", |ui| {
        changes::discard_files(ui, &review, l, p);
    });
}

#[test]
fn gallery_is_available_only_for_opt_in_diagnostics() {
    let ctx = Context::default();
    let shell = Desktop::new(&ctx, UiOptions::default());
    assert!(!commands::Command::Diagnostics.available(&shell));
    let opted_in = Desktop::new(
        &ctx,
        UiOptions {
            diagnostics: Some(DiagnosticView::Gallery),
            ..UiOptions::default()
        },
    );
    assert!(commands::Command::Diagnostics.available(&opted_in));
}

#[test]
fn brief_local_busy_does_not_flicker_working_bar_but_sustained_work_shows_cancel() {
    use gitrust_core::{
        navigation::NavigationView,
        workspaces::{Activity, Checkout, RepositorySafety, RepositoryView, Workspace},
    };

    fn has_text(shape: &egui::Shape, needle: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.job.text.contains(needle),
            egui::Shape::Vec(shapes) => shapes.iter().any(|child| has_text(child, needle)),
            _ => false,
        }
    }

    let ctx = Context::default();
    let mut shell = Desktop::new(&ctx, UiOptions::default());
    shell.enable_repository_management();
    let make_view = |busy: bool| RepositoryView {
        git_available: true,
        activity: Activity::Idle,
        active: Some(Workspace {
            path: std::path::PathBuf::from("/tmp/repo"),
            checkout: Checkout::Branch("main".into()),
            has_remote: false,
            changes: None,
            safety: RepositorySafety::default(),
        }),
        navigation: Some(NavigationView {
            busy,
            ..NavigationView::default()
        }),
        ..RepositoryView::default()
    };

    shell.set_repository_view(make_view(false));
    let _ = render(&ctx, &mut shell, input(0.0));
    let idle_output = render(&ctx, &mut shell, input(0.1));
    assert!(
        !idle_output
            .shapes
            .iter()
            .any(|shape| has_text(&shape.shape, "Working…"))
    );

    // A brief background refresh (< 250 ms) must not flash the 76px Working… bar.
    shell.set_repository_view(make_view(true));
    let brief_start = render(&ctx, &mut shell, input(1.00));
    assert!(
        !brief_start
            .shapes
            .iter()
            .any(|shape| has_text(&shape.shape, "Working…")),
        "brief busy pulse must not immediately flash Working… bar"
    );
    let brief_mid = render(&ctx, &mut shell, input(1.12));
    assert!(
        !brief_mid
            .shapes
            .iter()
            .any(|shape| has_text(&shape.shape, "Working…")),
        "busy pulse under 250ms must not flash Working… bar"
    );
    shell.set_repository_view(make_view(false));
    let _ = render(&ctx, &mut shell, input(1.18));
    let settled = render(&ctx, &mut shell, input(1.20));
    assert_eq!(
        settled.viewport_output[&ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );

    // Sustained work (>= 250 ms) must display Working… and Cancel.
    shell.set_repository_view(make_view(true));
    let _ = render(&ctx, &mut shell, input(2.00));
    let sustained = render(&ctx, &mut shell, input(2.30));
    assert!(
        sustained
            .shapes
            .iter()
            .any(|shape| has_text(&shape.shape, "Working…")),
        "sustained busy work must display Working… bar"
    );
    assert!(
        sustained
            .shapes
            .iter()
            .any(|shape| has_text(&shape.shape, "Cancel")),
        "sustained busy work must expose Cancel button"
    );
}
