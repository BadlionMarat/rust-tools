use crate::context_menu;
use crate::scanner::{ArchiveEntryInfo, ArchiveFormat, Level, ProgressTracker};
use crate::{
    PackStats, UnpackStats, default_output_path, list_core, pack_core, test_core, unpack_core,
};
use eframe::egui::{self, Align};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use ui_kit::*;
use win_picker::reveal_in_file_manager;

const TAR_ZST_AUTO_LIST_MAX: u64 = 50 * 1024 * 1024; // 50 MiB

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

enum WorkerEvent {
    ListOk(Vec<ArchiveEntryInfo>),
    ListErr(String),
    PackOk(PackStats),
    UnpackOk(UnpackStats),
    TestOk(String),
    Cancelled,
    Err(String),
}

enum ResultBanner {
    Pack { out_path: PathBuf, text: String },
    Unpack { dest_dir: PathBuf, text: String },
    Test(String),
    Cancelled,
    Error(String),
}

struct UltraPackApp {
    inputs: Vec<PathBuf>,
    directories: Vec<bool>,
    archive_size: u64,
    expanded_size: u64,
    matches: Vec<usize>,
    format: ArchiveFormat,
    level: Level,
    out_archive: String,
    out_extract_dir: String,
    context_menu_on: bool,

    // Archive viewer state
    archive_entries: Option<Vec<ArchiveEntryInfo>>,
    archive_list_error: Option<String>,
    archive_listing: bool,
    archive_filter: String,

    // Worker & progress
    busy: bool,
    busy_label: String,
    tracker: Option<Arc<ProgressTracker>>,
    result: Option<ResultBanner>,
    rx: Option<Receiver<WorkerEvent>>,
    list_rx: Option<Receiver<WorkerEvent>>,
}

impl UltraPackApp {
    fn new(ctx: &egui::Context, initial_paths: Vec<PathBuf>) -> Self {
        setup(ctx, Product::UltraPack);
        let mut app = Self {
            inputs: Vec::new(),
            directories: Vec::new(),
            archive_size: 0,
            expanded_size: 0,
            matches: Vec::new(),
            format: ArchiveFormat::Zip,
            level: Level::Balanced,
            out_archive: String::new(),
            out_extract_dir: String::new(),
            context_menu_on: context_menu::is_installed(),
            archive_entries: None,
            archive_list_error: None,
            archive_listing: false,
            archive_filter: String::new(),
            busy: false,
            busy_label: String::new(),
            tracker: None,
            result: None,
            rx: None,
            list_rx: None,
        };
        let existing: Vec<PathBuf> = initial_paths.into_iter().filter(|p| p.exists()).collect();
        if !existing.is_empty() {
            app.set_inputs(existing, ctx);
        }
        app
    }

    fn selected_single_archive(&self) -> Option<(PathBuf, ArchiveFormat)> {
        if self.inputs.len() != 1 {
            return None;
        }
        let p = &self.inputs[0];
        if !self.directories[0] {
            ArchiveFormat::from_path(p).map(|fmt| (p.clone(), fmt))
        } else {
            None
        }
    }

    fn sync_default_output(&mut self) {
        if self.inputs.is_empty() || self.selected_single_archive().is_some() {
            self.out_archive.clear();
            return;
        }
        let p = default_output_path(&self.inputs, self.format);
        self.out_archive = p.to_string_lossy().into_owned();
    }

    fn swap_output_extension(&mut self) {
        if self.out_archive.trim().is_empty() {
            self.sync_default_output();
            return;
        }
        let cur = self.out_archive.trim().to_owned();
        let lower = cur.to_ascii_lowercase();
        let base = if lower.ends_with(".tar.zst") {
            &cur[..cur.len() - 8]
        } else if lower.ends_with(".tzst") {
            &cur[..cur.len() - 5]
        } else if lower.ends_with(".zip") {
            &cur[..cur.len() - 4]
        } else if lower.ends_with(".7z") {
            &cur[..cur.len() - 3]
        } else {
            cur.as_str()
        };
        self.out_archive = format!("{base}.{}", self.format.extension());
    }

    fn reset_archive_view(&mut self) {
        self.archive_entries = None;
        self.archive_list_error = None;
        self.archive_listing = false;
        self.archive_filter.clear();
        self.matches.clear();
        self.expanded_size = 0;
        self.list_rx = None;
    }

    fn on_inputs_changed(&mut self, ctx: &egui::Context) {
        self.directories = self.inputs.iter().map(|p| p.is_dir()).collect();
        self.result = None;
        self.out_extract_dir.clear();
        self.reset_archive_view();
        self.sync_default_output();

        if let Some((archive, fmt)) = self.selected_single_archive() {
            let size = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
            self.archive_size = size;
            let auto_list = fmt != ArchiveFormat::TarZst || size <= TAR_ZST_AUTO_LIST_MAX;
            if auto_list {
                self.start_list_archive(ctx, archive);
            }
        }
    }

    fn set_inputs(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        if paths.is_empty() {
            return;
        }
        self.inputs = paths;
        self.on_inputs_changed(ctx);
    }

    fn start_list_archive(&mut self, ctx: &egui::Context, archive: PathBuf) {
        self.archive_listing = true;
        self.archive_entries = None;
        self.archive_list_error = None;
        let (tx, rx) = mpsc::channel();
        self.list_rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            match list_core(&archive) {
                Ok(entries) => {
                    let _ = tx.send(WorkerEvent::ListOk(entries));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::ListErr(format!("{e:#}")));
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_pack(&mut self, ctx: &egui::Context) {
        let inputs = self.inputs.clone();
        if inputs.is_empty() {
            return;
        }
        let fmt = self.format;
        let level = self.level;
        let out_opt = if self.out_archive.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.out_archive.trim()))
        };

        let tracker = ProgressTracker::new(0, 0);
        let tr_worker = tracker.clone();
        self.tracker = Some(tracker);
        self.busy = true;
        self.busy_label = format!("Упаковка в .{}…", fmt.extension());
        self.result = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            match pack_core(
                &inputs,
                out_opt.as_deref(),
                Some(fmt),
                level,
                Some(&tr_worker),
            ) {
                Ok(stats) => {
                    let _ = tx.send(WorkerEvent::PackOk(stats));
                }
                Err(e) => {
                    if tr_worker.is_cancelled() {
                        let _ = tx.send(WorkerEvent::Cancelled);
                    } else {
                        let _ = tx.send(WorkerEvent::Err(format!("{e:#}")));
                    }
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_unpack(&mut self, ctx: &egui::Context, archive: PathBuf) {
        let out_opt = if self.out_extract_dir.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.out_extract_dir.trim()))
        };

        let tracker = ProgressTracker::new(0, 0);
        let tr_worker = tracker.clone();
        self.tracker = Some(tracker);
        self.busy = true;
        self.busy_label = "Распаковка…".to_owned();
        self.result = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            match unpack_core(&archive, out_opt.as_deref(), Some(&tr_worker)) {
                Ok(stats) => {
                    let _ = tx.send(WorkerEvent::UnpackOk(stats));
                }
                Err(e) => {
                    if tr_worker.is_cancelled() {
                        let _ = tx.send(WorkerEvent::Cancelled);
                    } else {
                        let _ = tx.send(WorkerEvent::Err(format!("{e:#}")));
                    }
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn start_test(&mut self, ctx: &egui::Context, archive: PathBuf) {
        let tracker = ProgressTracker::new(0, 0);
        let tr_worker = tracker.clone();
        self.tracker = Some(tracker);
        self.busy = true;
        self.busy_label = "Проверка целостности…".to_owned();
        self.result = None;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            match test_core(&archive, Some(&tr_worker)) {
                Ok(summary) => {
                    let _ = tx.send(WorkerEvent::TestOk(summary));
                }
                Err(e) => {
                    if tr_worker.is_cancelled() {
                        let _ = tx.send(WorkerEvent::Cancelled);
                    } else {
                        let _ = tx.send(WorkerEvent::Err(format!("{e:#}")));
                    }
                }
            }
            ctx_clone.request_repaint();
        });
    }

    fn poll_events(&mut self) {
        if let Some(rx) = &self.list_rx {
            if let Ok(ev) = rx.try_recv() {
                self.archive_listing = false;
                self.list_rx = None;
                match ev {
                    WorkerEvent::ListOk(entries) => {
                        self.expanded_size = entries
                            .iter()
                            .fold(0u64, |sum, e| sum.saturating_add(e.size));
                        self.archive_entries = Some(entries);
                    }
                    WorkerEvent::ListErr(e) => self.archive_list_error = Some(e),
                    _ => {}
                }
            }
        }

        if let Some(rx) = &self.rx {
            if let Ok(ev) = rx.try_recv() {
                self.busy = false;
                self.tracker = None;
                self.rx = None;
                self.result = Some(match ev {
                    WorkerEvent::PackOk(s) => {
                        let ratio = s.raw_bytes as f64 / s.comp_bytes.max(1) as f64;
                        ResultBanner::Pack {
                            out_path: s.out_path,
                            text: format!(
                                "Готово: {} → {} ({:.2}×) · {:.2} с",
                                format_bytes(s.raw_bytes),
                                format_bytes(s.comp_bytes),
                                ratio,
                                s.elapsed_secs
                            ),
                        }
                    }
                    WorkerEvent::UnpackOk(s) => ResultBanner::Unpack {
                        text: format!(
                            "Распаковано в {} · {:.2} с",
                            s.dest_dir.display(),
                            s.elapsed_secs
                        ),
                        dest_dir: s.dest_dir,
                    },
                    WorkerEvent::TestOk(msg) => ResultBanner::Test(msg),
                    WorkerEvent::Cancelled => ResultBanner::Cancelled,
                    WorkerEvent::Err(e) => ResultBanner::Error(e),
                    WorkerEvent::ListOk(_) | WorkerEvent::ListErr(_) => return,
                });
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.set_inputs(dropped, ctx);
        }
    }

    fn render_progress_bar(&self, ui: &mut egui::Ui) {
        if let Some(tr) = &self.tracker {
            let done = tr.done_bytes.load(Ordering::Relaxed);
            let total = tr.total_bytes.load(Ordering::Relaxed);
            let fraction = (done as f32 / total.max(1) as f32).min(1.);
            let text = if total > 0 {
                format!(
                    "{}  {:.0}%  ·  {} из {}",
                    self.busy_label,
                    fraction * 100.,
                    format_bytes(done),
                    format_bytes(total)
                )
            } else {
                self.busy_label.clone()
            };
            ui.horizontal(|ui| {
                if stop(ui).clicked() {
                    tr.cancel.store(true, Ordering::Relaxed);
                }
                progress(ui, &text, fraction);
            });
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            brand(ui, Product::UltraPack);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let label = if self.context_menu_on {
                    "Меню ПКМ включено"
                } else {
                    "Меню ПКМ выключено"
                };
                if toggle(ui, Icon::Settings, label, self.context_menu_on)
                    .on_hover_text(
                        "Добавить или убрать команды UltraPack в контекстном меню Windows",
                    )
                    .clicked()
                {
                    let result = if self.context_menu_on {
                        context_menu::uninstall()
                    } else {
                        context_menu::install()
                    };
                    match result {
                        Ok(()) => self.context_menu_on = context_menu::is_installed(),
                        Err(e) => self.result = Some(ResultBanner::Error(format!("{e:#}"))),
                    }
                }
            });
        });
        ui.add_space(8.);
    }

    fn sources(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.busy;
        let mut remove = None;
        let mut add = Vec::new();
        let mut clear = false;
        let h = (ui.available_height() - 166.).max(176.);
        drop_card(ui, enabled, |ui| {
            if self.inputs.is_empty() {
                let title = if dragging(ui) {
                    "Отпустите файлы здесь"
                } else {
                    "Перетащите файлы или папку"
                };
                empty(
                    ui,
                    Product::UltraPack,
                    h,
                    title,
                    "Архив можно открыть, проверить или распаковать",
                    |ui| {
                        if primary(ui, Icon::File, "Файлы или архив", enabled).clicked()
                            && let Some(paths) = win_picker::pick_files(None, &[])
                        {
                            add = paths;
                        }
                        if action(ui, Icon::Folder, "Папка", enabled).clicked()
                            && let Some(d) = win_picker::pick_folder()
                        {
                            add.push(d);
                        }
                    },
                );
            } else {
                ui.horizontal(|ui| {
                    ui.label(heading(&format!("Выбрано · {}", self.inputs.len()), 16.));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        clear = action(ui, Icon::Remove, "Очистить", enabled).clicked();
                        if action(ui, Icon::Folder, "Папка", enabled).clicked()
                            && let Some(d) = win_picker::pick_folder()
                        {
                            add.push(d);
                        }
                        if action(ui, Icon::File, "Файлы", enabled).clicked()
                            && let Some(paths) = win_picker::pick_files(None, &[])
                        {
                            add = paths;
                        }
                    });
                });
                ui.spacing_mut().item_spacing.y = 4.;
                egui::ScrollArea::vertical()
                    .id_salt("inputs")
                    .max_height(h.min(200.))
                    .auto_shrink([false, true])
                    .show_rows(ui, 40., self.inputs.len(), |ui, range| {
                        for idx in range {
                            let path = &self.inputs[idx];
                            let dir = self.directories[idx];
                            let format = if dir {
                                None
                            } else {
                                ArchiveFormat::from_path(path)
                            };
                            row(ui, |ui| {
                                let icon = if dir {
                                    Icon::Folder
                                } else if format.is_some() {
                                    Icon::Archive
                                } else {
                                    Icon::File
                                };
                                glyph(ui, icon, accent(ui));
                                if let Some(fmt) = format {
                                    badge(ui, &format!(".{}", fmt.extension()), accent(ui));
                                }
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if action(ui, Icon::Remove, "", enabled)
                                        .on_hover_text("Убрать из списка")
                                        .clicked()
                                    {
                                        remove = Some(idx);
                                    }
                                    clipped(
                                        ui,
                                        &path.display().to_string(),
                                        TEXT_PRIMARY,
                                        ui.available_width(),
                                    );
                                });
                            });
                        }
                    });
            }
        });
        if clear {
            self.inputs.clear();
        } else if let Some(idx) = remove {
            self.inputs.remove(idx);
        } else if !add.is_empty() {
            for path in add {
                if !self.inputs.contains(&path) {
                    self.inputs.push(path);
                }
            }
        } else {
            return;
        }
        self.on_inputs_changed(ui.ctx());
    }

    fn pack_options(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.busy;
        let empty = self.inputs.is_empty();
        card(ui, |ui| {
            ui.label(heading("Параметры упаковки", 16.));
            ui.horizontal_wrapped(|ui| {
                ui.add_sized(
                    [68., 28.],
                    egui::Label::new(muted("Формат")).halign(Align::Min),
                );
                for (fmt, desc) in [
                    (ArchiveFormat::Zip, "Совместимость"),
                    (ArchiveFormat::SevenZ, "Сильное сжатие"),
                    (ArchiveFormat::TarZst, "Скорость"),
                ] {
                    if choice(
                        ui,
                        &format!(".{}", fmt.extension()),
                        self.format == fmt,
                        enabled,
                    )
                    .on_hover_text(desc)
                    .clicked()
                    {
                        self.format = fmt;
                        self.swap_output_extension();
                    }
                }
                ui.add_space(4.);
                ui.label(muted(match self.format {
                    ArchiveFormat::Zip => "Универсальный формат",
                    ArchiveFormat::SevenZ => "Сильное сжатие",
                    ArchiveFormat::TarZst => "Быстрая упаковка",
                }));
            });
            ui.horizontal(|ui| {
                ui.add_sized(
                    [68., 28.],
                    egui::Label::new(muted("Уровень")).halign(Align::Min),
                );
                select(
                    ui,
                    &mut self.level,
                    &[
                        (Level::Fast, "Быстро"),
                        (Level::Balanced, "Баланс"),
                        (Level::Max, "Максимум"),
                    ],
                    enabled,
                );
            });
            if !empty {
                ui.separator();
                ui.label(muted("Куда сохранить архив"));
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        enabled,
                        egui::TextEdit::singleline(&mut self.out_archive)
                            .desired_width(ui.available_width() - 132.),
                    );
                    if action(ui, Icon::Folder, "Выбрать", enabled).clicked() {
                        let name = Path::new(&self.out_archive)
                            .file_name()
                            .map(|n| n.to_string_lossy());
                        if let Some(path) = win_picker::save_file(
                            name.as_deref(),
                            Some("Архив"),
                            &[self.format.extension(), "zip", "7z", "zst"],
                        ) {
                            self.out_archive = path.to_string_lossy().into_owned();
                        }
                    }
                });
            }
        });
        if empty {
            return;
        }
        if self.busy {
            self.render_progress_bar(ui);
        } else if primary(ui, Icon::Archive, "Упаковать", true).clicked() {
            self.start_pack(ui.ctx());
        }
    }
    fn archive_panel(&mut self, ui: &mut egui::Ui, archive: PathBuf, fmt: ArchiveFormat) {
        let enabled = !self.busy;
        let mut load = false;
        let reserve = if self.result.is_some() { 224. } else { 152. };
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(heading("Содержимое архива", 16.));
                badge(ui, &format!(".{}", fmt.extension()), accent(ui));
                ui.label(muted(format_bytes(self.archive_size)));
                if let Some(entries) = &self.archive_entries {
                    ui.label(muted(format!(
                        "·  Записей {}  ·  {}",
                        entries.len(),
                        format_bytes(self.expanded_size)
                    )));
                }
            });
            if self.archive_listing {
                progress(ui, "Чтение списка файлов…", 0.);
            } else if let Some(err) = &self.archive_list_error {
                banner(
                    ui,
                    "list",
                    Icon::Error,
                    DANGER,
                    &format!("Не удалось открыть список: {err}"),
                    |_| {},
                );
            } else if let Some(entries) = &self.archive_entries {
                if entries.len() > 10
                    && ui
                        .add(
                            egui::TextEdit::singleline(&mut self.archive_filter)
                                .hint_text("Поиск по архиву")
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                {
                    let needle = self.archive_filter.to_lowercase();
                    self.matches = entries
                        .iter()
                        .enumerate()
                        .filter_map(|(i, e)| e.name.to_lowercase().contains(&needle).then_some(i))
                        .collect();
                }
                let filtered = !self.archive_filter.is_empty();
                let count = if filtered {
                    self.matches.len()
                } else {
                    entries.len()
                };
                if count == 0 {
                    ui.label(muted(if filtered {
                        "Ничего не найдено"
                    } else {
                        "Архив пуст"
                    }));
                }
                let h = (ui.available_height() - reserve).max(72.);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    egui::ScrollArea::vertical()
                        .id_salt("entries")
                        .max_height(h)
                        .auto_shrink([false, true])
                        .show_rows(ui, 32., count, |ui, range| {
                            for idx in range {
                                let entry =
                                    &entries[if filtered { self.matches[idx] } else { idx }];
                                row(ui, |ui| {
                                    glyph(
                                        ui,
                                        if entry.is_dir {
                                            Icon::Folder
                                        } else {
                                            Icon::File
                                        },
                                        if entry.is_dir { accent(ui) } else { TEXT_MUTED },
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(Align::Center),
                                        |ui| {
                                            ui.label(muted(if entry.is_dir {
                                                "Папка".to_owned()
                                            } else {
                                                format_bytes(entry.size)
                                            }));
                                            clipped(
                                                ui,
                                                &entry.name,
                                                TEXT_PRIMARY,
                                                ui.available_width(),
                                            );
                                        },
                                    );
                                });
                            }
                        });
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(muted("Большой архив · список загружается по запросу"));
                    load = action(ui, Icon::List, "Показать файлы", enabled).clicked();
                });
            }
            ui.separator();
            ui.label(muted("Куда распаковать"));
            ui.horizontal(|ui| {
                ui.add_enabled(
                    enabled,
                    egui::TextEdit::singleline(&mut self.out_extract_dir)
                        .hint_text("Рядом с архивом")
                        .desired_width(ui.available_width() - 132.),
                );
                if action(ui, Icon::Folder, "Выбрать", enabled).clicked()
                    && let Some(d) = win_picker::pick_folder()
                {
                    self.out_extract_dir = d.to_string_lossy().into_owned();
                }
            });
        });
        if load {
            self.start_list_archive(ui.ctx(), archive.clone());
        }
        if self.busy {
            self.render_progress_bar(ui);
        } else {
            ui.horizontal(|ui| {
                if primary(ui, Icon::Extract, "Распаковать", true).clicked() {
                    self.start_unpack(ui.ctx(), archive.clone());
                }
                if action(ui, Icon::Verify, "Проверить целостность", true).clicked()
                {
                    self.start_test(ui.ctx(), archive);
                }
            });
        }
    }

    fn result_banner(&self, ui: &mut egui::Ui) {
        let Some(result) = &self.result else {
            return;
        };
        let (icon, color, text, reveal) = match result {
            ResultBanner::Pack { out_path, text } => (
                Icon::Done,
                SUCCESS,
                text.as_str(),
                Some((out_path, "Показать в папке")),
            ),
            ResultBanner::Unpack { dest_dir, text } => (
                Icon::Done,
                SUCCESS,
                text.as_str(),
                Some((dest_dir, "Открыть папку")),
            ),
            ResultBanner::Test(msg) => (Icon::Verify, SUCCESS, msg.as_str(), None),
            ResultBanner::Cancelled => (Icon::Stop, TEXT_MUTED, "Операция отменена", None),
            ResultBanner::Error(err) => (Icon::Error, DANGER, err.as_str(), None),
        };
        banner(ui, "result", icon, color, text, |ui| {
            if let Some((path, label)) = reveal
                && action(ui, Icon::Reveal, label, true).clicked()
            {
                reveal_in_file_manager(path);
            }
        });
    }
}
impl UltraPackApp {
    fn render(&mut self, ui: &mut egui::Ui) {
        self.poll_events();
        self.handle_drops(ui.ctx());
        egui::CentralPanel::default()
            .frame(window())
            .show(ui, |ui| {
                self.header(ui);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.;
                        self.sources(ui);
                        if let Some((path, fmt)) = self.selected_single_archive() {
                            self.archive_panel(ui, path, fmt);
                        } else {
                            self.pack_options(ui);
                        }
                        self.result_banner(ui);
                    });
            });
    }
}

impl eframe::App for UltraPackApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(ref tr) = self.tracker {
            tr.cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub fn run_gui(detach_console: bool, initial_paths: Vec<PathBuf>) -> anyhow::Result<()> {
    if detach_console {
        detach_standalone_console();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([800.0, 560.0])
            .with_min_inner_size([560.0, 420.0])
            .with_icon(Product::UltraPack.window_icon())
            .with_title("UltraPack"),
        ..Default::default()
    };
    eframe::run_native(
        "UltraPack",
        options,
        Box::new(move |cc| Ok(Box::new(UltraPackApp::new(&cc.egui_ctx, initial_paths)))),
    )
    .map_err(|e| anyhow::anyhow!("Ошибка интерфейса: {e}"))?;
    Ok(())
}

#[test]
fn format_selection_and_finished_banner_settle_without_a_worker() {
    let ctx = egui::Context::default();
    let mut app = UltraPackApp::new(&ctx, Vec::new());
    app.format = ArchiveFormat::TarZst;
    app.set_inputs(vec![PathBuf::from("Запись.mp4")], &ctx);
    assert!(app.out_archive.ends_with(".tar.zst"));
    app.format = ArchiveFormat::SevenZ;
    app.swap_output_extension();
    assert!(app.out_archive.ends_with(".7z"));
    app.result = Some(ResultBanner::Cancelled);
    for frame in 0..8 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(560., 420.),
            )),
            time: Some(frame as f64 / 4.),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.render(ui));
        output.textures_delta.clear();
    }
    assert!(!app.busy && !app.archive_listing);
    assert!(!ctx.has_requested_repaint());
}
