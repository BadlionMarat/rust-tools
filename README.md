<div align="center">

# rust-tools

**Fast, standalone native Windows 11 desktop utilities written in Rust — `ClipPress` & `UltraPack`.**

[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Windows-11%20(x64)-0078D6?logo=windows&logoColor=white)](https://www.microsoft.com/windows)
[![GUI](https://img.shields.io/badge/GUI-egui%200.38%20(glow)-2ea44f)](https://github.com/emilk/egui)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

[English](#overview) · [Русский](#по-русски)

</div>

---

## Overview

`rust-tools` is a lightweight Cargo workspace containing two zero-installer Windows 11 desktop apps (each shipping both a **minimalist 165 Hz-smooth GUI** and a **full CLI**), backed by two focused shared crates:

| Crate | Binary / Lib | Purpose |
|---|---|---|
| [`crates/clippress`](crates/clippress) | `clippress.exe` | Hardware-accelerated replay compressor (`hevc_amf` / `av1_amf` + CPU `x265`), Discord/Telegram target-size clipper, and game-paused folder watcher |
| [`crates/ultrapack`](crates/ultrapack) | `ultrapack.exe` | Multi-threaded universal archiver (`.zip`, `.7z`, `.tar.zst`) with live archive inspector and cascading Windows Explorer right-click menu |
| [`crates/ui_kit`](crates/ui_kit) | library | Shared `egui 0.38` dark design system, crisp `Painter` vector icons, 0% idle-CPU animations, and multi-size `.ico` resource build script (`16–256 px`) |
| [`crates/win_picker`](crates/win_picker) | library | Direct COM integration with [`rustyfiles`](https://github.com/rustyfiles) (`rustyfiles_dialog.dll` + `rustyfiles.exe`) with automatic fallback to native Windows dialogs |

---

## ClipPress — Hardware Replay Compressor

Built to shrink large game recordings (120 fps / high-bitrate H.264, HEVC, AV1) without destroying quality, frame rate, or timestamps.

- **Hardware-accelerated encoding:** AMD `hevc_amf` and `av1_amf` (CQP rate control tuned for modern Radeon GPUs) plus CPU `x265` fallback via `ffmpeg` / `ffprobe`.
- **Safe in-place compression:** Encodes to a hidden temp file, verifies streams & duration with `ffprobe`, refuses to replace if output grows (`allow_larger: false`), preserves original file timestamps, and moves replaced originals to the **Windows Recycle Bin**.
- **Manual-first UI:** Never auto-scans your folders on startup — scans only when you click **«Сканировать видео»**, with quick filters for H.264 or high-bitrate (`> N Mbps`) clips.
- **Discord & Telegram Share:** Two-pass target-size encoder (`< 10 MB` / `< 50 MB` or custom MB) with automatic `CF_HDROP` clipboard copy so you can press `Ctrl+V` straight into Discord/Telegram.
- **Game-Paused Auto Watcher:** Watches replay folders in the background and automatically pauses while games are running.
- **Zero-config replay folders:** Reads `CLIPPRESS_DIRS` (semicolon-separated), `%LOCALAPPDATA%\ClipPress\dirs.txt`, or standard Windows `Videos\Captures` / `Videos\Radeon ReLive` / `Videos`.

```powershell
# Launch GUI (or just double-click clippress.exe)
clippress.exe

# Scan a folder and estimate savings
clippress.exe scan "D:\Videos\Replays"

# Compress with AMD HEVC AMF, keeping original FPS
clippress.exe compress "D:\Videos\Replays" --encoder hevc-amf --quality balanced

# Fit a clip under 10 MB for Discord and copy file to clipboard
clippress.exe share "D:\Videos\Replays\clutch.mp4" --target discord --copy
```

> **Requirement:** `ffmpeg.exe` and `ffprobe.exe` in `PATH` or installed via WinGet (`winget install Gyan.FFmpeg`).

---

## UltraPack — Multi-Threaded Universal Archiver

A fast, standalone archiver that uses only **standard, universal archive formats** anyone can open without installing proprietary software.

- **`.zip` (16-thread `libdeflate`):** Parallel per-file compression with ZIP64 + UTF-8 filenames, automatically switches already-compressed media (`.mp4`, `.jpg`, `.mkv`, etc.) to `Stored` by sampling the middle of the file. 100% compatible with Windows Explorer.
- **`.7z` (Multi-threaded `LZMA2` + `BCJ x86`):** High-ratio solid archives with smart bucketing (text/code, executables, incompressible media).
- **`.tar.zst` (`zstdmt` + POSIX PAX UTF-8):** Ultra-fast solid compression capped at `window_log(24)` so built-in Windows 11 `tar.exe` extracts Cyrillic paths cleanly with zero warnings.
- **Archive Inspector & Integrity Check:** Drag & drop any `.zip`, `.7z`, or `.tar.zst` to browse contents, search files, test integrity, or unpack with byte-accurate progress and instant cancel.
- **Cascading Right-Click Context Menu (`HKCU`):** One-click toggle in the GUI (or `ultrapack context-menu install`) adds a clean flyout menu in Windows Explorer without requiring Administrator privileges.
- **Zero external dependencies:** All codecs are compiled directly into a single ~8.6 MB `.exe`.

```powershell
# Launch GUI (or just double-click ultrapack.exe)
ultrapack.exe

# Pack into .7z / .zip / .tar.zst
ultrapack.exe pack .\my_folder --format 7z --level balanced
ultrapack.exe pack .\my_folder --format zip --level fast

# Inspect, verify, or extract
ultrapack.exe list archive.7z
ultrapack.exe test archive.tar.zst
ultrapack.exe unpack archive.zip
```

---

## Architecture

```mermaid
flowchart LR
    subgraph WS["rust-tools workspace"]
        UI["ui_kit<br/>egui 0.38 theme, icons, motion, .ico build"]
        WP["win_picker<br/>rustyfiles COM dialogs + rfd fallback"]
        CP["clippress<br/>AMF / x265 · Discord/TG · Watcher"]
        UP["ultrapack<br/>libdeflate ZIP · MT 7z · zstdmt tar.zst"]
    end

    CP --> UI
    CP --> WP
    UP --> UI
    UP --> WP
```

See [`GRAPH.md`](GRAPH.md) and [`AGENTS.md`](AGENTS.md) for the full module map and UI/backend boundaries.

---

## Building from Source (Windows)

### Prerequisites
- Windows 10/11 (x64)
- Rust toolchain (`stable-x86_64-pc-windows-msvc`) with MSVC Build Tools or LLVM (`lld-link` / `llvm-rc`)

### Build & Test

```powershell
# Build release binaries and run all unit tests (outputs to .\bin\clippress.exe and .\bin\ultrapack.exe)
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
```

Or using Cargo directly:

```powershell
cargo test
cargo build --release
```

Prebuilt standalone executables are also available on the [Releases](https://github.com/BadlionMarat/rust-tools/releases) page.

---

## По-русски

**rust-tools** — набор из двух быстрых автономных утилит для Windows 11 на Rust с общим минималистичным интерфейсом (`egui 0.38`, плавные анимации под 165 Гц, 0% CPU в простое, встроенные векторные иконки):

- **ClipPress** (`clippress.exe`) — аппаратное сжатие игровых откатов (AMD `hevc_amf` / `av1_amf` и CPU `x265`) с сохранением исходных FPS и дат файлов, безопасной заменой через Корзину, быстрым сжатием под Discord/Telegram с копированием файла в буфер обмена (`Ctrl+V`) и авто-режимом, который сам ставится на паузу во время игр. Требует только `ffmpeg` (`winget install Gyan.FFmpeg`).
- **UltraPack** (`ultrapack.exe`) — многопоточный архиватор универсальных форматов (`.zip` на `libdeflate`, `.7z` на `LZMA2`, `.tar.zst` на `zstdmt`, совместимый со встроенным `tar.exe` в Windows 11), встроенный просмотр/проверка архивов и каскадное меню по ПКМ в Проводнике (без прав администратора). Никаких внешних зависимостей — один `.exe`.

Оба приложения поддерживают интеграцию с файловым менеджером `rustyfiles` (с автоматическим откатом на стандартные диалоги Windows, если он не установлен).

---

## License

Licensed under the [MIT License](LICENSE).
