import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";

import { api } from "../lib/tauri";
import type { TaskLogEvent, TaskRecord, TaskUpdatedEvent } from "../types/task";

const MAX_LOGS_PER_TASK = 500;

interface TaskContextValue {
  tasks: TaskRecord[];
  activeCount: number;
  submitTask: (
    moduleId: string,
    params: Record<string, unknown>,
  ) => Promise<TaskRecord>;
  cancelTask: (taskId: string) => Promise<void>;
  clearFinished: () => Promise<void>;
  upsertTask: (task: TaskRecord) => void;
}

const TaskContext = createContext<TaskContextValue | null>(null);

function applyTaskSnapshot(
  prev: TaskRecord[],
  snap: TaskUpdatedEvent,
): TaskRecord[] {
  const index = prev.findIndex((item) => item.id === snap.id);
  if (index === -1) {
    return [
      {
        ...snap,
        params: {},
        logs: [],
      },
      ...prev,
    ];
  }
  const next = [...prev];
  next[index] = {
    ...next[index],
    ...snap,
  };
  return next;
}

function applyTaskLog(prev: TaskRecord[], event: TaskLogEvent): TaskRecord[] {
  const index = prev.findIndex((item) => item.id === event.task_id);
  if (index === -1) {
    return prev;
  }
  const target = prev[index];
  // Strictly deduplicate by per-task monotonic seq (guards against StrictMode,
  // HMR, and overlap between initial listTasks() and real-time events).
  if (target.logs.some((l) => l.seq === event.seq)) {
    return prev;
  }

  const entry = {
    seq: event.seq,
    timestamp: event.timestamp,
    stream: event.stream,
    line: event.line,
  };

  const merged = [...target.logs, entry];
  merged.sort((a, b) => a.seq - b.seq);
  const nextLogs =
    merged.length > MAX_LOGS_PER_TASK
      ? merged.slice(merged.length - MAX_LOGS_PER_TASK)
      : merged;

  const next = [...prev];
  next[index] = {
    ...target,
    logs: nextLogs,
  };
  return next;
}

export const TaskProvider: React.FC<{ children: React.ReactNode }> = ({
  children,
}) => {
  const [tasks, setTasks] = useState<TaskRecord[]>([]);

  useEffect(() => {
    let active = true;
    let unlistenUpdate: (() => void) | null = null;
    let unlistenLog: (() => void) | null = null;

    void (async () => {
      try {
        const fnUpdate = await api.onTaskUpdated((snap) => {
          if (active) {
            setTasks((prev) => applyTaskSnapshot(prev, snap));
          }
        });
        if (!active) {
          fnUpdate();
          return;
        }
        unlistenUpdate = fnUpdate;

        const fnLog = await api.onTaskLog((log) => {
          if (active) {
            setTasks((prev) => applyTaskLog(prev, log));
          }
        });
        if (!active) {
          fnLog();
          return;
        }
        unlistenLog = fnLog;
      } catch {
        // Ignore listener registration errors in non-Tauri environments.
      }

      try {
        const initial = await api.listTasks();
        if (active) {
          setTasks((prev) => {
            if (prev.length === 0) return initial;
            // Merge without dropping logs received while listTasks was in flight.
            const map = new Map<string, TaskRecord>();
            for (const item of initial) {
              map.set(item.id, item);
            }
            for (const item of prev) {
              const existing = map.get(item.id);
              if (!existing) {
                map.set(item.id, item);
              } else {
                const logMap = new Map(existing.logs.map((l) => [l.seq, l]));
                for (const l of item.logs) {
                  if (!logMap.has(l.seq)) logMap.set(l.seq, l);
                }
                const mergedLogs = Array.from(logMap.values()).sort(
                  (a, b) => a.seq - b.seq,
                );
                map.set(item.id, { ...item, logs: mergedLogs });
              }
            }
            return Array.from(map.values()).sort((a, b) =>
              b.created_at.localeCompare(a.created_at),
            );
          });
        }
      } catch {
        // Ignore startup race if backend is unavailable in plain browser preview.
      }
    })();

    return () => {
      active = false;
      if (unlistenUpdate) unlistenUpdate();
      if (unlistenLog) unlistenLog();
    };
  }, []);

  const upsertTask = useCallback((created: TaskRecord) => {
    setTasks((prev) => {
      if (prev.some((t) => t.id === created.id)) {
        return prev;
      }
      return [created, ...prev];
    });
  }, []);

  const submitTask = useCallback(
    async (moduleId: string, params: Record<string, unknown>) => {
      const created = await api.submitTask(moduleId, params);
      upsertTask(created);
      return created;
    },
    [upsertTask],
  );

  const cancelTask = useCallback(async (taskId: string) => {
    await api.cancelTask(taskId);
  }, []);

  const clearFinished = useCallback(async () => {
    await api.clearFinishedTasks();
    setTasks((prev) =>
      prev.filter((t) => t.status === "queued" || t.status === "running"),
    );
  }, []);

  const activeCount = useMemo(
    () =>
      tasks.filter((t) => t.status === "queued" || t.status === "running")
        .length,
    [tasks],
  );

  const value = useMemo<TaskContextValue>(
    () => ({
      tasks,
      activeCount,
      submitTask,
      cancelTask,
      clearFinished,
      upsertTask,
    }),
    [tasks, activeCount, submitTask, cancelTask, clearFinished, upsertTask],
  );

  return <TaskContext.Provider value={value}>{children}</TaskContext.Provider>;
};

export function useTaskStore(): TaskContextValue {
  const ctx = useContext(TaskContext);
  if (!ctx) {
    throw new Error("useTaskStore must be used inside TaskProvider");
  }
  return ctx;
}
