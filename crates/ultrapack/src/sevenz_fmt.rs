use crate::scanner::{
    ArchiveEntryInfo, Level, ProgressReader, ProgressTracker, ScannedFile, TypeBucket,
    format_bytes, resolve_extract_dir, safe_join,
};
use anyhow::{Context, Result, bail};
use sevenz_rust2::encoder_options::Lzma2Options;
use sevenz_rust2::{ArchiveEntry, ArchiveReader, ArchiveWriter, EncoderMethod, Password, SourceReader};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

const SOLID_BLOCK_LIMIT: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
const MEDIA_COPY_THRESHOLD: u64 = 1024 * 1024; // 1 MiB

struct LazyFileReader {
    path: PathBuf,
    file: Option<ProgressReader<File>>,
    tracker: Option<Arc<ProgressTracker>>,
}

impl LazyFileReader {
    fn new(path: PathBuf, tracker: Option<Arc<ProgressTracker>>) -> Self {
        Self {
            path,
            file: None,
            tracker,
        }
    }
}

impl Read for LazyFileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.file.is_none() {
            if let Some(ref tr) = self.tracker {
                tr.check_cancelled()?;
            }
            let f = File::open(&self.path)?;
            self.file = Some(ProgressReader::new(f, self.tracker.clone()));
        }
        let n = self.file.as_mut().unwrap().read(buf)?;
        if n == 0 {
            if let Some(ref tr) = self.tracker {
                tr.inc_files();
            }
        }
        Ok(n)
    }
}

fn push_solid_group<W: io::Write + io::Seek>(
    writer: &mut ArchiveWriter<W>,
    group: &[&ScannedFile],
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<()> {
    let mut entries = Vec::new();
    let mut readers = Vec::new();
    let mut block_bytes = 0u64;

    for f in group {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        if !entries.is_empty() && block_bytes + f.size > SOLID_BLOCK_LIMIT {
            writer
                .push_archive_entries(entries, readers)
                .context("failed to write solid 7z block")?;
            entries = Vec::new();
            readers = Vec::new();
            block_bytes = 0;
        }
        let entry = ArchiveEntry::from_path(&f.full_path, f.rel_path.clone());
        let reader = SourceReader::new(LazyFileReader::new(f.full_path.clone(), tracker.cloned()));
        block_bytes += f.size;
        entries.push(entry);
        readers.push(reader);
    }

    if !entries.is_empty() {
        writer
            .push_archive_entries(entries, readers)
            .context("failed to write solid 7z block")?;
    }
    Ok(())
}

pub fn pack_7z(
    files: &[ScannedFile],
    out_path: &Path,
    level: Level,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<u64> {
    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p)?;
        }
    }

    let threads = rayon::current_num_threads().clamp(1, 32) as u32;
    let (lzma_lvl, chunk_size) = match level {
        Level::Fast => (3u32, 8u64 * 1024 * 1024),
        Level::Balanced => (6u32, 16u64 * 1024 * 1024),
        Level::Max => (9u32, 32u64 * 1024 * 1024),
    };

    let mut general: Vec<&ScannedFile> = Vec::new();
    let mut pe_bins: Vec<&ScannedFile> = Vec::new();
    let mut media_copy: Vec<&ScannedFile> = Vec::new();

    for f in files {
        match f.bucket {
            TypeBucket::PeBinary => pe_bins.push(f),
            TypeBucket::AlreadyCompressed if f.size > MEDIA_COPY_THRESHOLD => media_copy.push(f),
            _ => general.push(f),
        }
    }

    let res = (|| -> Result<u64> {
        let mut writer = ArchiveWriter::create(out_path)
            .with_context(|| format!("failed to create 7z archive {}", out_path.display()))?;

        if !general.is_empty() {
            writer.set_content_methods(vec![
                Lzma2Options::from_level_mt(lzma_lvl, threads, chunk_size).into(),
            ]);
            push_solid_group(&mut writer, &general, tracker)?;
        }

        if !pe_bins.is_empty() {
            // In sevenz-rust2, LZMA2 comes FIRST and BCJ filter SECOND in set_content_methods
            writer.set_content_methods(vec![
                Lzma2Options::from_level_mt(lzma_lvl, threads, chunk_size).into(),
                EncoderMethod::BCJ_X86_FILTER.into(),
            ]);
            push_solid_group(&mut writer, &pe_bins, tracker)?;
        }

        if !media_copy.is_empty() {
            writer.set_content_methods(vec![EncoderMethod::COPY.into()]);
            for f in media_copy {
                if let Some(tr) = tracker {
                    if tr.is_cancelled() {
                        bail!("cancelled");
                    }
                }
                let entry = ArchiveEntry::from_path(&f.full_path, f.rel_path.clone());
                let r = ProgressReader::new(File::open(&f.full_path)?, tracker.cloned());
                writer
                    .push_archive_entry(entry, Some(r))
                    .context("failed to copy incompressible entry to 7z")?;
                if let Some(tr) = tracker {
                    tr.inc_files();
                }
            }
        }

        writer.finish().context("failed to finalize 7z archive")?;
        Ok(fs::metadata(out_path)?.len())
    })();

    if res.is_err() && tracker.is_some_and(|t| t.is_cancelled()) {
        let _ = fs::remove_file(out_path);
    }
    res
}

pub fn unpack_7z(
    archive_path: &Path,
    out_override: Option<&Path>,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<PathBuf> {
    let mut reader = ArchiveReader::open(archive_path, Password::empty())
        .with_context(|| format!("failed to open 7z archive {}", archive_path.display()))?;
    reader.set_thread_count(rayon::current_num_threads().clamp(1, 32) as u32);

    let names: Vec<String> = reader
        .archive()
        .files
        .iter()
        .map(|f| f.name.clone())
        .collect();
    let total_uncomp: u64 = reader.archive().files.iter().map(|f| f.size).sum();
    if let Some(tr) = tracker {
        tr.total_bytes.store(total_uncomp, Ordering::Relaxed);
        tr.total_files.store(names.len(), Ordering::Relaxed);
    }
    let dest_root = resolve_extract_dir(archive_path, out_override, &names);
    fs::create_dir_all(&dest_root)?;

    reader
        .for_each_entries(|entry, r| {
            if let Some(tr) = tracker {
                if tr.is_cancelled() {
                    return Err(sevenz_rust2::Error::Other("cancelled".into()));
                }
            }
            let target = safe_join(&dest_root, &entry.name)
                .map_err(|e| sevenz_rust2::Error::Other(e.to_string().into()))?;
            if entry.is_directory {
                fs::create_dir_all(&target)?;
                if let Some(tr) = tracker {
                    tr.inc_files();
                }
                return Ok(true);
            }
            if let Some(p) = target.parent() {
                fs::create_dir_all(p)?;
            }
            let mut out_f = File::create(&target)?;
            let mut pr = ProgressReader::new(r, tracker.cloned());
            io::copy(&mut pr, &mut out_f)?;
            if let Some(tr) = tracker {
                tr.inc_files();
            }
            Ok(true)
        })
        .context("failed to extract 7z archive")?;

    Ok(dest_root)
}

pub fn list_entries_7z(archive_path: &Path) -> Result<Vec<ArchiveEntryInfo>> {
    let reader = ArchiveReader::open(archive_path, Password::empty())?;
    Ok(reader
        .archive()
        .files
        .iter()
        .map(|f| ArchiveEntryInfo {
            name: f.name.clone(),
            size: f.size,
            compressed_size: if f.compressed_size > 0 {
                Some(f.compressed_size)
            } else {
                None
            },
            is_dir: f.is_directory,
        })
        .collect())
}

pub fn list_7z(archive_path: &Path) -> Result<()> {
    let reader = ArchiveReader::open(archive_path, Password::empty())?;
    let files = &reader.archive().files;
    let mut total_uncomp = 0u64;
    let comp_size = fs::metadata(archive_path)?.len();
    println!("Format: 7Z | Entries: {}", files.len());
    for f in files {
        total_uncomp += f.size;
        println!(
            "{:>10}  {}  {}",
            format_bytes(f.size),
            if f.is_directory { "DIR " } else { "FILE" },
            f.name
        );
    }
    println!(
        "\nTotal: {} -> {} ({:.2}x)",
        format_bytes(total_uncomp),
        format_bytes(comp_size),
        total_uncomp as f64 / comp_size.max(1) as f64
    );
    Ok(())
}

pub fn test_7z(archive_path: &Path, tracker: Option<&Arc<ProgressTracker>>) -> Result<usize> {
    let mut reader = ArchiveReader::open(archive_path, Password::empty())?;
    reader.set_thread_count(rayon::current_num_threads().clamp(1, 32) as u32);
    let total_uncomp: u64 = reader.archive().files.iter().map(|f| f.size).sum();
    let total_files = reader.archive().files.len();
    if let Some(tr) = tracker {
        tr.total_bytes.store(total_uncomp, Ordering::Relaxed);
        tr.total_files.store(total_files, Ordering::Relaxed);
    }
    let mut count = 0usize;
    let mut total_bytes = 0u64;
    reader.for_each_entries(|entry, r| {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                return Err(sevenz_rust2::Error::Other("cancelled".into()));
            }
        }
        count += 1;
        if !entry.is_directory {
            let mut pr = ProgressReader::new(r, tracker.cloned());
            total_bytes += io::copy(&mut pr, &mut io::sink())?;
        }
        if let Some(tr) = tracker {
            tr.inc_files();
        }
        Ok(true)
    })?;
    println!(
        "OK: {count} entries verified ({} uncompressed)",
        format_bytes(total_bytes)
    );
    Ok(count)
}
