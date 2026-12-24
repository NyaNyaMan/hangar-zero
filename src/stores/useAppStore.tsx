import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";

import { api } from "../lib/tauri";
import { applyTheme } from "../lib/theme";
import type { AppConfig, AppPaths, NavTab, ThemeMode } from "../types/config";
import type { ModuleManifest } from "../types/module";
import type {
  RegistryProbeResult,
  UpdateCheckResult,
} from "../types/registry";
import type { RuntimeStatus } from "../types/runtime";

interface AppContextValue {
  activeTab: NavTab;
  setActiveTab: (tab: NavTab) => void;
  appVersion: string;
  config: AppConfig | null;
  paths: AppPaths | null;
  runtimes: RuntimeStatus[];
  modules: ModuleManifest[];
  activeRegistrySource: RegistryProbeResult | null;
  setActiveRegistrySource: (probe: RegistryProbeResult | null) => void;
  updateStatus: UpdateCheckResult | null;
  checkingUpdates: boolean;
  updateError: string | null;
  checkForUpdates: (silent?: boolean) => Promise<void>;
  loading: boolean;
  error: string | null;
  refreshRuntimes: () => Promise<void>;
  refreshModules: () => Promise<void>;
  updateConfig: (next: AppConfig) => Promise<void>;
  setThemeMode: (mode: ThemeMode) => Promise<void>;
}

const AppContext = createContext<AppContextValue | null>(null);

export const AppProvider: React.FC<{ children: React.ReactNode }> = ({
  children,
}) => {
  const [activeTab, setActiveTab] = useState<NavTab>("modules");
  const [appVersion, setAppVersion] = useState<string>("0.1.0");
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [paths, setPaths] = useState<AppPaths | null>(null);
  const [runtimes, setRuntimes] = useState<RuntimeStatus[]>([]);
  const [modules, setModules] = useState<ModuleManifest[]>([]);
  const [activeRegistrySource, setActiveRegistrySource] =
    useState<RegistryProbeResult | null>(null);
  const [updateStatus, setUpdateStatus] = useState<UpdateCheckResult | null>(
    null,
  );
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const checkForUpdates = useCallback(async (silent = false) => {
    setCheckingUpdates(true);
    if (!silent) {
      setUpdateError(null);
    }
    try {
      const result = await api.checkUpdates();
      setUpdateStatus(result);
      setUpdateError(null);
      setActiveRegistrySource({
        ok: true,
        mode: "official",
        source_id: result.source_id,
        source_name: result.source_name,
        latency_ms: null,
        message: `已连接 ${result.source_name}`,
        attempts: [],
      });
    } catch (err) {
      if (!silent) {
        setUpdateError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      setCheckingUpdates(false);
    }
  }, []);

  const bootstrap = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [
        loadedPaths,
        loadedVersion,
        loadedConfig,
        loadedRuntimes,
        loadedModules,
        loadedSource,
      ] = await Promise.all([
        api.getAppPaths(),
        api.getAppVersion().catch(() => "0.1.0"),
        api.getConfig(),
        api.getRuntimeStatuses(),
        api.listInstalledModules(),
        api.getActiveRegistrySource().catch(() => null),
      ]);
      setPaths(loadedPaths);
      setAppVersion(loadedVersion);
      setConfig(loadedConfig);
      setRuntimes(loadedRuntimes);
      setModules(loadedModules);
      setActiveRegistrySource(loadedSource);
      applyTheme(loadedConfig.theme);

      if (loadedConfig.auto_check_updates !== false) {
        void checkForUpdates(true);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [checkForUpdates]);

  const refreshRuntimes = useCallback(async () => {
    const statuses = await api.getRuntimeStatuses();
    setRuntimes(statuses);
  }, []);

  const refreshModules = useCallback(async () => {
    const installed = await api.listInstalledModules();
    setModules(installed);
  }, []);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // Listen to backend modules/runtimes updates with strict StrictMode cleanup.
  useEffect(() => {
    let active = true;
    let unlistenModules: (() => void) | null = null;
    let unlistenRuntimes: (() => void) | null = null;

    void (async () => {
      try {
        const fn = await api.onModulesChanged(() => {
          if (active) {
            void refreshModules();
            void checkForUpdates(true);
          }
        });
        if (!active) {
          fn();
          return;
        }
        unlistenModules = fn;

        const fnRt = await api.onRuntimesChanged(() => {
          if (active) {
            void refreshRuntimes();
            void checkForUpdates(true);
          }
        });
        if (!active) {
          fnRt();
          return;
        }
        unlistenRuntimes = fnRt;
      } catch {
        // Ignore outside Tauri runtime.
      }
    })();

    return () => {
      active = false;
      if (unlistenModules) unlistenModules();
      if (unlistenRuntimes) unlistenRuntimes();
    };
  }, [refreshModules, refreshRuntimes, checkForUpdates]);

  // Listen to OS color scheme changes when theme is set to "system".
  useEffect(() => {
    const mode = config?.theme ?? "system";
    applyTheme(mode);
    if (mode !== "system" || !window.matchMedia) {
      return;
    }
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const listener = () => applyTheme("system");
    mq.addEventListener("change", listener);
    return () => mq.removeEventListener("change", listener);
  }, [config?.theme]);

  const updateConfig = useCallback(async (next: AppConfig) => {
    const saved = await api.saveConfig(next);
    setConfig(saved);
    applyTheme(saved.theme);
  }, []);

  const setThemeMode = useCallback(
    async (mode: ThemeMode) => {
      if (!config) return;
      applyTheme(mode);
      await updateConfig({ ...config, theme: mode });
    },
    [config, updateConfig],
  );

  const value = useMemo<AppContextValue>(
    () => ({
      activeTab,
      setActiveTab,
      appVersion,
      config,
      paths,
      runtimes,
      modules,
      activeRegistrySource,
      setActiveRegistrySource,
      updateStatus,
      checkingUpdates,
      updateError,
      checkForUpdates,
      loading,
      error,
      refreshRuntimes,
      refreshModules,
      updateConfig,
      setThemeMode,
    }),
    [
      activeTab,
      appVersion,
      config,
      paths,
      runtimes,
      modules,
      activeRegistrySource,
      updateStatus,
      checkingUpdates,
      updateError,
      checkForUpdates,
      loading,
      error,
      refreshRuntimes,
      refreshModules,
      updateConfig,
      setThemeMode,
    ],
  );

  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
};

export function useAppStore(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) {
    throw new Error("useAppStore must be used inside AppProvider");
  }
  return ctx;
}
