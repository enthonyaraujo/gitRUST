use egui::{Context, Response, Ui};
use gitrust_core::{remotes::RemoteNotice, workspaces::RepositoryAction};
use std::time::Duration;

use super::ManagerUi;
use crate::{
    components::{self as c, Icon},
    i18n::{Language, Text},
    theme::Palette,
};

#[derive(Debug, Default)]
pub(super) enum FetchState {
    #[default]
    Idle,
    Fetching {
        started: f64,
    },
    Error,
}

impl ManagerUi {
    pub(super) fn start_fetch(&mut self, ctx: &Context) -> bool {
        let Some(intent) = self.fetch_intent() else {
            return false;
        };
        self.fetch = FetchState::Fetching {
            started: ctx.input(|input| input.time),
        };
        self.send(RepositoryAction::Remote(intent));
        ctx.request_repaint();
        true
    }

    pub(super) fn settle_fetch(&mut self, ctx: &Context) {
        if let FetchState::Fetching { started } = self.fetch
            && ctx.input(|input| input.time) - started >= 0.4
            && self.idle()
            && !self.view.github.busy
        {
            self.fetch = match self.view.remotes.as_ref().and_then(|view| view.notice) {
                None | Some(RemoteNotice::Fetched) => FetchState::Idle,
                Some(_) => FetchState::Error,
            };
        }
    }

    pub(super) fn fetch_button(
        &mut self,
        ui: &mut Ui,
        width: f32,
        l: Language,
        p: Palette,
    ) -> Option<Response> {
        let remote = self.fetch_target()?;
        let (icon, title, detail) = match self.fetch {
            FetchState::Fetching { started } => {
                let elapsed = ui.input(|input| input.time) - started;
                let (icon, delay) = fetch_animation(elapsed, self.reduce_motion);
                if delay != Duration::MAX {
                    ui.ctx().request_repaint_after(delay);
                }
                (
                    icon,
                    format!("{} {}", l.local("Fetching", "Buscando"), remote.name),
                    l.local("Hang on…", "Aguarde…").to_owned(),
                )
            }
            FetchState::Idle | FetchState::Error => {
                let detail = if remote.fetch.is_none() {
                    l.local("Fetch unavailable", "Busca indisponível")
                        .to_owned()
                } else {
                    self.view
                        .remotes
                        .as_ref()
                        .and_then(|view| {
                            view.last_fetch
                                .iter()
                                .find(|(name, _)| name == &remote.name)
                        })
                        .map_or_else(
                            || {
                                l.local("Last fetch: never", "Última busca: nunca")
                                    .to_owned()
                            },
                            |(_, time)| super::remotes::last_fetch_text(ui.ctx(), *time, l),
                        )
                };
                (
                    Icon::Sync,
                    format!("{} {}", l.text(Text::Fetch), remote.name),
                    detail,
                )
            }
        };
        let response = c::context_button(ui, width, icon, &title, &detail, self.can_fetch(), p);
        if response.clicked() {
            self.start_fetch(ui.ctx());
        }
        Some(response)
    }
}

fn fetch_animation(elapsed: f64, reduce_motion: bool) -> (Icon, Duration) {
    if reduce_motion {
        let delay = if elapsed < 0.4 {
            Duration::from_secs_f64(0.4 - elapsed.max(0.0))
        } else {
            Duration::MAX
        };
        return (Icon::Sync, delay);
    }
    let speed = 30.0;
    let fraction = (elapsed.rem_euclid(1.0) * speed).floor() / speed;
    #[allow(clippy::cast_possible_truncation)]
    let angle = (fraction * std::f64::consts::TAU) as f32;
    (
        Icon::SyncRotating(angle),
        Duration::from_secs_f64(1.0 / speed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_animation_caps_repaints_and_respects_reduced_motion() {
        let (icon, delay) = fetch_animation(0.1, false);
        assert!(matches!(icon, Icon::SyncRotating(_)));
        assert_eq!(delay, Duration::from_secs_f64(1.0 / 30.0));
        let (icon, delay) = fetch_animation(0.6, true);
        assert!(matches!(icon, Icon::Sync));
        assert_eq!(delay, Duration::MAX);
    }
}
