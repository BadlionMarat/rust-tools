use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "m4v"];
pub const TMP_MARKER: &str = ".clippress.tmp.";

#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

#[derive(Debug, Clone)]
pub struct VideoInfo {
    pub duration_secs: f64,
    pub size_bytes: u64,
    pub video_codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio_streams: usize,
}

impl VideoInfo {
    pub fn is_already_efficient(&self) -> bool {
        let c = self.video_codec.to_ascii_lowercase();
        c == "hevc" || c == "h265" || c == "av1"
    }

    pub fn estimated_compressed_bytes(&self) -> u64 {
        if self.is_already_efficient() {
            return self.size_bytes;
        }
        // Conservative estimate for RX 9070 hevc_amf QVBR balanced preserving 120 fps
        (self.size_bytes as f64 * 0.42) as u64
    }

    pub fn bitrate_mbps(&self) -> f64 {
        if self.duration_secs > 0.1 {
            (self.size_bytes as f64 * 8.0) / self.duration_secs / 1_000_000.0
        } else {
            0.0
        }
    }
}

pub fn default_replay_dirs() -> Vec<PathBuf> {
    // 1. Explicit environment override (semicolon-separated on Windows)
    if let Some(raw) = env::var_os("CLIPPRESS_DIRS") {
        let dirs: Vec<PathBuf> = env::split_paths(&raw).filter(|p| p.is_dir()).collect();
        if !dirs.is_empty() {
            return dirs;
        }
    }

    // 2. Optional per-user list at %LOCALAPPDATA%\ClipPress\dirs.txt (one folder per line)
    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        let cfg = PathBuf::from(local_app_data).join("ClipPress").join("dirs.txt");
        if let Ok(text) = std::fs::read_to_string(&cfg) {
            let dirs: Vec<PathBuf> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .collect();
            if !dirs.is_empty() {
                return dirs;
            }
        }
    }

    // 3. Standard Windows capture / Videos directories
    if let Some(profile) = env::var_os("USERPROFILE") {
        let videos = PathBuf::from(profile).join("Videos");
        let capture_dirs: Vec<PathBuf> = ["Captures", "Radeon ReLive"]
            .into_iter()
            .map(|sub| videos.join(sub))
            .filter(|p| p.is_dir())
            .collect();
        if !capture_dirs.is_empty() {
            return capture_dirs;
        }
        if videos.is_dir() {
            return vec![videos];
        }
    }

    Vec::new()
}

pub fn find_tools() -> Result<ToolPaths> {
    let ffmpeg = find_executable("ffmpeg.exe")
        .context("ffmpeg.exe not found in PATH or WinGet Gyan.FFmpeg directory")?;
    let ffprobe = find_executable("ffprobe.exe")
        .context("ffprobe.exe not found in PATH or WinGet Gyan.FFmpeg directory")?;
    Ok(ToolPaths { ffmpeg, ffprobe })
}

fn find_executable(name: &str) -> Option<PathBuf> {
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        let pkgs_dir = PathBuf::from(local_app_data)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if pkgs_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&pkgs_dir) {
                for entry in entries.flatten() {
                    let fname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if fname.starts_with("gyan.ffmpeg") {
                        for sub in WalkDir::new(entry.path()).max_depth(3).into_iter().flatten() {
                            if sub.file_type().is_file()
                                && sub.file_name().to_string_lossy().eq_ignore_ascii_case(name)
                            {
                                return Some(sub.path().to_path_buf());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn is_video_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.contains(TMP_MARKER) {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    VIDEO_EXTS.contains(&lower.as_str())
}

/// Discovers video files under given paths, returning `(root_dir, file_path)` pairs.
pub fn discover_videos(inputs: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut results = Vec::new();
    for input in inputs {
        if input.is_file() {
            if is_video_file(input) {
                let root = input.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
                results.push((root, input.clone()));
            }
        } else if input.is_dir() {
            for entry in WalkDir::new(input)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
            {
                let path = entry.path();
                if is_video_file(path) {
                    results.push((input.clone(), path.to_path_buf()));
                }
            }
        }
    }
    results.sort_by(|a, b| a.1.cmp(&b.1));
    results.dedup_by(|a, b| a.1 == b.1);
    results
}

#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    size: Option<String>,
}

pub fn parse_frame_rate(s: &str) -> f64 {
    let s = s.trim();
    if let Some((num_s, den_s)) = s.split_once('/') {
        let num = num_s.parse::<f64>().unwrap_or(0.0);
        let den = den_s.parse::<f64>().unwrap_or(0.0);
        if den > 0.0 && num > 0.0 {
            return num / den;
        }
    } else if let Ok(v) = s.parse::<f64>() {
        if v > 0.0 {
            return v;
        }
    }
    0.0
}

pub fn probe_video(tools: &ToolPaths, path: &Path) -> Result<VideoInfo> {
    let output = Command::new(&tools.ffprobe)
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .with_context(|| format!("failed to invoke ffprobe on {}", path.display()))?;

    if !output.status.success() {
        bail!("ffprobe failed on {} (status: {})", path.display(), output.status);
    }

    let parsed: FfprobeOutput = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("invalid ffprobe JSON for {}", path.display()))?;

    let video_stream = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
        .ok_or_else(|| anyhow::anyhow!("no video stream found in {}", path.display()))?;

    let video_codec = video_stream.codec_name.clone().unwrap_or_default();
    let width = video_stream.width.unwrap_or(0);
    let height = video_stream.height.unwrap_or(0);

    let fps = video_stream
        .avg_frame_rate
        .as_deref()
        .map(parse_frame_rate)
        .filter(|&v| v > 0.0)
        .or_else(|| video_stream.r_frame_rate.as_deref().map(parse_frame_rate))
        .unwrap_or(0.0);

    let mut audio_streams = 0usize;
    for s in &parsed.streams {
        if s.codec_type.as_deref() == Some("audio") {
            audio_streams += 1;
        }
    }

    let duration_secs = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.parse::<f64>().ok())
        .or_else(|| {
            video_stream
                .duration
                .as_deref()
                .and_then(|d| d.parse::<f64>().ok())
        })
        .unwrap_or(0.0);

    let fs_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let size_bytes = parsed
        .format
        .as_ref()
        .and_then(|f| f.size.as_deref())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(fs_size);

    Ok(VideoInfo {
        duration_secs,
        size_bytes,
        video_codec,
        width,
        height,
        fps,
        audio_streams,
    })
}

pub fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GB", bytes as f64 / GIB)
    } else {
        format!("{:.2} MB", bytes as f64 / MIB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_frame_rate() {
        assert!((parse_frame_rate("59929/500") - 119.858).abs() < 0.001);
        assert!((parse_frame_rate("60/1") - 60.0).abs() < 0.001);
        assert_eq!(parse_frame_rate("0/0"), 0.0);
        assert_eq!(parse_frame_rate(""), 0.0);
    }

    #[test]
    fn test_is_video_file_filters_non_video_and_tmp() {
        assert!(is_video_file(Path::new("C:\\Videos\\игровой клип.mp4")));
        assert!(is_video_file(Path::new("clip.MKV")));
        assert!(!is_video_file(Path::new("shot.png")));
        assert!(!is_video_file(Path::new("cut.llc")));
        assert!(!is_video_file(Path::new(".clip.clippress.tmp.mp4")));
    }
}
