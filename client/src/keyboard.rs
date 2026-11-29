use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use eframe::egui::{Event, InputState, Key, Modifiers};

const LETTERS: [u16; 26] = [
	0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
];

fn table(key: Key) -> Option<(&'static str, i32, u16)> {
	use Key::*;
	Some(match key {
		ArrowUp => ("North", 38, 0xE048),
		ArrowDown => ("South", 40, 0xE050),
		ArrowLeft => ("West", 37, 0xE04B),
		ArrowRight => ("East", 39, 0xE04D),
		PageUp => ("Northeast", 33, 0xE049),
		PageDown => ("Southeast", 34, 0xE051),
		Home => ("Northwest", 36, 0xE047),
		End => ("Southwest", 35, 0xE04F),
		Insert => ("Insert", 45, 0xE052),
		Delete => ("Delete", 46, 0xE053),
		Backspace => ("Back", 8, 0x0E),
		Enter => ("Return", 13, 0x1C),
		Escape => ("Escape", 27, 0x01),
		Tab => ("Tab", 9, 0x0F),
		Space => ("Space", 32, 0x39),
		Backtick => ("`", 192, 0x29),
		Minus => ("-", 189, 0x0C),
		Equals => ("=", 187, 0x0D),
		Plus => ("Add", 187, 0x4E),
		OpenBracket | OpenCurlyBracket => ("[", 219, 0x1A),
		CloseBracket | CloseCurlyBracket => ("]", 221, 0x1B),
		Backslash | Pipe => ("\\", 220, 0x2B),
		Semicolon | Colon => (";", 186, 0x27),
		Quote => ("'", 222, 0x28),
		Comma => (",", 188, 0x33),
		Period => (".", 190, 0x34),
		Slash | Questionmark => ("/", 191, 0x35),
		Exclamationmark => ("1", 49, 0x02),
		IntlBackslash => ("IntlBackslash", 226, 0x56),
		ShiftLeft => ("Shift", 16, 0x2A),
		ShiftRight => ("Shift", 16, 0x36),
		ControlLeft => ("Ctrl", 17, 0x1D),
		ControlRight => ("Ctrl", 17, 0xE01D),
		AltLeft => ("Alt", 18, 0x38),
		AltRight => ("Alt", 18, 0xE038),
		SuperLeft => ("SuperLeft", 91, 0xE05B),
		SuperRight => ("SuperRight", 92, 0xE05C),
		Menu => ("Menu", 93, 0xE05D),
		CapsLock => ("CapsLock", 20, 0x3A),
		NumLock => ("NumLock", 144, 0x45),
		ScrollLock => ("ScrollLock", 145, 0x46),
		PrintScreen => ("PrintScreen", 44, 0xE037),
		Pause => ("Pause", 19, 0),
		_ => {
			let name = key.name();
			return match name.as_bytes() {
				&[c @ b'A'..=b'Z'] => Some((name, i32::from(c), LETTERS[usize::from(c - b'A')])),
				&[c @ b'0'..=b'9'] => Some((name, i32::from(c), if c == b'0' { 0x0B } else { u16::from(c - b'0') + 1 })),
				_ => {
					let n = name.strip_prefix('F')?.parse::<u16>().ok().filter(|n| (1..=24).contains(n))?;
					Some((name, 111 + i32::from(n), match n { 1..=10 => 0x3A + n, 11 => 0x57, 12 => 0x58, _ => 0 }))
				}
			};
		}
	})
}

// what a focused input control is doing, as far as its keys are concerned
pub struct Typing {
	pub text: bool,
	pub passive: bool,
}

fn char_key(name: &str) -> bool {
	name.chars().count() <= 1
}

// DreamSeeker's key handler: an input keeps the keys it types and edits with, macros get the rest
pub fn passes(name: &str, mods: Modifiers, typing: &Typing) -> bool {
	let editing = matches!(name, "Northeast" | "Southeast" | "Southwest" | "Northwest" | "West" | "North" | "East" | "South" | "Insert" | "Delete" | "C" | "V" | "X" | "Z");
	let erasing = matches!(name, "Back" | "Return" | "Space" | "Delete");
	!(typing.passive || mods.ctrl && editing || typing.text && erasing) && (!char_key(name) || mods.ctrl || mods.alt)
}

pub fn key_name(key: Key) -> String {
	table(key).map_or_else(|| format!("{key:?}"), |(name, ..)| name.into())
}

pub fn key_code(key: Key, physical: Option<Key>) -> Option<i32> {
	if physical == Some(Key::Plus) {
		return Some(107);
	}
	table(key).map(|(_, code, _)| code)
}

pub fn native_code(physical: Key) -> i32 {
	let Some((_, _, scan)) = table(physical) else { return 0 };
	let extended = scan >> 8 == 0xE0;
	if cfg!(windows) {
		1 | i32::from(scan & 0xFF) << 16 | i32::from(extended) << 24
	} else if cfg!(target_os = "linux") {
		let evdev = match scan {
			0xE048 => 103,
			0xE04B => 105,
			0xE04D => 106,
			0xE050 => 108,
			0xE047 => 102,
			0xE04F => 107,
			0xE049 => 104,
			0xE051 => 109,
			0xE052 => 110,
			0xE053 => 111,
			0xE01D => 97,
			0xE038 => 100,
			0xE037 => 99,
			0xE05B => 125,
			0xE05C => 126,
			0xE05D => 127,
			0 => return 0,
			scan => i32::from(scan),
		};
		evdev + 8
	} else {
		0
	}
}

struct Held {
	key: Option<Key>,
	release: Vec<String>,
	repeat: Vec<String>,
	at: Instant,
}

pub type Lookup<'a> = &'a dyn Fn(&str, Modifiers, &str) -> Vec<String>;

#[derive(Default)]
pub struct Keyboard {
	held: BTreeMap<String, Held>,
	rep: Option<(String, Instant)>,
	ticks: [u32; 2],
}

impl Keyboard {
	fn press(&mut self, lookup: Lookup, name: &str, key: Option<Key>, mods: Modifiers, out: &mut Vec<String>) {
		if self.held.contains_key(name) {
			return;
		}
		let release = lookup(name, mods, "+UP");
		let repeat = lookup(name, mods, "+REP");
		let down = lookup(name, mods, "");
		out.extend(if down.is_empty() { repeat.clone() } else { down });
		let at = Instant::now();
		if !repeat.is_empty() {
			self.rep = Some((name.into(), at + Duration::from_millis(u64::from(self.ticks[0])).mul_f32(1.75)));
		}
		self.held.insert(name.into(), Held { key, release, repeat, at });
	}

	fn release(&mut self, name: &str, out: &mut Vec<String>) {
		let Some(held) = self.held.remove(name) else { return };
		out.extend(held.release);
		if let Some((_, next)) = self.rep.take_if(|(rep, _)| rep == name) {
			let back = self.held.iter().filter(|(_, h)| !h.repeat.is_empty()).max_by_key(|(_, h)| h.at);
			self.rep = back.map(|(name, _)| (name.clone(), next));
		}
	}

	pub fn release_all(&mut self) -> Vec<String> {
		self.rep = None;
		std::mem::take(&mut self.held).into_values().flat_map(|held| held.release).collect()
	}

	pub fn repeating(&self) -> Option<Instant> {
		self.rep.as_ref().map(|(_, next)| *next)
	}

	fn repeat(&mut self, out: &mut Vec<String>) {
		let now = Instant::now();
		let Some((name, next)) = self.rep.as_mut().filter(|(_, next)| now >= *next) else { return };
		let tick = [self.ticks[0], self.ticks[1], 100].into_iter().filter(|&t| t > 0).min().unwrap_or(100);
		let tick = Duration::from_millis(u64::from(tick));
		*next = if now - *next < tick { *next + tick } else { now + tick };
		out.extend(self.held.get(name.as_str()).map(|held| held.repeat.clone()).unwrap_or_default());
	}

	pub fn holds(&self, name: &str) -> bool {
		self.held.contains_key(name)
	}

	pub fn release_typed(&mut self) -> Vec<String> {
		let mut out = Vec::new();
		let typed: Vec<String> = self.held.keys().filter(|name| char_key(name)).cloned().collect();
		for name in typed {
			self.release(&name, &mut out);
		}
		out
	}

	pub fn update(&mut self, events: &[Event], input: &InputState, lookup: Lookup, ticks: [u32; 2]) -> Vec<String> {
		self.ticks = ticks;
		let mut out = Vec::new();
		for event in events {
			let clipboard = match event {
				Event::Cut => Some(Key::X),
				Event::Copy => Some(Key::C),
				Event::Paste(_) => Some(Key::V),
				_ => None,
			};
			if let Some(key) = clipboard {
				self.press(lookup, &key_name(key), None, input.modifiers, &mut out);
			}
			if let Event::Key { key, physical_key, pressed, repeat, modifiers } = event {
				if matches!(key, Key::SuperLeft | Key::SuperRight) {
					continue;
				}
				let name = key_name(physical_key.unwrap_or(*key));
				match (pressed, repeat) {
					(true, true) => {}
					(true, false) => self.press(lookup, &name, Some(*key), *modifiers, &mut out),
					(false, _) => self.release(&name, &mut out),
				}
			}
		}
		out.extend(self.sweep(input));
		self.repeat(&mut out);
		out
	}

	pub fn sweep(&mut self, input: &InputState) -> Vec<String> {
		let mut out = Vec::new();
		let gone: Vec<String> =
			self.held.iter().filter(|(_, held)| held.key.is_some_and(|key| !input.key_down(key))).map(|(name, _)| name.clone()).collect();
		for name in gone {
			self.release(&name, &mut out);
		}
		out
	}
}
