use crate::probe::{TMP_MARKER, ToolPaths, format_bytes, probe_video};
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShareTarget {
    Discord,
    Telegram,
}

pub fn share_clip(
    tools: &ToolPaths,
    input: &Path,
    target: ShareTarget,
    max_mb_override: Option<f64>,
    output_override: Option<&Path>,
    copy_to_clipboard: bool,
) -> Result<PathBuf> {
    if !input.is_file() {
        bail!("input file does not exist: {}", input.display());
    }
    let info = probe_video(tools, input)?;
    if info.duration_secs <= 0.1 {
        bail!("invalid video duration: {:.3}s", info.duration_secs);
    }

    let target_mb = max_mb_override.unwrap_or(match target {
        ShareTarget::Discord => 9.3,
        ShareTarget::Telegram => 47.5,
    });

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let out_path = if let Some(out) = output_override {
        out.to_path_buf()
    } else {
        let parent = input.parent().unwrap_or_else(|| Path::new("."));
        parent.join(format!("{stem}_share.mp4"))
    };
    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p)?;
        }
    }

    let tmp_path = out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{stem}{TMP_MARKER}share.mp4"));

    let audio_bps: f64 = if info.audio_streams > 0 { 128_000.0 } else { 0.0 };
    let total_bits = target_mb * 1024.0 * 1024.0 * 8.0 * 0.92;
    let video_bps = ((total_bits / info.duration_secs) - audio_bps).max(250_000.0) as u64;
    let maxrate = video_bps.saturating_mul(115) / 100;
    let bufsize = video_bps.saturating_mul(2);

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

    if video_bps < 1_800_000 && (info.height > 720 || info.fps > 60.5) {
        let mut filters = Vec::new();
        if info.height > 720 {
            filters.push("scale=-2:720");
        }
        if info.fps > 60.5 {
            filters.push("fps=60");
        }
        args.push("-vf".into());
        args.push(filters.join(","));
    }

    args.extend([
        "-c:v".into(),
        "hevc_amf".into(),
        "-quality".into(),
        "high_quality".into(),
        "-rc".into(),
        "hqvbr".into(),
        "-b:v".into(),
        video_bps.to_string(),
        "-maxrate".into(),
        maxrate.to_string(),
        "-bufsize".into(),
        bufsize.to_string(),
        "-tag:v".into(),
        "hvc1".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ]);

    if info.audio_streams > 0 {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]);
    }

    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        tmp_path.to_string_lossy().into_owned(),
    ]);

    let t0 = Instant::now();
    let status = Command::new(&tools.ffmpeg)
        .args(&args)
        .status()
        .context("failed to run ffmpeg for share encoding")?;
    let elapsed = t0.elapsed().as_secs_f64();

    if !status.success() {
        let _ = fs::remove_file(&tmp_path);
        bail!("ffmpeg failed with {status}");
    }

    let final_size = fs::metadata(&tmp_path)?.len();
    if out_path.exists() {
        fs::remove_file(&out_path)?;
    }
    fs::rename(&tmp_path, &out_path)?;

    let abs_out = fs::canonicalize(&out_path).unwrap_or_else(|_| out_path.clone());
    // Strip extended-length prefix \\?\ for clipboard compatibility with Discord/Telegram
    let clean_path = strip_verbatim_prefix(&abs_out);

    println!(
        "SHARE OK: {} -> {} ({:.2} MB target, {:.2}s)",
        input.display(),
        format_bytes(final_size),
        target_mb,
        elapsed
    );
    println!("Output: {}", clean_path.display());

    if copy_to_clipboard {
        copy_file_to_clipboard(&clean_path)?;
        println!("Copied file to clipboard (ready to Ctrl+V).");
    }

    Ok(clean_path)
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

pub fn copy_file_to_clipboard(path: &Path) -> Result<()> {
    use std::ffi::OsStr;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GlobalFree, POINT};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_HDROP;
    use windows_sys::Win32::UI::Shell::DROPFILES;

    let mut wide: Vec<u16> = OsStr::new(path).encode_wide().collect();
    wide.push(0); // null-terminate filename
    wide.push(0); // double-null terminate list

    let header_size = size_of::<DROPFILES>();
    let total_bytes = header_size + wide.len() * size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes);
        if hmem.is_null() {
            bail!("GlobalAlloc failed for clipboard CF_HDROP");
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            bail!("GlobalLock failed for clipboard CF_HDROP");
        }

        let df = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: 0,
            fWide: 1,
        };
        std::ptr::write(ptr as *mut DROPFILES, df);
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            ptr.add(header_size),
            wide.len() * size_of::<u16>(),
        );
        GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(hmem);
            bail!("OpenClipboard failed");
        }
        EmptyClipboard();
        let res = SetClipboardData(CF_HDROP as u32, hmem);
        CloseClipboard();
        if res.is_null() {
            GlobalFree(hmem);
            bail!("SetClipboardData(CF_HDROP) failed");
        }
    }
    Ok(())
}
