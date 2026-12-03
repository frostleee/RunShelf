use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, TextStyle,
};

pub const PAGE: f32 = 25.0;
pub const SECTION: f32 = 17.0;
pub const STATUS: f32 = 17.0;
pub const BODY: f32 = 15.0;
pub const CARD_PADDING: i8 = 16;
pub const GAP: f32 = 12.0;

pub const INK: Color32 = Color32::from_rgb(32, 48, 71);
pub const MUTED: Color32 = Color32::from_rgb(95, 111, 133);
pub const BORDER: Color32 = Color32::from_rgb(220, 227, 237);
pub const ACCENT: Color32 = Color32::from_rgb(53, 91, 232);
pub const SELECTED: Color32 = Color32::from_rgb(237, 242, 255);
pub const CANVAS: Color32 = Color32::from_rgb(247, 249, 252);
pub const GREEN: Color32 = Color32::from_rgb(23, 116, 86);
pub const GREEN_BG: Color32 = Color32::from_rgb(237, 248, 241);
pub const AMBER: Color32 = Color32::from_rgb(142, 91, 13);
pub const AMBER_BG: Color32 = Color32::from_rgb(255, 248, 232);
pub const RED: Color32 = Color32::from_rgb(175, 48, 58);
pub const RED_BG: Color32 = Color32::from_rgb(255, 242, 243);

pub fn install(ctx: &egui::Context) {
    let mut style = egui::Style {
        visuals: egui::Visuals::light(),
        ..Default::default()
    };
    style.visuals.override_text_color = Some(INK);
    style.visuals.panel_fill = Color32::TRANSPARENT;
    style.visuals.window_fill = Color32::WHITE;
    style.visuals.extreme_bg_color = Color32::WHITE;
    style.visuals.faint_bg_color = CANVAS;
    style.visuals.selection.bg_fill = SELECTED;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.inactive.bg_fill = Color32::WHITE;
    style.visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.hovered.bg_fill = SELECTED;
    style.visuals.widgets.hovered.weak_bg_fill = SELECTED;
    style.visuals.widgets.hovered.bg_stroke =
        Stroke::new(1.0_f32, Color32::from_rgb(170, 190, 245));
    style.visuals.widgets.active.bg_fill = SELECTED;
    style.visuals.widgets.active.weak_bg_fill = SELECTED;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, ACCENT);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widget.corner_radius = CornerRadius::same(12);
        widget.fg_stroke = Stroke::new(1.0_f32, INK);
    }
    style.visuals.widgets.open = style.visuals.widgets.hovered;
    style.visuals.widgets.open.bg_fill = SELECTED;
    style.visuals.widgets.open.weak_bg_fill = SELECTED;
    style.visuals.widgets.open.bg_stroke = Stroke::new(1.5_f32, ACCENT);
    style.visuals.widgets.noninteractive.bg_fill = CANVAS;
    style.visuals.widgets.noninteractive.weak_bg_fill = CANVAS;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, MUTED);
    style.visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.text_edit_bg_color = Some(Color32::from_rgba_unmultiplied(255, 255, 255, 235));
    style.visuals.code_bg_color = CANVAS;
    style.visuals.window_corner_radius = CornerRadius::same(22);
    style.visuals.window_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(240));
    style.visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 12],
        blur: 38,
        spread: 1,
        color: Color32::from_rgba_unmultiplied(26, 42, 74, 38),
    };
    style.visuals.menu_corner_radius = CornerRadius::same(14);
    style.visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(26, 42, 74, 30),
    };
    style.visuals.text_cursor.stroke = Stroke::new(1.5_f32, ACCENT);
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.warn_fg_color = AMBER;
    style.visuals.error_fg_color = RED;
    style.visuals.slider_trailing_fill = true;
    style.visuals.handle_shape = egui::style::HandleShape::Circle;
    style.visuals.disabled_alpha = 0.5;
    style.visuals.indent_has_left_vline = false;
    style.visuals.collapsing_header_frame = false;
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(10);
    style.spacing.slider_rail_height = 6.0;
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 8.0);
    style.spacing.interact_size = egui::vec2(36.0, 36.0);
    style.spacing.text_edit_width = 300.0;
    style.spacing.combo_width = 240.0;
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.spacing.scroll.bar_width = 7.0;
    style.spacing.scroll.foreground_color = true;
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(PAGE, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(BODY, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(15.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );
    // Native integrations may discover the system theme only after App::new.
    // set_style alone changes the active slot and leaves the other slot default.
    let style = std::sync::Arc::new(style);
    ctx.set_style_of(egui::Theme::Light, style.clone());
    ctx.set_style_of(egui::Theme::Dark, style);
    ctx.set_theme(egui::Theme::Light);
}

pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(14)
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(6),
        })
        .inner_margin(CARD_PADDING)
}

pub fn tinted(fill: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, fill))
        .corner_radius(12)
        .inner_margin(CARD_PADDING)
}

pub fn panel(fill: Color32, margin: Margin) -> egui::Frame {
    egui::Frame::new().fill(fill).inner_margin(margin)
}

pub fn primary(ui: &mut egui::Ui, label: &str, width: f32, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(ACCENT)
            .corner_radius(23)
            .stroke(Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(255, 255, 255, 80),
            ))
            .min_size(egui::vec2(width, 40.0)),
    );
    focus(ui, &response, 23.0);
    response
}

pub fn secondary(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(secondary_button(label))
}

pub fn secondary_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(INK))
        .fill(Color32::from_white_alpha(225))
        .corner_radius(22)
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn quiet(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let response = ui.add(
        egui::Button::new(RichText::new(label).color(MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(14)
            .min_size(egui::vec2(0.0, 36.0)),
    );
    focus(ui, &response, 18.0);
    response
}

pub fn danger(ui: &mut egui::Ui, label: &str, width: f32, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(RED).strong())
            .fill(RED_BG)
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(240, 198, 203)))
            .corner_radius(22)
            .min_size(egui::vec2(width, 40.0)),
    );
    focus(ui, &response, 22.0);
    response
}

pub fn icon(ui: &mut egui::Ui, label: &str, tooltip: &str) -> egui::Response {
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(8.0, 6.0);
            ui.add_sized(
                [36.0, 36.0],
                secondary_button(label).min_size(egui::vec2(36.0, 36.0)),
            )
        })
        .inner
        .on_hover_text(tooltip);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    response
}

pub fn disclosure(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    title: &str,
    default_open: bool,
    content: impl FnOnce(&mut egui::Ui),
) -> bool {
    let response = egui::CollapsingHeader::new(RichText::new(title).color(INK).size(15.0))
        .id_salt(id)
        .default_open(default_open)
        .show_background(true)
        .show(ui, |ui| {
            ui.add_space(8.0);
            content(ui);
        });
    focus(ui, &response.header_response, 12.0);
    response.fully_open()
}

pub fn focus(ui: &egui::Ui, response: &egui::Response, radius: f32) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            radius,
            Stroke::new(2.0_f32, ACCENT),
            egui::StrokeKind::Outside,
        );
    }
}

pub fn menu(ui: &mut egui::Ui, label: &str, force_open: bool, content: impl FnOnce(&mut egui::Ui)) {
    let response = secondary(ui, label);
    let mut popup = egui::Popup::menu(&response);
    if force_open {
        popup = popup.open(true);
    }
    popup.show(|ui| {
        ui.set_min_width(210.0);
        content(ui);
    });
}

pub fn compact_menu(
    ui: &mut egui::Ui,
    force_open: bool,
    content: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size.y = 34.0;
            ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
            ui.add(
                egui::Button::new(RichText::new("Действия").size(14.0))
                    .right_text("   ")
                    .corner_radius(10)
                    .min_size(egui::vec2(108.0, 34.0)),
            )
        })
        .inner;
    let chevron = egui::pos2(response.rect.right() - 15.0, response.rect.center().y);
    ui.painter().add(egui::Shape::line(
        vec![
            chevron + egui::vec2(-4.0, -2.0),
            chevron + egui::vec2(0.0, 2.0),
            chevron + egui::vec2(4.0, -2.0),
        ],
        Stroke::new(1.3_f32, MUTED),
    ));
    focus(ui, &response, 10.0);
    let width = 210.0_f32.min((ui.ctx().content_rect().width() - 28.0).max(120.0));
    let mut popup = egui::Popup::menu(&response)
        .id(response.id.with("compact-menu"))
        .width(width)
        .gap(4.0)
        .frame(
            egui::Frame::popup(ui.style())
                .corner_radius(10)
                .inner_margin(6),
        );
    if force_open {
        popup = popup.open(true);
    }
    popup.show(|ui| {
        ui.spacing_mut().interact_size.y = 32.0;
        ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        content(ui);
    });
    response
}

pub fn menu_item(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(14.0))
            .corner_radius(6)
            .frame_when_inactive(false)
            .truncate()
            .min_size(egui::vec2(ui.available_width(), 32.0)),
    );
    focus(ui, &response, 6.0);
    if response.clicked() {
        ui.close();
    }
    response.on_hover_text(label)
}

pub fn modal(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    subtitle: &str,
    width: f32,
    content: impl FnOnce(&mut egui::Ui),
) -> bool {
    let bounds = ctx.content_rect();
    let outer = if bounds.width() < 700.0 { 14.0 } else { 24.0 };
    let width = width.min(bounds.width() - 2.0 * outer).max(240.0);
    let inset = if bounds.width() < 700.0 { 14 } else { 18 };
    let max_height = (bounds.height() - 2.0 * outer - 64.0 - 36.0).max(80.0);
    let mut close = false;
    let response = egui::Modal::new(egui::Id::new(id))
        .backdrop_color(Color32::from_rgba_unmultiplied(24, 38, 64, 80))
        .frame(
            egui::Frame::new()
                .fill(Color32::WHITE)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(20)
                .shadow(ctx.style().visuals.window_shadow),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_height(bounds.height() - 2.0 * outer);
            ui.spacing_mut().item_spacing.y = 0.0;
            // One shell owns the radius. Header and body have no separate surfaces.
            panel(
                Color32::TRANSPARENT,
                Margin {
                    left: inset,
                    right: inset,
                    top: 14,
                    bottom: 10,
                },
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.spacing_mut().interact_size.y = 36.0;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((width - 2.0 * inset as f32 - 48.0).max(100.0));
                        ui.add(
                            egui::Label::new(RichText::new(title).size(SECTION).strong()).wrap(),
                        );
                        if !subtitle.is_empty() {
                            ui.add(
                                egui::Label::new(RichText::new(subtitle).size(12.0).color(MUTED))
                                    .wrap(),
                            );
                        }
                    });
                    let response = icon(ui, "×", "Закрыть окно · Esc");
                    focus(ui, &response, 18.0);
                    if response.clicked() {
                        close = true;
                    }
                });
            });
            ui.separator();
            panel(
                Color32::TRANSPARENT,
                Margin {
                    left: inset,
                    right: inset,
                    top: 12,
                    bottom: 16,
                },
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                egui::ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(max_height)
                    .auto_shrink([false, true])
                    .show(ui, content);
            });
        });
    close || response.should_close()
}

pub fn ensure(ctx: &egui::Context) {
    if ctx.theme() != egui::Theme::Light
        || ctx.style().visuals.window_corner_radius != CornerRadius::same(22)
        || ctx.style().visuals.widgets.inactive.bg_fill != Color32::WHITE
    {
        install(ctx);
    }
}

pub fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(13.0).color(MUTED));
}

pub fn pill(ui: &mut egui::Ui, text: &str, color: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0).color(color));
        });
}

pub fn glass_panel(margin: Margin) -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(250, 252, 255, 194))
        .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(225)))
        .shadow(egui::epaint::Shadow {
            offset: [0, 4],
            blur: 22,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(40, 65, 110, 12),
        })
        .inner_margin(margin)
}

pub fn background(ctx: &egui::Context) {
    let rect = ctx.content_rect();
    let mut mesh = egui::Mesh::default();
    let colors = [
        Color32::from_rgb(227, 239, 254),
        Color32::from_rgb(244, 235, 252),
        Color32::from_rgb(236, 245, 249),
        Color32::from_rgb(233, 237, 254),
    ];
    for (pos, color) in [
        rect.left_top(),
        rect.right_top(),
        rect.left_bottom(),
        rect.right_bottom(),
    ]
    .into_iter()
    .zip(colors)
    {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color,
        });
    }
    mesh.indices.extend([0, 1, 2, 2, 1, 3]);
    ctx.layer_painter(egui::LayerId::background())
        .add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_actions_support_keyboard_escape_and_close_after_action() {
        fn frame(
            ctx: &egui::Context,
            key: Option<egui::Key>,
            activated: &mut bool,
        ) -> (egui::Id, Option<egui::Id>) {
            let mut ids = (egui::Id::NULL, None);
            let events = key
                .into_iter()
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                })
                .collect();
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ids.0 = compact_menu(ui, false, |ui| {
                            let item = menu_item(ui, "Среда выполнения", true);
                            ids.1 = Some(item.id);
                            *activated |= item.clicked();
                        })
                        .id;
                    });
                },
            );
            ids
        }
        let ctx = egui::Context::default();
        install(&ctx);
        let mut activated = false;
        let (trigger, _) = frame(&ctx, None, &mut activated);
        ctx.memory_mut(|m| m.request_focus(trigger));
        let (_, item) = frame(&ctx, Some(egui::Key::Enter), &mut activated);
        assert!(egui::Popup::is_any_open(&ctx));
        assert!(item.is_some());
        frame(&ctx, Some(egui::Key::Escape), &mut activated);
        assert!(!egui::Popup::is_any_open(&ctx));
        ctx.memory_mut(|m| m.request_focus(trigger));
        let (_, item) = frame(&ctx, Some(egui::Key::Enter), &mut activated);
        ctx.memory_mut(|m| m.request_focus(item.unwrap()));
        frame(&ctx, Some(egui::Key::Enter), &mut activated);
        assert!(activated);
        assert!(!egui::Popup::is_any_open(&ctx));
    }

    #[test]
    fn system_theme_discovery_cannot_restore_default_widgets() {
        let ctx = egui::Context::default();
        install(&ctx);
        for system in [egui::Theme::Light, egui::Theme::Dark] {
            let _ = ctx.run(
                egui::RawInput {
                    system_theme: Some(system),
                    ..Default::default()
                },
                |ctx| {
                    ensure(ctx);
                    assert_eq!(ctx.theme(), egui::Theme::Light);
                    for slot in [egui::Theme::Light, egui::Theme::Dark] {
                        let style = ctx.style_of(slot);
                        assert_eq!(style.visuals.widgets.inactive.weak_bg_fill, Color32::WHITE);
                        assert_eq!(style.visuals.widgets.open.bg_fill, SELECTED);
                        assert_eq!(style.visuals.window_corner_radius, CornerRadius::same(22));
                        assert_eq!(style.visuals.menu_corner_radius, CornerRadius::same(14));
                    }
                },
            );
        }
    }
}
