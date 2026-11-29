pub fn verb(text: &str, candidates: impl Iterator<Item = String>) -> Option<String> {
	let prefix = text.trim_start();
	if prefix.is_empty() || prefix.contains(char::is_whitespace) || prefix.contains('"') { return None; }
	let wanted = prefix.to_lowercase();
	let mut matches: Vec<_> = candidates.map(|s| s.replace(' ', "-")).filter(|s| s.to_lowercase().starts_with(&wanted)).collect();
	matches.sort_by_key(|s| s.to_lowercase());
	matches.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
	let first = matches.first()?;
	let leading = &text[..text.len() - prefix.len()];
	if let Some(exact) = matches.iter().find(|s| s.to_lowercase() == wanted) { return Some(format!("{leading}{exact} ")); }
	let mut end = first.len();
	for next in &matches[1..] {
		end = first.char_indices().zip(next.chars()).take_while(|((_, a), b)| a.to_lowercase().eq(b.to_lowercase()))
			.map(|((i, c), _)| i + c.len_utf8()).last().unwrap_or(0).min(end);
	}
	Some(format!("{leading}{}{}", &first[..end], if matches.len() == 1 { " " } else { "" }))
}
