export type NetworkScope = "offline" | "cn" | "global";

export type FieldType =
  | "text"
  | "number"
  | "select"
  | "checkbox"
  | "boolean"
  | "file"
  | "files"
  | "directory"
  | "path";

export type PathMode = "file" | "directory";

export interface SelectOption {
  label: string;
  value: string;
}

export interface UiSchemaField {
  key: string;
  label: string;
  type: FieldType;
  description?: string;
  placeholder?: string;
  default?: string | number | boolean | string[];
  required?: boolean;
  min?: number;
  max?: number;
  step?: number;
  options?: SelectOption[];
  mode?: PathMode;
  accept?: string[];
}

export interface ModuleManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  category: string;
  network_scope: NetworkScope;
  builtin: boolean;
  requires_runtimes: string[];
  ui_schema: UiSchemaField[];
  install_dir?: string | null;
}
