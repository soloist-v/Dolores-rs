use super::paths::relative_path;
use anyhow::{Result, bail};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};

pub const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 20_000;

struct Extraction<'a> {
    root: &'a Path,
    bytes: u64,
    names: HashSet<String>,
}

impl Extraction<'_> {
    fn entry(
        &mut self,
        name: &str,
        size: u64,
        directory: bool,
        mode: u32,
        mut reader: impl Read,
    ) -> Result<()> {
        let relative = relative_path(name.trim_end_matches('/'))?;
        let name = relative.to_string_lossy().to_lowercase();
        if !self.names.insert(name) {
            bail!("Duplicate archive entry")
        }
        if self.names.len() > MAX_ENTRIES {
            bail!("Too many archive entries")
        }
        self.bytes = self
            .bytes
            .checked_add(size)
            .ok_or_else(|| anyhow::anyhow!("Archive size overflow"))?;
        if self.bytes > MAX_EXTRACTED_BYTES {
            bail!("Uncompressed installer exceeds 512 MiB")
        }
        let target = self.root.join(relative);
        if directory {
            std::fs::create_dir_all(target)?;
            return Ok(());
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let copied = std::io::copy(&mut reader.by_ref().take(size + 1), &mut output)?;
        if copied != size {
            bail!("Archive entry size mismatch")
        }
        output.flush()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                target,
                std::fs::Permissions::from_mode(if mode & 0o111 != 0 { 0o700 } else { 0o600 }),
            )?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        Ok(())
    }
}

pub fn extract(source: &Path, destination: &Path) -> Result<()> {
    if std::fs::metadata(source)?.len() > MAX_ARCHIVE_BYTES as u64 {
        bail!("Installer archive exceeds 128 MiB")
    }
    let mut extraction = Extraction {
        root: destination,
        bytes: 0,
        names: HashSet::new(),
    };
    let mut file = File::open(source)?;
    let mut signature = [0; 4];
    file.read_exact(&mut signature)?;
    drop(file);
    if signature.starts_with(b"PK") {
        let mut zip = zip::ZipArchive::new(File::open(source)?)?;
        if zip.len() > MAX_ENTRIES {
            bail!("Too many archive entries")
        }
        for i in 0..zip.len() {
            let mut item = zip.by_index(i)?;
            let mode = item.unix_mode().unwrap_or(0o600);
            if mode & 0o170000 != 0 && !matches!(mode & 0o170000, 0o100000 | 0o040000) {
                bail!("Links and special archive entries are not supported")
            }
            extraction.entry(
                &item.name().to_owned(),
                item.size(),
                item.is_dir(),
                mode,
                &mut item,
            )?;
        }
    } else if signature.starts_with(&[0x1f, 0x8b]) {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(source)?));
        for item in tar.entries()? {
            let mut item = item?;
            let kind = item.header().entry_type();
            if !kind.is_file() && !kind.is_dir() {
                bail!("Links and special archive entries are not supported")
            }
            let name = item.path()?.to_string_lossy().into_owned();
            let name = name.strip_prefix("./").unwrap_or(&name);
            if name.is_empty() && kind.is_dir() {
                continue;
            }
            extraction.entry(
                name,
                item.size(),
                kind.is_dir(),
                item.header().mode()?,
                &mut item,
            )?;
        }
    } else {
        bail!("Import a ZIP or tar.gz installer package")
    }
    Ok(())
}
