use egui::{Align2, Id, RichText, Ui};
use gitrust_core::{changes::ChangesNotice, remotes::RemoteNotice, workspaces::RepositoryView};

use crate::{components as c, i18n::Language, theme::Palette};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Message {
    Committed,
    Undone,
    Pushed,
    Fetched,
}

#[derive(Debug, Default)]
pub(super) struct Toast {
    pending: Option<Message>,
    visible: Option<(Message, f64)>,
}

impl Toast {
    pub(super) fn observe(&mut self, before: &RepositoryView, after: &RepositoryView) {
        let active =
            |view: &RepositoryView| view.active.as_ref().map(|workspace| workspace.path.clone());
        if active(before) != active(after) {
            *self = Self::default();
            return;
        }
        let changes =
            |view: &RepositoryView| view.changes.as_ref().and_then(|changes| changes.notice);
        let remotes =
            |view: &RepositoryView| view.remotes.as_ref().and_then(|remotes| remotes.notice);
        let message = if changes(before) != changes(after) {
            match changes(after) {
                Some(ChangesNotice::Committed) => Some(Message::Committed),
                Some(ChangesNotice::Undone) => Some(Message::Undone),
                _ => None,
            }
        } else if remotes(before) != remotes(after) {
            match remotes(after) {
                Some(RemoteNotice::Pushed) => Some(Message::Pushed),
                Some(RemoteNotice::Fetched) => Some(Message::Fetched),
                _ => None,
            }
        } else {
            None
        };
        if message.is_some() {
            self.pending = message;
        }
    }

    pub(super) fn show(&mut self, ui: &Ui, l: Language, p: Palette) {
        let now = ui.input(|input| input.time);
        if let Some(message) = self.pending.take() {
            self.visible = Some((message, now + 3.0));
        }
        let Some((message, deadline)) = self.visible else {
            return;
        };
        if now >= deadline {
            self.visible = None;
            return;
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(deadline - now));
        let label = match message {
            Message::Committed => l.local("Commit created", "Commit criado"),
            Message::Undone => l.local("Last commit undone", "Último commit desfeito"),
            Message::Pushed => l.local("Changes pushed", "Alterações enviadas"),
            Message::Fetched => l.local("Fetch complete", "Busca de remotos concluída"),
        };
        egui::Area::new(Id::unique("workspace-toast"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                c::panel(p.surface, 10).show(ui, |ui| {
                    ui.label(RichText::new(label).color(p.success));
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_expires_without_scheduling_idle_repaints() {
        let ctx = egui::Context::default();
        let mut toast = Toast {
            pending: Some(Message::Committed),
            ..Toast::default()
        };
        for time in [1.0, 2.0, 4.01, 4.1, 4.5] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..egui::RawInput::default()
                },
                |ui| {
                    toast.show(ui, Language::English, Palette::for_theme(egui::Theme::Dark));
                },
            );
            output.textures_delta.clear();
            if time > 4.4 {
                assert_eq!(
                    output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
                    std::time::Duration::MAX
                );
            }
        }
        assert!(toast.visible.is_none());
    }
}
