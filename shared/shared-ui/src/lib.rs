use egui::{Color32, RichText};

pub const EXPIRY_WINDOW_SIZE: [f32; 2] = [460.0, 132.0];

pub fn startup_error(ui: &mut egui::Ui, heading: &str, message: &str) {
    egui::CentralPanel::default()
        .frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 0 }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::hover());
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(44.0), Color32::from_rgb(220, 65, 65));
                ui.heading(RichText::new(heading).color(Color32::WHITE));
            });
            ui.add_space(12.0);
            ui.label(message);
            ui.add_space(12.0);
            if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
}

pub const BLUE: [Color32; 2] = [Color32::from_rgb(35, 105, 190), Color32::WHITE];
pub const GREEN: [Color32; 2] = [Color32::from_rgb(38, 140, 76), Color32::WHITE];
pub const YELLOW: [Color32; 2] = [Color32::from_rgb(240, 194, 48), Color32::from_rgb(30, 25, 12)];

#[derive(Clone, Copy)]
pub enum Icon { Warning, Debug, Success }

pub fn heading(ui: &mut egui::Ui, title: &str, colors: [Color32; 2], icon: Icon, debug_icon: &mut Option<egui::TextureHandle>) {
    let [background, foreground] = colors;
    egui::Frame::new().fill(background).inner_margin(12).show(ui, |ui| {
        ui.set_min_width(436.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
            let painter = ui.painter();
            let center = rect.center();
            let stroke = egui::Stroke::new(2.0_f32, foreground);
            let point = |x, y| center + egui::vec2(x, y);
            if matches!(icon, Icon::Debug) {
                let icon = debug_icon.get_or_insert_with(|| {
                    let image = image::load_from_memory(include_bytes!("../debug.png"))
                        .expect("bundled NC debug icon is valid").to_rgba8();
                    ui.ctx().load_texture("ss14-debug", egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize], image.as_raw()), egui::TextureOptions::LINEAR)
                });
                painter.image(icon.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else if matches!(icon, Icon::Success) {
                painter.add(egui::Shape::line(vec![point(-10.0, 0.0), point(-3.0, 7.0), point(11.0, -9.0)], stroke));
            } else {
                painter.add(egui::Shape::closed_line(vec![point(0.0, -11.0), point(12.0, 10.0), point(-12.0, 10.0)], stroke));
                painter.line_segment([point(0.0, -4.0), point(0.0, 2.0)], stroke);
                painter.circle_filled(point(0.0, 6.0), 1.2, foreground);
            }
            ui.label(RichText::new(title).size(20.0).strong().color(foreground));
        });
    });
}

pub fn warning(ctx: &egui::Context, id: egui::Id, title: &str, colors: [Color32; 2], icon: Icon,
    debug_icon: &mut Option<egui::TextureHandle>, body: impl FnOnce(&mut egui::Ui)) {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(0);
    egui::Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        heading(ui, title, colors, icon, debug_icon);
        egui::Frame::new().inner_margin(8).show(ui, |ui| {
            ui.set_width(444.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            body(ui);
        });
    });
}
