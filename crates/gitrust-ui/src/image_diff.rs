use std::sync::Arc;

use egui::{Color32, ColorImage, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use gitrust_core::changes::{BinaryDiff, DiffImage};

use crate::{components, i18n::Language, theme::Palette};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Mode {
    #[default]
    SideBySide,
    Swipe,
    Onion,
    Difference,
}

#[derive(Default)]
pub(super) struct ImageDiff {
    source: Option<Arc<BinaryDiff>>,
    textures: [Option<TextureHandle>; 3],
    mode: Mode,
    amount: f32,
}

impl std::fmt::Debug for ImageDiff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageDiff")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl ImageDiff {
    pub(super) fn show(&mut self, ui: &mut Ui, media: &Arc<BinaryDiff>, l: Language, p: Palette) {
        if self
            .source
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, media))
        {
            self.textures = std::array::from_fn(|_| None);
            self.source = Some(media.clone());
            self.amount = 0.5;
        }
        ui.horizontal_wrapped(|ui| {
            for (label, size) in [
                (l.local("Before", "Antes"), media.sizes[0]),
                (l.local("After", "Depois"), media.sizes[1]),
            ] {
                if let Some(size) = size {
                    ui.label(format!("{label} · {size} bytes"));
                }
            }
        });
        let [before, after] = media.images.each_ref().map(Option::as_ref);
        if before.is_none() && after.is_none() {
            return;
        }
        if before.is_some() && after.is_some() {
            let mut modes = vec![
                (Mode::SideBySide, "2-up"),
                (Mode::Swipe, l.local("Swipe", "Comparar com divisor")),
                (Mode::Onion, l.local("Onion Skin", "Sobreposição")),
            ];
            if media.difference.is_some() {
                modes.push((Mode::Difference, l.local("Difference", "Diferença")));
            } else if self.mode == Mode::Difference {
                self.mode = Mode::SideBySide;
            }
            components::tabs(ui, &mut self.mode, &modes, p);
        } else {
            self.mode = Mode::SideBySide;
        }
        if matches!(self.mode, Mode::Swipe | Mode::Onion) {
            let label = if self.mode == Mode::Swipe {
                l.local("Divider", "Divisor")
            } else {
                l.local("Overlay opacity", "Opacidade da sobreposição")
            };
            ui.add(egui::Slider::new(&mut self.amount, 0.0..=1.0).text(label));
        }
        let images = [before, after, media.difference.as_ref()];
        for (index, (slot, frame)) in self.textures.iter_mut().zip(images).enumerate() {
            let needed = (self.mode == Mode::Difference) == (index == 2);
            if needed
                && slot.is_none()
                && let Some(frame) = frame
            {
                *slot = Some(ui.ctx().load_texture(
                    "gitrust-diff-image",
                    ColorImage::from_rgba_unmultiplied(frame.size, &frame.rgba),
                    TextureOptions::LINEAR,
                ));
            }
        }
        self.paint(ui, images, p);
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn paint(&self, ui: &mut Ui, images: [Option<&DiffImage>; 3], p: Palette) {
        let dimensions = images.map(|image| {
            image.map_or(Vec2::ZERO, |image| {
                vec2(image.size[0] as f32, image.size[1] as f32)
            })
        });
        let plane = dimensions.iter().copied().fold(Vec2::ZERO, Vec2::max);
        let width = ui.available_width().max(1.0);
        let space = if self.mode == Mode::SideBySide {
            width * 0.5
        } else {
            width
        };
        let scale = (space / plane.x.max(1.0))
            .min(320.0 / plane.y.max(1.0))
            .min(1.0);
        let (canvas, _) =
            ui.allocate_exact_size(vec2(width, (plane.y * scale).max(1.0)), Sense::hover());
        ui.painter().rect_filled(canvas, 3.0, p.elevated);
        let draw = |index: usize, origin, clip, tint| {
            if let Some(texture) = &self.textures[index] {
                ui.painter().with_clip_rect(clip).image(
                    texture.id(),
                    Rect::from_min_size(origin, dimensions[index] * scale),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    tint,
                );
            }
        };
        match self.mode {
            Mode::SideBySide => {
                draw(0, canvas.min, canvas, Color32::WHITE);
                draw(1, canvas.min + vec2(space, 0.0), canvas, Color32::WHITE);
            }
            Mode::Swipe => {
                draw(0, canvas.min, canvas, Color32::WHITE);
                let edge = canvas.left() + plane.x * scale * self.amount;
                let clip = Rect::from_min_max(canvas.min, pos2(edge, canvas.bottom()));
                draw(1, canvas.min, clip, Color32::WHITE);
                ui.painter()
                    .vline(edge, canvas.y_range(), egui::Stroke::new(2.0, p.accent));
            }
            Mode::Onion => {
                draw(0, canvas.min, canvas, Color32::WHITE);
                draw(
                    1,
                    canvas.min,
                    canvas,
                    Color32::from_white_alpha((self.amount * 255.0) as u8),
                );
            }
            Mode::Difference => draw(2, canvas.min, canvas, Color32::WHITE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_all_four_image_comparison_modes_headlessly() {
        let ctx = egui::Context::default();
        let mut view = ImageDiff::default();
        let frame = DiffImage {
            size: [2, 2],
            rgba: [200; 16].into(),
        };
        let media = Arc::new(BinaryDiff {
            sizes: [Some(64), Some(72)],
            images: [Some(frame.clone()), Some(frame.clone())],
            difference: Some(frame),
        });
        let p = Palette::for_theme(egui::Theme::Dark);
        for mode in [Mode::SideBySide, Mode::Swipe, Mode::Onion, Mode::Difference] {
            view.mode = mode;
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                view.show(ui, &media, Language::English, p);
            });
            assert_eq!(view.mode, mode);
            assert_ne!(output.shapes.len(), 0);
            output.textures_delta.clear();
        }
        assert!(view.textures.iter().all(Option::is_some));
    }
}
