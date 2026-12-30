use crate::encode::{EncodeOptions, EncodeOutcome, encode_file};
use crate::probe::{ToolPaths, discover_videos, format_bytes};
use anyhow::Result;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, SystemTime};

pub const DEFAULT_GAMES: &[&str] = &[
    "dota2.exe",
    "cs2.exe",
    "gta5.exe",
    "gta5_enhanced.exe",
    "bf6.exe",
    "beamng.drive.x64.exe",
    "valorant-win64-shipping.exe",
    "rustclient.exe",
    "eldenring.exe",
    "cyberpunk2077.exe",
];

pub fn find_running_game(pause_list: &[String]) -> Option<String> {
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        let mut found = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = OsString::from_wide(&entry.szExeFile[..len])
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if pause_list.iter().any(|g| g == &name) {
                    found = Some(name);
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

pub fn run_watch(
    tools: &ToolPaths,
    dirs: &[PathBuf],
    poll_secs: u64,
    extra_pause: &[String],
    opts: &EncodeOptions,
) -> Result<()> {
    let mut pause_list: Vec<String> = DEFAULT_GAMES.iter().map(|s| s.to_string()).collect();
    for p in extra_pause {
        let lower = p.to_ascii_lowercase();
        if !pause_list.contains(&lower) {
            pause_list.push(lower);
        }
    }

    println!("Watching directories (poll every {}s):", poll_secs);
    for d in dirs {
        println!("  - {}", d.display());
    }
    println!("Press Ctrl+C to stop.");

    let mut seen: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
    let mut processed: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
    let mut last_paused_game: Option<String> = None;

    loop {
        if let Some(game) = find_running_game(&pause_list) {
            if last_paused_game.as_deref() != Some(game.as_str()) {
                println!("[paused] Game detected: {game}");
                last_paused_game = Some(game);
            }
            thread::sleep(Duration::from_secs(poll_secs));
            continue;
        }
        if last_paused_game.take().is_some() {
            println!("[resumed] No games running.");
        }

        let files = discover_videos(dirs);
        for (root, path) in files {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let Ok(mtime) = meta.modified() else {
                continue;
            };
            let sig = (meta.len(), mtime);

            if processed.get(&path) == Some(&sig) {
                continue;
            }

            match seen.get(&path) {
                Some(prev) if *prev == sig => {
                    // File size & mtime stable across two polls -> safe to process
                    match encode_file(tools, &root, &path, opts) {
                        Ok(EncodeOutcome::Encoded {
                            orig_bytes,
                            new_bytes,
                            elapsed_secs,
                            output_path,
                        }) => {
                            let ratio = orig_bytes as f64 / new_bytes.max(1) as f64;
                            println!(
                                "[ok] {} : {} -> {} ({:.2}x, {:.1}s)",
                                output_path.display(),
                                format_bytes(orig_bytes),
                                format_bytes(new_bytes),
                                ratio,
                                elapsed_secs
                            );
                            if let Ok(new_meta) = fs::metadata(&output_path) {
                                if let Ok(new_mt) = new_meta.modified() {
                                    processed.insert(output_path, (new_meta.len(), new_mt));
                                }
                            }
                        }
                        Ok(EncodeOutcome::Skipped(reason)) => {
                            println!("[skip] {} ({reason})", path.display());
                            processed.insert(path.clone(), sig);
                        }
                        Err(e) => {
                            eprintln!("[err] {} : {e:#}", path.display());
                            processed.insert(path.clone(), sig);
                        }
                    }
                    seen.remove(&path);
                }
                _ => {
                    seen.insert(path, sig);
                }
            }
        }

        thread::sleep(Duration::from_secs(poll_secs));
    }
}
