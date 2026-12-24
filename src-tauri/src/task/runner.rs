use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;

use crate::config::ResolvedProxy;
use crate::task::model::{parse_worker_line, LogStream, WorkerMessage};

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PROXY_ENV_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub proxy: ResolvedProxy,
    pub cwd: Option<PathBuf>,
    pub extra_env: Vec<(String, String)>,
    pub cleanup_files: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum StreamOutput {
    Worker(WorkerMessage),
    Raw { stream: LogStream, line: String },
}

#[derive(Debug, Clone)]
pub enum ProcessOutcome {
    Exited { code: Option<i32> },
    Cancelled,
    SpawnFailed(String),
}

pub fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

pub fn apply_proxy_env(cmd: &mut Command, proxy: &ResolvedProxy) {
    if proxy.clear {
        for key in PROXY_ENV_KEYS {
            cmd.env_remove(key);
        }
        return;
    }

    for (key, value) in &proxy.vars {
        cmd.env(key, value);
    }
}

pub async fn kill_process_tree(pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::null());
        cmd.stderr(Stdio::null());
        apply_no_window(&mut cmd);
        let _ = cmd.status().await;
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
    }
}

pub async fn run_process<F>(
    spec: ProcessSpec,
    mut cancel_rx: oneshot::Receiver<()>,
    on_output: F,
) -> ProcessOutcome
where
    F: Fn(StreamOutput) + Send + Sync + 'static,
{
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    if let Some(ref cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    apply_no_window(&mut cmd);
    apply_proxy_env(&mut cmd, &spec.proxy);
    for (k, v) in &spec.extra_env {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            for f in &spec.cleanup_files {
                let _ = std::fs::remove_file(f);
            }
            return ProcessOutcome::SpawnFailed(err.to_string());
        }
    };

    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let cb = std::sync::Arc::new(on_output);

    let stdout_handle = stdout.map(|out| {
        let cb = cb.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(msg) = parse_worker_line(&line) {
                    cb(StreamOutput::Worker(msg));
                } else {
                    cb(StreamOutput::Raw {
                        stream: LogStream::Stdout,
                        line,
                    });
                }
            }
        })
    });

    let stderr_handle = stderr.map(|err| {
        let cb = cb.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                cb(StreamOutput::Raw {
                    stream: LogStream::Stderr,
                    line,
                });
            }
        })
    });

    let outcome = tokio::select! {
        wait_res = child.wait() => {
            if let Some(handle) = stdout_handle {
                let _ = handle.await;
            }
            if let Some(handle) = stderr_handle {
                let _ = handle.await;
            }
            match wait_res {
                Ok(status) => ProcessOutcome::Exited { code: status.code() },
                Err(err) => ProcessOutcome::SpawnFailed(err.to_string()),
            }
        }
        _ = &mut cancel_rx => {
            kill_process_tree(pid).await;
            let _ = child.kill().await;
            if let Some(handle) = stdout_handle {
                handle.abort();
            }
            if let Some(handle) = stderr_handle {
                handle.abort();
            }
            ProcessOutcome::Cancelled
        }
    };

    for f in &spec.cleanup_files {
        let _ = std::fs::remove_file(f);
    }

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn test_proxy() -> ResolvedProxy {
        ResolvedProxy {
            vars: vec![("HTTP_PROXY".to_string(), "http://127.0.0.1:7890".to_string())],
            clear: false,
            summary: "test".to_string(),
        }
    }

    #[tokio::test]
    async fn run_process_streams_json_lines_without_window() {
        let (_tx, rx) = oneshot::channel();
        let captured = Arc::new(Mutex::new(Vec::<StreamOutput>::new()));
        let captured_cb = captured.clone();

        #[cfg(windows)]
        let (spec, cleanup_path) = {
            let script_path =
                std::env::temp_dir().join(format!("hz-json-test-{}.cmd", uuid::Uuid::new_v4()));
            std::fs::write(
                &script_path,
                "@echo off\r\necho {\"type\":\"progress\",\"percent\":50,\"stage\":\"test\",\"message\":\"half\"}\r\necho {\"type\":\"result\",\"success\":true,\"summary\":\"ok\"}\r\n",
            )
            .expect("write temp cmd script");
            (
                ProcessSpec {
                    program: PathBuf::from("cmd"),
                    args: vec!["/C".to_string(), script_path.to_string_lossy().to_string()],
                    proxy: test_proxy(),
                    cwd: None,
                    extra_env: Vec::new(),
                    cleanup_files: Vec::new(),
                },
                Some(script_path),
            )
        };

        #[cfg(not(windows))]
        let (spec, cleanup_path): (ProcessSpec, Option<PathBuf>) = (
            ProcessSpec {
                program: PathBuf::from("sh"),
                args: vec![
                    "-c".to_string(),
                    r#"echo '{"type":"progress","percent":50,"stage":"test","message":"half"}'; echo '{"type":"result","success":true,"summary":"ok"}'"#.to_string(),
                ],
                proxy: test_proxy(),
                cwd: None,
                extra_env: Vec::new(),
                cleanup_files: Vec::new(),
            },
            None,
        );

        let outcome = run_process(spec, rx, move |out| {
            captured_cb.lock().expect("lock").push(out);
        })
        .await;

        if let Some(path) = cleanup_path {
            let _ = std::fs::remove_file(path);
        }

        match outcome {
            ProcessOutcome::Exited { code } => assert_eq!(code, Some(0)),
            other => panic!("expected exit 0, got {other:?}"),
        }

        let items = captured.lock().expect("lock");
        assert!(
            items.iter().any(|item| matches!(
                item,
                StreamOutput::Worker(WorkerMessage::Progress { percent, .. }) if (*percent - 50.0).abs() < f64::EPSILON
            )),
            "expected progress line, got: {items:?}"
        );
        assert!(
            items.iter().any(|item| matches!(
                item,
                StreamOutput::Worker(WorkerMessage::Result { success: true, .. })
            )),
            "expected result line, got: {items:?}"
        );
    }

    #[tokio::test]
    async fn run_process_supports_cancellation() {
        let (tx, rx) = oneshot::channel();

        #[cfg(windows)]
        let spec = ProcessSpec {
            program: PathBuf::from("cmd"),
            args: vec!["/C".to_string(), "ping -n 30 127.0.0.1 >nul".to_string()],
            proxy: ResolvedProxy {
                vars: Vec::new(),
                clear: true,
                summary: "direct".to_string(),
            },
            cwd: None,
            extra_env: Vec::new(),
            cleanup_files: Vec::new(),
        };

        #[cfg(not(windows))]
        let spec = ProcessSpec {
            program: PathBuf::from("sh"),
            args: vec!["-c".to_string(), "sleep 30".to_string()],
            proxy: ResolvedProxy {
                vars: Vec::new(),
                clear: true,
                summary: "direct".to_string(),
            },
            cwd: None,
            extra_env: Vec::new(),
            cleanup_files: Vec::new(),
        };

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = tx.send(());
        });

        let start = std::time::Instant::now();
        let outcome = run_process(spec, rx, |_| {}).await;
        assert!(matches!(outcome, ProcessOutcome::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
