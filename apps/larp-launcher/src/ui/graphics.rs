use std::path::PathBuf;

use eframe::egui::{
    self, Align, CollapsingHeader, ComboBox, CornerRadius, Frame, Layout, Margin, Pos2, Rect,
    RichText, Stroke, TextEdit, Ui,
};
use larp_launcher::settings_ini::{ParsedSetting, SettingCategory, SettingSection, ValueKind};

use crate::theme;
use crate::ui::{FolderPickTarget, LauncherApp};

const PICTURE_CATEGORIES: [SettingCategory; 4] = [
    SettingCategory::DisplayOutput,
    SettingCategory::UpscalingSharpening,
    SettingCategory::FrameGenLatency,
    SettingCategory::CameraHardware,
];

const UNTESTED_CATEGORIES: [SettingCategory; 4] = [
    SettingCategory::UntestedShadowsRt,
    SettingCategory::UntestedTexturesLod,
    SettingCategory::UntestedWaterVolumetrics,
    SettingCategory::UntestedWorldQuality,
];

pub fn show(app: &mut LauncherApp, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 12.0;

    // Collect filtered setting indices (excluding [layer], which lives on Engine & Streaming)
    let query = app.graphics_search.trim().to_string();
    let modified_only = app.graphics_modified_only;

    let visible_indices: Vec<usize> = app
        .settings_doc
        .settings
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.section != SettingSection::Layer && s.category != SettingCategory::LayerStartup
        })
        .filter(|(_, s)| !modified_only || s.is_modified())
        .filter(|(_, s)| query.is_empty() || s.matches_query(&query))
        .map(|(i, _)| i)
        .collect();

    // 1. Top Control Bar Card (Search, Modified Only, Profile Selector, Reset to Safe Defaults)
    show_toolbar(app, ui, visible_indices.len());

    if visible_indices.is_empty() {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(16.0);
                ui.label(
                    RichText::new("No matching settings")
                        .size(16.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new("Try clearing your search query or turning off the Modified Only filter.")
                        .size(13.0)
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(8.0);
                if theme::secondary_button(ui, "Clear Filters").clicked() {
                    app.graphics_search.clear();
                    app.graphics_modified_only = false;
                }
                ui.add_space(16.0);
            });
        });
        return;
    }

    let mut pending_changes: Vec<(String, String)> = Vec::new();
    let mut pending_browse: Option<(String, Option<PathBuf>)> = None;

    // 2. Standard [picture] Categories
    for category in PICTURE_CATEGORIES {
        let cat_indices: Vec<usize> = visible_indices
            .iter()
            .copied()
            .filter(|&i| app.settings_doc.settings[i].category == category)
            .collect();
        if cat_indices.is_empty() {
            continue;
        }
        render_category_card(
            ui,
            category,
            &app.settings_doc.settings,
            &cat_indices,
            true,
            &mut pending_changes,
            &mut pending_browse,
        );
    }

    // 3. [untested] Section Banner + Sub-Groups
    let has_untested = visible_indices
        .iter()
        .any(|&i| app.settings_doc.settings[i].category.is_untested());

    if has_untested {
        ui.add_space(4.0);
        theme::callout_frame(theme::ACCENT_MAGENTA).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::badge_pill(ui, "[untested]", theme::ACCENT_MAGENTA);
                ui.label(
                    RichText::new("Experimental Engine Overrides")
                        .size(14.0)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
            });
            ui.label(
                RichText::new(
                    "Extended console cvars exposed by the F10 menu. Most apply on restart; leave at default if unsure.",
                )
                .size(12.0)
                .color(theme::TEXT_MUTED),
            );
        });

        for category in UNTESTED_CATEGORIES {
            let cat_indices: Vec<usize> = visible_indices
                .iter()
                .copied()
                .filter(|&i| app.settings_doc.settings[i].category == category)
                .collect();
            if cat_indices.is_empty() {
                continue;
            }
            let any_mod = cat_indices
                .iter()
                .any(|&i| app.settings_doc.settings[i].is_modified());
            let default_open = !query.is_empty() || modified_only || any_mod;
            render_category_card(
                ui,
                category,
                &app.settings_doc.settings,
                &cat_indices,
                default_open,
                &mut pending_changes,
                &mut pending_browse,
            );
        }
    }

    // 4. Any remaining Other settings (forward-compatible for newly added F10 keys)
    let other_indices: Vec<usize> = visible_indices
        .iter()
        .copied()
        .filter(|&i| app.settings_doc.settings[i].category == SettingCategory::Other)
        .collect();
    if !other_indices.is_empty() {
        render_category_card(
            ui,
            SettingCategory::Other,
            &app.settings_doc.settings,
            &other_indices,
            true,
            &mut pending_changes,
            &mut pending_browse,
        );
    }

    // Apply edits collected during rendering
    for (key, value) in pending_changes {
        if app.settings_doc.set_value(&key, &value) {
            app.settings_dirty = true;
        }
    }
    if let Some((key, initial)) = pending_browse {
        app.start_folder_pick(FolderPickTarget::SettingKey(key), initial);
    }
}

fn show_toolbar(app: &mut LauncherApp, ui: &mut Ui, shown_count: usize) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;

        let total_gfx = app
            .settings_doc
            .settings
            .iter()
            .filter(|s| {
                s.section != SettingSection::Layer && s.category != SettingCategory::LayerStartup
            })
            .count();
        let modified_gfx = app
            .settings_doc
            .settings
            .iter()
            .filter(|s| {
                s.section != SettingSection::Layer
                    && s.category != SettingCategory::LayerStartup
                    && s.is_modified()
            })
            .count();
        let any_modified = app.settings_doc.modified_count() > 0;
        let is_filtering = !app.graphics_search.trim().is_empty() || app.graphics_modified_only;

        ui.horizontal(|ui| {
            // Framed search input
            let clear_extra = if app.graphics_search.is_empty() {
                0.0
            } else {
                58.0
            };
            let search_w = (ui.available_width() - 370.0 - clear_extra).max(180.0);
            ui.add(
                TextEdit::singleline(&mut app.graphics_search)
                    .desired_width(search_w)
                    .hint_text("Search F10 settings by key, label, description, or value..."),
            );
            if !app.graphics_search.is_empty()
                && theme::secondary_button(ui, "Clear")
                    .on_hover_text("Clear search query")
                    .clicked()
            {
                app.graphics_search.clear();
            }

            let mod_label = format!("Modified Only ({modified_gfx})");
            if theme::segmented_pill(ui, &mod_label, app.graphics_modified_only, theme::ACCENT_PINK)
                .on_hover_text("Show only settings that differ from default")
                .clicked()
            {
                app.graphics_modified_only = !app.graphics_modified_only;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let reset_resp = ui
                    .add_enabled_ui(any_modified, |ui| {
                        theme::secondary_button(ui, "Reset to Safe Defaults")
                    })
                    .inner
                    .on_hover_text(if any_modified {
                        "Reset all settings in this settings.ini back to default"
                    } else {
                        "All settings are already at safe defaults"
                    });
                if reset_resp.clicked() {
                    app.settings_doc.reset_to_safe_defaults();
                    app.settings_dirty = true;
                    app.show_toast(
                        "Settings reset to safe defaults (click Save to apply)",
                        false,
                    );
                }
            });
        });

        // Second row: Title profile selector + file path + live filter / modified summary
        ui.horizontal(|ui| {
            if app.settings_files.len() > 1 {
                ui.label(
                    RichText::new("Title Profile:")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
                let current_title = app
                    .settings_files
                    .get(app.selected_settings_idx)
                    .map(|f| f.title_id.clone())
                    .unwrap_or_else(|| "default".to_string());
                let mut next_idx = app.selected_settings_idx;
                ComboBox::from_id_salt("title_settings_selector")
                    .selected_text(current_title)
                    .show_ui(ui, |ui| {
                        for (idx, file) in app.settings_files.iter().enumerate() {
                            let label = if file.exists {
                                file.title_id.clone()
                            } else {
                                format!("{} (new)", file.title_id)
                            };
                            ui.selectable_value(&mut next_idx, idx, label);
                        }
                    });
                if next_idx != app.selected_settings_idx {
                    app.select_settings_file(next_idx);
                }
            }

            let active_path = app.active_settings_path();
            ui.label(
                RichText::new(active_path.to_string_lossy().to_string())
                    .size(11.5)
                    .monospace()
                    .color(theme::TEXT_DIM),
            );
            if !app.settings_doc.source_exists {
                theme::badge_pill(ui, "WILL CREATE ON SAVE", theme::ACCENT_CYAN);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if is_filtering {
                    theme::badge_pill(
                        ui,
                        &format!("{shown_count} of {total_gfx} shown"),
                        theme::ACCENT_CYAN,
                    );
                }
                ui.label(
                    RichText::new(format!("{total_gfx} settings • {modified_gfx} modified"))
                        .size(12.0)
                        .color(if modified_gfx > 0 {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_MUTED
                        }),
                );
            });
        });
    });
}

fn render_category_card(
    ui: &mut Ui,
    category: SettingCategory,
    settings: &[ParsedSetting],
    indices: &[usize],
    default_open: bool,
    pending_changes: &mut Vec<(String, String)>,
    pending_browse: &mut Option<(String, Option<PathBuf>)>,
) {
    let mod_in_cat = indices
        .iter()
        .filter(|&&i| settings[i].is_modified())
        .count();
    let accent = if category.is_untested() {
        theme::ACCENT_MAGENTA
    } else {
        theme::ACCENT_CYAN
    };

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let header_title = if mod_in_cat > 0 {
            format!("{}  ({} items • {} modified)", category.title(), indices.len(), mod_in_cat)
        } else {
            format!("{}  ({} items)", category.title(), indices.len())
        };

        CollapsingHeader::new(RichText::new(header_title).size(15.0).strong().color(accent))
            .id_salt(("settings_cat", category))
            .default_open(default_open)
            .show(ui, |ui| {
                ui.add_space(6.0);
                for (pos, &idx) in indices.iter().enumerate() {
                    if pos > 0 {
                        ui.add_space(6.0);
                    }
                    render_setting_row(ui, &settings[idx], pending_changes, pending_browse);
                }
            });
    });
}

pub fn render_setting_row(
    ui: &mut Ui,
    setting: &ParsedSetting,
    pending_changes: &mut Vec<(String, String)>,
    pending_browse: &mut Option<(String, Option<PathBuf>)>,
) {
    let is_mod = setting.is_modified();
    let border = if is_mod {
        theme::with_alpha(theme::ACCENT_PINK, 120)
    } else {
        theme::BORDER_SUBTLE
    };

    let frame_resp = Frame::new()
        .fill(theme::BG_CARD_INNER)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Left column: label, key, modified pill, description, metadata hints
                let control_width = 276.0;
                let info_width = (ui.available_width() - control_width - 14.0).max(200.0);

                ui.allocate_ui_with_layout(
                    egui::Vec2::new(info_width, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(&setting.label)
                                    .size(14.0)
                                    .strong()
                                    .color(theme::TEXT_PRIMARY),
                            );
                            Frame::new()
                                .fill(theme::BG_TERMINAL)
                                .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&setting.key)
                                            .size(11.0)
                                            .monospace()
                                            .color(theme::TEXT_DIM),
                                    );
                                });
                            if is_mod {
                                theme::badge_pill(ui, "MODIFIED", theme::ACCENT_PINK);
                            }
                        });

                        if !setting.description.is_empty() {
                            ui.label(
                                RichText::new(&setting.description)
                                    .size(12.2)
                                    .color(theme::TEXT_MUTED),
                            );
                        }

                        if setting.when_note.is_some() || setting.env_override.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(when) = &setting.when_note {
                                    theme::badge_pill(ui, when, theme::ACCENT_CYAN);
                                }
                                if let Some(env_hint) = &setting.env_override {
                                    theme::badge_pill(ui, env_hint, theme::ACCENT_AMBER);
                                }
                            });
                        }
                    },
                );

                // Right column: value editor + quick reset ↺
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let reset_btn = ui
                        .add_enabled(
                            is_mod,
                            egui::Button::new(
                                RichText::new("↺")
                                    .size(14.0)
                                    .color(if is_mod {
                                        theme::TEXT_PRIMARY
                                    } else {
                                        theme::TEXT_DIM
                                    }),
                            )
                            .fill(theme::BG_CARD)
                            .stroke(Stroke::new(
                                1.0_f32,
                                if is_mod {
                                    theme::with_alpha(theme::ACCENT_PINK, 130)
                                } else {
                                    theme::BORDER
                                },
                            ))
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .on_hover_text(if is_mod {
                            "Reset this setting to default"
                        } else {
                            "Already at default"
                        });
                    if reset_btn.clicked() {
                        pending_changes.push((setting.key.clone(), "default".to_string()));
                    }

                    match &setting.value_kind {
                        ValueKind::Toggle => {
                            let cur = setting.current_value.trim().to_ascii_lowercase();
                            Frame::new()
                                .fill(theme::BG_CARD)
                                .stroke(Stroke::new(1.0_f32, theme::BORDER))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(2))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if theme::segmented_pill(
                                            ui,
                                            "on",
                                            cur == "on",
                                            theme::STATUS_OK,
                                        )
                                        .clicked()
                                        {
                                            pending_changes
                                                .push((setting.key.clone(), "on".to_string()));
                                        }
                                        if theme::segmented_pill(
                                            ui,
                                            "off",
                                            cur == "off",
                                            theme::ACCENT_AMBER,
                                        )
                                        .clicked()
                                        {
                                            pending_changes
                                                .push((setting.key.clone(), "off".to_string()));
                                        }
                                        if theme::segmented_pill(
                                            ui,
                                            "default",
                                            cur == "default" || cur.is_empty(),
                                            theme::ACCENT_CYAN,
                                        )
                                        .clicked()
                                        {
                                            pending_changes
                                                .push((setting.key.clone(), "default".to_string()));
                                        }
                                    });
                                });
                        }
                        ValueKind::Choices(choices) => {
                            let mut selected = setting.current_value.clone();
                            let prev = selected.clone();
                            ComboBox::from_id_salt(("setting_combo", &setting.key))
                                .width(196.0)
                                .selected_text(selected.clone())
                                .show_ui(ui, |ui| {
                                    let has_current = choices
                                        .iter()
                                        .any(|c| c.eq_ignore_ascii_case(&selected));
                                    if !has_current && !selected.is_empty() {
                                        ui.selectable_value(
                                            &mut selected,
                                            setting.current_value.clone(),
                                            format!("{} (custom)", setting.current_value),
                                        );
                                    }
                                    for choice in choices {
                                        ui.selectable_value(&mut selected, choice.clone(), choice);
                                    }
                                });
                            if selected != prev {
                                pending_changes.push((setting.key.clone(), selected));
                            }
                        }
                        ValueKind::Path => {
                            if theme::secondary_button(ui, "Browse")
                                .on_hover_text("Pick a folder in Windows File Explorer")
                                .clicked()
                            {
                                let initial = {
                                    let trimmed = setting.current_value.trim();
                                    if trimmed.is_empty()
                                        || trimmed.eq_ignore_ascii_case("default")
                                    {
                                        None
                                    } else {
                                        Some(PathBuf::from(trimmed))
                                    }
                                };
                                *pending_browse = Some((setting.key.clone(), initial));
                            }
                            let mut buf = setting.current_value.clone();
                            let resp = ui.add(
                                TextEdit::singleline(&mut buf)
                                    .desired_width(148.0)
                                    .hint_text("default"),
                            );
                            if resp.changed() {
                                pending_changes.push((setting.key.clone(), buf));
                            }
                        }
                        ValueKind::FreeText => {
                            let mut buf = setting.current_value.clone();
                            let resp = ui.add(
                                TextEdit::singleline(&mut buf)
                                    .desired_width(196.0)
                                    .hint_text("default"),
                            );
                            if resp.changed() {
                                pending_changes.push((setting.key.clone(), buf));
                            }
                        }
                    }
                });
            });
        });

    if is_mod {
        let rect = frame_resp.response.rect;
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 6.0),
            Pos2::new(rect.left() + 4.0, rect.bottom() - 6.0),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), theme::ACCENT_PINK);
    }
}
