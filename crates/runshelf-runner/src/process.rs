use crate::types::{OutputStream, Result, RunnerError, RunnerEvent};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) struct ProcessSpec {
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
}

pub(crate) struct ProcessControl<'a> {
    pub cancel: &'a AtomicBool,
    pub deadline: Instant,
    pub events: &'a SyncSender<RunnerEvent>,
    pub log: &'a mut File,
    pub secrets: &'a [String],
}

pub(crate) struct ProcessReport {
    pub exit_code: Option<i32>,
    pub stdout: String,
}

/// A bounded allowlist, not the application's entire inherited environment.
pub(crate) fn base_env(executable: &Path) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    for key in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "HOME",
        "USERPROFILE",
        "LANG",
        "LC_ALL",
    ] {
        if let Ok(value) = std::env::var(key) {
            vars.insert(key.to_owned(), value);
        }
    }
    let mut paths = Vec::new();
    if let Some(parent) = executable.parent() {
        paths.push(parent.to_path_buf());
    }
    // Installers and trusted packages may need standard compiler/system utilities.
    #[cfg(unix)]
    paths.extend([
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
        PathBuf::from("/usr/sbin"),
    ]);
    #[cfg(windows)]
    if let Some(root) = vars.get("SystemRoot") {
        paths.push(PathBuf::from(root).join("System32"));
    }
    if let Ok(path) = std::env::join_paths(paths) {
        vars.insert("PATH".to_owned(), path.to_string_lossy().into_owned());
    }
    vars.insert("PYTHONUNBUFFERED".to_owned(), "1".to_owned());
    vars.insert("PYTHONNOUSERSITE".to_owned(), "1".to_owned());
    vars
}

/// Keeps enough trailing bytes to mask secrets split across arbitrary pipe reads.
struct Redactor {
    secrets: Vec<Vec<u8>>,
    pending: Vec<u8>,
    retain: usize,
}

impl Redactor {
    fn new(secrets: &[String]) -> Self {
        let mut secrets: Vec<_> = secrets
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_bytes().to_vec())
            .collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let retain = secrets.iter().map(Vec::len).max().unwrap_or(1) - 1;
        Self {
            secrets,
            pending: Vec::new(),
            retain,
        }
    }

    fn push(&mut self, data: &[u8], final_chunk: bool) -> String {
        self.pending.extend_from_slice(data);
        let safe = if final_chunk {
            self.pending.len()
        } else {
            self.pending.len().saturating_sub(self.retain)
        };
        let mut out = Vec::new();
        let mut at = 0;
        while at < safe {
            if let Some(secret) = self
                .secrets
                .iter()
                .find(|s| self.pending[at..].starts_with(s))
            {
                out.extend_from_slice(b"[REDACTED]");
                at += secret.len();
            } else {
                // Emit complete UTF-8 characters when available, preserving split reads.
                let width = match self.pending[at] {
                    0..=127 => 1,
                    192..=223 => 2,
                    224..=239 => 3,
                    240..=247 => 4,
                    _ => 1,
                };
                if at + width > self.pending.len() && !final_chunk {
                    break;
                }
                let end = (at + width).min(self.pending.len());
                out.extend_from_slice(&self.pending[at..end]);
                at = end;
            }
        }
        self.pending.drain(..at);
        String::from_utf8_lossy(&out).into_owned()
    }
}

fn read_pipe(
    mut pipe: impl Read + Send + 'static,
    stream: OutputStream,
    tx: SyncSender<(OutputStream, Vec<u8>)>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0_u8; 8192];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send((stream, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    })
}

fn append(
    control: &mut ProcessControl<'_>,
    stream: OutputStream,
    text: String,
    captured: &mut String,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    control.log.write_all(text.as_bytes())?;
    if stream == OutputStream::Stdout && captured.len() < 65_536 {
        captured.extend(text.chars().take(65_536 - captured.len()));
    }
    // GUI backpressure must not block draining the child pipes. Full logs remain on disk.
    let _ = control
        .events
        .try_send(RunnerEvent::Output { stream, text });
    Ok(())
}

pub(crate) fn execute(
    spec: ProcessSpec,
    control: &mut ProcessControl<'_>,
) -> Result<ProcessReport> {
    if control.cancel.load(Ordering::Acquire) {
        return Err(RunnerError::Cancelled);
    }
    if Instant::now() >= control.deadline {
        return Err(RunnerError::TimedOut);
    }
    let mut command = Command::new(&spec.executable);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(&spec.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_group(&mut command);
    let mut child = command.spawn()?;
    let group = match ProcessGroup::attach(&mut child) {
        Ok(group) => group,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (tx, rx) = mpsc::sync_channel(64);
    let readers = [
        read_pipe(stdout, OutputStream::Stdout, tx.clone()),
        read_pipe(stderr, OutputStream::Stderr, tx),
    ];
    let mut redact_out = Redactor::new(control.secrets);
    let mut redact_err = Redactor::new(control.secrets);
    let mut captured = String::new();
    let mut stopping = None;
    let mut reason = None;
    let mut exit = None;
    let mut pipes_closed = false;
    let mut io_error = None;
    loop {
        if stopping.is_none() {
            if control.cancel.load(Ordering::Acquire) {
                reason = Some(RunnerError::Cancelled);
            } else if Instant::now() >= control.deadline {
                reason = Some(RunnerError::TimedOut);
            }
            if reason.is_some() {
                group.terminate(false);
                stopping = Some(Instant::now());
            }
        }
        if stopping.is_some_and(|at| at.elapsed() >= Duration::from_millis(500)) {
            group.terminate(true);
        }
        if exit.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit = Some(status);
                    group.terminate(true);
                }
                Ok(None) => {}
                Err(error) => {
                    group.terminate(true);
                    let _ = child.wait();
                    io_error = Some(error);
                    break;
                }
            }
        }
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok((stream, bytes)) => {
                let redactor = if stream == OutputStream::Stdout {
                    &mut redact_out
                } else {
                    &mut redact_err
                };
                if let Err(error) =
                    append(control, stream, redactor.push(&bytes, false), &mut captured)
                {
                    group.terminate(true);
                    let _ = child.wait();
                    io_error = Some(std::io::Error::other(error.to_string()));
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => pipes_closed = true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if exit.is_some() && pipes_closed {
            break;
        }
    }
    // On an error stop readers before joining; dropping rx releases blocked bounded sends.
    drop(rx);
    for reader in readers {
        let _ = reader.join();
    }
    append(
        control,
        OutputStream::Stdout,
        redact_out.push(&[], true),
        &mut captured,
    )?;
    append(
        control,
        OutputStream::Stderr,
        redact_err.push(&[], true),
        &mut captured,
    )?;
    control.log.flush()?;
    if let Some(error) = io_error {
        return Err(error.into());
    }
    if let Some(reason) = reason {
        return Err(reason);
    }
    Ok(ProcessReport {
        exit_code: exit.and_then(|s| s.code()),
        stdout: captured,
    })
}

#[cfg(unix)]
fn configure_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(unix)]
struct ProcessGroup(u32);
#[cfg(unix)]
impl ProcessGroup {
    fn attach(child: &mut Child) -> std::io::Result<Self> {
        Ok(Self(child.id()))
    }
    fn terminate(&self, force: bool) {
        // Negative PID addresses the process group created atomically during spawn.
        unsafe {
            libc::kill(
                -(self.0 as i32),
                if force { libc::SIGKILL } else { libc::SIGTERM },
            );
        }
    }
}
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate(true);
    }
}

#[cfg(windows)]
fn configure_group(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED};
    command.creation_flags(CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(windows)]
struct ProcessGroup {
    job: windows_sys::Win32::Foundation::HANDLE,
    pid: u32,
}
#[cfg(windows)]
impl ProcessGroup {
    fn attach(child: &mut Child) -> std::io::Result<Self> {
        use std::{
            mem::{size_of, zeroed},
            os::windows::io::AsRawHandle,
        };
        use windows_sys::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            System::{
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                    THREADENTRY32,
                },
                JobObjects::{
                    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                },
                Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
            },
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let group = Self {
                job,
                pid: child.id(),
            };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, child.as_raw_handle() as _) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            // std::process does not expose the primary thread handle. The process is
            // suspended, so enumerate its sole initial thread, assign the Job, then resume.
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            let mut entry: THREADENTRY32 = zeroed();
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut found = false;
            let mut next = Thread32First(snapshot, &mut entry);
            while next != 0 {
                if entry.th32OwnerProcessID == child.id() {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        found = ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                    break;
                }
                next = Thread32Next(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
            if !found {
                return Err(std::io::Error::other(
                    "Cannot resume child after assigning Windows Job Object",
                ));
            }
            Ok(group)
        }
    }
    fn terminate(&self, force: bool) {
        unsafe {
            if force {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job, 1);
            } else {
                windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(
                    windows_sys::Win32::System::Console::CTRL_BREAK_EVENT,
                    self.pid,
                );
            }
        }
    }
}
#[cfg(windows)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redacts_secrets_split_across_reads_and_preserves_unicode() {
        let mut r = Redactor::new(&["secret-token".to_owned(), "token".to_owned()]);
        let mut out = r.push("начало sec".as_bytes(), false);
        out += &r.push(b"ret-to", false);
        out += &r.push("ken конец".as_bytes(), false);
        out += &r.push(&[], true);
        assert_eq!(out, "начало [REDACTED] конец");
    }
}
