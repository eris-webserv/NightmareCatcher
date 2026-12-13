use eframe::egui;

pub struct Error(pub &'static str, pub String);

impl From<nc_webview::StartupError> for Error {
	fn from(error: nc_webview::StartupError) -> Self {
		match error {
			nc_webview::StartupError::ProfileInUse => Self(
				"Client Already Open",
				"An instance of NC is already open. You'll need to close it to continue.".into(),
			),
			nc_webview::StartupError::Other(message) => Self("Couldn't Start NC", message),
		}
	}
}

impl eframe::App for Error {
	fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
		byold_ui::startup_error(ui, self.0, &self.1);
	}
}
