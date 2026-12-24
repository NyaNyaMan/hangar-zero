import type { NetworkScope } from "../types/module";
import type { RuntimeSource } from "../types/runtime";

export const NETWORK_SCOPE_LABEL: Record<NetworkScope, string> = {
  offline: "纯本地",
  cn: "国内直连",
  global: "国际网络",
};

export const RUNTIME_SOURCE_META: Record<
  RuntimeSource,
  { label: string; tone: "neutral" | "success" | "accent" }
> = {
  manual: { label: "手动绑定", tone: "accent" },
  managed: { label: "本地目录", tone: "success" },
  system_path: { label: "系统 PATH", tone: "success" },
  missing: { label: "未安装", tone: "neutral" },
};

export function formatBytes(bytes?: number | null): string {
  if (!bytes || bytes <= 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}
