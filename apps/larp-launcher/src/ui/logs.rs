use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    TextEdit, Ui,
};

use crate::theme;
use crate::ui::{LauncherApp, LogPane};

pub fn show(app: &mut LauncherApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 14.0;

    // 1. Silent One-Click Diagnostic Tool Cards
    show_tools_card(app, ui);

    // 2. Live Log Viewer Card (play.log / play.log.err / Tool Output)
    show_log_viewer_card(app, ui);
}

fn show_tools_card(app: &mut LauncherApp, ui: &mut Ui) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;

        ui.horizontal(|ui| {
            theme::section_heading(
                ui,
                "Silent Diagnostic Utilities",
                "Runs larp.exe helper commands silently with zero console popup.",
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(running_tool) = &app.tool_busy {
                    theme::status_pill(
                        ui,
                        &format!("Running {running_tool}..."),
                        theme::ACCENT_CYAN,
                    );
                }
            });
        });

        let busy = app.tool_busy.is_some();

        ui.columns(2, |cols| {
            // Left: Check NVIDIA Shader Heap (nv-profile)
            Frame::new()
                .fill(theme::BG_CARD_INNER)
                .stroke(Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_CYAN, 75)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(14, 12))
                .show(&mut cols[0], |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(112.0);
                    ui.spacing_mut().item_spacing.y = 8.0;

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Check NVIDIA Shader Heap")
                                .size(14.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        theme::badge_pill(ui, "nv-profile", theme::ACCENT_CYAN);
                    });

                    ui.label(
                        RichText::new(
                            "Inspects the NVIDIA driver shader heap (0x001ABC0F) profile for larp.exe. Read-only check; no Admin rights required.",
                        )
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                    );

                    ui.add_space(2.0);
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new("Run NVIDIA Heap Check")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(theme::with_alpha(theme::ACCENT_CYAN, 175))
                            .stroke(Stroke::new(1.0_f32, theme::ACCENT_CYAN))
                            .corner_radius(CornerRadius::same(8)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        app.start_tool("NVIDIA Shader Heap Check", vec!["nv-profile".to_string()]);
                    }
                });

            // Right: Bundle Support Logs (zip-logs)
            Frame::new()
                .fill(theme::BG_CARD_INNER)
                .stroke(Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_PINK, 75)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(14, 12))
                .show(&mut cols[1], |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(112.0);
                    ui.spacing_mut().item_spacing.y = 8.0;

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Bundle Support Logs")
                                .size(14.5)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        theme::badge_pill(ui, "zip-logs", theme::ACCENT_PINK);
                    });

                    ui.label(
                        RichText::new(
                            "Packages play.log, play.log.err, options.ini, controls.ini, crashes.log, and settings.ini into larp-logs-<timestamp>.zip.",
                        )
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                    );

                    ui.add_space(2.0);
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new("Bundle Support Logs")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(theme::with_alpha(theme::ACCENT_PINK, 185))
                            .stroke(Stroke::new(1.0_f32, theme::ACCENT_PINK))
                            .corner_radius(CornerRadius::same(8)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        app.start_tool("Bundle Logs", vec!["zip-logs".to_string()]);
                    }
                });
        });
    });
}

fn show_log_viewer_card(app: &mut LauncherApp, ui: &mut Ui) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;

        let err_has_content = !app.err_log_text.trim().is_empty();

        // Pane switcher + Refresh / Copy / Open logs/
        ui.horizontal(|ui| {
            Frame::new()
                .fill(theme::BG_CARD_INNER)
                .stroke(Stroke::new(1.0_f32, theme::BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if theme::segmented_pill(
                            ui,
                            "play.log",
                            app.active_log_pane == LogPane::PlayLog,
                            theme::ACCENT_CYAN,
                        )
                        .clicked()
                        {
                            app.active_log_pane = LogPane::PlayLog;
                        }

                        let err_label = if err_has_content {
                            "play.log.err (!)"
                        } else {
                            "play.log.err"
                        };
                        if theme::segmented_pill(
                            ui,
                            err_label,
                            app.active_log_pane == LogPane::ErrorLog,
                            theme::STATUS_ERR,
                        )
                        .clicked()
                        {
                            app.active_log_pane = LogPane::ErrorLog;
                        }

                        if theme::segmented_pill(
                            ui,
                            "Tool Output",
                            app.active_log_pane == LogPane::ToolOutput,
                            theme::ACCENT_MAGENTA,
                        )
                        .clicked()
                        {
                            app.active_log_pane = LogPane::ToolOutput;
                        }
                    });
                });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::secondary_button(ui, "Open logs/").clicked() {
                    let logs_dir = app.paths.logs_dir.clone();
                    app.open_folder(&logs_dir);
                }

                if theme::secondary_button(ui, "Copy").clicked() {
                    let text = active_log_content(app);
                    ui.ctx().copy_text(text);
                    app.show_toast("Copied active log text to clipboard", false);
                }

                if theme::secondary_button(ui, "Refresh").clicked() {
                    app.refresh_logs();
                    app.show_toast("Refreshed log files", false);
                }
            });
        });

        let raw_content = active_log_content(app);
        let line_count = if raw_content.trim().is_empty() {
            0
        } else {
            raw_content.lines().count()
        };

        // Current source caption + line count badge
        let (caption, pane_accent) = match app.active_log_pane {
            LogPane::PlayLog => (
                app.paths.logs_dir.join("play.log").to_string_lossy().into_owned(),
                theme::ACCENT_CYAN,
            ),
            LogPane::ErrorLog => (
                app.paths
                    .logs_dir
                    .join("play.log.err")
                    .to_string_lossy()
                    .into_owned(),
                if err_has_content {
                    theme::STATUS_ERR
                } else {
                    theme::BORDER_SUBTLE
                },
            ),
            LogPane::ToolOutput => (
                if app.tool_output_title.is_empty() {
                    "Run a diagnostic utility above to inspect its output here.".to_string()
                } else {
                    format!("Output: {}", app.tool_output_title)
                },
                theme::ACCENT_MAGENTA,
            ),
        };

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(caption)
                    .size(11.5)
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if line_count > 0 {
                    theme::badge_pill(ui, &format!("{line_count} lines"), pane_accent);
                }
            });
        });

        let mut display_text = if raw_content.trim().is_empty() {
            match app.active_log_pane {
                LogPane::PlayLog => "(logs/play.log is empty or does not exist yet)".to_string(),
                LogPane::ErrorLog => "(logs/play.log.err is empty — no recent errors)".to_string(),
                LogPane::ToolOutput => {
                    "(No tool output yet — click Run NVIDIA Heap Check or Bundle Support Logs above)"
                        .to_string()
                }
            }
        } else {
            raw_content
        };

        Frame::new()
            .fill(theme::BG_TERMINAL)
            .stroke(Stroke::new(1.0_f32, theme::with_alpha(pane_accent, 90)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt(("logs_viewer_scroll", app.active_log_pane as u8))
                    .min_scrolled_height(350.0)
                    .max_height(430.0)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut display_text)
                                .frame(false)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(22)
                                .interactive(true),
                        );
                    });
            });
    });
}

fn active_log_content(app: &LauncherApp) -> String {
    match app.active_log_pane {
        LogPane::PlayLog => app.play_log_text.clone(),
        LogPane::ErrorLog => app.err_log_text.clone(),
        LogPane::ToolOutput => app.tool_output_text.clone(),
    }
}
