import React from "react";

type BadgeTone = "neutral" | "accent" | "success" | "danger" | "warning";

interface BadgeProps {
  tone?: BadgeTone;
  children: React.ReactNode;
  className?: string;
}

const toneClasses: Record<BadgeTone, string> = {
  neutral:
    "bg-[var(--bg-subtle)] text-[var(--text-secondary)] border-[var(--border-subtle)]",
  accent:
    "bg-[var(--bg-subtle)] text-[var(--accent)] border-[var(--border-subtle)]",
  success:
    "bg-[var(--bg-subtle)] text-[var(--status-success)] border-[var(--border-subtle)]",
  danger:
    "bg-[var(--bg-subtle)] text-[var(--status-danger)] border-[var(--border-subtle)]",
  warning:
    "bg-[var(--bg-subtle)] text-[var(--status-warning)] border-[var(--border-subtle)]",
};

export const Badge: React.FC<BadgeProps> = ({
  tone = "neutral",
  children,
  className = "",
}) => {
  return (
    <span
      className={[
        "inline-flex items-center rounded-[4px] border px-1.5 py-0.5 text-[11px] font-medium leading-none whitespace-nowrap",
        toneClasses[tone],
        className,
      ].join(" ")}
    >
      {children}
    </span>
  );
};
