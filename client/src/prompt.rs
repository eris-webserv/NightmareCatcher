use eframe::egui;
use nc_connection::{
	Alert, Answer, Ask,
	input::{COLOR, FILES, MESSAGE, NULL_OK, NUM, PASSWORD, SERVER_LIST, TEXT},
	mouse::NULL,
};

pub enum Kind {
	Alert(Vec<String>),
	Input(u32, Option<Vec<(String, Option<(u8, u32)>)>>),
}

pub struct Prompt {
	pub id: u32,
	title: String,
	message: String,
	pub kind: Kind,
	value: String,
	search: String,
	pub resolving: bool,
	focused: bool,
	as_text: bool,
}

pub enum Reply {
	Alert(u32, String),
	Text(u32, String),
	Num(u32, f32),
	Ref(u32, (u8, u32)),
	Pick(u32, String),
	File(u32, std::path::PathBuf),
}

pub const LOCAL: u32 = 0x8000_0000;

impl Reply {
	pub fn id(&self) -> u32 {
		match self {
			Self::Alert(id, _) | Self::Text(id, _) | Self::Num(id, _) | Self::Ref(id, _) | Self::Pick(id, _) | Self::File(id, _) => *id,
		}
	}
}

impl Prompt {
	pub fn alert(alert: Alert) -> Self {
		Self::new(alert.id, alert.title, alert.message, Kind::Alert(alert.buttons), String::new())
	}

	pub fn input(ask: Ask) -> (Self, u8, u8) {
		(Self::new(ask.id, ask.title, ask.message, Kind::Input(ask.bits, None), ask.value), ask.place, ask.range)
	}

	pub fn argument(id: u32, verb: &str, bits: u32, choices: Option<Vec<(String, Option<(u8, u32)>)>>) -> Self {
		Self::new(id, verb.to_owned(), String::new(), Kind::Input(bits | NULL_OK, choices), String::new())
	}

	fn new(id: u32, title: String, message: String, kind: Kind, value: String) -> Self {
		Self { id, title, message, kind, value, search: String::new(), resolving: false, focused: false, as_text: false }
	}

	pub fn wants_list(place: u8) -> bool {
		place == SERVER_LIST
	}

	pub fn ui(&mut self, ctx: &egui::Context) -> Option<Reply> {
		let id = egui::Id::unique(("prompt", self.id, matches!(self.kind, Kind::Input(..))));
		let tall = matches!(&self.kind, Kind::Input(bits, choices) if choices.is_some() || bits & MESSAGE != 0);
		let title = if self.title.is_empty() { "Input" } else { &self.title };
		let builder = egui::ViewportBuilder::default().with_title(title).with_inner_size([360.0, if tall { 360.0 } else { 160.0 }]).with_resizable(true);
		ctx.show_viewport_immediate(egui::ViewportId(id), builder, |ctx, _| {
			let mut ui = egui::Ui::new(ctx.clone(), id.with("contents"), egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(ctx.input(|i| i.viewport_rect())));
			let mut out = None;
			egui::CentralPanel::default().show(&mut ui, |ui| {
				ui.set_width(300.0);
				ui.label(&self.message);
				ui.add_space(10.0);
				out = match &self.kind {
					Kind::Alert(buttons) => ui.horizontal(|ui| buttons.iter().find(|b| ui.button(*b).clicked()).map(|b| Reply::Alert(self.id, b.clone()))).inner,
					Kind::Input(..) => self.field(ui),
				};
				let height = (ui.cursor().top() - ui.max_rect().top() + 16.0).ceil().max(70.0);
				let desired = egui::vec2(360.0, height);
				if (ctx.input(|i| i.viewport_rect().size()) - desired).length() > 1.0 {
					ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(desired));
				}
			});
			let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
			if escape || ctx.input(|i| i.viewport().close_requested()) {
				match self.dismissed() {
					Some(reply) => out = out.or(Some(reply)),
					None => ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose),
				}
			}
			out
		})
	}

	fn dismissed(&self) -> Option<Reply> {
		match &self.kind {
			Kind::Alert(buttons) => Some(Reply::Alert(self.id, buttons.first().cloned().unwrap_or_default())),
			Kind::Input(bits, _) if bits & NULL_OK != 0 => Some(Reply::Ref(self.id, NULL)),
			Kind::Input(..) => None,
		}
	}

	fn field(&mut self, ui: &mut egui::Ui) -> Option<Reply> {
		let Kind::Input(bits, choices) = &self.kind else { return None };
		let (bits, id) = (*bits, self.id);
		let focus = !std::mem::replace(&mut self.focused, true);
		let mixed = bits & (NUM | TEXT) == NUM | TEXT && choices.is_none();
		if mixed {
			ui.horizontal(|ui| {
				ui.selectable_value(&mut self.as_text, false, "Number");
				ui.selectable_value(&mut self.as_text, true, "Text");
			});
		}
		let message = bits & MESSAGE != 0;
		let mut ok = false;
		ui.add_enabled_ui(!self.resolving, |ui| match choices {
			Some(list) => {
				let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(f32::INFINITY));
				if focus {
					search.request_focus();
				}
				let needle = self.search.to_lowercase();
				let shown: Vec<&String> = list.iter().map(|(n, _)| n).filter(|n| n.to_lowercase().contains(&needle)).collect();
				egui::ScrollArea::vertical().max_height(220.0).show_rows(ui, 22.0, shown.len(), |ui, rows| {
					for name in &shown[rows] {
						let row = ui.selectable_label(&self.value == *name, name.as_str());
						if row.clicked() {
							self.value.clone_from(name);
						}
						ok |= row.double_clicked();
					}
				});
				if shown.is_empty() {
					ui.label("No matching entries");
				}
			}
			None if bits & FILES != 0 && bits & TEXT == 0 => {
				let field = ui.add(egui::TextEdit::singleline(&mut self.value).hint_text("Path to a file, or drop one here").desired_width(f32::INFINITY));
				if focus {
					field.request_focus();
				}
				if let Some(path) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
					self.value = path.display().to_string();
				}
			}
			None if bits & COLOR != 0 => {
				let [r, g, b] = parse_hex(&self.value).unwrap_or([0, 0, 0]);
				let mut color = egui::Color32::from_rgb(r, g, b);
				ui.spacing_mut().slider_width = 275.0;
				if egui::color_picker::color_picker_color32(ui, &mut color, egui::color_picker::Alpha::Opaque) {
					self.value = format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
				}
				ui.add(egui::TextEdit::singleline(&mut self.value).desired_width(180.0));
			}
			None => {
				let edit = if message { egui::TextEdit::multiline(&mut self.value).desired_rows(8) } else { egui::TextEdit::singleline(&mut self.value).password(bits & PASSWORD != 0) };
				let field = ui.add(edit.desired_width(f32::INFINITY));
				if focus {
					field.request_focus();
				}
			}
		});
		let mut cancel = false;
		ui.add_space(4.0);
		ui.add_enabled_ui(!self.resolving, |ui| {
			ui.horizontal(|ui| {
				ok |= ui.button("OK").clicked();
				cancel = bits & NULL_OK != 0 && ui.button("Cancel").clicked();
			});
		});
		ok |= ui.input(|i| i.key_pressed(egui::Key::Enter) && (!message || i.modifiers.ctrl));
		if self.resolving {
			return None;
		}
		if cancel {
			return Some(Reply::Ref(id, NULL));
		}
		if !ok {
			return None;
		}
		let number = bits & NUM != 0 && (bits & TEXT == 0 || !self.as_text);
		match choices {
			Some(list) => list.iter().find(|(n, _)| *n == self.value).map(|(n, at)| match at {
				Some(at) => Reply::Ref(id, *at),
				None => Reply::Pick(id, n.clone()),
			}),
			None if number => self.value.trim().parse().ok().filter(|n: &f32| n.is_finite()).map(|n| Reply::Num(id, n)),
			None if bits & FILES != 0 && bits & TEXT == 0 => {
				let path = std::path::PathBuf::from(self.value.trim());
				path.is_file().then_some(Reply::File(id, path))
			}
			None => Some(Reply::Text(id, if message { self.value.replace('\n', "\\n") } else { self.value.clone() })),
		}
	}
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
	let h = s.strip_prefix('#')?;
	(h.len() == 6).then(|| std::array::from_fn(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap_or(0)))
}

pub fn answer(reply: &Reply) -> Option<Answer> {
	Some(match reply {
		Reply::Alert(_, button) => Answer::Alert(button.clone()),
		Reply::Text(_, text) => Answer::Text(text.clone()),
		Reply::Num(_, n) => Answer::Num(*n),
		Reply::Ref(_, at) => Answer::Ref(*at),
		Reply::Pick(_, name) => Answer::Pick(name.clone()),
		Reply::File(..) => return None,
	})
}
