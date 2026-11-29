use std::{fs, io::{self, Cursor, Read, Write}, path::{Path, PathBuf}, time::Duration};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const CATALOG: &str = include_str!("../fonts.json");
const LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
struct Package {
    name: String,
    kind: String,
    sha256: String,
    urls: Vec<String>,
    filename: Option<String>,
}

fn hash(mut reader: impl Read) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 { break; }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}",hash.finalize()))
}

fn archive(package: &Package, cache: &Path, agent: &ureq::Agent, mut progress: impl FnMut(f32, &str)) -> io::Result<PathBuf> {
    let path = cache.join(&package.sha256);
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.len() <= LIMIT)
        && hash(fs::File::open(&path)?)? == package.sha256 { return Ok(path); }
    let mut errors = Vec::new();
    for url in &package.urls {
        let result = (|| -> io::Result<()> {
            let mut attempt = 0;
            let mut response = loop {
                match agent.get(url).call() {
                    Ok(response) => break response,
                    Err(error) if attempt < 2 && matches!(error,ureq::Error::StatusCode(408 | 429 | 500 | 502 | 503 | 504) | ureq::Error::Timeout(_) | ureq::Error::Io(_) | ureq::Error::ConnectionFailed) => {
                        attempt += 1;
                        progress(0.0,&format!("Retrying {} ({attempt}/2): {error}",package.name));
                        std::thread::sleep(Duration::from_secs(attempt));
                    }
                    Err(error) => return Err(io::Error::other(error)),
                }
            };
            let length = response.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok());
            if length.is_some_and(|n| n > LIMIT) { return Err(io::Error::other("font package exceeds 512MiB")); }
            let mut temporary = tempfile::NamedTempFile::new_in(cache)?;
            let mut reader = response.body_mut().as_reader();
            let mut hasher = Sha256::new();
            let mut buffer = [0; 65536];
            let mut total = 0u64;
            let mut reported = 0u64;
            loop {
                let n = reader.read(&mut buffer)?;
                if n == 0 { break; }
                total += n as u64;
                if total > LIMIT { return Err(io::Error::other("font package exceeds 512MiB")); }
                temporary.write_all(&buffer[..n])?;
                hasher.update(&buffer[..n]);
                if total - reported >= 1024 * 1024 {
                    reported = total;
                    progress(length.map_or(0.0, |size| total as f32 / size.max(1) as f32),
                        &format!("Downloading {}: {} MiB",package.name,total / 1024 / 1024));
                }
            }
            if format!("{:x}",hasher.finalize()) != package.sha256 {
                return Err(io::Error::other("font package SHA-256 mismatch"));
            }
            temporary.as_file().sync_all()?;
            temporary.persist(&path).map_err(io::Error::other)?;
            Ok(())
        })();
        match result { Ok(()) => return Ok(path), Err(error) => errors.push(format!("{url}: {error}")) }
    }
    Err(io::Error::other(format!("Could not download {}. {}",package.name,errors.join("; "))))
}

struct Extractor<'a> {
    destination: &'a Path,
    package: &'a Package,
    bytes: &'a mut u64,
    fonts: usize,
}

impl Extractor<'_> {
    fn store(&mut self, name: &str, reader: impl Read) -> io::Result<()> {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
        let font = name.ends_with(".ttf") || name.ends_with(".otf") || name.ends_with(".ttc");
        let legal = ["license", "copying", "copyright", "eula"].iter().any(|s| name.contains(s));
        if !font && !legal { return Ok(()); }
        if font {
            let wanted = match self.package.kind.as_str() {
                "powerpoint" => ["calibri", "cambria", "candara", "consola", "constan", "corbel", "meiryo"].iter().any(|s| name.starts_with(s)),
                "xp" => name == "micross.ttf",
                "lucida" => name == "lucon.ttf",
                _ => true,
            };
            if !wanted { return Ok(()); }
        }
        let limit = if font { LIMIT } else { 2 * 1024 * 1024 };
        let mut bytes = Vec::new();
        reader.take(limit + 1).read_to_end(&mut bytes)?;
        *self.bytes += bytes.len() as u64;
        if bytes.len() as u64 > limit || *self.bytes > 2 * 1024 * 1024 * 1024 {
            return Err(io::Error::other("extracted fonts exceed size limits"));
        }
        let name = if font {
            ttf_parser::Face::parse(&bytes,0).map_err(|_| io::Error::other(format!("invalid font: {name}")))?;
            self.fonts += 1;
            name
        } else { format!("license-{}-{name}",&self.package.sha256[..8]) };
        let mut output = tempfile::NamedTempFile::new_in(self.destination)?;
        output.write_all(&bytes)?;
        output.persist(self.destination.join(byold::relative(&name)?)).map_err(io::Error::other)?;
        Ok(())
    }

    fn cabinet(&mut self, bytes: &[u8], depth: u8) -> io::Result<()> {
        if depth > 2 { return Err(io::Error::other("too many nested font cabinets")); }
        let offset = bytes.windows(24).position(|b| b.starts_with(b"MSCF\0\0\0\0") && b[12..16] == [0;4] && b[20..24] == [0;4])
            .ok_or_else(|| io::Error::other("font package contains no CAB archive"))?;
        let mut cabinet = cab::Cabinet::new(Cursor::new(&bytes[offset..]))?;
        let names: Vec<String> = cabinet.folder_entries().flat_map(|folder| folder.file_entries().map(|file| file.name().to_owned())).collect();
        for name in names {
            let base = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_ascii_lowercase();
            if (self.package.kind == "powerpoint" && base == "ppviewer.cab") || (self.package.kind == "xp" && base == "micross.tt_") {
                let mut nested = Vec::new();
                cabinet.read_file(&name)?.take(LIMIT + 1).read_to_end(&mut nested)?;
                if nested.len() as u64 > LIMIT { return Err(io::Error::other("nested cabinet exceeds 512MiB")); }
                self.cabinet(&nested,depth + 1)?;
            } else if base.ends_with(".ttf") || base.ends_with(".ttc") || base.ends_with(".otf")
                || ["license", "copying", "copyright", "eula"].iter().any(|s| base.contains(s)) {
                self.store(&name,cabinet.read_file(&name)?)?;
            }
        }
        Ok(())
    }

    fn tar(&mut self, reader: impl Read) -> io::Result<()> {
        for entry in tar::Archive::new(reader).entries()?.take(20000) {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() { continue; }
            let name = entry.path()?.to_string_lossy().into_owned();
            self.store(&name,&mut entry)?;
        }
        Ok(())
    }

    fn extract(&mut self, path: &Path) -> io::Result<()> {
        match self.package.kind.as_str() {
            "cab" | "powerpoint" | "xp" | "lucida" => {
                if fs::metadata(path)?.len() > LIMIT { return Err(io::Error::other("cabinet exceeds 512MiB")); }
                self.cabinet(&fs::read(path)?,0)?;
            }
            "tgz" => self.tar(flate2::read::GzDecoder::new(fs::File::open(path)?))?,
            "txz" => self.tar(lzma_rust2::XzReader::new_mem_limit(fs::File::open(path)?,true,256 * 1024))?,
            "zip" => {
                let mut archive = zip::ZipArchive::new(fs::File::open(path)?)?;
                if archive.len() > 20000 { return Err(io::Error::other("too many files in font archive")); }
                for i in 0..archive.len() {
                    let mut file = archive.by_index(i)?;
                    if file.is_dir() { continue; }
                    let name = file.name().to_owned();
                    self.store(&name,&mut file)?;
                }
            }
            "font" => self.store(self.package.filename.as_deref().ok_or_else(|| io::Error::other("missing font filename"))?,fs::File::open(path)?)?,
            _ => return Err(io::Error::other("unknown font package format")),
        }
        if self.fonts == 0 { return Err(io::Error::other(format!("no usable fonts found in {}",self.package.name))); }
        Ok(())
    }
}

pub fn download(mut progress: impl FnMut(f32, &str)) -> io::Result<PathBuf> {
    let cache = directories_next::ProjectDirs::from("", "", "BYOLD").ok_or_else(|| io::Error::other("cannot locate font cache"))?.cache_dir().join("fonts");
    fs::create_dir_all(&cache)?;
    let revision = hash(CATALOG.as_bytes())?;
    let destination = cache.join(format!("installed-{revision}"));
    if destination.join(".complete").is_file() { return Ok(destination); }
    let packages: Vec<Package> = serde_json::from_str(CATALOG)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(600))).build().into();
    let temporary = tempfile::tempdir_in(&cache)?;
    let mut total = 0;
    for (index, package) in packages.iter().enumerate() {
        let base = index as f32 / packages.len() as f32;
        progress(base,&format!("Preparing {}",package.name));
        let path = archive(package,&cache,&agent,|p,s| progress(base + p * 0.8 / packages.len() as f32,s))?;
        progress(base + 0.9 / packages.len() as f32,&format!("Extracting {}",package.name));
        Extractor { destination: temporary.path(), package, bytes: &mut total, fonts: 0 }.extract(&path)?;
    }
    fs::write(temporary.path().join(".complete"),revision)?;
    if destination.exists() { return Err(io::Error::other("font cache changed during download; retry installation")); }
    fs::rename(temporary.path(),&destination)?;
    progress(1.0,"Fonts downloaded");
    Ok(destination)
}
