mod context_menu;
mod gui;
mod scanner;
mod sevenz_fmt;
mod tarzst_fmt;
mod zip_fmt;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use scanner::{ArchiveEntryInfo, ArchiveFormat, Level, ProgressTracker, format_bytes, scan_inputs};
use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct PackStats {
    pub out_path: PathBuf,
    pub file_count: usize,
    pub raw_bytes: u64,
    pub comp_bytes: u64,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone)]
pub struct UnpackStats {
    pub dest_dir: PathBuf,
    pub elapsed_secs: f64,
}

#[derive(Parser)]
#[command(
    name = "ultrapack",
    about = "Universal high-efficiency archiver (.zip, .7z, .tar.zst) beating Windows built-in ZIP"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Open minimalist graphical interface (optionally pre-loading paths)
    Gui {
        /// Files, folders, or archive to pre-load in the GUI
        paths: Vec<PathBuf>,
    },
    /// Pack files or directories into a standard .zip, .7z, or .tar.zst archive
    Pack {
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(short, long, value_enum)]
        format: Option<ArchiveFormat>,
        #[arg(short, long, value_enum, default_value_t = Level::Balanced)]
        level: Level,
    },
    /// Extract a .zip, .7z, or .tar.zst archive safely (prevents double-nesting & Zip-Slip)
    Unpack {
        archive: PathBuf,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// List contents of an archive
    List { archive: PathBuf },
    /// Verify integrity of an archive by decompressing all entries in memory
    Test { archive: PathBuf },
    /// Install or remove Windows Explorer HKCU right-click menu entries
    ContextMenu {
        #[arg(value_enum)]
        action: ContextMenuAction,
    },
}

#[derive(clap::ValueEnum, Clone, Copy)]
enum ContextMenuAction {
    Install,
    Uninstall,
}

pub fn default_output_path(inputs: &[PathBuf], fmt: ArchiveFormat) -> PathBuf {
    let first = &inputs[0];
    let parent = first
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = if inputs.len() == 1 {
        first
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| {
                if first.is_file() {
                    first
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(n)
                        .to_string()
                } else {
                    n.to_string()
                }
            })
            .unwrap_or_else(|| "archive".to_string())
    } else {
        "archive".to_string()
    };
    parent.join(format!("{stem}.{}", fmt.extension()))
}

pub fn pack_core(
    inputs: &[PathBuf],
    out: Option<&Path>,
    format: Option<ArchiveFormat>,
    level: Level,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<PackStats> {
    let fmt = format
        .or_else(|| out.and_then(ArchiveFormat::from_path))
        .unwrap_or(ArchiveFormat::Zip);

    let out_path = match out {
        Some(p) => p.to_path_buf(),
        None => default_output_path(inputs, fmt),
    };

    let t0 = Instant::now();
    let files = scan_inputs(inputs)?;
    let raw_bytes: u64 = files.iter().map(|f| f.size).sum();
    if let Some(tr) = tracker {
        tr.total_bytes.store(raw_bytes, std::sync::atomic::Ordering::Relaxed);
        tr.total_files.store(files.len(), std::sync::atomic::Ordering::Relaxed);
    }

    let comp_bytes = match fmt {
        ArchiveFormat::Zip => zip_fmt::pack_zip(&files, &out_path, level, tracker)?,
        ArchiveFormat::SevenZ => sevenz_fmt::pack_7z(&files, &out_path, level, tracker)?,
        ArchiveFormat::TarZst => tarzst_fmt::pack_tar_zst(&files, &out_path, level, tracker)?,
    };

    Ok(PackStats {
        out_path,
        file_count: files.len(),
        raw_bytes,
        comp_bytes,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}

fn run_pack(
    inputs: &[PathBuf],
    out: Option<&Path>,
    format: Option<ArchiveFormat>,
    level: Level,
) -> Result<()> {
    let s = pack_core(inputs, out, format, level, None)?;
    let ratio = s.raw_bytes as f64 / s.comp_bytes.max(1) as f64;
    let speed = (s.raw_bytes as f64 / (1024.0 * 1024.0)) / s.elapsed_secs.max(0.001);
    println!(
        "OK: {} ({} files) | {} -> {} ({:.2}x) | {:.2}s ({:.1} MB/s)",
        s.out_path.display(),
        s.file_count,
        format_bytes(s.raw_bytes),
        format_bytes(s.comp_bytes),
        ratio,
        s.elapsed_secs,
        speed
    );
    Ok(())
}

pub fn unpack_core(
    archive: &Path,
    out: Option<&Path>,
    tracker: Option<&Arc<ProgressTracker>>,
) -> Result<UnpackStats> {
    let fmt = ArchiveFormat::from_path(archive)
        .ok_or_else(|| anyhow::anyhow!("unsupported archive extension: {}", archive.display()))?;
    let t0 = Instant::now();
    let dest_dir = match fmt {
        ArchiveFormat::Zip => zip_fmt::unpack_zip(archive, out, tracker)?,
        ArchiveFormat::SevenZ => sevenz_fmt::unpack_7z(archive, out, tracker)?,
        ArchiveFormat::TarZst => tarzst_fmt::unpack_tar_zst(archive, out, tracker)?,
    };
    Ok(UnpackStats {
        dest_dir,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}

fn run_unpack(archive: &Path, out: Option<&Path>) -> Result<()> {
    let s = unpack_core(archive, out, None)?;
    println!(
        "OK: extracted {} -> {} ({:.2}s)",
        archive.display(),
        s.dest_dir.display(),
        s.elapsed_secs
    );
    Ok(())
}

pub fn list_core(archive: &Path) -> Result<Vec<ArchiveEntryInfo>> {
    let fmt = ArchiveFormat::from_path(archive)
        .ok_or_else(|| anyhow::anyhow!("unsupported archive extension: {}", archive.display()))?;
    match fmt {
        ArchiveFormat::Zip => zip_fmt::list_entries_zip(archive),
        ArchiveFormat::SevenZ => sevenz_fmt::list_entries_7z(archive),
        ArchiveFormat::TarZst => tarzst_fmt::list_entries_tar_zst(archive),
    }
}

fn run_list(archive: &Path) -> Result<()> {
    let fmt = ArchiveFormat::from_path(archive)
        .ok_or_else(|| anyhow::anyhow!("unsupported archive extension: {}", archive.display()))?;
    match fmt {
        ArchiveFormat::Zip => zip_fmt::list_zip(archive),
        ArchiveFormat::SevenZ => sevenz_fmt::list_7z(archive),
        ArchiveFormat::TarZst => tarzst_fmt::list_tar_zst(archive),
    }
}

pub fn test_core(archive: &Path, tracker: Option<&Arc<ProgressTracker>>) -> Result<String> {
    let fmt = ArchiveFormat::from_path(archive)
        .ok_or_else(|| anyhow::anyhow!("unsupported archive extension: {}", archive.display()))?;
    let count = match fmt {
        ArchiveFormat::Zip => zip_fmt::test_zip(archive, tracker)?,
        ArchiveFormat::SevenZ => sevenz_fmt::test_7z(archive, tracker)?,
        ArchiveFormat::TarZst => tarzst_fmt::test_tar_zst(archive, tracker)?,
    };
    Ok(format!(
        "Архив {} цел (проверено записей: {count}).",
        archive.file_name().and_then(|n| n.to_str()).unwrap_or("")
    ))
}

fn run_test(archive: &Path) -> Result<()> {
    let fmt = ArchiveFormat::from_path(archive)
        .ok_or_else(|| anyhow::anyhow!("unsupported archive extension: {}", archive.display()))?;
    match fmt {
        ArchiveFormat::Zip => {
            zip_fmt::test_zip(archive, None)?;
        }
        ArchiveFormat::SevenZ => {
            sevenz_fmt::test_7z(archive, None)?;
        }
        ArchiveFormat::TarZst => {
            tarzst_fmt::test_tar_zst(archive, None)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let raw_args: Vec<String> = env::args().collect();

    // No arguments (e.g. double-click in Explorer) -> launch minimalist GUI
    if raw_args.len() == 1 {
        return gui::run_gui(true, Vec::new());
    }

    // Support zero-flag Drag-and-Drop onto ultrapack.exe
    if raw_args.len() == 2 {
        let arg = &raw_args[1];
        let is_sub = matches!(
            arg.as_str(),
            "gui" | "pack" | "unpack" | "list" | "test" | "context-menu" | "help" | "-h" | "--help" | "-V" | "--version"
        );
        if !is_sub {
            let p = PathBuf::from(arg);
            if p.exists() {
                if p.is_file() && ArchiveFormat::from_path(&p).is_some() {
                    return run_unpack(&p, None);
                } else {
                    return run_pack(&[p], None, Some(ArchiveFormat::Zip), Level::Balanced);
                }
            } else {
                bail!("path does not exist: {arg}");
            }
        }
    }

    let cli = Cli::parse();
    match cli.command {
        Commands::Gui { paths } => gui::run_gui(true, paths),
        Commands::Pack {
            inputs,
            out,
            format,
            level,
        } => run_pack(&inputs, out.as_deref(), format, level),
        Commands::Unpack { archive, out } => run_unpack(&archive, out.as_deref()),
        Commands::List { archive } => run_list(&archive),
        Commands::Test { archive } => run_test(&archive),
        Commands::ContextMenu { action } => match action {
            ContextMenuAction::Install => context_menu::install(),
            ContextMenuAction::Uninstall => context_menu::uninstall(),
        },
    }
}
