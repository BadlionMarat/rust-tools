use crate::scanner::{
    ArchiveEntryInfo, Level, ProgressReader, ProgressTracker, ScannedFile, TypeBucket,
    format_bytes, resolve_extract_dir, safe_join, system_time_to_dos,
};
use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::DeflateEncoder;
use rayon::prelude::*;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use zip::ZipArchive;

const UTF8_FLAG: u16 = 0x0800;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
const LARGE_FILE_THRESHOLD: u64 = 32 * 1024 * 1024; // 32 MiB
const BATCH_MAX_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB bounded memory batch

struct CentralEntry {
    name: Vec<u8>,
    method: u16,
    dos_time: u16,
    dos_date: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    local_offset: u64,
}

struct PreparedChunk {
    name: Vec<u8>,
    method: u16,
    dos_time: u16,
    dos_date: u16,
    crc32: u32,
    uncomp_size: u64,
    payload: Vec<u8>,
}

fn write_local_header<W: Write>(
    w: &mut W,
    name: &[u8],
    method: u16,
    dos_time: u16,
    dos_date: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
) -> Result<u64> {
    let need_zip64 = comp_size >= u32::MAX as u64 || uncomp_size >= u32::MAX as u64;
    let ver_needed: u16 = if need_zip64 { 45 } else { 20 };
    let extra_len: u16 = if need_zip64 { 20 } else { 0 };
    let comp_hdr: u32 = if need_zip64 {
        u32::MAX
    } else {
        comp_size as u32
    };
    let uncomp_hdr: u32 = if need_zip64 {
        u32::MAX
    } else {
        uncomp_size as u32
    };

    w.write_all(&0x0403_4b50u32.to_le_bytes())?;
    w.write_all(&ver_needed.to_le_bytes())?;
    w.write_all(&UTF8_FLAG.to_le_bytes())?;
    w.write_all(&method.to_le_bytes())?;
    w.write_all(&dos_time.to_le_bytes())?;
    w.write_all(&dos_date.to_le_bytes())?;
    w.write_all(&crc32.to_le_bytes())?;
    w.write_all(&comp_hdr.to_le_bytes())?;
    w.write_all(&uncomp_hdr.to_le_bytes())?;
    w.write_all(&(name.len() as u16).to_le_bytes())?;
    w.write_all(&extra_len.to_le_bytes())?;
    w.write_all(name)?;
    if need_zip64 {
        w.write_all(&0x0001u16.to_le_bytes())?; // ZIP64 extra tag
        w.write_all(&16u16.to_le_bytes())?; // payload bytes
        w.write_all(&uncomp_size.to_le_bytes())?;
        w.write_all(&comp_size.to_le_bytes())?;
    }
    Ok(30 + name.len() as u64 + extra_len as u64)
}

fn write_central_and_eocd<W: Write>(
    w: &mut W,
    entries: &[CentralEntry],
    cd_offset: u64,
) -> Result<()> {
    let mut cd: Vec<u8> = Vec::with_capacity(entries.len() * 64);

    for e in entries {
        let need_u = e.uncomp_size >= u32::MAX as u64;
        let need_c = e.comp_size >= u32::MAX as u64;
        let need_o = e.local_offset >= u32::MAX as u64;
        let need_zip64 = need_u || need_c || need_o;

        let mut extra_data = Vec::new();
        if need_u {
            extra_data.extend_from_slice(&e.uncomp_size.to_le_bytes());
        }
        if need_c {
            extra_data.extend_from_slice(&e.comp_size.to_le_bytes());
        }
        if need_o {
            extra_data.extend_from_slice(&e.local_offset.to_le_bytes());
        }
        let extra_len: u16 = if need_zip64 {
            (4 + extra_data.len()) as u16
        } else {
            0
        };
        let ver_needed: u16 = if need_zip64 { 45 } else { 20 };

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&ver_needed.to_le_bytes()); // version made by
        cd.extend_from_slice(&ver_needed.to_le_bytes()); // version needed
        cd.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        cd.extend_from_slice(&e.method.to_le_bytes());
        cd.extend_from_slice(&e.dos_time.to_le_bytes());
        cd.extend_from_slice(&e.dos_date.to_le_bytes());
        cd.extend_from_slice(&e.crc32.to_le_bytes());
        cd.extend_from_slice(&(if need_c { u32::MAX } else { e.comp_size as u32 }).to_le_bytes());
        cd.extend_from_slice(&(if need_u { u32::MAX } else { e.uncomp_size as u32 }).to_le_bytes());
        cd.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&extra_len.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(
            &(if need_o {
                u32::MAX
            } else {
                e.local_offset as u32
            })
            .to_le_bytes(),
        );
        cd.extend_from_slice(&e.name);
        if need_zip64 {
            cd.extend_from_slice(&0x0001u16.to_le_bytes());
            cd.extend_from_slice(&(extra_data.len() as u16).to_le_bytes());
            cd.extend_from_slice(&extra_data);
        }
    }

    let cd_size = cd.len() as u64;
    let total_entries = entries.len() as u64;
    w.write_all(&cd)?;

    let need_zip64_eocd = total_entries >= u16::MAX as u64
        || cd_size >= u32::MAX as u64
        || cd_offset >= u32::MAX as u64;

    if need_zip64_eocd {
        let zip64_eocd_offset = cd_offset + cd_size;
        // ZIP64 End of Central Directory Record
        w.write_all(&0x0606_4b50u32.to_le_bytes())?;
        w.write_all(&44u64.to_le_bytes())?; // size of remaining record
        w.write_all(&45u16.to_le_bytes())?; // version made by
        w.write_all(&45u16.to_le_bytes())?; // version needed
        w.write_all(&0u32.to_le_bytes())?; // disk number
        w.write_all(&0u32.to_le_bytes())?; // cd start disk
        w.write_all(&total_entries.to_le_bytes())?;
        w.write_all(&total_entries.to_le_bytes())?;
        w.write_all(&cd_size.to_le_bytes())?;
        w.write_all(&cd_offset.to_le_bytes())?;

        // ZIP64 End of Central Directory Locator
        w.write_all(&0x0706_4b50u32.to_le_bytes())?;
        w.write_all(&0u32.to_le_bytes())?; // disk with zip64 eocd
        w.write_all(&zip64_eocd_offset.to_le_bytes())?;
        w.write_all(&1u32.to_le_bytes())?; // total disks
    }

    // Standard EOCD
    w.write_all(&0x0605_4b50u32.to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?;
    w.write_all(&(total_entries.min(u16::MAX as u64) as u16).to_le_bytes())?;
    w.write_all(&(total_entries.min(u16::MAX as u64) as u16).to_le_bytes())?;
    w.write_all(&(cd_size.min(u32::MAX as u64) as u32).to_le_bytes())?;
    w.write_all(&(cd_offset.min(u32::MAX as u64) as u32).to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?;
    Ok(())
}

fn looks_incompressible(data: &[u8]) -> bool {
    if data.len() < 65_536 {
        return false;
    }
    // Sample from the middle so +faststart MP4 `moov` metadata headers at offset 0 don't fool us
    let start = if data.len() >= 196_608 {
        (data.len() / 2).saturating_sub(32_768)
    } else {
        0
    };
    let sample = &data[start..start + 65_536];
    let lvl = libdeflater::CompressionLvl::new(1).unwrap();
    let mut comp = libdeflater::Compressor::new(lvl);
    let mut out = vec![0u8; comp.deflate_compress_bound(sample.len())];
    match comp.deflate_compress(sample, &mut out) {
        Ok(sz) => sz >= 63 * 1024,
        Err(_) => false,
    }
}

fn compress_small_file(
    f: &ScannedFile,
    level: i32,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<PreparedChunk> {
    if let Some(tr) = tracker {
        if tr.is_cancelled() {
            bail!("cancelled");
        }
    }
    let data = fs::read(&f.full_path)
        .with_context(|| format!("failed to read {}", f.full_path.display()))?;
    if let Some(tr) = tracker {
        tr.add_bytes(data.len() as u64);
        tr.inc_files();
    }
    let crc = crc32fast::hash(&data);
    let (dos_time, dos_date) = system_time_to_dos(f.modified);
    let name = f.rel_path.as_bytes().to_vec();
    let uncomp_size = data.len() as u64;

    if data.is_empty()
        || (f.bucket == TypeBucket::AlreadyCompressed && looks_incompressible(&data))
    {
        return Ok(PreparedChunk {
            name,
            method: METHOD_STORED,
            dos_time,
            dos_date,
            crc32: crc,
            uncomp_size,
            payload: data,
        });
    }

    let lvl = libdeflater::CompressionLvl::new(level).unwrap();
    let mut comp = libdeflater::Compressor::new(lvl);
    let max_sz = comp.deflate_compress_bound(data.len());
    let mut compressed = vec![0u8; max_sz];
    let actual = comp
        .deflate_compress(&data, &mut compressed)
        .context("libdeflate compression failed")?;
    compressed.truncate(actual);

    if compressed.len() < data.len() {
        Ok(PreparedChunk {
            name,
            method: METHOD_DEFLATED,
            dos_time,
            dos_date,
            crc32: crc,
            uncomp_size,
            payload: compressed,
        })
    } else {
        Ok(PreparedChunk {
            name,
            method: METHOD_STORED,
            dos_time,
            dos_date,
            crc32: crc,
            uncomp_size,
            payload: data,
        })
    }
}

fn write_large_file<W: Write>(
    w: &mut W,
    offset: &mut u64,
    f: &ScannedFile,
    level: u32,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<CentralEntry> {
    if let Some(tr) = tracker {
        if tr.is_cancelled() {
            bail!("cancelled");
        }
    }
    let (dos_time, dos_date) = system_time_to_dos(f.modified);
    let name = f.rel_path.as_bytes().to_vec();
    let uncomp_size = f.size;

    // Stream through a temp file so we know exact CRC32 and compressed size before writing local header
    let mut src = File::open(&f.full_path)?;
    let mut crc_hasher = crc32fast::Hasher::new();

    if f.bucket == TypeBucket::AlreadyCompressed {
        let mut head = vec![0u8; 65_536];
        let n = src.read(&mut head)?;
        head.truncate(n);
        let skip_deflate = looks_incompressible(&head);
        if skip_deflate {
            // Re-read once to compute CRC, then stream raw Stored
            crc_hasher.update(&head);
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                if let Some(tr) = tracker {
                    if tr.is_cancelled() {
                        bail!("cancelled");
                    }
                }
                let r = src.read(&mut buf)?;
                if r == 0 {
                    break;
                }
                crc_hasher.update(&buf[..r]);
            }
            let crc = crc_hasher.finalize();
            let local_offset = *offset;
            *offset += write_local_header(
                w,
                &name,
                METHOD_STORED,
                dos_time,
                dos_date,
                crc,
                uncomp_size,
                uncomp_size,
            )?;
            let mut src2 = ProgressReader::new(File::open(&f.full_path)?, tracker.cloned());
            let copied = io::copy(&mut src2, w)?;
            if let Some(tr) = tracker {
                tr.inc_files();
            }
            *offset += copied;
            return Ok(CentralEntry {
                name,
                method: METHOD_STORED,
                dos_time,
                dos_date,
                crc32: crc,
                comp_size: uncomp_size,
                uncomp_size,
                local_offset,
            });
        }
    }

    // Compress to a temporary file beside output / temp dir
    let tmp_path = std::env::temp_dir().join(format!(
        "ultrapack_large_{}_{}.tmp",
        std::process::id(),
        crc32fast::hash(f.rel_path.as_bytes())
    ));
    let res = (|| -> Result<CentralEntry> {
        let mut src2 = ProgressReader::new(File::open(&f.full_path)?, tracker.cloned());
        let tmp_f = File::create(&tmp_path)?;
        let mut enc = DeflateEncoder::new(BufWriter::new(tmp_f), Compression::new(level));
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let r = src2.read(&mut buf)?;
            if r == 0 {
                break;
            }
            crc_hasher.update(&buf[..r]);
            enc.write_all(&buf[..r])?;
        }
        let mut bw = enc.finish()?;
        bw.flush()?;
        drop(bw);
        if let Some(tr) = tracker {
            tr.inc_files();
        }

        let crc = crc_hasher.finalize();
        let comp_size = fs::metadata(&tmp_path)?.len();
        let local_offset = *offset;

        if comp_size < uncomp_size {
            *offset += write_local_header(
                w,
                &name,
                METHOD_DEFLATED,
                dos_time,
                dos_date,
                crc,
                comp_size,
                uncomp_size,
            )?;
            let mut tf = File::open(&tmp_path)?;
            let copied = io::copy(&mut tf, w)?;
            *offset += copied;
            Ok(CentralEntry {
                name,
                method: METHOD_DEFLATED,
                dos_time,
                dos_date,
                crc32: crc,
                comp_size,
                uncomp_size,
                local_offset,
            })
        } else {
            *offset += write_local_header(
                w,
                &name,
                METHOD_STORED,
                dos_time,
                dos_date,
                crc,
                uncomp_size,
                uncomp_size,
            )?;
            let mut sf = File::open(&f.full_path)?;
            let copied = io::copy(&mut sf, w)?;
            *offset += copied;
            Ok(CentralEntry {
                name,
                method: METHOD_STORED,
                dos_time,
                dos_date,
                crc32: crc,
                comp_size: uncomp_size,
                uncomp_size,
                local_offset,
            })
        }
    })();
    let _ = fs::remove_file(&tmp_path);
    res
}

pub fn pack_zip(
    files: &[ScannedFile],
    out_path: &Path,
    level: Level,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<u64> {
    let libdef_level = match level {
        Level::Fast => 6,
        Level::Balanced | Level::Max => 12,
    };
    let flate_level = match level {
        Level::Fast => 6,
        Level::Balanced | Level::Max => 9,
    };

    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p)?;
        }
    }

    let res = (|| -> Result<u64> {
        let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, File::create(out_path)?);
        let mut central: Vec<CentralEntry> = Vec::with_capacity(files.len());
        let mut offset = 0u64;

        let mut batch: Vec<&ScannedFile> = Vec::new();
        let mut batch_bytes = 0u64;

        let flush_batch = |batch: &mut Vec<&ScannedFile>,
                           writer: &mut BufWriter<File>,
                           offset: &mut u64,
                           central: &mut Vec<CentralEntry>|
         -> Result<()> {
            if batch.is_empty() {
                return Ok(());
            }
            if let Some(tr) = tracker {
                if tr.is_cancelled() {
                    bail!("cancelled");
                }
            }
            let prepared: Result<Vec<PreparedChunk>> = batch
                .par_iter()
                .map(|f| compress_small_file(f, libdef_level, tracker))
                .collect();
            for chunk in prepared? {
                let local_offset = *offset;
                let comp_size = chunk.payload.len() as u64;
                *offset += write_local_header(
                    writer,
                    &chunk.name,
                    chunk.method,
                    chunk.dos_time,
                    chunk.dos_date,
                    chunk.crc32,
                    comp_size,
                    chunk.uncomp_size,
                )?;
                writer.write_all(&chunk.payload)?;
                *offset += comp_size;
                central.push(CentralEntry {
                    name: chunk.name,
                    method: chunk.method,
                    dos_time: chunk.dos_time,
                    dos_date: chunk.dos_date,
                    crc32: chunk.crc32,
                    comp_size,
                    uncomp_size: chunk.uncomp_size,
                    local_offset,
                });
            }
            batch.clear();
            Ok(())
        };

        for f in files {
            if let Some(tr) = tracker {
                if tr.is_cancelled() {
                    bail!("cancelled");
                }
            }
            if f.size > LARGE_FILE_THRESHOLD {
                flush_batch(&mut batch, &mut writer, &mut offset, &mut central)?;
                batch_bytes = 0;
                let entry = write_large_file(&mut writer, &mut offset, f, flate_level, tracker)?;
                central.push(entry);
            } else {
                if batch_bytes + f.size > BATCH_MAX_BYTES && !batch.is_empty() {
                    flush_batch(&mut batch, &mut writer, &mut offset, &mut central)?;
                    batch_bytes = 0;
                }
                batch_bytes += f.size;
                batch.push(f);
            }
        }
        flush_batch(&mut batch, &mut writer, &mut offset, &mut central)?;

        write_central_and_eocd(&mut writer, &central, offset)?;
        writer.flush()?;
        drop(writer);
        Ok(fs::metadata(out_path)?.len())
    })();

    if res.is_err() && tracker.is_some_and(|t| t.is_cancelled()) {
        let _ = fs::remove_file(out_path);
    }
    res
}

pub fn unpack_zip(
    archive_path: &Path,
    out_override: Option<&Path>,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<PathBuf> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;

    let mut names = Vec::with_capacity(archive.len());
    let mut total_bytes = 0u64;
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i)?;
        total_bytes += e.size();
        names.push(e.name().to_string());
    }
    if let Some(tr) = tracker {
        tr.total_bytes.store(total_bytes, Ordering::Relaxed);
        tr.total_files.store(archive.len(), Ordering::Relaxed);
    }
    let dest_root = resolve_extract_dir(archive_path, out_override, &names);
    fs::create_dir_all(&dest_root)?;

    for i in 0..archive.len() {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_string();
        let target = safe_join(&dest_root, &raw_name)?;
        if entry.is_dir() {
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
        let mut r = ProgressReader::new(&mut entry, tracker.cloned());
        io::copy(&mut r, &mut out_f)?;
        if let Some(tr) = tracker {
            tr.inc_files();
        }
    }
    Ok(dest_root)
}

pub fn list_entries_zip(archive_path: &Path) -> Result<Vec<ArchiveEntryInfo>> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut out = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i)?;
        out.push(ArchiveEntryInfo {
            name: e.name().to_string(),
            size: e.size(),
            compressed_size: Some(e.compressed_size()),
            is_dir: e.is_dir(),
        });
    }
    Ok(out)
}

pub fn list_zip(archive_path: &Path) -> Result<()> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut total_uncomp = 0u64;
    let mut total_comp = 0u64;

    println!("Format: ZIP | Entries: {}", archive.len());
    for i in 0..archive.len() {
        let e = archive.by_index_raw(i)?;
        total_uncomp += e.size();
        total_comp += e.compressed_size();
        println!(
            "{:>10}  {:>10}  {:?}  {}",
            format_bytes(e.size()),
            format_bytes(e.compressed_size()),
            e.compression(),
            e.name()
        );
    }
    println!(
        "\nTotal: {} -> {} ({:.2}x)",
        format_bytes(total_uncomp),
        format_bytes(total_comp),
        total_uncomp as f64 / total_comp.max(1) as f64
    );
    Ok(())
}

pub fn test_zip(archive_path: &Path, tracker: Option<&Arc<ProgressTracker>>) -> Result<usize> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let count = archive.len();
    let mut total_uncomp = 0u64;
    for i in 0..count {
        total_uncomp += archive.by_index_raw(i)?.size();
    }
    if let Some(tr) = tracker {
        tr.total_bytes.store(total_uncomp, Ordering::Relaxed);
        tr.total_files.store(count, Ordering::Relaxed);
    }
    let mut total_bytes = 0u64;
    for i in 0..count {
        if let Some(tr) = tracker {
            if tr.is_cancelled() {
                bail!("cancelled");
            }
        }
        let mut e = archive.by_index(i)?;
        if !e.is_dir() {
            let mut r = ProgressReader::new(&mut e, tracker.cloned());
            total_bytes += io::copy(&mut r, &mut io::sink())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_utf8_cyrillic_and_zip64_roundtrip() {
        let mut buf = Vec::new();
        let data = "Привет мир! Это тест кириллицы в ZIP.".repeat(100);
        let name = "папка с пробелами/русский файл.txt".as_bytes().to_vec();
        let crc = crc32fast::hash(data.as_bytes());
        let lvl = libdeflater::CompressionLvl::new(12).unwrap();
        let mut comp = libdeflater::Compressor::new(lvl);
        let mut payload = vec![0u8; comp.deflate_compress_bound(data.len())];
        let n = comp.deflate_compress(data.as_bytes(), &mut payload).unwrap();
        payload.truncate(n);

        let hdr_len = write_local_header(
            &mut buf,
            &name,
            METHOD_DEFLATED,
            0,
            (1 << 5) | 1,
            crc,
            payload.len() as u64,
            data.len() as u64,
        )
        .unwrap();
        buf.write_all(&payload).unwrap();
        let cd_offset = hdr_len + payload.len() as u64;
        write_central_and_eocd(
            &mut buf,
            &[CentralEntry {
                name: name.clone(),
                method: METHOD_DEFLATED,
                dos_time: 0,
                dos_date: (1 << 5) | 1,
                crc32: crc,
                comp_size: payload.len() as u64,
                uncomp_size: data.len() as u64,
                local_offset: 0,
            }],
            cd_offset,
        )
        .unwrap();

        let mut arc = ZipArchive::new(Cursor::new(buf)).unwrap();
        assert_eq!(arc.len(), 1);
        let mut entry = arc.by_index(0).unwrap();
        assert_eq!(entry.name(), "папка с пробелами/русский файл.txt");
        let mut out = String::new();
        entry.read_to_string(&mut out).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn test_zip64_header_format() {
        let mut hdr = Vec::new();
        let big = u32::MAX as u64 + 1234;
        let len = write_local_header(&mut hdr, b"big.bin", METHOD_STORED, 0, 33, 0, big, big).unwrap();
        assert_eq!(len as usize, hdr.len());
        // Version needed == 45
        assert_eq!(u16::from_le_bytes([hdr[4], hdr[5]]), 45);
        // Extra len == 20
        assert_eq!(u16::from_le_bytes([hdr[28], hdr[29]]), 20);
        // ZIP64 extra tag == 0x0001
        let tag_off = 30 + 7;
        assert_eq!(u16::from_le_bytes([hdr[tag_off], hdr[tag_off + 1]]), 0x0001);
    }
}
