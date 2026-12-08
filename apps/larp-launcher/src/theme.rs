use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Mesh, Painter, Pos2, Rect,
    Response, Sense, Shape, Stroke, TextStyle, Ui, Vec2,
};

// Vice City / Neon Sunset Palette
pub const BG_CANVAS: Color32 = Color32::from_rgb(0x0D, 0x0E, 0x1B);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x12, 0x14, 0x28);
pub const BG_CARD: Color32 = Color32::from_rgb(0x18, 0x1B, 0x34);
pub const BG_CARD_INNER: Color32 = Color32::from_rgb(0x12, 0x15, 0x2B);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x22, 0x26, 0x47);
pub const BG_TERMINAL: Color32 = Color32::from_rgb(0x0A, 0x0B, 0x16);
pub const BORDER: Color32 = Color32::from_rgb(0x2E, 0x33, 0x5C);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x23, 0x27, 0x49);

pub const ACCENT_PINK: Color32 = Color32::from_rgb(0xFF, 0x4D, 0x8D);
pub const ACCENT_CORAL: Color32 = Color32::from_rgb(0xFF, 0x75, 0x55);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(0xFF, 0x8C, 0x42);
pub const ACCENT_MAGENTA: Color32 = Color32::from_rgb(0xC7, 0x38, 0xFF);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(0x00, 0xE5, 0xFF);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xFF);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x9B, 0xA1, 0xC6);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x6C, 0x73, 0x9B);

pub const STATUS_OK: Color32 = Color32::from_rgb(0x2E, 0xE5, 0x9D);
pub const STATUS_WARN: Color32 = Color32::from_rgb(0xFF, 0xB8, 0x4D);
pub const STATUS_ERR: Color32 = Color32::from_rgb(0xFF, 0x3B, 0x6B);

pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8;
    let g = (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8;
    let bl = (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8;
    let al = (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(r, g, bl, al)
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
    ]
    .into();

    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(14);
    style.spacing.indent = 16.0;
    style.spacing.slider_width = 210.0;
    style.spacing.combo_width = 185.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.bar_inner_margin = 4.0;
    style.spacing.scroll.handle_min_length = 28.0;
    style.spacing.scroll.floating = false;
    style.interaction.tooltip_delay = 0.25;

    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_CARD;
    visuals.faint_bg_color = BG_CARD_INNER;
    visuals.extreme_bg_color = BG_TERMINAL;
    visuals.code_bg_color = BG_TERMINAL;
    visuals.hyperlink_color = ACCENT_CYAN;
    visuals.warn_fg_color = STATUS_WARN;
    visuals.error_fg_color = STATUS_ERR;

    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 2,
        color: Color32::from_rgba_unmultiplied(0x04, 0x05, 0x10, 175),
    };
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 1,
        color: Color32::from_rgba_unmultiplied(0x04, 0x05, 0x10, 160),
    };

    visuals.selection.bg_fill = with_alpha(ACCENT_PINK, 90);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_PINK);
    visuals.text_cursor.stroke = Stroke::new(2.0_f32, ACCENT_CYAN);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD_INNER;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = BG_CARD_INNER;
    visuals.widgets.inactive.weak_bg_fill = BG_CARD_INNER;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, with_alpha(ACCENT_PINK, 180));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = with_alpha(ACCENT_PINK, 60);
    visuals.widgets.active.weak_bg_fill = with_alpha(ACCENT_PINK, 50);
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, ACCENT_PINK);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(8);

    style.visuals = visuals;
    ctx.set_style(style);
}

pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 14))
}

pub fn inner_card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD_INNER)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
}

pub fn callout_frame(accent: Color32) -> Frame {
    Frame::new()
        .fill(with_alpha(accent, 22))
        .stroke(Stroke::new(1.0_f32, with_alpha(accent, 110)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 9))
}

/// Smooth horizontal multi-stop Vice City sunset gradient ribbon:
/// `#FF8C42 -> #FF4D8D -> #C738FF -> #00E5FF`.
pub fn paint_sunset_ribbon(painter: &Painter, rect: Rect) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let stops = [
        (0.0_f32, ACCENT_AMBER),
        (0.20_f32, ACCENT_CORAL),
        (0.42_f32, ACCENT_PINK),
        (0.72_f32, ACCENT_MAGENTA),
        (1.0_f32, ACCENT_CYAN),
    ];
    let mut mesh = Mesh::default();
    for (idx, &(t, color)) in stops.iter().enumerate() {
        let x = rect.left() + rect.width() * t;
        let top_idx = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(x, rect.top()), color);
        mesh.colored_vertex(Pos2::new(x, rect.bottom()), color);
        if idx > 0 {
            let prev = top_idx - 2;
            mesh.add_triangle(prev, prev + 1, top_idx);
            mesh.add_triangle(prev + 1, top_idx + 1, top_idx);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paints a smooth horizontal two-color gradient clipped to a rounded rectangle.
pub fn paint_rounded_gradient(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    left_color: Color32,
    right_color: Color32,
) {
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
    let segs_per_corner: usize = 8;
    let mut perimeter: Vec<Pos2> = Vec::with_capacity(segs_per_corner * 4 + 4);

    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -std::f32::consts::FRAC_PI_2, 0.0),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, std::f32::consts::FRAC_PI_2),
        (
            Pos2::new(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            Pos2::new(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];

    for (center, start_a, end_a) in corners {
        for i in 0..=segs_per_corner {
            let frac = i as f32 / segs_per_corner as f32;
            let angle = start_a + (end_a - start_a) * frac;
            perimeter.push(Pos2::new(center.x + r * angle.cos(), center.y + r * angle.sin()));
        }
    }

    let center = rect.center();
    let center_t = ((center.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, lerp_color(left_color, right_color, center_t));

    for &pt in &perimeter {
        let t = ((pt.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        mesh.colored_vertex(pt, lerp_color(left_color, right_color, t));
    }

    let count = perimeter.len() as u32;
    for i in 0..count {
        let a = 1 + i;
        let b = 1 + ((i + 1) % count);
        mesh.add_triangle(0, a, b);
    }

    painter.add(Shape::mesh(mesh));
}

/// Procedural Vice City coastal twilight sky backdrop with sunset disk,
/// neon horizon scanline glow, and subtle vector palm silhouettes.
/// 100% original vector geometry (no external assets or trademarked marks).
pub fn paint_coastal_sky_backdrop(painter: &Painter, rect: Rect, radius: f32) {
    if rect.width() <= 4.0 || rect.height() <= 4.0 {
        return;
    }

    // Vertical coastal twilight sky gradient:
    // deep violet-indigo -> warm magenta -> sunset coral-pink -> golden-peach horizon
    let stops = [
        (0.0_f32, Color32::from_rgb(0x14, 0x10, 0x30)),
        (0.45_f32, Color32::from_rgb(0x2E, 0x16, 0x4A)),
        (0.76_f32, Color32::from_rgb(0x6E, 0x22, 0x58)),
        (0.92_f32, Color32::from_rgb(0xB8, 0x3C, 0x6A)),
        (1.0_f32, Color32::from_rgb(0xE0, 0x6E, 0x58)),
    ];
    let mut mesh = Mesh::default();
    for (idx, &(t, color)) in stops.iter().enumerate() {
        let y = rect.top() + rect.height() * t;
        let left_idx = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(rect.left(), y), color);
        mesh.colored_vertex(Pos2::new(rect.right(), y), color);
        if idx > 0 {
            let prev = left_idx - 2;
            mesh.add_triangle(prev, prev + 1, left_idx);
            mesh.add_triangle(prev + 1, left_idx + 1, left_idx);
        }
    }
    let clipped = painter.with_clip_rect(rect);
    clipped.add(Shape::mesh(mesh));

    // Soft sunset disk on the right-center horizon
    let sun_r = (rect.height() * 0.44).clamp(24.0, 56.0);
    let sun_center = Pos2::new(rect.right() - sun_r * 2.1, rect.bottom() - sun_r * 0.45);
    clipped.circle_filled(sun_center, sun_r * 1.45, with_alpha(ACCENT_PINK, 26));
    clipped.circle_filled(sun_center, sun_r * 1.15, with_alpha(ACCENT_AMBER, 42));
    clipped.circle_filled(sun_center, sun_r, with_alpha(ACCENT_AMBER, 155));
    clipped.circle_filled(
        Pos2::new(sun_center.x, sun_center.y + sun_r * 0.22),
        sun_r * 0.88,
        with_alpha(ACCENT_PINK, 110),
    );

    // Subtle horizontal scanline cuts across the lower sun
    let horizon_y = rect.bottom() - 10.0;
    for i in 0..4 {
        let sy = sun_center.y + 4.0 + i as f32 * 5.5;
        if sy < rect.bottom() {
            clipped.line_segment(
                [Pos2::new(sun_center.x - sun_r, sy), Pos2::new(sun_center.x + sun_r, sy)],
                Stroke::new(1.5 + i as f32 * 0.35, with_alpha(BG_CANVAS, 130)),
            );
        }
    }

    // Procedural vector palm silhouettes near the right edge
    let silhouette = with_alpha(Color32::from_rgb(0x0B, 0x0A, 0x1A), 215);
    let palm_bases = [
        (rect.right() - 44.0, rect.bottom(), rect.height() * 0.72, -14.0_f32),
        (rect.right() - 18.0, rect.bottom(), rect.height() * 0.54, -8.0_f32),
    ];
    for (bx, by, h, lean) in palm_bases {
        let top = Pos2::new(bx + lean, by - h);
        let mid = Pos2::new(bx + lean * 0.45, by - h * 0.55);
        clipped.line_segment([Pos2::new(bx, by), mid], Stroke::new(3.8_f32, silhouette));
        clipped.line_segment([mid, top], Stroke::new(2.4_f32, silhouette));

        let frond_offsets = [
            (-26.0, -6.0),
            (-22.0, 7.0),
            (-12.0, -14.0),
            (10.0, -13.0),
            (22.0, -4.0),
            (18.0, 8.0),
        ];
        for (fx, fy) in frond_offsets {
            let scale = (h / 72.0).clamp(0.65, 1.15);
            let tip = Pos2::new(top.x + fx * scale, top.y + fy * scale);
            let ctrl = Pos2::new(top.x + fx * scale * 0.55, top.y + (fy - 6.0) * scale * 0.55);
            clipped.line_segment([top, ctrl], Stroke::new(2.2_f32, silhouette));
            clipped.line_segment([ctrl, tip], Stroke::new(1.5_f32, silhouette));
        }
    }

    // Dark-slate glass readability scrim on the left side for crisp foreground text
    paint_rounded_gradient(
        &clipped,
        rect,
        radius,
        with_alpha(BG_CANVAS, 210),
        with_alpha(BG_CANVAS, 45),
    );

    // Neon horizon scanline glow along the bottom edge
    clipped.line_segment(
        [Pos2::new(rect.left(), horizon_y), Pos2::new(rect.right(), horizon_y)],
        Stroke::new(1.0_f32, with_alpha(ACCENT_CYAN, 70)),
    );
    clipped.rect_stroke(
        rect,
        CornerRadius::same(radius.round() as u8),
        Stroke::new(1.0_f32, with_alpha(ACCENT_PINK, 95)),
        egui::StrokeKind::Inside,
    );
}

/// Cinematic modern loading-screen progress bar with neon sunset fill and animated shimmer.
/// Pass `Some(0.0..=1.0)` for determinate progress, or `None` for an indeterminate sweep.
pub fn paint_loading_progress_bar(
    painter: &Painter,
    rect: Rect,
    progress: Option<f32>,
    time_secs: f64,
) {
    if rect.width() <= 4.0 || rect.height() <= 2.0 {
        return;
    }
    let r = (rect.height() * 0.5).min(6.0);
    let cr = CornerRadius::same(r.round() as u8);

    // Dark glass track
    painter.rect_filled(rect, cr, BG_TERMINAL);
    painter.rect_stroke(
        rect,
        cr,
        Stroke::new(1.0_f32, with_alpha(BORDER, 220)),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(1.5);
    if inner.width() <= 2.0 || inner.height() <= 1.0 {
        return;
    }

    match progress {
        Some(p) => {
            let p = p.clamp(0.0, 1.0);
            if p > 0.005 {
                let fill_rect = Rect::from_min_max(
                    inner.min,
                    Pos2::new(inner.left() + inner.width() * p, inner.bottom()),
                );
                paint_rounded_gradient(painter, fill_rect, r * 0.8, ACCENT_AMBER, ACCENT_PINK);
                // Leading neon cyan tip glow
                let tip_x = fill_rect.right();
                painter.circle_filled(
                    Pos2::new(tip_x, fill_rect.center().y),
                    inner.height() * 0.65,
                    with_alpha(ACCENT_CYAN, 160),
                );
            }
        }
        None => {
            // Smooth indeterminate Vice City neon sweep
            let phase = (time_secs * 0.55).fract() as f32;
            let bar_w = (inner.width() * 0.34).max(36.0);
            let travel = inner.width() + bar_w;
            let x0 = (inner.left() - bar_w + travel * phase).max(inner.left());
            let x1 = (inner.left() + travel * phase).min(inner.right());
            if x1 > x0 + 2.0 {
                let seg = Rect::from_min_max(Pos2::new(x0, inner.top()), Pos2::new(x1, inner.bottom()));
                paint_rounded_gradient(painter, seg, r * 0.8, ACCENT_MAGENTA, ACCENT_CYAN);
            }
        }
    }
}

/// Glowing neon PLAY button (`#FF4D8D -> #FF7555`) with layered hover glow and pulsing running state.
pub fn paint_play_button(
    ui: &mut Ui,
    label: &str,
    sublabel: Option<&str>,
    running: bool,
    enabled: bool,
    time_secs: f64,
) -> Response {
    let desired_size = Vec2::new(186.0, 46.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(desired_size, sense);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let pulse = ((time_secs * 3.4).sin() * 0.5 + 0.5) as f32;

        if enabled {
            // Layered soft outer neon halo
            let glow_color = if running { ACCENT_CYAN } else { ACCENT_PINK };
            let base_alpha = if running {
                28.0 + 32.0 * pulse
            } else if hovered {
                54.0
            } else {
                24.0
            };
            painter.rect_filled(
                rect.expand(8.0),
                CornerRadius::same(18),
                with_alpha(glow_color, (base_alpha * 0.22) as u8),
            );
            painter.rect_filled(
                rect.expand(4.5),
                CornerRadius::same(14),
                with_alpha(glow_color, (base_alpha * 0.50) as u8),
            );
            painter.rect_filled(
                rect.expand(2.0),
                CornerRadius::same(12),
                with_alpha(glow_color, base_alpha as u8),
            );

            let (left_c, right_c) = if running {
                let c1 = lerp_color(ACCENT_MAGENTA, ACCENT_PINK, pulse * 0.5);
                let c2 = lerp_color(ACCENT_CYAN, ACCENT_MAGENTA, pulse * 0.35);
                (c1, c2)
            } else if pressed {
                (
                    Color32::from_rgb(0xDC, 0x35, 0x73),
                    Color32::from_rgb(0xDF, 0x5D, 0x3E),
                )
            } else if hovered {
                (
                    Color32::from_rgb(0xFF, 0x62, 0x9B),
                    Color32::from_rgb(0xFF, 0x94, 0x56),
                )
            } else {
                (ACCENT_PINK, ACCENT_CORAL)
            };

            paint_rounded_gradient(painter, rect, 10.0, left_c, right_c);

            // Crisp specular border highlight
            painter.rect_stroke(
                rect.shrink(0.5),
                CornerRadius::same(10),
                Stroke::new(1.0_f32, with_alpha(Color32::WHITE, if hovered { 130 } else { 72 })),
                egui::StrokeKind::Inside,
            );
        } else {
            painter.rect_filled(rect, CornerRadius::same(10), BG_HOVER);
            painter.rect_stroke(
                rect,
                CornerRadius::same(10),
                Stroke::new(1.0_f32, BORDER),
                egui::StrokeKind::Inside,
            );
        }

        let fg = if enabled { Color32::WHITE } else { TEXT_DIM };
        let press_y = if pressed { 0.75 } else { 0.0 };

        // Left icon: play triangle or pulsing live ring
        let icon_center = Pos2::new(rect.left() + 26.0, rect.center().y + press_y);
        if running {
            let ripple_alpha = ((1.0 - pulse) * 140.0).clamp(0.0, 140.0) as u8;
            painter.circle_stroke(
                icon_center,
                7.0 + pulse * 4.5,
                Stroke::new(1.2_f32, with_alpha(Color32::WHITE, ripple_alpha)),
            );
            painter.circle_stroke(
                icon_center,
                6.8 + pulse * 1.2,
                Stroke::new(2.0_f32, with_alpha(Color32::WHITE, 230)),
            );
            painter.circle_filled(icon_center, 3.2, Color32::WHITE);
        } else {
            let tri = vec![
                Pos2::new(icon_center.x - 4.5, icon_center.y - 6.5),
                Pos2::new(icon_center.x + 6.5, icon_center.y),
                Pos2::new(icon_center.x - 4.5, icon_center.y + 6.5),
            ];
            painter.add(Shape::convex_polygon(tri, fg, Stroke::NONE));
        }

        let text_left = rect.left() + 44.0;
        let shadow_col = with_alpha(BG_TERMINAL, 140);
        if let Some(sub) = sublabel {
            let title_pos = Pos2::new(text_left, rect.center().y - 7.0 + press_y);
            if enabled {
                painter.text(
                    title_pos + Vec2::new(0.0, 1.0),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::new(14.5, FontFamily::Proportional),
                    shadow_col,
                );
            }
            painter.text(
                title_pos,
                egui::Align2::LEFT_CENTER,
                label,
                FontId::new(14.5, FontFamily::Proportional),
                fg,
            );
            painter.text(
                Pos2::new(text_left, rect.center().y + 9.0 + press_y),
                egui::Align2::LEFT_CENTER,
                sub,
                FontId::new(11.0, FontFamily::Proportional),
                with_alpha(fg, 220),
            );
        } else {
            let title_pos = Pos2::new(text_left, rect.center().y + press_y);
            if enabled {
                painter.text(
                    title_pos + Vec2::new(0.0, 1.0),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::new(16.0, FontFamily::Proportional),
                    shadow_col,
                );
            }
            painter.text(
                title_pos,
                egui::Align2::LEFT_CENTER,
                label,
                FontId::new(16.0, FontFamily::Proportional),
                fg,
            );
        }
    }

    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

pub fn status_pill(ui: &mut Ui, label: &str, color: Color32) {
    Frame::new()
        .fill(with_alpha(color, 26))
        .stroke(Stroke::new(1.0_f32, with_alpha(color, 115)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.5, with_alpha(color, 55));
                ui.painter().circle_filled(dot_rect.center(), 3.0, color);
                ui.add(egui::Label::new(egui::RichText::new(label).size(12.0).strong().color(color)).wrap_mode(egui::TextWrapMode::Extend));
            });
        });
}

pub fn badge_pill(ui: &mut Ui, label: &str, color: Color32) {
    Frame::new()
        .fill(with_alpha(color, 28))
        .stroke(Stroke::new(1.0_f32, with_alpha(color, 110)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(label).size(11.0).strong().color(color)).wrap_mode(egui::TextWrapMode::Extend));
        });
}

pub fn accent_button(ui: &mut Ui, label: &str, color: Color32) -> Response {
    let btn = egui::Button::new(egui::RichText::new(label).strong().color(Color32::WHITE))
        .fill(with_alpha(color, 195))
        .stroke(Stroke::new(1.0_f32, with_alpha(color, 255)))
        .corner_radius(CornerRadius::same(8));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    let btn = egui::Button::new(egui::RichText::new(label).color(TEXT_PRIMARY))
        .fill(BG_CARD_INNER)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(8));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    let btn = egui::Button::new(egui::RichText::new(label).strong().color(Color32::WHITE))
        .fill(with_alpha(STATUS_ERR, 190))
        .stroke(Stroke::new(1.0_f32, STATUS_ERR))
        .corner_radius(CornerRadius::same(8));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn segmented_pill(ui: &mut Ui, label: &str, active: bool, accent: Color32) -> Response {
    let fill = if active { with_alpha(accent, 48) } else { BG_CARD_INNER };
    let stroke_color = if active { accent } else { BORDER };
    let text_color = if active { TEXT_PRIMARY } else { TEXT_MUTED };
    let btn = egui::Button::new(egui::RichText::new(label).size(12.5).strong().color(text_color))
        .fill(fill)
        .stroke(Stroke::new(if active { 1.3 } else { 1.0_f32 }, stroke_color))
        .corner_radius(CornerRadius::same(7));
    ui.add(btn).on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn section_heading(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(egui::RichText::new(title).size(16.0).strong().color(TEXT_PRIMARY));
    if !subtitle.is_empty() {
        ui.label(egui::RichText::new(subtitle).size(12.5).color(TEXT_MUTED));
    }
}

/// Procedural 32x32 RGBA Vice City sunset circle app icon (no external asset files).
pub fn generate_app_icon() -> egui::IconData {
    let size: u32 = 32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let half = (size as f32 - 1.0) * 0.5;
    let outer_r = 15.2_f32;
    let ring_inner_r = 13.5_f32;
    let sun_r = 10.6_f32;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - half;
            let dy = y as f32 - half;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * size + x) * 4) as usize;

            if dist > outer_r + 0.8 {
                continue;
            }

            let alpha_edge = ((outer_r + 0.8 - dist) / 1.2).clamp(0.0, 1.0);
            let t_y = (y as f32 / (size - 1) as f32).clamp(0.0, 1.0);
            let t_x = (x as f32 / (size - 1) as f32).clamp(0.0, 1.0);

            let sky_color = lerp_color(
                Color32::from_rgb(0x18, 0x11, 0x36),
                Color32::from_rgb(0x0B, 0x0C, 0x1A),
                t_y,
            );
            let rim_a = lerp_color(ACCENT_AMBER, ACCENT_PINK, t_y);
            let rim_color = lerp_color(rim_a, ACCENT_CYAN, t_x * 0.72);
            let rim_blend = ((dist - (ring_inner_r - 0.6)) / 1.2).clamp(0.0, 1.0);
            let mut color = lerp_color(sky_color, rim_color, rim_blend);

            // Subtle sunset aura + central synthwave sunset disk with horizontal scanline cuts
            let sun_dy = dy + 1.0;
            let sun_dist = (dx * dx + sun_dy * sun_dy).sqrt();
            if dist < ring_inner_r {
                if sun_dist > sun_r && sun_dist < sun_r + 3.5 {
                    let glow = (1.0 - (sun_dist - sun_r) / 3.5).clamp(0.0, 1.0);
                    color = lerp_color(color, ACCENT_PINK, glow * glow * 0.32);
                } else if sun_dist <= sun_r {
                    let sun_v = ((sun_dy + sun_r) / (2.0 * sun_r)).clamp(0.0, 1.0);
                    let is_cut = (y == 19) || (y == 22) || (y == 24);
                    if !is_cut {
                        let sun_col = if sun_v < 0.45 {
                            lerp_color(
                                Color32::from_rgb(0xFF, 0xD6, 0x5C),
                                ACCENT_AMBER,
                                sun_v / 0.45,
                            )
                        } else if sun_v < 0.78 {
                            lerp_color(ACCENT_AMBER, ACCENT_PINK, (sun_v - 0.45) / 0.33)
                        } else {
                            lerp_color(ACCENT_PINK, ACCENT_MAGENTA, (sun_v - 0.78) / 0.22)
                        };
                        let sun_aa = ((sun_r - sun_dist) / 1.1).clamp(0.0, 1.0);
                        color = lerp_color(color, sun_col, sun_aa);
                    }
                }
            }

            // Neon cyan horizon line & subtle water shimmer below the sun
            if dist < ring_inner_r - 0.8 {
                if y == 25 {
                    color = lerp_color(color, ACCENT_CYAN, 0.88);
                } else if y == 27 && dx.abs() < 6.5 {
                    color = lerp_color(color, ACCENT_CYAN, 0.42);
                }
            }

            rgba[idx] = color.r();
            rgba[idx + 1] = color.g();
            rgba[idx + 2] = color.b();
            rgba[idx + 3] = (alpha_edge * 255.0).round() as u8;
        }
    }

    egui::IconData { rgba, width: size, height: size }
}
