use std::{fs, path::PathBuf, sync::OnceLock};

use super::raster::Face;

pub struct Linked {
	path: PathBuf,
	ranges: Vec<(u32, u32)>,
	face: OnceLock<Option<Face>>,
}

fn imported() -> Option<PathBuf> {
	Some(std::env::current_exe().ok()?.parent()?.join("fonts"))
}

pub fn local() -> Vec<Face> {
	let mut paths = Vec::new();
	files(imported().unwrap_or_default(), 0, &mut paths);
	paths.sort();
	paths.into_iter().filter_map(|p| fs::read(p).ok()).filter_map(|b| Face::new(&b)).collect()
}

fn roots() -> Vec<PathBuf> {
	let home = std::env::var_os("HOME").map(PathBuf::from);
	let windir = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts"));
	let mut roots: Vec<PathBuf> = imported().into_iter().collect();
	roots.extend(["/usr/share/fonts", "/usr/local/share/fonts", "/System/Library/Fonts", "/Library/Fonts"].map(PathBuf::from));
	roots.extend(home.iter().flat_map(|h| [h.join(".local/share/fonts"), h.join(".fonts"), h.join("Library/Fonts")]));
	roots.extend(windir);
	roots
}

fn files(dir: PathBuf, depth: u8, out: &mut Vec<PathBuf>) {
	let Ok(entries) = fs::read_dir(&dir) else { return };
	for path in entries.filter_map(Result::ok).map(|e| e.path()) {
		if path.is_dir() && depth > 0 {
			files(path, depth - 1, out);
		} else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")) {
			out.push(path);
		}
	}
}

fn ranges(path: &PathBuf) -> Option<Vec<(u32, u32)>> {
	let file = fs::File::open(path).ok()?;
	// SAFETY: font files aren't rewritten under a running client
	let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
	let face = ttf_parser::Face::parse(&map, 0).ok()?;
	if face.tables().cbdt.is_some() || face.tables().sbix.is_some() {
		return None;
	}
	let mut points = Vec::new();
	for table in face.tables().cmap?.subtables {
		if table.is_unicode() {
			table.codepoints(|c| points.push(c));
		}
	}
	points.sort_unstable();
	let mut out: Vec<(u32, u32)> = Vec::new();
	for c in points {
		match out.last_mut() {
			Some((_, end)) if c <= *end + 1 => *end = (*end).max(c),
			_ => out.push((c, c)),
		}
	}
	Some(out)
}

pub fn system() -> &'static [Linked] {
	static SYSTEM: OnceLock<Vec<Linked>> = OnceLock::new();
	SYSTEM.get_or_init(|| {
		let mut paths = Vec::new();
		for root in roots() {
			files(root, 6, &mut paths);
		}
		paths.sort();
		paths.into_iter().filter_map(|path| Some(Linked { ranges: ranges(&path)?, path, face: OnceLock::new() })).collect()
	})
}

pub fn find(c: char) -> Option<&'static Face> {
	let code = c as u32;
	system()
		.iter()
		.filter(|l| l.ranges.binary_search_by(|(a, b)| if code < *a { std::cmp::Ordering::Greater } else if code > *b { std::cmp::Ordering::Less } else { std::cmp::Ordering::Equal }).is_ok())
		.find_map(|l| l.face.get_or_init(|| fs::read(&l.path).ok().and_then(|b| Face::new(&b))).as_ref())
}
