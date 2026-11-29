use std::{fs,io::{self,Read,Write},path::{Path,PathBuf}};

pub enum Source { Download, Folder(PathBuf), None }

pub fn available(folder: &Path) -> bool {
    fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        && fs::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file()) && entry.path().extension().and_then(|s| s.to_str())
                .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(),"ttf" | "otf" | "ttc"))
        }))
}

pub fn copy(source: &Path, destination: &Path) -> io::Result<usize> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(source)?.take(1025) {
        if paths.len() == 1024 { return Err(io::Error::other("font folder contains too many entries")); }
        paths.push(entry?.path());
    }
    paths.sort();
    let mut total = 0usize; let mut count = 0;
    for path in paths {
        let filename = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| io::Error::other("font filename is not UTF-8"))?;
        let font = path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(),"ttf" | "otf" | "ttc"));
        if !font && !filename.starts_with("license-") { continue; }
        let source = fs::canonicalize(&path)?;
        let metadata = fs::metadata(&source)?;
        if !metadata.is_file() { return Err(io::Error::other("font source does not resolve to an ordinary file")); }
        let limit = if font { 512*1024*1024 } else { 2*1024*1024 };
        if metadata.len() > limit { return Err(io::Error::other("font file exceeds size limit")); }
        let mut bytes = Vec::new(); fs::File::open(&source)?.take(limit+1).read_to_end(&mut bytes)?;
        total += bytes.len();
        if bytes.len() as u64 > limit || total > 2*1024*1024*1024 { return Err(io::Error::other("font import exceeds 2GiB total or 512MiB per font")); }
        if font {
            ttf_parser::Face::parse(&bytes,0).map_err(|_| io::Error::other(format!("invalid font: {}",path.display())))?;
            count += 1;
        }
        let relative = byold::relative(filename)?;
        fs::create_dir_all(destination)?;
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(destination.join(relative))?;
        file.write_all(&bytes)?; file.sync_all()?;
    }
    if count == 0 { return Err(io::Error::other("no TTF, OTF or TTC fonts found in the selected folder")); }
    Ok(count)
}
