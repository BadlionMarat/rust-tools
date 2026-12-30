# AGENTS.md — `rust-tools` (ClipPress & UltraPack)

Compact workspace guide for UI redesign, animations, custom icons, and visual polish.

## 1. Token-Saving Scope Rule
Read **`GRAPH.md`** first — it contains the full dependency graph, backend public API contract, and exact `file:line` index of all UI code.

* **Edit for UI/Visuals/Icons/Animations:**
  * `crates/ui_kit/src/{lib.rs,icons.rs}` and `crates/ui_kit/windows_icon.rs` (shared design system, vector icons, animations, multi-size `.ico` build script)
  * `crates/clippress/src/gui.rs`
  * `crates/ultrapack/src/gui.rs`
* **Do NOT read or modify** the 12 backend files (~4,200 lines: `encode.rs`, `probe.rs`, `share.rs`, `watch.rs`, `zip_fmt.rs`, `sevenz_fmt.rs`, `tarzst_fmt.rs`, `scanner.rs`, `context_menu.rs`, `win_picker/src/lib.rs`, `main.rs`) unless adding a new backend hook.

## 2. Build & Test (Windows PowerShell 5.1)
Build via `build.ps1` (auto-detects a portable LLVM/Rust toolchain if present, otherwise uses standard `cargo` in `PATH`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ".\build.ps1"
```

* Runs `cargo test`, then `cargo build --release`, and copies outputs to `bin\clippress.exe` and `bin\ultrapack.exe`.
* Never use `&&` or `||` in PowerShell 5.1 (use `;` and check `$LASTEXITCODE`).
* If `Copy-Item` fails, `clippress.exe` or `ultrapack.exe` is currently open — close it first.

## 3. Hard Behavioral Constraints (DO NOT BREAK)
1. **Zero Auto-Scan in `ClipPress`:** Never auto-start `start_scan()` on startup, folder pick, or drag-and-drop. Scanning starts **only** when the user clicks `Сканировать видео`.
2. **`rustyfiles` Integration (`win_picker`):** Always use `win_picker::pick_folder`, `pick_file`, `pick_files`, `save_file`, and `reveal_in_file_manager` (which load `rustyfiles_dialog.dll` / `rustyfiles.exe`). Never replace them with direct `rfd::FileDialog` or `explorer.exe`.
3. **Never Grow Videos in `ClipPress` GUI:** Keep `allow_larger: false` in `EncodeOptions` so re-encoding high-bitrate AV1/HEVC clips never replaces a file with a larger output.
4. **Universal Archives Only in `UltraPack`:** Keep `.zip`, `.7z`, `.tar.zst` formats standard (no custom archive extensions; keep `window_log <= 27` for Windows 11 `tar.exe` compatibility).
5. **Preserve Console Detach:** Keep `detach_standalone_console()` when launched without CLI args (hides Explorer's standalone console box while keeping CLI mode working in PowerShell).

## 4. `eframe` / `egui 0.38.1` API Notes (Avoid Stale API Guesses)
* `eframe` uses the lightweight **`glow`** backend (`default-features = false, features = ["glow", "default_fonts"]`). Do **not** switch to `wgpu` unless genuinely required.
* `eframe::App` method is `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)` (NOT `update`).
* Panels: `egui::CentralPanel::default().show(ui, |ui| ...)` (NOT `show_inside`, which is deprecated). `egui::Panel::top(...)` / `egui::Panel::bottom(...)`.
* Rounded corners: `egui::CornerRadius::same(r)` (NOT `Rounding`).
* Fonts: `FontDefinitions.font_data` takes `Arc<FontData>` (`Arc::new(FontData::from_owned(bytes))`). System fonts `C:\Windows\Fonts\segoeui.ttf` and `consola.ttf` are already loaded for crisp Cyrillic.
* Drag-and-drop: `DroppedFile::path(&self) -> &Path` (method, not field).
* Global style mutation: `ctx.global_style_mut(|s| ...)`.
* Animations: `ctx.animate_bool_responsive(id, cond)`, `ctx.animate_value_with_time(id, target, secs)`, and `ctx.request_repaint()` while transitioning.
* Icons: prefer crisp vector glyphs drawn via `egui::Painter` (zero runtime asset risk, razor-sharp at 1440p DPI) and/or `egui::IconData` (`ViewportBuilder::with_icon`) for taskbar/titlebar icons. Note `image = "0.25"` is already in the compiled Cargo dependency tree.
