//! Extension lists, archive limits, temp-dir guard, bounded writer, and safe path validator
//! shared by convert_data.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

pub const DATA_EXTENSIONS: &[&str] = &[
    "csv", "xlsx", "json", "jsonl", "ndjson", "yaml", "yml", "toml", "xml",
];
pub const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "smi", "sami", "lrc"];
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "tar", "tar.gz", "tgz", "tar.bz2", "tbz2", "tar.xz", "txz", "7z", "rar",
];
pub const ARCHIVE_WRITE_TARGETS: &[&str] = &["zip", "tar.gz", "tar.bz2", "tar.xz", "tar"];

pub const MAX_ARCHIVE_ENTRIES: usize = 2_000;
pub const MAX_ARCHIVE_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ARCHIVE_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
pub(crate) const MAX_XLSX_COLS: usize = 16_384;
pub(crate) const MAX_XLSX_XML_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const CLI_ARCHIVE_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const MAX_XML_DEPTH: usize = 128;

pub(crate) static ARCHIVE_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);
pub(crate) static BATCH_ZIP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) struct TempDirGuard {
    pub(crate) path: PathBuf,
}

impl TempDirGuard {
    pub(crate) fn create_in(config_home: &Path, prefix: &str) -> Result<Self, String> {
        fs::create_dir_all(config_home)
            .map_err(|e| format!("Failed creating workspace temp root: {e}"))?;
        let seq = ARCHIVE_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = config_home.join(format!(".{prefix}_{}_{}", std::process::id(), seq));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed creating temp staging dir: {e}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) struct BoundedWriter<W> {
    pub(crate) inner: W,
    pub(crate) written: u64,
    pub(crate) limit: u64,
}

impl<W: Write> Write for BoundedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.written.saturating_add(buf.len() as u64);
        if next > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Archive exceeds maximum allowed decompressed size (100 MiB)",
            ));
        }
        let n = self.inner.write(buf)?;
        self.written = self.written.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Validates an archive member path, rejecting empty strings, null bytes, leading slashes,
/// Windows drive prefixes, and parent traversal (`..`).
pub fn validate_archive_entry_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("Unsafe archive entry path (empty or null byte)".to_string());
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("Unsafe absolute archive entry path: {raw}"));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.contains(':') && out.as_os_str().is_empty() {
                    return Err(format!("Unsafe archive entry path: {raw}"));
                }
                out.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Unsafe archive entry path: {raw}"));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!("Unsafe archive entry path: {raw}"));
    }
    Ok(out)
}

pub(crate) fn fast_deflate_opts() -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
}

