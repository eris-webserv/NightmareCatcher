use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, InputState, Key, Modifiers};
use winit::keyboard::{KeyCode, PhysicalKey};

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
		Clear => ("Center", 12, 0x4C),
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

const DIGITS: [Key; 10] = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
const KEYPAD: [KeyCode; 10] = [KeyCode::Numpad0, KeyCode::Numpad1, KeyCode::Numpad2, KeyCode::Numpad3, KeyCode::Numpad4, KeyCode::Numpad5, KeyCode::Numpad6, KeyCode::Numpad7, KeyCode::Numpad8, KeyCode::Numpad9];

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Keypad(usize);

impl Keypad {
	pub fn of(key: PhysicalKey) -> Option<Self> {
		KEYPAD.iter().position(|&code| key == PhysicalKey::Code(code)).map(Self)
	}

	pub fn digit(self, key: Key) -> bool { key == DIGITS[self.0] }

	pub fn code(self, key: Key) -> Option<i32> {
		if self.digit(key) { Some(96 + self.0 as i32) } else { key_code(key, None) }
	}

	pub fn native(self) -> i32 {
		let scan = [0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49][self.0];
		if cfg!(target_os = "macos") {
			[0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5B, 0x5C][self.0]
		} else if cfg!(windows) { scan } else { scan + 8 }
	}
}

// egui keeps the logical key for widgets; NC retains the keypad identity.
#[derive(Clone, Default)]
pub struct Keypads(Vec<(Key, bool, Keypad)>);

impl Keypads {
	fn id() -> egui::Id { egui::Id::unique("nc-keypad-input") }

	pub fn mark(&mut self, event: &mut Event, pad: Keypad) {
		if let Event::Key { key, physical_key, pressed, .. } = event {
			*physical_key = None;
			self.0.push((*key, *pressed, pad));
		}
	}

	pub fn publish(&mut self, ctx: &egui::Context) {
		ctx.data_mut(|data| data.insert_temp(Self::id(), std::mem::take(self)));
	}

	pub fn get(ctx: &egui::Context) -> Self {
		ctx.data(|data| data.get_temp(Self::id())).unwrap_or_default()
	}

	pub fn take(&mut self, key: Key, physical: Option<Key>, pressed: bool) -> Option<Keypad> {
		if physical.is_some() { return None; }
		let index = self.0.iter().position(|(k, down, _)| (*k, *down) == (key, pressed))?;
		Some(self.0.remove(index).2)
	}
}

pub fn key_code(key: Key, physical: Option<Key>) -> Option<i32> {
	if physical == Some(Key::Plus) {
		return Some(107);
	}
	table(key).map(|(_, code, _)| code)
}

pub fn native_code(physical: Key) -> i32 {
	if cfg!(target_os = "macos") {
		return mac_code(physical).unwrap_or(0);
	}
	let Some((_, _, scan)) = table(physical) else { return 0 };
	if cfg!(windows) {
		i32::from(scan)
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

// kVK_F1 to kVK_F20
const MAC_FUNCTION: [i32; 20] = [
	0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A, 0x40, 0x4F, 0x50, 0x5A,
];

// macOS virtual key codes (kVK_* in HIToolbox's Events.h), which CEF on mac expects as the native key code
fn mac_code(key: Key) -> Option<i32> {
	use Key::*;
	const LETTERS: [i32; 26] = [
		0x00, 0x0B, 0x08, 0x02, 0x0E, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2E, 0x2D, 0x1F, 0x23, 0x0C, 0x0F, 0x01, 0x11, 0x20, 0x09, 0x0D, 0x07, 0x10, 0x06,
	];
	const DIGITS: [i32; 10] = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
	Some(match key {
		ArrowUp => 0x7E,
		ArrowDown => 0x7D,
		ArrowLeft => 0x7B,
		ArrowRight => 0x7C,
		PageUp => 0x74,
		PageDown => 0x79,
		Home => 0x73,
		End => 0x77,
		Insert => 0x72,
		Delete => 0x75,
		Backspace => 0x33,
		Enter => 0x24,
		Escape => 0x35,
		Tab => 0x30,
		Space => 0x31,
		Backtick => 0x32,
		Minus => 0x1B,
		Equals => 0x18,
		Plus => 0x45,
		OpenBracket | OpenCurlyBracket => 0x21,
		CloseBracket | CloseCurlyBracket => 0x1E,
		Backslash | Pipe => 0x2A,
		Semicolon | Colon => 0x29,
		Quote => 0x27,
		Comma => 0x2B,
		Period => 0x2F,
		Slash | Questionmark => 0x2C,
		Exclamationmark => 0x12,
		IntlBackslash => 0x0A,
		ShiftLeft => 0x38,
		ShiftRight => 0x3C,
		ControlLeft => 0x3B,
		ControlRight => 0x3E,
		AltLeft => 0x3A,
		AltRight => 0x3D,
		SuperLeft => 0x37,
		SuperRight => 0x36,
		Menu => 0x6E,
		CapsLock => 0x39,
		NumLock => 0x47,
		_ => {
			let name = key.name();
			return match name.as_bytes() {
				&[c @ b'A'..=b'Z'] => Some(LETTERS[usize::from(c - b'A')]),
				&[c @ b'0'..=b'9'] => Some(DIGITS[usize::from(c - b'0')]),
				_ => MAC_FUNCTION.get(name.strip_prefix('F')?.parse::<usize>().ok()?.checked_sub(1)?).copied(),
			};
		}
	})
}

// the character a real NSEvent carries for a non-text key (NSEvent.h's NS*FunctionKey). CEF on mac reads it:
// with 0, a key up of an editing key like Backspace or an arrow edits a second time
pub fn event_char(key: Key, native_code: i32) -> u16 {
	if !cfg!(target_os = "macos") {
		return 0;
	}
	if key == Key::Space { return b' ' as u16; }
	if let &[c] = key.name().as_bytes() {
		return u16::from(c.to_ascii_lowercase());
	}
	match native_code {
		0x33 => 0x7F,
		0x24 => 0x0D,
		0x30 => 0x09,
		0x35 => 0x1B,
		0x7E => 0xF700,
		0x7D => 0xF701,
		0x7B => 0xF702,
		0x7C => 0xF703,
		0x72 => 0xF727,
		0x75 => 0xF728,
		0x73 => 0xF729,
		0x77 => 0xF72B,
		0x74 => 0xF72C,
		0x79 => 0xF72D,
		code => MAC_FUNCTION.iter().position(|&f| f == code).map_or(0, |n| 0xF704 + n as u16),
	}
}

struct Held {
	key: Option<Key>,
	pad: Option<Keypad>,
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
	fn press(&mut self, lookup: Lookup, name: &str, key: Option<Key>, pad: Option<Keypad>, mods: Modifiers, out: &mut Vec<String>) {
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
		self.held.insert(name.into(), Held { key, pad, release, repeat, at });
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

	pub fn name(&self, key: Key, physical: Option<Key>, pad: Option<Keypad>) -> String {
		if let Some(pad) = pad {
			if let Some((held, _)) = self.held.iter().find(|(_, held)| held.pad == Some(pad)) {
				return held.clone();
			}
			if pad.digit(key) { return format!("Numpad{}", pad.0); }
		}
		key_name(physical.unwrap_or(key))
	}

	pub fn release_typed(&mut self) -> Vec<String> {
		let mut out = Vec::new();
		let typed: Vec<String> = self.held.keys().filter(|name| char_key(name)).cloned().collect();
		for name in typed {
			self.release(&name, &mut out);
		}
		out
	}

	pub fn update(&mut self, events: &[Event], input: &InputState, lookup: Lookup, ticks: [u32; 2], mut pads: Keypads) -> Vec<String> {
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
				self.press(lookup, &key_name(key), None, None, input.modifiers, &mut out);
			}
			if let Event::Key { key, physical_key, pressed, repeat, modifiers } = event {
				if matches!(key, Key::SuperLeft | Key::SuperRight) {
					continue;
				}
				let pad = pads.take(*key, *physical_key, *pressed);
				let name = self.name(*key, *physical_key, pad);
				match (pressed, repeat) {
					(true, true) if pad.is_none() => {}
					(true, _) => self.press(lookup, &name, pad.is_none().then_some(*key), pad, *modifiers, &mut out),
					(false, _) if self.held.get(&name).is_some_and(|held| held.pad == pad) => self.release(&name, &mut out),
					_ => {}
				}
			}
		}
		out.extend(self.sweep(input, Keypads::default()));
		self.repeat(&mut out);
		out
	}

	pub fn sweep(&mut self, input: &InputState, mut pads: Keypads) -> Vec<String> {
		let mut out = Vec::new();
		for event in &input.events {
			if let Event::Key { key, physical_key, pressed: false, .. } = event
				&& let Some(pad) = pads.take(*key, *physical_key, false)
			{
				let name = self.name(*key, *physical_key, Some(pad));
				if self.held.get(&name).is_some_and(|held| held.pad == Some(pad)) { self.release(&name, &mut out); }
			}
		}
		let gone: Vec<String> =
			self.held.iter().filter(|(_, held)| held.key.is_some_and(|key| !input.key_down(key))).map(|(name, _)| name.clone()).collect();
		for name in gone {
			self.release(&name, &mut out);
		}
		out
	}
}
