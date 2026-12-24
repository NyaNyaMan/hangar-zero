use serde_json::Value;
use tauri::{AppHandle, State};

use crate::config;
use crate::error::{AppError, AppResult};
use crate::runtime;
use crate::task::model::TaskRecord;
use crate::AppState;

#[tauri::command]
pub async fn submit_task(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
    params: Value,
) -> AppResult<TaskRecord> {
    let (proxy, manual_paths) = {
        let cfg = state.config.read().await;
        (config::resolve_proxy_env(&cfg.proxy), cfg.runtime_paths.clone())
    };
    let paths = state.paths.clone();
    let runtimes = {
        let p = paths.clone();
        tokio::task::spawn_blocking(move || runtime::inspect_runtimes(&p, &manual_paths))
            .await
            .map_err(|e| AppError::Internal(format!("探测运行环境失败: {e}")))?
    };

    state
        .task_manager
        .submit_task(app, &paths, &runtimes, module_id, params, proxy)
        .await
}

#[tauri::command]
pub async fn cancel_task(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
) -> AppResult<()> {
    state.task_manager.cancel_task(app, task_id).await
}

#[tauri::command]
pub async fn list_tasks(state: State<'_, AppState>) -> AppResult<Vec<TaskRecord>> {
    Ok(state.task_manager.list_tasks().await)
}

#[tauri::command]
pub async fn clear_finished_tasks(state: State<'_, AppState>) -> AppResult<usize> {
    Ok(state.task_manager.clear_finished().await)
}
