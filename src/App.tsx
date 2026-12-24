import React, { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { Sidebar } from "./components/layout/Sidebar";
import { TitleBar } from "./components/layout/TitleBar";
import { ModulesPage } from "./pages/ModulesPage";
import { RegistryPage } from "./pages/RegistryPage";
import { SettingsPage } from "./pages/SettingsPage";
import { TasksPage } from "./pages/TasksPage";
import { AppProvider, useAppStore } from "./stores/useAppStore";
import { TaskProvider } from "./stores/useTaskStore";

const Shell: React.FC = () => {
  const { activeTab, loading, error } = useAppStore();
  const [isMaximized, setIsMaximized] = useState(false);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;

    void (async () => {
      try {
        const appWindow = getCurrentWindow();
        const max = await appWindow.isMaximized();
        if (active) setIsMaximized(max);
        const fn = await appWindow.onResized(async () => {
          const next = await appWindow.isMaximized();
          if (active) setIsMaximized(next);
        });
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      } catch {
        // Ignore outside Tauri runtime.
      }
    })();

    return () => {
      active = false;
      if (unlisten) unlisten();
    };
  }, []);

  const renderPage = () => {
    if (loading) {
      return (
        <div className="text-[13px] text-[var(--text-secondary)] py-6">
          正在初始化工作区...
        </div>
      );
    }

    if (error) {
      return (
        <div className="rounded-[6px] border border-[var(--status-danger)] bg-[var(--bg-surface)] p-4 text-[13px] text-[var(--status-danger)]">
          初始化失败：{error}
        </div>
      );
    }

    switch (activeTab) {
      case "modules":
        return <ModulesPage />;
      case "registry":
        return <RegistryPage />;
      case "tasks":
        return <TasksPage />;
      case "settings":
        return <SettingsPage />;
    }
  };

  return (
    <div
      className={[
        "h-full w-full flex flex-col overflow-hidden bg-[var(--bg-app)]",
        isMaximized ? "" : "border border-[var(--border-subtle)]",
      ].join(" ")}
    >
      <TitleBar
        isMaximized={isMaximized}
        onMaximizedChange={setIsMaximized}
      />

      <div className="flex-1 min-h-0 flex">
        <Sidebar />
        <main className="flex-1 min-w-0 h-full overflow-y-auto bg-[var(--bg-surface)]">
          <div className="max-w-[760px] px-7 py-6">{renderPage()}</div>
        </main>
      </div>
    </div>
  );
};

export const App: React.FC = () => {
  return (
    <AppProvider>
      <TaskProvider>
        <Shell />
      </TaskProvider>
    </AppProvider>
  );
};

export default App;
