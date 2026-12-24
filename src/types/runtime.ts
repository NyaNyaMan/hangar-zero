export type RuntimeSource = "managed" | "manual" | "system_path" | "missing";

export interface RuntimeStatus {
  id: string;
  name: string;
  binary: string;
  description: string;
  expected_path: string;
  installed: boolean;
  source: RuntimeSource;
  version: string | null;
  optional: boolean;
  supports_self_update: boolean;
}
