use runshelf_core::{ImportedPackage, PackageSettings, ToolPackage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct RuntimePaths {
    pub node: String,
    pub python: String,
    pub npm_cli: String,
}

pub struct RunInputs {
    pub values: BTreeMap<String, Value>,
    pub env: BTreeMap<String, String>,
    // These are never serialized and are dropped after building the process environment.
    pub secrets: BTreeMap<String, String>,
}

pub enum Command {
    OpenPath(PathBuf),
    PreviewImport(PathBuf),
    Select(String),
    Import(PathBuf),
    Save {
        id: String,
        values: BTreeMap<String, Value>,
        env: BTreeMap<String, String>,
    },
    StoreSecret {
        id: String,
        name: String,
        value: String,
    },
    DeleteSecret {
        id: String,
        name: String,
    },
    Prepare {
        id: String,
        runtime: RuntimePaths,
    },
    Run {
        id: String,
        inputs: RunInputs,
    },
    Stop,
    PickImport(bool),
    PickMigration,
    PickFile {
        field: String,
    },
    PickRuntime {
        kind: String,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct Details {
    pub imported: ImportedPackage,
    pub settings: PackageSettings,
    pub ready: bool,
}

pub enum Event {
    Library {
        packages: Vec<ImportedPackage>,
        root: PathBuf,
        runtimes: RuntimePaths,
    },
    Details(Details),
    Notice(String),
    Error(String),
    Log(String),
    SavedLog {
        id: String,
        path: PathBuf,
        text: String,
        truncated: bool,
    },
    Busy(bool),
    Ready(String),
    Finished {
        id: String,
        message: String,
        files: Vec<PathBuf>,
        log: PathBuf,
        reveal: bool,
    },
    ImportCandidate {
        path: PathBuf,
        package: ToolPackage,
    },
    Imported(String),
    FilePicked {
        field: String,
        path: PathBuf,
    },
    RuntimePicked {
        kind: String,
        path: PathBuf,
    },
    History {
        id: String,
        entries: Vec<String>,
    },
}

pub struct Backend {
    pub tx: Sender<Command>,
    pub rx: Receiver<Event>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Backend {
    pub fn snapshot() -> Self {
        let (tx, _commands) = mpsc::channel();
        let (_events, rx) = mpsc::sync_channel(1);
        Self {
            tx,
            rx,
            worker: None,
        }
    }

    pub fn spawn() -> Self {
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::sync_channel(256);
        let worker = std::thread::Builder::new()
            .name("runshelf-app-worker".into())
            .spawn(move || worker(commands, events))
            .expect("Cannot create RunShelf worker");
        Self {
            tx,
            rx,
            worker: Some(worker),
        }
    }
}

fn storage_root() -> PathBuf {
    if let Some(root) = std::env::var_os("RUNSHELF_HOME") {
        return root.into();
    }
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("Library/Application Support/RunShelf")
    }
    #[cfg(target_os = "windows")]
    {
        return PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
            .join("RunShelf");
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
            })
            .join("runshelf")
    }
}

fn detect_executable(names: &[&str]) -> String {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ]);
    for name in names {
        for dir in &dirs {
            let path = dir.join(name);
            if path.is_file()
                && let Ok(path) = path.canonicalize()
            {
                return path.to_string_lossy().into_owned();
            }
        }
    }
    String::new()
}

fn detect_runtimes() -> RuntimePaths {
    let node = detect_executable(&[if cfg!(windows) { "node.exe" } else { "node" }]);
    let python = detect_executable(&[
        if cfg!(windows) {
            "python.exe"
        } else {
            "python3"
        },
        "python",
    ]);
    let mut candidates = Vec::new();
    if let Some(parent) = PathBuf::from(&node).parent() {
        candidates.push(parent.join("node_modules/npm/bin/npm-cli.js"));
        candidates.push(parent.join("../lib/node_modules/npm/bin/npm-cli.js"));
    }
    let npm = detect_executable(&["npm"]);
    if !npm.is_empty() {
        candidates.push(PathBuf::from(npm));
    }
    let npm_cli = candidates
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| p.canonicalize().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    RuntimePaths {
        node,
        python,
        npm_cli,
    }
}

// Core and runner operations are owned by this worker, never the UI render thread.
fn worker(commands: Receiver<Command>, events: mpsc::SyncSender<Event>) {
    worker_impl(commands, events, storage_root(), detect_runtimes());
}

use runshelf_core::{
    JsonSettingsStore, Library, OsSecretStore, PackageSettingsStore, Runtime, SecretStore,
    atomic_json,
};
use runshelf_runner::{PrepareRequest, RunRequest, RunStatus, Runner, RunnerEvent, TaskHandle};

struct State {
    root: PathBuf,
    library: Library,
    settings: JsonSettingsStore,
    secrets: OsSecretStore,
    runner: Runner,
    runtimes: RuntimePaths,
    events: mpsc::SyncSender<Event>,
    active: Option<(String, TaskHandle)>,
}

impl State {
    fn notice(&self, text: impl Into<String>) {
        let _ = self.events.send(Event::Notice(text.into()));
    }
    fn error(&self, text: impl Into<String>) {
        let _ = self.events.send(Event::Error(text.into()));
    }
    fn refresh(&self) -> Result<(), String> {
        let packages = self.library.list().map_err(|e| e.to_string())?;
        let _ = self.events.send(Event::Library {
            packages,
            root: self.root.clone(),
            runtimes: self.runtimes.clone(),
        });
        Ok(())
    }
    fn package(&self, id: &str) -> Result<ImportedPackage, String> {
        self.library
            .list()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|p| p.package.id == id)
            .ok_or_else(|| "Инструмент не найден".into())
    }
    fn select(&self, id: &str) -> Result<(), String> {
        let imported = self.package(id)?;
        let settings = self
            .settings
            .load(&imported.package)
            .map_err(|e| e.to_string())?;
        let ready = self
            .runner
            .prepared(id)
            .map_err(|e| e.to_string())?
            .is_some();
        let _ = self.events.send(Event::Details(Details {
            imported,
            settings,
            ready,
        }));
        self.send_history(id, self.active.is_none())
    }
    fn send_history(&self, id: &str, load_log: bool) -> Result<(), String> {
        let history = self.runner.history(id).map_err(|e| e.to_string())?;
        let entries = history
            .iter()
            .map(|r| {
                format!(
                    "{} · {} · {} мс",
                    r.run_id,
                    status_text(r.status),
                    r.finished_at_ms.saturating_sub(r.started_at_ms)
                )
            })
            .collect();
        let _ = self.events.send(Event::History {
            id: id.into(),
            entries,
        });
        if let Some(result) = history.first() {
            let _ = self.events.send(Event::Finished {
                id: id.into(),
                message: status_text(result.status).into(),
                files: result
                    .artifacts
                    .iter()
                    .map(|p| result.output_dir.join(p))
                    .collect(),
                log: result.log_path.clone(),
                reveal: false,
            });
            if load_log {
                match read_log_tail(&result.log_path) {
                    Ok((text, truncated)) => {
                        let _ = self.events.send(Event::SavedLog {
                            id: id.into(),
                            path: result.log_path.clone(),
                            text,
                            truncated,
                        });
                    }
                    Err(_) => self.notice("Лог недоступен. Проверьте, что файл сохранён на диске."),
                }
            }
        }
        Ok(())
    }
    fn preview(&self, path: PathBuf) -> Result<(), String> {
        let package = self
            .library
            .preview_path(&path)
            .map_err(|e| e.to_string())?;
        let _ = self.events.send(Event::ImportCandidate { path, package });
        Ok(())
    }
    fn handle(&mut self, command: Command) -> Result<bool, String> {
        match command {
            Command::OpenPath(path) => {
                let path = path
                    .canonicalize()
                    .map_err(|_| "Файл недоступен. Возможно, он был перемещён.".to_owned())?;
                if !path.starts_with(self.root.join("runs")) {
                    return Err("Можно открыть только результат или лог запуска".into());
                }
                #[cfg(target_os = "macos")]
                let opener = "/usr/bin/open";
                #[cfg(target_os = "windows")]
                let opener = "explorer.exe";
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let opener = "xdg-open";
                std::process::Command::new(opener)
                    .arg(path)
                    .spawn()
                    .map_err(|_| "Не удалось открыть файл в приложении системы".to_owned())?;
            }
            Command::Shutdown => {
                self.shutdown();
                return Ok(false);
            }
            Command::Stop => {
                if let Some((_, task)) = &self.active {
                    task.cancel();
                    self.notice("Останавливаем дерево процессов…");
                }
            }
            Command::Select(id) => self.select(&id)?,
            Command::PreviewImport(path) => self.preview(path)?,
            Command::PickImport(folder) => {
                let dialog = rfd::FileDialog::new().set_title("Добавить инструмент RunShelf");
                let path = if folder {
                    dialog.pick_folder()
                } else {
                    dialog.add_filter("Пакет ZIP", &["zip"]).pick_file()
                };
                if let Some(path) = path {
                    self.preview(path)?;
                }
            }
            Command::PickMigration => {
                if self.active.is_some() {
                    return Err("Дождитесь завершения задания".into());
                }
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Старая библиотека Scripter — только чтение")
                    .pick_folder()
                {
                    self.migrate(path)?;
                }
            }
            Command::PickFile { field } => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Входной файл инструмента")
                    .pick_file()
                {
                    let _ = self.events.send(Event::FilePicked { field, path });
                }
            }
            Command::PickRuntime { kind } => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Выберите интерпретатор или npm-cli.js")
                    .pick_file()
                {
                    let _ = self.events.send(Event::RuntimePicked { kind, path });
                }
            }
            Command::Import(path) => {
                if self.active.is_some() {
                    return Err("Дождитесь завершения задания".into());
                }
                let imported = self.library.import_path(&path).map_err(|e| e.to_string())?;
                self.refresh()?;
                let _ = self.events.send(Event::Imported(imported.package.id));
                self.notice("Инструмент добавлен. Проверьте форму и подготовьте компоненты.");
            }
            Command::Save { id, values, env } => {
                let imported = self.package(&id)?;
                let mut settings = self
                    .settings
                    .load(&imported.package)
                    .map_err(|e| e.to_string())?;
                settings.values = values;
                settings.env_values = env;
                self.settings
                    .save(&imported.package, &settings)
                    .map_err(|e| e.to_string())?;
                self.select(&id)?;
                self.notice("Настройки сохранены в JSON. Секреты в него не записываются.");
            }
            Command::StoreSecret { id, name, value } => {
                let imported = self.package(&id)?;
                if !imported
                    .package
                    .env_fields
                    .iter()
                    .any(|f| f.name == name && f.secret)
                {
                    return Err("Поле не объявлено секретным".into());
                }
                let reference=self.secrets.set(&id,&name,&value).map_err(|_|"Секрет не сохранён. Введите его заново и запустите без сохранения либо откройте хранилище ОС.".to_owned())?;
                let mut settings = self
                    .settings
                    .load(&imported.package)
                    .map_err(|e| e.to_string())?;
                settings.secret_refs.insert(name, reference);
                self.settings
                    .save(&imported.package, &settings)
                    .map_err(|e| e.to_string())?;
                self.select(&id)?;
                self.notice("Секрет сохранён в защищённом хранилище ОС.");
            }
            Command::DeleteSecret { id, name } => {
                let imported = self.package(&id)?;
                if !imported
                    .package
                    .env_fields
                    .iter()
                    .any(|f| f.name == name && f.secret)
                {
                    return Err("Поле не объявлено секретным".into());
                }
                self.secrets.delete(&id, &name).map_err(|e| e.to_string())?;
                let mut settings = self
                    .settings
                    .load(&imported.package)
                    .map_err(|e| e.to_string())?;
                settings.secret_refs.remove(&name);
                self.settings
                    .save(&imported.package, &settings)
                    .map_err(|e| e.to_string())?;
                self.select(&id)?;
                self.notice("Сохранённый секрет удалён.");
            }
            Command::Prepare { id, runtime } => {
                if self.active.is_some() {
                    return Err("Уже выполняется задание".into());
                }
                let imported = self.package(&id)?;
                let path = match imported.package.runtime {
                    Runtime::Node => &runtime.node,
                    Runtime::Python => &runtime.python,
                };
                if path.is_empty() {
                    return Err("Выберите установленный интерпретатор в настройках RunShelf".into());
                }
                let runtime_executable = PathBuf::from(path).canonicalize().map_err(|_| {
                    "Интерпретатор не найден. Проверьте путь в настройках.".to_owned()
                })?;
                atomic_json(&self.root.join("app-settings.json"), &runtime)
                    .map_err(|e| e.to_string())?;
                self.runtimes = runtime.clone();
                let task = self
                    .runner
                    .prepare(PrepareRequest {
                        package: imported.package,
                        package_dir: imported.path,
                        runtime_executable,
                        npm_cli: if runtime.npm_cli.trim().is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(runtime.npm_cli))
                        },
                        timeout: Duration::from_secs(600),
                    })
                    .map_err(|e| e.to_string())?;
                self.active = Some((id, task));
                let _ = self.events.send(Event::Busy(true));
                self.notice("Подготовка компонентов…");
            }
            Command::Run { id, inputs } => {
                if self.active.is_some() {
                    return Err("Уже выполняется задание".into());
                }
                let imported = self.package(&id)?;
                let args = runshelf_core::build_argv(&imported.package.fields, &inputs.values)
                    .map_err(|e| e.to_string())?;
                let mut settings = self
                    .settings
                    .load(&imported.package)
                    .map_err(|e| e.to_string())?;
                settings.values = inputs.values;
                settings.env_values = inputs.env.clone();
                self.settings
                    .save(&imported.package, &settings)
                    .map_err(|e| e.to_string())?;
                let mut secrets = inputs.secrets;
                for field in imported.package.env_fields.iter().filter(|f| f.secret) {
                    if secrets.get(&field.name).is_some_and(|s| !s.is_empty()) {
                        continue;
                    }
                    if settings.secret_refs.contains_key(&field.name) {
                        match self.secrets.get(&id,&field.name).map_err(|_|"Не удалось прочитать секрет. Откройте хранилище ОС или введите значение только для этого запуска.".to_owned())?{
                            Some(value)=>{secrets.insert(field.name.clone(),value.expose().to_owned());}
                            None=>return Err(format!("Секрет «{}» удалён из хранилища. Введите новое значение.",field.label)),
                        }
                    }
                }
                let prepared = self
                    .runner
                    .prepared(&id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "Подготовьте компоненты инструмента".to_owned())?;
                let task = self
                    .runner
                    .run(RunRequest {
                        prepared,
                        args,
                        env: inputs.env,
                        secrets,
                        timeout: Duration::from_secs(300),
                    })
                    .map_err(|e| e.to_string())?;
                self.active = Some((id, task));
                let _ = self.events.send(Event::Busy(true));
                self.notice("Инструмент выполняется…");
            }
        }
        Ok(true)
    }
    fn migrate(&self, path: PathBuf) -> Result<(), String> {
        let report = self
            .library
            .migrate_legacy(&path)
            .map_err(|e| e.to_string())?;
        self.refresh()?;
        self.notice(format!(
            "Перенос: добавлено {}, уже есть {}, ошибок {}. Старая библиотека не изменялась.",
            report.imported,
            report.skipped,
            report.errors.len()
        ));
        if !report.errors.is_empty() {
            self.error(report.errors.join("\n"));
        }
        Ok(())
    }
    fn shutdown(&mut self) {
        if let Some((_, task)) = self.active.take() {
            task.cancel();
            let deadline = std::time::Instant::now() + Duration::from_secs(12);
            while std::time::Instant::now() < deadline {
                match task.events.recv_timeout(Duration::from_millis(100)) {
                    Ok(
                        RunnerEvent::Prepared { .. }
                        | RunnerEvent::Finished { .. }
                        | RunnerEvent::Failed { .. }
                        | RunnerEvent::Cancelled,
                    )
                    | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
            }
        }
    }
    fn poll_task(&mut self) {
        let mut terminal = false;
        let mut completed_run = false;
        let Some((id, task)) = &self.active else {
            return;
        };
        let id = id.clone();
        for _ in 0..128 {
            let event = match task.events.try_recv() {
                Ok(e) => e,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error("Задание завершилось без итогового события");
                    terminal = true;
                    break;
                }
            };
            match event {
                RunnerEvent::Started { phase, .. } => self.notice(format!(
                    "{}…",
                    match phase {
                        runshelf_runner::Phase::Prepare => "Подготовка",
                        runshelf_runner::Phase::Run => "Выполнение",
                    }
                )),
                RunnerEvent::Output { text, .. } => {
                    let _ = self.events.try_send(Event::Log(text));
                }
                RunnerEvent::Prepared { .. } => {
                    let _ = self.events.send(Event::Ready(id.clone()));
                    terminal = true;
                    break;
                }
                RunnerEvent::Finished { result } => {
                    completed_run = true;
                    let _ = self.events.send(Event::Finished {
                        id: id.clone(),
                        message: status_text(result.status).into(),
                        files: result
                            .artifacts
                            .iter()
                            .map(|p| result.output_dir.join(p))
                            .collect(),
                        log: result.log_path,
                        reveal: true,
                    });
                    terminal = true;
                    break;
                }
                RunnerEvent::Failed { message } => {
                    self.error(message);
                    terminal = true;
                    break;
                }
                RunnerEvent::Cancelled => {
                    self.notice("Подготовка отменена");
                    terminal = true;
                    break;
                }
            }
        }
        if terminal {
            self.active = None;
            let _ = self.events.send(Event::Busy(false));
            if let Err(error) = self.send_history(&id, completed_run) {
                self.error(error);
            }
        }
    }
}

fn read_log_tail(path: &std::path::Path) -> std::io::Result<(String, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let limit = crate::log_view::DISPLAY_LIMIT as u64;
    let truncated = len > limit;
    file.seek(SeekFrom::Start(len.saturating_sub(limit)))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let start = bytes
        .iter()
        .position(|byte| byte & 0b1100_0000 != 0b1000_0000)
        .unwrap_or(bytes.len());
    Ok((
        String::from_utf8_lossy(&bytes[start..]).into_owned(),
        truncated,
    ))
}

fn status_text(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Succeeded => "Готово",
        RunStatus::Failed => "Ошибка выполнения",
        RunStatus::Cancelled => "Запуск отменён",
        RunStatus::TimedOut => "Превышено время выполнения",
    }
}

fn worker_impl(
    commands: Receiver<Command>,
    events: mpsc::SyncSender<Event>,
    root: PathBuf,
    detected: RuntimePaths,
) {
    let library = match Library::new(root.clone()) {
        Ok(v) => v,
        Err(e) => {
            let _ = events.send(Event::Error(e.to_string()));
            return;
        }
    };
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(e) => {
            let _ = events.send(Event::Error(e.to_string()));
            return;
        }
    };
    let runtimes = std::fs::read(root.join("app-settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(detected);
    let mut state = State {
        root: root.clone(),
        library,
        settings: JsonSettingsStore::new(root.clone()),
        secrets: OsSecretStore::new(),
        runner: Runner::new(root),
        runtimes,
        events,
        active: None,
    };
    if let Err(e) = state.refresh() {
        state.error(e);
    }
    loop {
        match commands.recv_timeout(Duration::from_millis(30)) {
            Ok(command) => match state.handle(command) {
                Ok(false) => break,
                Ok(true) => {}
                Err(e) => state.error(e),
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                state.shutdown();
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        state.poll_task();
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            // Drain the bounded UI queue while waiting, so shutdown cannot deadlock
            // on a final status message after the window stops repainting.
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while !worker.is_finished() && std::time::Instant::now() < deadline {
                while self.rx.try_recv().is_ok() {}
                std::thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_log_tail_is_bounded_and_preserves_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.log");
        let text = "Демонстрационная строка без секретов\n".repeat(10_000);
        std::fs::write(&path, text).unwrap();
        let (tail, truncated) = super::read_log_tail(&path).unwrap();
        assert!(truncated);
        assert!(tail.len() <= crate::log_view::DISPLAY_LIMIT);
        assert!(tail.ends_with("без секретов\n"));
        assert!(!tail.contains('\u{fffd}'));
    }

    use super::*;
    use std::time::Instant;

    fn wait_for<T>(events: &Receiver<Event>, mut select: impl FnMut(Event) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("worker event timed out");
            if let Event::Error(message) = &event {
                panic!("worker failed: {message}");
            }
            if let Some(result) = select(event) {
                return result;
            }
        }
    }

    fn fixture(path: &std::path::Path, runtime: Runtime, long_run: bool) {
        std::fs::create_dir_all(path).unwrap();
        let entry = if runtime == Runtime::Node {
            "index.js"
        } else {
            "main.py"
        };
        let manifest = serde_json::json!({"schema_version":1,"name":"Вымышленный тест GUI","runtime":runtime,"entry":entry,
            "fields":[{"name":"period","label":"Дней","kind":"number","required":true,"default":7}],
            "env_fields":[{"name":"DEMO_TOKEN","label":"Тестовый токен","secret":true}],"dependencies":{"npm":false}});
        std::fs::write(
            path.join("runshelf.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let script = if runtime == Runtime::Node {
            if long_run {
                "console.log('running ' + 'x'.repeat(256)); setInterval(() => {}, 1000);"
            } else {
                "const fs = require('node:fs'); console.log(process.env.DEMO_TOKEN); fs.writeFileSync('итог demo.txt', 'done');"
            }
        } else {
            "import os\nfrom pathlib import Path\nprint(os.environ.get('DEMO_TOKEN'), flush=True)\nPath('итог demo.txt').write_text('done', encoding='utf8')\n"
        };
        std::fs::write(path.join(entry), script).unwrap();
    }

    fn exercise(runtime: Runtime, long_run: bool) {
        let paths = detect_runtimes();
        let interpreter = if runtime == Runtime::Node {
            &paths.node
        } else {
            &paths.python
        };
        if interpreter.is_empty() {
            eprintln!(
                "SKIP: {} runtime unavailable",
                if runtime == Runtime::Node {
                    "Node"
                } else {
                    "Python"
                }
            );
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("пакет с пробелами");
        fixture(&source, runtime, long_run);
        let root = temp.path().join("хранилище");
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::sync_channel(256);
        let thread_root = root.clone();
        let paths_clone = paths.clone();
        let worker =
            std::thread::spawn(move || worker_impl(commands, events, thread_root, paths_clone));
        wait_for(&rx, |e| matches!(e, Event::Library { .. }).then_some(()));
        tx.send(Command::PreviewImport(source.clone())).unwrap();
        wait_for(&rx, |e| match e {
            Event::ImportCandidate { package, .. } => {
                assert_eq!(package.name, "Вымышленный тест GUI");
                Some(())
            }
            _ => None,
        });
        tx.send(Command::Import(source)).unwrap();
        let id = wait_for(&rx, |e| match e {
            Event::Imported(id) => Some(id),
            _ => None,
        });
        tx.send(Command::Select(id.clone())).unwrap();
        wait_for(&rx, |e| match e {
            Event::Details(details) => {
                assert!(!details.ready);
                Some(())
            }
            _ => None,
        });
        tx.send(Command::Prepare {
            id: id.clone(),
            runtime: paths,
        })
        .unwrap();
        wait_for(&rx, |e| match e {
            Event::Ready(ready) if ready == id => Some(()),
            _ => None,
        });
        tx.send(Command::Run {
            id: id.clone(),
            inputs: RunInputs {
                values: BTreeMap::from([("period".into(), Value::from(7))]),
                env: BTreeMap::new(),
                secrets: BTreeMap::from([(
                    "DEMO_TOKEN".into(),
                    "synthetic-private-value-1234".into(),
                )]),
            },
        })
        .unwrap();
        if long_run {
            wait_for(&rx, |e| match e {
                Event::Log(text) if text.contains("running") => Some(()),
                _ => None,
            });
            tx.send(Command::Shutdown).unwrap();
            let started = Instant::now();
            while !worker.is_finished() {
                assert!(
                    started.elapsed() < Duration::from_secs(15),
                    "shutdown did not finish"
                );
                while rx.try_recv().is_ok() {}
                std::thread::sleep(Duration::from_millis(10));
            }
            worker.join().unwrap();
            let history = Runner::new(root).history(&id).unwrap();
            assert_eq!(history[0].status, RunStatus::Cancelled);
        } else {
            let (message, files, log) = wait_for(&rx, |e| match e {
                Event::Finished {
                    id: finished,
                    message,
                    files,
                    log,
                    ..
                } if finished == id => Some((message, files, log)),
                _ => None,
            });
            assert_eq!(message, "Готово");
            assert!(
                files
                    .iter()
                    .any(|p| p.file_name().unwrap() == "итог demo.txt")
            );
            let log = std::fs::read_to_string(log).unwrap();
            assert!(!log.contains("synthetic-private-value-1234"));
            assert!(log.contains("REDACTED") || log.contains("***"));
            let settings =
                std::fs::read_to_string(root.join("packages").join(&id).join("settings.json"))
                    .unwrap();
            assert!(!settings.contains("synthetic-private-value-1234"));
            tx.send(Command::Select(id.clone())).unwrap();
            wait_for(&rx, |e| match e {
                Event::History {
                    id: history_id,
                    entries,
                } if history_id == id && !entries.is_empty() => Some(()),
                _ => None,
            });
            tx.send(Command::Shutdown).unwrap();
            worker.join().unwrap();
        }
    }

    #[test]
    fn node_worker_import_prepare_run_history() {
        exercise(Runtime::Node, false);
    }
    #[test]
    fn python_worker_import_prepare_run_history() {
        exercise(Runtime::Python, false);
    }
    #[test]
    fn shutdown_cancels_active_node_run() {
        exercise(Runtime::Node, true);
    }
}
