use crate::{
    process::{base_env, execute, ProcessControl, ProcessSpec},
    types::{PrepareRequest, PreparedEnvironment, Result, RunnerError},
};
use runshelf_core::Runtime;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::Ordering,
    time::Instant,
};

const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) fn package_key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

pub(crate) fn absolute_executable(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(RunnerError::Invalid(
            "Interpreter path must be absolute".to_owned(),
        ));
    }
    if !path.is_file() {
        return Err(RunnerError::Invalid(
            "Interpreter does not exist".to_owned(),
        ));
    }
    // Keep venv's symlink path: canonicalizing it would bypass venv discovery.
    Ok(path.to_path_buf())
}

pub(crate) fn safe_relative(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(RunnerError::Invalid(
            "Package path must be a non-empty relative path without traversal".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn checked_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    safe_relative(relative)?;
    let path = root.join(relative);
    let actual = fs::canonicalize(&path)?;
    let root = fs::canonicalize(root)?;
    if !actual.starts_with(&root) || !actual.is_file() {
        return Err(RunnerError::Invalid(
            "Package entry/dependency escapes its package or is not a file".to_owned(),
        ));
    }
    // Return the package path, not a dereferenced interpreter path.
    Ok(path)
}

fn excluded(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(".git" | "node_modules" | ".venv" | "venv" | ".env" | ".DS_Store" | "__pycache__")
    )
}

fn source_files(root: &Path) -> Result<Vec<PathBuf>> {
    fn visit(root: &Path, at: &Path, files: &mut Vec<PathBuf>, bytes: &mut u64) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(at)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if excluded(&entry.file_name()) {
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() {
                return Err(RunnerError::Invalid(
                    "Symlinks are not allowed in source packages".to_owned(),
                ));
            }
            if meta.is_dir() {
                visit(root, &entry.path(), files, bytes)?;
            } else if meta.is_file() {
                *bytes = bytes.saturating_add(meta.len());
                if files.len() >= MAX_FILES || *bytes > MAX_BYTES {
                    return Err(RunnerError::Invalid(
                        "Package exceeds runner copy limits".to_owned(),
                    ));
                }
                files.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .map_err(|e| RunnerError::Invalid(e.to_string()))?
                        .to_path_buf(),
                );
            } else {
                return Err(RunnerError::Invalid(
                    "Special files are not allowed in packages".to_owned(),
                ));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    let mut bytes = 0;
    visit(root, root, &mut files, &mut bytes)?;
    Ok(files)
}

pub(crate) fn source_hash(root: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    for path in source_files(root)? {
        let name = path.to_string_lossy();
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        let mut f = fs::File::open(root.join(&path))?;
        digest.update(f.metadata()?.len().to_le_bytes());
        let mut buf = [0; 16384];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn copy_source(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for path in source_files(source)? {
        let target = destination.join(&path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source.join(&path), target)?;
    }
    Ok(())
}

pub(crate) fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let temp = path.with_extension("json.tmp");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)?;
    Ok(())
}

pub(crate) fn probe_version(
    executable: &Path,
    runtime: &Runtime,
    cwd: &Path,
    control: &mut ProcessControl<'_>,
) -> Result<String> {
    let report = execute(
        ProcessSpec {
            executable: executable.to_path_buf(),
            args: vec![OsString::from("--version")],
            cwd: cwd.to_path_buf(),
            env: base_env(executable),
        },
        control,
    )?;
    if report.exit_code != Some(0) {
        return Err(RunnerError::ProcessFailed(report.exit_code));
    }
    let version = report.stdout.trim().to_owned();
    let valid = match runtime {
        Runtime::Node => version.starts_with('v'),
        Runtime::Python => version.starts_with("Python 3."),
    };
    if !valid {
        return Err(RunnerError::Invalid(
            "Selected executable is not the expected Node.js / Python 3 interpreter".to_owned(),
        ));
    }
    Ok(version)
}

fn find_npm(interpreter: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_absolute() && path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(RunnerError::Invalid(
            "npm-cli.js path must be an existing absolute file".to_owned(),
        ));
    }
    let bin = interpreter
        .parent()
        .ok_or_else(|| RunnerError::Invalid("Interpreter has no parent directory".to_owned()))?;
    let candidates = [
        bin.join("node_modules/npm/bin/npm-cli.js"),
        bin.join("../lib/node_modules/npm/bin/npm-cli.js"),
        bin.join("../share/nodejs/npm/bin/npm-cli.js"),
    ];
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(fs::canonicalize)
        .transpose()?
        .ok_or_else(|| {
            RunnerError::Invalid("Cannot find npm-cli.js; choose its absolute path".to_owned())
        })
}

pub(crate) fn prepare(
    storage: &Path,
    task_id: &str,
    request: PrepareRequest,
    control: &mut ProcessControl<'_>,
) -> Result<PreparedEnvironment> {
    fn check_cancel(control: &ProcessControl<'_>) -> Result<()> {
        if control.cancel.load(Ordering::Acquire) {
            return Err(RunnerError::Cancelled);
        }
        if Instant::now() >= control.deadline {
            return Err(RunnerError::TimedOut);
        }
        Ok(())
    }
    check_cancel(control)?;
    let source = fs::canonicalize(&request.package_dir)?;
    let runtime = absolute_executable(&request.runtime_executable)?;
    checked_file(&source, &request.package.entry)?;
    if let Some(requirements) = &request.package.dependencies.requirements {
        checked_file(&source, requirements)?;
    }
    let hash = source_hash(&source)?;
    let version = probe_version(&runtime, &request.package.runtime, &source, control)?;
    let mut digest = Sha256::new();
    digest.update(hash.as_bytes());
    digest.update(version.as_bytes());
    digest.update(runtime.to_string_lossy().as_bytes());
    digest.update(serde_json::to_vec(&request.package)?);
    let fingerprint = format!("{:x}", digest.finalize());
    let package_root = storage
        .join("prepared")
        .join(package_key(&request.package.id));
    fs::create_dir_all(&package_root)?;
    for previous in prepared_receipts(&package_root)? {
        if previous.fingerprint == fingerprint
            && previous.interpreter.is_file()
            && previous.package_dir.is_dir()
            && source_hash(&previous.package_dir).is_ok_and(|hash| hash == previous.package_hash)
        {
            check_cancel(control)?;
            return Ok(previous);
        }
    }
    // venv is created at its permanent location: moving a prepared venv can break paths.
    // No ready receipt is visible until *all* preparation commands have succeeded.
    let root = package_root.join(task_id);
    fs::create_dir(&root)?;
    let result = (|| {
        let package_dir = root.join("package");
        copy_source(&source, &package_dir)?;
        check_cancel(control)?;
        if source_hash(&package_dir)? != hash || source_hash(&source)? != hash {
            return Err(RunnerError::Invalid(
                "Package changed while being prepared".to_owned(),
            ));
        }
        let interpreter = match request.package.runtime {
            Runtime::Node => {
                if request.package.dependencies.npm {
                    let npm = find_npm(&runtime, request.npm_cli.as_deref())?;
                    let locked = package_dir.join("package-lock.json").is_file()
                        || package_dir.join("npm-shrinkwrap.json").is_file();
                    let args = vec![
                        npm.into_os_string(),
                        OsString::from(if locked { "ci" } else { "install" }),
                        "--no-audit".into(),
                        "--no-fund".into(),
                    ];
                    let report = execute(
                        ProcessSpec {
                            executable: runtime.clone(),
                            args,
                            cwd: package_dir.clone(),
                            env: base_env(&runtime),
                        },
                        control,
                    )?;
                    if report.exit_code != Some(0) {
                        return Err(RunnerError::ProcessFailed(report.exit_code));
                    }
                }
                runtime.clone()
            }
            Runtime::Python => {
                let venv = root.join("venv");
                let report = execute(
                    ProcessSpec {
                        executable: runtime.clone(),
                        args: vec!["-m".into(), "venv".into(), venv.clone().into_os_string()],
                        cwd: package_dir.clone(),
                        env: base_env(&runtime),
                    },
                    control,
                )?;
                if report.exit_code != Some(0) {
                    return Err(RunnerError::ProcessFailed(report.exit_code));
                }
                let python = if cfg!(windows) {
                    venv.join("Scripts/python.exe")
                } else {
                    venv.join("bin/python")
                };
                absolute_executable(&python)?;
                if let Some(requirements) = &request.package.dependencies.requirements {
                    let req = checked_file(&package_dir, requirements)?;
                    let report = execute(
                        ProcessSpec {
                            executable: python.clone(),
                            args: vec![
                                "-m".into(),
                                "pip".into(),
                                "install".into(),
                                "--disable-pip-version-check".into(),
                                "-r".into(),
                                req.into_os_string(),
                            ],
                            cwd: package_dir.clone(),
                            env: base_env(&python),
                        },
                        control,
                    )?;
                    if report.exit_code != Some(0) {
                        return Err(RunnerError::ProcessFailed(report.exit_code));
                    }
                }
                python
            }
        };
        let package_hash = source_hash(&package_dir)?;
        check_cancel(control)?;
        let prepared = PreparedEnvironment {
            schema_version: 1,
            package: request.package,
            source_dir: source,
            package_dir,
            interpreter,
            runtime_executable: runtime,
            runtime_version: version,
            fingerprint,
            source_hash: hash,
            package_hash,
            receipt_path: root.join("ready.json"),
        };
        write_json(&prepared.receipt_path, &prepared)?;
        Ok(prepared)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&root);
    }
    result
}

pub(crate) fn prepared_receipts(package_root: &Path) -> Result<Vec<PreparedEnvironment>> {
    if !package_root.exists() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<_> = fs::read_dir(package_root)?.collect::<std::io::Result<_>>()?;
    paths.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    let mut receipts = Vec::new();
    for entry in paths {
        if entry.file_type()?.is_dir() {
            let receipt = entry.path().join("ready.json");
            if let Ok(bytes) = fs::read(receipt) {
                if let Ok(prepared) = serde_json::from_slice::<PreparedEnvironment>(&bytes) {
                    receipts.push(prepared);
                }
            }
        }
    }
    Ok(receipts)
}
