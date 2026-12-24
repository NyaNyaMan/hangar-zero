use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::paths::AppPaths;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSource {
    Managed,
    Manual,
    SystemPath,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub id: String,
    pub name: String,
    pub binary: String,
    pub description: String,
    pub expected_path: String,
    pub installed: bool,
    pub source: RuntimeSource,
    pub version: Option<String>,
    pub optional: bool,
    pub supports_self_update: bool,
}

pub struct RuntimeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub extra_binaries: &'static [&'static str],
    pub description: &'static str,
    pub version_arg: &'static str,
    pub optional: bool,
    pub supports_self_update: bool,
}

pub const SHARED_RUNTIMES: &[RuntimeSpec] = &[
    RuntimeSpec {
        id: "ffmpeg",
        name: "FFmpeg",
        binary: "ffmpeg.exe",
        extra_binaries: &["ffprobe.exe"],
        description: "音视频编解码、转封装与高质量 GIF 调色板合成核心",
        version_arg: "-version",
        optional: false,
        supports_self_update: false,
    },
    RuntimeSpec {
        id: "yt-dlp",
        name: "yt-dlp",
        binary: "yt-dlp.exe",
        extra_binaries: &[],
        description: "在线视频与媒体元数据探测及下载核心",
        version_arg: "--version",
        optional: false,
        supports_self_update: false,
    },
    RuntimeSpec {
        id: "deno",
        name: "Deno",
        binary: "deno.exe",
        extra_binaries: &[],
        description: "可选增强：仅在需要解决海外平台复杂 JS 校验时按需安装",
        version_arg: "--version",
        optional: true,
        supports_self_update: false,
    },
];

pub fn find_runtime_spec(id: &str) -> Option<&'static RuntimeSpec> {
    SHARED_RUNTIMES.iter().find(|s| s.id == id)
}

fn apply_std_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn find_in_system_path(binary: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Read-only reuse of pre-existing WinGet / WindowsApps binaries if present.
    #[cfg(windows)]
    if let Some(local_app_data) = dirs::data_local_dir() {
        for sub in [
            local_app_data.join("Microsoft").join("WinGet").join("Links"),
            local_app_data.join("Microsoft").join("WindowsApps"),
        ] {
            let candidate = sub.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn probe_version(binary_path: &Path, version_arg: &str) -> Option<String> {
    let mut cmd = Command::new(binary_path);
    cmd.arg(version_arg);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());
    apply_std_no_window(&mut cmd);

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first_line = text.lines().next()?.trim();
    if first_line.is_empty() {
        return None;
    }
    let truncated = if first_line.len() > 80 {
        format!("{}...", &first_line[..80])
    } else {
        first_line.to_string()
    };
    Some(truncated)
}

/// Resolves a shared runtime binary with strict portable-first priority:
/// 1. Host-managed private directory (`%LOCALAPPDATA%\HangarZero\runtimes\<id>\<binary>`)
/// 2. User-configured manual executable path
/// 3. Pre-existing executable on system `PATH`
pub fn resolve_runtime_location(
    paths: &AppPaths,
    manual_paths: &HashMap<String, String>,
    spec: &RuntimeSpec,
) -> (RuntimeSource, PathBuf) {
    // Priority 1: Host-managed private portable directory.
    let canonical = paths.runtimes_dir.join(spec.id).join(spec.binary);
    if canonical.is_file() {
        return (RuntimeSource::Managed, canonical);
    }
    let flat_fallback = paths.runtimes_dir.join(spec.binary);
    if flat_fallback.is_file() {
        return (RuntimeSource::Managed, flat_fallback);
    }

    // Priority 2a: Manual path override configured in Settings.
    if let Some(manual) = manual_paths.get(spec.id) {
        let trimmed = manual.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return (RuntimeSource::Manual, p);
            }
        }
    }

    // Priority 2b: System PATH reuse (avoids redundant download).
    if let Some(found) = find_in_system_path(spec.binary) {
        return (RuntimeSource::SystemPath, found);
    }

    (RuntimeSource::Missing, canonical)
}

pub fn inspect_runtimes(
    paths: &AppPaths,
    manual_paths: &HashMap<String, String>,
) -> Vec<RuntimeStatus> {
    SHARED_RUNTIMES
        .iter()
        .map(|spec| {
            let (source, resolved_path) = resolve_runtime_location(paths, manual_paths, spec);
            let installed = source != RuntimeSource::Missing;
            let version = if installed {
                probe_version(&resolved_path, spec.version_arg)
            } else {
                None
            };

            RuntimeStatus {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                binary: spec.binary.to_string(),
                description: spec.description.to_string(),
                expected_path: resolved_path.to_string_lossy().to_string(),
                installed,
                source,
                version,
                optional: spec.optional,
                supports_self_update: spec.supports_self_update,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn runtime_resolution_prefers_managed_then_manual() {
        let root = std::env::temp_dir().join(format!("hz-rt-test-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::from_root(root.clone());
        paths.ensure_dirs().expect("dirs");

        let spec = find_runtime_spec("ffmpeg").expect("ffmpeg spec");
        let manual = root.join("custom-ffmpeg.exe");
        fs::write(&manual, b"manual").expect("write manual");

        let mut overrides = HashMap::new();
        overrides.insert("ffmpeg".to_string(), manual.to_string_lossy().to_string());

        // When managed copy is missing, manual override wins.
        let (src, resolved) = resolve_runtime_location(&paths, &overrides, spec);
        assert_eq!(src, RuntimeSource::Manual);
        assert_eq!(resolved, manual);

        // Once managed copy exists under runtimes/<id>/<binary>, it takes priority 1.
        let managed = paths.runtimes_dir.join("ffmpeg").join("ffmpeg.exe");
        fs::create_dir_all(managed.parent().expect("parent")).expect("mkdir");
        fs::write(&managed, b"managed").expect("write managed");

        let (src, resolved) = resolve_runtime_location(&paths, &overrides, spec);
        assert_eq!(src, RuntimeSource::Managed);
        assert_eq!(resolved, managed);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn exposes_three_decoupled_runtimes_with_optional_deno() {
        let ids: Vec<_> = SHARED_RUNTIMES.iter().map(|r| r.id).collect();
        assert_eq!(ids, vec!["ffmpeg", "yt-dlp", "deno"]);
        assert!(find_runtime_spec("deno").expect("deno").optional);
        assert!(!find_runtime_spec("ffmpeg").expect("ffmpeg").optional);
        assert!(!find_runtime_spec("yt-dlp").expect("yt-dlp").optional);
    }
}
