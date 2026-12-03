use runshelf_core::{DependencySpec, Runtime, ToolPackage};
use runshelf_runner::{
    PrepareRequest, PreparedEnvironment, RunRequest, RunResult, RunStatus, Runner, RunnerError,
    RunnerEvent, TaskHandle,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn runtime(name: &str) -> Option<PathBuf> {
    let configured = std::env::var(if name == "node" {
        "RUNSHELF_TEST_NODE"
    } else {
        "RUNSHELF_TEST_PYTHON"
    })
    .ok()
    .map(PathBuf::from);
    configured.filter(|p| p.is_file()).or_else(|| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|p| {
                p.join(if cfg!(windows) {
                    format!("{name}.exe")
                } else {
                    name.to_owned()
                })
            })
            .find(|p| p.is_file())
    })
}

fn package(root: &Path, runtime: Runtime, script: &str) -> ToolPackage {
    let entry = if runtime == Runtime::Node {
        "demo tool.js"
    } else {
        "demo tool.py"
    };
    fs::create_dir_all(root).unwrap();
    fs::write(root.join(entry), script).unwrap();
    ToolPackage {
        schema_version: 1,
        id: "demo-package".to_owned(),
        name: "Демонстрация".to_owned(),
        description: String::new(),
        runtime,
        entry: entry.into(),
        fields: Vec::new(),
        env_fields: Vec::new(),
        dependencies: DependencySpec::default(),
    }
}

fn prepared(
    runner: &Runner,
    root: &Path,
    package: ToolPackage,
    executable: PathBuf,
) -> PreparedEnvironment {
    let task = runner
        .prepare(PrepareRequest {
            package,
            package_dir: root.to_path_buf(),
            runtime_executable: executable,
            npm_cli: None,
            timeout: Duration::from_secs(60),
        })
        .unwrap();
    loop {
        match task.events.recv_timeout(Duration::from_secs(65)).unwrap() {
            RunnerEvent::Prepared { environment } => return *environment,
            RunnerEvent::Failed { message } => panic!("Prepare failed: {message}"),
            RunnerEvent::Cancelled => panic!("Unexpected cancellation"),
            _ => {}
        }
    }
}

fn finished(task: &TaskHandle) -> RunResult {
    loop {
        match task.events.recv_timeout(Duration::from_secs(65)).unwrap() {
            RunnerEvent::Finished { result } => {
                assert!(
                    task.events
                        .recv_timeout(Duration::from_millis(100))
                        .is_err(),
                    "one terminal event"
                );
                return result;
            }
            RunnerEvent::Failed { message } => panic!("Run failed before result: {message}"),
            RunnerEvent::Cancelled => panic!("Run should persist a cancelled RunResult"),
            _ => {}
        }
    }
}

#[test]
fn node_prepare_run_redacts_logs_preserves_argv_and_persists_history() {
    let Some(node) = runtime("node") else {
        eprintln!("SKIP Node runtime absent");
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("пакет с пробелами");
    let tool = package(
        &source,
        Runtime::Node,
        r#"
const fs = require('fs');
fs.writeFileSync('result.json', JSON.stringify({schema_version:1,text:'готово',metrics:{rows:42},files:[]}));
fs.writeFileSync('argv.json', JSON.stringify(process.argv.slice(2)));
fs.writeFileSync('env.json', JSON.stringify({allowed:process.env.DEMO_REGION,leaked:process.env.RUNSHELF_TEST_NOT_ALLOWED || null}));
process.stdout.write('prefix ' + process.env.API_TOKEN.slice(0,4));
setTimeout(() => { process.stdout.write(process.env.API_TOKEN.slice(4) + ' suffix\n'); console.error('ошибка: ' + process.env.API_TOKEN); }, 40);
"#,
    );
    std::env::set_var("RUNSHELF_TEST_NOT_ALLOWED", "not-in-child");
    let storage = temp.path().join("storage");
    let runner = Runner::new(storage.clone());
    let ready = prepared(&runner, &source, tool, node);
    assert!(!runner.is_busy());
    assert!(ready.receipt_path.is_file());
    assert_eq!(
        runner
            .prepared("demo-package")
            .unwrap()
            .unwrap()
            .fingerprint,
        ready.fingerprint
    );
    let mut request = RunRequest::new(ready);
    let argument = "--value=два слова ; $(touch should-not-exist) & \"quoted\"";
    request.args = vec![argument.to_owned()];
    request.env.insert("DEMO_REGION".into(), "demo".into());
    request
        .secrets
        .insert("API_TOKEN".into(), "DEMO_SECRET_123".into());
    let task = runner.run(request).unwrap();
    let result = finished(&task);
    std::env::remove_var("RUNSHELF_TEST_NOT_ALLOWED");
    assert_eq!(result.status, RunStatus::Succeeded);
    let log = fs::read_to_string(&result.log_path).unwrap();
    assert!(!log.contains("DEMO_SECRET_123"));
    assert!(log.contains("[REDACTED]"));
    assert!(log.contains("ошибка"));
    let argv: Vec<String> =
        serde_json::from_slice(&fs::read(result.output_dir.join("argv.json")).unwrap()).unwrap();
    assert_eq!(argv, vec![argument]);
    let env: serde_json::Value =
        serde_json::from_slice(&fs::read(result.output_dir.join("env.json")).unwrap()).unwrap();
    assert_eq!(env["allowed"], "demo");
    assert!(env["leaked"].is_null());
    assert!(!result.output_dir.join("should-not-exist").exists());
    assert!(result.artifacts.contains(&PathBuf::from("result.json")));
    let persisted = fs::read_to_string(
        storage
            .join("runs")
            .join(&result.run_id)
            .join("result.json"),
    )
    .unwrap();
    assert!(!persisted.contains("DEMO_SECRET_123"));
    assert!(!persisted.contains(argument));
    assert_eq!(runner.history("demo-package").unwrap().len(), 1);
    assert!(Runner::new(storage)
        .prepared("demo-package")
        .unwrap()
        .is_some());
}

#[test]
fn python_prepares_real_venv_and_runs_without_activation() {
    let Some(python) = runtime("python3") else {
        eprintln!("SKIP Python runtime absent");
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("python пакет");
    let mut tool = package(&source, Runtime::Python, "import sys, json, os\nprint('python ready', flush=True)\nwith open('result.json','w') as f: json.dump({'venv':sys.prefix != sys.base_prefix,'args':sys.argv[1:],'env':os.getenv('DEMO_REGION')},f)\n");
    fs::write(
        source.join("requirements.txt"),
        "# No network packages needed in this fixture\n",
    )
    .unwrap();
    tool.dependencies.requirements = Some("requirements.txt".into());
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool, python);
    assert!(ready.interpreter.to_string_lossy().contains("venv"));
    let mut request = RunRequest::new(ready);
    request.args.push("--days=7".into());
    request.env.insert("DEMO_REGION".into(), "demo".into());
    let result = finished(&runner.run(request).unwrap());
    assert_eq!(result.status, RunStatus::Succeeded);
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(result.output_dir.join("result.json")).unwrap()).unwrap();
    assert_eq!(data["venv"], true);
    assert_eq!(data["args"][0], "--days=7");
    assert_eq!(data["env"], "demo");
}

#[test]
fn failed_preparation_never_emits_ready_and_releases_busy_gate() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let mut tool = package(&source, Runtime::Node, "console.log('unused');");
    tool.dependencies.npm = true;
    let fake_npm = temp.path().join("npm-cli.js");
    fs::write(
        &fake_npm,
        "console.error('install failed');process.exit(19)",
    )
    .unwrap();
    let runner = Runner::new(temp.path().join("storage"));
    let task = runner
        .prepare(PrepareRequest {
            package: tool,
            package_dir: source,
            runtime_executable: node,
            npm_cli: Some(fake_npm),
            timeout: Duration::from_secs(10),
        })
        .unwrap();
    loop {
        match task.events.recv_timeout(Duration::from_secs(15)).unwrap() {
            RunnerEvent::Failed { message } => {
                assert!(message.contains("19"));
                break;
            }
            RunnerEvent::Prepared { .. } => panic!("Failed preparation cannot become ready"),
            _ => {}
        }
    }
    assert!(!runner.is_busy());
    assert!(runner.prepared("demo-package").unwrap().is_none());
}

#[test]
fn busy_cancel_and_timeout_are_terminal_and_recorded() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let tool = package(
        &source,
        Runtime::Node,
        "console.log('running');setInterval(()=>{},1000);",
    );
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool, node);
    let first = runner.run(RunRequest::new(ready.clone())).unwrap();
    assert!(matches!(
        runner.run(RunRequest::new(ready.clone())),
        Err(RunnerError::Busy)
    ));
    loop {
        if matches!(first.events.recv_timeout(Duration::from_secs(10)).unwrap(), RunnerEvent::Output { text, .. } if text.contains("running"))
        {
            break;
        }
    }
    first.cancel();
    let result = finished(&first);
    assert_eq!(result.status, RunStatus::Cancelled);
    assert!(!runner.is_busy());
    let mut short = RunRequest::new(ready);
    short.timeout = Duration::from_millis(350);
    let timed = finished(&runner.run(short).unwrap());
    assert_eq!(timed.status, RunStatus::TimedOut);
    assert!(!runner.is_busy());
    assert_eq!(runner.history("demo-package").unwrap().len(), 2);
}

#[test]
fn stale_source_and_tampered_receipt_are_rejected_without_running() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let tool = package(&source, Runtime::Node, "console.log('original');");
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool.clone(), node.clone());
    fs::write(source.join(&tool.entry), "console.log('changed');").unwrap();
    let task = runner.run(RunRequest::new(ready)).unwrap();
    loop {
        match task.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunnerEvent::Failed { message } => {
                assert!(message.contains("changed"));
                break;
            }
            RunnerEvent::Finished { .. } => panic!("Stale source ran"),
            _ => {}
        }
    }
    let mut ready = prepared(&runner, &source, tool, node);
    ready.interpreter = PathBuf::from("/not/the/prepared/interpreter");
    let task = runner.run(RunRequest::new(ready)).unwrap();
    loop {
        match task.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunnerEvent::Failed { message } => {
                assert!(message.contains("receipt"));
                break;
            }
            RunnerEvent::Finished { .. } => panic!("Tampered receipt ran"),
            _ => {}
        }
    }
}

#[test]
fn cancellation_during_prepare_never_becomes_ready() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let mut tool = package(&source, Runtime::Node, "console.log('unused')");
    tool.dependencies.npm = true;
    let npm = temp.path().join("npm-cli.js");
    fs::write(&npm, "console.log('installing');setInterval(()=>{},1000)").unwrap();
    let runner = Runner::new(temp.path().join("storage"));
    let task = runner
        .prepare(PrepareRequest {
            package: tool,
            package_dir: source,
            runtime_executable: node,
            npm_cli: Some(npm),
            timeout: Duration::from_secs(10),
        })
        .unwrap();
    loop {
        if matches!(task.events.recv_timeout(Duration::from_secs(10)).unwrap(), RunnerEvent::Output { text, .. } if text.contains("installing"))
        {
            break;
        }
    }
    task.cancel();
    loop {
        match task.events.recv_timeout(Duration::from_secs(10)).unwrap() {
            RunnerEvent::Cancelled => break,
            RunnerEvent::Prepared { .. } => panic!("Cancelled prepare became ready"),
            RunnerEvent::Failed { message } => panic!("{message}"),
            _ => {}
        }
    }
    assert!(!runner.is_busy());
    assert!(runner.prepared("demo-package").unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn stop_terminates_descendant_processes() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let tool = package(
        &source,
        Runtime::Node,
        r#"const cp=require('child_process'),fs=require('fs');const child=cp.spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});fs.writeFileSync('child.pid',String(child.pid));console.log('child-started');setInterval(()=>{},1000);"#,
    );
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool, node);
    let task = runner.run(RunRequest::new(ready)).unwrap();
    loop {
        if matches!(task.events.recv_timeout(Duration::from_secs(10)).unwrap(), RunnerEvent::Output { text, .. } if text.contains("child-started"))
        {
            break;
        }
    }
    let pid_path = temp
        .path()
        .join("storage/runs")
        .join(&task.id)
        .join("artifacts/child.pid");
    let pid: i32 = fs::read_to_string(pid_path).unwrap().parse().unwrap();
    task.cancel();
    assert_eq!(finished(&task).status, RunStatus::Cancelled);
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if unsafe { libc::kill(pid, 0) } != 0 {
            break;
        }
        #[cfg(target_os = "linux")]
        if fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| s.split_whitespace().nth(2) == Some("Z"))
        {
            break;
        }
        assert!(
            Instant::now() < until,
            "descendant {pid} survived cancellation"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn secret_in_argv_and_invalid_environment_are_rejected_synchronously() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let tool = package(&source, Runtime::Node, "console.log('ready')");
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool, node);
    let mut request = RunRequest::new(ready.clone());
    request.secrets = BTreeMap::from([("TOKEN".into(), "secret-demo".into())]);
    request.args = vec!["--token=secret-demo".into()];
    assert!(matches!(runner.run(request), Err(RunnerError::Invalid(_))));
    assert!(!runner.is_busy());
    let mut request = RunRequest::new(ready);
    request.env.insert("BAD=NAME".into(), "value".into());
    assert!(matches!(runner.run(request), Err(RunnerError::Invalid(_))));
    assert!(!runner.is_busy());
}

#[test]
fn node_prepare_uses_ci_or_install_in_copy_and_run_does_not_install() {
    let Some(node) = runtime("node") else {
        return;
    };
    for (locked, expected) in [(true, "ci"), (false, "install")] {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("source");
        let mut tool = package(&source, Runtime::Node, "console.log('done');");
        tool.dependencies.npm = true;
        fs::write(
            source.join("package.json"),
            "{\"name\":\"demo-package\",\"version\":\"1.0.0\"}",
        )
        .unwrap();
        if locked {
            fs::write(source.join("package-lock.json"), "{}").unwrap();
        }
        let npm = temp.path().join("npm-cli.js");
        fs::write(&npm, "require('fs').writeFileSync('npm-args.json', JSON.stringify(process.argv.slice(2)));console.log('installed');").unwrap();
        let runner = Runner::new(temp.path().join("storage"));
        let task = runner
            .prepare(PrepareRequest {
                package: tool,
                package_dir: source.clone(),
                runtime_executable: node.clone(),
                npm_cli: Some(npm.clone()),
                timeout: Duration::from_secs(10),
            })
            .unwrap();
        let environment = loop {
            match task.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                RunnerEvent::Prepared { environment } => break *environment,
                RunnerEvent::Failed { message } => panic!("{message}"),
                _ => {}
            }
        };
        let args: Vec<String> = serde_json::from_slice(
            &fs::read(environment.package_dir.join("npm-args.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(args[0], expected);
        assert!(!source.join("npm-args.json").exists());
        fs::remove_file(npm).unwrap();
        assert_eq!(
            finished(&runner.run(RunRequest::new(environment)).unwrap()).status,
            RunStatus::Succeeded
        );
    }
}

#[test]
fn output_backpressure_does_not_block_child_and_full_log_remains_on_disk() {
    let Some(node) = runtime("node") else {
        return;
    };
    let temp = TempDir::new().unwrap();
    let source = temp.path().join("source");
    let tool = package(
        &source,
        Runtime::Node,
        "process.stdout.write('x'.repeat(2*1024*1024));",
    );
    let runner = Runner::new(temp.path().join("storage"));
    let ready = prepared(&runner, &source, tool, node);
    let task = runner.run(RunRequest::new(ready)).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while runner.is_busy() {
        assert!(
            Instant::now() < until,
            "UI event queue blocked process completion"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = finished(&task);
    assert_eq!(result.status, RunStatus::Succeeded);
    let log = fs::read(&result.log_path).unwrap();
    assert_eq!(log.iter().filter(|b| **b == b'x').count(), 2 * 1024 * 1024);
}
