import React, { useEffect, useRef } from "react";

import type { TaskLogEntry } from "../../types/task";

interface LogDrawerProps {
  logs: TaskLogEntry[];
}

function formatTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso.slice(11, 23);
  }
  const hh = String(date.getHours()).padStart(2, "0");
  const mm = String(date.getMinutes()).padStart(2, "0");
  const ss = String(date.getSeconds()).padStart(2, "0");
  const ms = String(date.getMilliseconds()).padStart(3, "0");
  return `${hh}:${mm}:${ss}.${ms}`;
}

export const LogDrawer: React.FC<LogDrawerProps> = ({ logs }) => {
  const endRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [logs.length]);

  if (logs.length === 0) {
    return (
      <div className="rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] px-3 py-2.5 text-[12px] font-mono-tabular text-[var(--text-muted)]">
        暂无日志输出
      </div>
    );
  }

  return (
    <div className="rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] max-h-[220px] overflow-y-auto px-3 py-2 font-mono-tabular text-[11px] leading-[1.6]">
      {logs.map((entry, idx) => {
        const lineColor =
          entry.stream === "stderr"
            ? "text-[var(--status-danger)]"
            : entry.stream === "system"
              ? "text-[var(--text-secondary)]"
              : "text-[var(--text-primary)]";

        const streamTag =
          entry.stream === "stderr"
            ? "ERR"
            : entry.stream === "system"
              ? "SYS"
              : "OUT";

        return (
          <div
            key={entry.seq > 0 ? `seq-${entry.seq}` : `${entry.timestamp}-${idx}`}
            className="flex items-start gap-2 whitespace-pre-wrap break-all"
          >
            <span className="text-[var(--text-muted)] shrink-0">
              {formatTime(entry.timestamp)}
            </span>
            <span
              className={[
                "shrink-0 w-7",
                entry.stream === "stderr"
                  ? "text-[var(--status-danger)]"
                  : "text-[var(--text-muted)]",
              ].join(" ")}
            >
              {streamTag}
            </span>
            <span className={lineColor}>{entry.line}</span>
          </div>
        );
      })}
      <div ref={endRef} />
    </div>
  );
};
