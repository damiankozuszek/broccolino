//! A window with one message, for programs that have nothing else to show.
use super::*;
use crate::i18n::tr;

pub struct Notice(pub String);

impl View for Notice {
    fn title(&self) -> String {
        "Broccolino".into()
    }

    fn size(&self) -> Size {
        Size { width: 440.0, height: None }
    }

    fn ui(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(64.0), egui::Sense::hover());
            theme::picture(ui, &crate::broccoli::icon(64), r);
            ui.add_space(8.0);
            ui.vertical(|ui| ui.label(&self.0));
        });
        ui.add_space(8.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if theme::button(ui, &tr("Close"), theme::Kind::Main, true) {
                close(ui);
            }
        });
        close_on_esc(ui);
    }
}
