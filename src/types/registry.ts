import type { RegistryMode } from "./config";
import type { NetworkScope } from "./module";

export type RegistrySourceMode = "auto" | "mock";

export interface RegistryPackage {
  format?: string | null;
  mirrors: string[];
  sha256: string;
  size_bytes?: number | null;
}

export interface RegistryModuleView {
  id: string;
  name: string;
  description: string;
  version: string;
  category: string;
  network_scope: NetworkScope;
  requires_runtimes: string[];
  package?: RegistryPackage | null;
  installed_version?: string | null;
  has_update: boolean;
  missing_runtimes: string[];
  installable: boolean;
}

export interface RegistryProbeResult {
  ok: boolean;
  mode: RegistryMode;
  source_id: string;
  source_name: string;
  latency_ms: number | null;
  message: string;
  attempts: string[];
}

export interface RegistryResponse {
  source_mode: RegistrySourceMode;
  source_label: string;
  active_source_id: string;
  active_source_name: string;
  fallback_used: boolean;
  updated_at: string;
  modules: RegistryModuleView[];
}
