use std::time::Instant;

use eframe::egui::{self, CursorIcon, PointerButton, Pos2};
use nc_connection::mouse::{self as m, Arg, Interest, NULL, Ref};

use crate::map::{Hit, Target};

pub type Msg = (u16, u32, Ref, Vec<Arg>);

pub fn owns_pointer(response: &egui::Response) -> bool {
	response.is_pointer_button_down_on() || [PointerButton::Primary, PointerButton::Middle, PointerButton::Secondary].into_iter().any(|b| response.clicked_by(b))
}

struct Press {
	button: &'static str,
	control: String,
	from: Option<Target>,
	over: Option<Ref>,
	dragging: bool,
}

#[derive(Default)]
pub struct Mouse {
	over: Option<(Ref, u64, [i32; 2])>,
	press: Option<Press>,
	last_click: Option<(Instant, Pos2)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pointer {
	Builtin(u8),
	Icon(u32),
}

fn pointer((kind, id): (u8, u32), active: u8) -> Option<Pointer> {
	match kind {
		0 => None,
		1 => Some(Pointer::Builtin(active)),
		2 => Some(Pointer::Icon(id)),
		k => Some(Pointer::Builtin(k)),
	}
}

pub fn cursor(builtin: u8) -> CursorIcon {
	match builtin {
		4 => CursorIcon::Copy,
		6 => CursorIcon::Crosshair,
		7 => CursorIcon::PointingHand,
		_ => CursorIcon::Default,
	}
}

fn params(hit: &Hit, mods: egui::Modifiers, button: Option<&str>) -> String {
	let mut p = format!("icon-x={};icon-y={}", hit.icon[0], hit.icon[1]);
	for (on, name) in [(mods.shift, "shift"), (mods.ctrl, "ctrl"), (mods.alt, "alt")] {
		if on {
			p += &format!(";{name}=1");
		}
	}
	if let Some(b) = button {
		p += &format!(";{b}=1;button={b}");
	}
	p + ";screen-loc=" + &hit.screen_loc
}

fn at(target: &Option<Target>) -> Ref {
	target.as_ref().map_or(NULL, |t| t.at)
}

fn loc(target: &Option<Target>) -> Ref {
	target.as_ref().map_or(NULL, |t| t.loc)
}

pub struct Frame<'a> {
	pub hit: Option<Hit>,
	pub input: &'a egui::InputState,
	pub pressed_here: bool,
	pub control: &'a str,
	pub interest: Interest,
	pub right_click: bool,
	pub pointers: &'a dyn Fn(u32) -> [(u8, u32); 3],
	pub client_pointer: (u8, u32),
}

impl Mouse {
	pub fn captured(&self, control: &str) -> bool { self.press.as_ref().is_some_and(|p| p.control == control) }

	pub fn update(&mut self, f: Frame) -> (Vec<Msg>, Option<Pointer>) {
		if self.press.as_ref().is_some_and(|p| p.control != f.control) { return (Vec::new(), None); }
		let mut out = Vec::new();
		let control = f.control.to_owned();
		let mods = f.input.modifiers;
		let target = f.hit.as_ref().and_then(|h| h.target.clone());
		let here = at(&target);
		let flags = target.as_ref().map_or(0, |t| t.flags);
		let msg = |kind, hit: &Option<Hit>, button: Option<&str>| -> Msg {
			let target = hit.as_ref().and_then(|h| h.target.clone());
			let params = hit.as_ref().map_or_else(String::new, |h| params(h, mods, button));
			(kind, m::NO_VERB, at(&target), vec![Arg::Ref(loc(&target)), Arg::Text(control.clone()), Arg::Text(params)])
		};

		let icon = f.hit.as_ref().map_or([0; 2], |h| h.icon);
		let was = self.over;
		let cares = |flags: u64| f.interest.over() || flags & 0x800 != 0;
		if was.map(|o| o.0) != Some(here) && f.hit.is_some() {
			if cares(flags) || was.is_some_and(|o| cares(o.1)) {
				out.push(msg(m::OVER, &f.hit, None));
			}
			self.over = Some((here, flags, icon));
		} else if f.hit.is_some() && was.is_some_and(|o| o.2 != icon) {
			if f.interest.moves() || flags & 0x80000 != 0 {
				out.push(msg(m::OVER, &f.hit, None));
			}
			self.over = Some((here, flags, icon));
		} else if f.hit.is_none() && was.is_some() {
			if was.is_some_and(|o| cares(o.1)) {
				out.push((m::OVER, m::NO_VERB, NULL, vec![Arg::Ref(NULL), Arg::Ref(NULL), Arg::Text(String::new())]));
			}
			self.over = None;
		}

		let buttons = [(PointerButton::Primary, "left"), (PointerButton::Middle, "middle"), (PointerButton::Secondary, "right")];
		for (button, name) in buttons {
			if name == "right" && !(f.right_click || !f.interest.popup_menus()) {
				continue;
			}
			if f.pressed_here && f.input.pointer.button_pressed(button) && self.press.is_none() {
				let pos = f.input.pointer.interact_pos().unwrap_or_default();
				let double = self.last_click.is_some_and(|(t, p)| t.elapsed().as_secs_f32() <= 0.5 && (p - pos).length() < 2.0);
				self.last_click = if double { None } else { Some((Instant::now(), pos)) };
				if f.interest.down() {
					out.push(msg(m::DOWN, &f.hit, Some(name)));
				}
				if double && f.interest.double {
					out.push(msg(m::DOUBLE, &f.hit, Some(name)));
				}
				self.press = Some(Press { button: name, control: control.clone(), from: target.clone(), over: Some(here), dragging: false });
			}
		}

		if let Some(press) = &mut self.press {
			let held = buttons.iter().any(|(b, n)| *n == press.button && f.input.pointer.button_down(*b));
			let drags = f.interest.drags() && press.from.is_some();
			if held {
				if drags && press.over != Some(here) {
					press.dragging = true;
					press.over = Some(here);
				}
				if press.dragging && f.input.pointer.delta() != egui::Vec2::ZERO {
					out.push(drop_msg(m::DRAG, press, &target, &control, f.hit.as_ref().map_or_else(String::new, |h| params(h, mods, Some(press.button)))));
				}
			} else {
				let press = self.press.take().expect("held above");
				if f.interest.up() {
					out.push(msg(m::UP, &f.hit, Some(press.button)));
				}
				if press.dragging {
					let params = f.hit.as_ref().map_or_else(String::new, |h| params(h, mods, Some(press.button)));
					out.push(drop_msg(m::DROP, &press, &target, &control, params));
				} else if f.hit.is_some() {
					out.push(msg(m::CLICK, &f.hit, Some(press.button)));
				}
			}
		}

		let wheel: f32 = f.input.events.iter().map(|e| if let egui::Event::MouseWheel { delta, .. } = e { delta.y } else { 0.0 }).sum();
		if wheel != 0.0 && f.hit.is_some() && (f.interest.wheel() || flags & 0x100000 != 0) {
			let params = f.hit.as_ref().map_or_else(String::new, |h| params(h, mods, None));
			let delta = if wheel > 0.0 { 120.0 } else { -120.0 };
			out.push((m::PROC, m::WHEEL, NULL, vec![
				Arg::Ref(here),
				Arg::Num(0.0),
				Arg::Num(delta),
				Arg::Text("map".into()),
				Arg::Text(control.clone()),
				Arg::Text(params),
			]));
		}

		(out, self.pointer(&target, &f))
	}

	fn pointer(&self, target: &Option<Target>, f: &Frame) -> Option<Pointer> {
		if let Some(press) = self.press.as_ref().filter(|p| p.dragging)
			&& let Some(from) = &press.from
		{
			let own = (f.pointers)(from.pick.app);
			let drop = target.as_ref().is_some_and(|t| t.flags & 0x100 != 0);
			let chosen = if drop { pointer(own[2], 4).or(pointer(own[1], 3)) } else { pointer(own[1], 3) };
			if chosen.is_some() {
				return chosen;
			}
		}
		if f.hit.as_ref().is_some_and(|h| h.href.is_some()) { return Some(Pointer::Builtin(7)); }
		target.as_ref().and_then(|t| pointer((f.pointers)(t.pick.app)[0], 6)).or_else(|| pointer(f.client_pointer, 6))
	}
}

fn drop_msg(verb: u32, press: &Press, over: &Option<Target>, control: &str, params: String) -> Msg {
	(m::PROC, verb, NULL, vec![
		Arg::Ref(at(&press.from)),
		Arg::Ref(at(over)),
		Arg::Ref(loc(&press.from)),
		Arg::Ref(loc(over)),
		Arg::Text(control.into()),
		Arg::Text(control.into()),
		Arg::Text(params),
	])
}
