import React, { useCallback, useEffect, useState } from "react";
import {
  Check,
  Download,
  FolderOpen,
  PackagePlus,
  RefreshCw,
  Trash2,
} from "lucide-react";

import { Badge } from "../components/ui/Badge";
import { Button } from "../components/ui/Button";
import { formatBytes, NETWORK_SCOPE_LABEL } from "../lib/labels";
import { api } from "../lib/tauri";
import { useAppStore } from "../stores/useAppStore";
import type { RegistryResponse, RegistrySourceMode } from "../types/registry";
import { useTaskStore } from "../stores/useTaskStore";

const IS_DEV = import.meta.env.DEV;

export const RegistryPage: React.FC = () => {
  const {
    paths,
    modules,
    runtimes,
    config,
    refreshModules,
    setActiveTab,
    setActiveRegistrySource,
  } = useAppStore();
  const { upsertTask } = useTaskStore();

  const [sourceMode, setSourceMode] = useState<RegistrySourceMode>("auto");
  const [registry, setRegistry] = useState<RegistryResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const loadRegistry = useCallback(
    async (mode: RegistrySourceMode) => {
      setLoading(true);
      setError(null);
      try {
        const resp = await api.fetchRegistry(mode);
        setRegistry(resp);
        if (mode === "auto") {
          setActiveRegistrySource({
            ok: !resp.fallback_used,
            mode: config?.registry_mode ?? "official",
            source_id: resp.active_source_id,
            source_name: resp.active_source_name,
            latency_ms: null,
            message: resp.source_label,
            attempts: [],
          });
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
        setRegistry(null);
      } finally {
        setLoading(false);
      }
    },
    [config?.registry_mode, setActiveRegistrySource],
  );

  useEffect(() => {
    void loadRegistry(sourceMode);
  }, [sourceMode, loadRegistry, modules.length, runtimes]);

  const handleImportLocal = async () => {
    setError(null);
    setNotice(null);
    try {
      const archivePath = await api.pickArchive();
      if (!archivePath) return;
      setBusyId("__import__");
      const manifest = await api.importLocalModule(archivePath);
      await refreshModules();
      await loadRegistry(sourceMode);
      setNotice(`已导入本地模块：${manifest.name} (${manifest.id} v${manifest.version})`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleInstallFromRegistry = async (moduleId: string) => {
    setError(null);
    setNotice(null);
    setBusyId(moduleId);
    try {
      const task = await api.installModuleFromRegistry(moduleId, sourceMode);
      upsertTask(task);
      setActiveTab("tasks");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleUninstall = async (moduleId: string) => {
    setError(null);
    setNotice(null);
    setBusyId(moduleId);
    try {
      await api.uninstallModule(moduleId);
      await refreshModules();
      await loadRegistry(sourceMode);
      setNotice(`已卸载模块 ${moduleId}`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleInstallRuntime = async (runtimeId: string) => {
    setError(null);
    setNotice(null);
    setBusyId(`rt:${runtimeId}`);
    try {
      const task = await api.installRuntime(runtimeId);
      upsertTask(task);
      setActiveTab("tasks");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="flex flex-col gap-5">
      <header className="flex items-start justify-between gap-4 flex-wrap">
        <div className="flex flex-col gap-1">
          <h1 className="text-[18px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
            模块仓库
          </h1>
          <p className="text-[13px] text-[var(--text-secondary)]">
            优先使用 npm + npmmirror 多源分发并强制校验 SHA-256，支持导入本地 .tgz / .zip 模块包。
          </p>
        </div>

        <div className="flex items-center gap-2 shrink-0">
          <Button
            variant="secondary"
            size="sm"
            disabled={loading}
            onClick={() => void loadRegistry(sourceMode)}
          >
            <RefreshCw size={13} strokeWidth={1.5} />
            刷新
          </Button>
          <Button
            variant="primary"
            size="sm"
            disabled={busyId === "__import__"}
            onClick={() => void handleImportLocal()}
          >
            <PackagePlus size={13} strokeWidth={1.5} />
            {busyId === "__import__" ? "导入中..." : "导入本地包"}
          </Button>
        </div>
      </header>

      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3 flex items-center justify-between gap-3 flex-wrap">
        <div className="flex items-center gap-3 min-w-0">
          {IS_DEV && (
            <div className="inline-flex rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] p-0.5 shrink-0">
              {[
                { mode: "auto" as RegistrySourceMode, label: "默认索引" },
                { mode: "mock" as RegistrySourceMode, label: "本地测试源" },
              ].map((opt) => {
                const active = sourceMode === opt.mode;
                return (
                  <button
                    key={opt.mode}
                    type="button"
                    onClick={() => setSourceMode(opt.mode)}
                    className={[
                      "h-6 px-2.5 rounded-[3px] text-[12px] transition-colors duration-100 cursor-pointer",
                      active
                        ? "bg-[var(--bg-surface)] text-[var(--text-primary)] font-medium border border-[var(--border-subtle)]"
                        : "text-[var(--text-secondary)] border border-transparent hover:text-[var(--text-primary)]",
                    ].join(" ")}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          )}
          <span className="text-[12px] text-[var(--text-secondary)] truncate inline-flex items-center gap-2">
            {registry?.active_source_name && (
              <Badge tone={registry.fallback_used ? "warning" : "neutral"}>
                {registry.active_source_name}
              </Badge>
            )}
            <span className="font-mono-tabular truncate">
              {registry?.source_label ?? "—"}
            </span>
          </span>
        </div>

        {paths && (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => void api.openDirectory(paths.modules_dir)}
          >
            <FolderOpen size={13} strokeWidth={1.5} />
            modules/
          </Button>
        )}
      </section>

      {error && (
        <div
          role="alert"
          className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-danger)] break-all"
        >
          {error}
        </div>
      )}

      {notice && (
        <div className="rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--text-primary)] inline-flex items-center gap-1.5">
          <Check
            size={14}
            strokeWidth={1.5}
            className="text-[var(--status-success)] shrink-0"
          />
          <span>{notice}</span>
        </div>
      )}

      {loading ? (
        <div className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-6 text-[13px] text-[var(--text-secondary)]">
          正在拉取模块索引...
        </div>
      ) : registry && registry.modules.length > 0 ? (
        <div className="flex flex-col gap-3">
          {registry.modules.map((mod) => {
            const isInstalled = Boolean(mod.installed_version);
            const hasMissingRt = mod.missing_runtimes.length > 0;
            return (
              <article
                key={mod.id}
                className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3"
              >
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 flex-wrap">
                      <h2 className="text-[14px] font-medium text-[var(--text-primary)]">
                        {mod.name}
                      </h2>
                      <Badge tone="neutral">v{mod.version}</Badge>
                      <Badge tone="neutral">
                        {NETWORK_SCOPE_LABEL[mod.network_scope]}
                      </Badge>
                      {isInstalled && (
                        <Badge tone={mod.has_update ? "accent" : "success"}>
                          {mod.has_update
                            ? `可更新 (当前 v${mod.installed_version})`
                            : "已安装"}
                        </Badge>
                      )}
                    </div>
                    <p className="text-[12px] text-[var(--text-secondary)] mt-1">
                      {mod.description}
                    </p>
                    <div className="flex items-center gap-3 mt-1.5 text-[11px] font-mono-tabular text-[var(--text-muted)] flex-wrap">
                      <span>id: {mod.id}</span>
                      {mod.package?.format && (
                        <span>format: .{mod.package.format}</span>
                      )}
                      {mod.package?.size_bytes ? (
                        <span>size: {formatBytes(mod.package.size_bytes)}</span>
                      ) : null}
                      {mod.package?.mirrors?.length ? (
                        <span>mirrors: {mod.package.mirrors.length}</span>
                      ) : null}
                    </div>
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0">
                    {isInstalled && (
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={busyId === mod.id}
                        onClick={() => void handleUninstall(mod.id)}
                      >
                        <Trash2 size={13} strokeWidth={1.5} />
                        卸载
                      </Button>
                    )}

                    {mod.installable ? (
                      <Button
                        variant={
                          isInstalled && !mod.has_update
                            ? "secondary"
                            : "primary"
                        }
                        size="sm"
                        disabled={busyId === mod.id}
                        onClick={() => void handleInstallFromRegistry(mod.id)}
                      >
                        <Download size={13} strokeWidth={1.5} />
                        {busyId === mod.id
                          ? "处理中..."
                          : mod.has_update
                            ? "更新"
                            : isInstalled
                              ? "重装"
                              : "安装"}
                      </Button>
                    ) : (
                      <Badge tone="neutral">规划中</Badge>
                    )}
                  </div>
                </div>

                {mod.requires_runtimes.length > 0 && (
                  <div className="pt-2.5 border-t border-[var(--border-subtle)] flex items-center justify-between gap-3 flex-wrap">
                    <div className="flex items-center gap-2 flex-wrap text-[12px] text-[var(--text-secondary)]">
                      <span>依赖运行时：</span>
                      {mod.requires_runtimes.map((rtId) => {
                        const missing = mod.missing_runtimes.includes(rtId);
                        return (
                          <span key={rtId} className="inline-flex items-center gap-1">
                            <Badge tone={missing ? "warning" : "success"}>
                              {rtId} {missing ? "缺失" : "就绪"}
                            </Badge>
                            {missing && (
                              <button
                                type="button"
                                disabled={busyId === `rt:${rtId}`}
                                onClick={() => void handleInstallRuntime(rtId)}
                                className="text-[11px] text-[var(--accent)] hover:underline cursor-pointer disabled:opacity-50"
                              >
                                一键安装
                              </button>
                            )}
                          </span>
                        );
                      })}
                    </div>
                    {hasMissingRt && (
                      <button
                        type="button"
                        onClick={() => setActiveTab("settings")}
                        className="text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] cursor-pointer"
                      >
                        前往设置手动绑定
                      </button>
                    )}
                  </div>
                )}
              </article>
            );
          })}
        </div>
      ) : (
        <div className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-8 text-center text-[13px] text-[var(--text-secondary)]">
          当前索引暂无可用模块，可点击右上角「导入本地包」安装 .tgz / .zip 文件。
        </div>
      )}
    </div>
  );
};
