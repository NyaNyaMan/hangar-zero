use std::path::PathBuf;

use tauri::{AppHandle, Emitter, State};

use crate::archive::install_runtime_artifact;
use crate::config::{self, AppConfig};
use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;
use crate::registry::{self, RegistryProbeResult, UpdateCheckResult};
use crate::runtime::{self, find_runtime_spec, RuntimeStatus};
use crate::task::model::TaskRecord;
use crate::task::EVENT_RUNTIMES_CHANGED;
use crate::AppState;

#[tauri::command]
pub fn get_app_paths(state: State<'_, AppState>) -> AppPaths {
    state.paths.clone()
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[tauri::command]
pub async fn check_updates(state: State<'_, AppState>) -> AppResult<UpdateCheckResult> {
    let cfg = state.config.read().await.clone();
    let paths = state.paths.clone();
    let runtimes = {
        let manual = cfg.runtime_paths.clone();
        let p = paths.clone();
        tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&p, &manual))
            .await
            .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))?
    };

    let (result, probe) = registry::check_all_updates(&paths, &cfg, &runtimes).await?;
    let mut guard = state.active_registry_source.write().await;
    *guard = Some(probe);
    Ok(result)
}

#[tauri::command]
pub async fn download_and_install_app_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<TaskRecord> {
    let cfg = state.config.read().await.clone();
    let (latest_version, pkg, effective_prefixes) =
        registry::fetch_app_update_package(&cfg).await?;

    state
        .task_manager
        .submit_app_update_task(app, cfg.proxy, effective_prefixes, latest_version, pkg)
        .await
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> AppResult<AppConfig> {
    let cfg = state.config.read().await;
    Ok(cfg.clone())
}

#[tauri::command]
pub async fn save_config(state: State<'_, AppState>, config: AppConfig) -> AppResult<AppConfig> {
    config::save_atomic(&state.paths, &config)?;
    let mut guard = state.config.write().await;
    *guard = config.clone();
    Ok(config)
}

#[tauri::command]
pub async fn get_active_registry_source(
    state: State<'_, AppState>,
) -> AppResult<Option<RegistryProbeResult>> {
    Ok(state.active_registry_source.read().await.clone())
}

#[tauri::command]
pub async fn test_registry_connectivity(
    state: State<'_, AppState>,
) -> AppResult<RegistryProbeResult> {
    let cfg = state.config.read().await.clone();
    let result = registry::test_registry_connectivity(&cfg).await;
    let mut guard = state.active_registry_source.write().await;
    *guard = Some(result.clone());
    Ok(result)
}

#[tauri::command]
pub async fn get_runtime_statuses(state: State<'_, AppState>) -> AppResult<Vec<RuntimeStatus>> {
    let manual_paths = state.config.read().await.runtime_paths.clone();
    let paths = state.paths.clone();
    tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&paths, &manual_paths))
        .await
        .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))
}

#[tauri::command]
pub async fn set_runtime_path(
    state: State<'_, AppState>,
    runtime_id: String,
    path: Option<String>,
) -> AppResult<Vec<RuntimeStatus>> {
    if find_runtime_spec(&runtime_id).is_none() {
        return Err(AppError::InvalidParams(format!("未知运行时 ID: {runtime_id}")));
    }

    let updated_cfg = {
        let mut cfg = state.config.write().await;
        match path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => {
                let candidate = PathBuf::from(p);
                if !candidate.is_file() {
                    return Err(AppError::InvalidParams(format!("指定的可执行文件不存在: {p}")));
                }
                cfg.runtime_paths.insert(runtime_id, p.to_string());
            }
            None => {
                cfg.runtime_paths.remove(&runtime_id);
            }
        }
        config::save_atomic(&state.paths, &cfg)?;
        cfg.clone()
    };

    let paths = state.paths.clone();
    tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&paths, &updated_cfg.runtime_paths))
        .await
        .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))
}

#[tauri::command]
pub async fn install_runtime(
    app: AppHandle,
    state: State<'_, AppState>,
    runtime_id: String,
) -> AppResult<TaskRecord> {
    let spec = find_runtime_spec(&runtime_id)
        .ok_or_else(|| AppError::InvalidParams(format!("未知运行时 ID: {runtime_id}")))?;

    let cfg = state.config.read().await.clone();
    let paths = state.paths.clone();
    let (version, pkg, effective_prefixes) =
        registry::fetch_runtime_package(&cfg, &runtime_id).await?;

    state
        .task_manager
        .submit_runtime_install_task(
            app,
            paths,
            cfg.proxy,
            effective_prefixes,
            spec.id.to_string(),
            spec.name.to_string(),
            spec.binary.to_string(),
            version,
            pkg,
        )
        .await
}

#[tauri::command]
pub async fn import_local_runtime(
    app: AppHandle,
    state: State<'_, AppState>,
    runtime_id: String,
    archive_path: String,
) -> AppResult<Vec<RuntimeStatus>> {
    let spec = find_runtime_spec(&runtime_id)
        .ok_or_else(|| AppError::InvalidParams(format!("未知运行时 ID: {runtime_id}")))?;

    let file_path = PathBuf::from(archive_path.trim());
    if !file_path.is_file() {
        return Err(AppError::InvalidParams(format!(
            "选择的本地运行时包不存在: {archive_path}"
        )));
    }

    let runtimes_dir = state.paths.runtimes_dir.clone();
    let rt_id = spec.id.to_string();
    let binary = spec.binary.to_string();
    let extras: Vec<String> = spec.extra_binaries.iter().map(|s| s.to_string()).collect();

    tokio::task::spawn_blocking(move || {
        install_runtime_artifact(
            &file_path,
            &rt_id,
            &binary,
            None,
            None,
            &extras,
            &runtimes_dir,
        )
    })
    .await
    .map_err(|e| AppError::Internal(format!("导入本地运行时异常: {e}")))??;

    let _ = app.emit(EVENT_RUNTIMES_CHANGED, ());

    let manual_paths = state.config.read().await.runtime_paths.clone();
    let paths = state.paths.clone();
    tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&paths, &manual_paths))
        .await
        .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))
}

#[tauri::command]
pub async fn update_yt_dlp(app: AppHandle, state: State<'_, AppState>) -> AppResult<TaskRecord> {
    install_runtime(app, state, "yt-dlp".to_string()).await
}
