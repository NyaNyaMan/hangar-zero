import React, { useState } from "react";
import { ChevronDown, ChevronRight, Square, Terminal } from "lucide-react";

import type { TaskRecord, TaskStatus } from "../../types/task";
import { Badge } from "../ui/Badge";
import { Button } from "../ui/Button";
import { LogDrawer } from "./LogDrawer";

interface TaskCardProps {
  task: TaskRecord;
  onCancel: (taskId: string) => Promise<void>;
}

const STATUS_META: Record<
  TaskStatus,
  { label: string; tone: "neutral" | "accent" | "success" | "danger" | "warning" }
> = {
  queued: { label: "排队中", tone: "neutral" },
  running: { label: "运行中", tone: "accent" },
  completed: { label: "已完成", tone: "success" },
  failed: { label: "失败", tone: "danger" },
  cancelled: { label: "已取消", tone: "warning" },
};

export const TaskCard: React.FC<TaskCardProps> = ({ task, onCancel }) => {
  const [logsExpanded, setLogsExpanded] = useState(
    task.status === "running" || task.status === "failed",
  );
  const [cancelling, setCancelling] = useState(false);

  const meta = STATUS_META[task.status];
  const isActive = task.status === "queued" || task.status === "running";
  const clampedProgress = Math.max(0, Math.min(100, task.progress));

  const barColor =
    task.status === "completed"
      ? "bg-[var(--status-success)]"
      : task.status === "failed"
        ? "bg-[var(--status-danger)]"
        : task.status === "cancelled"
          ? "bg-[var(--text-muted)]"
          : "bg-[var(--accent)]";

  const handleCancel = async () => {
    setCancelling(true);
    try {
      await onCancel(task.id);
    } finally {
      setCancelling(false);
    }
  };

  return (
    <article className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2 flex-wrap">
            <h3 className="text-[13px] font-medium text-[var(--text-primary)] truncate">
              {task.title}
            </h3>
            <Badge tone={meta.tone}>{meta.label}</Badge>
          </div>
          <div className="flex items-center gap-2 mt-1 text-[11px] text-[var(--text-secondary)]">
            <span className="font-mono-tabular">{task.id}</span>
            <span className="text-[var(--border-strong)]">|</span>
            <span className="truncate">{task.module_name}</span>
          </div>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <span className="font-mono-tabular text-[13px] font-medium text-[var(--text-primary)] min-w-[48px] text-right">
            {clampedProgress.toFixed(1)}%
          </span>
          {isActive && (
            <Button
              variant="danger"
              size="sm"
              disabled={cancelling}
              onClick={() => void handleCancel()}
            >
              <Square size={11} strokeWidth={1.5} />
              {cancelling ? "中止中" : "中止"}
            </Button>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-1.5">
        <div className="w-full h-1.5 rounded-[2px] bg-[var(--bg-subtle)] overflow-hidden">
          <div
            className={`h-full transition-[width] duration-100 ${barColor}`}
            style={{ width: `${clampedProgress}%` }}
          />
        </div>
        <div className="flex items-center justify-between gap-3 text-[12px] text-[var(--text-secondary)]">
          <span className="truncate">{task.message || "—"}</span>
          <span className="font-mono-tabular text-[11px] text-[var(--text-muted)] shrink-0">
            {task.stage}
          </span>
        </div>
      </div>

      {task.error && (
        <div className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-2.5 py-1.5 text-[12px] font-mono-tabular text-[var(--status-danger)] break-all">
          {task.error}
        </div>
      )}

      {task.output_path && (
        <div className="text-[11px] font-mono-tabular text-[var(--text-secondary)] truncate">
          输出：{task.output_path}
        </div>
      )}

      <div className="pt-1 border-t border-[var(--border-subtle)] flex flex-col gap-2">
        <button
          type="button"
          onClick={() => setLogsExpanded((prev) => !prev)}
          className="inline-flex items-center gap-1.5 text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] transition-colors duration-100 w-fit cursor-pointer"
        >
          {logsExpanded ? (
            <ChevronDown size={14} strokeWidth={1.5} />
          ) : (
            <ChevronRight size={14} strokeWidth={1.5} />
          )}
          <Terminal size={13} strokeWidth={1.5} />
          <span>原始日志</span>
          <span className="font-mono-tabular text-[11px] text-[var(--text-muted)]">
            ({task.logs.length})
          </span>
        </button>

        {logsExpanded && <LogDrawer logs={task.logs} />}
      </div>
    </article>
  );
};
