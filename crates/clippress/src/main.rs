mod encode;
mod gui;
mod probe;
mod share;
mod watch;

use anyhow::Result;
use clap::{Parser, Subcommand};
use encode::{EncodeOptions, EncodeOutcome, Encoder, Quality, encode_file};
use probe::{default_replay_dirs, discover_videos, find_tools, format_bytes, probe_video};
use share::{ShareTarget, share_clip};
use std::path::PathBuf;
use watch::run_watch;

#[derive(Parser)]
#[command(
    name = "clippress",
    about = "Hardware-accelerated replay compressor (AMD AMF hevc_amf / av1_amf + x265) preserving FPS and timestamps"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Open minimalist graphical interface
    Gui,
    /// Scan replay folders and report codecs, sizes, and estimated savings
    Scan {
        /// Directories or video files (defaults to CLIPPRESS_DIRS, %LOCALAPPDATA%\ClipPress\dirs.txt, or Windows Videos)
        paths: Vec<PathBuf>,
    },
    /// Compress videos safely (temp file -> ffprobe check -> timestamps -> Recycle Bin)
    Compress {
        /// Directories or video files (defaults to CLIPPRESS_DIRS, %LOCALAPPDATA%\ClipPress\dirs.txt, or Windows Videos)
        paths: Vec<PathBuf>,
        #[arg(long, value_enum, default_value_t = Encoder::HevcAmf)]
        encoder: Encoder,
        #[arg(long, value_enum, default_value_t = Quality::Balanced)]
        quality: Quality,
        /// Optional FPS cap (by default original FPS e.g. 120 fps is preserved)
        #[arg(long)]
        max_fps: Option<u32>,
        /// Write compressed files into a separate directory instead of replacing in-place
        #[arg(long)]
        out_dir: Option<PathBuf>,
        /// Keep originals renamed as *.orig.mp4 instead of moving to Recycle Bin
        #[arg(long)]
        keep_original: bool,
        /// Re-encode even if already HEVC/AV1 or savings < 5%
        #[arg(long)]
        force: bool,
        /// Show what would be done without encoding
        #[arg(long)]
        dry_run: bool,
    },
    /// Encode a single clip to fit Discord (<10 MB) or Telegram (<50 MB) and copy to clipboard
    Share {
        file: PathBuf,
        #[arg(long, value_enum, default_value_t = ShareTarget::Discord)]
        target: ShareTarget,
        /// Custom maximum size in MB
        #[arg(long)]
        max_mb: Option<f64>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Do not copy resulting file to clipboard
        #[arg(long)]
        no_clipboard: bool,
    },
    /// Watch replay folders and auto-compress new clips when no game is running
    Watch {
        paths: Vec<PathBuf>,
        #[arg(long, default_value_t = 10)]
        poll_secs: u64,
        #[arg(long, value_enum, default_value_t = Encoder::HevcAmf)]
        encoder: Encoder,
        #[arg(long, value_enum, default_value_t = Quality::Balanced)]
        quality: Quality,
        #[arg(long)]
        max_fps: Option<u32>,
        #[arg(long)]
        keep_original: bool,
        /// Extra process executable names to pause encoding for (e.g. game.exe)
        #[arg(long)]
        pause_on: Vec<String>,
    },
}

fn resolve_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    if paths.is_empty() {
        default_replay_dirs()
    } else {
        paths
    }
}

fn main() -> Result<()> {
    let raw_args_len = std::env::args().len();
    let cli = Cli::parse();

    let command = match cli.command {
        None => return gui::run_gui(raw_args_len == 1),
        Some(Commands::Gui) => return gui::run_gui(false),
        Some(cmd) => cmd,
    };

    let tools = find_tools()?;

    match command {
        Commands::Gui => unreachable!(),
        Commands::Scan { paths } => {
            let dirs = resolve_paths(paths);
            let files = discover_videos(&dirs);
            if files.is_empty() {
                println!("No video files found.");
                return Ok(());
            }
            let mut total_bytes = 0u64;
            let mut est_total = 0u64;
            let mut to_compress = 0usize;
            for (_, path) in &files {
                match probe_video(&tools, path) {
                    Ok(info) => {
                        let est = info.estimated_compressed_bytes();
                        total_bytes += info.size_bytes;
                        est_total += est;
                        let tag = if info.is_already_efficient() {
                            "OK  "
                        } else {
                            to_compress += 1;
                            "H264"
                        };
                        println!(
                            "[{tag}] {:>9} | {:<4} | {}x{} {:>5.1}fps | {:>6.1}s | {}",
                            format_bytes(info.size_bytes),
                            info.video_codec,
                            info.width,
                            info.height,
                            info.fps,
                            info.duration_secs,
                            path.display()
                        );
                    }
                    Err(e) => eprintln!("[ERR ] {} : {e:#}", path.display()),
                }
            }
            let savings = total_bytes.saturating_sub(est_total);
            println!(
                "\nFound {} videos ({} candidates to compress) | Total: {} | Estimated after HEVC: {} (save ~{})",
                files.len(),
                to_compress,
                format_bytes(total_bytes),
                format_bytes(est_total),
                format_bytes(savings)
            );
        }
        Commands::Compress {
            paths,
            encoder,
            quality,
            max_fps,
            out_dir,
            keep_original,
            force,
            dry_run,
        } => {
            let dirs = resolve_paths(paths);
            let files = discover_videos(&dirs);
            if files.is_empty() {
                println!("No video files found.");
                return Ok(());
            }
            let opts = EncodeOptions {
                encoder,
                quality,
                max_fps,
                out_dir,
                keep_original,
                force,
                allow_larger: force,
                dry_run,
            };
            let mut total_orig = 0u64;
            let mut total_new = 0u64;
            let mut encoded_count = 0usize;
            let mut skipped_count = 0usize;
            let mut failed_count = 0usize;

            for (idx, (root, path)) in files.iter().enumerate() {
                print!("[{}/{}] {} ... ", idx + 1, files.len(), path.display());
                match encode_file(&tools, root, path, &opts) {
                    Ok(EncodeOutcome::Encoded {
                        orig_bytes,
                        new_bytes,
                        elapsed_secs,
                        ..
                    }) => {
                        encoded_count += 1;
                        total_orig += orig_bytes;
                        total_new += new_bytes;
                        let ratio = orig_bytes as f64 / new_bytes.max(1) as f64;
                        println!(
                            "OK {} -> {} ({:.2}x, {:.1}s)",
                            format_bytes(orig_bytes),
                            format_bytes(new_bytes),
                            ratio,
                            elapsed_secs
                        );
                    }
                    Ok(EncodeOutcome::Skipped(reason)) => {
                        skipped_count += 1;
                        println!("SKIP ({reason})");
                    }
                    Err(e) => {
                        failed_count += 1;
                        println!("ERR: {e:#}");
                    }
                }
            }
            println!(
                "\nDone: {encoded_count} encoded, {skipped_count} skipped, {failed_count} failed | Saved: {} ({} -> {})",
                format_bytes(total_orig.saturating_sub(total_new)),
                format_bytes(total_orig),
                format_bytes(total_new)
            );
        }
        Commands::Share {
            file,
            target,
            max_mb,
            out,
            no_clipboard,
        } => {
            share_clip(&tools, &file, target, max_mb, out.as_deref(), !no_clipboard)?;
        }
        Commands::Watch {
            paths,
            poll_secs,
            encoder,
            quality,
            max_fps,
            keep_original,
            pause_on,
        } => {
            let dirs = resolve_paths(paths);
            let opts = EncodeOptions {
                encoder,
                quality,
                max_fps,
                out_dir: None,
                keep_original,
                force: false,
                allow_larger: false,
                dry_run: false,
            };
            run_watch(&tools, &dirs, poll_secs, &pause_on, &opts)?;
        }
    }

    Ok(())
}
