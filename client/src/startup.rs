use eframe::egui;

pub struct Error(pub nc_webview::StartupError);

impl eframe::App for Error {
	fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
		let (heading, message) = match &self.0 {
			nc_webview::StartupError::ProfileInUse => (
				"Client Already Open",
				"An instance of NC is already open. You'll need to close it to continue.",
			),
			nc_webview::StartupError::Other(message) => ("Couldn't Start NC", message.as_str()),
		};
		egui::CentralPanel::default().frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin { left: 8, right: 8, top: 8, bottom: 0 })).show(ui, |ui| {
			ui.horizontal(|ui| {
				let (rect, _) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::hover());
				ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "×", egui::FontId::proportional(44.0), egui::Color32::from_rgb(220, 65, 65));
				ui.heading(egui::RichText::new(heading).color(egui::Color32::WHITE));
			});
			ui.add_space(12.0);
			ui.label(message);
			ui.add_space(12.0);
			if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
				ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
			}
		});
	}
}
