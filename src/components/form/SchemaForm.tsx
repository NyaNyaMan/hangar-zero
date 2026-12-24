import React, { useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { FilePlus2, FolderOpen, Play, Upload, X } from "lucide-react";

import { api } from "../../lib/tauri";
import type { UiSchemaField } from "../../types/module";
import { Button } from "../ui/Button";

interface SchemaFormProps {
  schema: UiSchemaField[];
  submitLabel?: string;
  submitting?: boolean;
  onSubmit: (values: Record<string, unknown>) => Promise<void> | void;
}

type FormValue = string | number | boolean | string[];

function normalizeFieldType(field: UiSchemaField):
  | "text"
  | "number"
  | "select"
  | "checkbox"
  | "file"
  | "files"
  | "directory" {
  if (field.type === "boolean") return "checkbox";
  if (field.type === "path") {
    return field.mode === "directory" ? "directory" : "file";
  }
  return field.type;
}

function buildInitialValues(schema: UiSchemaField[]): Record<string, FormValue> {
  const initial: Record<string, FormValue> = {};
  for (const field of schema) {
    const kind = normalizeFieldType(field);
    if (field.default !== undefined) {
      initial[field.key] = Array.isArray(field.default)
        ? [...field.default]
        : field.default;
    } else if (kind === "checkbox") {
      initial[field.key] = false;
    } else if (kind === "number") {
      initial[field.key] = field.min ?? 0;
    } else if (kind === "select" && field.options?.length) {
      initial[field.key] = field.options[0].value;
    } else if (kind === "files") {
      initial[field.key] = [];
    } else {
      initial[field.key] = "";
    }
  }
  return initial;
}

function matchesAccept(filePath: string, accept?: string[]): boolean {
  if (!accept || accept.length === 0) return true;
  const lower = filePath.toLowerCase();
  return accept.some((ext) => {
    const clean = ext.replace(/^\./, "").toLowerCase();
    return lower.endsWith(`.${clean}`);
  });
}

function appendUniqueFiles(
  existing: string[],
  incoming: string[],
  accept?: string[],
): string[] {
  const set = new Set(existing);
  const next = [...existing];
  for (const path of incoming) {
    const trimmed = path.trim();
    if (!trimmed || set.has(trimmed)) continue;
    if (!matchesAccept(trimmed, accept)) continue;
    set.add(trimmed);
    next.push(trimmed);
  }
  return next;
}

export const SchemaForm: React.FC<SchemaFormProps> = ({
  schema,
  submitLabel = "启动任务",
  submitting = false,
  onSubmit,
}) => {
  const [values, setValues] = useState<Record<string, FormValue>>(() =>
    buildInitialValues(schema),
  );
  const [validationError, setValidationError] = useState<string | null>(null);
  const [dragHoverKey, setDragHoverKey] = useState<string | null>(null);
  const dropzoneRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const schemaRef = useRef(schema);
  schemaRef.current = schema;

  useEffect(() => {
    setValues(buildInitialValues(schema));
    setValidationError(null);
    setDragHoverKey(null);
  }, [schema]);

  // Native Tauri v2 drag-and-drop for `files` fields (with strict StrictMode cleanup).
  useEffect(() => {
    const hasFilesField = schema.some((f) => normalizeFieldType(f) === "files");
    if (!hasFilesField) return;

    let active = true;
    let unlisten: (() => void) | null = null;

    const findTargetKey = (x?: number, y?: number): string | null => {
      const fileFields = schemaRef.current.filter(
        (f) => normalizeFieldType(f) === "files",
      );
      if (fileFields.length === 0) return null;
      if (x !== undefined && y !== undefined) {
        const dpr = window.devicePixelRatio || 1;
        const cssX = x / dpr;
        const cssY = y / dpr;
        for (const field of fileFields) {
          const el = dropzoneRefs.current[field.key];
          if (!el) continue;
          const rect = el.getBoundingClientRect();
          if (
            cssX >= rect.left &&
            cssX <= rect.right &&
            cssY >= rect.top &&
            cssY <= rect.bottom
          ) {
            return field.key;
          }
        }
      }
      // Fallback to first `files` field if drop happened inside the form window.
      return fileFields.length === 1 ? fileFields[0].key : null;
    };

    void (async () => {
      try {
        const fn = await getCurrentWebview().onDragDropEvent((event) => {
          if (!active) return;
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            const key = findTargetKey(payload.position?.x, payload.position?.y);
            setDragHoverKey(key);
          } else if (payload.type === "leave") {
            setDragHoverKey(null);
          } else if (payload.type === "drop") {
            const key = findTargetKey(payload.position?.x, payload.position?.y);
            setDragHoverKey(null);
            if (!key || !payload.paths?.length) return;
            const field = schemaRef.current.find((f) => f.key === key);
            setValues((prev) => {
              const current = Array.isArray(prev[key])
                ? (prev[key] as string[])
                : [];
              return {
                ...prev,
                [key]: appendUniqueFiles(current, payload.paths, field?.accept),
              };
            });
            setValidationError(null);
          }
        });
        if (!active) {
          fn();
          return;
        }
        unlisten = fn;
      } catch {
        // Ignore outside Tauri WebView runtime.
      }
    })();

    return () => {
      active = false;
      if (unlisten) unlisten();
    };
  }, [schema]);

  const setFieldValue = (key: string, value: FormValue) => {
    setValues((prev) => ({ ...prev, [key]: value }));
    if (validationError) setValidationError(null);
  };

  const handlePickSinglePath = async (
    field: UiSchemaField,
    mode: "file" | "directory",
  ) => {
    try {
      const selected = await api.pickPath(mode, field.accept);
      if (selected !== null) {
        setFieldValue(field.key, selected);
      }
    } catch (err) {
      setValidationError(
        `无法打开系统选择器：${err instanceof Error ? err.message : String(err)}`,
      );
    }
  };

  const handlePickMultipleFiles = async (field: UiSchemaField) => {
    try {
      const picked = await api.pickFiles(field.accept);
      if (picked.length > 0) {
        const current = Array.isArray(values[field.key])
          ? (values[field.key] as string[])
          : [];
        setFieldValue(
          field.key,
          appendUniqueFiles(current, picked, field.accept),
        );
      }
    } catch (err) {
      setValidationError(
        `无法打开文件选择器：${err instanceof Error ? err.message : String(err)}`,
      );
    }
  };

  const handleRemoveFile = (key: string, index: number) => {
    const current = Array.isArray(values[key]) ? (values[key] as string[]) : [];
    setFieldValue(
      key,
      current.filter((_, idx) => idx !== index),
    );
  };

  const handleFormSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const payload: Record<string, unknown> = {};

    for (const field of schema) {
      const kind = normalizeFieldType(field);
      const raw = values[field.key];

      if (kind === "number") {
        const num = typeof raw === "number" ? raw : Number(raw);
        if (Number.isNaN(num)) {
          setValidationError(`「${field.label}」必须是有效数字`);
          return;
        }
        if (field.min !== undefined && num < field.min) {
          setValidationError(`「${field.label}」不能小于 ${field.min}`);
          return;
        }
        if (field.max !== undefined && num > field.max) {
          setValidationError(`「${field.label}」不能大于 ${field.max}`);
          return;
        }
        payload[field.key] = num;
      } else if (kind === "checkbox") {
        payload[field.key] = Boolean(raw);
      } else if (kind === "files") {
        const list = Array.isArray(raw) ? raw : [];
        if (field.required && list.length === 0) {
          setValidationError(`请至少选择一个「${field.label}」`);
          return;
        }
        payload[field.key] = list;
      } else {
        const str = String(raw ?? "").trim();
        if (field.required && str.length === 0) {
          setValidationError(`请填写「${field.label}」`);
          return;
        }
        payload[field.key] = str;
      }
    }

    setValidationError(null);
    await onSubmit(payload);
  };

  const inputBaseClass =
    "w-full h-8 px-2.5 rounded-[4px] border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] hover:border-[var(--border-strong)] focus:border-[var(--accent)] transition-colors duration-100";

  return (
    <form
      onSubmit={(e) => void handleFormSubmit(e)}
      className="flex flex-col gap-4"
    >
      {schema.map((field) => {
        const kind = normalizeFieldType(field);
        const currentValue = values[field.key];

        if (kind === "checkbox") {
          const checked = Boolean(currentValue);
          return (
            <div
              key={field.key}
              className="flex items-start justify-between gap-4 py-2 border-t border-[var(--border-subtle)] first:border-t-0"
            >
              <div className="min-w-0">
                <label
                  htmlFor={`field-${field.key}`}
                  className="text-[13px] font-medium text-[var(--text-primary)] cursor-pointer"
                >
                  {field.label}
                </label>
                {field.description && (
                  <p className="text-[12px] text-[var(--text-secondary)] mt-0.5">
                    {field.description}
                  </p>
                )}
              </div>

              <button
                id={`field-${field.key}`}
                type="button"
                role="switch"
                aria-checked={checked}
                onClick={() => setFieldValue(field.key, !checked)}
                className={[
                  "w-9 h-5 rounded-[4px] border shrink-0 relative transition-colors duration-100 cursor-pointer mt-0.5",
                  checked
                    ? "bg-[var(--accent)] border-[var(--accent)]"
                    : "bg-[var(--bg-subtle)] border-[var(--border-strong)]",
                ].join(" ")}
              >
                <span
                  className={[
                    "absolute top-0.5 w-3.5 h-3.5 rounded-[2px] bg-white transition-all duration-100",
                    checked ? "left-[18px]" : "left-0.5",
                  ].join(" ")}
                />
              </button>
            </div>
          );
        }

        return (
          <div key={field.key} className="flex flex-col gap-1.5">
            <div className="flex items-baseline justify-between gap-2">
              <label
                htmlFor={`field-${field.key}`}
                className="text-[13px] font-medium text-[var(--text-primary)]"
              >
                {field.label}
                {field.required && (
                  <span className="text-[var(--status-danger)] ml-1">*</span>
                )}
              </label>
              {kind === "number" &&
                (field.min !== undefined || field.max !== undefined) && (
                  <span className="text-[11px] font-mono-tabular text-[var(--text-muted)]">
                    {field.min ?? "-"} .. {field.max ?? "-"}
                  </span>
                )}
              {kind === "files" && Array.isArray(currentValue) && (
                <span className="text-[11px] font-mono-tabular text-[var(--text-muted)]">
                  已选 {currentValue.length} 个
                </span>
              )}
            </div>

            {kind === "text" && (
              <input
                id={`field-${field.key}`}
                type="text"
                value={String(currentValue ?? "")}
                placeholder={field.placeholder}
                onChange={(e) => setFieldValue(field.key, e.target.value)}
                className={inputBaseClass}
              />
            )}

            {kind === "number" && (
              <input
                id={`field-${field.key}`}
                type="number"
                value={currentValue === "" ? "" : String(currentValue ?? 0)}
                min={field.min}
                max={field.max}
                step={field.step}
                onChange={(e) =>
                  setFieldValue(
                    field.key,
                    e.target.value === "" ? "" : Number(e.target.value),
                  )
                }
                className={`${inputBaseClass} font-mono-tabular`}
              />
            )}

            {kind === "select" && (
              <select
                id={`field-${field.key}`}
                value={String(currentValue ?? "")}
                onChange={(e) => setFieldValue(field.key, e.target.value)}
                className={`${inputBaseClass} cursor-pointer`}
              >
                {(field.options ?? []).map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            )}

            {(kind === "file" || kind === "directory") && (
              <div className="flex items-center gap-2">
                <input
                  id={`field-${field.key}`}
                  type="text"
                  value={String(currentValue ?? "")}
                  placeholder={
                    field.placeholder ??
                    (kind === "directory" ? "未选择目录" : "未选择文件")
                  }
                  onChange={(e) => setFieldValue(field.key, e.target.value)}
                  className={`${inputBaseClass} font-mono-tabular`}
                />
                <Button
                  variant="secondary"
                  size="md"
                  onClick={() => void handlePickSinglePath(field, kind)}
                >
                  {kind === "directory" ? (
                    <FolderOpen size={14} strokeWidth={1.5} />
                  ) : (
                    <FilePlus2 size={14} strokeWidth={1.5} />
                  )}
                  选择
                </Button>
              </div>
            )}

            {kind === "files" && (
              <div
                ref={(el) => {
                  dropzoneRefs.current[field.key] = el;
                }}
                className={[
                  "rounded-[6px] border border-dashed p-3 flex flex-col gap-2.5 transition-colors duration-100",
                  dragHoverKey === field.key
                    ? "border-[var(--accent)] bg-[var(--bg-subtle)]"
                    : "border-[var(--border-strong)] bg-[var(--bg-surface)]",
                ].join(" ")}
              >
                <div className="flex items-center justify-between gap-3">
                  <span className="inline-flex items-center gap-1.5 text-[12px] text-[var(--text-secondary)]">
                    <Upload size={14} strokeWidth={1.5} />
                    将文件拖入此区域，或点击选择多个文件
                    {field.accept?.length ? (
                      <span className="font-mono-tabular text-[11px] text-[var(--text-muted)]">
                        ({field.accept.join(", ")})
                      </span>
                    ) : null}
                  </span>
                  <div className="flex items-center gap-1.5 shrink-0">
                    {Array.isArray(currentValue) && currentValue.length > 0 && (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => setFieldValue(field.key, [])}
                      >
                        清空
                      </Button>
                    )}
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => void handlePickMultipleFiles(field)}
                    >
                      <FilePlus2 size={13} strokeWidth={1.5} />
                      添加文件
                    </Button>
                  </div>
                </div>

                {Array.isArray(currentValue) && currentValue.length > 0 && (
                  <ul className="flex flex-col gap-1 pt-2 border-t border-[var(--border-subtle)] max-h-[140px] overflow-y-auto">
                    {currentValue.map((filePath, idx) => (
                      <li
                        key={filePath}
                        className="flex items-center justify-between gap-2 px-2 py-1 rounded-[4px] bg-[var(--bg-subtle)] text-[11px] font-mono-tabular text-[var(--text-primary)]"
                      >
                        <span className="truncate">{filePath}</span>
                        <button
                          type="button"
                          onClick={() => handleRemoveFile(field.key, idx)}
                          aria-label={`移除 ${filePath}`}
                          className="text-[var(--text-muted)] hover:text-[var(--status-danger)] shrink-0 cursor-pointer"
                        >
                          <X size={13} strokeWidth={1.5} />
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}

            {field.description && (
              <p className="text-[12px] text-[var(--text-secondary)]">
                {field.description}
              </p>
            )}
          </div>
        );
      })}

      {validationError && (
        <div
          role="alert"
          className="px-3 py-2 rounded-[4px] border border-[var(--status-danger)] bg-[var(--bg-subtle)] text-[12px] text-[var(--status-danger)]"
        >
          {validationError}
        </div>
      )}

      <div className="pt-2 border-t border-[var(--border-subtle)] flex items-center justify-end gap-2">
        <Button type="submit" variant="primary" disabled={submitting}>
          <Play size={14} strokeWidth={1.5} />
          {submitting ? "正在入队..." : submitLabel}
        </Button>
      </div>
    </form>
  );
};
