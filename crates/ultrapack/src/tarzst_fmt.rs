use crate::scanner::{
    ArchiveEntryInfo, Level, ProgressReader, ProgressTracker, ScannedFile, format_bytes,
    resolve_extract_dir, safe_join,
};
use anyhow::{Context, Result, bail};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub fn pack_tar_zst(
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

    // IMPORTANT: Keep window_log <= 27 (levels 1..=19 stay <= 27 by default)
    // so Windows 11 built-in tar.exe and Explorer can open the archive natively.
    let zstd_level = match level {
        Level::Fast => 6,
        Level::Balanced => 15,
        Level::Max => 19,
    };

    let res = (|| -> Result<u64> {
        let out_file = BufWriter::with_capacity(4 * 1024 * 1024, File::create(out_path)?);
        let mut enc = zstd::stream::Encoder::new(out_file, zstd_level)
            .context("failed to initialize zstd encoder")?;
        let threads = rayon::current_num_threads().clamp(1, 32) as u32;
        let _ = enc.multithread(threads);
        let _ = enc.window_log(24); // 16 MiB window: fast decode & guaranteed Win11 tar.exe compat

        {
            let mut tar_builder = tar::Builder::new(&mut enc);
            tar_builder.mode(tar::HeaderMode::Deterministic);
            for f in files {
                if let Some(tr) = tracker {
                    if tr.is_cancelled() {
                        bail!("cancelled");
                    }
                }
                let mut src = ProgressReader::new(
                    File::open(&f.full_path)
                        .with_context(|| format!("failed to open {}", f.full_path.display()))?,
                    tracker.cloned(),
                );

                // Emit POSIX PAX `path` header (UTF-8) so Windows 11 tar.exe decodes Cyrillic properly
                let mut pax = Vec::new();
                let push_pax = |buf: &mut Vec<u8>, key: &str, val: &str| {
                    let body = format!(" {key}={val}\n");
                    let mut len = body.len() + 2;
                    loop {
                        let s = format!("{len}{body}");
                        if s.len() == len {
                            buf.extend_from_slice(s.as_bytes());
                            break;
                        }
                        len = s.len();
                    }
                };
                push_pax(&mut pax, "path", &f.rel_path);
                let mut pax_hdr = tar::Header::new_ustar();
                pax_hdr.set_entry_type(tar::EntryType::XHeader);
                pax_hdr.set_size(pax.len() as u64);
                pax_hdr.set_mode(0o644);
                let _ = pax_hdr.set_path("PaxHeader/entry");
                pax_hdr.set_cksum();
                tar_builder
                    .append(&pax_hdr, pax.as_slice())
                    .with_context(|| format!("failed to append PAX header for {}", f.rel_path))?;

                let mut header = tar::Header::new_ustar();
                header.set_size(f.size);
                header.set_mode(0o644);
                if let Some(st) = f.modified {
                    if let Ok(d) = st.duration_since(std::time::UNIX_EPOCH) {
                        header.set_mtime(d.as_secs());
                    }
                }
                header.set_entry_type(tar::EntryType::Regular);
                let fallback_name: String = f
                    .rel_path
                    .chars()
                    .map(|c| if c.is_ascii() { c } else { '_' })
                    .take(99)
                    .collect();
                header.set_path(&fallback_name).ok();
                header.set_cksum();
                tar_builder
                    .append(&header, &mut src)
                    .with_context(|| format!("failed to append {} to tar.zst", f.rel_path))?;

                if let Some(tr) = tracker {
                    tr.inc_files();
                }
            }
            tar_builder.finish().context("failed to finish tar stream")?;
        }

        let mut bw = enc.finish().context("failed to finish zstd stream")?;
        bw.flush()?;
        drop(bw);
        Ok(fs::metadata(out_path)?.len())
    })();

    if res.is_err() && tracker.is_some_and(|t| t.is_cancelled()) {
        let _ = fs::remove_file(out_path);
    }
    res
}

pub fn unpack_tar_zst(
    archive_path: &Path,
    out_override: Option<&Path>,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<PathBuf> {
    // First pass: collect entry names for smart anti-double-folder extraction
    let (names, total_uncomp) = collect_tar_zst_meta(archive_path, tracker)?;
    if let Some(tr) = tracker {
        tr.total_bytes.store(total_uncomp, Ordering::Relaxed);
        tr.total_files.store(names.len(), Ordering::Relaxed);
    }
    let dest_root = resolve_extract_dir(archive_path, out_override, &names);
    fs::create_dir_all(&dest_root)?;

    let file = BufReader::with_capacity(2 * 1024 * 1024, File::open(archive_path)?);
    let dec = zstd::stream::Decoder::new(file)?;
    let mut archive = tar::Archive::new(dec);

    for entry in archive.entries()? {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        let mut entry = entry?;
        let raw_name = entry.path()?.to_string_lossy().into_owned();
        let target = safe_join(&dest_root, &raw_name)?;
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&target)?;
            if let Some(tr) = tracker {
                tr.inc_files();
            }
            continue;
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        let mut out_f = File::create(&target)?;
        let mut pr = ProgressReader::new(&mut entry, tracker.cloned());
        io::copy(&mut pr, &mut out_f)?;
        if let Some(tr) = tracker {
            tr.inc_files();
        }
    }

    Ok(dest_root)
}

fn collect_tar_zst_meta(
    archive_path: &Path,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<(Vec<String>, u64)> {
    let file = BufReader::with_capacity(2 * 1024 * 1024, File::open(archive_path)?);
    let dec = zstd::stream::Decoder::new(file)?;
    let mut archive = tar::Archive::new(dec);
    let mut names = Vec::new();
    let mut total = 0u64;
    for entry in archive.entries()? {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        let entry = entry?;
        total += entry.size();
        names.push(entry.path()?.to_string_lossy().into_owned());
    }
    Ok((names, total))
}

pub fn list_entries_tar_zst(archive_path: &Path) -> Result<Vec<ArchiveEntryInfo>> {
    let file = BufReader::with_capacity(2 * 1024 * 1024, File::open(archive_path)?);
    let dec = zstd::stream::Decoder::new(file)?;
    let mut archive = tar::Archive::new(dec);
    let mut out = Vec::new();
    for entry in archive.entries()? {
        let entry = entry?;
        out.push(ArchiveEntryInfo {
            name: entry.path()?.to_string_lossy().into_owned(),
            size: entry.size(),
            compressed_size: None,
            is_dir: entry.header().entry_type().is_dir(),
        });
    }
    Ok(out)
}

pub fn list_tar_zst(archive_path: &Path) -> Result<()> {
    let file = BufReader::with_capacity(2 * 1024 * 1024, File::open(archive_path)?);
    let dec = zstd::stream::Decoder::new(file)?;
    let mut archive = tar::Archive::new(dec);
    let mut count = 0usize;
    let mut total_uncomp = 0u64;
    let comp_size = fs::metadata(archive_path)?.len();

    println!("Format: TAR.ZST");
    for entry in archive.entries()? {
        let entry = entry?;
        let sz = entry.size();
        total_uncomp += sz;
        count += 1;
        println!(
            "{:>10}  {}  {}",
            format_bytes(sz),
            if entry.header().entry_type().is_dir() {
                "DIR "
            } else {
                "FILE"
            },
            entry.path()?.display()
        );
    }
    println!(
        "\nEntries: {count} | Total: {} -> {} ({:.2}x)",
        format_bytes(total_uncomp),
        format_bytes(comp_size),
        total_uncomp as f64 / comp_size.max(1) as f64
    );
    Ok(())
}

pub fn test_tar_zst(
    archive_path: &Path,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<usize> {
    let comp_size = fs::metadata(archive_path)?.len();
    if let Some(tr) = tracker {
        tr.total_bytes.store(comp_size, Ordering::Relaxed);
    }
    let file = BufReader::with_capacity(2 * 1024 * 1024, File::open(archive_path)?);
    let pr_file = ProgressReader::new(file, tracker.cloned());
    let dec = zstd::stream::Decoder::new(pr_file)?;
    let mut archive = tar::Archive::new(dec);
    let mut count = 0usize;
    let mut total_bytes = 0u64;
    for entry in archive.entries()? {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        let mut entry = entry?;
        count += 1;
        if !entry.header().entry_type().is_dir() {
            total_bytes += io::copy(&mut entry, &mut io::sink())?;
        }
        if let Some(tr) = tracker {
            tr.inc_files();
        }
    }
    println!(
        "OK: {count} entries verified ({} uncompressed)",
        format_bytes(total_bytes)
    );
    Ok(count)
}
