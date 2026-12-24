import React, { useEffect, useState } from "react";
import {
  Check,
  Download,
  FolderOpen,
  Link2,
  PackagePlus,
  RefreshCw,
  Save,
  X,
} from "lucide-react";

import { Badge } from "../components/ui/Badge";
import { Button } from "../components/ui/Button";
import { formatBytes } from "../lib/labels";
import { RUNTIME_SOURCE_META } from "../lib/labels";
import { api } from "../lib/tauri";
import { useAppStore } from "../stores/useAppStore";
import { useTaskStore } from "../stores/useTaskStore";
import type { ProxyMode, RegistryMode, ThemeMode } from "../types/config";
import type { RegistryProbeResult } from "../types/registry";

const THEME_OPTIONS: { value: ThemeMode; label: string }[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
];

const PROXY_OPTIONS: { value: ProxyMode; label: string }[] = [
  { value: "system", label: "系统代理" },
  { value: "custom", label: "自定义代理" },
  { value: "none", label: "直连（无代理）" },
];

const REGISTRY_MODE_OPTIONS: { value: RegistryMode; label: string }[] = [
  { value: "official", label: "官方源（自动择优）" },
  { value: "custom", label: "自定义源（高级）" },
];

export const SettingsPage: React.FC = () => {
  const {
    appVersion,
    config,
    paths,
    runtimes,
    activeRegistrySource,
    setActiveRegistrySource,
    updateStatus,
    checkingUpdates,
    updateError,
    checkForUpdates,
    refreshRuntimes,
    updateConfig,
    setThemeMode,
    setActiveTab,
  } = useAppStore();
  const { upsertTask } = useTaskStore();
  const [installingAppUpdate, setInstallingAppUpdate] = useState(false);
  const [appUpdateActionError, setAppUpdateActionError] = useState<string | null>(null);

  const [proxyMode, setProxyMode] = useState<ProxyMode>("system");
  const [proxyUrl, setProxyUrl] = useState("");
  const [registryMode, setRegistryMode] = useState<RegistryMode>("official");
  const [registryUrl, setRegistryUrl] = useState("");
  const [githubMirrorPrefix, setGithubMirrorPrefix] = useState("");
  const [maxConcurrent, setMaxConcurrent] = useState(2);
  const [saving, setSaving] = useState(false);
  const [saveFeedback, setSaveFeedback] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [testingConn, setTestingConn] = useState(false);
  const [probeResult, setProbeResult] = useState<RegistryProbeResult | null>(
    null,
  );
  const [runtimeBusy, setRuntimeBusy] = useState<string | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [runtimeNotice, setRuntimeNotice] = useState<string | null>(null);

  useEffect(() => {
    if (!config) return;
    setProxyMode(config.proxy.mode);
    setProxyUrl(config.proxy.url ?? "");
    setRegistryMode(config.registry_mode ?? "official");
    setRegistryUrl(config.registry_url);
    setGithubMirrorPrefix(config.github_mirror_prefix ?? "");
    setMaxConcurrent(config.max_concurrent_tasks);
  }, [config]);

  const handleSaveNetwork = async () => {
    if (!config) return;
    setSaving(true);
    setSaveError(null);
    setSaveFeedback(null);
    try {
      await updateConfig({
        ...config,
        proxy: {
          mode: proxyMode,
          url: proxyMode === "custom" ? proxyUrl.trim() : null,
        },
        registry_mode: registryMode,
        registry_url: registryMode === "custom" ? registryUrl.trim() : "",
        github_mirror_prefix:
          registryMode === "custom" ? githubMirrorPrefix.trim() || null : null,
        max_concurrent_tasks: maxConcurrent,
      });
      setSaveFeedback("配置已写入 config.json");
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRestoreOfficial = async () => {
    if (!config) return;
    setSaving(true);
    setSaveError(null);
    setSaveFeedback(null);
    setProbeResult(null);
    try {
      await updateConfig({
        ...config,
        registry_mode: "official",
        registry_url: "",
        github_mirror_prefix: null,
      });
      setRegistryMode("official");
      setRegistryUrl("");
      setGithubMirrorPrefix("");
      setSaveFeedback("已恢复官方默认索引源");
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleTestConnectivity = async () => {
    setTestingConn(true);
    setSaveError(null);
    try {
      const res = await api.testRegistryConnectivity();
      setProbeResult(res);
      setActiveRegistrySource(res);
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setTestingConn(false);
    }
  };

  const handleInstallRuntime = async (runtimeId: string) => {
    setRuntimeError(null);
    setRuntimeNotice(null);
    setRuntimeBusy(`dl:${runtimeId}`);
    try {
      const task = await api.installRuntime(runtimeId);
      upsertTask(task);
      setActiveTab("tasks");
    } catch (err) {
      setRuntimeError(err instanceof Error ? err.message : String(err));
    } finally {
      setRuntimeBusy(null);
    }
  };

  const handleImportRuntime = async (runtimeId: string) => {
    setRuntimeError(null);
    setRuntimeNotice(null);
    try {
      const archivePath = await api.pickRuntimeArtifact();
      if (!archivePath) return;
      setRuntimeBusy(`imp:${runtimeId}`);
      await api.importLocalRuntime(runtimeId, archivePath);
      await refreshRuntimes();
      setRuntimeNotice(`已导入 ${runtimeId} 便携运行时至 runtimes/${runtimeId}/`);
    } catch (err) {
      setRuntimeError(err instanceof Error ? err.message : String(err));
    } finally {
      setRuntimeBusy(null);
    }
  };

  const handleBindRuntimePath = async (runtimeId: string) => {
    setRuntimeError(null);
    setRuntimeNotice(null);
    try {
      const selected = await api.pickExecutable();
      if (!selected) return;
      setRuntimeBusy(`bind:${runtimeId}`);
      await api.setRuntimePath(runtimeId, selected);
      await refreshRuntimes();
      setRuntimeNotice(`已绑定 ${runtimeId} 路径`);
    } catch (err) {
      setRuntimeError(err instanceof Error ? err.message : String(err));
    } finally {
      setRuntimeBusy(null);
    }
  };

  const handleClearRuntimePath = async (runtimeId: string) => {
    setRuntimeError(null);
    setRuntimeNotice(null);
    setRuntimeBusy(`clear:${runtimeId}`);
    try {
      await api.setRuntimePath(runtimeId, null);
      await refreshRuntimes();
      setRuntimeNotice(`已清除 ${runtimeId} 手动绑定`);
    } catch (err) {
      setRuntimeError(err instanceof Error ? err.message : String(err));
    } finally {
      setRuntimeBusy(null);
    }
  };

  const handleToggleAutoCheckUpdates = async (checked: boolean) => {
    if (!config) return;
    setAppUpdateActionError(null);
    try {
      await updateConfig({ ...config, auto_check_updates: checked });
    } catch (err) {
      setAppUpdateActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleInstallAppUpdate = async () => {
    setInstallingAppUpdate(true);
    setAppUpdateActionError(null);
    try {
      const task = await api.downloadAndInstallAppUpdate();
      upsertTask(task);
      setActiveTab("tasks");
    } catch (err) {
      setAppUpdateActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setInstallingAppUpdate(false);
    }
  };

  return (
    <div className="flex flex-col gap-5">
      <header className="flex flex-col gap-1">
        <h1 className="text-[18px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
          设置
        </h1>
        <p className="text-[13px] text-[var(--text-secondary)]">
          配置版本更新、外观主题、便携运行时多源下载、代理透传与本地数据目录。
        </p>
      </header>

      {/* Application Version & 3-in-1 Updates */}
      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3">
        <div className="flex items-start justify-between gap-3 flex-wrap">
          <div>
            <div className="flex items-center gap-2 flex-wrap">
              <h2 className="text-[13px] font-medium text-[var(--text-primary)]">
                应用版本与更新
              </h2>
              <Badge tone="neutral">v{appVersion}</Badge>
              {checkingUpdates ? (
                <Badge tone="neutral">检查中...</Badge>
              ) : updateStatus?.app.has_update && updateStatus.app.latest_version ? (
                <Badge tone="accent">
                  发现新版本 v{updateStatus.app.latest_version}
                </Badge>
              ) : updateStatus ? (
                <Badge tone="success">已是最新版本</Badge>
              ) : null}
            </div>
            <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
              通过官方免代理索引源统一检测宿主本体、已装模块与便携运行时更新。
            </p>
          </div>

          <Button
            variant="secondary"
            size="sm"
            disabled={checkingUpdates}
            onClick={() => void checkForUpdates(false)}
          >
            <RefreshCw size={13} strokeWidth={1.5} />
            {checkingUpdates ? "检查中..." : "检查更新"}
          </Button>
        </div>

        <label className="inline-flex items-center gap-2 text-[12px] text-[var(--text-primary)] w-fit cursor-pointer select-none">
          <input
            type="checkbox"
            checked={config?.auto_check_updates ?? true}
            onChange={(e) => void handleToggleAutoCheckUpdates(e.target.checked)}
            className="accent-[var(--accent)]"
          />
          <span>启动时自动检查更新</span>
        </label>

        {updateStatus && (
          <div className="flex items-center gap-3 flex-wrap text-[12px] text-[var(--text-secondary)] pt-2 border-t border-[var(--border-subtle)]">
            <span className="font-mono-tabular">
              宿主：
              {updateStatus.app.has_update && updateStatus.app.latest_version
                ? `可升至 v${updateStatus.app.latest_version}`
                : "最新"}
            </span>
            <span className="font-mono-tabular">
              模块：{updateStatus.module_updates.length} 项可更新
            </span>
            {updateStatus.module_updates.length > 0 && (
              <button
                type="button"
                onClick={() => setActiveTab("registry")}
                className="text-[var(--accent)] hover:underline cursor-pointer"
              >
                前往模块仓库
              </button>
            )}
            <span className="font-mono-tabular">
              运行时：{updateStatus.runtime_updates.length} 项可更新
            </span>
          </div>
        )}

        {updateStatus?.app.has_update && updateStatus.app.latest_version && (
          <div className="rounded-[4px] border border-[var(--border-strong)] bg-[var(--bg-subtle)] p-3 flex flex-col gap-2">
            <div className="flex items-center justify-between gap-3 flex-wrap">
              <div className="flex items-center gap-2 flex-wrap">
                <span className="text-[13px] font-medium text-[var(--text-primary)]">
                  Hangar Zero v{updateStatus.app.latest_version}
                </span>
                {updateStatus.app.published_at && (
                  <span className="text-[11px] font-mono-tabular text-[var(--text-muted)]">
                    {updateStatus.app.published_at.slice(0, 10)}
                  </span>
                )}
                {updateStatus.app.package?.size_bytes ? (
                  <span className="text-[11px] font-mono-tabular text-[var(--text-muted)]">
                    {formatBytes(updateStatus.app.package.size_bytes)}
                  </span>
                ) : null}
              </div>

              {updateStatus.app.package && (
                <Button
                  variant="primary"
                  size="sm"
                  disabled={installingAppUpdate}
                  onClick={() => void handleInstallAppUpdate()}
                >
                  <Download size={13} strokeWidth={1.5} />
                  {installingAppUpdate ? "准备中..." : "下载并安装更新"}
                </Button>
              )}
            </div>
            {updateStatus.app.notes && (
              <p className="text-[12px] text-[var(--text-secondary)] whitespace-pre-line">
                {updateStatus.app.notes}
              </p>
            )}
          </div>
        )}

        {(updateError || appUpdateActionError) && (
          <div className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-danger)] break-all">
            {appUpdateActionError ?? updateError}
          </div>
        )}
      </section>

      {/* Appearance */}
      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3">
        <div>
          <h2 className="text-[13px] font-medium text-[var(--text-primary)]">
            外观主题
          </h2>
          <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
            浅灰 (#F8F8F7) / 炭灰 (#141415) 双主题，切换后立即持久化到 config.json。
          </p>
        </div>

        <div className="inline-flex rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] p-0.5 w-fit">
          {THEME_OPTIONS.map((opt) => {
            const active = (config?.theme ?? "system") === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => void setThemeMode(opt.value)}
                className={[
                  "h-7 px-3 rounded-[3px] text-[12px] transition-colors duration-100 cursor-pointer",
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
      </section>

      {/* Shared Portable Runtimes */}
      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h2 className="text-[13px] font-medium text-[var(--text-primary)]">
              运行环境管理（便携多源运行时）
            </h2>
            <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
              解析优先级：宿主私有目录 runtimes/ → 手动指定 / 系统 PATH → 多源流式下载（SHA-256 验真）或导入本地包。
            </p>
          </div>
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void refreshRuntimes()}
          >
            <RefreshCw size={13} strokeWidth={1.5} />
            重新检测
          </Button>
        </div>

        {runtimeError && (
          <div className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-danger)] break-all">
            {runtimeError}
          </div>
        )}

        {runtimeNotice && (
          <div className="rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-success)] inline-flex items-center gap-1.5">
            <Check size={14} strokeWidth={1.5} />
            {runtimeNotice}
          </div>
        )}

        <div className="divide-y divide-[var(--border-subtle)] border-t border-[var(--border-subtle)]">
          {runtimes.map((rt) => {
            const sourceMeta = RUNTIME_SOURCE_META[rt.source];
            const isBusy = runtimeBusy?.endsWith(`:${rt.id}`) ?? false;
            const rtUpdate = updateStatus?.runtime_updates.find(
              (u) => u.id === rt.id,
            );
            return (
              <div key={rt.id} className="py-3 flex flex-col gap-2">
                <div className="flex items-start justify-between gap-3 flex-wrap">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2 flex-wrap">
                      <span className="text-[13px] font-medium text-[var(--text-primary)]">
                        {rt.name}
                      </span>
                      <Badge tone={sourceMeta.tone}>{sourceMeta.label}</Badge>
                      {rt.optional && <Badge tone="neutral">可选增强</Badge>}
                      {rtUpdate && (
                        <Badge tone="accent">
                          有新版 v{rtUpdate.latest_version}
                        </Badge>
                      )}
                    </div>
                    <div className="text-[12px] text-[var(--text-secondary)] mt-0.5">
                      {rt.description}
                    </div>
                    <div className="text-[11px] font-mono-tabular text-[var(--text-muted)] break-all mt-1">
                      {rt.expected_path}
                    </div>
                    {rt.version && (
                      <div className="text-[11px] font-mono-tabular text-[var(--text-muted)] truncate mt-0.5">
                        {rt.version}
                      </div>
                    )}
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0 flex-wrap">
                    <Button
                      variant={rt.installed ? "secondary" : "primary"}
                      size="sm"
                      disabled={isBusy}
                      onClick={() => void handleInstallRuntime(rt.id)}
                    >
                      <Download size={13} strokeWidth={1.5} />
                      {rt.installed ? "多源更新" : "一键安装"}
                    </Button>

                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={isBusy}
                      onClick={() => void handleImportRuntime(rt.id)}
                    >
                      <PackagePlus size={13} strokeWidth={1.5} />
                      导入本地包
                    </Button>

                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={isBusy}
                      onClick={() => void handleBindRuntimePath(rt.id)}
                    >
                      <Link2 size={13} strokeWidth={1.5} />
                      手动指定
                    </Button>

                    {rt.source === "manual" && (
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={isBusy}
                        onClick={() => void handleClearRuntimePath(rt.id)}
                      >
                        <X size={13} strokeWidth={1.5} />
                        清除
                      </Button>
                    )}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      </section>

      {/* Proxy, Registry URL & Queue */}
      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-4">
        <div>
          <h2 className="text-[13px] font-medium text-[var(--text-primary)]">
            网络代理、索引源与并发
          </h2>
          <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
            拉取索引、多源下载模块/运行时及运行业务模块时自动应用。
          </p>
        </div>

        <div className="inline-flex rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] p-0.5 w-fit">
          {PROXY_OPTIONS.map((opt) => {
            const active = proxyMode === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => {
                  setProxyMode(opt.value);
                  setSaveFeedback(null);
                }}
                className={[
                  "h-7 px-3 rounded-[3px] text-[12px] transition-colors duration-100 cursor-pointer",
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

        {proxyMode === "custom" && (
          <div className="flex flex-col gap-1.5">
            <label
              htmlFor="proxy-url"
              className="text-[12px] font-medium text-[var(--text-primary)]"
            >
              代理地址
            </label>
            <input
              id="proxy-url"
              type="text"
              value={proxyUrl}
              onChange={(e) => setProxyUrl(e.target.value)}
              placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:7891"
              className="h-8 px-2.5 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-primary)] font-mono-tabular placeholder:text-[var(--text-muted)]"
            />
          </div>
        )}

        <div className="flex flex-col gap-3 pt-1">
          <div className="flex flex-col gap-1.5">
            <span className="text-[12px] font-medium text-[var(--text-primary)]">
              索引源模式
            </span>
            <div className="inline-flex rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] p-0.5 w-fit">
              {REGISTRY_MODE_OPTIONS.map((opt) => {
                const active = registryMode === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    onClick={() => {
                      setRegistryMode(opt.value);
                      setSaveFeedback(null);
                      setSaveError(null);
                    }}
                    className={[
                      "h-7 px-3 rounded-[3px] text-[12px] transition-colors duration-100 cursor-pointer",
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
          </div>

          {registryMode === "official" ? (
            <div className="rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] px-3 py-2.5 flex items-center justify-between gap-3 flex-wrap">
              <div className="min-w-0 flex flex-col gap-0.5">
                <div className="flex items-center gap-2 text-[12px] text-[var(--text-primary)]">
                  <span>当前命中节点</span>
                  <Badge
                    tone={
                      activeRegistrySource?.ok
                        ? "success"
                        : activeRegistrySource
                          ? "warning"
                          : "neutral"
                    }
                  >
                    {activeRegistrySource?.source_name ?? "待检测"}
                  </Badge>
                  {activeRegistrySource?.latency_ms != null && (
                    <span className="font-mono-tabular text-[11px] text-[var(--text-secondary)]">
                      {activeRegistrySource.latency_ms} ms
                    </span>
                  )}
                </div>
                <p className="text-[11px] text-[var(--text-secondary)]">
                  按 npmmirror → jsDelivr → npmjs → GitHub Raw 自动择优，单源 4s 超时静默降级。
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                disabled={testingConn}
                onClick={() => void handleTestConnectivity()}
              >
                <RefreshCw size={13} strokeWidth={1.5} />
                {testingConn ? "检测中..." : "测试连通性"}
              </Button>
            </div>
          ) : (
            <div className="flex flex-col gap-3 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-subtle)] p-3">
              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="registry-url"
                  className="text-[12px] font-medium text-[var(--text-primary)]"
                >
                  自定义 registry.json 地址或本地文件路径
                </label>
                <input
                  id="registry-url"
                  type="text"
                  value={registryUrl}
                  onChange={(e) => setRegistryUrl(e.target.value)}
                  placeholder="https://example.com/registry.json 或 D:\path\registry.json"
                  className="h-8 px-2.5 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-primary)] font-mono-tabular placeholder:text-[var(--text-muted)]"
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="github-mirror-prefix"
                  className="text-[12px] font-medium text-[var(--text-primary)]"
                >
                  GitHub 加速前缀（可选）
                </label>
                <input
                  id="github-mirror-prefix"
                  type="text"
                  value={githubMirrorPrefix}
                  onChange={(e) => setGithubMirrorPrefix(e.target.value)}
                  placeholder="例如：https://ghfast.top/"
                  className="h-8 px-2.5 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-primary)] font-mono-tabular placeholder:text-[var(--text-muted)]"
                />
              </div>

              <div className="flex items-center justify-between gap-2 pt-1">
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={saving}
                  onClick={() => void handleRestoreOfficial()}
                >
                  恢复官方默认
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={testingConn}
                  onClick={() => void handleTestConnectivity()}
                >
                  <RefreshCw size={13} strokeWidth={1.5} />
                  {testingConn ? "检测中..." : "测试连通性"}
                </Button>
              </div>
            </div>
          )}

          {probeResult && (
            <div
              className={[
                "rounded-[4px] border px-3 py-2 text-[12px] flex flex-col gap-1",
                probeResult.ok
                  ? "border-[var(--border-subtle)] bg-[var(--bg-subtle)] text-[var(--status-success)]"
                  : "border-[var(--status-warning)] bg-[var(--bg-subtle)] text-[var(--text-primary)]",
              ].join(" ")}
            >
              <span>{probeResult.message}</span>
              {probeResult.attempts.length > 0 && (
                <div className="font-mono-tabular text-[11px] text-[var(--text-secondary)] space-y-0.5 pt-0.5">
                  {probeResult.attempts.map((line, i) => (
                    <div key={`${line}-${i}`} className="break-all">
                      {line}
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="flex flex-col gap-1.5 w-44">
            <label
              htmlFor="max-concurrent"
              className="text-[12px] font-medium text-[var(--text-primary)]"
            >
              最大并发任务数（1–8）
            </label>
            <input
              id="max-concurrent"
              type="number"
              min={1}
              max={8}
              value={maxConcurrent}
              onChange={(e) => setMaxConcurrent(Number(e.target.value))}
              className="h-8 px-2.5 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-primary)] font-mono-tabular"
            />
          </div>
        </div>

        {saveError && (
          <div className="rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] px-3 py-2 text-[12px] text-[var(--status-danger)]">
            {saveError}
          </div>
        )}

        <div className="flex items-center justify-between gap-3 pt-2 border-t border-[var(--border-subtle)]">
          <span className="text-[12px] text-[var(--status-success)] inline-flex items-center gap-1.5">
            {saveFeedback && (
              <>
                <Check size={14} strokeWidth={1.5} />
                {saveFeedback}
              </>
            )}
          </span>
          <Button
            variant="primary"
            size="sm"
            disabled={saving}
            onClick={() => void handleSaveNetwork()}
          >
            <Save size={13} strokeWidth={1.5} />
            {saving ? "保存中..." : "保存配置"}
          </Button>
        </div>
      </section>

      {/* Data Directory */}
      <section className="rounded-[6px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 flex flex-col gap-3">
        <div className="flex items-center justify-between gap-3">
          <h2 className="text-[13px] font-medium text-[var(--text-primary)]">
            本地数据目录
          </h2>
          {paths && (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void api.openDirectory(paths.root_dir)}
            >
              <FolderOpen size={13} strokeWidth={1.5} />
              打开目录
            </Button>
          )}
        </div>

        {paths && (
          <dl className="grid grid-cols-1 gap-2 text-[12px]">
            {[
              { label: "根目录", value: paths.root_dir },
              { label: "runtimes/", value: paths.runtimes_dir },
              { label: "modules/", value: paths.modules_dir },
              { label: "配置文件", value: paths.config_path },
            ].map((item) => (
              <div
                key={item.label}
                className="flex flex-col sm:flex-row sm:items-center gap-1 sm:gap-3 py-1.5 border-t border-[var(--border-subtle)] first:border-t-0"
              >
                <dt className="w-24 shrink-0 text-[var(--text-secondary)]">
                  {item.label}
                </dt>
                <dd className="font-mono-tabular text-[var(--text-primary)] break-all">
                  {item.value}
                </dd>
              </div>
            ))}
          </dl>
        )}
      </section>
    </div>
  );
};
