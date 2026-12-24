use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
#[cfg(any(debug_assertions, test))]
use flate2::write::GzEncoder;
#[cfg(any(debug_assertions, test))]
use flate2::Compression;
use serde::{Deserialize, Serialize};
#[cfg(any(debug_assertions, test))]
use serde_json::json;
use tar::{Archive, EntryType};
#[cfg(any(debug_assertions, test))]
use tar::{Builder, Header};
use zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeArchiveType {
    Exe,
    Zip,
    Tgz,
}

pub fn detect_runtime_archive_type(path: &Path) -> AppResult<RuntimeArchiveType> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    let n = file.read(&mut magic)?;

    if n >= 2 && magic[0] == 0x4D && magic[1] == 0x5A {
        return Ok(RuntimeArchiveType::Exe);
    }
    if n >= 2 && magic[0] == 0x1F && magic[1] == 0x8B {
        return Ok(RuntimeArchiveType::Tgz);
    }
    if n >= 4 && magic[0] == 0x50 && magic[1] == 0x4B {
        return Ok(RuntimeArchiveType::Zip);
    }

    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower.ends_with(".exe") {
        return Ok(RuntimeArchiveType::Exe);
    }
    if lower.ends_with(".tgz") || lower.ends_with(".tar.gz") {
        return Ok(RuntimeArchiveType::Tgz);
    }
    if lower.ends_with(".zip") {
        return Ok(RuntimeArchiveType::Zip);
    }

    Err(AppError::Archive(
        "不支持的运行时包格式，仅支持 .exe、.zip 或 .tgz".to_string(),
    ))
}

fn atomic_replace_file(src_tmp: &Path, dst: &Path) -> AppResult<()> {
    match fs::rename(src_tmp, dst) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            if dst.exists() {
                let _ = fs::remove_file(dst);
                if fs::rename(src_tmp, dst).is_ok() {
                    return Ok(());
                }
                let copy_res = fs::copy(src_tmp, dst);
                let _ = fs::remove_file(src_tmp);
                copy_res?;
                Ok(())
            } else {
                let _ = fs::remove_file(src_tmp);
                Err(AppError::Io(first_err))
            }
        }
    }
}

fn normalize_archive_str(raw: &str) -> String {
    raw.replace('\\', "/")
}

fn format_exe_list(exes: &[String]) -> String {
    if exes.is_empty() {
        return "无".to_string();
    }
    const LIMIT: usize = 15;
    if exes.len() <= LIMIT {
        exes.join(", ")
    } else {
        format!("{} ...（共 {} 个）", exes[..LIMIT].join(", "), exes.len())
    }
}

/// Installs a portable runtime artifact (single `.exe`, `.zip`, or `.tgz`) into
/// `%LOCALAPPDATA%\HangarZero\runtimes\<runtime_id>\`, extracting the primary binary
/// (and any optional `extra_binaries`, such as `ffprobe.exe`) atomically.
pub fn install_runtime_artifact(
    artifact_path: &Path,
    runtime_id: &str,
    primary_binary: &str,
    archive_type: Option<RuntimeArchiveType>,
    binary_path_hint: Option<&str>,
    extra_binaries: &[String],
    runtimes_dir: &Path,
) -> AppResult<Vec<PathBuf>> {
    install_runtime_artifact_with_log(
        artifact_path,
        runtime_id,
        primary_binary,
        archive_type,
        binary_path_hint,
        extra_binaries,
        runtimes_dir,
        |_| {},
    )
}

#[allow(clippy::too_many_arguments)]
pub fn install_runtime_artifact_with_log<F>(
    artifact_path: &Path,
    runtime_id: &str,
    primary_binary: &str,
    archive_type: Option<RuntimeArchiveType>,
    binary_path_hint: Option<&str>,
    extra_binaries: &[String],
    runtimes_dir: &Path,
    on_log: F,
) -> AppResult<Vec<PathBuf>>
where
    F: Fn(String),
{
    let resolved_type = match archive_type {
        Some(t) => t,
        None => detect_runtime_archive_type(artifact_path)?,
    };

    let artifact_size = fs::metadata(artifact_path).map(|m| m.len()).unwrap_or(0);
    let target_dir = runtimes_dir.join(runtime_id);
    fs::create_dir_all(&target_dir)?;

    let primary_lower = primary_binary.to_ascii_lowercase();
    let hint_lower = binary_path_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            normalize_archive_str(s)
                .trim_start_matches("./")
                .to_ascii_lowercase()
        });
    let extra_lookup: HashMap<String, String> = extra_binaries
        .iter()
        .map(|e| (e.to_ascii_lowercase(), e.clone()))
        .collect();

    let mut installed_paths: Vec<PathBuf> = Vec::new();

    match resolved_type {
        RuntimeArchiveType::Exe => {
            on_log(format!(
                "安装单文件运行时 exe: {} ({artifact_size} 字节) -> {}",
                artifact_path.display(),
                target_dir.join(primary_binary).display()
            ));
            let tmp_path = target_dir.join(format!("{primary_binary}.{}.tmp", uuid::Uuid::new_v4()));
            let copied = fs::copy(artifact_path, &tmp_path)?;
            let final_path = target_dir.join(primary_binary);
            atomic_replace_file(&tmp_path, &final_path)?;
            on_log(format!(
                "已写入主程序: {} ({copied} 字节)",
                final_path.display()
            ));
            installed_paths.push(final_path);
        }
        RuntimeArchiveType::Zip => {
            let file = File::open(artifact_path)?;
            let mut archive = ZipArchive::new(file)
                .map_err(|e| AppError::Archive(format!("打开运行时 .zip 失败: {e}")))?;
            let entry_count = archive.len();
            on_log(format!(
                "开始解压 zip: {} ({artifact_size} 字节，共 {entry_count} 个条目)，期望主程序: {primary_binary}（提示路径: {}）",
                artifact_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| artifact_path.display().to_string()),
                binary_path_hint.unwrap_or("无")
            ));

            let mut exact_primary: Option<(usize, String)> = None;
            let mut fallback_primary: Option<(usize, String)> = None;
            let mut extra_matches: HashMap<String, (usize, String, String)> = HashMap::new();
            let mut discovered_exes: Vec<String> = Vec::new();

            // Pass 1: validate every entry path safely, prefer exact `binary_path` hint over filename fallback.
            for i in 0..entry_count {
                let entry = archive
                    .by_index(i)
                    .map_err(|e| AppError::Archive(format!("读取运行时 .zip 条目 #{i} 失败: {e}")))?;
                let raw_name = entry.name().to_string();
                if entry.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\') {
                    continue;
                }

                let rel_path = match sanitize_relative_path(Path::new(&raw_name), false) {
                    Ok(Some(p)) => p,
                    Ok(None) => continue,
                    Err(err) => {
                        on_log(format!("拒绝不安全 zip 条目 '{raw_name}': {err}"));
                        return Err(err);
                    }
                };

                let norm_rel = normalize_archive_str(&rel_path.to_string_lossy());
                let rel_lower = norm_rel.trim_start_matches("./").to_ascii_lowercase();
                let file_lower = rel_path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();

                if file_lower.ends_with(".exe") {
                    discovered_exes.push(norm_rel.clone());
                }

                if let Some(ref hint) = hint_lower {
                    if rel_lower == *hint && exact_primary.is_none() {
                        exact_primary = Some((i, raw_name.clone()));
                        continue;
                    }
                }
                if file_lower == primary_lower && fallback_primary.is_none() {
                    fallback_primary = Some((i, raw_name.clone()));
                    continue;
                }
                if let Some(canonical_extra) = extra_lookup.get(&file_lower) {
                    extra_matches
                        .entry(file_lower)
                        .or_insert_with(|| (i, raw_name.clone(), canonical_extra.clone()));
                }
            }

            let chosen_primary = match (exact_primary, fallback_primary) {
                (Some((idx, raw)), _) => Some((idx, raw, "精确路径")),
                (None, Some((idx, raw))) => Some((idx, raw, "文件名兜底")),
                (None, None) => None,
            };

            let Some((primary_idx, primary_raw, primary_mode)) = chosen_primary else {
                let msg = format!(
                    "未找到目标路径: hint={}, primary={primary_binary}; 压缩包内 .exe 条目: [{}]",
                    binary_path_hint.unwrap_or("无"),
                    format_exe_list(&discovered_exes)
                );
                on_log(msg.clone());
                return Err(AppError::Archive(msg));
            };

            // Pass 2: extract selected primary binary and extras atomically.
            let mut extract_plan: Vec<(usize, String, String, &'static str)> = vec![(
                primary_idx,
                primary_raw,
                primary_binary.to_string(),
                primary_mode,
            )];
            let mut extra_vec: Vec<_> = extra_matches.into_values().collect();
            extra_vec.sort_by_key(|(idx, _, _)| *idx);
            for (idx, raw, canonical_name) in extra_vec {
                extract_plan.push((idx, raw, canonical_name, "附加文件"));
            }

            for (idx, raw_name, out_name, mode_label) in extract_plan {
                let mut entry = archive
                    .by_index(idx)
                    .map_err(|e| AppError::Archive(format!("读取运行时 .zip 条目 '{raw_name}' 失败: {e}")))?;
                let tmp_path = target_dir.join(format!("{out_name}.{}.tmp", uuid::Uuid::new_v4()));
                let written = {
                    let mut out = File::create(&tmp_path)?;
                    io::copy(&mut entry, &mut out)?
                };
                let final_path = target_dir.join(&out_name);
                atomic_replace_file(&tmp_path, &final_path)?;
                on_log(format!(
                    "匹配到目标文件 [{mode_label}]: {raw_name} -> {} ({written} 字节)",
                    final_path.display()
                ));
                installed_paths.push(final_path);
            }
        }
        RuntimeArchiveType::Tgz => {
            on_log(format!(
                "开始解压 tgz: {} ({artifact_size} 字节)，期望主程序: {primary_binary}（提示路径: {}）",
                artifact_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| artifact_path.display().to_string()),
                binary_path_hint.unwrap_or("无")
            ));

            let file = File::open(artifact_path)?;
            let decoder = GzDecoder::new(file);
            let mut archive = Archive::new(decoder);
            let entries = archive
                .entries()
                .map_err(|e| AppError::Archive(format!("读取运行时 .tgz 条目失败: {e}")))?;

            let mut matched_exact_primary = false;
            let mut primary_final: Option<PathBuf> = None;
            let mut installed_extras: HashMap<String, PathBuf> = HashMap::new();
            let mut discovered_exes: Vec<String> = Vec::new();

            for entry_res in entries {
                let mut entry = entry_res
                    .map_err(|e| AppError::Archive(format!("解析运行时 .tgz 条目失败: {e}")))?;
                if entry.header().entry_type() != EntryType::Regular {
                    continue;
                }
                let raw_path = entry
                    .path()
                    .map_err(|e| AppError::Archive(format!("读取归档路径失败: {e}")))?
                    .into_owned();
                let raw_display = raw_path.to_string_lossy().into_owned();
                let rel_path = match sanitize_relative_path(&raw_path, false) {
                    Ok(Some(p)) => p,
                    Ok(None) => continue,
                    Err(err) => {
                        on_log(format!("拒绝不安全 tgz 条目 '{raw_display}': {err}"));
                        return Err(err);
                    }
                };
                let norm_rel = normalize_archive_str(&rel_path.to_string_lossy());
                let rel_lower = norm_rel.trim_start_matches("./").to_ascii_lowercase();
                let file_lower = rel_path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();

                if file_lower.ends_with(".exe") {
                    discovered_exes.push(norm_rel.clone());
                }

                let is_exact_primary = hint_lower.as_ref().is_some_and(|h| rel_lower == *h);
                let is_fallback_primary = !matched_exact_primary
                    && primary_final.is_none()
                    && file_lower == primary_lower;

                let target_out: Option<(String, &'static str, bool)> = if is_exact_primary {
                    Some((primary_binary.to_string(), "精确路径", true))
                } else if is_fallback_primary {
                    Some((primary_binary.to_string(), "文件名兜底", false))
                } else if let Some(canonical_extra) = extra_lookup.get(&file_lower) {
                    if !installed_extras.contains_key(&file_lower) {
                        Some((canonical_extra.clone(), "附加文件", false))
                    } else {
                        None
                    }
                } else {
                    None
                };

                let Some((out_name, mode_label, is_exact)) = target_out else {
                    continue;
                };

                let tmp_path = target_dir.join(format!("{out_name}.{}.tmp", uuid::Uuid::new_v4()));
                let written = {
                    let mut out = File::create(&tmp_path)?;
                    io::copy(&mut entry, &mut out)?
                };
                let final_path = target_dir.join(&out_name);
                atomic_replace_file(&tmp_path, &final_path)?;
                on_log(format!(
                    "匹配到目标文件 [{mode_label}]: {raw_display} -> {} ({written} 字节)",
                    final_path.display()
                ));

                if out_name.eq_ignore_ascii_case(primary_binary) {
                    primary_final = Some(final_path);
                    if is_exact {
                        matched_exact_primary = true;
                    }
                } else {
                    installed_extras.insert(file_lower, final_path);
                }
            }

            let Some(p_path) = primary_final else {
                let msg = format!(
                    "未找到目标路径: hint={}, primary={primary_binary}; 压缩包内 .exe 条目: [{}]",
                    binary_path_hint.unwrap_or("无"),
                    format_exe_list(&discovered_exes)
                );
                on_log(msg.clone());
                return Err(AppError::Archive(msg));
            };

            installed_paths.push(p_path);
            for (_k, ep) in installed_extras {
                installed_paths.push(ep);
            }
        }
    }

    Ok(installed_paths)
}

#[cfg(any(debug_assertions, test))]
use crate::downloader::compute_file_sha256;
use crate::error::{AppError, AppResult};
use crate::module::{validate_manifest, ModuleManifest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Tgz,
    Zip,
}

pub fn detect_archive_format(path: &Path) -> AppResult<ArchiveFormat> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 4];
    let n = file.read(&mut magic)?;

    if n >= 2 && magic[0] == 0x1F && magic[1] == 0x8B {
        return Ok(ArchiveFormat::Tgz);
    }
    if n >= 4 && magic[0] == 0x50 && magic[1] == 0x4B {
        return Ok(ArchiveFormat::Zip);
    }

    let lower = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if lower.ends_with(".tgz") || lower.ends_with(".tar.gz") {
        return Ok(ArchiveFormat::Tgz);
    }
    if lower.ends_with(".zip") {
        return Ok(ArchiveFormat::Zip);
    }

    Err(AppError::Archive("不支持的模块包格式，仅支持 .tgz 或 .zip".to_string()))
}

fn sanitize_relative_path(raw: &Path, strip_npm_package: bool) -> AppResult<Option<PathBuf>> {
    let raw_str = raw.to_string_lossy();
    if raw_str.contains('\0') {
        return Err(AppError::Archive(format!(
            "检测到不安全的归档路径（含空字符）: {raw_str}"
        )));
    }

    let normalized = normalize_archive_str(&raw_str);
    if normalized.starts_with('/') {
        return Err(AppError::Archive(format!(
            "检测到不安全的归档路径（禁止绝对路径/路径穿越）: {raw_str}"
        )));
    }

    let mut parts: Vec<String> = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') {
            return Err(AppError::Archive(format!(
                "检测到不安全的归档路径（禁止路径穿越）: {raw_str}"
            )));
        }
        parts.push(seg.to_string());
    }

    if strip_npm_package && parts.first().is_some_and(|p| p == "package") {
        parts.remove(0);
    }

    if parts.is_empty() {
        return Ok(None);
    }

    let mut clean = PathBuf::new();
    for p in parts {
        clean.push(p);
    }
    Ok(Some(clean))
}

fn extract_tgz(archive_path: &Path, dest_dir: &Path) -> AppResult<()> {
    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    let entries = archive
        .entries()
        .map_err(|e| AppError::Archive(format!("读取 .tgz 条目失败: {e}")))?;

    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| AppError::Archive(format!("解析 .tgz 条目失败: {e}")))?;
        let entry_type = entry.header().entry_type();

        // Strictly reject/skip symlinks, hardlinks, and device nodes.
        if !matches!(entry_type, EntryType::Regular | EntryType::Directory) {
            continue;
        }

        let raw_path = entry
            .path()
            .map_err(|e| AppError::Archive(format!("读取归档路径失败: {e}")))?
            .into_owned();

        let Some(rel_path) = sanitize_relative_path(&raw_path, true)? else {
            continue;
        };

        let target = dest_dir.join(&rel_path);
        if entry_type == EntryType::Directory {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
        }
    }

    Ok(())
}

fn extract_zip(archive_path: &Path, dest_dir: &Path) -> AppResult<()> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| AppError::Archive(format!("打开 .zip 归档失败: {e}")))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| AppError::Archive(format!("读取 .zip 条目失败: {e}")))?;

        let raw_name = entry.name().to_string();
        let raw_path = PathBuf::from(&raw_name);

        let Some(rel_path) = sanitize_relative_path(&raw_path, false)? else {
            continue;
        };

        let target = dest_dir.join(&rel_path);
        if entry.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\') {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
        }
    }

    promote_single_wrapper_dir(dest_dir)?;
    Ok(())
}

fn promote_single_wrapper_dir(dest_dir: &Path) -> AppResult<()> {
    if dest_dir.join("manifest.json").is_file() {
        return Ok(());
    }

    let entries: Vec<PathBuf> = fs::read_dir(dest_dir)?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();

    if entries.len() == 1 && entries[0].is_dir() {
        let wrapper = &entries[0];
        if wrapper.join("manifest.json").is_file() {
            for child_res in fs::read_dir(wrapper)? {
                let child = child_res?;
                let target = dest_dir.join(child.file_name());
                fs::rename(child.path(), target)?;
            }
            let _ = fs::remove_dir(wrapper);
        }
    }

    Ok(())
}

pub fn extract_and_install_module(
    archive_path: &Path,
    modules_dir: &Path,
    expected_id: Option<&str>,
) -> AppResult<ModuleManifest> {
    fs::create_dir_all(modules_dir)?;
    let format = detect_archive_format(archive_path)?;

    let staging_dir = modules_dir.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&staging_dir)?;

    let extract_res = match format {
        ArchiveFormat::Tgz => extract_tgz(archive_path, &staging_dir),
        ArchiveFormat::Zip => extract_zip(archive_path, &staging_dir),
    };

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let manifest_path = staging_dir.join("manifest.json");
    if !manifest_path.is_file() {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(AppError::Archive(
            "模块包根目录未找到 manifest.json（如为 npm .tgz 请确认包内包含 package/manifest.json）"
                .to_string(),
        ));
    }

    let manifest_raw = match fs::read_to_string(&manifest_path) {
        Ok(s) => s,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(AppError::Io(err));
        }
    };

    let mut manifest: ModuleManifest = match serde_json::from_str(&manifest_raw) {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(AppError::Archive(format!("manifest.json 解析失败: {err}")));
        }
    };

    if let Err(err) = validate_manifest(&manifest) {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    if let Some(expected) = expected_id {
        if manifest.id != expected {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(AppError::Archive(format!(
                "模块 ID 不匹配（索引期望 {expected}，包内 manifest 为 {}）",
                manifest.id
            )));
        }
    }

    let target_dir = modules_dir.join(&manifest.id);
    let backup_dir = if target_dir.exists() {
        let backup = modules_dir.join(format!(".backup-{}", uuid::Uuid::new_v4()));
        if let Err(err) = fs::rename(&target_dir, &backup) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(AppError::Archive(format!("替换旧版本模块失败: {err}")));
        }
        Some(backup)
    } else {
        None
    };

    if let Err(err) = fs::rename(&staging_dir, &target_dir) {
        if let Some(backup) = backup_dir {
            let _ = fs::rename(&backup, &target_dir);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(AppError::Archive(format!("写入目标模块目录失败: {err}")));
    }

    if let Some(backup) = backup_dir {
        let _ = fs::remove_dir_all(&backup);
    }

    manifest.builtin = false;
    manifest.install_dir = Some(target_dir.to_string_lossy().to_string());
    Ok(manifest)
}

#[cfg(any(debug_assertions, test))]
fn append_bytes(builder: &mut Builder<GzEncoder<File>>, path: &str, data: &[u8]) -> AppResult<()> {
    let mut header = Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, path, data)
        .map_err(|e| AppError::Archive(format!("写入模拟 .tgz 失败: {e}")))?;
    Ok(())
}

/// Generates a deterministic npm-layout `.tgz` fixture (`package/manifest.json` +
/// `package/worker.cmd`) exercising all 7 `ui_schema` controls and UTF-8 JSON-Lines output.
#[cfg(any(debug_assertions, test))]
pub fn create_demo_tgz(dest_path: &Path) -> AppResult<(String, u64)> {
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let manifest = json!({
        "id": "demo-tgz-echo",
        "name": "模拟 .tgz 验证模块",
        "version": "0.1.0",
        "description": "通过 npm .tgz 打包（含顶层 package/ 目录），演示完整 7 种 ui_schema 控件、参数透传与零重复实时日志。",
        "category": "diagnostic",
        "network_scope": "offline",
        "requires_runtimes": [],
        "entry": {
            "win-x64": {
                "command": "worker.cmd",
                "args": []
            }
        },
        "ui_schema": [
            {
                "key": "title",
                "label": "任务名称",
                "type": "text",
                "placeholder": "输入任意标题",
                "default": "TGZ 全链路验证",
                "required": true
            },
            {
                "key": "steps",
                "label": "模拟步数",
                "type": "number",
                "default": 8,
                "min": 2,
                "max": 40,
                "step": 1,
                "required": true
            },
            {
                "key": "preset",
                "label": "输出模式",
                "type": "select",
                "default": "standard",
                "options": [
                    { "label": "标准进度流", "value": "standard" },
                    { "label": "含 stderr 与纯文本日志", "value": "verbose" }
                ],
                "required": true
            },
            {
                "key": "echo_params",
                "label": "回显提交参数与环境",
                "type": "checkbox",
                "description": "在日志中打印从 HANGAR_PARAMS_FILE 读取的 JSON 内容",
                "default": true
            },
            {
                "key": "single_file",
                "label": "单个输入文件（可选）",
                "type": "file",
                "placeholder": "未选择文件",
                "required": false
            },
            {
                "key": "batch_files",
                "label": "批量文件列表（支持原生拖拽）",
                "type": "files",
                "description": "可直接从资源管理器拖入多个文件验证绝对路径获取",
                "required": false
            },
            {
                "key": "output_dir",
                "label": "输出目录（可选）",
                "type": "directory",
                "placeholder": "未选择目录",
                "required": false
            }
        ]
    });

    let worker_cmd = concat!(
        "@echo off\r\n",
        "chcp 65001 >nul\r\n",
        "powershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0worker.ps1\"\r\n",
        "exit /b %ERRORLEVEL%\r\n"
    );

    let worker_ps1 = concat!(
        "$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\r\n",
        "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\r\n",
        "$ErrorActionPreference = 'Stop'\r\n",
        "$paramsFile = $env:HANGAR_PARAMS_FILE\r\n",
        "$params = @{}\r\n",
        "if ($paramsFile -and (Test-Path -LiteralPath $paramsFile)) {\r\n",
        "  $raw = [System.IO.File]::ReadAllText($paramsFile, [System.Text.Encoding]::UTF8)\r\n",
        "  $params = $raw | ConvertFrom-Json\r\n",
        "}\r\n",
        "$title = if ($params.title) { [string]$params.title } else { 'demo-tgz-echo' }\r\n",
        "$steps = if ($params.steps) { [int]$params.steps } else { 8 }\r\n",
        "$preset = if ($params.preset) { [string]$params.preset } else { 'standard' }\r\n",
        "$echoParams = if ($null -ne $params.echo_params) { [bool]$params.echo_params } else { $true }\r\n",
        "function Emit-Json($obj) { [Console]::Out.WriteLine(($obj | ConvertTo-Json -Compress -Depth 6)); [Console]::Out.Flush() }\r\n",
        "Emit-Json @{ type = 'log'; level = 'info'; message = \"demo-tgz-echo started (title=$title, steps=$steps, preset=$preset)\" }\r\n",
        "if ($echoParams) {\r\n",
        "  $fileCount = if ($params.batch_files) { @($params.batch_files).Count } else { 0 }\r\n",
        "  Emit-Json @{ type = 'log'; level = 'info'; message = \"params snapshot: single_file='$($params.single_file)', batch_files=$fileCount, output_dir='$($params.output_dir)'\" }\r\n",
        "  Emit-Json @{ type = 'log'; level = 'info'; message = \"module_dir=$($env:HANGAR_MODULE_DIR)\" }\r\n",
        "}\r\n",
        "for ($i = 1; $i -le $steps; $i++) {\r\n",
        "  Start-Sleep -Milliseconds 120\r\n",
        "  $pct = [Math]::Round(($i / $steps) * 100.0, 1)\r\n",
        "  Emit-Json @{ type = 'progress'; percent = $pct; stage = 'processing'; message = \"处理步骤 $i/$steps\" }\r\n",
        "  if ($preset -eq 'verbose') {\r\n",
        "    if ($i % 2 -eq 0) { [Console]::Out.WriteLine(\"[plain-stdout] echo chunk #$i\"); [Console]::Out.Flush() }\r\n",
        "    if ($i % 3 -eq 0) { [Console]::Error.WriteLine(\"[stderr-info] heartbeat $pct%\"); [Console]::Error.Flush() }\r\n",
        "  }\r\n",
        "}\r\n",
        "$outDir = if ($params.output_dir) { [string]$params.output_dir } else { $null }\r\n",
        "Emit-Json @{ type = 'result'; success = $true; summary = \"已完成 $steps 步 .tgz 模块模拟执行\"; output_path = $outDir }\r\n",
        "exit 0\r\n"
    );

    let file = File::create(dest_path)?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = Builder::new(encoder);

    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    append_bytes(&mut builder, "package/manifest.json", &manifest_bytes)?;
    append_bytes(&mut builder, "package/worker.cmd", worker_cmd.as_bytes())?;
    append_bytes(&mut builder, "package/worker.ps1", worker_ps1.as_bytes())?;

    let encoder = builder
        .into_inner()
        .map_err(|e| AppError::Archive(format!("完成 .tgz 打包失败: {e}")))?;
    encoder
        .finish()
        .map_err(|e| AppError::Archive(format!("写入 gzip 结尾失败: {e}")))?;

    let sha256 = compute_file_sha256(dest_path)?;
    let size = fs::metadata(dest_path)?.len();
    Ok((sha256, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn tgz_extraction_strips_npm_package_prefix() {
        let root = std::env::temp_dir().join(format!("hz-tgz-test-{}", uuid::Uuid::new_v4()));
        let tgz_path = root.join("demo-tgz-echo-0.1.0.tgz");
        let modules_dir = root.join("modules");

        let (sha, size) = create_demo_tgz(&tgz_path).expect("create_demo_tgz");
        assert_eq!(sha.len(), 64);
        assert!(size > 0);

        let installed =
            extract_and_install_module(&tgz_path, &modules_dir, Some("demo-tgz-echo"))
                .expect("extract tgz");

        assert_eq!(installed.id, "demo-tgz-echo");
        assert!(modules_dir.join("demo-tgz-echo").join("manifest.json").is_file());
        assert!(modules_dir.join("demo-tgz-echo").join("worker.cmd").is_file());
        assert!(!modules_dir.join("demo-tgz-echo").join("package").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_extraction_promotes_single_wrapper_dir() {
        let root = std::env::temp_dir().join(format!("hz-zip-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let zip_path = root.join("sample.zip");
        let modules_dir = root.join("modules");

        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("sample-0.1.0/manifest.json", opts).expect("start manifest");
            zip.write_all(
                br#"{"id":"sample-zip","name":"Sample Zip","version":"0.1.0","description":"d","category":"util","ui_schema":[]}"#,
            )
            .expect("write manifest");
            zip.finish().expect("finish zip");
        }

        let installed =
            extract_and_install_module(&zip_path, &modules_dir, Some("sample-zip"))
                .expect("extract zip");

        assert_eq!(installed.id, "sample-zip");
        assert!(modules_dir.join("sample-zip").join("manifest.json").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tgz_rejects_path_traversal_entries() {
        let root = std::env::temp_dir().join(format!("hz-zipslip-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let tgz_path = root.join("evil.tgz");
        let modules_dir = root.join("modules");

        {
            let file = File::create(&tgz_path).expect("create");
            let enc = GzEncoder::new(file, Compression::default());
            let mut builder = Builder::new(enc);
            let mut header = Header::new_gnu();
            let payload = b"evil";
            header.set_size(payload.len() as u64);
            header.set_mode(0o644);
            // Set traversal path safely via raw tar header bytes
            let path_bytes = b"package/../../evil.txt";
            let hdr_bytes = header.as_mut_bytes();
            hdr_bytes[..path_bytes.len()].copy_from_slice(path_bytes);
            header.set_cksum();
            builder.append(&header, &payload[..]).expect("append");
            let enc = builder.into_inner().expect("inner");
            enc.finish().expect("finish");
        }

        let err = extract_and_install_module(&tgz_path, &modules_dir, None)
            .expect_err("must reject traversal");
        assert!(err.to_string().contains("路径穿越"), "unexpected error: {err}");
        assert!(!root.join("evil.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore]
    fn write_demo_fixture_to_repo() {
        let dest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("fixtures")
            .join("demo-tgz-echo-0.1.0.tgz");
        let (sha, size) = create_demo_tgz(&dest).expect("write demo fixture");
        println!("FIXTURE={} SHA256={} SIZE={}", dest.display(), sha, size);
    }

    #[test]
    fn install_runtime_extracts_nested_zip_and_single_exe() {
        let root = std::env::temp_dir().join(format!("hz-rt-inst-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let runtimes_dir = root.join("runtimes");

        // 1. Nested zip extracting ffmpeg.exe + ffprobe.exe while ignoring README.txt
        let zip_path = root.join("ffmpeg-7.1.zip");
        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("ffmpeg-7.1-essentials_build/bin/ffmpeg.exe", opts).expect("s1");
            zip.write_all(b"MZ-ffmpeg").expect("w1");
            zip.start_file("ffmpeg-7.1-essentials_build/bin/ffprobe.exe", opts).expect("s2");
            zip.write_all(b"MZ-ffprobe").expect("w2");
            zip.start_file("ffmpeg-7.1-essentials_build/README.txt", opts).expect("s3");
            zip.write_all(b"readme").expect("w3");
            zip.finish().expect("finish");
        }

        let installed = install_runtime_artifact(
            &zip_path,
            "ffmpeg",
            "ffmpeg.exe",
            Some(RuntimeArchiveType::Zip),
            Some("ffmpeg-7.1-essentials_build/bin/ffmpeg.exe"),
            &["ffprobe.exe".to_string()],
            &runtimes_dir,
        )
        .expect("install zip runtime");
        assert_eq!(installed.len(), 2);
        assert!(runtimes_dir.join("ffmpeg").join("ffmpeg.exe").is_file());
        assert!(runtimes_dir.join("ffmpeg").join("ffprobe.exe").is_file());
        assert!(!runtimes_dir.join("ffmpeg").join("README.txt").exists());

        // 2. Single exe (yt-dlp.exe)
        let exe_path = root.join("yt-dlp-download.bin");
        fs::write(&exe_path, b"MZ-ytdlp").expect("write exe");
        install_runtime_artifact(
            &exe_path,
            "yt-dlp",
            "yt-dlp.exe",
            None,
            None,
            &[],
            &runtimes_dir,
        )
        .expect("install exe runtime");
        assert_eq!(
            fs::read(runtimes_dir.join("yt-dlp").join("yt-dlp.exe")).expect("read"),
            b"MZ-ytdlp"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_runtime_zip_handles_windows_backslashes_and_filename_fallback() {
        let root = std::env::temp_dir().join(format!("hz-rt-bs-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let runtimes_dir = root.join("runtimes");
        let zip_path = root.join("ffmpeg-win.zip");

        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("custom\\bin\\ffmpeg.exe", opts).expect("s1");
            zip.write_all(b"MZ-ff").expect("w1");
            zip.start_file("custom\\bin\\ffprobe.exe", opts).expect("s2");
            zip.write_all(b"MZ-fp").expect("w2");
            zip.finish().expect("finish");
        }

        let logs = std::cell::RefCell::new(Vec::<String>::new());
        let installed = install_runtime_artifact_with_log(
            &zip_path,
            "ffmpeg",
            "ffmpeg.exe",
            Some(RuntimeArchiveType::Zip),
            Some("other/ffmpeg.exe"),
            &["ffprobe.exe".to_string()],
            &runtimes_dir,
            |msg| logs.borrow_mut().push(msg),
        )
        .expect("should fallback to filename match");

        assert_eq!(installed.len(), 2);
        assert_eq!(
            fs::read(runtimes_dir.join("ffmpeg").join("ffmpeg.exe")).expect("read"),
            b"MZ-ff"
        );
        assert_eq!(
            fs::read(runtimes_dir.join("ffmpeg").join("ffprobe.exe")).expect("read"),
            b"MZ-fp"
        );
        let log_lines = logs.borrow();
        assert!(log_lines.iter().any(|l| l.contains("开始解压 zip")), "got {log_lines:?}");
        assert!(log_lines.iter().any(|l| l.contains("匹配到目标文件 [文件名兜底]")), "got {log_lines:?}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_runtime_zip_rejects_backslash_traversal_and_drive_prefix() {
        let root = std::env::temp_dir().join(format!("hz-rt-evil-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let runtimes_dir = root.join("runtimes");

        for (name, evil_entry) in [
            ("traversal.zip", "..\\evil.exe"),
            ("drive.zip", "C:\\evil.exe"),
        ] {
            let zip_path = root.join(name);
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file(evil_entry, opts).expect("start");
            zip.write_all(b"evil").expect("write");
            zip.finish().expect("finish");

            let err = install_runtime_artifact(
                &zip_path,
                "deno",
                "deno.exe",
                Some(RuntimeArchiveType::Zip),
                None,
                &[],
                &runtimes_dir,
            )
            .expect_err("must reject unsafe path");
            assert!(
                err.to_string().contains("路径穿越"),
                "expected traversal error for {evil_entry}, got: {err}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_runtime_zip_missing_binary_reports_available_exes() {
        let root = std::env::temp_dir().join(format!("hz-rt-miss-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).expect("mkdir");
        let runtimes_dir = root.join("runtimes");
        let zip_path = root.join("wrong.zip");

        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("bin/other.exe", opts).expect("start");
            zip.write_all(b"MZ-other").expect("write");
            zip.finish().expect("finish");
        }

        let logs = std::cell::RefCell::new(Vec::<String>::new());
        let err = install_runtime_artifact_with_log(
            &zip_path,
            "deno",
            "deno.exe",
            Some(RuntimeArchiveType::Zip),
            Some("deno.exe"),
            &[],
            &runtimes_dir,
            |msg| logs.borrow_mut().push(msg),
        )
        .expect_err("should fail when deno.exe is missing");

        assert!(err.to_string().contains("other.exe"), "got: {err}");
        assert!(
            logs.borrow().iter().any(|l| l.contains("未找到目标路径") && l.contains("other.exe")),
            "got: {:?}",
            logs.borrow()
        );

        let _ = fs::remove_dir_all(&root);
    }
}
