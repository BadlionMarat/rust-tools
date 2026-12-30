# GRAPH.md — Lightweight Code Graph & UI Map (`rust-tools`)

> Generated so a UI/design agent can understand the entire project in ~150 lines without reading ~4,200 lines of backend code.

---

## 1. Crate & Module Graph

```mermaid
flowchart LR
    subgraph WS["Workspace: rust-tools"]
        WP["win_picker<br/>(rustyfiles COM dialogs + reveal)"]
        UI["ui_kit ★<br/>(design system, vector icons, animations, .ico build script)"]

        subgraph CP["clippress (bin)"]
            CP_MAIN["main.rs (CLI)"]
            CP_GUI["gui.rs (eframe 0.38 UI) ★"]
            CP_PROBE["probe.rs (ffprobe)"]
            CP_ENC["encode.rs (ffmpeg AMF/x265)"]
            CP_SHARE["share.rs (Discord/TG + CF_HDROP)"]
            CP_WATCH["watch.rs (game-paused daemon)"]
        end

        subgraph UP["ultrapack (bin)"]
            UP_MAIN["main.rs (CLI + core fns)"]
            UP_GUI["gui.rs (eframe 0.38 UI) ★"]
            UP_SCAN["scanner.rs (buckets + ProgressTracker)"]
            UP_ZIP["zip_fmt.rs (16T libdeflate + ZIP64)"]
            UP_7Z["sevenz_fmt.rs (MT LZMA2 + BCJ)"]
            UP_TZ["tarzst_fmt.rs (zstdmt + PAX UTF-8)"]
            UP_CTX["context_menu.rs (HKCU cascading menu)"]
        end
    end

    EXT_FF["ffmpeg / ffprobe (RX 9070 AMF)"]
    EXT_RF["rustyfiles_dialog.dll & rustyfiles.exe"]
    EXT_REG["HKCU\\Software\\Classes"]

    CP_MAIN --> CP_GUI
    CP_GUI --> UI
    CP_GUI --> WP
    CP_GUI --> CP_PROBE
    CP_GUI --> CP_ENC
    CP_GUI --> CP_SHARE
    CP_GUI --> CP_WATCH
    CP_ENC --> EXT_FF
    CP_PROBE --> EXT_FF
    CP_SHARE --> EXT_FF

    UP_MAIN --> UP_GUI
    UP_GUI --> UI
    UP_GUI --> WP
    UP_GUI --> UP_MAIN
    UP_GUI --> UP_SCAN
    UP_GUI --> UP_CTX
    UP_MAIN --> UP_ZIP
    UP_MAIN --> UP_7Z
    UP_MAIN --> UP_TZ
    UP_CTX --> EXT_REG

    WP --> EXT_RF
```

★ = Primary files to modify for UI design, animations, and icons.

---

## 2. File Inventory (Line Counts)

| Role | File | Lines | Touch for UI? |
|---|---|---:|:---:|
| **Shared UI Kit** | `crates/ui_kit/src/{lib,icons}.rs`, `windows_icon.rs` | 917 | **YES** |
| **UI** | `crates/clippress/src/gui.rs` | 1560 | **YES** |
| **UI** | `crates/ultrapack/src/gui.rs` | 886 | **YES** |
| Shared Native Picker | `crates/win_picker/src/lib.rs` | 582 | No |
| ClipPress Backend | `crates/clippress/src/{main,probe,encode,share,watch}.rs` | 1358 | No |
| UltraPack Backend | `crates/ultrapack/src/{main,scanner,zip_fmt,sevenz_fmt,tarzst_fmt,context_menu}.rs` | 2285 | No |

---

## 3. Exact UI Symbol Index (`file:line`)

### `crates/clippress/src/gui.rs`
| Lines | Symbol | Purpose |
|---|---|---|
| `21–30` | `BG_WINDOW`..`DANGER` | Color palette constants |
| `32–41` | `detach_standalone_console()` | Detaches Explorer-spawned console |
| `43–98` | `setup_minimalist_style(ctx)` | Loads `Segoe UI` / `Consolas`, configures `Visuals` + spacing |
| `100–154` | `card_frame`, `pill_button`, `primary_button`, `small_button` | Reusable UI widget builders (ideal place to add hover/press animations & vector icons) |
| `156–235` | `Tab`, `OutputMode`, `SharePreset`, `ClipRow`, `ShareMeta`, `WorkerEvent`, `WatchEvent` | UI state & worker thread message types |
| `237–285` | `struct ClipPressApp` | Full UI state (targets, rows, encoder/quality/fps/output, share state, watch state, `mpsc` receivers) |
| `287–347` | `ClipPressApp::new` | Loads defaults (`CLIPPRESS_DIRS`, `%LOCALAPPDATA%\ClipPress\dirs.txt`, or Windows `Videos`); **intentionally does NOT auto-scan** |
| `362–748` | `start_scan`, `start_compress`, `set_share_file`, `start_share`, `start_watch` | Background `std::thread` workers (`mpsc` + `ctx.request_repaint()`) |
| `757–923` | `poll_events`, `handle_drops` | Non-blocking channel drain & Explorer drag-and-drop |
| `939–1275` | `render_folder_tab` | Tab 1 (`Сжатие`): target bar, settings strip, H.264/bitrate filter bar, scrollable video list, bottom compress/progress bar |
| `1277–1398` | `render_share_tab` | Tab 2 (`Для Discord / TG`): file drop/meta card, target size pills, clipboard toggle, result card |
| `1400–1518` | `render_watch_tab` | Tab 3 (`Авто-режим`): start/stop watcher, watched dirs, poll interval, live game-pause status, event log |
| `1520–1569` | `impl eframe::App for ClipPressApp` | Root `ui()` (header + tab switcher) & `on_exit()` (sets stop flags) |
| `1571–1589` | `pub fn run_gui(detach_console)` | `ViewportBuilder` (`920×580`, min `740×440`, title `"ClipPress"`) |

### `crates/ultrapack/src/gui.rs`
| Lines | Symbol | Purpose |
|---|---|---|
| `19–28` | `BG_WINDOW`..`DANGER`, `TAR_ZST_AUTO_LIST_MAX` | Palette constants & 50 MiB threshold for auto-listing `.tar.zst` |
| `30–39` | `detach_standalone_console()` | Detaches Explorer-spawned console |
| `41–96` | `setup_minimalist_style(ctx)` | Loads `Segoe UI` / `Consolas`, configures `Visuals` + spacing |
| `98–151` | `card_frame`, `pill_button`, `primary_button`, `small_button` | Reusable UI widget builders |
| `153–192` | `WorkerEvent`, `ResultBanner`, `struct UltraPackApp` | UI state, archive inspector state, `Arc<ProgressTracker>` |
| `195–293` | `new`, `selected_single_archive`, `sync_default_output`, `swap_output_extension`, `on_inputs_changed`, `set_inputs` | Auto-switches between Pack vs Unpack/Inspect mode based on selection |
| `295–416` | `start_list_archive`, `start_pack`, `start_unpack`, `start_test` | Background threads wired to `ProgressTracker` + `ctx.request_repaint()` |
| `418–514` | `poll_events`, `handle_drops`, `render_progress_bar` | Channel drain, drag-and-drop, byte-accurate progress bar + cancel button |
| `516–933` | `impl eframe::App for UltraPackApp` | Root `ui()` (header + `Меню ПКМ` pill, drop/selection card with per-item `✕`, archive content viewer with search OR pack format/level/output card, result banner) |
| `935–953` | `pub fn run_gui(detach_console, initial_paths)` | `ViewportBuilder` (`680×520`, min `560×420`, title `"UltraPack"`) |

---

## 4. Backend Public API Contract (No Need to Read Backend Files)

### `win_picker` (`crates/win_picker/src/lib.rs`)
* `pick_folder() -> Option<PathBuf>`
* `pick_file(filter_name: Option<&str>, exts: &[&str]) -> Option<PathBuf>`
* `pick_files(filter_name: Option<&str>, exts: &[&str]) -> Option<Vec<PathBuf>>`
* `save_file(default_name: Option<&str>, filter_name: Option<&str>, exts: &[&str]) -> Option<PathBuf>`
* `reveal_in_file_manager(path: &Path)` *(launches `rustyfiles.exe <dir>` or `rustyfiles.exe --select <file>`)*
* `open_file_default(path: &Path)`

### `clippress` backend
* `probe`: `find_tools() -> Result<ToolPaths>`, `default_replay_dirs() -> Vec<PathBuf>`, `discover_videos(&[PathBuf]) -> Vec<(PathBuf, PathBuf)>`, `probe_video(&ToolPaths, &Path) -> Result<VideoInfo>`, `format_bytes(u64) -> String`
  * `VideoInfo`: `duration_secs`, `size_bytes`, `video_codec`, `width`, `height`, `fps`, `audio_streams`, `is_already_efficient()`, `estimated_compressed_bytes()`, `bitrate_mbps()`
* `encode`: `Encoder::{HevcAmf, Av1Amf, X265}`, `Quality::{High, Balanced, Compact}`, `EncodeOptions { encoder, quality, max_fps, out_dir, keep_original, force, allow_larger, dry_run }`, `encode_file(&ToolPaths, root, input, &EncodeOptions) -> Result<EncodeOutcome>`
* `share`: `ShareTarget::{Discord, Telegram}`, `share_clip(&ToolPaths, input, target, max_mb_override, out_override, copy_to_clipboard) -> Result<PathBuf>`
* `watch`: `DEFAULT_GAMES: &[&str]`, `find_running_game(&[String]) -> Option<String>`

### `ultrapack` backend
* `scanner`: `ArchiveFormat::{Zip, SevenZ, TarZst}` (`from_path`, `extension`), `Level::{Fast, Balanced, Max}`, `ArchiveEntryInfo { name, size, compressed_size, is_dir }`, `ProgressTracker { done_bytes, total_bytes, done_files, total_files, cancel }`, `format_bytes(u64) -> String`
* `main`: `default_output_path(&[PathBuf], ArchiveFormat) -> PathBuf`, `pack_core(&[PathBuf], Option<&Path>, Option<ArchiveFormat>, Level, Option<&Arc<ProgressTracker>>) -> Result<PackStats>`, `unpack_core(&Path, Option<&Path>, Option<&Arc<ProgressTracker>>) -> Result<UnpackStats>`, `list_core(&Path) -> Result<Vec<ArchiveEntryInfo>>`, `test_core(&Path, Option<&Arc<ProgressTracker>>) -> Result<String>`
* `context_menu`: `is_installed() -> bool`, `install() -> Result<()>`, `uninstall() -> Result<()>`

---

## 5. Threading Model (Important for Smooth 165Hz Animations)
* All heavy work (`ffprobe`, `ffmpeg`, `pack_core`, `unpack_core`, `list_core`, `watch`) runs on background `std::thread`s communicating via `std::sync::mpsc::channel` and `Arc<Atomic*>`.
* The `egui` UI thread **never blocks** on I/O or encoding (except modal OS/rustyfiles file picker dialogs).
* For smooth animations (tab underline slides, hover color interpolation, card fade-ins, drop-zone pulse, animated progress bar), use `ui.ctx().animate_value_with_time(...)` / `ui.ctx().animate_bool_responsive(...)` — `egui` automatically schedules repaints while values are interpolating and sleeps at 0% CPU when idle!
