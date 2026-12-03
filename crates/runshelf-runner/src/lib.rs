//! Native-process runner for trusted RunShelf packages. venv is dependency isolation,
//! not a sandbox. No shell is involved in runtime or dependency-manager invocation.

mod prepare;
mod process;
mod types;
pub use types::*;

use process::{base_env, execute, ProcessControl, ProcessSpec};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
const EVENT_CAPACITY: usize = 128;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn task_id() -> String {
    format!(
        "{:020}-{:08}-{:08}",
        now_ms(),
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

struct State {
    storage: PathBuf,
    active: AtomicBool,
}

/// Clone this single controller throughout the application to share its busy gate.
#[derive(Clone)]
pub struct Runner {
    state: Arc<State>,
}

struct ActiveGuard(Arc<State>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}

impl Runner {
    pub fn new(storage_root: PathBuf) -> Self {
        Self {
            state: Arc::new(State {
                storage: storage_root,
                active: AtomicBool::new(false),
            }),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.state.active.load(Ordering::Acquire)
    }

    fn acquire(&self) -> Result<ActiveGuard> {
        if !self.state.storage.is_absolute() {
            return Err(RunnerError::Invalid(
                "Runner storage must be an absolute path".to_owned(),
            ));
        }
        self.state
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| RunnerError::Busy)?;
        Ok(ActiveGuard(self.state.clone()))
    }

    /// Starts explicit dependency preparation on a worker; never performs GUI-thread I/O.
    pub fn prepare(&self, request: PrepareRequest) -> Result<TaskHandle> {
        validate_timeout(request.timeout)?;
        let guard = self.acquire()?;
        let storage = self.state.storage.clone();
        let id = task_id();
        let worker_id = id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (events, receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        thread::Builder::new()
            .name("runshelf-prepare".to_owned())
            .spawn(move || {
                let _ = events.send(RunnerEvent::Started {
                    task_id: worker_id.clone(),
                    phase: Phase::Prepare,
                });
                let result = (|| {
                    let dir = storage.join("preparations").join(&worker_id);
                    fs::create_dir_all(&dir)?;
                    let mut log = fs::File::create(dir.join("prepare.log"))?;
                    let mut control = ProcessControl {
                        cancel: &worker_cancel,
                        deadline: deadline(request.timeout)?,
                        events: &events,
                        log: &mut log,
                        secrets: &[],
                    };
                    prepare::prepare(&storage, &worker_id, request, &mut control)
                })();
                drop(guard);
                let terminal = match result {
                    Ok(environment) => RunnerEvent::Prepared {
                        environment: Box::new(environment),
                    },
                    Err(RunnerError::Cancelled) => RunnerEvent::Cancelled,
                    Err(error) => RunnerEvent::Failed {
                        message: error.to_string(),
                    },
                };
                let _ = events.send(terminal);
            })?;
        Ok(TaskHandle {
            id,
            events: receiver,
            cancel,
        })
    }

    pub fn run(&self, request: RunRequest) -> Result<TaskHandle> {
        validate_timeout(request.timeout)?;
        validate_environment(&request)?;
        let guard = self.acquire()?;
        let storage = self.state.storage.clone();
        let id = task_id();
        let worker_id = id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (events, receiver) = mpsc::sync_channel(EVENT_CAPACITY);
        thread::Builder::new()
            .name("runshelf-run".to_owned())
            .spawn(move || {
                let _ = events.send(RunnerEvent::Started {
                    task_id: worker_id.clone(),
                    phase: Phase::Run,
                });
                let result = run_internal(&storage, &worker_id, request, &worker_cancel, &events);
                drop(guard);
                let terminal = match result {
                    Ok(result) => RunnerEvent::Finished { result },
                    Err(RunnerError::Cancelled) => RunnerEvent::Cancelled,
                    Err(error) => RunnerEvent::Failed {
                        message: error.to_string(),
                    },
                };
                let _ = events.send(terminal);
            })?;
        Ok(TaskHandle {
            id,
            events: receiver,
            cancel,
        })
    }

    /// Most recent receipt. Run always independently checks source/runtime freshness.
    pub fn prepared(&self, package_id: &str) -> Result<Option<PreparedEnvironment>> {
        Ok(prepare::prepared_receipts(
            &self
                .state
                .storage
                .join("prepared")
                .join(prepare::package_key(package_id)),
        )?
        .into_iter()
        .find(|p| p.schema_version == 1 && p.package.id == package_id && p.interpreter.is_file()))
    }

    pub fn history(&self, package_id: &str) -> Result<Vec<RunResult>> {
        let root = self.state.storage.join("runs");
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                if let Ok(bytes) = fs::read(entry.path().join("result.json")) {
                    if let Ok(result) = serde_json::from_slice::<RunResult>(&bytes) {
                        if result.package_id == package_id {
                            results.push(result);
                        }
                    }
                }
            }
        }
        results.sort_by_key(|r| std::cmp::Reverse(r.started_at_ms));
        Ok(results)
    }
}

fn deadline(timeout: Duration) -> Result<Instant> {
    Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| RunnerError::Invalid("Timeout is too large".to_owned()))
}
fn validate_timeout(timeout: Duration) -> Result<()> {
    if timeout.is_zero() {
        return Err(RunnerError::Invalid("Timeout must be positive".to_owned()));
    }
    deadline(timeout)?;
    Ok(())
}

fn validate_environment(request: &RunRequest) -> Result<()> {
    for (key, value) in request.env.iter().chain(request.secrets.iter()) {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            return Err(RunnerError::Invalid(
                "Invalid environment variable name or value".to_owned(),
            ));
        }
        if value.len() > 16_384 {
            return Err(RunnerError::Invalid(
                "Environment values must be at most 16 KiB".to_owned(),
            ));
        }
    }
    // A secret passed through argv could be exposed in process listings and history.
    if request
        .secrets
        .values()
        .filter(|v| !v.is_empty())
        .any(|secret| request.args.iter().any(|arg| arg.contains(secret)))
    {
        return Err(RunnerError::Invalid(
            "Secret values must not be passed as command-line arguments".to_owned(),
        ));
    }
    if request.args.iter().any(|arg| arg.contains('\0')) {
        return Err(RunnerError::Invalid(
            "Arguments cannot contain NUL".to_owned(),
        ));
    }
    Ok(())
}

fn validate_receipt(storage: &Path, prepared: &PreparedEnvironment) -> Result<()> {
    if prepared.schema_version != 1 {
        return Err(RunnerError::Invalid(
            "Unsupported prepared-environment receipt version".to_owned(),
        ));
    }
    let root = fs::canonicalize(storage.join("prepared"))?;
    let receipt_path = fs::canonicalize(&prepared.receipt_path)?;
    if !receipt_path.starts_with(&root) {
        return Err(RunnerError::Invalid(
            "Preparation receipt is outside this runner's storage".to_owned(),
        ));
    }
    let saved: PreparedEnvironment = serde_json::from_slice(&fs::read(&receipt_path)?)?;
    if serde_json::to_value(saved)? != serde_json::to_value(prepared)? {
        return Err(RunnerError::Invalid(
            "Prepared environment does not match its saved receipt".to_owned(),
        ));
    }
    if prepare::source_hash(&prepared.source_dir)? != prepared.source_hash
        || prepare::source_hash(&prepared.package_dir)? != prepared.package_hash
    {
        return Err(RunnerError::Invalid(
            "Package changed. Prepare its components again before running".to_owned(),
        ));
    }
    prepare::absolute_executable(&prepared.interpreter)?;
    Ok(())
}

fn artifact_paths(root: &Path) -> Result<Vec<PathBuf>> {
    fn visit(root: &Path, at: &Path, results: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(at)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                visit(root, &entry.path(), results)?;
            } else if meta.is_file() {
                results.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .map_err(|e| RunnerError::Invalid(e.to_string()))?
                        .to_path_buf(),
                );
            }
            // Never follow symlinks created by a script while collecting artifacts.
        }
        Ok(())
    }
    let mut paths = Vec::new();
    visit(root, root, &mut paths)?;
    paths.sort();
    Ok(paths)
}

fn run_internal(
    storage: &Path,
    id: &str,
    request: RunRequest,
    cancel: &AtomicBool,
    events: &mpsc::SyncSender<RunnerEvent>,
) -> Result<RunResult> {
    validate_receipt(storage, &request.prepared)?;
    let started_at_ms = now_ms();
    let run_dir = storage.join("runs").join(id);
    let output_dir = run_dir.join("artifacts");
    fs::create_dir_all(&output_dir)?;
    let log_path = run_dir.join("run.log");
    let mut log = fs::File::create(&log_path)?;
    let secret_values: Vec<_> = request
        .secrets
        .values()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    let mut control = ProcessControl {
        cancel,
        deadline: deadline(request.timeout)?,
        events,
        log: &mut log,
        secrets: &secret_values,
    };
    let version = prepare::probe_version(
        &request.prepared.interpreter,
        &request.prepared.package.runtime,
        &output_dir,
        &mut control,
    )?;
    if version != request.prepared.runtime_version {
        return Err(RunnerError::Invalid(
            "Interpreter version changed. Prepare components again".to_owned(),
        ));
    }
    let entry = prepare::checked_file(
        &request.prepared.package_dir,
        &request.prepared.package.entry,
    )?;
    let mut env = base_env(&request.prepared.interpreter);
    env.extend(request.env);
    env.extend(request.secrets);
    env.insert(
        "RUNSHELF_OUTPUT_DIR".to_owned(),
        output_dir.to_string_lossy().into_owned(),
    );
    env.insert(
        "RUNSHELF_RESULT_PATH".to_owned(),
        output_dir
            .join("result.json")
            .to_string_lossy()
            .into_owned(),
    );
    let mut args = vec![entry.into_os_string()];
    args.extend(request.args.into_iter().map(Into::into));
    let outcome = execute(
        ProcessSpec {
            executable: request.prepared.interpreter,
            args,
            cwd: output_dir.clone(),
            env,
        },
        &mut control,
    );
    let (status, exit_code) = match outcome {
        Ok(report) => (
            if report.exit_code == Some(0) {
                RunStatus::Succeeded
            } else {
                RunStatus::Failed
            },
            report.exit_code,
        ),
        Err(RunnerError::Cancelled) => (RunStatus::Cancelled, None),
        Err(RunnerError::TimedOut) => (RunStatus::TimedOut, None),
        Err(error) => {
            control
                .log
                .write_all(format!("\n[Runner] {error}\n").as_bytes())?;
            (RunStatus::Failed, None)
        }
    };
    control.log.sync_all()?;
    // Only paths/status/timestamps are persisted. Parameters and env are intentionally absent.
    let result = RunResult {
        run_id: id.to_owned(),
        package_id: request.prepared.package.id,
        status,
        exit_code,
        started_at_ms,
        finished_at_ms: now_ms(),
        artifacts: artifact_paths(&output_dir)?,
        output_dir,
        log_path,
    };
    prepare::write_json(&run_dir.join("result.json"), &result)?;
    Ok(result)
}
