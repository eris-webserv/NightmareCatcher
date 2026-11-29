pub fn dir() -> Option<std::path::PathBuf> {
	let exe = std::env::current_exe().ok()?;
	exe.ancestors().take(6).find(|dir| dir.join("byold-install.json").is_file())
		.map(|root| root.join("fonts")).filter(|dir| dir.is_dir())
		.or_else(|| exe.parent().map(|dir| dir.join("fonts")).filter(|dir| dir.is_dir()))
}

#[cfg(target_os = "linux")]
pub fn configure() -> std::io::Result<()> {
	use std::{
		hash::{DefaultHasher, Hash, Hasher},
		path::Path,
	};
	let xml = |p: &Path| p.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
	let Some(fonts) = dir() else { return Ok(()) };
	let Some(cache) = directories_next::ProjectDirs::from("", "", "NightmareCatcher").map(|d| d.cache_dir().join("fontconfig")) else { return Ok(()) };
	let mut hash = DefaultHasher::new();
	fonts.hash(&mut hash);
	let config = cache.join(format!("{:016x}.conf", hash.finish()));
	let base = std::env::var_os("FONTCONFIG_FILE").map(std::path::PathBuf::from).filter(|p| !p.starts_with(&cache)).unwrap_or_else(|| "/etc/fonts/fonts.conf".into());
	std::fs::create_dir_all(&cache)?;
	let text = format!(
		"<?xml version=\"1.0\"?><!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\"><fontconfig><include ignore_missing=\"yes\">{}</include><dir>{}</dir><cachedir>{}</cachedir></fontconfig>",
		xml(&base),
		xml(&fonts),
		xml(&cache)
	);
	let temporary = config.with_extension(format!("{}.tmp", std::process::id()));
	std::fs::write(&temporary, text)?;
	std::fs::rename(temporary, &config)?;
	unsafe { std::env::set_var("FONTCONFIG_FILE", config) };
	Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn configure() -> std::io::Result<()> {
	Ok(())
}
