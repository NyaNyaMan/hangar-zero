import React, { useMemo, useState } from "react";
import { AlertTriangle, ArrowRight, Check } from "lucide-react";

import { SchemaForm } from "../components/form/SchemaForm";
import { Badge } from "../components/ui/Badge";
import { Button } from "../components/ui/Button";
import { NETWORK_SCOPE_LABEL } from "../lib/labels";
import { useAppStore } from "../stores/useAppStore";
import { useTaskStore } from "../stores/useTaskStore";

export const ModulesPage: React.FC = () => {
  const { modules, runtimes, setActiveTab } = useAppStore();
  const { submitTask } = useTaskStore();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [submitNotice, setSubmitNotice] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const visibleModules = useMemo(
    () => (import.meta.env.DEV ? modules : modules.filter((m) => !m.builtin)),
    [modules],
  );

  const activeModule = useMemo(() => {
    if (!visibleModules.length) return null;
    return visibleModules.find((m) => m.id === selectedId) ?? visibleModules[0];
  }, [visibleModules, selectedId]);

  const missingRuntimes = useMemo(() => {
    if (!activeModule) return [];
    return activeModule.requires_runtimes.filter((rtId) => {
      const found = runtimes.find((r) => r.id === rtId);
      return !found?.installed;
    });
  }, [activeModule, runtimes]);

  const handleSubmit = async (values: Record<string, unknown>) => {
    if (!activeModule) return;
    setSubmitting(true);
    setSubmitError(null);
    setSubmitNotice(null);
    try {
      const task = await submitTask(activeModule.id, values);
      setSubmitNotice(task.id);
      setActiveTab("tasks");
    } catch (err) {
      setSubmitError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="flex flex-col gap-5">
      <header className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <h1 className="text-[18px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
            已装模块
          </h1>
          <p className="text-[13px] text-[var(--text-secondary)]">
            自动扫描 modules/ 并根据 manifest.json 的 ui_schema 渲染 7 类声明式表单控件。
          </p>
        </div>

        <Button
          variant="secondary"
          size="sm"
          onClick={() => setActiveTab("registry")}
        >
          前往模块仓库
          <ArrowRight size={13} strokeWidth={1.5} />
        </Button>
      </header>

      {visibleModules.length > 1 && (
        <div className="flex items-center gap-2 flex-wrap">
          {visibleModules.map((mod) => {
            const isSelected = activeModule?.id === mod.id;
            return (
              <button
                key={mod.id}
                type="button"
                onClick={() => {
                  setSelectedId(mod.id);
                  setSubmitError(null);
                  setSubmitNotice(null);
                }}
                className={[
                  "h-8 px-3 rounded-[4px] border text-[13px] transition-colors duration-100 cursor-pointer",
                  isSelected
                    ? "bg-[var(--bg-active)] border-[var(--border-strong)] text-[var(--text-primary)] font-medium"
                    : "bg-[var(--bg-surface)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-hover)]",
                ].join(" ")}
              >
                {mod.name}
              </button>
            );
          })}
        </div>
      )}

      {activeModule ? (
        <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 flex flex-col gap-4">
          <div className="flex items-start justify-between gap-4 pb-3 border-b border-[var(--border-subtle)]">
            <div className="min-w-0">
              <div className="flex items-center gap-2 flex-wrap">
                <h2 className="text-[15px] font-medium text-[var(--text-primary)]">
                  {activeModule.name}
                </h2>
                <Badge tone="neutral">v{activeModule.version}</Badge>
                <Badge tone="neutral">
                  {NETWORK_SCOPE_LABEL[activeModule.network_scope]}
                </Badge>
                {import.meta.env.DEV && activeModule.builtin && (
                  <Badge tone="accent">内置测试</Badge>
                )}
              </div>
              <p className="text-[12px] text-[var(--text-secondary)] mt-1">
                {activeModule.description}
              </p>
              <p className="text-[11px] font-mono-tabular text-[var(--text-muted)] mt-1 break-all">
                id: {activeModule.id}
                {activeModule.install_dir
                  ? `  |  ${activeModule.install_dir}`
                  : ""}
              </p>
            </div>
          </div>

          {missingRuntimes.length > 0 && (
            <div className="rounded-[4px] border border-[var(--status-warning)] bg-[var(--bg-subtle)] px-3 py-2 flex items-center justify-between gap-3 text-[12px]">
              <span className="inline-flex items-center gap-1.5 text-[var(--status-warning)]">
                <AlertTriangle size={14} strokeWidth={1.5} />
                缺少依赖运行时：
                <span className="font-mono-tabular">
                  {missingRuntimes.join(", ")}
                </span>
              </span>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setActiveTab("settings")}
              >
                前往配置
              </Button>
            </div>
          )}

          <SchemaForm
            schema={activeModule.ui_schema}
            submitLabel="提交到任务队列"
            submitting={submitting}
            onSubmit={handleSubmit}
          />

          {submitError && (
            <div className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-danger)]">
              {submitError}
            </div>
          )}

          {submitNotice && (
            <div className="flex items-center justify-between gap-3 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--text-primary)]">
              <span className="inline-flex items-center gap-1.5">
                <Check
                  size={14}
                  strokeWidth={1.5}
                  className="text-[var(--status-success)]"
                />
                已提交任务{" "}
                <span className="font-mono-tabular">{submitNotice}</span>
              </span>
              <Button
                variant="ghost"
                size="sm"
                onClick={() => setActiveTab("tasks")}
              >
                前往任务队列
                <ArrowRight size={13} strokeWidth={1.5} />
              </Button>
            </div>
          )}
        </section>
      ) : (
        <div className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-6 py-12 flex flex-col items-center gap-3 text-center">
          <p className="text-[13px] font-medium text-[var(--text-primary)]">
            尚未安装任何模块
          </p>
          <p className="text-[12px] text-[var(--text-secondary)]">
            可前往「模块仓库」一键安装官方模块，或导入本地 .tgz / .zip 模块包。
          </p>
          <Button
            variant="primary"
            size="sm"
            onClick={() => setActiveTab("registry")}
          >
            前往模块仓库
            <ArrowRight size={13} strokeWidth={1.5} />
          </Button>
        </div>
      )}
    </div>
  );
};
