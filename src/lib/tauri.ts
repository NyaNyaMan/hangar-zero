import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";

import type { AppConfig, AppPaths } from "../types/config";
import type { ModuleManifest } from "../types/module";
import type {
  RegistryProbeResult,
  RegistryResponse,
  RegistrySourceMode,
  UpdateCheckResult,
} from "../types/registry";
import type { RuntimeStatus } from "../types/runtime";
import type { TaskLogEvent, TaskRecord, TaskUpdatedEvent } from "../types/task";

export const api = {
  getAppPaths: () => invoke<AppPaths>("get_app_paths"),
  getAppVersion: () => invoke<string>("get_app_version"),
  getConfig: () => invoke<AppConfig>("get_config"),
  saveConfig: (config: AppConfig) => invoke<AppConfig>("save_config", { config }),
  getActiveRegistrySource: () =>
    invoke<RegistryProbeResult | null>("get_active_registry_source"),
  testRegistryConnectivity: () =>
    invoke<RegistryProbeResult>("test_registry_connectivity"),
  checkUpdates: () => invoke<UpdateCheckResult>("check_updates"),
  downloadAndInstallAppUpdate: () =>
    invoke<TaskRecord>("download_and_install_app_update"),
  getRuntimeStatuses: () => invoke<RuntimeStatus[]>("get_runtime_statuses"),
  setRuntimePath: (runtimeId: string, path: string | null) =>
    invoke<RuntimeStatus[]>("set_runtime_path", { runtimeId, path }),
  installRuntime: (runtimeId: string) =>
    invoke<TaskRecord>("install_runtime", { runtimeId }),
  importLocalRuntime: (runtimeId: string, archivePath: string) =>
    invoke<RuntimeStatus[]>("import_local_runtime", {
      runtimeId,
      archivePath,
    }),
  updateYtDlp: () => invoke<TaskRecord>("update_yt_dlp"),

  listInstalledModules: () => invoke<ModuleManifest[]>("list_installed_modules"),
  fetchRegistry: (sourceMode: RegistrySourceMode) =>
    invoke<RegistryResponse>("fetch_registry", { sourceMode }),
  installModuleFromRegistry: (
    moduleId: string,
    sourceMode: RegistrySourceMode,
  ) =>
    invoke<TaskRecord>("install_module_from_registry", {
      moduleId,
      sourceMode,
    }),
  importLocalModule: (archivePath: string) =>
    invoke<ModuleManifest>("import_local_module", { archivePath }),
  uninstallModule: (moduleId: string) =>
    invoke<void>("uninstall_module", { moduleId }),

  submitTask: (moduleId: string, params: Record<string, unknown>) =>
    invoke<TaskRecord>("submit_task", { moduleId, params }),
  cancelTask: (taskId: string) => invoke<void>("cancel_task", { taskId }),
  listTasks: () => invoke<TaskRecord[]>("list_tasks"),
  clearFinishedTasks: () => invoke<number>("clear_finished_tasks"),

  onTaskUpdated: (
    handler: (event: TaskUpdatedEvent) => void,
  ): Promise<UnlistenFn> =>
    listen<TaskUpdatedEvent>("task://updated", (event) =>
      handler(event.payload),
    ),

  onTaskLog: (handler: (event: TaskLogEvent) => void): Promise<UnlistenFn> =>
    listen<TaskLogEvent>("task://log", (event) => handler(event.payload)),

  onModulesChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("modules://changed", () => handler()),

  onRuntimesChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("runtimes://changed", () => handler()),

  pickPath: async (
    mode: "file" | "directory",
    accept?: string[],
  ): Promise<string | null> => {
    const selected = await open({
      directory: mode === "directory",
      multiple: false,
      filters:
        mode === "file" && accept?.length
          ? [{ name: "支持的文件", extensions: accept }]
          : undefined,
    });
    if (typeof selected === "string") {
      return selected;
    }
    return null;
  },

  pickFiles: async (accept?: string[]): Promise<string[]> => {
    const selected = await open({
      directory: false,
      multiple: true,
      filters: accept?.length
        ? [{ name: "支持的文件", extensions: accept }]
        : undefined,
    });
    if (Array.isArray(selected)) {
      return selected;
    }
    if (typeof selected === "string") {
      return [selected];
    }
    return [];
  },

  pickArchive: async (): Promise<string | null> => {
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "模块包 (*.tgz, *.zip)", extensions: ["tgz", "zip"] }],
    });
    return typeof selected === "string" ? selected : null;
  },

  pickExecutable: async (): Promise<string | null> => {
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "可执行文件 (*.exe)", extensions: ["exe"] }],
    });
    return typeof selected === "string" ? selected : null;
  },

  pickRuntimeArtifact: async (): Promise<string | null> => {
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [
        {
          name: "便携运行时包 (*.exe, *.zip, *.tgz)",
          extensions: ["exe", "zip", "tgz"],
        },
      ],
    });
    return typeof selected === "string" ? selected : null;
  },

  openDirectory: async (path: string): Promise<void> => {
    try {
      await openPath(path);
    } catch {
      await revealItemInDir(path);
    }
  },
};
