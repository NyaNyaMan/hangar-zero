import React from "react";
import { ListTodo, Trash2 } from "lucide-react";

import { TaskCard } from "../components/task/TaskCard";
import { Button } from "../components/ui/Button";
import { useAppStore } from "../stores/useAppStore";
import { useTaskStore } from "../stores/useTaskStore";

export const TasksPage: React.FC = () => {
  const { tasks, activeCount, cancelTask, clearFinished } = useTaskStore();
  const { setActiveTab } = useAppStore();

  const hasFinished = tasks.some(
    (t) =>
      t.status === "completed" ||
      t.status === "failed" ||
      t.status === "cancelled",
  );

  return (
    <div className="flex flex-col gap-5">
      <header className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <h1 className="text-[18px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
            任务队列
          </h1>
          <p className="text-[13px] text-[var(--text-secondary)]">
            实时消费 stdout JSON-Lines 进度流；当前活跃任务{" "}
            <span className="font-mono-tabular text-[var(--text-primary)]">
              {activeCount}
            </span>
            ，总计{" "}
            <span className="font-mono-tabular text-[var(--text-primary)]">
              {tasks.length}
            </span>
            。
          </p>
        </div>

        <Button
          variant="secondary"
          size="sm"
          disabled={!hasFinished}
          onClick={() => void clearFinished()}
        >
          <Trash2 size={13} strokeWidth={1.5} />
          清理已结束
        </Button>
      </header>

      {tasks.length === 0 ? (
        <div className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-6 py-12 flex flex-col items-center gap-3 text-center">
          <ListTodo
            size={24}
            strokeWidth={1.5}
            className="text-[var(--text-muted)]"
          />
          <div>
            <p className="text-[13px] font-medium text-[var(--text-primary)]">
              任务队列为空
            </p>
            <p className="text-[12px] text-[var(--text-secondary)] mt-1">
              {import.meta.env.DEV
                ? "可前往「已装模块」启动内置 Mock 子进程验证进度条、日志与中止流程。"
                : "可前往「已装模块」运行工具，或前往「模块仓库」安装新模块。"}
            </p>
          </div>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => setActiveTab("modules")}
          >
            前往已装模块
          </Button>
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          {tasks.map((task) => (
            <TaskCard key={task.id} task={task} onCancel={cancelTask} />
          ))}
        </div>
      )}
    </div>
  );
};
