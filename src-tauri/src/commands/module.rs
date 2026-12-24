use std::path::PathBuf;

use tauri::{AppHandle, Emitter, State};

use crate::archive::extract_and_install_module;
use crate::error::{AppError, AppResult};
use crate::module::{self, ModuleManifest};
use crate::registry::{self, RegistryResponse};
use crate::runtime;
use crate::task::model::TaskRecord;
use crate::task::EVENT_MODULES_CHANGED;
use crate::AppState;

#[tauri::command]
pub fn list_installed_modules(state: State<'_, AppState>) -> Vec<ModuleManifest> {
    module::list_installed_modules(&state.paths)
}

#[tauri::command]
pub async fn fetch_registry(
    state: State<'_, AppState>,
    source_mode: Option<String>,
) -> AppResult<RegistryResponse> {
    let mode = source_mode.unwrap_or_else(|| "auto".to_string());
    let cfg = state.config.read().await.clone();
    let paths = state.paths.clone();
    let runtimes = {
        let manual = cfg.runtime_paths.clone();
        let p = paths.clone();
        tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&p, &manual))
            .await
            .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))?
    };

    let (resp, probe_opt) = registry::fetch_registry(&paths, &cfg, &runtimes, &mode).await?;
    if let Some(probe) = probe_opt {
        let mut guard = state.active_registry_source.write().await;
        *guard = Some(probe);
    }
    Ok(resp)
}

#[tauri::command]
pub async fn install_module_from_registry(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
    source_mode: Option<String>,
) -> AppResult<TaskRecord> {
    let mode = source_mode.unwrap_or_else(|| "auto".to_string());
    let cfg = state.config.read().await.clone();
    let paths = state.paths.clone();

    let (reg, _) = registry::fetch_registry(&paths, &cfg, &[], &mode).await?;
    let entry = reg
        .modules
        .into_iter()
        .find(|m| m.id == module_id)
        .ok_or_else(|| AppError::ModuleNotFound(module_id.clone()))?;

    let package = entry.package.ok_or_else(|| {
        AppError::InvalidParams(format!("模块 {} 暂未提供 win-x64 安装包", entry.id))
    })?;

    if package.mirrors.is_empty() || package.sha256.trim().is_empty() {
        return Err(AppError::InvalidParams(format!(
            "模块 {} 缺少可用的 mirrors 或 sha256 校验信息",
            entry.id
        )));
    }

    let effective_prefixes =
        registry::effective_github_prefixes(&cfg, &reg.github_mirror_prefixes);

    state
        .task_manager
        .submit_module_install_task(
            app,
            paths,
            cfg.proxy,
            effective_prefixes,
            entry.id,
            entry.name,
            entry.version,
            package.mirrors,
            package.sha256,
        )
        .await
}

#[tauri::command]
pub async fn import_local_module(
    app: AppHandle,
    state: State<'_, AppState>,
    archive_path: String,
) -> AppResult<ModuleManifest> {
    let path = PathBuf::from(archive_path.trim());
    if !path.is_file() {
        return Err(AppError::InvalidParams(format!(
            "选择的本地模块包不存在: {archive_path}"
        )));
    }

    let modules_dir = state.paths.modules_dir.clone();
    let installed = tokio::task::spawn_blocking(move || {
        extract_and_install_module(&path, &modules_dir, None)
    })
    .await
    .map_err(|e| AppError::Internal(format!("导入本地模块任务异常: {e}")))??;

    let _ = app.emit(EVENT_MODULES_CHANGED, ());
    Ok(installed)
}

#[tauri::command]
pub async fn uninstall_module(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
) -> AppResult<()> {
    if state.task_manager.is_module_running(&module_id).await {
        return Err(AppError::Conflict(format!(
            "模块 {module_id} 当前有运行中任务，请先中止任务后再卸载"
        )));
    }

    module::uninstall_module(&state.paths, &module_id)?;
    let _ = app.emit(EVENT_MODULES_CHANGED, ());
    Ok(())
}
