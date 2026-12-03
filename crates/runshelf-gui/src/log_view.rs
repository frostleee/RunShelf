use crate::theme as t;
use eframe::egui::{self, RichText};
use std::sync::Arc;

pub const DISPLAY_LIMIT: usize = 256 * 1024;

#[derive(Default)]
pub struct LogBuffer {
    text: String,
    pub lines: usize,
    line_breaks: usize,
    revision: u64,
    pub truncated: bool,
}

impl LogBuffer {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision + 1,
            ..Default::default()
        };
    }
    pub fn append(&mut self, text: &str) {
        self.line_breaks += text.bytes().filter(|byte| *byte == b'\n').count();
        self.text.push_str(text);
        if self.text.len() > DISPLAY_LIMIT {
            let mut cut = self.text.len() - DISPLAY_LIMIT;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.line_breaks -= self.text[..cut]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count();
            self.text.drain(..cut);
            self.truncated = true;
        }
        self.lines =
            self.line_breaks + usize::from(!self.text.is_empty() && !self.text.ends_with('\n'));
        self.revision += 1;
    }
    pub fn replace(&mut self, text: &str, truncated: bool) {
        self.clear();
        self.append(text);
        self.truncated |= truncated;
    }
}

struct LayoutCache {
    revision: u64,
    width: f32,
    wrap: bool,
    pixels_per_point: f32,
    galley: Arc<egui::Galley>,
}

pub struct LogViewer {
    pub wrap: bool,
    pub follow: bool,
    jump_to_end: bool,
    cache: Option<LayoutCache>,
    #[cfg(test)]
    pub metrics: Option<(egui::Rect, egui::Vec2, egui::Vec2)>,
    #[cfg(test)]
    controls: std::collections::BTreeMap<&'static str, egui::Rect>,
}

impl Default for LogViewer {
    fn default() -> Self {
        Self {
            wrap: false,
            follow: true,
            jump_to_end: true,
            cache: None,
            #[cfg(test)]
            metrics: None,
            #[cfg(test)]
            controls: Default::default(),
        }
    }
}

impl LogViewer {
    pub fn reset(&mut self) {
        self.follow = true;
        self.jump_to_end = true;
    }

    /// Returns true only for the existing "open log file" action. I/O stays in the worker.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        buffer: &LogBuffer,
        active: bool,
        file_available: bool,
    ) -> bool {
        let mut open_file = false;
        t::card().inner_margin(14).corner_radius(12).show(ui, |ui| {
            let content_top = ui.cursor().top();
            ui.spacing_mut().interact_size.y = 24.0;
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Лог выполнения").size(t::SECTION).strong());
                t::hint(
                    ui,
                    format!(
                        "{} строк · {}",
                        buffer.lines,
                        if active {
                            "выполняется"
                        } else {
                            "завершён"
                        }
                    ),
                );
            });
            ui.scope(|ui| {
                ui.spacing_mut().interact_size.y = 32.0;
                ui.spacing_mut().button_padding = egui::vec2(9.0, 5.0);
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                ui.horizontal_wrapped(|ui| {
                    let copy = ui.add_enabled(
                        !buffer.is_empty(),
                        egui::Button::new("Копировать").corner_radius(8),
                    );
                    #[cfg(test)]
                    {
                        self.controls.insert("copy", copy.rect);
                    }
                    if copy.clicked() {
                        ui.ctx().copy_text(buffer.text().to_owned());
                    }
                    if ui
                        .add_enabled(
                            file_available,
                            egui::Button::new("Открыть файл").corner_radius(8),
                        )
                        .clicked()
                    {
                        open_file = true;
                    }
                    let wrap = ui.selectable_label(self.wrap, "Перенос строк");
                    #[cfg(test)]
                    {
                        self.controls.insert("wrap", wrap.rect);
                    }
                    if wrap.clicked() {
                        self.wrap = !self.wrap;
                    }
                    if ui
                        .selectable_label(self.follow, "Автопрокрутка")
                        .on_hover_text(
                            "При прокрутке вверх приостанавливается. «В конец» включает снова.",
                        )
                        .clicked()
                    {
                        self.follow = !self.follow;
                        self.jump_to_end = self.follow;
                    }
                    let end = ui.button("В конец");
                    #[cfg(test)]
                    {
                        self.controls.insert("end", end.rect);
                    }
                    if end.clicked() {
                        self.follow = true;
                        self.jump_to_end = true;
                    }
                });
            });
            // Leave room for the real, possibly wrapped toolbar inside the outer
            // content viewport. At high zoom a smaller body keeps every control
            // reachable alongside the sticky primary action.
            let chrome_height = ui.cursor().top() - content_top + 48.0;
            let preferred_height = if active {
                // Stable height as messages arrive during execution.
                (ui.ctx().content_rect().height() * 0.30).clamp(100.0, 260.0)
            } else {
                (buffer.lines.min(16) as f32 * 15.0).clamp(100.0, 240.0)
            };
            let height =
                preferred_height.min((ui.clip_rect().height() - chrome_height - 12.0).max(64.0));
            egui::Frame::new()
                .fill(t::CANVAS)
                .stroke(egui::Stroke::new(1.0_f32, t::BORDER))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    let mut scroll = egui::ScrollArea::new([!self.wrap, true])
                        .id_salt("log-viewport")
                        .auto_shrink([false, false])
                        .min_scrolled_height(height)
                        .max_height(height)
                        .animated(false)
                        .stick_to_bottom(self.follow)
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        );
                    if self.jump_to_end {
                        scroll = scroll.vertical_scroll_offset(
                            self.cache
                                .as_ref()
                                .map_or(0.0, |cache| cache.galley.size().y),
                        );
                    }
                    let output = scroll.show(ui, |ui| {
                        let width = if self.wrap {
                            ui.available_width()
                        } else {
                            f32::INFINITY
                        };
                        let ppp = ui.ctx().pixels_per_point();
                        if !self.cache.as_ref().is_some_and(|c| {
                            c.revision == buffer.revision
                                && c.width == width
                                && c.wrap == self.wrap
                                && c.pixels_per_point == ppp
                        }) {
                            let galley = ui.fonts_mut(|fonts| {
                                fonts.layout(
                                    buffer.text().to_owned(),
                                    egui::FontId::monospace(13.0),
                                    t::INK,
                                    width,
                                )
                            });
                            self.cache = Some(LayoutCache {
                                revision: buffer.revision,
                                width,
                                wrap: self.wrap,
                                pixels_per_point: ppp,
                                galley,
                            });
                        }
                        if buffer.is_empty() {
                            t::hint(ui, "Здесь появятся сообщения инструмента…");
                        } else {
                            ui.add(
                                egui::Label::new(self.cache.as_ref().unwrap().galley.clone())
                                    .selectable(true),
                            );
                        }
                    });
                    let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
                    if output.state.offset.y + 2.0 < max_offset {
                        self.follow = false;
                    }
                    self.jump_to_end = false;
                    #[cfg(test)]
                    {
                        self.metrics =
                            Some((output.inner_rect, output.state.offset, output.content_size));
                    }
                });
            if buffer.truncated {
                t::hint(
                    ui,
                    "Показан конец лога (до 256 КБ). Полная запись — в файле.",
                );
            } else if !self.follow && active {
                t::hint(
                    ui,
                    "Автопрокрутка на паузе · новые сообщения не меняют вашу позицию",
                );
            }
        });
        open_file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        ctx: egui::Context,
        viewer: LogViewer,
        buffer: LogBuffer,
        time: f64,
    }
    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            t::install(&ctx);
            let mut buffer = LogBuffer::default();
            for i in 0..180 {
                buffer.append(&format!(
                    "Строка {i:03}: {}\n",
                    "demo synthetic details ".repeat(8)
                ));
            }
            Self {
                ctx,
                viewer: LogViewer::default(),
                buffer,
                time: 0.0,
            }
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 0.1;
            self.ctx.run(
                egui::RawInput {
                    time: Some(self.time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        self.viewer.show(ui, &self.buffer, true, true);
                    });
                },
            )
        }
        fn warm(&mut self) {
            for _ in 0..5 {
                self.frame(vec![]);
            }
        }
        fn click(&mut self, name: &'static str) -> egui::FullOutput {
            let pos = self.viewer.controls[name].center();
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }])
        }
    }

    #[test]
    fn manual_scroll_pauses_follow_until_explicit_end_and_new_chunks_preserve_position() {
        let mut h = Harness::new();
        h.warm();
        let (rect, bottom, size) = h.viewer.metrics.unwrap();
        assert!(bottom.y >= size.y - rect.height() - 2.0);
        assert!(h.viewer.follow);
        h.frame(vec![
            egui::Event::PointerMoved(rect.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 220.0),
                modifiers: Default::default(),
            },
        ]);
        h.warm();
        let paused = h.viewer.metrics.unwrap().1.y;
        assert!(paused < bottom.y - 100.0);
        assert!(!h.viewer.follow);
        h.buffer.append("Новый chunk после ручной прокрутки\n");
        h.warm();
        assert!((h.viewer.metrics.unwrap().1.y - paused).abs() < 1.0);
        h.click("end");
        h.warm();
        assert!(h.viewer.follow);
        let (rect, offset, size) = h.viewer.metrics.unwrap();
        assert!(offset.y >= size.y - rect.height() - 2.0);
        h.buffer.append("Ещё один chunk\n");
        h.warm();
        let (rect, offset, size) = h.viewer.metrics.unwrap();
        assert!(offset.y >= size.y - rect.height() - 2.0);
    }

    #[test]
    fn wrap_changes_real_scroll_extent_and_copy_uses_displayed_buffer() {
        let mut h = Harness::new();
        h.warm();
        let (rect, _, size) = h.viewer.metrics.unwrap();
        assert!(size.x > rect.width());
        h.click("wrap");
        h.warm();
        assert!(h.viewer.wrap);
        let (rect, _, size) = h.viewer.metrics.unwrap();
        assert!(size.x <= rect.width() + 1.0);
        let output = h.click("copy");
        assert!(
            output
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c,egui::OutputCommand::CopyText(text) if text==h.buffer.text()))
        );
        let cached = h.viewer.cache.as_ref().unwrap().galley.clone();
        h.frame(vec![]);
        assert!(Arc::ptr_eq(
            &cached,
            &h.viewer.cache.as_ref().unwrap().galley
        ));
    }
}
