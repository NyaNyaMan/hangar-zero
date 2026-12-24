export type TaskStatus =
  | "queued"
  | "running"
  | "completed"
  | "failed"
  | "cancelled";

export type LogStream = "stdout" | "stderr" | "system";

export interface TaskLogEntry {
  seq: number;
  timestamp: string;
  stream: LogStream;
  line: string;
}

export interface TaskRecord {
  id: string;
  module_id: string;
  module_name: string;
  title: string;
  status: TaskStatus;
  progress: number;
  stage: string;
  message: string;
  params: Record<string, unknown>;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  output_path: string | null;
  error: string | null;
  logs: TaskLogEntry[];
}

export interface TaskUpdatedEvent {
  id: string;
  module_id: string;
  module_name: string;
  title: string;
  status: TaskStatus;
  progress: number;
  stage: string;
  message: string;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  output_path: string | null;
  error: string | null;
}

export interface TaskLogEvent {
  task_id: string;
  seq: number;
  timestamp: string;
  stream: LogStream;
  line: string;
}
