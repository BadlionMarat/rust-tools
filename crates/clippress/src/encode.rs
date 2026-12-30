use crate::probe::{TMP_MARKER, ToolPaths, VideoInfo, format_bytes, probe_video};
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Encoder {
    #[value(name = "hevc-amf")]
    HevcAmf,
    #[value(name = "av1-amf")]
    Av1Amf,
    #[value(name = "x265")]
    X265,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Quality {
    High,
    Balanced,
    Compact,
}

#[derive(Debug, Clone)]
pub struct EncodeOptions {
    pub encoder: Encoder,
    pub quality: Quality,
    pub max_fps: Option<u32>,
    pub out_dir: Option<PathBuf>,
    pub keep_original: bool,
    pub force: bool,
    pub allow_larger: bool,
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum EncodeOutcome {
    Encoded {
        orig_bytes: u64,
        new_bytes: u64,
        elapsed_secs: f64,
        output_path: PathBuf,
    },
    Skipped(String),
}

struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active && self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn copy_timestamps(src: &Path, dst: &Path) -> Result<()> {
    let meta = fs::metadata(src)
        .with_context(|| format!("failed to read metadata of {}", src.display()))?;
    let mut times = FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(created) = meta.created() {
        times = times.set_created(created);
    }
    let f = File::options()
        .write(true)
        .open(dst)
        .with_context(|| format!("failed to open {} to set timestamps", dst.display()))?;
    f.set_times(times)
        .with_context(|| format!("failed to apply timestamps to {}", dst.display()))?;
    Ok(())
}

fn build_temp_path(target_dir: &Path, stem: &str) -> PathBuf {
    target_dir.join(format!(".{stem}{TMP_MARKER}mp4"))
}

pub fn build_ffmpeg_args(
    input: &Path,
    output: &Path,
    info: &VideoInfo,
    opts: &EncodeOptions,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a?".into(),
    ];

    if let Some(max_fps) = opts.max_fps {
        if info.fps > max_fps as f64 + 0.5 {
            args.push("-vf".into());
            args.push(format!("fps={max_fps}"));
        }
    }

    match opts.encoder {
        Encoder::HevcAmf => {
            let lvl = match opts.quality {
                Quality::High => "23",
                Quality::Balanced => "26",
                Quality::Compact => "29",
            };
            args.extend([
                "-c:v".into(),
                "hevc_amf".into(),
                "-quality".into(),
                "high_quality".into(),
                "-rc".into(),
                "qvbr".into(),
                "-qvbr_quality_level".into(),
                lvl.into(),
                "-tag:v".into(),
                "hvc1".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        Encoder::Av1Amf => {
            // IMPORTANT: Never pass `-b:v 0` or bitrate-less qvbr to av1_amf on RX 9070 — it hangs the AMF driver.
            let (qpi, qpp) = match opts.quality {
                Quality::High => ("24", "26"),
                Quality::Balanced => ("28", "30"),
                Quality::Compact => ("32", "34"),
            };
            args.extend([
                "-c:v".into(),
                "av1_amf".into(),
                "-quality".into(),
                "high_quality".into(),
                "-rc".into(),
                "cqp".into(),
                "-qp_i".into(),
                qpi.into(),
                "-qp_p".into(),
                qpp.into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        Encoder::X265 => {
            let crf = match opts.quality {
                Quality::High => "20",
                Quality::Balanced => "23",
                Quality::Compact => "26",
            };
            args.extend([
                "-c:v".into(),
                "libx265".into(),
                "-crf".into(),
                crf.into(),
                "-preset".into(),
                "medium".into(),
                "-tag:v".into(),
                "hvc1".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
    }

    args.extend([
        "-c:a".into(),
        "copy".into(),
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]);

    args
}

fn backup_original_path(orig: &Path) -> PathBuf {
    let parent = orig.parent().unwrap_or_else(|| Path::new("."));
    let stem = orig.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let ext = orig.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    let mut candidate = parent.join(format!("{stem}.orig.{ext}"));
    let mut idx = 1u32;
    while candidate.exists() {
        candidate = parent.join(format!("{stem}.orig.{idx}.{ext}"));
        idx += 1;
    }
    candidate
}

pub fn encode_file(
    tools: &ToolPaths,
    root: &Path,
    input: &Path,
    opts: &EncodeOptions,
) -> Result<EncodeOutcome> {
    let info = probe_video(tools, input)?;
    if info.is_already_efficient() && !opts.force {
        return Ok(EncodeOutcome::Skipped(format!(
            "already {} ({:.1} fps)",
            info.video_codec, info.fps
        )));
    }

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");

    let (target_dir, final_path) = if let Some(ref out_root) = opts.out_dir {
        let rel = input.strip_prefix(root).unwrap_or_else(|_| Path::new(input.file_name().unwrap_or_default()));
        let rel_parent = rel.parent().unwrap_or_else(|| Path::new(""));
        let dir = out_root.join(rel_parent);
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create output directory {}", dir.display()))?;
        let out_file = dir.join(format!("{stem}.mp4"));
        (dir, out_file)
    } else {
        let dir = input.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let out_file = dir.join(format!("{stem}.mp4"));
        (dir, out_file)
    };

    if opts.dry_run {
        return Ok(EncodeOutcome::Skipped(format!(
            "dry-run: {} ({}, {}x{}, {:.1} fps) -> {}",
            format_bytes(info.size_bytes),
            info.video_codec,
            info.width,
            info.height,
            info.fps,
            final_path.display()
        )));
    }

    let tmp_path = build_temp_path(&target_dir, stem);
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }
    let mut guard = TempFileGuard::new(tmp_path.clone());

    let args = build_ffmpeg_args(input, &tmp_path, &info, opts);
    let t0 = Instant::now();
    let status = Command::new(&tools.ffmpeg)
        .args(&args)
        .status()
        .with_context(|| format!("failed to spawn ffmpeg for {}", input.display()))?;
    let elapsed_secs = t0.elapsed().as_secs_f64();

    if !status.success() {
        bail!("ffmpeg exited with {status} for {}", input.display());
    }

    let tmp_meta = fs::metadata(&tmp_path)
        .with_context(|| format!("encoded temp file missing: {}", tmp_path.display()))?;
    let new_bytes = tmp_meta.len();
    if new_bytes == 0 {
        bail!("encoded temp file is empty for {}", input.display());
    }

    // Mandatory post-encode verification before touching original
    let verified = probe_video(tools, &tmp_path)
        .with_context(|| format!("ffprobe verification failed for {}", tmp_path.display()))?;
    if verified.audio_streams != info.audio_streams {
        bail!(
            "audio stream count mismatch for {}: orig={} vs encoded={}",
            input.display(),
            info.audio_streams,
            verified.audio_streams
        );
    }
    let dur_diff = (verified.duration_secs - info.duration_secs).abs();
    if info.duration_secs > 0.0 && dur_diff > 1.5 {
        bail!(
            "duration mismatch for {}: orig={:.2}s vs encoded={:.2}s",
            input.display(),
            info.duration_secs,
            verified.duration_secs
        );
    }

    // Savings guard (avoid growing files or pointless churn)
    let threshold = (info.size_bytes as f64 * 0.95) as u64;
    if new_bytes >= threshold && !opts.allow_larger {
        return Ok(EncodeOutcome::Skipped(format!(
            "no meaningful reduction ({} -> {})",
            format_bytes(info.size_bytes),
            format_bytes(new_bytes)
        )));
    }

    // Copy original timestamps before renaming/replacing
    copy_timestamps(input, &tmp_path)?;

    if opts.out_dir.is_some() {
        if final_path.exists() {
            fs::remove_file(&final_path)?;
        }
        fs::rename(&tmp_path, &final_path)?;
        guard.disarm();
    } else {
        if opts.keep_original {
            let backup = backup_original_path(input);
            fs::rename(input, &backup).with_context(|| {
                format!(
                    "failed to rename original {} -> {}",
                    input.display(),
                    backup.display()
                )
            })?;
        } else {
            trash::delete(input).with_context(|| {
                format!("failed to move original {} to Recycle Bin", input.display())
            })?;
        }
        if final_path.exists() && final_path != input {
            fs::remove_file(&final_path)?;
        }
        fs::rename(&tmp_path, &final_path).with_context(|| {
            format!(
                "failed to finalize {} -> {}",
                tmp_path.display(),
                final_path.display()
            )
        })?;
        guard.disarm();
    }

    Ok(EncodeOutcome::Encoded {
        orig_bytes: info.size_bytes,
        new_bytes,
        elapsed_secs,
        output_path: final_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_av1_amf_uses_cqp_never_bitrate_zero() {
        let info = VideoInfo {
            duration_secs: 15.0,
            size_bytes: 50_000_000,
            video_codec: "h264".into(),
            width: 1920,
            height: 1080,
            fps: 120.0,
            audio_streams: 1,
        };
        let opts = EncodeOptions {
            encoder: Encoder::Av1Amf,
            quality: Quality::Balanced,
            max_fps: None,
            out_dir: None,
            keep_original: false,
            force: false,
            allow_larger: false,
            dry_run: false,
        };
        let args = build_ffmpeg_args(Path::new("a.mp4"), Path::new("b.mp4"), &info, &opts);
        assert!(args.windows(2).any(|w| w == ["-rc", "cqp"]));
        assert!(!args.windows(2).any(|w| w == ["-b:v", "0"]));
    }

    #[test]
    fn test_preserves_fps_unless_max_fps_set() {
        let info = VideoInfo {
            duration_secs: 15.0,
            size_bytes: 50_000_000,
            video_codec: "h264".into(),
            width: 1920,
            height: 1080,
            fps: 119.86,
            audio_streams: 1,
        };
        let opts_keep = EncodeOptions {
            encoder: Encoder::HevcAmf,
            quality: Quality::Balanced,
            max_fps: None,
            out_dir: None,
            keep_original: false,
            force: false,
            allow_larger: false,
            dry_run: false,
        };
        let args_keep = build_ffmpeg_args(Path::new("a.mp4"), Path::new("b.mp4"), &info, &opts_keep);
        assert!(!args_keep.contains(&"-vf".to_string()));

        let mut opts_cap = opts_keep;
        opts_cap.max_fps = Some(60);
        let args_cap = build_ffmpeg_args(Path::new("a.mp4"), Path::new("b.mp4"), &info, &opts_cap);
        assert!(args_cap.windows(2).any(|w| w == ["-vf", "fps=60"]));
    }
}
