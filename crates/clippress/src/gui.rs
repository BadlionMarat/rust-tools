use crate::encode::{EncodeOptions, EncodeOutcome, Encoder, Quality, encode_file};
use crate::probe::{ToolPaths, default_replay_dirs, discover_videos, find_tools, probe_video};
use crate::share::{ShareTarget, share_clip};
use crate::watch::{DEFAULT_GAMES, find_running_game};
use eframe::egui::{self, Align, Color32};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};
use ui_kit::*;
use win_picker::{open_file_default, reveal_in_file_manager};

pub fn detach_standalone_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    unsafe {
        let mut pids = [0u32; 2];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), 2);
        if count == 1 {
            let _ = FreeConsole();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Folder,
    Share,
    Watch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    RecycleBin,
    KeepOrig,
    SeparateDir,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SharePreset {
    Discord,
    Telegram,
    Custom,
}

#[derive(Clone)]
struct ClipRow {
    selected: bool,
    root: PathBuf,
    path: PathBuf,
    display_name: String,
    codec: String,
    width: u32,
    height: u32,
    fps: f64,
    duration_secs: f64,
    bitrate_mbps: f64,
    size_bytes: u64,
    est_bytes: u64,
    already_efficient: bool,
    status: String,
    status_color: Color32,
}

#[derive(Clone)]
struct ShareMeta {
    duration_secs: f64,
    width: u32,
    height: u32,
    fps: f64,
    codec: String,
    size_bytes: u64,
    bitrate_mbps: f64,
}

enum WorkerEvent {
    ScanItem(ClipRow),
    ScanError,
    ScanDone {
        cancelled: bool,
    },
    CompressStart {
        index: usize,
    },
    CompressResult {
        index: usize,
        orig_bytes: u64,
        new_bytes: u64,
        elapsed: f64,
        ratio: f64,
    },
    CompressSkip {
        index: usize,
        reason: String,
    },
    CompressErr {
        index: usize,
        err: String,
    },
    CompressDone {
        cancelled: bool,
    },
    ShareProbeOk(ShareMeta),
    ShareProbeErr,
    ShareOk {
        out_path: PathBuf,
        size_bytes: u64,
        copied: bool,
    },
    ShareErr(String),
}

enum WatchEvent {
    Status(String, Color32),
    Log(String),
    Stopped,
}

struct ClipPressApp {
    tools: Option<ToolPaths>,
    tool_error: Option<String>,
    tab: Tab,

    // Folder / compress tab
    targets: Vec<PathBuf>,
    rows: Vec<ClipRow>,
    has_scanned: bool,
    scan_errors: usize,
    encoder: Encoder,
    quality: Quality,
    max_fps: Option<u32>,
    output_mode: OutputMode,
    separate_out_dir: Option<PathBuf>,
    fat_threshold_mbps: f64,

    scanning: bool,
    compressing: bool,
    done_count: usize,
    total_to_run: usize,
    saved_bytes: u64,
    stop_flag: Arc<AtomicBool>,
    folder_notice: Option<String>,

    // Share tab
    share_file: Option<PathBuf>,
    share_meta: Option<ShareMeta>,
    share_preset: SharePreset,
    custom_mb: f64,
    copy_clipboard: bool,
    sharing: bool,
    share_result: Option<Result<(PathBuf, u64, bool), String>>,

    // Watch tab
    watch_dirs: Vec<PathBuf>,
    watch_poll_secs: u64,
    watch_quality: Quality,
    watch_to_trash: bool,
    watch_running: bool,
    watch_stop: Arc<AtomicBool>,
    watch_status: String,
    watch_status_color: Color32,
    watch_log: VecDeque<String>,
    watch_rx: Option<Receiver<WatchEvent>>,

    rx: Option<Receiver<WorkerEvent>>,
}

impl ClipPressApp {
    fn new(ctx: &egui::Context) -> Self {
        setup(ctx, Product::ClipPress);

        let (tools, tool_error) = match find_tools() {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };

        let defaults = default_replay_dirs();
        let targets = if !defaults.is_empty() {
            defaults.clone()
        } else {
            std::env::current_dir().map(|d| vec![d]).unwrap_or_default()
        };

        // IMPORTANT: Do NOT auto-scan on startup! User triggers scan explicitly.
        Self {
            tools,
            tool_error,
            tab: Tab::Folder,
            targets,
            rows: Vec::new(),
            has_scanned: false,
            scan_errors: 0,
            encoder: Encoder::HevcAmf,
            quality: Quality::Balanced,
            max_fps: None,
            output_mode: OutputMode::RecycleBin,
            separate_out_dir: None,
            fat_threshold_mbps: 20.0,
            scanning: false,
            compressing: false,
            done_count: 0,
            total_to_run: 0,
            saved_bytes: 0,
            stop_flag: Arc::new(AtomicBool::new(false)),
            folder_notice: None,
            share_file: None,
            share_meta: None,
            share_preset: SharePreset::Discord,
            custom_mb: 25.0,
            copy_clipboard: true,
            sharing: false,
            share_result: None,
            watch_dirs: if !defaults.is_empty() {
                defaults
            } else {
                Vec::new()
            },
            watch_poll_secs: 10,
            watch_quality: Quality::Balanced,
            watch_to_trash: true,
            watch_running: false,
            watch_stop: Arc::new(AtomicBool::new(false)),
            watch_status: "Остановлен".to_owned(),
            watch_status_color: TEXT_MUTED,
            watch_log: VecDeque::new(),
            watch_rx: None,
            rx: None,
        }
    }

    fn is_busy(&self) -> bool {
        self.scanning || self.compressing || self.sharing
    }

    fn set_targets_no_scan(&mut self, paths: Vec<PathBuf>) {
        self.targets = paths;
        self.rows.clear();
        self.has_scanned = false;
        self.scan_errors = 0;
        self.saved_bytes = 0;
        self.folder_notice = None;
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        let targets = self.targets.clone();
        if targets.is_empty() {
            return;
        }
        self.rows.clear();
        self.has_scanned = true;
        self.scan_errors = 0;
        self.saved_bytes = 0;
        self.done_count = 0;
        self.total_to_run = 0;
        self.folder_notice = None;
        self.scanning = true;

        self.stop_flag = Arc::new(AtomicBool::new(false));
        let stop = self.stop_flag.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let discovered = discover_videos(&targets);
            let mut cancelled = false;
            for (root, path) in discovered {
                if stop.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let display_name = path
                    .strip_prefix(&root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                match probe_video(&tools, &path) {
                    Ok(info) => {
                        let efficient = info.is_already_efficient();
                        let bitrate = info.bitrate_mbps();
                        let row = ClipRow {
                            selected: !efficient,
                            root,
                            path,
                            display_name,
                            codec: info.video_codec.to_ascii_uppercase(),
                            width: info.width,
                            height: info.height,
                            fps: info.fps,
                            duration_secs: info.duration_secs,
                            bitrate_mbps: bitrate,
                            size_bytes: info.size_bytes,
                            est_bytes: info.estimated_compressed_bytes(),
                            already_efficient: efficient,
                            status: if efficient {
                                "Оптимально".to_owned()
                            } else {
                                "К сжатию".to_owned()
                            },
                            status_color: if efficient { TEXT_MUTED } else { TEXT_PRIMARY },
                        };
                        let _ = tx.send(WorkerEvent::ScanItem(row));
                    }
                    Err(_) => {
                        let _ = tx.send(WorkerEvent::ScanError);
                    }
                }
                ctx_clone.request_repaint();
            }
            let _ = tx.send(WorkerEvent::ScanDone { cancelled });
            ctx_clone.request_repaint();
        });
    }

    fn start_compress(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        if self.output_mode == OutputMode::SeparateDir && self.separate_out_dir.is_none() {
            self.folder_notice = Some("Выберите отдельную папку для сохранения.".to_owned());
            return;
        }
        let work: Vec<(usize, PathBuf, PathBuf)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.selected)
            .map(|(i, r)| (i, r.root.clone(), r.path.clone()))
            .collect();

        if work.is_empty() {
            self.folder_notice = Some("Отметьте хотя бы одно видео галочкой.".to_owned());
            return;
        }

        self.stop_flag = Arc::new(AtomicBool::new(false));
        let stop = self.stop_flag.clone();
        self.compressing = true;
        self.done_count = 0;
        self.total_to_run = work.len();
        self.saved_bytes = 0;
        self.folder_notice = None;

        // Re-encode user-selected rows even if already AV1/HEVC, while ALWAYS keeping allow_larger=false
        let opts = EncodeOptions {
            encoder: self.encoder,
            quality: self.quality,
            max_fps: self.max_fps,
            out_dir: if self.output_mode == OutputMode::SeparateDir {
                self.separate_out_dir.clone()
            } else {
                None
            },
            keep_original: self.output_mode == OutputMode::KeepOrig,
            force: true,
            allow_larger: false,
            dry_run: false,
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let mut cancelled = false;
            for (index, root, path) in work {
                if stop.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let _ = tx.send(WorkerEvent::CompressStart { index });
                ctx_clone.request_repaint();

                match encode_file(&tools, &root, &path, &opts) {
                    Ok(EncodeOutcome::Encoded {
                        orig_bytes,
                        new_bytes,
                        elapsed_secs,
                        ..
                    }) => {
                        let ratio = orig_bytes as f64 / new_bytes.max(1) as f64;
                        let _ = tx.send(WorkerEvent::CompressResult {
                            index,
                            orig_bytes,
                            new_bytes,
                            elapsed: elapsed_secs,
                            ratio,
                        });
                    }
                    Ok(EncodeOutcome::Skipped(reason)) => {
                        let _ = tx.send(WorkerEvent::CompressSkip { index, reason });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerEvent::CompressErr {
                            index,
                            err: format!("{e:#}"),
                        });
                    }
                }
                ctx_clone.request_repaint();
            }
            let _ = tx.send(WorkerEvent::CompressDone { cancelled });
            ctx_clone.request_repaint();
        });
    }

    fn set_share_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.share_file = Some(path.clone());
        self.share_meta = None;
        self.share_result = None;
        let Some(tools) = self.tools.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();
        thread::spawn(move || {
            match probe_video(&tools, &path) {
                Ok(info) => {
                    let meta = ShareMeta {
                        duration_secs: info.duration_secs,
                        width: info.width,
                        height: info.height,
                        fps: info.fps,
                        codec: info.video_codec.to_ascii_uppercase(),
                        size_bytes: info.size_bytes,
                        bitrate_mbps: info.bitrate_mbps(),
                    };
                    let _ = tx.send(WorkerEvent::ShareProbeOk(meta));
                }
                Err(_) => {
                    let _ = tx.send(WorkerEvent::ShareProbeErr);
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_share(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        let Some(file) = self.share_file.clone() else {
            return;
        };

        let (target, max_mb_override) = match self.share_preset {
            SharePreset::Discord => (ShareTarget::Discord, None),
            SharePreset::Telegram => (ShareTarget::Telegram, None),
            SharePreset::Custom => (ShareTarget::Discord, Some(self.custom_mb.clamp(1.0, 500.0))),
        };
        let copy_cb = self.copy_clipboard;

        self.sharing = true;
        self.share_result = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            match share_clip(&tools, &file, target, max_mb_override, None, copy_cb) {
                Ok(out_path) => {
                    let size_bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                    let _ = tx.send(WorkerEvent::ShareOk {
                        out_path,
                        size_bytes,
                        copied: copy_cb,
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::ShareErr(format!("{e:#}")));
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_watch(&mut self, ctx: &egui::Context) {
        let Some(tools) = self.tools.clone() else {
            return;
        };
        if self.watch_dirs.is_empty() {
            self.push_watch_log("Добавьте хотя бы одну папку для наблюдения.".to_owned());
            return;
        }
        self.watch_stop = Arc::new(AtomicBool::new(false));
        let stop = self.watch_stop.clone();
        let dirs = self.watch_dirs.clone();
        let poll_secs = self.watch_poll_secs.max(5);
        let opts = EncodeOptions {
            encoder: Encoder::HevcAmf,
            quality: self.watch_quality,
            max_fps: None,
            out_dir: None,
            keep_original: !self.watch_to_trash,
            force: false,
            allow_larger: false,
            dry_run: false,
        };

        let (tx, rx) = mpsc::channel();
        self.watch_rx = Some(rx);
        self.watch_running = true;
        self.watch_status = "Активен · ожидание новых откатов".to_owned();
        self.watch_status_color = SUCCESS;
        self.push_watch_log(format!("Авторежим запущен (опрос каждые {poll_secs} с)."));
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let pause_list: Vec<String> = DEFAULT_GAMES.iter().map(|s| s.to_string()).collect();
            let mut seen: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
            let mut processed: HashMap<PathBuf, (u64, SystemTime)> = HashMap::new();
            let mut last_game: Option<String> = None;

            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Some(game) = find_running_game(&pause_list) {
                    if last_game.as_deref() != Some(game.as_str()) {
                        let _ = tx.send(WatchEvent::Status(
                            format!("Пауза · запущена игра {game}"),
                            WARN,
                        ));
                        let _ = tx.send(WatchEvent::Log(format!("Пауза из-за игры: {game}")));
                        ctx_clone.request_repaint();
                        last_game = Some(game);
                    }
                } else {
                    if last_game.take().is_some() {
                        let _ = tx.send(WatchEvent::Status(
                            "Активен · ожидание новых откатов".to_owned(),
                            SUCCESS,
                        ));
                        let _ = tx.send(WatchEvent::Log(
                            "Игра закрыта, наблюдение возобновлено.".to_owned(),
                        ));
                        ctx_clone.request_repaint();
                    }

                    let files = discover_videos(&dirs);
                    for (root, path) in files {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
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
                                let name = path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("video")
                                    .to_owned();
                                let _ = tx.send(WatchEvent::Status(
                                    format!("Сжимается: {name}…"),
                                    Product::ClipPress.accent(),
                                ));
                                ctx_clone.request_repaint();

                                match encode_file(&tools, &root, &path, &opts) {
                                    Ok(EncodeOutcome::Encoded {
                                        orig_bytes,
                                        new_bytes,
                                        elapsed_secs,
                                        output_path,
                                    }) => {
                                        let ratio = orig_bytes as f64 / new_bytes.max(1) as f64;
                                        let _ = tx.send(WatchEvent::Log(format!(
                                            "Готово · {name}: {} → {} ({:.2}×, {:.1}с)",
                                            format_bytes(orig_bytes),
                                            format_bytes(new_bytes),
                                            ratio,
                                            elapsed_secs
                                        )));
                                        if let Ok(nm) = fs::metadata(&output_path) {
                                            if let Ok(nmt) = nm.modified() {
                                                processed.insert(output_path, (nm.len(), nmt));
                                            }
                                        }
                                    }
                                    Ok(EncodeOutcome::Skipped(reason)) => {
                                        let _ = tx.send(WatchEvent::Log(format!(
                                            "Пропуск {name}: {reason}"
                                        )));
                                        processed.insert(path.clone(), sig);
                                    }
                                    Err(e) => {
                                        let _ = tx
                                            .send(WatchEvent::Log(format!("Ошибка {name}: {e:#}")));
                                        processed.insert(path.clone(), sig);
                                    }
                                }
                                seen.remove(&path);
                                let _ = tx.send(WatchEvent::Status(
                                    "Активен · ожидание новых откатов".to_owned(),
                                    SUCCESS,
                                ));
                                ctx_clone.request_repaint();
                            }
                            _ => {
                                seen.insert(path, sig);
                            }
                        }
                    }
                }

                // Responsive sleep checking stop flag every 250ms
                let ticks = poll_secs * 4;
                for _ in 0..ticks {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(250));
                }
            }
            let _ = tx.send(WatchEvent::Stopped);
            ctx_clone.request_repaint();
        });
    }

    fn push_watch_log(&mut self, msg: String) {
        if self.watch_log.len() >= 100 {
            self.watch_log.pop_front();
        }
        self.watch_log.push_back(msg);
    }

    fn poll_events(&mut self) {
        if let Some(rx) = &self.rx {
            let mut clear = false;
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    WorkerEvent::ScanItem(row) => self.rows.push(row),
                    WorkerEvent::ScanError => self.scan_errors += 1,
                    WorkerEvent::ScanDone { cancelled } => {
                        self.scanning = false;
                        clear = true;
                        if cancelled {
                            self.folder_notice = Some("Сканирование остановлено.".to_owned());
                        }
                    }
                    WorkerEvent::CompressStart { index } => {
                        if let Some(r) = self.rows.get_mut(index) {
                            r.status = "Сжимается…".to_owned();
                            r.status_color = Product::ClipPress.accent();
                        }
                    }
                    WorkerEvent::CompressResult {
                        index,
                        orig_bytes,
                        new_bytes,
                        elapsed,
                        ratio,
                    } => {
                        self.done_count += 1;
                        self.saved_bytes = self
                            .saved_bytes
                            .saturating_add(orig_bytes.saturating_sub(new_bytes));
                        if let Some(r) = self.rows.get_mut(index) {
                            r.status = format!(
                                "→ {} ({:.2}×, {:.1}с)",
                                format_bytes(new_bytes),
                                ratio,
                                elapsed
                            );
                            r.status_color = SUCCESS;
                            r.size_bytes = new_bytes;
                            r.est_bytes = new_bytes;
                            if r.duration_secs > 0.1 {
                                r.bitrate_mbps =
                                    (new_bytes as f64 * 8.0) / r.duration_secs / 1_000_000.0;
                            }
                            r.already_efficient = true;
                            r.selected = false;
                            r.codec = match self.encoder {
                                Encoder::HevcAmf | Encoder::X265 => "HEVC".to_owned(),
                                Encoder::Av1Amf => "AV1".to_owned(),
                            };
                        }
                    }
                    WorkerEvent::CompressSkip { index, reason } => {
                        self.done_count += 1;
                        if let Some(r) = self.rows.get_mut(index) {
                            r.status = format!("Пропуск: {reason}");
                            r.status_color = TEXT_MUTED;
                        }
                    }
                    WorkerEvent::CompressErr { index, err } => {
                        self.done_count += 1;
                        if let Some(r) = self.rows.get_mut(index) {
                            r.status = format!("Ошибка: {err}");
                            r.status_color = DANGER;
                        }
                    }
                    WorkerEvent::CompressDone { cancelled } => {
                        self.compressing = false;
                        clear = true;
                        if cancelled {
                            self.folder_notice = Some("Остановлено пользователем.".to_owned());
                        } else if self.saved_bytes > 0 {
                            self.folder_notice = Some(format!(
                                "Готово · сэкономлено {}",
                                format_bytes(self.saved_bytes)
                            ));
                        } else {
                            self.folder_notice = Some("Готово".to_owned());
                        }
                    }
                    WorkerEvent::ShareProbeOk(meta) => {
                        self.share_meta = Some(meta);
                        clear = true;
                    }
                    WorkerEvent::ShareProbeErr => {
                        clear = true;
                    }
                    WorkerEvent::ShareOk {
                        out_path,
                        size_bytes,
                        copied,
                    } => {
                        self.sharing = false;
                        clear = true;
                        self.share_result = Some(Ok((out_path, size_bytes, copied)));
                    }
                    WorkerEvent::ShareErr(e) => {
                        self.sharing = false;
                        clear = true;
                        self.share_result = Some(Err(e));
                    }
                }
            }
            if clear {
                self.rx = None;
            }
        }

        if let Some(rx) = &self.watch_rx {
            let mut logs = Vec::new();
            let mut stopped = false;
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    WatchEvent::Status(s, c) => {
                        self.watch_status = s;
                        self.watch_status_color = c;
                    }
                    WatchEvent::Log(line) => logs.push(line),
                    WatchEvent::Stopped => stopped = true,
                }
            }
            for line in logs {
                self.push_watch_log(line);
            }
            if stopped {
                self.watch_running = false;
                self.watch_status = "Остановлен".to_owned();
                self.watch_status_color = TEXT_MUTED;
                self.watch_rx = None;
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        if self.is_busy() {
            return;
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        match self.tab {
            Tab::Folder => {
                // Do NOT auto-scan on drop — let the user press "Сканировать видео"
                self.set_targets_no_scan(dropped);
            }
            Tab::Share => {
                if let Some(first) = dropped.into_iter().find(|p| p.is_file()) {
                    self.set_share_file(first, ctx);
                }
            }
            Tab::Watch if self.watch_running => {}
            Tab::Watch => {
                for p in dropped {
                    if p.is_dir() && !self.watch_dirs.contains(&p) {
                        self.watch_dirs.push(p);
                    }
                }
            }
        }
    }

    fn targets_label(&self) -> String {
        if self.targets.is_empty() {
            "Папка не выбрана".to_owned()
        } else if self.targets.len() == 1 {
            self.targets[0].display().to_string()
        } else {
            self.targets
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("  ·  ")
        }
    }

    fn scan_control(&mut self, ui: &mut egui::Ui) {
        if self.scanning {
            if stop(ui).clicked() {
                self.stop_flag.store(true, Ordering::Relaxed);
            }
        } else if primary(
            ui,
            Icon::Scan,
            "Сканировать видео",
            self.tools.is_some() && !self.is_busy() && !self.targets.is_empty(),
        )
        .clicked()
        {
            self.start_scan(ui.ctx());
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui, enabled: bool) {
        card(ui, |ui| {
            let narrow = ui.available_width() < 820.;
            let fps = |ui: &mut egui::Ui, value: &mut Option<u32>| {
                ui.label(muted("Кадр/с"));
                select(
                    ui,
                    value,
                    &[(None, "Исходные"), (Some(60), "60"), (Some(30), "30")],
                    enabled,
                );
            };
            ui.horizontal(|ui| {
                ui.label(muted("Кодек"));
                select(
                    ui,
                    &mut self.encoder,
                    &[
                        (Encoder::HevcAmf, "HEVC"),
                        (Encoder::Av1Amf, "AV1"),
                        (Encoder::X265, "x265"),
                    ],
                    enabled,
                );
                ui.add_space(16.);
                ui.label(muted("Качество"));
                quality(ui, &mut self.quality, enabled);
                if !narrow {
                    ui.add_space(16.);
                    fps(ui, &mut self.max_fps);
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if narrow {
                    fps(ui, &mut self.max_fps);
                    ui.add_space(8.);
                }
                ui.label(muted("Оригиналы"));
                select(
                    ui,
                    &mut self.output_mode,
                    &[
                        (OutputMode::RecycleBin, "В корзину"),
                        (OutputMode::KeepOrig, "Оставить .orig"),
                    ],
                    enabled,
                );
                if choice(
                    ui,
                    if narrow {
                        "В папку"
                    } else {
                        "В отдельную папку"
                    },
                    self.output_mode == OutputMode::SeparateDir,
                    enabled,
                )
                .clicked()
                {
                    self.output_mode = OutputMode::SeparateDir;
                    if self.separate_out_dir.is_none() {
                        self.separate_out_dir = win_picker::pick_folder();
                    }
                }
            });
            if self.output_mode == OutputMode::SeparateDir {
                ui.horizontal(|ui| {
                    if action(ui, Icon::Folder, "Выбрать", enabled).clicked()
                        && let Some(d) = win_picker::pick_folder()
                    {
                        self.separate_out_dir = Some(d);
                    }
                    if let Some(d) = &self.separate_out_dir {
                        clipped(
                            ui,
                            &d.display().to_string(),
                            TEXT_MUTED,
                            ui.available_width(),
                        );
                    }
                });
            }
        });
    }

    fn render_folder_tab(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.is_busy();
        drop_card(ui, enabled, |ui| {
            ui.horizontal(|ui| {
                glyph(ui, Icon::Folder, accent(ui));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if !self.rows.is_empty() || self.scanning {
                        self.scan_control(ui);
                    }
                    if action(ui, Icon::File, "Файлы", enabled).clicked()
                        && let Some(paths) = win_picker::pick_files(Some("Видео"), VIDEO_EXTS)
                    {
                        self.set_targets_no_scan(paths);
                    }
                    if action(ui, Icon::Folder, "Папка", enabled).clicked()
                        && let Some(d) = win_picker::pick_folder()
                    {
                        self.set_targets_no_scan(vec![d]);
                    }
                    if action(ui, Icon::Reset, "Мои откаты", enabled)
                        .on_hover_text("Вернуть папки по умолчанию")
                        .clicked()
                    {
                        let dirs = default_replay_dirs();
                        if !dirs.is_empty() {
                            self.set_targets_no_scan(dirs);
                        }
                    }
                    clipped(
                        ui,
                        &self.targets_label(),
                        TEXT_PRIMARY,
                        ui.available_width(),
                    );
                });
            });
        });
        self.settings(ui, enabled);
        let notice_h = if self.folder_notice.is_some() {
            56.
        } else {
            0.
        };
        if self.rows.is_empty() {
            let h = ui.available_height() - 26. - notice_h;
            drop_card(ui, enabled, |ui| {
                if self.scanning {
                    progress(ui, "Чтение параметров видео…", 0.);
                } else {
                    let (title, hint) = if dragging(ui) && enabled {
                        (
                            "Отпустите видео или папку",
                            "Выбранные пути появятся вверху",
                        )
                    } else if self.has_scanned {
                        (
                            "Видео не найдены",
                            "Проверьте выбранные папки или добавьте другие файлы",
                        )
                    } else {
                        (
                            "Перетащите видео или папку",
                            "Проверьте выбранные папки и запустите сканирование",
                        )
                    };
                    empty(ui, Product::ClipPress, h, title, hint, |ui| {
                        self.scan_control(ui)
                    });
                }
            });
        } else {
            if self.scanning {
                progress(ui, &format!("Найдено видео · {}", self.rows.len()), 0.);
            } else {
                ui.horizontal_wrapped(|ui| {
                    if choice(ui, "Только H.264", false, enabled).clicked() {
                        for r in &mut self.rows {
                            r.selected = !r.already_efficient;
                        }
                    }
                    ui.label(muted("Битрейт от"));
                    ui.add_enabled(
                        enabled,
                        egui::DragValue::new(&mut self.fat_threshold_mbps)
                            .range(5.0..=100.0)
                            .speed(1.)
                            .suffix(" Мбит/с"),
                    );
                    if choice(ui, "Выбрать", false, enabled).clicked() {
                        for r in &mut self.rows {
                            r.selected = r.bitrate_mbps >= self.fat_threshold_mbps;
                        }
                    }
                    for (label, state) in [("Все", true), ("Снять все", false)] {
                        if choice(ui, label, false, enabled).clicked() {
                            for r in &mut self.rows {
                                r.selected = state;
                            }
                        }
                    }
                    if self.scan_errors > 0 {
                        badge(ui, &format!("Ошибок · {}", self.scan_errors), WARN);
                    }
                });
            }
            let mut share = None;
            let h = (ui.available_height() - 26. - notice_h - if self.scanning { 0. } else { 52. })
                .max(68.);
            drop_card(ui, enabled, |ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                egui::ScrollArea::vertical()
                    .id_salt("videos")
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show_rows(ui, 40., self.rows.len(), |ui, range| {
                        for index in range {
                            let r = &mut self.rows[index];
                            row(ui, |ui| {
                                ui.add_enabled(
                                    enabled,
                                    egui::Checkbox::without_text(&mut r.selected),
                                );
                                glyph(ui, Icon::Video, TEXT_MUTED);
                                badge(
                                    ui,
                                    codec(&r.codec),
                                    if r.already_efficient {
                                        TEXT_MUTED
                                    } else {
                                        accent(ui)
                                    },
                                );
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if action(ui, Icon::Share, "", enabled)
                                        .on_hover_text("Подготовить для Discord или Telegram")
                                        .clicked()
                                    {
                                        share = Some(r.path.clone());
                                    }
                                    if action(ui, Icon::Reveal, "", true)
                                        .on_hover_text("Показать в папке")
                                        .clicked()
                                    {
                                        reveal_in_file_manager(&r.path);
                                    }
                                    if action(ui, Icon::Play, "", true)
                                        .on_hover_text("Открыть видео")
                                        .clicked()
                                    {
                                        open_file_default(&r.path);
                                    }
                                    let wide = ui.available_width() > 560.;
                                    clipped(
                                        ui,
                                        &r.status,
                                        r.status_color,
                                        if wide { 136. } else { 84. },
                                    );
                                    glyph(
                                        ui,
                                        match r.status_color {
                                            SUCCESS => Icon::Done,
                                            DANGER => Icon::Error,
                                            TEXT_MUTED => Icon::Done,
                                            TEXT_PRIMARY => Icon::Compress,
                                            _ => Icon::Working,
                                        },
                                        r.status_color,
                                    );
                                    badge(
                                        ui,
                                        &format!("{:.1} Мбит/с", r.bitrate_mbps).replace('.', ","),
                                        if r.bitrate_mbps >= self.fat_threshold_mbps {
                                            WARN
                                        } else {
                                            TEXT_MUTED
                                        },
                                    );
                                    ui.label(muted(format_bytes(r.size_bytes)));
                                    let details =
                                        format!("{}×{} · {:.0} кадр/с", r.width, r.height, r.fps);
                                    if wide {
                                        ui.label(muted(&details));
                                    }
                                    ui.add(egui::Label::new(&r.display_name).truncate())
                                        .on_hover_text(format!("{}\n{details}", r.path.display()));
                                });
                            });
                        }
                    });
            });
            if let Some(path) = share {
                self.tab = Tab::Share;
                self.set_share_file(path, ui.ctx());
            }
            if self.compressing {
                ui.horizontal(|ui| {
                    if stop(ui).clicked() {
                        self.stop_flag.store(true, Ordering::Relaxed);
                    }
                    progress(
                        ui,
                        &format!(
                            "Сжато {} из {} · Сэкономлено {}",
                            self.done_count,
                            self.total_to_run,
                            format_bytes(self.saved_bytes)
                        ),
                        self.done_count as f32 / self.total_to_run.max(1) as f32,
                    );
                });
            } else if !self.scanning {
                let (count, bytes) = self
                    .rows
                    .iter()
                    .filter(|r| r.selected)
                    .fold((0, 0u64), |(n, b), r| (n + 1, b + r.size_bytes));
                ui.horizontal(|ui| {
                    ui.label(muted(format!(
                        "Выбрано {} из {}  ·  {}",
                        count,
                        self.rows.len(),
                        format_bytes(bytes)
                    )));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if primary(ui, Icon::Compress, "Сжать выбранные", enabled && count > 0)
                            .clicked()
                        {
                            self.start_compress(ui.ctx());
                        }
                    });
                });
            }
        }
        if let Some(note) = &self.folder_notice {
            let (icon, color) = if note.starts_with("Готово") {
                (Icon::Done, SUCCESS)
            } else {
                (Icon::Pause, WARN)
            };
            banner(ui, "folder-notice", icon, color, note, |_| {});
        }
    }
    fn render_share_tab(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.is_busy();
        let mut pick = false;
        let h = (ui.available_height() - 166.).max(156.);
        drop_card(ui, enabled, |ui| {
            if let Some(file) = &self.share_file {
                ui.horizontal(|ui| {
                    glyph(ui, Icon::Video, accent(ui));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        pick = action(ui, Icon::File, "Другое видео", enabled).clicked();
                        clipped(
                            ui,
                            &file.display().to_string(),
                            TEXT_PRIMARY,
                            ui.available_width(),
                        );
                    });
                });
                if let Some(m) = &self.share_meta {
                    ui.horizontal_wrapped(|ui| {
                        badge(ui, codec(&m.codec), accent(ui));
                        badge(ui, &format!("{:.1} Мбит/с", m.bitrate_mbps), TEXT_MUTED);
                        ui.label(muted(format!(
                            "{}×{}  ·  {:.1} кадр/с  ·  {:.1} с  ·  {}",
                            m.width,
                            m.height,
                            m.fps,
                            m.duration_secs,
                            format_bytes(m.size_bytes)
                        )));
                    });
                }
            } else {
                empty(
                    ui,
                    Product::ClipPress,
                    h,
                    "Перетащите видео",
                    "Подготовьте копию для Discord или Telegram",
                    |ui| {
                        pick = primary(ui, Icon::Video, "Выбрать видео", enabled).clicked();
                    },
                );
            }
        });
        if pick && let Some(file) = win_picker::pick_file(Some("Видео"), VIDEO_EXTS) {
            self.set_share_file(file, ui.ctx());
        }
        card(ui, |ui| {
            ui.label(heading("Размер для отправки", 16.));
            ui.horizontal_wrapped(|ui| {
                select(
                    ui,
                    &mut self.share_preset,
                    &[
                        (SharePreset::Discord, "Discord · до 10 МБ"),
                        (SharePreset::Telegram, "Telegram · до 50 МБ"),
                        (SharePreset::Custom, "Свой размер"),
                    ],
                    enabled,
                );
                if self.share_preset == SharePreset::Custom {
                    ui.add_enabled(
                        enabled,
                        egui::DragValue::new(&mut self.custom_mb)
                            .range(1.0..=500.0)
                            .speed(0.5)
                            .suffix(" МБ"),
                    );
                }
            });
            ui.add_enabled(
                enabled,
                egui::Checkbox::new(
                    &mut self.copy_clipboard,
                    "Скопировать файл в буфер обмена для вставки через Ctrl+V",
                ),
            );
        });
        if self.sharing {
            progress(ui, "Сжатие видео для отправки…", 0.);
        } else if self.share_file.is_some()
            && primary(ui, Icon::Share, "Сжать для отправки", enabled).clicked()
        {
            self.start_share(ui.ctx());
        }
        if let Some(res) = &self.share_result {
            match res {
                Ok((path, size, copied)) => {
                    let tail = if *copied {
                        " · Файл в буфере обмена"
                    } else {
                        ""
                    };
                    banner(
                        ui,
                        "share",
                        Icon::Done,
                        SUCCESS,
                        &format!("Готово · {}{tail}", format_bytes(*size)),
                        |ui| {
                            if action(ui, Icon::Reveal, "Показать в папке", true).clicked()
                            {
                                reveal_in_file_manager(path);
                            }
                            if action(ui, Icon::Play, "Открыть", true).clicked() {
                                open_file_default(path);
                            }
                        },
                    );
                    clipped(
                        ui,
                        &path.display().to_string(),
                        TEXT_MUTED,
                        ui.available_width(),
                    );
                }
                Err(err) => banner(
                    ui,
                    "share",
                    Icon::Error,
                    DANGER,
                    &format!("Ошибка: {err}"),
                    |_| {},
                ),
            }
        }
    }

    fn render_watch_tab(&mut self, ui: &mut egui::Ui) {
        let running = self.watch_running;
        let icon = if !running {
            Icon::Stop
        } else if self.watch_status_color == WARN {
            Icon::Pause
        } else {
            Icon::Working
        };
        let mut start = false;
        banner(
            ui,
            "watch",
            icon,
            self.watch_status_color,
            &self.watch_status,
            |ui| {
                if running {
                    if stop(ui).clicked() {
                        self.watch_stop.store(true, Ordering::Relaxed);
                    }
                } else {
                    start = primary(
                        ui,
                        Icon::Play,
                        "Запустить авторежим",
                        !self.watch_dirs.is_empty(),
                    )
                    .clicked();
                }
            },
        );
        if start {
            self.start_watch(ui.ctx());
        }
        drop_card(ui, !running && !self.is_busy(), |ui| {
            ui.horizontal(|ui| {
                ui.label(heading("Папки для наблюдения", 16.));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if action(ui, Icon::Folder, "Добавить папку", !running).clicked()
                        && let Some(d) = win_picker::pick_folder()
                        && !self.watch_dirs.contains(&d)
                    {
                        self.watch_dirs.push(d);
                    }
                    if action(ui, Icon::Reset, "Сбросить", !running).clicked() {
                        self.watch_dirs = default_replay_dirs();
                    }
                });
            });
            if self.watch_dirs.is_empty() {
                ui.label(muted("Перетащите сюда папки с записями"));
            }
            let mut remove = None;
            for (idx, dir) in self.watch_dirs.iter().enumerate() {
                row(ui, |ui| {
                    glyph(ui, Icon::Folder, TEXT_MUTED);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if action(ui, Icon::Remove, "", !running)
                            .on_hover_text("Убрать из списка")
                            .clicked()
                        {
                            remove = Some(idx);
                        }
                        clipped(
                            ui,
                            &dir.display().to_string(),
                            TEXT_PRIMARY,
                            ui.available_width(),
                        );
                    });
                });
            }
            if let Some(idx) = remove {
                self.watch_dirs.remove(idx);
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(muted("Интервал"));
                ui.add_enabled(
                    !running,
                    egui::DragValue::new(&mut self.watch_poll_secs)
                        .range(5..=120)
                        .suffix(" с"),
                );
                ui.label(muted("Качество"));
                quality(ui, &mut self.watch_quality, !running);
                ui.add_enabled(
                    !running,
                    egui::Checkbox::new(&mut self.watch_to_trash, "Оригиналы в корзину"),
                );
            });
            ui.label(muted("Во время игры авторежим приостанавливает сжатие"));
        });
        let h = (ui.available_height() - 60.).max(84.);
        card(ui, |ui| {
            ui.label(heading("Последние события", 16.));
            egui::ScrollArea::vertical()
                .id_salt("events")
                .max_height(h)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if self.watch_log.is_empty() {
                        ui.label(muted("Событий пока нет"));
                    }
                    for line in &self.watch_log {
                        ui.label(line);
                    }
                });
        });
    }
}
const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "m4v"];
fn codec(name: &str) -> &str {
    match name {
        "H264" => "H.264",
        "H265" => "HEVC",
        _ => name,
    }
}
fn quality(ui: &mut egui::Ui, value: &mut Quality, enabled: bool) {
    select(
        ui,
        value,
        &[
            (Quality::High, "Высокое"),
            (Quality::Balanced, "Баланс"),
            (Quality::Compact, "Компактно"),
        ],
        enabled,
    );
}

impl ClipPressApp {
    fn render(&mut self, ui: &mut egui::Ui) {
        self.poll_events();
        let ctx = ui.ctx().clone();
        self.handle_drops(&ctx);
        egui::CentralPanel::default()
            .frame(window())
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    brand(ui, Product::ClipPress);
                    if ui.available_width() > 660. {
                        ui.label(muted("RX 9070"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        tabs(
                            ui,
                            &mut self.tab,
                            &[
                                (Tab::Watch, Icon::Watch, "Авторежим"),
                                (Tab::Share, Icon::Share, "Discord / Telegram"),
                                (Tab::Folder, Icon::Compress, "Сжатие"),
                            ],
                        );
                    });
                });
                ui.add_space(8.);
                if let Some(err) = &self.tool_error {
                    banner(
                        ui,
                        "ffmpeg",
                        Icon::Error,
                        DANGER,
                        &format!("Не найден FFmpeg или FFprobe: {err}"),
                        |_| {},
                    );
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt(self.tab as u8)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.;
                        match self.tab {
                            Tab::Folder => self.render_folder_tab(ui),
                            Tab::Share => self.render_share_tab(ui),
                            Tab::Watch => self.render_watch_tab(ui),
                        }
                    });
            });
    }
}

impl eframe::App for ClipPressApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_flag.store(true, Ordering::Relaxed);
        self.watch_stop.store(true, Ordering::Relaxed);
    }
}

pub fn run_gui(detach_console: bool) -> anyhow::Result<()> {
    if detach_console {
        detach_standalone_console();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([740.0, 440.0])
            .with_icon(Product::ClipPress.window_icon())
            .with_title("ClipPress"),
        ..Default::default()
    };
    eframe::run_native(
        "ClipPress",
        options,
        Box::new(|cc| Ok(Box::new(ClipPressApp::new(&cc.egui_ctx)))),
    )
    .map_err(|e| anyhow::anyhow!("Ошибка интерфейса: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug)]
    struct Drop(PathBuf);
    impl egui::DroppedFile for Drop {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("A drop should only set the target path")
        }
    }

    #[test]
    fn startup_folder_selection_and_drop_wait_for_scan_and_go_idle() {
        let ctx = egui::Context::default();
        let mut app = ClipPressApp::new(&ctx);
        assert!(!app.has_scanned && app.rx.is_none());
        app.set_targets_no_scan(vec![PathBuf::from("Папка")]);
        assert!(!app.has_scanned && app.rx.is_none());
        let target = PathBuf::from("Запись.mp4");
        for frame in 0..8 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(740., 440.),
                )),
                time: Some(frame as f64 / 4.),
                ..Default::default()
            };
            if frame == 1 {
                input.dropped_files.push(Arc::new(Drop(target.clone())));
            }
            let mut output = ctx.run_ui(input, |ui| app.render(ui));
            output.textures_delta.clear();
            assert!(!app.scanning && !app.has_scanned && app.rx.is_none());
        }
        assert_eq!(app.targets, [target]);
        assert!(!ctx.has_requested_repaint());
    }
}
