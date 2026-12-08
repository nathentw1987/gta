use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, Vec2,
};
use larp_launcher::cache_ops;
use larp_launcher::launcher::{ConsoleProfile, LaunchPhase};
use larp_launcher::paths::GameDirStatus;

use crate::theme;
use crate::ui::{FolderPickTarget, LauncherApp, NavTab};

pub fn show(app: &mut LauncherApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 14.0;

    // 1. Hero Vice City Coastal Sunset Banner Card
    show_hero_card(app, ui);

    // 2. Interactive Series S vs Series X Profile Cards
    show_profile_cards(app, ui);

    // 3. Quick Summary Stat Cards (click to jump to settings/cache)
    show_quick_stats(app, ui);

    // 4. Game Directory Verification Card
    show_game_dir_card(app, ui);

    // 5. Live Launch & Shader Compilation Monitor Card (with cinematic loading bar)
    show_live_status_card(app, ui);
}

fn show_hero_card(app: &mut LauncherApp, ui: &mut Ui) {
    let outer_rect = ui.available_rect_before_wrap();
    let hero_id = ui.id().with("hero_coastal_banner");
    let prev_height = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(hero_id).unwrap_or(118.0));

    // Paint coastal twilight sky backdrop behind the hero frame contents
    let bg_rect = Rect::from_min_size(outer_rect.min, Vec2::new(ui.available_width(), prev_height));
    if ui.is_rect_visible(bg_rect) {
        theme::paint_coastal_sky_backdrop(ui.painter(), bg_rect, 12.0);
    }

    let hero_resp = Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0_f32, theme::with_alpha(theme::ACCENT_PINK, 110)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Full-width top Vice City sunset gradient ribbon
            let (top_bar, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.5), Sense::hover());
            theme::paint_sunset_ribbon(ui.painter(), top_bar);

            Frame::new()
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("NEON SUNSET EDITION")
                                        .size(10.5)
                                        .strong()
                                        .color(theme::ACCENT_AMBER),
                                );
                                ui.label(RichText::new("•").size(10.5).color(theme::TEXT_DIM));
                                ui.label(
                                    RichText::new("SILENT NATIVE LAUNCHER")
                                        .size(10.5)
                                        .strong()
                                        .color(theme::ACCENT_CYAN),
                                );
                            });

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Welcome to LarpCity")
                                        .size(22.5)
                                        .strong()
                                        .color(theme::TEXT_PRIMARY),
                                );
                                ui.add_space(6.0);
                                let (badge, col) = phase_badge(&app.launch_snapshot.phase);
                                theme::status_pill(ui, &badge, col);
                            });

                            ui.label(
                                RichText::new(
                                    "Windowless native launcher with pre-launch F10 graphics tuning, streaming budgets, shader cache controls, and live crash diagnostics.",
                                )
                                .size(13.0)
                                .color(Color32::from_rgb(0xD2, 0xD6, 0xEC)),
                            );
                        });
                    });
                });
        })
        .response;

    ui.ctx()
        .data_mut(|d| d.insert_temp(hero_id, hero_resp.rect.height()));
}

fn show_profile_cards(app: &mut LauncherApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("CONSOLE TARGET PROFILE")
                .size(11.0)
                .strong()
                .color(theme::TEXT_DIM),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new("Select hardware profile passed to bin/launch.ps1")
                    .size(11.5)
                    .color(theme::TEXT_DIM),
            );
        });
    });

    ui.columns(2, |cols| {
        profile_card(
            &mut cols[0],
            ConsoleProfile::SeriesS,
            "Xbox Series S",
            "1080p • 8-12 GB VRAM",
            "Lower VRAM & streaming target for mainstream GPUs, faster shader footprint, smooth 1080p performance.",
            theme::ACCENT_PINK,
            app.profile == ConsoleProfile::SeriesS,
            &mut app.profile,
        );

        profile_card(
            &mut cols[1],
            ConsoleProfile::SeriesX,
            "Xbox Series X",
            "4K • 16 GB+ VRAM",
            "Full fidelity console target with higher resolution output and wider streaming memory headroom.",
            theme::ACCENT_CYAN,
            app.profile == ConsoleProfile::SeriesX,
            &mut app.profile,
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn profile_card(
    ui: &mut Ui,
    profile: ConsoleProfile,
    title: &str,
    spec: &str,
    desc: &str,
    accent: Color32,
    selected: bool,
    active_profile: &mut ConsoleProfile,
) {
    let card_id = ui.id().with(("profile_card", profile.as_arg()));
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(card_id).unwrap_or(false));

    let fill = if selected {
        theme::with_alpha(accent, 24)
    } else if prev_hovered {
        theme::BG_HOVER
    } else {
        theme::with_alpha(theme::BG_CARD, 232)
    };
    let border_color = if selected {
        accent
    } else if prev_hovered {
        theme::with_alpha(accent, 130)
    } else {
        theme::BORDER
    };
    let border_width = if selected { 1.8 } else { 1.0_f32 };

    let resp = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(border_width, border_color))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(106.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(16.5)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if selected {
                        theme::badge_pill(ui, "ACTIVE", accent);
                    } else {
                        theme::badge_pill(ui, "SELECT", theme::TEXT_DIM);
                    }
                });
            });

            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.2, accent);
                ui.label(RichText::new(spec).size(12.5).strong().color(accent));
            });

            ui.add_space(5.0);
            ui.label(RichText::new(desc).size(12.5).color(theme::TEXT_MUTED));

            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Profile arg: {}", profile.as_arg()))
                    .size(11.0)
                    .monospace()
                    .color(if selected {
                        theme::with_alpha(accent, 210)
                    } else {
                        theme::TEXT_DIM
                    }),
            );
        })
        .response;

    // Active neon outer glow halo + crisp top accent bar
    if selected && ui.is_rect_visible(resp.rect) {
        let painter = ui.painter();
        painter.rect_stroke(
            resp.rect.expand(2.5),
            CornerRadius::same(12),
            Stroke::new(3.0_f32, theme::with_alpha(accent, 34)),
            egui::StrokeKind::Outside,
        );
        let accent_bar = Rect::from_min_max(
            Pos2::new(resp.rect.left() + 14.0, resp.rect.top() + 1.0),
            Pos2::new(resp.rect.left() + 74.0, resp.rect.top() + 3.5),
        );
        painter.rect_filled(accent_bar, CornerRadius::same(2), accent);
    }

    let interact = ui.interact(resp.rect, card_id.with("click"), Sense::click());
    let hovered = interact.hovered();
    ui.ctx().data_mut(|d| d.insert_temp(card_id, hovered));

    if interact
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *active_profile = profile;
    }
}

fn show_quick_stats(app: &mut LauncherApp, ui: &mut Ui) {
    let fps_val = app
        .options_ini
        .frame_rate
        .map(|f| format!("{f} FPS"))
        .unwrap_or_else(|| "Title Default".to_string());
    let budget_val = app
        .options_ini
        .stream_budget
        .map(|mb| format!("{mb} MB"))
        .unwrap_or_else(|| "Profile Default".to_string());
    let f10_mod = app.settings_doc.modified_count();
    let f10_val = if f10_mod == 0 {
        "All Default".to_string()
    } else {
        format!("{f10_mod} Modified")
    };
    let cache_val = if app.cache_scanning {
        "Scanning...".to_string()
    } else if let Some(stats) = &app.cache_stats {
        format!(
            "{} ({} files)",
            cache_ops::format_bytes(stats.total_bytes),
            stats.total_files
        )
    } else {
        "Unavailable".to_string()
    };

    let mut jump_to: Option<NavTab> = None;

    ui.columns(4, |cols| {
        if stat_mini_card(
            &mut cols[0],
            "FRAME RATE",
            &fps_val,
            theme::ACCENT_CYAN,
            "Open Engine & Streaming",
        ) {
            jump_to = Some(NavTab::Engine);
        }
        if stat_mini_card(
            &mut cols[1],
            "STREAM BUDGET",
            &budget_val,
            theme::ACCENT_MAGENTA,
            "Open Engine & Streaming",
        ) {
            jump_to = Some(NavTab::Engine);
        }
        if stat_mini_card(
            &mut cols[2],
            "F10 TWEAKS",
            &f10_val,
            theme::ACCENT_PINK,
            "Open Graphics & Upscaling",
        ) {
            jump_to = Some(NavTab::Graphics);
        }
        if stat_mini_card(
            &mut cols[3],
            "SHADER CACHE",
            &cache_val,
            theme::ACCENT_AMBER,
            "Open Shader Cache",
        ) {
            jump_to = Some(NavTab::Cache);
        }
    });

    if let Some(tab) = jump_to {
        app.active_tab = tab;
    }
}

fn stat_mini_card(
    ui: &mut Ui,
    label: &str,
    value: &str,
    accent: Color32,
    hover_hint: &str,
) -> bool {
    let card_id = ui.id().with(("stat_mini", label));
    let prev_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(card_id).unwrap_or(false));

    let resp = Frame::new()
        .fill(if prev_hovered {
            theme::BG_HOVER
        } else {
            theme::with_alpha(theme::BG_CARD, 232)
        })
        .stroke(Stroke::new(
            1.0_f32,
            if prev_hovered {
                theme::with_alpha(accent, 140)
            } else {
                theme::BORDER
            },
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(label)
                    .size(10.5)
                    .strong()
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(3.0);
            ui.label(RichText::new(value).size(14.5).strong().color(accent));
        })
        .response;

    // Subtle left neon accent stripe
    if ui.is_rect_visible(resp.rect) {
        let stripe = Rect::from_min_max(
            Pos2::new(resp.rect.left() + 1.5, resp.rect.top() + 9.0),
            Pos2::new(resp.rect.left() + 4.0, resp.rect.bottom() - 9.0),
        );
        ui.painter()
            .rect_filled(stripe, CornerRadius::same(2), theme::with_alpha(accent, 210));
    }

    let interact = ui
        .interact(resp.rect, card_id.with("click"), Sense::click())
        .on_hover_text(hover_hint)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.ctx()
        .data_mut(|d| d.insert_temp(card_id, interact.hovered()));
    interact.clicked()
}

fn show_game_dir_card(app: &mut LauncherApp, ui: &mut Ui) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::section_heading(
                    ui,
                    "Game Directory Verification",
                    "Checks for game_scarlett_master.exe and ttdb_graphics.ttpf in your title dump.",
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !app.folder_pick_busy,
                        egui::Button::new(
                            RichText::new(if app.folder_pick_busy {
                                "Opening Dialog..."
                            } else {
                                "Browse Folder..."
                            })
                            .strong()
                            .color(Color32::WHITE),
                        )
                        .fill(theme::with_alpha(theme::ACCENT_PINK, 195))
                        .stroke(Stroke::new(1.0_f32, theme::ACCENT_PINK))
                        .corner_radius(CornerRadius::same(8)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.start_folder_pick(FolderPickTarget::GameDir, app.game_dir.clone());
                }

                if let Some(dir) = app.game_dir.clone()
                    && dir.exists()
                    && theme::secondary_button(ui, "Open Folder").clicked()
                {
                    app.open_folder(&dir);
                }
            });
        });

        ui.add_space(10.0);

        let status_accent = match app.game_dir_status {
            GameDirStatus::Valid {
                has_ttdb_graphics: true,
            } => theme::STATUS_OK,
            GameDirStatus::Valid {
                has_ttdb_graphics: false,
            }
            | GameDirStatus::MissingGameExe
            | GameDirStatus::Unset => theme::STATUS_WARN,
            GameDirStatus::NotFound => theme::STATUS_ERR,
        };

        let inner_resp = Frame::new()
            .fill(theme::BG_CARD_INNER)
            .stroke(Stroke::new(1.0_f32, theme::with_alpha(status_accent, 85)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin {
                left: 16,
                right: 12,
                top: 10,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let path_display = app
                    .game_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| {
                        "Not configured yet — click Browse Folder to select your game dump."
                            .to_string()
                    });
                ui.label(
                    RichText::new(path_display)
                        .size(12.5)
                        .monospace()
                        .color(theme::TEXT_PRIMARY),
                );

                ui.add_space(7.0);
                ui.horizontal_wrapped(|ui| match app.game_dir_status {
                    GameDirStatus::Valid { has_ttdb_graphics } => {
                        theme::status_pill(
                            ui,
                            "game_scarlett_master.exe found",
                            theme::STATUS_OK,
                        );
                        if has_ttdb_graphics {
                            theme::status_pill(
                                ui,
                                "ttdb_graphics.ttpf found",
                                theme::STATUS_OK,
                            );
                        } else {
                            theme::status_pill(
                                ui,
                                "ttdb_graphics.ttpf missing (check dump)",
                                theme::STATUS_WARN,
                            );
                        }
                    }
                    GameDirStatus::MissingGameExe => {
                        theme::status_pill(
                            ui,
                            "Folder exists, but game_scarlett_master.exe is missing",
                            theme::STATUS_WARN,
                        );
                    }
                    GameDirStatus::NotFound => {
                        theme::status_pill(
                            ui,
                            "Configured directory does not exist on disk",
                            theme::STATUS_ERR,
                        );
                    }
                    GameDirStatus::Unset => {
                        theme::status_pill(
                            ui,
                            "Select a game folder to enable PLAY",
                            theme::STATUS_WARN,
                        );
                    }
                });
            })
            .response;

        if ui.is_rect_visible(inner_resp.rect) {
            let bar = Rect::from_min_max(
                Pos2::new(inner_resp.rect.left() + 2.0, inner_resp.rect.top() + 7.0),
                Pos2::new(inner_resp.rect.left() + 5.0, inner_resp.rect.bottom() - 7.0),
            );
            ui.painter()
                .rect_filled(bar, CornerRadius::same(2), status_accent);
        }
    });
}

fn show_live_status_card(app: &mut LauncherApp, ui: &mut Ui) {
    let time_secs = ui.ctx().input(|i| i.time);
    let pulse = ((time_secs * 3.5).sin() * 0.5 + 0.5) as f32;

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                if app.launch_snapshot.running {
                    let (dot_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter().circle_filled(
                        dot_rect.center(),
                        4.5 + pulse * 1.5,
                        theme::with_alpha(theme::ACCENT_CYAN, (75.0 + 70.0 * pulse) as u8),
                    );
                    ui.painter()
                        .circle_filled(dot_rect.center(), 3.2, theme::ACCENT_CYAN);
                }
                ui.label(
                    RichText::new("Live Launch & Shader Compilation Monitor")
                        .size(15.5)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::secondary_button(ui, "Full Logs").clicked() {
                        app.active_tab = NavTab::Logs;
                        app.refresh_logs();
                    }
                    if app.launch_snapshot.last_error.is_some()
                        && theme::danger_button(ui, "View Error Diagnostics").clicked()
                    {
                        app.show_error_modal = true;
                    }
                    if app.launch_snapshot.running {
                        ui.label(
                            RichText::new(format!("{:.1}s", app.launch_snapshot.elapsed_secs))
                                .size(12.0)
                                .monospace()
                                .strong()
                                .color(theme::ACCENT_CYAN),
                        );
                    }
                });
            });

            ui.label(
                RichText::new(&app.launch_snapshot.status_line)
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
            );
        });

        // Cinematic loading-screen progress bar & status strip during active launch/compilation
        if app.launch_snapshot.running {
            ui.add_space(8.0);
            paint_loading_progress_strip(ui, &app.launch_snapshot.phase, time_secs);
        }

        ui.add_space(8.0);
        Frame::new()
            .fill(theme::BG_TERMINAL)
            .stroke(Stroke::new(
                1.0_f32,
                if app.launch_snapshot.running {
                    theme::with_alpha(theme::ACCENT_CYAN, 95)
                } else {
                    theme::BORDER_SUBTLE
                },
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt("launch_live_log_scroll")
                    .max_height(160.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if app.launch_snapshot.recent_lines.is_empty() {
                            ui.label(
                                RichText::new(
                                    "Idle — click PLAY in the bottom bar to launch silently via bin/launch.ps1 (no console popup).",
                                )
                                .monospace()
                                .size(12.0)
                                .color(theme::TEXT_DIM),
                            );
                        } else {
                            for line in &app.launch_snapshot.recent_lines {
                                let lower = line.to_ascii_lowercase();
                                let col = if lower.contains("error") || lower.contains("panic") {
                                    theme::STATUS_ERR
                                } else if lower.contains("warn") {
                                    theme::STATUS_WARN
                                } else if lower.contains("shader") || lower.contains("pipeline") {
                                    theme::ACCENT_CYAN
                                } else {
                                    theme::TEXT_MUTED
                                };
                                ui.label(RichText::new(line).monospace().size(11.8).color(col));
                            }
                        }
                    });
            });
    });
}

fn paint_loading_progress_strip(ui: &mut Ui, phase: &LaunchPhase, time_secs: f64) {
    let (track_rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
    if !ui.is_rect_visible(track_rect) {
        return;
    }

    let determinate = match phase {
        LaunchPhase::CompilingShaders(progress) => parse_progress_fraction(progress),
        LaunchPhase::Running => Some(1.0),
        _ => None,
    };

    theme::paint_loading_progress_bar(ui.painter(), track_rect, determinate, time_secs);
}

fn parse_progress_fraction(text: &str) -> Option<f32> {
    if let Some(pct_idx) = text.find('%') {
        let prefix = text[..pct_idx].trim();
        let num_str = prefix
            .rsplit(|c: char| !c.is_ascii_digit() && c != '.')
            .next()?;
        if let Ok(pct) = num_str.parse::<f32>() {
            return Some((pct / 100.0).clamp(0.0, 1.0));
        }
    }
    if let Some((a, b)) = text.split_once('/') {
        let cur: f32 = a.trim().rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
        let tot: f32 = b.trim().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
        if tot > 0.0 {
            return Some((cur / tot).clamp(0.0, 1.0));
        }
    }
    None
}

fn phase_badge(phase: &LaunchPhase) -> (String, Color32) {
    match phase {
        LaunchPhase::Idle => ("Ready".to_string(), theme::ACCENT_CYAN),
        LaunchPhase::Launching => ("Launching...".to_string(), theme::ACCENT_AMBER),
        LaunchPhase::LoadingImage => ("Loading Title Image...".to_string(), theme::ACCENT_AMBER),
        LaunchPhase::CompilingShaders(progress) => (
            if progress.is_empty() {
                "Compiling Shaders...".to_string()
            } else {
                format!("Compiling Shaders ({progress})")
            },
            theme::ACCENT_MAGENTA,
        ),
        LaunchPhase::Running => ("Running".to_string(), theme::STATUS_OK),
        LaunchPhase::FinishedOk => ("Last Run Exited Cleanly".to_string(), theme::STATUS_OK),
        LaunchPhase::Failed => ("Last Run Failed".to_string(), theme::STATUS_ERR),
    }
}
