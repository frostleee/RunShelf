use crate::backend::{Backend, Command, Details, Event, RunInputs, RuntimePaths};
use crate::log_view::{LogBuffer, LogViewer};
use crate::theme as t;
use eframe::egui::{self, Color32, RichText};
use runshelf_core::{FieldKind, ImportedPackage, Runtime, ToolPackage};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Parameters,
    Result,
    History,
}

#[derive(Default, Clone)]
struct ResultView {
    message: String,
    files: Vec<PathBuf>,
    log: Option<PathBuf>,
    previous: bool,
}

pub struct RunShelfApp {
    backend: Backend,
    packages: Vec<ImportedPackage>,
    details: Option<Details>,
    selected: Option<String>,
    search: String,
    tab: Tab,
    values: BTreeMap<String, String>,
    env: BTreeMap<String, String>,
    secrets: BTreeMap<String, String>,
    runtime: RuntimePaths,
    library_root: PathBuf,
    busy: bool,
    notice: String,
    error: Option<String>,
    logs: LogBuffer,
    log_viewer: LogViewer,
    log_path: Option<PathBuf>,
    results: BTreeMap<String, ResultView>,
    history: BTreeMap<String, Vec<String>>,
    import_candidate: Option<(PathBuf, ToolPackage)>,
    add_open: bool,
    settings_open: bool,
    pending: bool,
    activity: String,
    field_errors: BTreeMap<String, String>,
    editing_secrets: std::collections::BTreeSet<String>,
    file_targets: BTreeMap<String, egui::Rect>,
    demo_mode: bool,
    library_open: bool,
    demo_scenario: String,
    scale_draft: f32,
    scale_dragging: bool,
    requested_zoom: Option<f32>,
    #[cfg(test)]
    scale_slider_rect: Option<egui::Rect>,
    #[cfg(test)]
    scale_slider_id: Option<egui::Id>,
    #[cfg(test)]
    scale_presets: BTreeMap<String, egui::Rect>,
}

impl RunShelfApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        t::install(&cc.egui_ctx);
        Self::with_backend(Backend::spawn())
    }

    fn with_backend(backend: Backend) -> Self {
        Self {
            backend,
            packages: vec![],
            details: None,
            selected: None,
            search: String::new(),
            tab: Tab::Parameters,
            values: BTreeMap::new(),
            env: BTreeMap::new(),
            secrets: BTreeMap::new(),
            runtime: RuntimePaths::default(),
            library_root: PathBuf::new(),
            busy: false,
            notice: "Загрузка библиотеки…".into(),
            error: None,
            logs: LogBuffer::default(),
            log_viewer: LogViewer::default(),
            log_path: None,
            results: BTreeMap::new(),
            history: BTreeMap::new(),
            import_candidate: None,
            add_open: false,
            settings_open: false,
            pending: false,
            activity: String::new(),
            field_errors: BTreeMap::new(),
            editing_secrets: Default::default(),
            file_targets: BTreeMap::new(),
            demo_mode: false,
            library_open: false,
            demo_scenario: String::new(),
            scale_draft: 1.0,
            scale_dragging: false,
            requested_zoom: None,
            #[cfg(test)]
            scale_slider_rect: None,
            #[cfg(test)]
            scale_slider_id: None,
            #[cfg(test)]
            scale_presets: BTreeMap::new(),
        }
    }

    fn send(&mut self, command: Command) {
        if self.demo_mode {
            return;
        }
        if self.backend.tx.send(command).is_err() {
            self.error =
                Some("Рабочий поток приложения остановлен. Перезапустите RunShelf.".into());
        }
    }

    fn poll(&mut self) {
        for _ in 0..128 {
            let Ok(event) = self.backend.rx.try_recv() else {
                break;
            };
            match event {
                Event::Library {
                    packages,
                    root,
                    runtimes,
                } => {
                    self.packages = packages;
                    self.library_root = root;
                    if self.runtime.node.is_empty() {
                        self.runtime.node = runtimes.node;
                    }
                    if self.runtime.python.is_empty() {
                        self.runtime.python = runtimes.python;
                    }
                    if self.runtime.npm_cli.is_empty() {
                        self.runtime.npm_cli = runtimes.npm_cli;
                    }
                    self.notice = format!("Инструментов: {}", self.packages.len());
                    if self.selected.is_none()
                        && let Some(first) = self.packages.first()
                    {
                        self.select(first.package.id.clone());
                    }
                }
                Event::Details(details) => {
                    if self.selected.as_deref() != Some(&details.imported.package.id) {
                        continue;
                    }
                    if self.details.as_ref().map(|d| &d.imported.package.id)
                        != Some(&details.imported.package.id)
                    {
                        self.values = details
                            .imported
                            .package
                            .fields
                            .iter()
                            .map(|f| {
                                let v = details.settings.values.get(&f.name).or(f.default.as_ref());
                                (f.name.clone(), v.map(value_text).unwrap_or_default())
                            })
                            .collect();
                        self.env = details
                            .imported
                            .package
                            .env_fields
                            .iter()
                            .filter(|f| !f.secret)
                            .map(|f| {
                                (
                                    f.name.clone(),
                                    details
                                        .settings
                                        .env_values
                                        .get(&f.name)
                                        .cloned()
                                        .or(f.default.clone())
                                        .unwrap_or_default(),
                                )
                            })
                            .collect();
                        self.secrets.clear();
                    }
                    self.details = Some(details);
                }
                Event::Notice(message) => {
                    self.notice = message;
                    self.error = None;
                }
                Event::Error(message) => {
                    if (self.pending || self.busy)
                        && let Some(id) = &self.selected
                        && let Some(result) = self.results.get_mut(id)
                    {
                        result.previous = true;
                    }
                    self.error = Some(message);
                    self.pending = false;
                }
                Event::Busy(busy) => {
                    self.busy = busy;
                    self.pending = false;
                    if !busy {
                        self.activity.clear();
                    }
                }
                Event::Log(text) => self.logs.append(&text),
                Event::SavedLog {
                    id,
                    path,
                    text,
                    truncated,
                } => {
                    if self.selected.as_ref() == Some(&id)
                        && !self.working()
                        && self.results.get(&id).and_then(|r| r.log.as_ref()) == Some(&path)
                    {
                        self.logs.replace(&text, truncated);
                        self.log_path = Some(path);
                    }
                }
                Event::Ready(id) => {
                    if let Some(d) = &mut self.details
                        && d.imported.package.id == id
                    {
                        d.ready = true;
                    }
                    self.notice = "Компоненты подготовлены. Можно запускать инструмент.".into();
                }
                Event::Finished {
                    id,
                    message,
                    files,
                    log,
                    reveal,
                } => {
                    if self.selected.as_ref() == Some(&id) && (reveal || !self.working()) {
                        self.log_path = Some(log.clone());
                    }
                    self.results.insert(
                        id.clone(),
                        ResultView {
                            message,
                            files,
                            log: Some(log),
                            previous: !reveal,
                        },
                    );
                    if reveal && self.selected.as_ref() == Some(&id) {
                        self.tab = Tab::Result;
                    }
                }
                Event::ImportCandidate { path, package } => {
                    self.import_candidate = Some((path, package));
                    self.add_open = false;
                }
                Event::Imported(id) => self.select(id),
                Event::FilePicked { field, path } => {
                    self.values
                        .insert(field, path.to_string_lossy().into_owned());
                }
                Event::RuntimePicked { kind, path } => {
                    let path = path.to_string_lossy().into_owned();
                    match kind.as_str() {
                        "node" => self.runtime.node = path,
                        "python" => self.runtime.python = path,
                        _ => self.runtime.npm_cli = path,
                    }
                }
                Event::History { id, entries } => {
                    self.history.insert(id, entries);
                }
            }
        }
    }

    fn select(&mut self, id: String) {
        if self.selected.as_ref() == Some(&id) {
            return;
        }
        self.selected = Some(id.clone());
        self.details = None;
        self.logs.clear();
        self.log_path = None;
        self.log_viewer.reset();
        self.field_errors.clear();
        self.editing_secrets.clear();
        self.secrets.clear();
        self.tab = Tab::Parameters;
        self.send(Command::Select(id));
    }

    pub fn demo(state: &str) -> Self {
        let mut app = Self::with_backend(Backend::snapshot());
        app.demo_mode = true;
        app.demo_scenario = state.into();
        app.notice = "Демонстрационные данные".into();
        if state == "empty" {
            return app;
        }
        let package = ToolPackage {
            schema_version: 1,
            id: "demo-summary".into(),
            name: "Сводка отдела".into(),
            description: "Итоги работы команды из таблицы — без ручных расчётов.".into(),
            runtime: Runtime::Python,
            entry: "main.py".into(),
            fields: vec![
                runshelf_core::FormField {
                    name: "input".into(),
                    label: "Таблица команды".into(),
                    description: "Выберите CSV или перетащите файл в это поле.".into(),
                    kind: FieldKind::File,
                    required: true,
                    default: None,
                    options: vec![],
                },
                runshelf_core::FormField {
                    name: "period".into(),
                    label: "Период".into(),
                    description: String::new(),
                    kind: FieldKind::Select,
                    required: false,
                    default: Some(Value::from("Последние 7 дней")),
                    options: vec!["Последние 7 дней".into(), "Последние 30 дней".into()],
                },
            ],
            env_fields: vec![runshelf_core::EnvField {
                name: "DEMO_TOKEN".into(),
                label: "Токен сервиса".into(),
                description: String::new(),
                secret: true,
                default: None,
            }],
            dependencies: Default::default(),
        };
        let imported = ImportedPackage {
            package: package.clone(),
            path: "/demo/packages/summary".into(),
        };
        let mut settings = runshelf_core::PackageSettings::default();
        settings.secret_refs.insert(
            "DEMO_TOKEN".into(),
            "runshelf:demo-summary:DEMO_TOKEN".into(),
        );
        app.packages.push(imported.clone());
        for (id, name, description) in [
            ("links", "Проверка ссылок", "Найдите неработающие ссылки"),
            (
                "tables",
                "Объединить таблицы",
                "Соберите несколько таблиц в одну",
            ),
        ] {
            let mut p = package.clone();
            p.id = id.into();
            p.name = name.into();
            p.description = description.into();
            p.runtime = Runtime::Node;
            app.packages.push(ImportedPackage {
                package: p,
                path: "/demo/packages".into(),
            });
        }
        app.selected = Some(package.id.clone());
        app.runtime = RuntimePaths {
            node: "/demo/bin/node".into(),
            python: "/demo/bin/python3".into(),
            npm_cli: "/demo/lib/npm/npm-cli.js".into(),
        };
        app.library_root = "/demo/RunShelf".into();
        app.values.insert("input".into(), "team-demo.csv".into());
        app.values
            .insert("period".into(), "Последние 7 дней".into());
        app.details = Some(Details {
            imported,
            settings,
            ready: state != "prepare",
        });
        if state == "busy" {
            app.busy = true;
            app.activity = "Выполняем «Сводку отдела»".into();
            app.logs
                .append("Читаем таблицу команды…\nПроверено 42 строки.\nСобираем сводку…");
        }
        if matches!(
            state,
            "result" | "result-log" | "compact-result" | "log-long" | "log-narrow"
        ) {
            app.tab = Tab::Result;
            app.results.insert(
                package.id.clone(),
                ResultView {
                    message: "Готово".into(),
                    files: vec![
                        "/demo/runs/demo-summary/итоги-команды.csv".into(),
                        "/demo/runs/demo-summary/сводка.txt".into(),
                    ],
                    log: Some("/demo/runs/demo-summary/run.log".into()),
                    previous: false,
                },
            );
            app.logs
                .append("Обработано 42 строки.\nСводка готова.\nВыход: 0");
            app.log_path = Some("/demo/runs/demo-summary/run.log".into());
        }
        if matches!(state, "log-long" | "log-narrow") {
            app.logs.clear();
            for i in 1..=90 {
                app.logs.append(&format!(
                    "[10:24:{:02}] INFO  Шаг {:02}/90 · Обработана группа demo-team · {} строк\n",
                    i % 60,
                    i,
                    i * 7
                ));
                if i % 12 == 0 {
                    app.logs.append("  Детали: {region: \"demo-north\", source: \"synthetic-fixture\", mode: \"summary\", output: \"/demo/reports/team-summary.csv\", status: \"ok\"}\n");
                }
            }
        }
        if state == "error" {
            app.values.insert("input".into(), String::new());
            app.field_errors
                .insert("input".into(), "Выберите таблицу команды".into());
            app.error = Some("Проверьте отмеченные поля перед запуском.".into());
        }
        if matches!(state, "add" | "add-migration" | "add-zoom" | "add-error") {
            app.add_open = true;
        }
        if matches!(
            state,
            "settings" | "settings-zoom" | "settings-compact" | "settings-storage"
        ) {
            app.settings_open = true;
        }
        if state == "add-error" {
            app.error =
                Some("Не удалось прочитать пакет: выберите ZIP или папку с инструментом.".into());
        }
        if state == "preview" {
            app.import_candidate = Some(("/demo/downloads/team-summary.zip".into(), package));
        }
        if state == "library" {
            app.library_open = true;
        }

        app
    }

    fn working(&self) -> bool {
        self.busy || self.pending
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let compact = ctx.content_rect().width() < 1000.0;
        let width = if compact { 212.0 } else { 238.0 };
        egui::SidePanel::left("library-sidebar")
            .exact_width(width)
            .resizable(false)
            .frame(
                t::glass_panel(egui::Margin::symmetric(16, 24))
                    .corner_radius(22)
                    .outer_margin(8),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("БИБЛИОТЕКА")
                        .size(11.0)
                        .strong()
                        .color(t::MUTED),
                );
                ui.add_space(10.0);
                if ui
                    .add_enabled(
                        !self.working(),
                        t::secondary_button("+ Добавить инструмент")
                            .min_size(egui::vec2(ui.available_width(), 36.0)),
                    )
                    .clicked()
                {
                    self.add_open = true;
                }
                ui.add_space(6.0);
                ui.add_sized(
                    [ui.available_width(), 42.0],
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Поиск инструментов")
                        .margin(egui::vec2(12.0, 11.0)),
                );
                ui.add_space(14.0);
                let query = self.search.to_lowercase();
                let packages: Vec<_> = self
                    .packages
                    .iter()
                    .filter(|p| {
                        format!("{} {}", p.package.name, p.package.description)
                            .to_lowercase()
                            .contains(&query)
                    })
                    .map(|p| {
                        (
                            p.package.id.clone(),
                            p.package.name.clone(),
                            p.package.runtime,
                        )
                    })
                    .collect();
                let space = (ui.available_height() - 94.0).max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt("library-scroll")
                    .max_height(space)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for (id, name, runtime) in packages {
                            let selected = self.selected.as_ref() == Some(&id);
                            let response = egui::Frame::new()
                                .fill(if selected {
                                    Color32::from_white_alpha(230)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .corner_radius(12)
                                .inner_margin(egui::Margin::symmetric(12, 14))
                                .show(ui, |ui| {
                                    ui.set_width((width - 56.0).max(100.0));
                                    let label = ui.add(
                                        egui::Label::new(
                                            RichText::new(&name)
                                                .size(16.0)
                                                .strong()
                                                .color(if selected { t::ACCENT } else { t::INK }),
                                        )
                                        .wrap(),
                                    );
                                    t::hint(ui, runtime_label(runtime));
                                    label
                                });
                            let click = ui
                                .interact(
                                    response.response.rect,
                                    ui.id().with(&id),
                                    egui::Sense::click(),
                                )
                                .labelled_by(response.inner.id);
                            click.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    !self.working(),
                                    selected,
                                    &name,
                                )
                            });
                            if click.has_focus() {
                                ui.painter().rect_stroke(
                                    response.response.rect,
                                    12.0,
                                    egui::Stroke::new(2.0_f32, t::ACCENT),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if click.clicked() && !self.working() {
                                self.select(id);
                            }
                            if self.working() {
                                click.on_hover_text("Дождитесь завершения текущего задания");
                            }
                            ui.add_space(5.0);
                        }
                        if self.packages.is_empty() {
                            t::hint(ui, "Здесь появятся добавленные инструменты.");
                        } else if !self.search.is_empty()
                            && !self.packages.iter().any(|p| {
                                format!("{} {}", p.package.name, p.package.description)
                                    .to_lowercase()
                                    .contains(&query)
                            })
                        {
                            t::hint(ui, "Ничего не найдено. Попробуйте другое название.");
                        }
                    });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    if t::quiet(ui, "Настройки приложения").clicked() {
                        self.settings_open = true;
                    }
                    ui.separator();
                });
            });
    }

    fn start_prepare(&mut self, package: &ToolPackage) {
        let missing = match package.runtime {
            Runtime::Node => self.runtime.node.trim().is_empty(),
            Runtime::Python => self.runtime.python.trim().is_empty(),
        };
        if missing {
            self.error = Some(format!(
                "Для этого инструмента нужен {}. Выберите установленный интерпретатор в настройках.",
                runtime_label(package.runtime)
            ));
            self.settings_open = true;
            return;
        }
        self.pending = true;
        self.activity = "Готовим инструмент".into();
        self.error = None;
        self.logs.clear();
        self.log_path = None;
        self.log_viewer.reset();

        self.send(Command::Prepare {
            id: package.id.clone(),
            runtime: self.runtime.clone(),
        });
    }

    fn start_run(&mut self, package: &ToolPackage) {
        self.field_errors = field_errors(package, &self.values);
        if !self.field_errors.is_empty() {
            self.tab = Tab::Parameters;
            self.error = Some("Проверьте отмеченные поля перед запуском.".into());
            return;
        }
        match collect_values(package, &self.values) {
            Ok(values) => {
                self.pending = true;
                self.activity = "Выполняем инструмент".into();
                self.error = None;
                self.logs.clear();
                self.log_path = None;
                self.log_viewer.reset();

                let secrets = std::mem::take(&mut self.secrets);
                self.send(Command::Run {
                    id: package.id.clone(),
                    inputs: RunInputs {
                        values,
                        env: self.env.clone(),
                        secrets,
                    },
                });
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn action_bar(&mut self, ctx: &egui::Context, details: &Details) {
        let compact = ctx.content_rect().height() < 600.0;
        egui::TopBottomPanel::bottom("primary-action")
            .frame(
                t::glass_panel(egui::Margin::symmetric(24, if compact { 6 } else { 10 }))
                    .corner_radius(20)
                    .outer_margin(egui::Margin::symmetric(16, if compact { 6 } else { 10 })),
            )
            .show(ctx, |ui| {
                if let Some(error) = self.error.clone() {
                    t::tinted(t::RED_BG).inner_margin(12).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(t::RED, &error);
                            if t::quiet(ui, "Скрыть").clicked() {
                                self.error = None;
                            }
                        });
                    });
                    ui.add_space(12.0);
                }
                let working = self.working();
                let available = ui.available_width();
                let title = if working {
                    self.activity.clone()
                } else if details.ready {
                    "Всё готово к запуску".to_owned()
                } else {
                    "Один шаг перед первым запуском".to_owned()
                };
                let subtitle = if working {
                    "Можно остановить задание в любой момент."
                } else if details.ready {
                    "Параметры сохранятся для следующего запуска."
                } else {
                    "Подготовим необходимые компоненты для инструмента."
                };
                let button_width = if compact {
                    210.0_f32.min(available)
                } else if available < 520.0 {
                    available
                } else {
                    210.0
                };
                let action = |this: &mut Self, ui: &mut egui::Ui| {
                    if working {
                        let enabled = this.activity != "Останавливаем задание";
                        if t::danger(ui, "Стоп", button_width, enabled).clicked() {
                            this.activity = "Останавливаем задание".into();
                            this.send(Command::Stop);
                        }
                    } else if details.ready {
                        let response = t::primary(ui, "Запустить инструмент", button_width, true);
                        if this.demo_scenario == "focus" {
                            response.request_focus();
                            t::focus(ui, &response, 23.0);
                        }
                        if response.clicked() {
                            this.start_run(&details.imported.package);
                        }
                    } else if t::primary(ui, "Подготовить компоненты", button_width, true).clicked()
                    {
                        this.start_prepare(&details.imported.package);
                    }
                };
                if compact {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if working {
                                "Выполняется"
                            } else if details.ready {
                                "Готов к запуску"
                            } else {
                                "Нужна подготовка"
                            })
                            .size(14.0)
                            .color(if details.ready && !working {
                                t::GREEN
                            } else {
                                t::INK
                            }),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            action(self, ui)
                        });
                    });
                } else if available >= 520.0 {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((available - button_width - 24.0).max(200.0));
                            ui.label(RichText::new(&title).size(16.0).strong().color(if working {
                                t::INK
                            } else if details.ready {
                                t::GREEN
                            } else {
                                t::INK
                            }));
                            t::hint(ui, subtitle);
                        });
                        action(self, ui);
                    });
                } else {
                    ui.label(RichText::new(&title).strong());
                    t::hint(ui, subtitle);
                    ui.add_space(6.0);
                    action(self, ui);
                }
            });
    }

    fn parameters(&mut self, ui: &mut egui::Ui, details: &Details) {
        let width = ui.available_width();
        if width >= 820.0 {
            let right = 248.0;
            let left = width - right - 24.0;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(left);
                    self.form_card(ui, details);
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.set_width(right);
                    self.info_cards(ui, details);
                });
            });
        } else {
            self.form_card(ui, details);
            ui.add_space(t::GAP);
            t::disclosure(
                ui,
                "tool-info",
                "Об инструменте и готовности",
                self.demo_scenario == "info-actions",
                |ui| self.info_cards(ui, details),
            );
        }
    }

    fn form_card(&mut self, ui: &mut egui::Ui, details: &Details) {
        let package = &details.imported.package;
        t::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("Параметры запуска").size(t::SECTION).strong());
            if ui.ctx().content_rect().height() >= 600.0 {
                t::hint(ui, "Заполните форму. Обязательные поля отмечены *.");
            }
            ui.add_space(5.0);
            ui.add_enabled_ui(!self.working(), |ui| {
                if package.fields.is_empty() {
                    ui.label("Для этого инструмента параметры не нужны.");
                }
                for field in &package.fields {
                    ui.push_id(&field.name, |ui| {
                        let label = ui.label(
                            RichText::new(format!(
                                "{}{}",
                                field.label,
                                if field.required { " *" } else { "" }
                            ))
                            .size(15.0)
                            .strong(),
                        );
                        let width = ui.available_width();
                        let value = self.values.entry(field.name.clone()).or_default();
                        let changed = match field.kind {
                            FieldKind::Boolean => {
                                let mut checked = value == "true";
                                let response = ui.checkbox(&mut checked, &field.label);
                                if response.changed() {
                                    *value = checked.to_string();
                                }
                                response.changed()
                            }
                            FieldKind::Select => {
                                let old = value.clone();
                                if self.demo_scenario == "select" {
                                    egui::Popup::open_id(
                                        ui.ctx(),
                                        ui.make_persistent_id(egui::Id::new("choice"))
                                            .with("popup"),
                                    );
                                }
                                egui::ComboBox::from_id_salt("choice")
                                    .selected_text(if value.is_empty() {
                                        "Выберите значение"
                                    } else {
                                        value.as_str()
                                    })
                                    .width(width)
                                    .show_ui(ui, |ui| {
                                        for option in &field.options {
                                            ui.selectable_value(value, option.clone(), option);
                                        }
                                    })
                                    .response
                                    .labelled_by(label.id);
                                *value != old
                            }
                            FieldKind::File => {
                                let mut changed = false;
                                let mut pick = false;
                                let response = ui.horizontal(|ui| {
                                    let input = ui.add_sized(
                                        [(width - 112.0).max(80.0), 44.0],
                                        egui::TextEdit::singleline(value)
                                            .margin(egui::vec2(12.0, 12.0))
                                            .hint_text("Выберите файл"),
                                    );
                                    changed = input.changed();
                                    input.labelled_by(label.id);
                                    pick = ui
                                        .add_sized([100.0, 36.0], t::secondary_button("Выбрать"))
                                        .clicked();
                                });
                                self.file_targets
                                    .insert(field.name.clone(), response.response.rect);
                                if pick {
                                    self.send(Command::PickFile {
                                        field: field.name.clone(),
                                    });
                                }
                                changed
                            }
                            _ => ui
                                .add_sized(
                                    [width, 44.0],
                                    egui::TextEdit::singleline(value)
                                        .margin(egui::vec2(12.0, 12.0))
                                        .hint_text(if field.kind == FieldKind::Number {
                                            "Введите число"
                                        } else {
                                            "Введите значение"
                                        }),
                                )
                                .labelled_by(label.id)
                                .changed(),
                        };
                        if changed {
                            self.field_errors.remove(&field.name);
                        }
                        if let Some(error) = self.field_errors.get(&field.name) {
                            ui.colored_label(t::RED, error);
                        } else if !field.description.is_empty() {
                            t::hint(ui, &field.description);
                        }
                        ui.add_space(5.0);
                    });
                }
                if !package.env_fields.is_empty() {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    ui.label(RichText::new("Подключения").size(t::SECTION).strong());
                    ui.add_space(4.0);
                }
                for field in &package.env_fields {
                    ui.push_id(format!("env-{}", field.name), |ui| {
                        let label = ui.label(RichText::new(&field.label).size(15.0).strong());
                        let saved = details.settings.secret_refs.contains_key(&field.name);
                        if field.secret && saved && !self.editing_secrets.contains(&field.name) {
                            ui.horizontal_wrapped(|ui| {
                                t::pill(ui, "Сохранён", t::GREEN, t::GREEN_BG);
                                ui.label(RichText::new("••••••••").color(t::MUTED));
                                if t::secondary(ui, "Заменить").clicked() {
                                    self.editing_secrets.insert(field.name.clone());
                                }
                                t::menu(ui, "Ещё", self.demo_scenario == "secret-menu", |ui| {
                                    if t::danger(ui, "Удалить сохранённый секрет", 0.0, true)
                                        .clicked()
                                    {
                                        self.send(Command::DeleteSecret {
                                            id: package.id.clone(),
                                            name: field.name.clone(),
                                        });
                                        ui.close();
                                    }
                                });
                            });
                            t::hint(ui, "Значение защищено хранилищем системы.");
                        } else if field.secret {
                            let value = self.secrets.entry(field.name.clone()).or_default();
                            ui.add_sized(
                                [ui.available_width(), 44.0],
                                egui::TextEdit::singleline(value)
                                    .password(true)
                                    .margin(egui::vec2(12.0, 12.0))
                                    .hint_text("Введите секрет"),
                            )
                            .labelled_by(label.id);
                            let has_new =
                                self.secrets.get(&field.name).is_some_and(|s| !s.is_empty());
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        has_new,
                                        t::secondary_button("Сохранить в системе"),
                                    )
                                    .clicked()
                                    && let Some(value) = self.secrets.remove(&field.name)
                                {
                                    self.editing_secrets.remove(&field.name);
                                    self.send(Command::StoreSecret {
                                        id: package.id.clone(),
                                        name: field.name.clone(),
                                        value,
                                    });
                                }
                                if saved && t::secondary(ui, "Отменить замену").clicked()
                                {
                                    self.editing_secrets.remove(&field.name);
                                    self.secrets.remove(&field.name);
                                }
                            });
                            t::hint(ui, "Без сохранения — только для ближайшего запуска.");
                        } else {
                            ui.add_sized(
                                [ui.available_width(), 44.0],
                                egui::TextEdit::singleline(
                                    self.env.entry(field.name.clone()).or_default(),
                                )
                                .margin(egui::vec2(12.0, 12.0)),
                            )
                            .labelled_by(label.id);
                        }
                        if !field.description.is_empty() {
                            t::hint(ui, &field.description);
                        }
                        ui.add_space(5.0);
                    });
                }
                ui.add_space(4.0);
                if t::secondary(ui, "Сохранить параметры").clicked() {
                    self.field_errors = field_errors(package, &self.values);
                    match collect_values(package, &self.values) {
                        Ok(values) => self.send(Command::Save {
                            id: package.id.clone(),
                            values,
                            env: self.env.clone(),
                        }),
                        Err(error) => self.error = Some(error),
                    }
                }
            });
        });
    }

    fn info_cards(&mut self, ui: &mut egui::Ui, details: &Details) {
        let working = self.working();
        t::tinted(if working {
            t::SELECTED
        } else if details.ready {
            t::GREEN_BG
        } else {
            t::AMBER_BG
        })
        .show(ui, |ui| {
            let (title, color) = if working {
                ("Выполняется задание", t::ACCENT)
            } else if details.ready {
                ("Всё готово", t::GREEN)
            } else {
                ("Нужна подготовка", t::AMBER)
            };
            ui.label(RichText::new(title).size(t::STATUS).strong().color(color));
            ui.add_space(5.0);
            ui.label(if working {
                "Следите за ходом работы в логе. Остановить задание можно кнопкой внизу."
            } else if details.ready {
                "Компоненты установлены. Заполните форму и запустите инструмент."
            } else {
                "Один раз подготовим компоненты. После этого инструмент можно запускать повторно."
            });
        });
        ui.add_space(t::GAP);
        let about = t::card().inner_margin(t::CARD_PADDING).show(ui, |ui| {
            ui.label(RichText::new("Об инструменте").size(t::SECTION).strong());
            t::hint(
                ui,
                format!(
                    "{} · Локальный запуск",
                    runtime_label(details.imported.package.runtime)
                ),
            );
            ui.add_space(6.0);
            t::hint(
                ui,
                "Обычные параметры сохраняются для следующих запусков. Секреты хранятся отдельно.",
            );
            ui.add_space(8.0);
            t::compact_menu(ui, self.demo_scenario == "info-actions", |ui| {
                if details.ready && t::menu_item(ui, "Подготовить заново", !working).clicked()
                {
                    self.start_prepare(&details.imported.package);
                }
                if t::menu_item(ui, "Среда выполнения", !working).clicked() {
                    self.settings_open = true;
                }
            });
        });
        if self.demo_scenario == "info-actions" {
            ui.scroll_to_rect(about.response.rect, Some(egui::Align::BOTTOM));
        }
    }

    fn result(&mut self, ui: &mut egui::Ui, id: &str) {
        if let Some(result) = self.results.get(id).cloned() {
            let success = result.message == "Готово";
            if result.previous {
                t::hint(ui, "Последний сохранённый результат · предыдущий запуск");
                ui.add_space(8.0);
            }
            t::tinted(if success { t::GREEN_BG } else { t::AMBER_BG })
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 24.0;
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(&result.message)
                                .size(t::STATUS)
                                .strong()
                                .color(if success { t::GREEN } else { t::AMBER }),
                        );
                        t::hint(
                            ui,
                            if success {
                                "Инструмент завершил работу"
                            } else {
                                "Подробности — в логе выполнения"
                            },
                        );
                    });
                });
            ui.add_space(14.0);
            t::card().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("Файлы результата").size(t::SECTION).strong());
                if result.files.is_empty() {
                    t::hint(ui, "Этот запуск не создал файлов.");
                }
                for file in &result.files {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(t::CANVAS)
                        .corner_radius(9)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(
                                        file.file_name().unwrap_or_default().to_string_lossy(),
                                    )
                                    .strong(),
                                );
                                if t::secondary(ui, "Открыть").clicked() {
                                    self.send(Command::OpenPath(file.clone()));
                                }
                                if t::quiet(ui, "Копировать путь").clicked() {
                                    ui.ctx().copy_text(file.to_string_lossy().into_owned());
                                }
                            });
                        });
                }
            });
        } else {
            t::card().show(ui,|ui|{ui.label(RichText::new("Здесь будет результат").size(t::SECTION).strong());ui.label("Заполните параметры и запустите инструмент. После выполнения здесь появятся статус и файлы.");});
        }
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let active = self.working();
        let panel = ui.scope(|ui| {
            self.log_viewer
                .show(ui, &self.logs, active, self.log_path.is_some())
        });
        if matches!(self.demo_scenario.as_str(), "log-long" | "log-narrow") {
            ui.scroll_to_rect(panel.response.rect, Some(egui::Align::BOTTOM));
        }
        if panel.inner
            && let Some(path) = self.log_path.clone()
        {
            self.send(Command::OpenPath(path));
        }
    }

    fn history_view(&self, ui: &mut egui::Ui, id: &str) {
        t::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("История запусков").size(t::SECTION).strong());
            ui.add_space(12.0);
            if let Some(entries) = self.history.get(id).filter(|e| !e.is_empty()) {
                for entry in entries {
                    ui.add(egui::Label::new(entry).wrap());
                    ui.add_space(8.0);
                    ui.separator();
                }
            } else {
                ui.label("Пока нет запусков. Первый появится здесь после выполнения инструмента.");
            }
        });
    }

    fn empty(&mut self, ui: &mut egui::Ui) {
        ui.add_space((ui.available_height() * 0.13).min(100.0));
        t::card().inner_margin(t::CARD_PADDING).show(ui, |ui| {
            ui.set_min_width((ui.available_width()).max(0.0));
            t::pill(ui, "БЕЗ ТЕРМИНАЛА", t::ACCENT, t::SELECTED);
            ui.add_space(18.0);
            ui.label(
                RichText::new("Готовые инструменты\nдля вашей команды")
                    .size(t::PAGE)
                    .strong(),
            );
            ui.add_space(12.0);
            ui.label(
                "Получите пакет от агента, добавьте его в библиотеку и заполните простую форму.",
            );
            ui.add_space(14.0);
            if t::primary(
                ui,
                "Добавить первый инструмент",
                250.0_f32.min(ui.available_width()),
                !self.working(),
            )
            .clicked()
            {
                self.add_open = true;
            }
            ui.add_space(14.0);
            ui.separator();
            ui.add_space(12.0);
            for (step, title, copy) in [
                (
                    "01",
                    "Добавьте пакет",
                    "ZIP или папка с готовым инструментом",
                ),
                ("02", "Заполните форму", "Файл, период и нужные подключения"),
                (
                    "03",
                    "Получите результат",
                    "Статус выполнения, лог и готовые файлы",
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(step).size(13.0).color(t::ACCENT));
                    ui.label(RichText::new(title).strong());
                    t::hint(ui, copy);
                });
                ui.add_space(6.0);
            }
            ui.add_space(12.0);
            t::hint(ui, "Пакет также можно перетащить в окно приложения.");
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some((path, package)) = self.import_candidate.clone() {
            let close = t::modal(
                ctx,
                "import-preview",
                "Пакет проверен",
                "Проверьте инструмент перед добавлением",
                520.0,
                |ui| {
                    ui.label(RichText::new(&package.name).size(t::SECTION).strong());
                    ui.label(&package.description);
                    t::hint(
                        ui,
                        format!(
                            "{} · {} полей формы",
                            runtime_label(package.runtime),
                            package.fields.len() + package.env_fields.len()
                        ),
                    );
                    ui.add_space(12.0);
                    t::tinted(t::AMBER_BG).inner_margin(16).show(ui, |ui| {
                    ui.label("Добавляйте только пакеты из доверенных источников. При подготовке и запуске они выполняют код с вашими правами.");
                });
                    ui.add_space(14.0);
                    ui.horizontal_wrapped(|ui| {
                        if t::primary(
                            ui,
                            "Добавить в библиотеку",
                            220.0_f32.min(ui.available_width()),
                            !self.working(),
                        )
                        .clicked()
                        {
                            self.import_candidate = None;
                            self.send(Command::Import(path.clone()));
                        }
                        if t::quiet(ui, "Отмена").clicked() {
                            self.import_candidate = None;
                        }
                    });
                    ui.add_space(10.0);
                    t::disclosure(
                        ui,
                        "preview-source",
                        "Исходный путь",
                        self.demo_scenario == "preview",
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(path.to_string_lossy()).monospace().size(13.0),
                                )
                                .wrap(),
                            );
                        },
                    );
                },
            );
            if close {
                self.import_candidate = None;
            }
            return;
        }
        if self.settings_open {
            let close = t::modal(
                ctx,
                "app-settings",
                "Настройки приложения",
                "Внешний вид, выполнение и локальные данные",
                560.0,
                |ui| {
                    if let Some(error) = self.error.clone() {
                        t::tinted(t::RED_BG).inner_margin(12).show(ui, |ui| {
                            ui.colored_label(t::RED, error);
                            if t::quiet(ui, "Скрыть сообщение").clicked() {
                                self.error = None;
                            }
                        });
                        ui.add_space(12.0);
                    }
                    if !self.scale_dragging {
                        self.scale_draft = ctx.zoom_factor();
                    }
                    ui.label(RichText::new("Внешний вид").size(t::SECTION).strong());
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Масштаб интерфейса");
                        t::pill(
                            ui,
                            &format!("{}%", (self.scale_draft * 100.0).round()),
                            t::ACCENT,
                            t::SELECTED,
                        );
                    });
                    let mut zoom = self.scale_draft;
                    let label = ui.label(
                        RichText::new("Размер текста и элементов")
                            .size(13.0)
                            .color(t::MUTED),
                    );
                    ui.scope(|ui| {
                        ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(100.0);
                        ui.visuals_mut().selection.bg_fill = t::ACCENT;
                        ui.visuals_mut().widgets.inactive.bg_fill = t::BORDER;
                        ui.visuals_mut().widgets.inactive.fg_stroke =
                            egui::Stroke::new(1.5_f32, t::ACCENT);
                        ui.visuals_mut().widgets.active.fg_stroke =
                            egui::Stroke::new(2.0_f32, t::ACCENT);
                        let slider = ui
                            .add(
                                egui::Slider::new(&mut zoom, 0.8..=1.6)
                                    .show_value(false)
                                    .step_by(0.05)
                                    .trailing_fill(true),
                            )
                            .labelled_by(label.id);
                        #[cfg(test)]
                        {
                            self.scale_slider_rect = Some(slider.rect);
                            self.scale_slider_id = Some(slider.id);
                        }
                        self.scale_draft = zoom;
                        let pointer_editing =
                            slider.dragged() || slider.is_pointer_button_down_on();
                        if slider.drag_stopped() || (slider.changed() && !pointer_editing) {
                            self.requested_zoom = Some(zoom);
                        }
                        self.scale_dragging = pointer_editing;
                    });
                    t::hint(ui, "Масштаб применится, когда отпустите ползунок.");
                    ui.horizontal_wrapped(|ui| {
                        for (label, value) in [("100%", 1.0), ("125%", 1.25), ("150%", 1.5)] {
                            let response = t::quiet(ui, label);
                            #[cfg(test)]
                            {
                                self.scale_presets.insert(label.into(), response.rect);
                            }
                            if response.clicked() {
                                self.scale_draft = value;
                                self.scale_dragging = false;
                                self.requested_zoom = Some(value);
                            }
                        }
                    });
                    ui.add_space(12.0);
                    let expand =
                        self.demo_scenario == "settings" || self.demo_scenario == "settings-zoom";
                    t::disclosure(
                        ui,
                        "runtime-settings",
                        "Среды выполнения",
                        expand || self.runtime.node.is_empty() || self.runtime.python.is_empty(),
                        |ui| {
                            t::hint(
                                ui,
                                "Выберите установленные интерпретаторы. После изменения подготовьте инструмент заново.",
                            );
                            for (kind, title) in [
                                ("node", "Node.js"),
                                ("python", "Python"),
                                ("npm", "npm-cli.js для зависимостей Node.js"),
                            ] {
                                let label = ui.label(RichText::new(title).size(14.0).strong());
                                let enabled = !self.working();
                                let path = match kind {
                                    "node" => &mut self.runtime.node,
                                    "python" => &mut self.runtime.python,
                                    _ => &mut self.runtime.npm_cli,
                                };
                                let width = ui.available_width();
                                let mut pick = false;
                                ui.add_enabled_ui(enabled, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [(width - 112.0).max(80.0), 44.0],
                                            egui::TextEdit::singleline(path)
                                                .margin(egui::vec2(12.0, 12.0))
                                                .hint_text("Путь к файлу"),
                                        )
                                        .labelled_by(label.id);
                                        pick = t::secondary(ui, "Выбрать").clicked();
                                    });
                                });
                                if pick {
                                    self.send(Command::PickRuntime { kind: kind.into() });
                                }
                                ui.add_space(6.0);
                            }
                        },
                    );
                    ui.add_space(12.0);
                    t::disclosure(
                        ui,
                        "storage-settings",
                        "Хранение данных",
                        expand || self.demo_scenario == "settings-storage",
                        |ui| {
                            ui.label("Библиотека инструментов");
                            t::tinted(t::CANVAS).inner_margin(12).show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(self.library_root.to_string_lossy())
                                            .monospace()
                                            .size(13.0),
                                    )
                                    .wrap(),
                                );
                            });
                            t::hint(
                                ui,
                                "Параметры сохраняются в JSON. Секреты — в защищённом хранилище системы.",
                            );
                        },
                    );
                },
            );
            if close {
                self.settings_open = false;
                self.scale_dragging = false;
                self.scale_draft = ctx.zoom_factor();
                self.requested_zoom = None;
            }
            return;
        }
        if self.add_open {
            let close = t::modal(
                ctx,
                "add-tool",
                "Добавить инструмент",
                "Готовый пакет от вашего агента",
                560.0,
                |ui| {
                    ui.label("Выберите ZIP или папку с инструментом. Перед добавлением проверим состав пакета.");
                    ui.add_space(t::GAP);
                    ui.horizontal_wrapped(|ui| {
                        if t::primary(
                            ui,
                            "Выбрать ZIP",
                            190.0_f32.min(ui.available_width()),
                            !self.working(),
                        )
                        .clicked()
                        {
                            self.send(Command::PickImport(false));
                        }
                        if t::secondary(ui, "Выбрать папку").clicked() {
                            self.send(Command::PickImport(true));
                        }
                    });
                    ui.add_space(12.0);
                    t::tinted(t::SELECTED).inner_margin(16).show(ui, |ui| {
                        t::hint(ui, "Пакет также можно перетащить в окно приложения.");
                    });
                    ui.add_space(t::GAP);
                    t::disclosure(
                        ui,
                        "legacy-migration",
                        "Перенос из Scripter",
                        self.demo_scenario == "add-migration",
                        |ui| {
                            ui.label("Создадим копии инструментов в новой библиотеке. Исходная библиотека останется без изменений.");
                            if t::secondary(ui, "Выбрать старую библиотеку").clicked()
                            {
                                self.send(Command::PickMigration);
                                self.add_open = false;
                            }
                        },
                    );
                    if let Some(error) = &self.error {
                        ui.add_space(10.0);
                        t::tinted(t::RED_BG).inner_margin(12).show(ui, |ui| {
                            ui.colored_label(t::RED, error);
                        });
                    }
                },
            );
            if close {
                self.add_open = false;
            }
            return;
        }
        if self.library_open {
            let close = t::modal(
                ctx,
                "compact-library",
                "Библиотека",
                "Ваши локальные инструменты",
                450.0,
                |ui| {
                    if ui
                        .add_enabled(
                            !self.working(),
                            t::secondary_button("+ Добавить инструмент"),
                        )
                        .clicked()
                    {
                        self.add_open = true;
                        self.library_open = false;
                    }
                    ui.add_sized(
                        [ui.available_width(), 44.0],
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text("Поиск инструментов")
                            .margin(egui::vec2(12.0, 12.0)),
                    );
                    let query = self.search.to_lowercase();
                    let packages: Vec<_> = self
                        .packages
                        .iter()
                        .filter(|p| p.package.name.to_lowercase().contains(&query))
                        .map(|p| (p.package.id.clone(), p.package.name.clone()))
                        .collect();
                    for (id, name) in packages {
                        if ui
                            .add_enabled(!self.working(), t::secondary_button(&name))
                            .clicked()
                        {
                            self.select(id);
                            self.library_open = false;
                        }
                    }
                    ui.add_space(8.0);
                    if t::quiet(ui, "Настройки приложения").clicked() {
                        self.settings_open = true;
                        self.library_open = false;
                    }
                },
            );
            if close {
                self.library_open = false;
            }
        }
    }

    pub fn render(&mut self, ctx: &egui::Context) {
        t::ensure(ctx);
        if !self.settings_open {
            self.scale_dragging = false;
        }
        self.poll();
        t::background(ctx);
        let compact = ctx.content_rect().height() < 600.0;
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !self.working()
            && let Some(path) = dropped.into_iter().find_map(|f| f.path)
        {
            let field = ctx.input(|i| i.pointer.hover_pos()).and_then(|pos| {
                self.file_targets
                    .iter()
                    .find(|(_, rect)| rect.contains(pos))
                    .map(|(name, _)| name.clone())
            });
            if let Some(field) = field {
                self.values
                    .insert(field, path.to_string_lossy().into_owned());
            } else {
                self.send(Command::PreviewImport(path));
            }
        }
        self.file_targets.clear();
        egui::TopBottomPanel::top("title-bar")
            .exact_height(if compact { 48.0 } else { 54.0 })
            .frame(t::glass_panel(egui::Margin::symmetric(
                24,
                if compact { 4 } else { 8 },
            )))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    t::tinted(t::ACCENT)
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("R")
                                    .size(t::SECTION)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                        });
                    ui.label(RichText::new("RunShelf").size(t::SECTION).strong());
                    if ctx.content_rect().width() < 760.0
                        && t::secondary(ui, "Библиотека").clicked()
                    {
                        self.library_open = true;
                    }
                    if ctx.content_rect().width() > 900.0 {
                        ui.add_space(14.0);
                        t::hint(ui, "Инструменты вашей команды");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        t::pill(ui, "Локально", t::MUTED, t::CANVAS);
                    });
                });
            });
        if ctx.content_rect().width() >= 760.0 {
            self.sidebar(ctx);
        }
        let details = self.details.clone();
        if let Some(details) = &details {
            self.action_bar(ctx, details);
        }
        egui::CentralPanel::default()
            .frame(t::panel(
                Color32::TRANSPARENT,
                egui::Margin::symmetric(
                    if compact { 16 } else { 22 },
                    if compact { 10 } else { 18 },
                ),
            ))
            .show(ctx, |ui| {
                if let Some(details) = details {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 50.0).max(100.0));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&details.imported.package.name)
                                        .size(t::PAGE)
                                        .strong(),
                                )
                                .wrap(),
                            );
                            if !compact {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&details.imported.package.description)
                                            .size(15.0)
                                            .color(t::MUTED),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        t::menu(ui, "···", self.demo_scenario == "menu", |ui| {
                            if t::secondary(ui, "Настройки выполнения").clicked()
                            {
                                self.settings_open = true;
                                ui.close();
                            }
                        });
                    });
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for (tab, label) in [
                            (Tab::Parameters, "Параметры"),
                            (Tab::Result, "Результат"),
                            (Tab::History, "История"),
                        ] {
                            let selected = self.tab == tab;
                            let button = egui::Button::new(
                                RichText::new(label)
                                    .color(if selected { t::ACCENT } else { t::MUTED })
                                    .strong(),
                            )
                            .fill(if selected {
                                Color32::from_white_alpha(230)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .corner_radius(20)
                            .stroke(egui::Stroke::NONE)
                            .min_size(egui::vec2(104.0, 36.0));
                            let response = ui.add(button);
                            t::focus(ui, &response, 20.0);
                            if response.clicked() {
                                self.tab = tab;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt("main-content")
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let working = self.working();
                            if working {
                                self.log_panel(ui);
                                ui.add_space(t::GAP);
                            }
                            match self.tab {
                                Tab::Parameters => self.parameters(ui, &details),
                                Tab::Result => self.result(ui, &details.imported.package.id),
                                Tab::History => self.history_view(ui, &details.imported.package.id),
                            }
                            if !working
                                && self.tab != Tab::History
                                && (!self.logs.is_empty() || self.log_path.is_some())
                            {
                                ui.add_space(t::GAP);
                                self.log_panel(ui);
                            }
                            ui.add_space(8.0);
                        });
                } else if self.selected.is_some() {
                    ui.spinner();
                    ui.label("Открываем инструмент…");
                    if let Some(error) = self.error.clone() {
                        ui.colored_label(t::RED, error);
                    }
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.empty(ui));
                    if let Some(error) = self.error.clone() {
                        ui.colored_label(t::RED, error);
                    }
                }
            });
        self.dialogs(ctx);
        if let Some(zoom) = self.requested_zoom.take() {
            ctx.set_zoom_factor(zoom);
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let rect = ctx.content_rect().shrink(12.0);
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("drop-overlay"),
            ));
            painter.rect_stroke(
                rect,
                14.0,
                egui::Stroke::new(3.0_f32, t::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        ctx.request_repaint_after(Duration::from_millis(if self.working() { 40 } else { 200 }));
    }
}

impl eframe::App for RunShelfApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }
}

fn value_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn collect_values(
    package: &ToolPackage,
    inputs: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Value>, String> {
    let mut values = BTreeMap::new();
    for field in &package.fields {
        let input = inputs.get(&field.name).map(String::as_str).unwrap_or("");
        if input.trim().is_empty() {
            if field.required {
                return Err(format!("Заполните поле «{}»", field.label));
            }
            continue;
        }
        let value = match field.kind {
            FieldKind::Number => {
                let value: Value = serde_json::from_str(input)
                    .map_err(|_| format!("В поле «{}» нужно число", field.label))?;
                if !value.is_number() {
                    return Err(format!("В поле «{}» нужно число", field.label));
                }
                value
            }
            FieldKind::Boolean => Value::Bool(input == "true"),
            _ => Value::String(input.to_owned()),
        };
        values.insert(field.name.clone(), value);
    }
    runshelf_core::build_argv(&package.fields, &values).map_err(|e| e.to_string())?;
    Ok(values)
}

fn runtime_label(runtime: Runtime) -> &'static str {
    match runtime {
        Runtime::Node => "Node.js",
        Runtime::Python => "Python",
    }
}

fn field_errors(
    package: &ToolPackage,
    inputs: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    package
        .fields
        .iter()
        .filter_map(|field| {
            let input = inputs.get(&field.name).map(String::as_str).unwrap_or("");
            let error = if input.trim().is_empty() && field.required {
                Some("Заполните это поле".to_owned())
            } else if input.trim().is_empty() {
                None
            } else if field.kind == FieldKind::Number
                && !serde_json::from_str::<Value>(input).is_ok_and(|v| v.is_number())
            {
                Some("Введите число, например 7".to_owned())
            } else if field.kind == FieldKind::Select
                && !field.options.iter().any(|option| option == input)
            {
                Some("Выберите значение из списка".to_owned())
            } else {
                None
            };
            error.map(|message| (field.name.clone(), message))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn log_limit_preserves_unicode() {
        let mut log = LogBuffer::default();
        for _ in 0..10000 {
            log.append("Пример длинной строки лога\n");
        }
        assert!(log.text().len() <= 256 * 1024);
        assert!(log.text().ends_with("лога\n"));
    }
    #[test]
    fn late_saved_log_cannot_replace_another_tool_or_active_run() {
        let mut app = RunShelfApp::demo("result");
        let (events, receiver) = std::sync::mpsc::sync_channel(4);
        app.backend.rx = receiver;
        let saved = |id: &str, path: &str| Event::SavedLog {
            id: id.into(),
            path: path.into(),
            text: "saved redacted tail".into(),
            truncated: true,
        };
        events
            .send(saved("another-tool", "/demo/runs/demo-summary/run.log"))
            .unwrap();
        app.poll();
        assert_ne!(app.logs.text(), "saved redacted tail");
        events
            .send(saved("demo-summary", "/demo/another-run.log"))
            .unwrap();
        app.poll();
        assert_ne!(app.logs.text(), "saved redacted tail");
        app.pending = true;
        events
            .send(saved("demo-summary", "/demo/runs/demo-summary/run.log"))
            .unwrap();
        app.poll();
        assert_ne!(app.logs.text(), "saved redacted tail");
        app.pending = false;
        events
            .send(saved("demo-summary", "/demo/runs/demo-summary/run.log"))
            .unwrap();
        app.poll();
        assert_eq!(app.logs.text(), "saved redacted tail");
        assert!(app.logs.truncated);
    }

    #[test]
    fn number_fields_reject_json_objects() {
        let package = ToolPackage {
            schema_version: 1,
            id: "demo".into(),
            name: "demo".into(),
            description: String::new(),
            runtime: Runtime::Node,
            entry: "index.js".into(),
            fields: vec![runshelf_core::FormField {
                name: "count".into(),
                label: "Количество".into(),
                description: String::new(),
                kind: FieldKind::Number,
                required: true,
                default: None,
                options: vec![],
            }],
            env_fields: vec![],
            dependencies: Default::default(),
        };
        assert!(
            collect_values(&package, &BTreeMap::from([("count".into(), "{}".into())])).is_err()
        );
        assert!(collect_values(&package, &BTreeMap::from([("count".into(), "12".into())])).is_ok());
    }
    #[test]
    fn history_result_does_not_steal_form_focus() {
        let mut app = RunShelfApp::demo("ready");
        let (events, receiver) = std::sync::mpsc::sync_channel(4);
        app.backend.rx = receiver;
        let result = |reveal| Event::Finished {
            id: "demo-summary".into(),
            message: "Готово".into(),
            files: vec![],
            log: "/demo/run.log".into(),
            reveal,
        };
        events.send(result(false)).unwrap();
        app.poll();
        assert!(matches!(app.tab, Tab::Parameters));
        assert!(app.results["demo-summary"].previous);
        events.send(result(true)).unwrap();
        app.poll();
        assert!(matches!(app.tab, Tab::Result));
        assert!(!app.results["demo-summary"].previous);
        app.pending = true;
        events
            .send(Event::Error("Не удалось начать новый запуск".into()))
            .unwrap();
        app.poll();
        assert!(app.results["demo-summary"].previous);
        assert!(!app.pending);
    }
    #[test]
    fn scale_drag_is_stable_until_release_and_settles_at_both_dpis() {
        for native in [1.0_f32, 2.0] {
            let ctx = egui::Context::default();
            t::install(&ctx);
            let mut app = RunShelfApp::demo("settings-compact");
            let mut time = 0.0;
            let mut frame = |app: &mut RunShelfApp, events: Vec<egui::Event>| {
                time += 0.05;
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0) / ctx.zoom_factor(),
                    )),
                    time: Some(time),
                    events,
                    system_theme: Some(egui::Theme::Light),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(native);
                let _ = ctx.run(input, |ctx| app.render(ctx));
                let modal = egui::containers::AreaState::load(&ctx, egui::Id::new("app-settings"))
                    .unwrap()
                    .rect();
                let ppp = ctx.pixels_per_point();
                (
                    ctx.zoom_factor(),
                    egui::Rect::from_min_max(modal.min * ppp, modal.max * ppp),
                    app.scale_slider_rect.unwrap() * ppp,
                )
            };
            for _ in 0..8 {
                frame(&mut app, vec![]);
            }
            let slider = app.scale_slider_rect.unwrap();
            let start =
                egui::pos2(slider.left() + slider.width() * 0.25, slider.center().y) * native;
            let logical = |physical: egui::Pos2| physical / (native * ctx.zoom_factor());
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(logical(start)),
                    egui::Event::PointerButton {
                        pos: logical(start),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            let mut during = Vec::new();
            let mut end = start;
            for fraction in [0.35, 0.55, 0.72, 0.72, 0.72, 0.72] {
                end = egui::pos2(slider.left() + slider.width() * fraction, slider.center().y)
                    * native;
                let sample = frame(&mut app, vec![egui::Event::PointerMoved(logical(end))]);
                eprintln!(
                    "scale-trace native={native} drag zoom={} modal={:?} slider={:?}",
                    sample.0, sample.1, sample.2
                );
                during.push(sample);
            }
            let preview = app.scale_draft;
            frame(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: logical(end),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            );
            let mut after = Vec::new();
            for _ in 0..12 {
                after.push(frame(&mut app, vec![]));
            }
            eprintln!(
                "scale-trace native={native} settled zoom={} modal={:?}",
                after.last().unwrap().0,
                after.last().unwrap().1
            );
            assert!(
                during
                    .iter()
                    .all(|(zoom, _, _)| (*zoom - 1.0).abs() < 0.001),
                "Applied zoom changed during pointer drag"
            );
            for pair in during.windows(2) {
                assert!(
                    (pair[0].1.min - pair[1].1.min).length() < native
                        && (pair[0].2.min - pair[1].2.min).length() < native
                        && (pair[0].1.max - pair[1].1.max).length() < native
                        && (pair[0].2.max - pair[1].2.max).length() < native,
                    "Dialog or slider moved during drag"
                );
            }
            assert!(
                after.last().unwrap().0 > 1.3,
                "Release did not apply the preview value"
            );
            assert!(
                (after.last().unwrap().0 - preview).abs() < 0.001,
                "Release did not preserve the shown draft"
            );
            let changes = after
                .windows(2)
                .filter(|p| (p[0].0 - p[1].0).abs() > 0.001)
                .count();
            assert!(changes <= 1, "Scale oscillated after release");
            let last = &after[after.len() - 5..];
            for pair in last.windows(2) {
                assert!(
                    (pair[0].1.min - pair[1].1.min).length() < native,
                    "Modal did not settle"
                );
            }
            let bounds =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0) * native);
            assert!(
                bounds.expand(native).contains_rect(after.last().unwrap().1),
                "Modal escaped the viewport"
            );
            let key = |key, pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            ctx.memory_mut(|m| m.request_focus(app.scale_slider_id.unwrap()));
            frame(&mut app, vec![key(egui::Key::ArrowRight, true)]);
            frame(&mut app, vec![key(egui::Key::ArrowRight, false)]);
            assert!(
                ctx.zoom_factor() > preview,
                "Keyboard scale adjustment stopped working"
            );
            let preset = app.scale_presets["125%"].center() * ctx.pixels_per_point();
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(logical(preset)),
                    egui::Event::PointerButton {
                        pos: logical(preset),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            frame(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: logical(preset),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            );
            for _ in 0..3 {
                frame(&mut app, vec![]);
            }
            assert!(
                (ctx.zoom_factor() - 1.25).abs() < 0.001,
                "Scale preset did not apply exactly"
            );
            let slider = app.scale_slider_rect.unwrap();
            let target = egui::pos2(slider.left() + slider.width() * 0.8, slider.center().y)
                * ctx.pixels_per_point();
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(logical(target)),
                    egui::Event::PointerButton {
                        pos: logical(target),
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            assert!(
                (app.scale_draft - ctx.zoom_factor()).abs() > 0.05,
                "Fixture did not create an uncommitted draft"
            );
            frame(&mut app, vec![key(egui::Key::Escape, true)]);
            assert!(!app.settings_open, "Escape did not close settings");
            frame(
                &mut app,
                vec![
                    key(egui::Key::Escape, false),
                    egui::Event::PointerButton {
                        pos: logical(target),
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Default::default(),
                    },
                ],
            );
            app.settings_open = true;
            for _ in 0..5 {
                frame(&mut app, vec![]);
            }
            assert!(
                (ctx.zoom_factor() - 1.25).abs() < 0.001 && (app.scale_draft - 1.25).abs() < 0.001,
                "Closing settings retained or applied an abandoned draft"
            );
        }
    }
    #[test]
    fn shared_modal_stays_inside_viewport_across_scale_and_size() {
        for size in [egui::vec2(1280.0, 800.0), egui::vec2(800.0, 650.0)] {
            for zoom in [0.8_f32, 1.0, 1.4, 1.6] {
                for state in ["add", "settings", "preview"] {
                    let ctx = egui::Context::default();
                    t::install(&ctx);
                    ctx.set_zoom_factor(zoom);
                    let mut app = RunShelfApp::demo(state);
                    let id = match state {
                        "add" => "add-tool",
                        "settings" => "app-settings",
                        _ => "import-preview",
                    };
                    let mut rects = Vec::new();
                    for frame in 0..10 {
                        let _ = ctx.run(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    size / ctx.zoom_factor(),
                                )),
                                time: Some(frame as f64 * 0.1),
                                system_theme: Some(egui::Theme::Light),
                                ..Default::default()
                            },
                            |ctx| app.render(ctx),
                        );
                        let rect = egui::containers::AreaState::load(&ctx, egui::Id::new(id))
                            .unwrap()
                            .rect()
                            * ctx.zoom_factor();
                        rects.push(rect);
                    }
                    let last = rects.last().unwrap();
                    assert!(
                        egui::Rect::from_min_size(egui::Pos2::ZERO, size)
                            .expand(1.0)
                            .contains_rect(*last),
                        "{state} at {size:?}/{zoom} escaped viewport: {last:?}"
                    );
                    for pair in rects[5..].windows(2) {
                        assert!(
                            (pair[0].min - pair[1].min).length() < 1.0
                                && (pair[0].max - pair[1].max).length() < 1.0,
                            "{state} at {size:?}/{zoom} did not settle"
                        );
                    }
                }
            }
        }
    }
}
