use wire::client::{
	handler::input::NUM,
	mouse::tag::{CLIENT, MOB},
};
pub use wire::client::{Call, mouse::Arg};

use crate::state::State;

fn typed(name: &str) -> String {
	name.to_ascii_lowercase().replace(' ', "-")
}

fn words(text: &str) -> Vec<String> {
	let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
	let mut chars = text.chars();
	while let Some(c) = chars.next() {
		match c {
			'\\' if quoted => cur.extend(chars.next()),
			'"' => {
				quoted = !quoted;
				any = true;
			}
			c if c.is_whitespace() && !quoted => {
				if any || !cur.is_empty() {
					out.push(std::mem::take(&mut cur));
				}
				any = false;
			}
			c => cur.push(c),
		}
	}
	if any || !cur.is_empty() {
		out.push(cur);
	}
	out
}

impl State {
	fn reachable(&self) -> impl Iterator<Item = (u8, u32, u32)> + '_ {
		let client = self.client_app.and_then(|a| self.extra.get(&a)).map(|e| e.verbs.clone()).unwrap_or_default();
		let mob = self.player.and_then(|m| Some((m, self.mobs.get(&m)?.app)));
		let mob_verbs = mob.and_then(|(_, app)| self.extra.get(&app)).map(|e| e.verbs.clone()).unwrap_or_default();
		let mob_id = mob.map_or(0, |(m, _)| m);
		client.into_iter().map(|v| (CLIENT, 0, v)).chain(mob_verbs.into_iter().map(move |v| (MOB, mob_id, v)))
	}

	pub fn verb_call(&self, line: &str) -> Result<Call, String> {
		let line = line.trim();
		let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
		let wanted = typed(word);
		let (kind, src, id, verb) = self
			.reachable()
			.find_map(|(kind, src, id)| self.verbs.get(&id).filter(|v| typed(&v.name) == wanted).map(|v| (kind, src, id, v)))
			.ok_or_else(|| format!("Unrecognized or inaccessible verb: {word}"))?;
		let rest = rest.trim();
		let given: Vec<String> = match verb.args.len() {
			0 => Vec::new(),
			1 if verb.args[0] & NUM == 0 => vec![words(rest).join(" ")].into_iter().filter(|_| !rest.is_empty()).collect(),
			_ => words(rest),
		};
		let args = given
			.into_iter()
			.zip(&verb.args)
			.map(|(arg, bits)| match arg.parse::<f32>() {
				Ok(n) if bits & NUM != 0 => Arg::Num(n),
				_ => Arg::Text(arg),
			})
			.collect();
		Ok(Call::new(id, verb.name.clone(), (kind, src), verb.args.clone(), verb.scopes.clone(), args))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn quotes_drop_like_skin_commands() {
		assert_eq!(words("\"B 478 520\""), vec!["B 478 520"]);
		assert_eq!(words("a \"\" b"), vec!["a", "", "b"]);
		assert_eq!(typed("Fix Stat Panel"), "fix-stat-panel");
	}
}
