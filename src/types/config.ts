export type ThemeMode = "system" | "light" | "dark";

export type ProxyMode = "system" | "custom" | "none";

export type RegistryMode = "official" | "custom";

export interface ProxyConfig {
  mode: ProxyMode;
  url: string | null;
}

export interface AppConfig {
  theme: ThemeMode;
  proxy: ProxyConfig;
  registry_mode: RegistryMode;
  registry_url: string;
  max_concurrent_tasks: number;
  runtime_paths: Record<string, string>;
  github_mirror_prefix: string | null;
  auto_check_updates: boolean;
}

export interface AppPaths {
  root_dir: string;
  runtimes_dir: string;
  modules_dir: string;
  config_path: string;
}

export type NavTab = "modules" | "registry" | "tasks" | "settings";
