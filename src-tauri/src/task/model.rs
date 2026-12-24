use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_TASK_LOGS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskLogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub stream: LogStream,
    pub line: String,
}

fn default_next_log_seq() -> u64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub module_id: String,
    pub module_name: String,
    pub title: String,
    pub status: TaskStatus,
    pub progress: f64,
    pub stage: String,
    pub message: String,
    pub params: Value,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub output_path: Option<String>,
    pub error: Option<String>,
    pub logs: VecDeque<TaskLogEntry>,
    #[serde(skip, default = "default_next_log_seq")]
    pub next_log_seq: u64,
}

impl TaskRecord {
    pub fn next_seq(&mut self) -> u64 {
        let seq = self.next_log_seq;
        self.next_log_seq += 1;
        seq
    }

    pub fn push_log(&mut self, mut entry: TaskLogEntry) -> u64 {
        if entry.seq == 0 {
            entry.seq = self.next_seq();
        } else if entry.seq >= self.next_log_seq {
            self.next_log_seq = entry.seq + 1;
        }
        let assigned = entry.seq;
        if self.logs.len() >= MAX_TASK_LOGS {
            self.logs.pop_front();
        }
        self.logs.push_back(entry);
        assigned
    }

    pub fn snapshot(&self) -> TaskUpdatedEvent {
        TaskUpdatedEvent {
            id: self.id.clone(),
            module_id: self.module_id.clone(),
            module_name: self.module_name.clone(),
            title: self.title.clone(),
            status: self.status,
            progress: self.progress,
            stage: self.stage.clone(),
            message: self.message.clone(),
            created_at: self.created_at.clone(),
            started_at: self.started_at.clone(),
            finished_at: self.finished_at.clone(),
            output_path: self.output_path.clone(),
            error: self.error.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUpdatedEvent {
    pub id: String,
    pub module_id: String,
    pub module_name: String,
    pub title: String,
    pub status: TaskStatus,
    pub progress: f64,
    pub stage: String,
    pub message: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub output_path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskLogEvent {
    pub task_id: String,
    pub seq: u64,
    pub timestamp: String,
    pub stream: LogStream,
    pub line: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerMessage {
    Progress {
        percent: f64,
        #[serde(default)]
        stage: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    Log {
        #[serde(default)]
        level: Option<String>,
        message: String,
    },
    Result {
        success: bool,
        #[serde(default)]
        summary: Option<String>,
        #[serde(default)]
        output_path: Option<String>,
    },
    Error {
        #[serde(default)]
        code: Option<String>,
        message: String,
    },
}

pub fn parse_worker_line(line: &str) -> Option<WorkerMessage> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    serde_json::from_str::<WorkerMessage>(trimmed).ok()
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_worker_line_handles_all_protocol_variants() {
        let p = parse_worker_line(
            r#"{"type":"progress","percent":42.5,"stage":"transcoding","message":"step 17/40"}"#,
        );
        assert_eq!(
            p,
            Some(WorkerMessage::Progress {
                percent: 42.5,
                stage: Some("transcoding".to_string()),
                message: Some("step 17/40".to_string()),
            })
        );

        let l = parse_worker_line(r#"{"type":"log","level":"info","message":"hello"}"#);
        assert_eq!(
            l,
            Some(WorkerMessage::Log {
                level: Some("info".to_string()),
                message: "hello".to_string(),
            })
        );

        let r = parse_worker_line(
            r#"{"type":"result","success":true,"summary":"done","output_path":"C:\\out"}"#,
        );
        assert_eq!(
            r,
            Some(WorkerMessage::Result {
                success: true,
                summary: Some("done".to_string()),
                output_path: Some("C:\\out".to_string()),
            })
        );

        let e = parse_worker_line(
            r#"{"type":"error","code":"SIMULATED_FAILURE","message":"boom"}"#,
        );
        assert_eq!(
            e,
            Some(WorkerMessage::Error {
                code: Some("SIMULATED_FAILURE".to_string()),
                message: "boom".to_string(),
            })
        );

        assert_eq!(parse_worker_line("[plain-stdout] hello"), None);
        assert_eq!(parse_worker_line("{not json}"), None);
    }

    #[test]
    fn task_record_assigns_monotonic_log_seq() {
        let mut rec = TaskRecord {
            id: "task-1".to_string(),
            module_id: "m".to_string(),
            module_name: "M".to_string(),
            title: "T".to_string(),
            status: TaskStatus::Running,
            progress: 0.0,
            stage: "s".to_string(),
            message: String::new(),
            params: serde_json::json!({}),
            created_at: now_iso(),
            started_at: None,
            finished_at: None,
            output_path: None,
            error: None,
            logs: VecDeque::new(),
            next_log_seq: 1,
        };

        let s1 = rec.push_log(TaskLogEntry {
            seq: 0,
            timestamp: now_iso(),
            stream: LogStream::Stdout,
            line: "a".to_string(),
        });
        let s2 = rec.push_log(TaskLogEntry {
            seq: 0,
            timestamp: now_iso(),
            stream: LogStream::Stderr,
            line: "b".to_string(),
        });
        let s3 = rec.push_log(TaskLogEntry {
            seq: 0,
            timestamp: now_iso(),
            stream: LogStream::System,
            line: "c".to_string(),
        });

        assert_eq!((s1, s2, s3), (1, 2, 3));
        assert_eq!(rec.logs.iter().map(|l| l.seq).collect::<Vec<_>>(), vec![1, 2, 3]);
    }
}
