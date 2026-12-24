import React from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Box, Copy, Minus, Square, X } from "lucide-react";

import { useAppStore } from "../../stores/useAppStore";

interface TitleBarProps {
  isMaximized: boolean;
  onMaximizedChange: (maximized: boolean) => void;
}

export const TitleBar: React.FC<TitleBarProps> = ({
  isMaximized,
  onMaximizedChange,
}) => {
  const { appVersion } = useAppStore();
  const handleMinimize = async () => {
    try {
      await getCurrentWindow().minimize();
    } catch {
      // Ignore outside Tauri runtime.
    }
  };

  const handleToggleMaximize = async () => {
    try {
      const appWindow = getCurrentWindow();
      await appWindow.toggleMaximize();
      onMaximizedChange(await appWindow.isMaximized());
    } catch {
      // Ignore outside Tauri runtime.
    }
  };

  const handleClose = async () => {
    try {
      await getCurrentWindow().close();
    } catch {
      // Ignore outside Tauri runtime.
    }
  };

  const handleDragRegionDoubleClick = (
    e: React.MouseEvent<HTMLDivElement>,
  ) => {
    if ((e.target as HTMLElement).closest("button")) {
      return;
    }
    void handleToggleMaximize();
  };

  return (
    <header
      className="h-9 shrink-0 flex items-center justify-between bg-[var(--bg-app)] border-b border-[var(--border-subtle)] select-none"
      role="banner"
    >
      <div
        data-tauri-drag-region
        onDoubleClick={handleDragRegionDoubleClick}
        className="flex-1 h-full flex items-center gap-2 pl-3 pr-2 min-w-0"
      >
        <Box
          size={14}
          strokeWidth={1.5}
          className="text-[var(--text-primary)] pointer-events-none shrink-0"
        />
        <span className="text-[12px] font-medium tracking-[0.01em] text-[var(--text-primary)] pointer-events-none truncate">
          Hangar Zero
        </span>
        <span className="text-[11px] font-mono-tabular text-[var(--text-muted)] pointer-events-none">
          v{appVersion}
        </span>
      </div>

      <div className="flex items-center h-full shrink-0">
        <button
          type="button"
          onClick={() => void handleMinimize()}
          aria-label="最小化"
          title="最小化"
          className="w-[46px] h-[36px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] transition-colors duration-100 cursor-default"
        >
          <Minus size={14} strokeWidth={1.5} />
        </button>

        <button
          type="button"
          onClick={() => void handleToggleMaximize()}
          aria-label={isMaximized ? "还原" : "最大化"}
          title={isMaximized ? "还原" : "最大化"}
          className="w-[46px] h-[36px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] transition-colors duration-100 cursor-default"
        >
          {isMaximized ? (
            <Copy size={11} strokeWidth={1.5} />
          ) : (
            <Square size={11} strokeWidth={1.5} />
          )}
        </button>

        <button
          type="button"
          onClick={() => void handleClose()}
          aria-label="关闭"
          title="关闭"
          className="w-[46px] h-[36px] inline-flex items-center justify-center text-[var(--text-secondary)] hover:bg-[var(--titlebar-close-hover-bg)] hover:text-[var(--titlebar-close-hover-fg)] transition-colors duration-100 cursor-default"
        >
          <X size={14} strokeWidth={1.5} />
        </button>
      </div>
    </header>
  );
};
