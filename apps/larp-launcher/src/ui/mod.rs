pub mod cache;
pub mod engine;
pub mod graphics;
pub mod launch;
pub mod logs;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Id, Layout, Margin, Order, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use larp_launcher::cache_ops::{self, CacheStats, ClearReport};
use larp_launcher::launcher::{
    self, ConsoleProfile, LaunchController, LaunchPhase, LaunchSnapshot,
};
use larp_launcher::options_ini::OptionsIni;
use larp_launcher::paths::{self, GameDirStatus, LarpPaths, TitleSettingsFile};
use larp_launcher::settings_ini::SettingsIniDoc;

use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Launch,
    Graphics,
    Engine,
    Cache,
    Logs,
}

impl NavTab {
    pub const ALL: [NavTab; 5] = [
        NavTab::Launch,
        NavTab::Graphics,
        NavTab::Engine,
        NavTab::Cache,
        NavTab::Logs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NavTab::Launch => "Launch",
            NavTab::Graphics => "Graphics & Upscaling",
            NavTab::Engine => "Engine & Streaming",
            NavTab::Cache => "Shader Cache",
            NavTab::Logs => "Logs & Tools",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            NavTab::Launch => "Console profile, game verification, and live launch monitor",
            NavTab::Graphics => "Pre-launch F10 settings editor (data/*/settings.ini)",
            NavTab::Engine => "Frame rate cap, streaming memory budget, and startup layer options",
            NavTab::Cache => "Translated shaders, compiled pipelines, and cache maintenance",
            NavTab::Logs => "Live play logs, error diagnostics, and silent larp utilities",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            NavTab::Launch => "01",
            NavTab::Graphics => "02",
            NavTab::Engine => "03",
            NavTab::Cache => "04",
            NavTab::Logs => "05",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogPane {
    PlayLog,
    ErrorLog,
    ToolOutput,
}

#[derive(Clone, Debug)]
pub enum FolderPickTarget {
    GameDir,
    SettingKey(String),
}

pub struct Toast {
    pub message: String,
    pub is_error: bool,
    pub created: Instant,
}

pub struct LauncherApp {
    pub paths: LarpPaths,
    pub game_dir: Option<PathBuf>,
    pub game_dir_status: GameDirStatus,
    pub profile: ConsoleProfile,
    pub skip_intro: bool,

    pub options_ini: OptionsIni,
    pub options_dirty: bool,
    pub stream_budget_draft: u32,

    pub settings_files: Vec<TitleSettingsFile>,
    pub selected_settings_idx: usize,
    pub settings_doc: SettingsIniDoc,
    pub settings_dirty: bool,

    pub active_tab: NavTab,
    pub graphics_search: String,
    pub graphics_modified_only: bool,

    pub cache_stats: Option<CacheStats>,
    pub cache_scanning: bool,
    cache_rx: Option<Receiver<CacheStats>>,

    pub cache_op_busy: bool,
    cache_op_rx: Option<Receiver<anyhow::Result<ClearReport>>>,
    pub last_cache_report: Option<ClearReport>,

    folder_pick_rx: Option<Receiver<(FolderPickTarget, anyhow::Result<Option<PathBuf>>)>>,
    pub folder_pick_busy: bool,

    pub tool_busy: Option<String>,
    tool_rx: Option<Receiver<(String, anyhow::Result<String>)>>,
    pub tool_output_title: String,
    pub tool_output_text: String,

    pub play_log_text: String,
    pub err_log_text: String,
    pub active_log_pane: LogPane,
    last_log_refresh: Instant,

    pub launch_controller: LaunchController,
    pub launch_snapshot: LaunchSnapshot,
    pub show_error_modal: bool,
    shown_error_key: Option<(i32, usize)>,
    pub show_rebuild_modal: bool,

    pub toast: Option<Toast>,
}

impl LauncherApp {
    pub fn new() -> Self {
        let paths = LarpPaths::detect();
        let game_dir = paths.read_game_dir();
        let game_dir_status = paths::validate_game_dir(game_dir.as_deref());
        let options_ini = OptionsIni::load_or_default(&paths.options_ini);
        let stream_budget_draft = options_ini.stream_budget.unwrap_or(4096).clamp(1000, 8192);

        let mut settings_files = paths.discover_settings_files();
        if settings_files.is_empty() {
            let default_path = paths.default_settings_path();
            let exists = default_path.is_file();
            settings_files.push(TitleSettingsFile {
                title_id: "default".to_string(),
                path: default_path,
                exists,
            });
        }
        let settings_doc = SettingsIniDoc::load_or_default(&settings_files[0].path);

        let launch_controller = LaunchController::new();
        let launch_snapshot = launch_controller.snapshot();

        let mut app = Self {
            paths,
            game_dir,
            game_dir_status,
            profile: ConsoleProfile::SeriesX,
            skip_intro: false,
            options_ini,
            options_dirty: false,
            stream_budget_draft,
            settings_files,
            selected_settings_idx: 0,
            settings_doc,
            settings_dirty: false,
            active_tab: NavTab::Launch,
            graphics_search: String::new(),
            graphics_modified_only: false,
            cache_stats: None,
            cache_scanning: false,
            cache_rx: None,
            cache_op_busy: false,
            cache_op_rx: None,
            last_cache_report: None,
            folder_pick_rx: None,
            folder_pick_busy: false,
            tool_busy: None,
            tool_rx: None,
            tool_output_title: String::new(),
            tool_output_text: String::new(),
            play_log_text: String::new(),
            err_log_text: String::new(),
            active_log_pane: LogPane::PlayLog,
            last_log_refresh: Instant::now() - Duration::from_secs(10),
            launch_controller,
            launch_snapshot,
            show_error_modal: false,
            shown_error_key: None,
            show_rebuild_modal: false,
            toast: None,
        };

        app.start_cache_scan();
        app.refresh_logs();
        app
    }

    pub fn active_settings_path(&self) -> PathBuf {
        self.settings_files
            .get(self.selected_settings_idx)
            .map(|f| f.path.clone())
            .unwrap_or_else(|| self.paths.default_settings_path())
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.options_dirty || self.settings_dirty
    }

    pub fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            is_error,
            created: Instant::now(),
        });
    }

    pub fn select_settings_file(&mut self, idx: usize) {
        if idx >= self.settings_files.len() || idx == self.selected_settings_idx {
            return;
        }
        self.selected_settings_idx = idx;
        let path = self.active_settings_path();
        self.settings_doc = SettingsIniDoc::load_or_default(&path);
        self.settings_dirty = false;
        self.start_cache_scan();
    }

    pub fn save_all_changes(&mut self) -> bool {
        let mut saved_parts: Vec<&'static str> = Vec::new();
        if self.options_dirty {
            match self.options_ini.save(&self.paths.options_ini) {
                Ok(()) => {
                    self.options_dirty = false;
                    self.options_ini.source_exists = true;
                    saved_parts.push("options.ini");
                }
                Err(err) => {
                    self.show_toast(format!("Failed to save options.ini: {err}"), true);
                    return false;
                }
            }
        }

        if self.settings_dirty {
            let path = self.active_settings_path();
            match self.settings_doc.save(&path) {
                Ok(()) => {
                    self.settings_dirty = false;
                    self.settings_doc.source_exists = true;
                    if let Some(entry) = self.settings_files.get_mut(self.selected_settings_idx) {
                        entry.exists = true;
                    }
                    saved_parts.push("settings.ini");
                    self.start_cache_scan();
                }
                Err(err) => {
                    self.show_toast(format!("Failed to save settings.ini: {err}"), true);
                    return false;
                }
            }
        }

        if !saved_parts.is_empty() {
            self.show_toast(format!("Saved {}", saved_parts.join(" & ")), false);
        }
        true
    }

    pub fn discard_all_changes(&mut self) {
        if self.options_dirty {
            self.options_ini = OptionsIni::load_or_default(&self.paths.options_ini);
            self.stream_budget_draft = self
                .options_ini
                .stream_budget
                .unwrap_or(4096)
                .clamp(1000, 8192);
            self.options_dirty = false;
        }
        if self.settings_dirty {
            let path = self.active_settings_path();
            self.settings_doc = SettingsIniDoc::load_or_default(&path);
            self.settings_dirty = false;
        }
        self.show_toast("Discarded unsaved changes", false);
    }

    pub fn start_cache_scan(&mut self) {
        let cache_dir = self.paths.cache_dir.clone();
        let custom_dir = self.settings_doc.pipeline_cache_dir();
        let (tx, rx) = mpsc::channel();
        self.cache_scanning = true;
        self.cache_rx = Some(rx);
        std::thread::spawn(move || {
            let stats = cache_ops::scan_cache_stats(&cache_dir, custom_dir.as_deref());
            let _ = tx.send(stats);
        });
    }

    pub fn start_clear_pipeline_history(&mut self) {
        if self.cache_op_busy {
            return;
        }
        let root = self.paths.root.clone();
        let cache_dir = self.paths.cache_dir.clone();
        let data_dir = self.paths.data_dir.clone();
        let custom_dir = self.settings_doc.pipeline_cache_dir();
        let (tx, rx) = mpsc::channel();
        self.cache_op_busy = true;
        self.cache_op_rx = Some(rx);
        std::thread::spawn(move || {
            let res = cache_ops::clear_pipeline_history_only(
                &root,
                &cache_dir,
                &data_dir,
                custom_dir.as_deref(),
            );
            let _ = tx.send(res);
        });
    }

    pub fn start_rebuild_all_shaders(&mut self) {
        if self.cache_op_busy {
            return;
        }
        let root = self.paths.root.clone();
        let cache_dir = self.paths.cache_dir.clone();
        let data_dir = self.paths.data_dir.clone();
        let custom_dir = self.settings_doc.pipeline_cache_dir();
        let (tx, rx) = mpsc::channel();
        self.cache_op_busy = true;
        self.cache_op_rx = Some(rx);
        std::thread::spawn(move || {
            let res = cache_ops::rebuild_all_shaders(
                &root,
                &cache_dir,
                &data_dir,
                custom_dir.as_deref(),
            );
            let _ = tx.send(res);
        });
    }

    pub fn start_folder_pick(&mut self, target: FolderPickTarget, initial: Option<PathBuf>) {
        if self.folder_pick_busy {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.folder_pick_busy = true;
        self.folder_pick_rx = Some(rx);
        std::thread::spawn(move || {
            let res = launcher::pick_game_folder(initial.as_deref());
            let _ = tx.send((target, res));
        });
    }

    pub fn start_tool(&mut self, label: impl Into<String>, args: Vec<String>) {
        if self.tool_busy.is_some() {
            return;
        }
        let title = label.into();
        let larp_exe = self.paths.larp_exe.clone();
        let root = self.paths.root.clone();
        let (tx, rx) = mpsc::channel();
        self.tool_busy = Some(title.clone());
        self.tool_rx = Some(rx);
        std::thread::spawn(move || {
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let res = launcher::run_larp_tool_silent(&larp_exe, &root, &arg_refs);
            let _ = tx.send((title, res));
        });
    }

    pub fn refresh_logs(&mut self) {
        let play_log = self.paths.logs_dir.join("play.log");
        let err_log = self.paths.logs_dir.join("play.log.err");
        self.play_log_text = launcher::read_log_tail(&play_log, 300);
        self.err_log_text = launcher::read_log_tail(&err_log, 300);
        self.last_log_refresh = Instant::now();
    }

    pub fn open_folder(&mut self, dir: &Path) {
        if let Err(err) = launcher::open_in_explorer(dir) {
            self.show_toast(format!("Could not open folder: {err}"), true);
        }
    }

    pub fn trigger_launch(&mut self) {
        if self.launch_snapshot.running {
            return;
        }
        if !matches!(self.game_dir_status, GameDirStatus::Valid { .. }) {
            self.show_toast("Select a valid Game Directory containing game_scarlett_master.exe", true);
            return;
        }
        if self.has_unsaved_changes() && !self.save_all_changes() {
            return;
        }

        self.launch_controller.clear_error();
        self.shown_error_key = None;
        self.show_error_modal = false;

        match self.launch_controller.start(
            &self.paths,
            self.profile,
            self.skip_intro,
            self.options_ini.frame_rate,
            self.options_ini.stream_budget,
        ) {
            Ok(()) => {
                self.launch_snapshot = self.launch_controller.snapshot();
                self.show_toast(format!("Launching {}...", self.profile.label()), false);
            }
            Err(err) => {
                self.show_toast(format!("Launch failed to start: {err}"), true);
            }
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        // Expire transient toast after 4.5s
        if let Some(toast) = &self.toast
            && toast.created.elapsed() > Duration::from_secs_f32(4.5)
        {
            self.toast = None;
        }

        // Cache scanner
        if let Some(rx) = &self.cache_rx
            && let Ok(stats) = rx.try_recv()
        {
            self.cache_stats = Some(stats);
            self.cache_scanning = false;
            self.cache_rx = None;
        }

        // Cache clear operation
        if let Some(rx) = &self.cache_op_rx
            && let Ok(res) = rx.try_recv()
        {
            self.cache_op_busy = false;
            self.cache_op_rx = None;
            match res {
                Ok(report) => {
                    let msg = report.summary.clone();
                    self.last_cache_report = Some(report);
                    self.show_toast(msg, false);
                    self.start_cache_scan();
                }
                Err(err) => {
                    self.show_toast(format!("Cache action failed: {err}"), true);
                }
            }
        }

        // Folder picker
        if let Some(rx) = &self.folder_pick_rx
            && let Ok((target, res)) = rx.try_recv()
        {
            self.folder_pick_busy = false;
            self.folder_pick_rx = None;
            match res {
                Ok(Some(picked)) => match target {
                    FolderPickTarget::GameDir => match self.paths.write_game_dir(&picked) {
                        Ok(()) => {
                            self.game_dir = Some(picked);
                            self.game_dir_status =
                                paths::validate_game_dir(self.game_dir.as_deref());
                            if matches!(self.game_dir_status, GameDirStatus::Valid { .. }) {
                                self.show_toast("Game directory verified & saved", false);
                            } else {
                                self.show_toast(
                                    "Saved folder, but game_scarlett_master.exe was not found there",
                                    true,
                                );
                            }
                        }
                        Err(err) => {
                            self.show_toast(format!("Failed to save game_dir.txt: {err}"), true);
                        }
                    },
                    FolderPickTarget::SettingKey(key) => {
                        let value = picked.to_string_lossy().into_owned();
                        if self.settings_doc.set_value(&key, &value) {
                            self.settings_dirty = true;
                            self.show_toast(format!("Updated {key}"), false);
                        }
                    }
                },
                Ok(None) => {}
                Err(err) => {
                    self.show_toast(format!("Folder picker failed: {err}"), true);
                }
            }
        }

        // Silent larp tool execution
        if let Some(rx) = &self.tool_rx
            && let Ok((title, res)) = rx.try_recv()
        {
            self.tool_busy = None;
            self.tool_rx = None;
            match res {
                Ok(output) => {
                    self.tool_output_title = title.clone();
                    self.tool_output_text = if output.trim().is_empty() {
                        "(command completed with no output)".to_string()
                    } else {
                        output
                    };
                    self.active_log_pane = LogPane::ToolOutput;
                    self.show_toast(format!("{title} completed"), false);
                }
                Err(err) => {
                    self.tool_output_title = format!("{title} (Error)");
                    self.tool_output_text = format!("{err:#}");
                    self.active_log_pane = LogPane::ToolOutput;
                    self.show_toast(format!("{title} failed: {err}"), true);
                }
            }
        }

        // Launch controller snapshot
        let prev_running = self.launch_snapshot.running;
        self.launch_snapshot = self.launch_controller.snapshot();

        if let Some(err) = &self.launch_snapshot.last_error {
            let sig = (err.exit_code, err.error_lines.len());
            if self.shown_error_key != Some(sig) {
                self.shown_error_key = Some(sig);
                self.show_error_modal = true;
                self.refresh_logs();
            }
        }

        if prev_running && !self.launch_snapshot.running {
            self.refresh_logs();
            self.start_cache_scan();
        }

        if self.active_tab == NavTab::Logs
            && self.launch_snapshot.running
            && self.last_log_refresh.elapsed() > Duration::from_secs(2)
        {
            self.refresh_logs();
        }

        if self.launch_snapshot.running
            || self.cache_scanning
            || self.cache_op_busy
            || self.folder_pick_busy
            || self.tool_busy.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(90));
        } else if self.toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn show_top_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_header")
            .frame(Frame::new().fill(theme::BG_SIDEBAR))
            .show(ctx, |ui| {
                // Full-width Vice City sunset gradient ribbon
                let (ribbon_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 4.0),
                    Sense::hover(),
                );
                theme::paint_sunset_ribbon(ui.painter(), ribbon_rect);

                // Subtle coastal twilight backdrop inside header
                let header_bg_resp = Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::symmetric(18, 11))
                    .show(ui, |ui| {
                        let bg_rect = ui.max_rect().expand2(Vec2::new(18.0, 11.0));
                        paint_twilight_header_backdrop(ui.painter(), bg_rect);

                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(self.active_tab.label())
                                        .size(18.5)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                );
                                ui.label(
                                    RichText::new(self.active_tab.subtitle())
                                        .size(12.0)
                                        .color(theme::TEXT_MUTED),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self.has_unsaved_changes() {
                                    if theme::accent_button(ui, "Save Changes", theme::ACCENT_PINK)
                                        .clicked()
                                    {
                                        self.save_all_changes();
                                    }
                                    if theme::secondary_button(ui, "Discard").clicked() {
                                        self.discard_all_changes();
                                    }
                                    theme::status_pill(ui, "Unsaved changes", theme::STATUS_WARN);
                                } else if let Some(toast) = &self.toast {
                                    let col = if toast.is_error {
                                        theme::STATUS_ERR
                                    } else {
                                        theme::STATUS_OK
                                    };
                                    theme::status_pill(ui, &toast.message, col);
                                }
                            });
                        });
                    });

                // Cinematic loading-screen progress strip while launching / compiling / running
                if self.launch_snapshot.running {
                    let time = ctx.input(|i| i.time);
                    self.show_loading_progress_strip(ui, time);
                } else {
                    // Crisp neon-tinted bottom divider line
                    let y = header_bg_resp.response.rect.bottom();
                    ui.painter().line_segment(
                        [
                            Pos2::new(header_bg_resp.response.rect.left(), y),
                            Pos2::new(header_bg_resp.response.rect.right(), y),
                        ],
                        Stroke::new(1.0_f32, theme::BORDER),
                    );
                }
            });
    }

    fn show_loading_progress_strip(&self, ui: &mut Ui, time_secs: f64) {
        let strip_h = 30.0;
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), strip_h), Sense::hover());

        if !ui.is_rect_visible(rect) {
            return;
        }

        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(0x10, 0x11, 0x24));

        // Cinematic loading-screen progress bar along the bottom edge of the strip
        let track_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 18.0, rect.bottom() - 7.0),
            Pos2::new(rect.right() - 18.0, rect.bottom() - 2.0),
        );
        let progress = match &self.launch_snapshot.phase {
            LaunchPhase::Launching => None,
            LaunchPhase::LoadingImage => Some(0.35),
            LaunchPhase::CompilingShaders(p) => parse_shader_progress(p),
            LaunchPhase::Running => Some(1.0),
            _ => None,
        };
        theme::paint_loading_progress_bar(painter, track_rect, progress, time_secs);

        // Left status text + pulsing neon dot
        let pulse = ((time_secs * 4.0).sin() * 0.5 + 0.5) as f32;
        let dot_color = match &self.launch_snapshot.phase {
            LaunchPhase::Running => theme::STATUS_OK,
            LaunchPhase::CompilingShaders(_) => theme::ACCENT_MAGENTA,
            _ => theme::ACCENT_AMBER,
        };
        let text_y = rect.top() + 11.0;
        let dot_pos = Pos2::new(rect.left() + 22.0, text_y);
        painter.circle_filled(
            dot_pos,
            5.0 + pulse * 1.5,
            theme::with_alpha(dot_color, (45.0 + pulse * 45.0) as u8),
        );
        painter.circle_filled(dot_pos, 3.0, dot_color);

        let phase_label = match &self.launch_snapshot.phase {
            LaunchPhase::Launching => "LAUNCHING TITLE".to_string(),
            LaunchPhase::LoadingImage => "LOADING CONSOLE IMAGE".to_string(),
            LaunchPhase::CompilingShaders(p) if !p.is_empty() => {
                format!("COMPILING SHADERS • {p}")
            }
            LaunchPhase::CompilingShaders(_) => "COMPILING SHADERS".to_string(),
            LaunchPhase::Running => "IN GAME • RUNNING".to_string(),
            _ => "ACTIVE".to_string(),
        };

        painter.text(
            Pos2::new(rect.left() + 35.0, text_y),
            Align2::LEFT_CENTER,
            phase_label,
            egui::FontId::new(10.8, egui::FontFamily::Proportional),
            dot_color,
        );

        let status_summary = truncate_middle(&self.launch_snapshot.status_line, 68);
        painter.text(
            Pos2::new(rect.center().x, text_y),
            Align2::CENTER_CENTER,
            status_summary,
            egui::FontId::new(11.2, egui::FontFamily::Monospace),
            theme::TEXT_MUTED,
        );

        painter.text(
            Pos2::new(rect.right() - 18.0, text_y),
            Align2::RIGHT_CENTER,
            format!("{:.1}s", self.launch_snapshot.elapsed_secs),
            egui::FontId::new(11.2, egui::FontFamily::Monospace),
            theme::ACCENT_CYAN,
        );
    }

    fn show_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav_sidebar")
            .exact_width(222.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(theme::BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(12, 14)),
            )
            .show(ctx, |ui| {
                // Subtle twilight vertical backdrop wash
                let panel_rect = ui.max_rect().expand2(Vec2::new(12.0, 14.0));
                paint_sidebar_twilight_backdrop(ui.painter(), panel_rect);

                // Brand wordmark with procedural mini coastal sunset emblem
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (emblem_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                    paint_mini_sunset_emblem(ui.painter(), emblem_rect);

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(
                                RichText::new("LARP")
                                    .size(21.0)
                                    .strong()
                                    .color(theme::ACCENT_PINK),
                            );
                            ui.label(
                                RichText::new("CITY")
                                    .size(21.0)
                                    .strong()
                                    .color(theme::ACCENT_CYAN),
                            );
                        });
                        ui.label(
                            RichText::new("NATIVE LAUNCHER")
                                .size(10.0)
                                .strong()
                                .color(theme::TEXT_DIM),
                        );
                    });
                });

                ui.add_space(6.0);
                let (bar_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 2.5), Sense::hover());
                theme::paint_sunset_ribbon(ui.painter(), bar_rect);

                ui.add_space(14.0);

                // Navigation items
                let f10_modified = self.settings_doc.modified_count();
                let engine_modified = usize::from(self.options_ini.frame_rate.is_some())
                    + usize::from(self.options_ini.stream_budget.is_some());
                let cache_badge = self
                    .cache_stats
                    .as_ref()
                    .map(|s| cache_ops::format_bytes(s.total_bytes));
                let has_err_log = !self.err_log_text.trim().is_empty();

                for tab in NavTab::ALL {
                    let active = self.active_tab == tab;
                    let badge = match tab {
                        NavTab::Graphics if f10_modified > 0 => {
                            Some((f10_modified.to_string(), theme::ACCENT_PINK))
                        }
                        NavTab::Engine if engine_modified > 0 => {
                            Some((engine_modified.to_string(), theme::ACCENT_CYAN))
                        }
                        NavTab::Cache => cache_badge
                            .as_ref()
                            .map(|txt| (txt.clone(), theme::ACCENT_AMBER)),
                        NavTab::Logs if has_err_log => {
                            Some(("ERR".to_string(), theme::STATUS_ERR))
                        }
                        _ => None,
                    };

                    if self.nav_item(ui, tab, active, badge.as_ref()) {
                        self.active_tab = tab;
                        if tab == NavTab::Logs {
                            self.refresh_logs();
                        }
                    }
                    ui.add_space(3.0);
                }

                // Bottom summary card anchored at bottom of sidebar
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    theme::inner_card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("CACHE")
                                    .size(10.5)
                                    .strong()
                                    .color(theme::TEXT_DIM),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let txt = if self.cache_scanning {
                                    "Scanning...".to_string()
                                } else if let Some(stats) = &self.cache_stats {
                                    cache_ops::format_bytes(stats.total_bytes)
                                } else {
                                    "--".to_string()
                                };
                                ui.label(
                                    RichText::new(txt)
                                        .size(11.5)
                                        .strong()
                                        .color(theme::ACCENT_AMBER),
                                );
                            });
                        });

                        let files_txt = self
                            .cache_stats
                            .as_ref()
                            .map(|s| format!("{} files", s.total_files))
                            .unwrap_or_else(|| "Calculating...".to_string());
                        ui.label(RichText::new(files_txt).size(11.0).color(theme::TEXT_MUTED));

                        let root_display = truncate_middle(&self.paths.root.to_string_lossy(), 24);
                        ui.label(
                            RichText::new(root_display)
                                .size(10.5)
                                .monospace()
                                .color(theme::TEXT_DIM),
                        )
                        .on_hover_text(self.paths.root.to_string_lossy().to_string());
                    });
                });

                // Crisp right edge divider
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(rect.right() + 12.0, rect.top() - 14.0),
                        Pos2::new(rect.right() + 12.0, rect.bottom() + 14.0),
                    ],
                    Stroke::new(1.0_f32, theme::BORDER),
                );
            });
    }

    fn nav_item(
        &self,
        ui: &mut Ui,
        tab: NavTab,
        active: bool,
        badge: Option<&(String, Color32)>,
    ) -> bool {
        let size = Vec2::new(ui.available_width(), 38.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let hovered = response.hovered();

        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if active {
                painter.rect_filled(
                    rect,
                    CornerRadius::same(8),
                    theme::with_alpha(theme::ACCENT_PINK, 32),
                );
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(8),
                    Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_PINK, 110)),
                    egui::StrokeKind::Inside,
                );
                // Left neon active indicator bar
                let indicator = Rect::from_min_max(
                    Pos2::new(rect.left() + 2.0, rect.top() + 7.0),
                    Pos2::new(rect.left() + 5.5, rect.bottom() - 7.0),
                );
                painter.rect_filled(indicator, CornerRadius::same(2), theme::ACCENT_PINK);
            } else if hovered {
                painter.rect_filled(rect, CornerRadius::same(8), theme::BG_HOVER);
            }

            let tag_color = if active {
                theme::ACCENT_CYAN
            } else {
                theme::TEXT_DIM
            };
            painter.text(
                Pos2::new(rect.left() + 13.0, rect.center().y),
                Align2::LEFT_CENTER,
                tab.tag(),
                egui::FontId::new(10.5, egui::FontFamily::Monospace),
                tag_color,
            );

            let label_color = if active || hovered {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_MUTED
            };
            painter.text(
                Pos2::new(rect.left() + 34.0, rect.center().y),
                Align2::LEFT_CENTER,
                tab.label(),
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
                label_color,
            );

            if let Some((badge_text, badge_color)) = badge {
                let galley = painter.layout_no_wrap(
                    badge_text.clone(),
                    egui::FontId::new(10.5, egui::FontFamily::Proportional),
                    *badge_color,
                );
                let pill_w = galley.size().x + 10.0;
                let pill_h = 17.0;
                let pill_rect = Rect::from_min_size(
                    Pos2::new(rect.right() - pill_w - 7.0, rect.center().y - pill_h * 0.5),
                    Vec2::new(pill_w, pill_h),
                );
                painter.rect_filled(
                    pill_rect,
                    CornerRadius::same(8),
                    theme::with_alpha(*badge_color, 34),
                );
                painter.rect_stroke(
                    pill_rect,
                    CornerRadius::same(8),
                    Stroke::new(0.8_f32, theme::with_alpha(*badge_color, 130)),
                    egui::StrokeKind::Inside,
                );
                painter.galley(
                    Pos2::new(
                        pill_rect.center().x - galley.size().x * 0.5,
                        pill_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    *badge_color,
                );
            }
        }

        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn show_bottom_play_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom_play_bar")
            .exact_height(74.0)
            .frame(
                Frame::new()
                    .fill(theme::BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| {
                // Top border line
                let top_y = ui.min_rect().top() - 12.0;
                ui.painter().line_segment(
                    [
                        Pos2::new(ui.min_rect().left() - 18.0, top_y),
                        Pos2::new(ui.max_rect().right() + 18.0, top_y),
                    ],
                    Stroke::new(1.0_f32, theme::BORDER),
                );

                ui.horizontal_centered(|ui| {
                    // Left: Game Directory pill + truncated path + Browse
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            let (pill_text, pill_col) = match self.game_dir_status {
                                GameDirStatus::Valid { has_ttdb_graphics: true } => {
                                    ("Game Verified", theme::STATUS_OK)
                                }
                                GameDirStatus::Valid { has_ttdb_graphics: false } => {
                                    ("Game Found (Partial)", theme::STATUS_WARN)
                                }
                                GameDirStatus::MissingGameExe => {
                                    ("Missing Game EXE", theme::STATUS_WARN)
                                }
                                GameDirStatus::NotFound => ("Folder Not Found", theme::STATUS_ERR),
                                GameDirStatus::Unset => ("Game Dir Unset", theme::STATUS_WARN),
                            };
                            theme::status_pill(ui, pill_text, pill_col);

                            let browse_label = if self.folder_pick_busy {
                                "Browsing..."
                            } else {
                                "Browse"
                            };
                            if ui
                                .add_enabled(
                                    !self.folder_pick_busy,
                                    egui::Button::new(
                                        RichText::new(browse_label)
                                            .size(11.5)
                                            .color(theme::TEXT_PRIMARY),
                                    )
                                    .fill(theme::BG_CARD_INNER)
                                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                                    .corner_radius(CornerRadius::same(7)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.start_folder_pick(
                                    FolderPickTarget::GameDir,
                                    self.game_dir.clone(),
                                );
                            }
                        });

                        let full_path = self
                            .game_dir
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "No game folder configured".to_string());
                        let short_path = truncate_middle(&full_path, 36);
                        ui.label(
                            RichText::new(short_path)
                                .size(11.5)
                                .monospace()
                                .color(theme::TEXT_MUTED),
                        )
                        .on_hover_text(full_path);
                    });

                    // Right side: Profile toggle + Skip Intro + Glowing PLAY button
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let valid_dir = matches!(self.game_dir_status, GameDirStatus::Valid { .. });
                        let running = self.launch_snapshot.running;
                        let (play_label, play_sub) = if running {
                            let label = match &self.launch_snapshot.phase {
                                LaunchPhase::Launching => "LAUNCHING",
                                LaunchPhase::LoadingImage => "LOADING",
                                LaunchPhase::CompilingShaders(_) => "COMPILING",
                                LaunchPhase::Running => "RUNNING",
                                _ => "ACTIVE",
                            };
                            let sub = format!("{:.0}s elapsed", self.launch_snapshot.elapsed_secs);
                            (label, Some(sub))
                        } else {
                            ("PLAY", Some(self.profile.label().to_string()))
                        };

                        let time = ctx.input(|i| i.time);
                        let play_resp = theme::paint_play_button(
                            ui,
                            play_label,
                            play_sub.as_deref(),
                            running,
                            valid_dir && !running,
                            time,
                        );
                        if play_resp.clicked() {
                            self.trigger_launch();
                        }

                        if running {
                            ui.add_space(8.0);
                            if theme::danger_button(ui, "Stop").clicked() {
                                self.launch_controller.stop();
                            }
                        }
                        if !valid_dir {
                            play_resp.on_hover_text(
                                "Select your game folder containing game_scarlett_master.exe first.",
                            );
                        }

                        ui.add_space(10.0);

                        // Skip Intro toggle pill
                        if theme::segmented_pill(
                            ui,
                            if self.skip_intro {
                                "Skip Intro: ON"
                            } else {
                                "Skip Intro: OFF"
                            },
                            self.skip_intro,
                            theme::ACCENT_AMBER,
                        )
                        .on_hover_text("Sets LARP_SKIP_INTRO=1 / -SkipIntro to skip the opening movie")
                        .clicked()
                        {
                            self.skip_intro = !self.skip_intro;
                        }

                        ui.add_space(8.0);

                        // Segmented Series S / Series X toggle
                        Frame::new()
                            .fill(theme::BG_CARD_INNER)
                            .stroke(Stroke::new(1.0_f32, theme::BORDER))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::same(3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if theme::segmented_pill(
                                        ui,
                                        "Series X",
                                        self.profile == ConsoleProfile::SeriesX,
                                        theme::ACCENT_CYAN,
                                    )
                                    .clicked()
                                    {
                                        self.profile = ConsoleProfile::SeriesX;
                                    }
                                    if theme::segmented_pill(
                                        ui,
                                        "Series S",
                                        self.profile == ConsoleProfile::SeriesS,
                                        theme::ACCENT_PINK,
                                    )
                                    .clicked()
                                    {
                                        self.profile = ConsoleProfile::SeriesS;
                                    }
                                });
                            });
                    });
                });
            });
    }

    fn show_modals(&mut self, ctx: &egui::Context) {
        if self.show_error_modal {
            self.show_error_diagnostics_modal(ctx);
        }
        if self.show_rebuild_modal {
            self.show_rebuild_confirmation_modal(ctx);
        }
    }

    fn show_error_diagnostics_modal(&mut self, ctx: &egui::Context) {
        let Some(err) = self.launch_snapshot.last_error.clone() else {
            self.show_error_modal = false;
            return;
        };

        paint_modal_backdrop(ctx, "error_modal_backdrop");

        egui::Area::new(Id::new("error_diagnostics_modal"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::BG_CARD)
                    .stroke(Stroke::new(1.5_f32, theme::STATUS_ERR))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(20))
                    .show(ui, |ui| {
                        ui.set_width(640.0);
                        ui.spacing_mut().item_spacing.y = 12.0;

                        // Header
                        ui.horizontal(|ui| {
                            theme::status_pill(ui, "LAUNCH FAILED", theme::STATUS_ERR);
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Game Exited Unexpectedly")
                                    .size(18.0)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                        });

                        // Exit code badges
                        ui.horizontal(|ui| {
                            theme::badge_pill(
                                ui,
                                &format!("Exit Code: {}", err.exit_code),
                                theme::STATUS_ERR,
                            );
                            theme::badge_pill(
                                ui,
                                &format!("Hex: {}", err.hex_code),
                                theme::ACCENT_AMBER,
                            );
                            ui.label(
                                RichText::new(err.err_log_path.to_string_lossy().to_string())
                                    .size(11.5)
                                    .monospace()
                                    .color(theme::TEXT_DIM),
                            );
                        });

                        // Diagnostic hint callout
                        if let Some(hint) = &err.hint {
                            theme::callout_frame(theme::ACCENT_AMBER).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new("Diagnostic Hint")
                                        .size(12.5)
                                        .strong()
                                        .color(theme::ACCENT_AMBER),
                                );
                                ui.label(RichText::new(hint).size(13.0).color(theme::TEXT_PRIMARY));
                            });
                        }

                        // Exact error lines from logs/play.log.err
                        ui.label(
                            RichText::new("Error Output (logs/play.log.err)")
                                .size(12.5)
                                .strong()
                                .color(theme::TEXT_MUTED),
                        );

                        let mut error_body = if err.error_lines.is_empty() {
                            "(No lines captured in logs/play.log.err)".to_string()
                        } else {
                            err.error_lines.join("\n")
                        };

                        Frame::new()
                            .fill(theme::BG_TERMINAL)
                            .stroke(Stroke::new(1.0_f32, theme::BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ScrollArea::vertical()
                                    .id_salt("error_modal_scroll")
                                    .max_height(210.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            TextEdit::multiline(&mut error_body)
                                                .font(egui::TextStyle::Monospace)
                                                .desired_width(f32::INFINITY)
                                                .interactive(true),
                                        );
                                    });
                            });

                        // Action buttons
                        ui.horizontal(|ui| {
                            if theme::accent_button(ui, "Copy Error", theme::ACCENT_PINK).clicked()
                            {
                                let copy_payload = format!(
                                    "Exit Code: {} ({})\nHint: {}\n\n{}",
                                    err.exit_code,
                                    err.hex_code,
                                    err.hint.as_deref().unwrap_or("None"),
                                    err.error_lines.join("\n")
                                );
                                ctx.copy_text(copy_payload);
                                self.show_toast("Error diagnostics copied to clipboard", false);
                            }

                            if theme::secondary_button(ui, "Open logs/").clicked() {
                                let logs_dir = self.paths.logs_dir.clone();
                                self.open_folder(&logs_dir);
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::secondary_button(ui, "Dismiss").clicked() {
                                    self.show_error_modal = false;
                                }
                            });
                        });
                    });
            });
    }

    fn show_rebuild_confirmation_modal(&mut self, ctx: &egui::Context) {
        paint_modal_backdrop(ctx, "rebuild_modal_backdrop");

        egui::Area::new(Id::new("rebuild_shaders_modal"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::BG_CARD)
                    .stroke(Stroke::new(1.5_f32, theme::ACCENT_AMBER))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_width(500.0);
                        ui.spacing_mut().item_spacing.y = 12.0;

                        ui.horizontal(|ui| {
                            theme::status_pill(ui, "CONFIRM REBUILD", theme::ACCENT_AMBER);
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Rebuild All Shaders & Pipelines?")
                                    .size(18.0)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                        });

                        let (size_str, files_str) = self
                            .cache_stats
                            .as_ref()
                            .map(|s| {
                                (
                                    cache_ops::format_bytes(s.total_bytes),
                                    format!("{} cached files", s.total_files),
                                )
                            })
                            .unwrap_or_else(|| ("unknown size".to_string(), "all cache files".to_string()));

                        let custom_dir = self.settings_doc.pipeline_cache_dir();
                        let (resolved_targets, custom_warning) = cache_ops::preview_rebuild_targets(
                            &self.paths.root,
                            &self.paths.cache_dir,
                            &self.paths.data_dir,
                            custom_dir.as_deref(),
                        );

                        ui.label(
                            RichText::new(format!(
                                "This will delete {size_str} ({files_str}) from the resolved target directory below. The next launch will re-translate shaders and recompile GPU pipelines."
                            ))
                            .size(13.5)
                            .color(theme::TEXT_MUTED),
                        );

                        theme::callout_frame(theme::ACCENT_AMBER).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Resolved target path(s) to clear:")
                                    .size(12.0)
                                    .strong()
                                    .color(theme::ACCENT_AMBER),
                            );
                            for target in &resolved_targets {
                                ui.label(
                                    RichText::new(target.display().to_string())
                                        .size(12.0)
                                        .monospace()
                                        .color(theme::TEXT_PRIMARY),
                                );
                            }
                            if let Some(warn) = &custom_warning {
                                ui.label(RichText::new(warn).size(11.8).color(theme::STATUS_ERR));
                            }
                        });

                        // Explicit data/ protection guarantee
                        theme::callout_frame(theme::STATUS_OK).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                theme::badge_pill(ui, "PROTECTED", theme::STATUS_OK);
                                ui.label(
                                    RichText::new("data/ saves & settings.ini will NOT be touched")
                                        .size(13.0)
                                        .strong()
                                        .color(theme::STATUS_OK),
                                );
                            });
                            ui.label(
                                RichText::new(
                                    "Your game saves, F10 settings.ini, options.ini, and controls.ini are strictly protected and never modified by cache clearing.",
                                )
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                            );
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if theme::danger_button(ui, "Wipe & Rebuild").clicked() {
                                    self.show_rebuild_modal = false;
                                    self.start_rebuild_all_shaders();
                                }
                                if theme::secondary_button(ui, "Cancel").clicked() {
                                    self.show_rebuild_modal = false;
                                }
                            });
                        });
                    });
            });
    }
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);

        self.show_top_header(ctx);
        self.show_bottom_play_bar(ctx);
        self.show_sidebar(ctx);

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG_CANVAS)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt(("main_scroll", self.active_tab as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match self.active_tab {
                            NavTab::Launch => launch::show(self, ui),
                            NavTab::Graphics => graphics::show(self, ui),
                            NavTab::Engine => engine::show(self, ui),
                            NavTab::Cache => cache::show(self, ui),
                            NavTab::Logs => logs::show(self, ui),
                        }
                        ui.add_space(12.0);
                    });
            });

        self.show_modals(ctx);
    }
}

fn paint_modal_backdrop(ctx: &egui::Context, id_name: &str) {
    let screen = ctx.screen_rect();
    egui::Area::new(Id::new(id_name))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(8, 7, 20, 198),
            );
        });
}

fn paint_twilight_header_backdrop(painter: &egui::Painter, rect: Rect) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let left_top = Color32::from_rgb(0x14, 0x13, 0x2C);
    let mid_top = Color32::from_rgb(0x1A, 0x15, 0x36);
    let right_top = Color32::from_rgb(0x23, 0x16, 0x38);
    let left_bot = Color32::from_rgb(0x11, 0x13, 0x26);
    let mid_bot = Color32::from_rgb(0x15, 0x14, 0x2C);
    let right_bot = Color32::from_rgb(0x1E, 0x15, 0x31);

    let mid_x = rect.left() + rect.width() * 0.58;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(Pos2::new(rect.left(), rect.top()), left_top);
    mesh.colored_vertex(Pos2::new(rect.left(), rect.bottom()), left_bot);
    mesh.colored_vertex(Pos2::new(mid_x, rect.top()), mid_top);
    mesh.colored_vertex(Pos2::new(mid_x, rect.bottom()), mid_bot);
    mesh.colored_vertex(Pos2::new(rect.right(), rect.top()), right_top);
    mesh.colored_vertex(Pos2::new(rect.right(), rect.bottom()), right_bot);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(3, 5, 4);
    painter.add(egui::Shape::mesh(mesh));

    // Subtle neon horizon glow line along lower right edge
    let glow_y = rect.bottom() - 2.0;
    painter.line_segment(
        [
            Pos2::new(rect.left() + rect.width() * 0.45, glow_y),
            Pos2::new(rect.right(), glow_y),
        ],
        Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_PINK, 55)),
    );
}

fn paint_sidebar_twilight_backdrop(painter: &egui::Painter, rect: Rect) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let top_col = Color32::from_rgb(0x17, 0x14, 0x32);
    let mid_col = Color32::from_rgb(0x12, 0x14, 0x28);
    let bot_col = Color32::from_rgb(0x0E, 0x10, 0x21);
    let mid_y = rect.top() + rect.height() * 0.42;

    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(Pos2::new(rect.left(), rect.top()), top_col);
    mesh.colored_vertex(Pos2::new(rect.right(), rect.top()), top_col);
    mesh.colored_vertex(Pos2::new(rect.left(), mid_y), mid_col);
    mesh.colored_vertex(Pos2::new(rect.right(), mid_y), mid_col);
    mesh.colored_vertex(Pos2::new(rect.left(), rect.bottom()), bot_col);
    mesh.colored_vertex(Pos2::new(rect.right(), rect.bottom()), bot_col);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(3, 5, 4);
    painter.add(egui::Shape::mesh(mesh));
}

/// Original procedural vector sunset & coastal palm-silhouette emblem for the sidebar brand mark.
fn paint_mini_sunset_emblem(painter: &egui::Painter, rect: Rect) {
    let center = rect.center();
    let r = rect.width().min(rect.height()) * 0.48;

    // Deep twilight medallion + neon rim
    painter.circle_filled(center, r, Color32::from_rgb(0x14, 0x10, 0x2E));
    painter.circle_stroke(center, r, Stroke::new(1.3_f32, theme::with_alpha(theme::ACCENT_CYAN, 190)));

    // Sunset sun disk with layered warm glow
    let sun_center = Pos2::new(center.x, center.y - 1.5);
    painter.circle_filled(sun_center, r * 0.72, theme::with_alpha(theme::ACCENT_PINK, 45));
    painter.circle_filled(sun_center, r * 0.56, theme::ACCENT_AMBER);
    painter.circle_filled(
        Pos2::new(sun_center.x, sun_center.y + r * 0.14),
        r * 0.48,
        theme::with_alpha(theme::ACCENT_PINK, 185),
    );

    // Classic horizontal scanline horizon cuts
    let bg_cut = Color32::from_rgb(0x14, 0x10, 0x2E);
    for dy in [3.2_f32, 5.8_f32] {
        painter.line_segment(
            [
                Pos2::new(center.x - r * 0.68, center.y + dy),
                Pos2::new(center.x + r * 0.68, center.y + dy),
            ],
            Stroke::new(1.4_f32, bg_cut),
        );
    }

    // Minimalist vector palm trunk + fronds silhouette on lower-right rim
    let sil = Color32::from_rgb(0x0B, 0x0A, 0x18);
    let base = Pos2::new(center.x + r * 0.34, center.y + r * 0.68);
    let crown = Pos2::new(center.x + r * 0.18, center.y - r * 0.05);
    painter.line_segment([base, crown], Stroke::new(1.8_f32, sil));
    for (dx, dy) in [(-5.5_f32, -2.0_f32), (-4.0, 2.5), (4.8, -1.8), (4.2, 2.2), (0.0, -4.6)] {
        painter.line_segment(
            [crown, Pos2::new(crown.x + dx, crown.y + dy)],
            Stroke::new(1.3_f32, sil),
        );
    }

    // Cyan coastal horizon line
    painter.line_segment(
        [
            Pos2::new(center.x - r * 0.68, center.y + r * 0.56),
            Pos2::new(center.x + r * 0.68, center.y + r * 0.56),
        ],
        Stroke::new(1.1_f32, theme::with_alpha(theme::ACCENT_CYAN, 210)),
    );
}

fn parse_shader_progress(progress: &str) -> Option<f32> {
    let trimmed = progress.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%')
        && let Ok(pct) = pct_str.trim().parse::<f32>()
    {
        return Some((pct / 100.0).clamp(0.05, 0.99));
    }
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num: f32 = num_s.trim().parse().ok()?;
        let den: f32 = den_s.trim().parse().ok()?;
        if den > 0.0 {
            return Some((num / den).clamp(0.05, 0.99));
        }
    }
    None
}

pub fn truncate_middle(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars || max_chars < 8 {
        return input.to_string();
    }
    let keep_head = (max_chars - 3) / 2;
    let keep_tail = max_chars - 3 - keep_head;
    let head: String = input.chars().take(keep_head).collect();
    let tail: String = input.chars().skip(count - keep_tail).collect();
    format!("{head}...{tail}")
}
