use std::io::{self, Write};
use std::thread;
use std::time::Duration;

use serde_json::json;

pub const MOCK_WORKER_FLAG: &str = "--internal-mock-worker";

struct MockArgs {
    steps: u32,
    interval_ms: u64,
    scenario: String,
    label: String,
    sample_path: String,
    echo_proxy: bool,
}

fn parse_args(args: &[String]) -> MockArgs {
    let mut parsed = MockArgs {
        steps: 20,
        interval_ms: 250,
        scenario: "normal".to_string(),
        label: "链路自检任务".to_string(),
        sample_path: String::new(),
        echo_proxy: true,
    };

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--steps" => {
                if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<u32>().ok()) {
                    parsed.steps = val.clamp(1, 500);
                }
                i += 2;
            }
            "--interval-ms" => {
                if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                    parsed.interval_ms = val.clamp(10, 5000);
                }
                i += 2;
            }
            "--scenario" => {
                if let Some(val) = args.get(i + 1) {
                    parsed.scenario = val.clone();
                }
                i += 2;
            }
            "--label" => {
                if let Some(val) = args.get(i + 1) {
                    parsed.label = val.clone();
                }
                i += 2;
            }
            "--sample-path" => {
                if let Some(val) = args.get(i + 1) {
                    parsed.sample_path = val.clone();
                }
                i += 2;
            }
            "--echo-proxy" => {
                if let Some(val) = args.get(i + 1) {
                    parsed.echo_proxy = matches!(val.as_str(), "true" | "1" | "yes");
                }
                i += 2;
            }
            _ => i += 1,
        }
    }

    parsed
}

fn emit_stdout(line: &str) {
    let mut stdout = io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn emit_stderr(line: &str) {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();
}

fn emit_json(value: serde_json::Value) {
    emit_stdout(&value.to_string());
}

pub fn run_from_args(args: &[String]) -> i32 {
    let opts = parse_args(args);
    let pid = std::process::id();

    emit_json(json!({
        "type": "log",
        "level": "info",
        "message": format!("mock worker started (pid={pid}, scenario={}, steps={}, interval={}ms)", opts.scenario, opts.steps, opts.interval_ms)
    }));

    if !opts.sample_path.trim().is_empty() {
        emit_json(json!({
            "type": "log",
            "level": "info",
            "message": format!("sample_path={}", opts.sample_path)
        }));
    }

    if opts.echo_proxy {
        let http = std::env::var("HTTP_PROXY").unwrap_or_else(|_| "<unset>".to_string());
        let https = std::env::var("HTTPS_PROXY").unwrap_or_else(|_| "<unset>".to_string());
        let all = std::env::var("ALL_PROXY").unwrap_or_else(|_| "<unset>".to_string());
        emit_json(json!({
            "type": "log",
            "level": "info",
            "message": format!("proxy env => HTTP_PROXY={http} HTTPS_PROXY={https} ALL_PROXY={all}")
        }));
    }

    for step in 1..=opts.steps {
        thread::sleep(Duration::from_millis(opts.interval_ms));
        let percent = ((step as f64 / opts.steps as f64) * 1000.0).round() / 10.0;

        emit_json(json!({
            "type": "progress",
            "percent": percent,
            "stage": "processing",
            "message": format!("正在执行 {}（步骤 {}/{}）", opts.label, step, opts.steps)
        }));

        if opts.scenario == "verbose_logs" {
            if step % 2 == 0 {
                emit_stdout(&format!("[plain-stdout] raw diagnostic chunk #{step}"));
            }
            if step % 3 == 0 {
                emit_stderr(&format!("[stderr-sample] warning heartbeat at {percent:.1}%"));
            }
        }

        if opts.scenario == "fail_midway" && percent >= 60.0 {
            emit_json(json!({
                "type": "error",
                "code": "SIMULATED_FAILURE",
                "message": format!("模拟异常中断：执行到 {percent:.1}% 时触发错误退出")
            }));
            emit_stderr("fatal: simulated non-zero exit (code=2)");
            return 2;
        }
    }

    let output_path = if opts.sample_path.trim().is_empty() {
        serde_json::Value::Null
    } else {
        json!(opts.sample_path)
    };

    emit_json(json!({
        "type": "result",
        "success": true,
        "summary": format!("已完成 {} 项模拟步骤", opts.steps),
        "output_path": output_path
    }));

    0
}
