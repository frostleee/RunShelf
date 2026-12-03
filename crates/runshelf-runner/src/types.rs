use runshelf_core::ToolPackage;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::mpsc::Receiver, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("A preparation or run is already active")]
    Busy,
    #[error("Invalid request: {0}")]
    Invalid(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid metadata: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Operation cancelled")]
    Cancelled,
    #[error("Operation timed out")]
    TimedOut,
    #[error("Process failed with exit code {0:?}")]
    ProcessFailed(Option<i32>),
}

pub type Result<T> = std::result::Result<T, RunnerError>;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Phase {
    Prepare,
    Run,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunStatus {
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

/// A successful preparation receipt. It never contains environment values or secrets.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreparedEnvironment {
    pub schema_version: u32,
    pub package: ToolPackage,
    pub source_dir: PathBuf,
    pub package_dir: PathBuf,
    pub interpreter: PathBuf,
    pub runtime_executable: PathBuf,
    pub runtime_version: String,
    pub fingerprint: String,
    pub source_hash: String,
    pub package_hash: String,
    pub receipt_path: PathBuf,
}

pub struct PrepareRequest {
    pub package: ToolPackage,
    pub package_dir: PathBuf,
    /// Explicit, absolute Node.js or Python executable. No PATH lookup at run time.
    pub runtime_executable: PathBuf,
    /// Absolute npm-cli.js path. Required only for a Node package with dependencies.
    pub npm_cli: Option<PathBuf>,
    pub timeout: Duration,
}

/// Deliberately neither Debug nor Serialize: it contains values intended only for the child.
pub struct RunRequest {
    pub prepared: PreparedEnvironment,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
    pub timeout: Duration,
}

impl RunRequest {
    pub fn new(prepared: PreparedEnvironment) -> Self {
        Self {
            prepared,
            args: Vec::new(),
            env: BTreeMap::new(),
            secrets: BTreeMap::new(),
            timeout: Duration::from_secs(300),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunResult {
    pub run_id: String,
    pub package_id: String,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub output_dir: PathBuf,
    pub log_path: PathBuf,
    /// Relative paths inside output_dir. Logs and run metadata live outside that directory.
    pub artifacts: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum RunnerEvent {
    Started {
        task_id: String,
        phase: Phase,
    },
    Output {
        stream: OutputStream,
        text: String,
    },
    Prepared {
        environment: Box<PreparedEnvironment>,
    },
    Finished {
        result: RunResult,
    },
    Failed {
        message: String,
    },
    Cancelled,
}

pub struct TaskHandle {
    pub id: String,
    pub events: Receiver<RunnerEvent>,
    pub(crate) cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl TaskHandle {
    pub fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
