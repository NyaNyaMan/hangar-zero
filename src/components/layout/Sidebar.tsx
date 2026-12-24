import React from "react";
import { Boxes, ListTodo, Package, Settings } from "lucide-react";

import { useAppStore } from "../../stores/useAppStore";
import { useTaskStore } from "../../stores/useTaskStore";
import type { NavTab } from "../../types/config";

interface NavItem {
  id: NavTab;
  label: string;
  icon: React.FC<{ size?: number; strokeWidth?: number; className?: string }>;
}

const NAV_ITEMS: NavItem[] = [
  { id: "modules", label: "已装模块", icon: Boxes },
  { id: "registry", label: "模块仓库", icon: Package },
  { id: "tasks", label: "任务队列", icon: ListTodo },
  { id: "settings", label: "设置", icon: Settings },
];

export const Sidebar: React.FC = () => {
  const {
    activeTab,
    setActiveTab,
    appVersion,
    config,
    activeRegistrySource,
    updateStatus,
  } = useAppStore();
  const { activeCount } = useTaskStore();

  const moduleUpdateCount = updateStatus?.module_updates.length ?? 0;
  const hasSettingsUpdate = Boolean(
    updateStatus?.app.has_update || (updateStatus?.runtime_updates.length ?? 0) > 0,
  );

  const sourceSummary =
    config?.registry_mode === "custom"
      ? "索引 · 自定义源"
      : activeRegistrySource?.ok
        ? `官方源 · ${activeRegistrySource.source_name}`
        : "官方源 · 自动择优";

  return (
    <aside className="w-[180px] shrink-0 h-full bg-[var(--bg-app)] border-r border-[var(--border-subtle)] flex flex-col py-2.5 px-2 select-none">
      <nav className="flex flex-col gap-0.5" aria-label="主导航">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const isActive = activeTab === item.id;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => setActiveTab(item.id)}
              aria-current={isActive ? "page" : undefined}
              className={[
                "h-8 px-2.5 rounded-[4px] flex items-center justify-between text-[13px] transition-colors duration-100 cursor-pointer",
                isActive
                  ? "bg-[var(--bg-active)] text-[var(--text-primary)] font-medium"
                  : "text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]",
              ].join(" ")}
            >
              <span className="flex items-center gap-2 min-w-0">
                <Icon
                  size={15}
                  strokeWidth={1.5}
                  className={
                    isActive
                      ? "text-[var(--text-primary)] shrink-0"
                      : "text-[var(--text-secondary)] shrink-0"
                  }
                />
                <span className="truncate">{item.label}</span>
              </span>

              {item.id === "registry" && moduleUpdateCount > 0 && (
                <span className="font-mono-tabular text-[11px] leading-none px-1.5 py-0.5 rounded-[4px] bg-[var(--accent)] text-[var(--accent-fg)]">
                  {moduleUpdateCount}
                </span>
              )}

              {item.id === "tasks" && activeCount > 0 && (
                <span className="font-mono-tabular text-[11px] leading-none px-1.5 py-0.5 rounded-[4px] bg-[var(--accent)] text-[var(--accent-fg)]">
                  {activeCount}
                </span>
              )}

              {item.id === "settings" && hasSettingsUpdate && (
                <span
                  aria-label="有可用更新"
                  className="w-1.5 h-1.5 rounded-full bg-[var(--accent)] shrink-0"
                />
              )}
            </button>
          );
        })}
      </nav>

      <div className="mt-auto pt-3 px-2.5 border-t border-[var(--border-subtle)]">
        <p className="text-[11px] font-mono-tabular text-[var(--text-muted)] leading-snug">
          Hangar Zero v{appVersion}
        </p>
        <p className="text-[11px] text-[var(--text-secondary)] mt-0.5 truncate">
          {sourceSummary}
        </p>
      </div>
    </aside>
  );
};
