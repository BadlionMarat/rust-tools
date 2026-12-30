use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Debug, Default)]
pub struct ProgressTracker {
    pub done_bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    pub done_files: AtomicUsize,
    pub total_files: AtomicUsize,
    pub cancel: AtomicBool,
}

impl ProgressTracker {
    pub fn new(total_bytes: u64, total_files: usize) -> Arc<Self> {
        Arc::new(Self {
            done_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(total_bytes),
            done_files: AtomicUsize::new(0),
            total_files: AtomicUsize::new(total_files),
            cancel: AtomicBool::new(false),
        })
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn check_cancelled(&self) -> io::Result<()> {
        if self.is_cancelled() {
            Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
        } else {
            Ok(())
        }
    }

    #[inline]
    pub fn add_bytes(&self, n: u64) {
        self.done_bytes.fetch_add(n, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_files(&self) {
        self.done_files.fetch_add(1, Ordering::Relaxed);
    }
}

pub struct ProgressReader<R> {
    inner: R,
    tracker: Option<Arc<ProgressTracker>>,
}

impl<R> ProgressReader<R> {
    pub fn new(inner: R, tracker: Option<Arc<ProgressTracker>>) -> Self {
        Self { inner, tracker }
    }
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(ref tr) = self.tracker {
            tr.check_cancelled()?;
        }
        let n = self.inner.read(buf)?;
        if let Some(ref tr) = self.tracker {
            tr.add_bytes(n as u64);
        }
        Ok(n)
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveEntryInfo {
    pub name: String,
    pub size: u64,
    pub compressed_size: Option<u64>,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ArchiveFormat {
    Zip,
    #[value(name = "7z")]
    SevenZ,
    #[value(name = "tar.zst")]
    TarZst,
}

impl ArchiveFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let lower = path.file_name()?.to_str()?.to_ascii_lowercase();
        if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
            Some(Self::TarZst)
        } else if lower.ends_with(".7z") {
            Some(Self::SevenZ)
        } else if lower.ends_with(".zip") {
            Some(Self::Zip)
        } else {
            None
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::SevenZ => "7z",
            Self::TarZst => "tar.zst",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Level {
    Fast,
    Balanced,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeBucket {
    StructuredText = 0,
    CodeAndText = 1,
    PeBinary = 2,
    Generic = 3,
    AlreadyCompressed = 4,
}

pub fn classify_extension(ext: &str) -> TypeBucket {
    match ext {
        "json" | "toml" | "yaml" | "yml" | "xml" | "csv" | "ini" | "cfg" | "conf" => {
            TypeBucket::StructuredText
        }
        "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "html" | "css" | "md" | "txt" | "log"
        | "bat" | "ps1" | "sh" | "c" | "cpp" | "h" | "hpp" | "go" | "java" | "sql" | "blood" => {
            TypeBucket::CodeAndText
        }
        "exe" | "dll" | "sys" | "ocx" | "pdb" | "lib" => TypeBucket::PeBinary,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "jpg" | "jpeg" | "png" | "webp" | "avif"
        | "heic" | "gif" | "mp3" | "ogg" | "opus" | "flac" | "m4a" | "zip" | "7z" | "rar"
        | "gz" | "zst" | "tzst" | "xz" | "bz2" | "lz4" => TypeBucket::AlreadyCompressed,
        _ => TypeBucket::Generic,
    }
}

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub full_path: PathBuf,
    pub rel_path: String, // forward-slash UTF-8 path inside archive
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub bucket: TypeBucket,
    pub ext_lower: String,
    pub file_name_lower: String,
}

pub fn scan_inputs(inputs: &[PathBuf]) -> Result<Vec<ScannedFile>> {
    if inputs.is_empty() {
        bail!("no input paths provided");
    }

    let mut files = Vec::new();
    for raw in inputs {
        if !raw.exists() {
            bail!("input path does not exist: {}", raw.display());
        }
        let abs = fs::canonicalize(raw).unwrap_or_else(|_| raw.clone());
        if abs.is_file() {
            let name = abs
                .file_name()
                .context("input file has no name")?
                .to_string_lossy()
                .into_owned();
            files.push(make_scanned(&abs, name)?);
        } else if abs.is_dir() {
            let base_parent = abs.parent().unwrap_or(&abs);
            for entry in WalkDir::new(&abs)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
            {
                let rel = entry
                    .path()
                    .strip_prefix(base_parent)
                    .unwrap_or_else(|_| entry.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push(make_scanned(entry.path(), rel)?);
            }
        }
    }

    // Solid sort: group by type bucket, extension, then filename for maximal compression
    files.sort_by(|a, b| {
        a.bucket
            .cmp(&b.bucket)
            .then_with(|| a.ext_lower.cmp(&b.ext_lower))
            .then_with(|| a.file_name_lower.cmp(&b.file_name_lower))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    Ok(files)
}

fn make_scanned(full_path: &Path, rel_path: String) -> Result<ScannedFile> {
    let meta = fs::metadata(full_path)
        .with_context(|| format!("failed to read metadata for {}", full_path.display()))?;
    let ext_lower = full_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let file_name_lower = full_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bucket = classify_extension(&ext_lower);
    Ok(ScannedFile {
        full_path: full_path.to_path_buf(),
        rel_path,
        size: meta.len(),
        modified: meta.modified().ok(),
        bucket,
        ext_lower,
        file_name_lower,
    })
}

/// Validates an archive entry path against Zip-Slip path traversal attacks.
pub fn safe_join(dest_root: &Path, entry_name: &str) -> Result<PathBuf> {
    let normalized = entry_name.replace('\\', "/");
    let rel = Path::new(&normalized);
    let mut out = dest_root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("unsafe archive entry path rejected: {entry_name}");
            }
        }
    }
    Ok(out)
}

/// Returns the single top-level directory name if ALL entries share it.
pub fn common_root_dir<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut roots: HashSet<String> = HashSet::new();
    let mut has_top_level_file = false;
    let mut count = 0usize;

    for name in names {
        let trimmed = name.replace('\\', "/");
        let trimmed = trimmed.trim_start_matches('/').trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        count += 1;
        if let Some((first, _rest)) = trimmed.split_once('/') {
            roots.insert(first.to_string());
        } else {
            // Top-level entry: might be a directory entry itself or a bare file
            roots.insert(trimmed.to_string());
            if !name.ends_with('/') && !name.ends_with('\\') {
                has_top_level_file = true;
            }
        }
        if roots.len() > 1 {
            return None;
        }
    }

    if count == 0 || roots.len() != 1 {
        return None;
    }
    if has_top_level_file && count == 1 {
        return None;
    }
    roots.into_iter().next()
}

pub fn archive_stem(archive_path: &Path) -> String {
    let name = archive_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive");
    let lower = name.to_ascii_lowercase();
    for ext in [".tar.zst", ".tzst", ".7z", ".zip"] {
        if lower.ends_with(ext) {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("archive")
        .to_string()
}

/// Smart extraction directory avoiding double-nested folders (`foo/foo/...`).
pub fn resolve_extract_dir(
    archive_path: &Path,
    out_override: Option<&Path>,
    entry_names: &[String],
) -> PathBuf {
    if let Some(dir) = out_override {
        return dir.to_path_buf();
    }
    let parent = archive_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = archive_stem(archive_path);

    if let Some(root) = common_root_dir(entry_names.iter().map(|s| s.as_str())) {
        let candidate = parent.join(&root);
        if !candidate.exists() {
            return parent.to_path_buf();
        }
        let mut alt = parent.join(format!("{stem}_extracted"));
        let mut idx = 1u32;
        while alt.exists() {
            alt = parent.join(format!("{stem}_extracted_{idx}"));
            idx += 1;
        }
        return alt;
    }

    let mut dir = parent.join(&stem);
    let mut idx = 1u32;
    while dir.exists() && dir.is_file() {
        dir = parent.join(format!("{stem}_{idx}"));
        idx += 1;
    }
    dir
}

/// Convert `SystemTime` to DOS `(time, date)` fields (UTC).
pub fn system_time_to_dos(st: Option<SystemTime>) -> (u16, u16) {
    let secs = st
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as u16;
    let minute = ((secs_of_day % 3600) / 60) as u16;
    let second = (secs_of_day % 60) as u16;

    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u16;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u16;
    let year = y + if m <= 2 { 1 } else { 0 };

    if year < 1980 {
        return (0, (1 << 5) | 1); // 1980-01-01 00:00:00
    }
    let y_dos = (year - 1980).min(127) as u16;
    let dos_date = (y_dos << 9) | (m << 5) | d;
    let dos_time = (hour << 11) | (minute << 5) | (second / 2);
    (dos_time, dos_date)
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.2} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_join_blocks_traversal() {
        let root = Path::new("C:\\out");
        assert!(safe_join(root, "папка с пробелами/файл.txt").is_ok());
        assert!(safe_join(root, "../evil.txt").is_err());
        assert!(safe_join(root, "a/../../evil.txt").is_err());
        assert!(safe_join(root, "/abs/path.txt").is_err());
    }

    #[test]
    fn test_common_root_dir() {
        let nested = ["myfolder/a.txt", "myfolder/sub/b.txt"];
        assert_eq!(common_root_dir(nested), Some("myfolder".to_string()));
        let mixed = ["a.txt", "b.txt"];
        assert_eq!(common_root_dir(mixed), None);
        let two_roots = ["dir1/a.txt", "dir2/b.txt"];
        assert_eq!(common_root_dir(two_roots), None);
    }

    #[test]
    fn test_archive_stem() {
        assert_eq!(archive_stem(Path::new("backup.tar.zst")), "backup");
        assert_eq!(archive_stem(Path::new("backup.tzst")), "backup");
        assert_eq!(archive_stem(Path::new("архив.zip")), "архив");
        assert_eq!(archive_stem(Path::new("архив.7z")), "архив");
    }
}
