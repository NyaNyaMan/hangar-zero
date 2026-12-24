pub mod model;
pub mod runner;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::sync::{oneshot, watch, Mutex, RwLock, Semaphore};

use crate::archive::{extract_and_install_module, install_runtime_artifact_with_log};
use crate::config::{resolve_proxy_env, ProxyConfig, ResolvedProxy};
use crate::downloader::{download_and_verify, expand_mirrors_with_prefixes, DownloadEvent};
use crate::error::{AppError, AppResult};
#[cfg(debug_assertions)]
use crate::mock_worker::MOCK_WORKER_FLAG;
use crate::module::{self, validate_relative_entry_command, ModuleManifest, BUILTIN_MOCK_MODULE_ID};
use crate::paths::AppPaths;
use crate::registry::{RegistryAppPackage, RegistryRuntimePackage};
use crate::runtime::RuntimeStatus;
use crate::task::model::{
    now_iso, LogStream, TaskLogEntry, TaskLogEvent, TaskRecord, TaskStatus, WorkerMessage,
};
use crate::task::runner::{run_process, ProcessOutcome, ProcessSpec, StreamOutput};

pub const EVENT_TASK_UPDATED: &str = "task://updated";
pub const EVENT_TASK_LOG: &str = "task://log";
pub const EVENT_MODULES_CHANGED: &str = "modules://changed";
pub const EVENT_RUNTIMES_CHANGED: &str = "runtimes://changed";

struct TaskStore {
    order: Vec<String>,
    records: HashMap<String, TaskRecord>,
}

impl TaskStore {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            records: HashMap::new(),
        }
    }
}

enum CancelHandle {
    Process(oneshot::Sender<()>),
    Watch(watch::Sender<bool>),
}

#[derive(Clone)]
pub struct TaskManager {
    store: Arc<RwLock<TaskStore>>,
    semaphore: Arc<Semaphore>,
    cancel_handles: Arc<Mutex<HashMap<String, CancelHandle>>>,
    cancelled_ids: Arc<Mutex<HashSet<String>>>,
}

impl TaskManager {
    pub fn new(max_concurrent: usize) -> Self {
        let permits = max_concurrent.clamp(1, 8);
        Self {
            store: Arc::new(RwLock::new(TaskStore::new())),
            semaphore: Arc::new(Semaphore::new(permits)),
            cancel_handles: Arc::new(Mutex::new(HashMap::new())),
            cancelled_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub async fn list_tasks(&self) -> Vec<TaskRecord> {
        let store = self.store.read().await;
        store
            .order
            .iter()
            .rev()
            .filter_map(|id| store.records.get(id).cloned())
            .collect()
    }

    pub async fn is_module_running(&self, module_id: &str) -> bool {
        let store = self.store.read().await;
        store
            .records
            .values()
            .any(|rec| rec.module_id == module_id && !rec.status.is_terminal())
    }

    pub async fn clear_finished(&self) -> usize {
        let mut store = self.store.write().await;
        let to_remove: HashSet<String> = store
            .records
            .iter()
            .filter(|(_, rec)| rec.status.is_terminal())
            .map(|(id, _)| id.clone())
            .collect();
        let count = to_remove.len();
        store.order.retain(|id| !to_remove.contains(id));
        store.records.retain(|id, _| !to_remove.contains(id));
        count
    }

    pub async fn submit_task(
        &self,
        app: AppHandle,
        paths: &AppPaths,
        runtimes: &[RuntimeStatus],
        module_id: String,
        params: Value,
        proxy: ResolvedProxy,
    ) -> AppResult<TaskRecord> {
        let manifest = module::list_installed_modules(paths)
            .into_iter()
            .find(|m| m.id == module_id)
            .ok_or_else(|| AppError::ModuleNotFound(module_id.clone()))?;

        let task_id = format!("task-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (spec, title) = build_process_spec(&task_id, &manifest, &params, proxy, runtimes)?;

        let record = self
            .enqueue_record(&app, task_id.clone(), manifest.id, manifest.name, title, params, format!("queued task {task_id} (proxy: {})", spec.proxy.summary))
            .await;

        let manager = self.clone();
        tokio::spawn(async move {
            manager.execute_process_task(app, task_id, spec, None).await;
        });

        Ok(record)
    }

    #[allow(dead_code)]
    pub async fn submit_command_task(
        &self,
        app: AppHandle,
        module_id: String,
        module_name: String,
        title: String,
        spec: ProcessSpec,
        emit_on_success: Option<&'static str>,
    ) -> AppResult<TaskRecord> {
        let task_id = format!("task-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let record = self
            .enqueue_record(
                &app,
                task_id.clone(),
                module_id,
                module_name,
                title,
                json!({}),
                format!("queued command task {task_id} (proxy: {})", spec.proxy.summary),
            )
            .await;

        let manager = self.clone();
        tokio::spawn(async move {
            manager
                .execute_process_task(app, task_id, spec, emit_on_success)
                .await;
        });

        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_module_install_task(
        &self,
        app: AppHandle,
        paths: AppPaths,
        proxy: ProxyConfig,
        github_mirror_prefixes: Vec<String>,
        module_id: String,
        module_name: String,
        version: String,
        mirrors: Vec<String>,
        expected_sha256: String,
    ) -> AppResult<TaskRecord> {
        let expanded_mirrors = expand_mirrors_with_prefixes(&mirrors, &github_mirror_prefixes);
        let proxy_summary = resolve_proxy_env(&proxy).summary;
        let task_id = format!("task-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let title = format!("安装模块 {module_name} v{version}");
        let record = self
            .enqueue_record(
                &app,
                task_id.clone(),
                format!("installer:{module_id}"),
                "模块安装器".to_string(),
                title,
                json!({ "module_id": module_id, "version": version, "mirrors": expanded_mirrors }),
                format!(
                    "queued install {module_id} v{version} ({} mirror(s), proxy: {proxy_summary})",
                    expanded_mirrors.len()
                ),
            )
            .await;

        let manager = self.clone();
        tokio::spawn(async move {
            manager
                .execute_install_task(
                    app,
                    task_id,
                    paths,
                    proxy,
                    module_id,
                    expanded_mirrors,
                    expected_sha256,
                )
                .await;
        });

        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_runtime_install_task(
        &self,
        app: AppHandle,
        paths: AppPaths,
        proxy: ProxyConfig,
        github_mirror_prefixes: Vec<String>,
        runtime_id: String,
        runtime_name: String,
        primary_binary: String,
        version: String,
        pkg: RegistryRuntimePackage,
    ) -> AppResult<TaskRecord> {
        let expanded_mirrors = expand_mirrors_with_prefixes(&pkg.mirrors, &github_mirror_prefixes);
        let proxy_summary = resolve_proxy_env(&proxy).summary;
        let task_id = format!("task-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let title = format!("下载便携运行时 {runtime_name} v{version}");
        let record = self
            .enqueue_record(
                &app,
                task_id.clone(),
                format!("runtime-installer:{runtime_id}"),
                "共享运行时管理".to_string(),
                title,
                json!({ "runtime_id": runtime_id, "version": version, "mirrors": expanded_mirrors }),
                format!(
                    "queued portable runtime {runtime_id} v{version} ({} mirror(s), proxy: {proxy_summary})",
                    expanded_mirrors.len()
                ),
            )
            .await;

        let manager = self.clone();
        tokio::spawn(async move {
            manager
                .execute_runtime_install_task(
                    app,
                    task_id,
                    paths,
                    proxy,
                    runtime_id,
                    runtime_name,
                    primary_binary,
                    version,
                    expanded_mirrors,
                    pkg,
                )
                .await;
        });

        Ok(record)
    }

    pub async fn submit_app_update_task(
        &self,
        app: AppHandle,
        proxy: ProxyConfig,
        github_mirror_prefixes: Vec<String>,
        version: String,
        pkg: RegistryAppPackage,
    ) -> AppResult<TaskRecord> {
        let expanded_mirrors = expand_mirrors_with_prefixes(&pkg.mirrors, &github_mirror_prefixes);
        let proxy_summary = resolve_proxy_env(&proxy).summary;
        let task_id = format!("task-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let title = format!("更新 Hangar Zero 至 v{version}");
        let record = self
            .enqueue_record(
                &app,
                task_id.clone(),
                "app-updater".to_string(),
                "宿主应用更新".to_string(),
                title,
                json!({ "version": version, "mirrors": expanded_mirrors }),
                format!(
                    "queued app update v{version} ({} mirror(s), proxy: {proxy_summary})",
                    expanded_mirrors.len()
                ),
            )
            .await;

        let manager = self.clone();
        tokio::spawn(async move {
            manager
                .execute_app_update_task(app, task_id, proxy, version, expanded_mirrors, pkg)
                .await;
        });

        Ok(record)
    }

    #[allow(clippy::too_many_arguments)]
    async fn enqueue_record(
        &self,
        app: &AppHandle,
        task_id: String,
        module_id: String,
        module_name: String,
        title: String,
        params: Value,
        queued_log: String,
    ) -> TaskRecord {
        let record = TaskRecord {
            id: task_id.clone(),
            module_id,
            module_name,
            title,
            status: TaskStatus::Queued,
            progress: 0.0,
            stage: "queued".to_string(),
            message: "已加入任务队列".to_string(),
            params,
            created_at: now_iso(),
            started_at: None,
            finished_at: None,
            output_path: None,
            error: None,
            logs: VecDeque::new(),
            next_log_seq: 1,
        };

        {
            let mut store = self.store.write().await;
            store.order.push(task_id.clone());
            store.records.insert(task_id.clone(), record.clone());
        }

        let _ = app.emit(EVENT_TASK_UPDATED, record.snapshot());
        append_log_and_emit(&self.store, app, &task_id, LogStream::System, queued_log).await;

        record
    }

    pub async fn cancel_task(&self, app: AppHandle, task_id: String) -> AppResult<()> {
        let is_terminal = {
            let store = self.store.read().await;
            match store.records.get(&task_id) {
                Some(rec) => rec.status.is_terminal(),
                None => return Err(AppError::TaskNotFound(task_id)),
            }
        };

        if is_terminal {
            return Ok(());
        }

        self.cancelled_ids.lock().await.insert(task_id.clone());

        if let Some(handle) = self.cancel_handles.lock().await.remove(&task_id) {
            match handle {
                CancelHandle::Process(sender) => {
                    let _ = sender.send(());
                }
                CancelHandle::Watch(sender) => {
                    let _ = sender.send(true);
                }
            }
            append_log_and_emit(
                &self.store,
                &app,
                &task_id,
                LogStream::System,
                "cancel requested: stopping task".to_string(),
            )
            .await;
            return Ok(());
        }

        let snapshot = {
            let mut store = self.store.write().await;
            if let Some(rec) = store.records.get_mut(&task_id) {
                if !rec.status.is_terminal() {
                    rec.status = TaskStatus::Cancelled;
                    rec.stage = "cancelled".to_string();
                    rec.message = "已在排队期间取消".to_string();
                    rec.finished_at = Some(now_iso());
                    Some(rec.snapshot())
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(snap) = snapshot {
            let _ = app.emit(EVENT_TASK_UPDATED, snap);
            append_log_and_emit(
                &self.store,
                &app,
                &task_id,
                LogStream::System,
                "task cancelled before start".to_string(),
            )
            .await;
        }

        Ok(())
    }

    async fn execute_install_task(
        &self,
        app: AppHandle,
        task_id: String,
        paths: AppPaths,
        proxy: ProxyConfig,
        module_id: String,
        mirrors: Vec<String>,
        expected_sha256: String,
    ) {
        let permit = match self.semaphore.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => return,
        };

        if self.cancelled_ids.lock().await.remove(&task_id) {
            drop(permit);
            return;
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancel_handles
            .lock()
            .await
            .insert(task_id.clone(), CancelHandle::Watch(cancel_tx));

        let started_snap = {
            let mut store = self.store.write().await;
            store.records.get_mut(&task_id).and_then(|rec| {
                if rec.status == TaskStatus::Cancelled {
                    None
                } else {
                    rec.status = TaskStatus::Running;
                    rec.stage = "downloading".to_string();
                    rec.message = "准备下载模块包".to_string();
                    rec.started_at = Some(now_iso());
                    Some(rec.snapshot())
                }
            })
        };

        let Some(snap) = started_snap else {
            self.cancel_handles.lock().await.remove(&task_id);
            drop(permit);
            return;
        };
        let _ = app.emit(EVENT_TASK_UPDATED, snap);

        let dl_dir = paths.root_dir.join("downloads");
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        let store_cb = self.store.clone();
        let app_cb = app.clone();
        let task_id_cb = task_id.clone();
        let ev_task = tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    DownloadEvent::Attempt { index, total, url } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!("attempt [{index}/{total}]: {url}"),
                        )
                        .await;
                    }
                    DownloadEvent::Response {
                        url: _,
                        status,
                        content_length,
                        content_type,
                        accept_ranges,
                        resumed_from,
                    } => {
                        let resume_tag = if resumed_from > 0 {
                            format!(" | 续传起点: {resumed_from} bytes")
                        } else {
                            String::new()
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!(
                                "HTTP {status} | Content-Length: {} | Content-Type: {} | Accept-Ranges: {}{resume_tag}",
                                format_byte_len(content_length),
                                content_type.as_deref().unwrap_or("未知"),
                                if accept_ranges { "bytes" } else { "no" },
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Retry {
                        url,
                        attempt,
                        max_retries,
                        downloaded_bytes,
                        total_bytes,
                        use_range,
                        reason,
                    } => {
                        let mode = if use_range {
                            "Range 断点续传"
                        } else {
                            "重新下载"
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!(
                                "镜像读取中断 ({url})，准备第 {attempt}/{max_retries} 次重试（{mode}，已下载 {downloaded_bytes}/{} bytes）: {reason}",
                                total_bytes
                                    .map(|t| t.to_string())
                                    .unwrap_or_else(|| "未知".to_string()),
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Progress {
                        downloaded_bytes,
                        total_bytes,
                        percent,
                    } => {
                        let msg = match total_bytes {
                            Some(total) => format!("已下载 {downloaded_bytes}/{total} 字节"),
                            None => format!("已下载 {downloaded_bytes} 字节"),
                        };
                        let snap = {
                            let mut guard = store_cb.write().await;
                            guard.records.get_mut(&task_id_cb).map(|rec| {
                                rec.progress = (percent * 0.8).clamp(0.0, 80.0);
                                rec.stage = "downloading".to_string();
                                rec.message = msg;
                                rec.snapshot()
                            })
                        };
                        if let Some(snap) = snap {
                            let _ = app_cb.emit(EVENT_TASK_UPDATED, snap);
                        }
                    }
                    DownloadEvent::Fallback { url, reason } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!("mirror failed ({url}): {reason}"),
                        )
                        .await;
                    }
                    DownloadEvent::Verified { url, sha256, bytes } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stdout,
                            format!("SHA-256 verified ({bytes} bytes): {sha256} from {url}"),
                        )
                        .await;
                    }
                }
            }
        });

        let download_res = download_and_verify(
            &mirrors,
            &expected_sha256,
            &dl_dir,
            &proxy,
            Some(cancel_rx),
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), ev_task).await;

        let archive_path = match download_res {
            Ok(p) => p,
            Err(err) => {
                self.cancel_handles.lock().await.remove(&task_id);
                let cancelled = self.cancelled_ids.lock().await.remove(&task_id)
                    || matches!(&err, AppError::Conflict(_));
                let snap = {
                    let mut store = self.store.write().await;
                    store.records.get_mut(&task_id).map(|rec| {
                        rec.finished_at = Some(now_iso());
                        if cancelled {
                            rec.status = TaskStatus::Cancelled;
                            rec.stage = "cancelled".to_string();
                            rec.message = "安装已取消".to_string();
                        } else {
                            rec.status = TaskStatus::Failed;
                            rec.stage = "failed".to_string();
                            rec.message = err.to_string();
                            rec.error = Some(err.to_string());
                        }
                        rec.snapshot()
                    })
                };
                if let Some(snap) = snap {
                    let _ = app.emit(EVENT_TASK_UPDATED, snap);
                }
                append_log_and_emit(
                    &self.store,
                    &app,
                    &task_id,
                    if cancelled { LogStream::System } else { LogStream::Stderr },
                    err.to_string(),
                )
                .await;
                drop(permit);
                return;
            }
        };

        // Extracting phase
        let extracting_snap = {
            let mut store = self.store.write().await;
            store.records.get_mut(&task_id).map(|rec| {
                rec.progress = 85.0;
                rec.stage = "extracting".to_string();
                rec.message = "正在校验 manifest.json 并解压到 modules/".to_string();
                rec.snapshot()
            })
        };
        if let Some(snap) = extracting_snap {
            let _ = app.emit(EVENT_TASK_UPDATED, snap);
        }

        let extract_res =
            extract_and_install_module(&archive_path, &paths.modules_dir, Some(&module_id));
        let _ = fs::remove_file(&archive_path);

        self.cancel_handles.lock().await.remove(&task_id);
        self.cancelled_ids.lock().await.remove(&task_id);

        let (final_snap, log_stream, log_line, succeeded) = {
            let mut store = self.store.write().await;
            let Some(rec) = store.records.get_mut(&task_id) else {
                drop(permit);
                return;
            };
            rec.finished_at = Some(now_iso());
            match extract_res {
                Ok(manifest) => {
                    rec.status = TaskStatus::Completed;
                    rec.progress = 100.0;
                    rec.stage = "completed".to_string();
                    rec.message = format!("已安装 {} v{}", manifest.name, manifest.version);
                    rec.output_path = manifest.install_dir.clone();
                    (
                        rec.snapshot(),
                        LogStream::System,
                        format!(
                            "installed module {} v{} to {}",
                            manifest.id,
                            manifest.version,
                            manifest.install_dir.as_deref().unwrap_or("-")
                        ),
                        true,
                    )
                }
                Err(err) => {
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    rec.message = err.to_string();
                    rec.error = Some(err.to_string());
                    (rec.snapshot(), LogStream::Stderr, err.to_string(), false)
                }
            }
        };

        let _ = app.emit(EVENT_TASK_UPDATED, final_snap);
        append_log_and_emit(&self.store, &app, &task_id, log_stream, log_line).await;
        if succeeded {
            let _ = app.emit(EVENT_MODULES_CHANGED, ());
        }

        drop(permit);
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_runtime_install_task(
        &self,
        app: AppHandle,
        task_id: String,
        paths: AppPaths,
        proxy: ProxyConfig,
        runtime_id: String,
        runtime_name: String,
        primary_binary: String,
        version: String,
        mirrors: Vec<String>,
        pkg: RegistryRuntimePackage,
    ) {
        let permit = match self.semaphore.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => return,
        };

        if self.cancelled_ids.lock().await.remove(&task_id) {
            drop(permit);
            return;
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancel_handles
            .lock()
            .await
            .insert(task_id.clone(), CancelHandle::Watch(cancel_tx));

        let started_snap = {
            let mut store = self.store.write().await;
            store.records.get_mut(&task_id).and_then(|rec| {
                if rec.status == TaskStatus::Cancelled {
                    None
                } else {
                    rec.status = TaskStatus::Running;
                    rec.stage = "downloading".to_string();
                    rec.message = format!("准备下载 {runtime_name} v{version}");
                    rec.started_at = Some(now_iso());
                    Some(rec.snapshot())
                }
            })
        };

        let Some(snap) = started_snap else {
            self.cancel_handles.lock().await.remove(&task_id);
            drop(permit);
            return;
        };
        let _ = app.emit(EVENT_TASK_UPDATED, snap);

        let dl_dir = paths.root_dir.join("downloads");
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        let store_cb = self.store.clone();
        let app_cb = app.clone();
        let task_id_cb = task_id.clone();
        let ev_task = tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    DownloadEvent::Attempt { index, total, url } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!("命中镜像 [{index}/{total}]: {url}"),
                        )
                        .await;
                    }
                    DownloadEvent::Response {
                        url: _,
                        status,
                        content_length,
                        content_type,
                        accept_ranges,
                        resumed_from,
                    } => {
                        let resume_tag = if resumed_from > 0 {
                            format!(" | 续传起点: {resumed_from} bytes")
                        } else {
                            String::new()
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!(
                                "响应头: HTTP {status} | Content-Length: {} | Content-Type: {} | Accept-Ranges: {}{resume_tag}",
                                format_byte_len(content_length),
                                content_type.as_deref().unwrap_or("未知"),
                                if accept_ranges { "bytes" } else { "no" },
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Retry {
                        url,
                        attempt,
                        max_retries,
                        downloaded_bytes,
                        total_bytes,
                        use_range,
                        reason,
                    } => {
                        let mode = if use_range {
                            "Range 断点续传"
                        } else {
                            "重新下载"
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!(
                                "镜像读取中断 ({url})，准备第 {attempt}/{max_retries} 次重试（{mode}，已下载 {downloaded_bytes}/{} bytes）: {reason}",
                                total_bytes
                                    .map(|t| t.to_string())
                                    .unwrap_or_else(|| "未知".to_string()),
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Progress {
                        downloaded_bytes,
                        total_bytes,
                        percent,
                    } => {
                        let msg = match total_bytes {
                            Some(total) => format!(
                                "已下载 {:.1} / {:.1} MB",
                                downloaded_bytes as f64 / 1_048_576.0,
                                total as f64 / 1_048_576.0
                            ),
                            None => format!(
                                "已下载 {:.1} MB",
                                downloaded_bytes as f64 / 1_048_576.0
                            ),
                        };
                        let snap = {
                            let mut guard = store_cb.write().await;
                            guard.records.get_mut(&task_id_cb).map(|rec| {
                                rec.progress = (percent * 0.85).clamp(0.0, 85.0);
                                rec.stage = "downloading".to_string();
                                rec.message = msg;
                                rec.snapshot()
                            })
                        };
                        if let Some(snap) = snap {
                            let _ = app_cb.emit(EVENT_TASK_UPDATED, snap);
                        }
                    }
                    DownloadEvent::Fallback { url, reason } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!("镜像失败 ({url}): {reason}，切换下一源"),
                        )
                        .await;
                    }
                    DownloadEvent::Verified { url, sha256, bytes } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stdout,
                            format!("SHA-256 验真通过 ({bytes} bytes): {sha256} ({url})"),
                        )
                        .await;
                    }
                }
            }
        });

        let download_res = download_and_verify(
            &mirrors,
            &pkg.sha256,
            &dl_dir,
            &proxy,
            Some(cancel_rx),
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), ev_task).await;

        let artifact_path = match download_res {
            Ok(p) => p,
            Err(err) => {
                self.cancel_handles.lock().await.remove(&task_id);
                let cancelled = self.cancelled_ids.lock().await.remove(&task_id)
                    || matches!(&err, AppError::Conflict(_));
                let snap = {
                    let mut store = self.store.write().await;
                    store.records.get_mut(&task_id).map(|rec| {
                        rec.finished_at = Some(now_iso());
                        if cancelled {
                            rec.status = TaskStatus::Cancelled;
                            rec.stage = "cancelled".to_string();
                            rec.message = "下载已取消".to_string();
                        } else {
                            rec.status = TaskStatus::Failed;
                            rec.stage = "failed".to_string();
                            rec.message = err.to_string();
                            rec.error = Some(err.to_string());
                        }
                        rec.snapshot()
                    })
                };
                if let Some(snap) = snap {
                    let _ = app.emit(EVENT_TASK_UPDATED, snap);
                }
                append_log_and_emit(
                    &self.store,
                    &app,
                    &task_id,
                    if cancelled { LogStream::System } else { LogStream::Stderr },
                    err.to_string(),
                )
                .await;
                drop(permit);
                return;
            }
        };

        let extracting_snap = {
            let mut store = self.store.write().await;
            store.records.get_mut(&task_id).map(|rec| {
                rec.progress = 88.0;
                rec.stage = "extracting".to_string();
                rec.message = format!("正在提取 {primary_binary} 至 runtimes/{runtime_id}/");
                rec.snapshot()
            })
        };
        if let Some(snap) = extracting_snap {
            let _ = app.emit(EVENT_TASK_UPDATED, snap);
        }

        let runtimes_dir = paths.runtimes_dir.clone();
        let rt_id = runtime_id.clone();
        let bin_name = primary_binary.clone();
        let archive_type = pkg.archive_type;
        let binary_hint = pkg.binary_path.clone();
        let extras = pkg.extra_binaries.clone();
        let artifact_for_extract = artifact_path.clone();

        let (extract_tx, mut extract_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let store_ex = self.store.clone();
        let app_ex = app.clone();
        let task_id_ex = task_id.clone();
        let extract_log_task = tokio::spawn(async move {
            while let Some(line) = extract_rx.recv().await {
                append_log_and_emit(&store_ex, &app_ex, &task_id_ex, LogStream::System, line).await;
            }
        });

        let extract_res = tokio::task::spawn_blocking(move || {
            install_runtime_artifact_with_log(
                &artifact_for_extract,
                &rt_id,
                &bin_name,
                archive_type,
                binary_hint.as_deref(),
                &extras,
                &runtimes_dir,
                move |msg| {
                    let _ = extract_tx.send(msg);
                },
            )
        })
        .await
        .map_err(|e| AppError::Internal(format!("解压线程异常: {e}")))
        .and_then(|r| r);
        let _ = tokio::time::timeout(Duration::from_secs(2), extract_log_task).await;

        let _ = fs::remove_file(&artifact_path);
        self.cancel_handles.lock().await.remove(&task_id);
        self.cancelled_ids.lock().await.remove(&task_id);

        let (final_snap, log_stream, log_line, succeeded) = {
            let mut store = self.store.write().await;
            let Some(rec) = store.records.get_mut(&task_id) else {
                drop(permit);
                return;
            };
            rec.finished_at = Some(now_iso());
            match extract_res {
                Ok(installed_files) => {
                    let target_dir = paths.runtimes_dir.join(&runtime_id);
                    rec.status = TaskStatus::Completed;
                    rec.progress = 100.0;
                    rec.stage = "completed".to_string();
                    rec.message = format!("已就绪 {} v{}（{} 个文件）", runtime_name, version, installed_files.len());
                    rec.output_path = Some(target_dir.to_string_lossy().to_string());
                    let joined = installed_files
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(", ");
                    (
                        rec.snapshot(),
                        LogStream::System,
                        format!("installed runtime {runtime_id} v{version}: {joined}"),
                        true,
                    )
                }
                Err(err) => {
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    rec.message = err.to_string();
                    rec.error = Some(err.to_string());
                    (rec.snapshot(), LogStream::Stderr, err.to_string(), false)
                }
            }
        };

        let _ = app.emit(EVENT_TASK_UPDATED, final_snap);
        append_log_and_emit(&self.store, &app, &task_id, log_stream, log_line).await;
        if succeeded {
            let _ = app.emit(EVENT_RUNTIMES_CHANGED, ());
        }

        drop(permit);
    }

    async fn execute_app_update_task(
        &self,
        app: AppHandle,
        task_id: String,
        proxy: ProxyConfig,
        version: String,
        mirrors: Vec<String>,
        pkg: RegistryAppPackage,
    ) {
        let permit = match self.semaphore.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => return,
        };

        if self.cancelled_ids.lock().await.remove(&task_id) {
            drop(permit);
            return;
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancel_handles
            .lock()
            .await
            .insert(task_id.clone(), CancelHandle::Watch(cancel_tx));

        let started_snap = {
            let mut store = self.store.write().await;
            store.records.get_mut(&task_id).and_then(|rec| {
                if rec.status == TaskStatus::Cancelled {
                    None
                } else {
                    rec.status = TaskStatus::Running;
                    rec.stage = "downloading".to_string();
                    rec.message = format!("准备下载 Hangar Zero v{version} 安装包");
                    rec.started_at = Some(now_iso());
                    Some(rec.snapshot())
                }
            })
        };

        let Some(snap) = started_snap else {
            self.cancel_handles.lock().await.remove(&task_id);
            drop(permit);
            return;
        };
        let _ = app.emit(EVENT_TASK_UPDATED, snap);

        let update_dir = std::env::temp_dir().join("hangar-zero-updates");
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<DownloadEvent>();
        let store_cb = self.store.clone();
        let app_cb = app.clone();
        let task_id_cb = task_id.clone();
        let ev_task = tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    DownloadEvent::Attempt { index, total, url } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!("命中镜像 [{index}/{total}]: {url}"),
                        )
                        .await;
                    }
                    DownloadEvent::Response {
                        url: _,
                        status,
                        content_length,
                        content_type,
                        accept_ranges,
                        resumed_from,
                    } => {
                        let resume_tag = if resumed_from > 0 {
                            format!(" | 续传起点: {resumed_from} bytes")
                        } else {
                            String::new()
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::System,
                            format!(
                                "响应头: HTTP {status} | Content-Length: {} | Content-Type: {} | Accept-Ranges: {}{resume_tag}",
                                format_byte_len(content_length),
                                content_type.as_deref().unwrap_or("未知"),
                                if accept_ranges { "bytes" } else { "no" },
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Retry {
                        url,
                        attempt,
                        max_retries,
                        downloaded_bytes,
                        total_bytes,
                        use_range,
                        reason,
                    } => {
                        let mode = if use_range {
                            "Range 断点续传"
                        } else {
                            "重新下载"
                        };
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!(
                                "镜像读取中断 ({url})，准备第 {attempt}/{max_retries} 次重试（{mode}，已下载 {downloaded_bytes}/{} bytes）: {reason}",
                                total_bytes
                                    .map(|t| t.to_string())
                                    .unwrap_or_else(|| "未知".to_string()),
                            ),
                        )
                        .await;
                    }
                    DownloadEvent::Progress {
                        downloaded_bytes,
                        total_bytes,
                        percent,
                    } => {
                        let msg = match total_bytes {
                            Some(total) => format!(
                                "已下载 {:.1} / {:.1} MB",
                                downloaded_bytes as f64 / 1_048_576.0,
                                total as f64 / 1_048_576.0
                            ),
                            None => format!(
                                "已下载 {:.1} MB",
                                downloaded_bytes as f64 / 1_048_576.0
                            ),
                        };
                        let snap = {
                            let mut guard = store_cb.write().await;
                            guard.records.get_mut(&task_id_cb).map(|rec| {
                                rec.progress = (percent * 0.95).clamp(0.0, 95.0);
                                rec.stage = "downloading".to_string();
                                rec.message = msg;
                                rec.snapshot()
                            })
                        };
                        if let Some(snap) = snap {
                            let _ = app_cb.emit(EVENT_TASK_UPDATED, snap);
                        }
                    }
                    DownloadEvent::Fallback { url, reason } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stderr,
                            format!("镜像失败 ({url}): {reason}，切换下一源"),
                        )
                        .await;
                    }
                    DownloadEvent::Verified { url, sha256, bytes } => {
                        append_log_and_emit(
                            &store_cb,
                            &app_cb,
                            &task_id_cb,
                            LogStream::Stdout,
                            format!("SHA-256 验真通过 ({bytes} bytes): {sha256} ({url})"),
                        )
                        .await;
                    }
                }
            }
        });

        let download_res = download_and_verify(
            &mirrors,
            &pkg.sha256,
            &update_dir,
            &proxy,
            Some(cancel_rx),
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), ev_task).await;

        let tmp_path = match download_res {
            Ok(p) => p,
            Err(err) => {
                self.cancel_handles.lock().await.remove(&task_id);
                let cancelled = self.cancelled_ids.lock().await.remove(&task_id)
                    || matches!(&err, AppError::Conflict(_));
                let snap = {
                    let mut store = self.store.write().await;
                    store.records.get_mut(&task_id).map(|rec| {
                        rec.finished_at = Some(now_iso());
                        if cancelled {
                            rec.status = TaskStatus::Cancelled;
                            rec.stage = "cancelled".to_string();
                            rec.message = "更新下载已取消".to_string();
                        } else {
                            rec.status = TaskStatus::Failed;
                            rec.stage = "failed".to_string();
                            rec.message = err.to_string();
                            rec.error = Some(err.to_string());
                        }
                        rec.snapshot()
                    })
                };
                if let Some(snap) = snap {
                    let _ = app.emit(EVENT_TASK_UPDATED, snap);
                }
                append_log_and_emit(
                    &self.store,
                    &app,
                    &task_id,
                    if cancelled { LogStream::System } else { LogStream::Stderr },
                    err.to_string(),
                )
                .await;
                drop(permit);
                return;
            }
        };

        let installer_name = resolve_installer_filename(&pkg, &mirrors, &version);
        let installer_path = update_dir.join(&installer_name);
        if installer_path.exists() {
            let _ = fs::remove_file(&installer_path);
        }
        let rename_res = fs::rename(&tmp_path, &installer_path).or_else(|_| {
            fs::copy(&tmp_path, &installer_path).map(|_| {
                let _ = fs::remove_file(&tmp_path);
            })
        });

        self.cancel_handles.lock().await.remove(&task_id);
        self.cancelled_ids.lock().await.remove(&task_id);

        if let Err(err) = rename_res {
            let _ = fs::remove_file(&tmp_path);
            let msg = format!("写入更新安装包失败: {err}");
            let snap = {
                let mut store = self.store.write().await;
                store.records.get_mut(&task_id).map(|rec| {
                    rec.finished_at = Some(now_iso());
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    rec.message = msg.clone();
                    rec.error = Some(msg.clone());
                    rec.snapshot()
                })
            };
            if let Some(snap) = snap {
                let _ = app.emit(EVENT_TASK_UPDATED, snap);
            }
            append_log_and_emit(&self.store, &app, &task_id, LogStream::Stderr, msg).await;
            drop(permit);
            return;
        }

        let launch_res = launch_installer_detached(&installer_path);
        let (final_snap, log_stream, log_line, should_exit) = {
            let mut store = self.store.write().await;
            let Some(rec) = store.records.get_mut(&task_id) else {
                drop(permit);
                return;
            };
            rec.finished_at = Some(now_iso());
            match launch_res {
                Ok(()) => {
                    let path_str = installer_path.to_string_lossy().to_string();
                    rec.status = TaskStatus::Completed;
                    rec.progress = 100.0;
                    rec.stage = "launching".to_string();
                    rec.message = format!("已启动安装程序 v{version}，即将退出以完成升级");
                    rec.output_path = Some(path_str.clone());
                    (
                        rec.snapshot(),
                        LogStream::System,
                        format!("安装包校验通过，已启动安装程序（{path_str}），即将平滑退出当前应用以完成升级"),
                        true,
                    )
                }
                Err(err) => {
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    rec.message = err.to_string();
                    rec.error = Some(err.to_string());
                    (rec.snapshot(), LogStream::Stderr, err.to_string(), false)
                }
            }
        };

        let _ = app.emit(EVENT_TASK_UPDATED, final_snap);
        append_log_and_emit(&self.store, &app, &task_id, log_stream, log_line).await;
        drop(permit);

        if should_exit {
            tokio::time::sleep(Duration::from_millis(600)).await;
            app.exit(0);
        }
    }

    async fn execute_process_task(
        &self,
        app: AppHandle,
        task_id: String,
        spec: ProcessSpec,
        emit_on_success: Option<&'static str>,
    ) {
        let permit = match self.semaphore.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => return,
        };

        if self.cancelled_ids.lock().await.remove(&task_id) {
            for f in &spec.cleanup_files {
                let _ = fs::remove_file(f);
            }
            drop(permit);
            return;
        }

        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        self.cancel_handles
            .lock()
            .await
            .insert(task_id.clone(), CancelHandle::Process(cancel_tx));

        let started_snap = {
            let mut store = self.store.write().await;
            if let Some(rec) = store.records.get_mut(&task_id) {
                if rec.status == TaskStatus::Cancelled {
                    None
                } else {
                    rec.status = TaskStatus::Running;
                    rec.stage = "starting".to_string();
                    rec.message = "正在启动无窗口子进程".to_string();
                    rec.started_at = Some(now_iso());
                    Some(rec.snapshot())
                }
            } else {
                None
            }
        };

        let Some(snap) = started_snap else {
            self.cancel_handles.lock().await.remove(&task_id);
            for f in &spec.cleanup_files {
                let _ = fs::remove_file(f);
            }
            drop(permit);
            return;
        };
        let _ = app.emit(EVENT_TASK_UPDATED, snap);

        let store_for_cb = self.store.clone();
        let app_for_cb = app.clone();
        let task_id_for_cb = task_id.clone();
        let worker_error = Arc::new(Mutex::new(None::<String>));
        let worker_error_for_cb = worker_error.clone();
        let output_handles =
            Arc::new(std::sync::Mutex::new(Vec::<tokio::task::JoinHandle<()>>::new()));
        let output_handles_cb = output_handles.clone();

        let outcome = run_process(spec, cancel_rx, move |event| {
            let store = store_for_cb.clone();
            let app = app_for_cb.clone();
            let task_id = task_id_for_cb.clone();
            let worker_error = worker_error_for_cb.clone();

            let handle = tokio::spawn(async move {
                handle_stream_output(&store, &app, &task_id, &worker_error, event).await;
            });
            if let Ok(mut list) = output_handles_cb.lock() {
                list.retain(|h| !h.is_finished());
                list.push(handle);
            }
        })
        .await;

        let pending_handles = output_handles
            .lock()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for handle in pending_handles {
            let _ = tokio::time::timeout(Duration::from_millis(500), handle).await;
        }

        self.cancel_handles.lock().await.remove(&task_id);
        self.cancelled_ids.lock().await.remove(&task_id);

        let recorded_err = worker_error.lock().await.clone();

        let (final_snap, final_log, succeeded) = {
            let mut store = self.store.write().await;
            let Some(rec) = store.records.get_mut(&task_id) else {
                drop(permit);
                return;
            };

            rec.finished_at = Some(now_iso());
            let (log_msg, ok) = match outcome {
                ProcessOutcome::Cancelled => {
                    rec.status = TaskStatus::Cancelled;
                    rec.stage = "cancelled".to_string();
                    rec.message = "任务已强制中止".to_string();
                    ("process terminated by user cancellation".to_string(), false)
                }
                ProcessOutcome::SpawnFailed(err) => {
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    rec.message = "子进程启动失败".to_string();
                    rec.error = Some(err.clone());
                    (format!("spawn failed: {err}"), false)
                }
                ProcessOutcome::Exited { code } if code == Some(0) => {
                    let was_starting = rec.stage == "starting";
                    rec.status = TaskStatus::Completed;
                    rec.progress = 100.0;
                    rec.stage = "completed".to_string();
                    if rec.message.is_empty() || was_starting {
                        rec.message = "任务执行完成".to_string();
                    }
                    ("process exited with code 0".to_string(), true)
                }
                ProcessOutcome::Exited { code } => {
                    rec.status = TaskStatus::Failed;
                    rec.stage = "failed".to_string();
                    let code_str = code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "unknown".to_string());
                    let err_text = recorded_err.unwrap_or_else(|| {
                        format!("子进程异常退出（exit code: {code_str}）")
                    });
                    rec.message = err_text.clone();
                    rec.error = Some(err_text.clone());
                    (format!("process exited with code {code_str}: {err_text}"), false)
                }
            };

            (rec.snapshot(), log_msg, ok)
        };

        let _ = app.emit(EVENT_TASK_UPDATED, final_snap);
        append_log_and_emit(&self.store, &app, &task_id, LogStream::System, final_log).await;

        if succeeded {
            if let Some(event_name) = emit_on_success {
                let _ = app.emit(event_name, ());
            }
        }

        drop(permit);
    }
}

async fn handle_stream_output(
    store: &Arc<RwLock<TaskStore>>,
    app: &AppHandle,
    task_id: &str,
    worker_error: &Arc<Mutex<Option<String>>>,
    output: StreamOutput,
) {
    match output {
        StreamOutput::Raw { stream, line } => {
            append_log_and_emit(store, app, task_id, stream, line).await;
        }
        StreamOutput::Worker(msg) => match msg {
            WorkerMessage::Progress {
                percent,
                stage,
                message,
            } => {
                let clamped = percent.clamp(0.0, 100.0);
                let snap = {
                    let mut guard = store.write().await;
                    guard.records.get_mut(task_id).map(|rec| {
                        rec.progress = clamped;
                        if let Some(s) = stage {
                            rec.stage = s;
                        }
                        if let Some(m) = message {
                            rec.message = m;
                        }
                        rec.snapshot()
                    })
                };
                if let Some(snap) = snap {
                    let _ = app.emit(EVENT_TASK_UPDATED, snap);
                }
            }
            WorkerMessage::Log { level, message } => {
                let prefix = level.as_deref().unwrap_or("info").to_ascii_uppercase();
                append_log_and_emit(
                    store,
                    app,
                    task_id,
                    LogStream::Stdout,
                    format!("[{prefix}] {message}"),
                )
                .await;
            }
            WorkerMessage::Result {
                success,
                summary,
                output_path,
            } => {
                let snap = {
                    let mut guard = store.write().await;
                    guard.records.get_mut(task_id).map(|rec| {
                        if let Some(ref s) = summary {
                            rec.message = s.clone();
                        }
                        if let Some(ref out) = output_path {
                            rec.output_path = Some(out.clone());
                        }
                        if success {
                            rec.progress = 100.0;
                        }
                        rec.snapshot()
                    })
                };
                if let Some(snap) = snap {
                    let _ = app.emit(EVENT_TASK_UPDATED, snap);
                }
                if let Some(summary) = summary {
                    append_log_and_emit(
                        store,
                        app,
                        task_id,
                        LogStream::Stdout,
                        format!("[RESULT] {summary}"),
                    )
                    .await;
                }
            }
            WorkerMessage::Error { code, message } => {
                let formatted = match code {
                    Some(c) if !c.is_empty() => format!("[{c}] {message}"),
                    _ => message.clone(),
                };
                *worker_error.lock().await = Some(formatted.clone());
                append_log_and_emit(store, app, task_id, LogStream::Stderr, formatted).await;
            }
        },
    }
}

fn format_byte_len(value: Option<u64>) -> String {
    match value {
        Some(bytes) => format!("{bytes} bytes ({:.1} MB)", bytes as f64 / 1_048_576.0),
        None => "未知".to_string(),
    }
}

async fn append_log_and_emit(
    store: &Arc<RwLock<TaskStore>>,
    app: &AppHandle,
    task_id: &str,
    stream: LogStream,
    line: String,
) {
    let timestamp = now_iso();
    let seq = {
        let mut guard = store.write().await;
        if let Some(rec) = guard.records.get_mut(task_id) {
            rec.push_log(TaskLogEntry {
                seq: 0,
                timestamp: timestamp.clone(),
                stream,
                line: line.clone(),
            })
        } else {
            return;
        }
    };

    let _ = app.emit(
        EVENT_TASK_LOG,
        TaskLogEvent {
            task_id: task_id.to_string(),
            seq,
            timestamp,
            stream,
            line,
        },
    );
}

fn resolve_installer_filename(
    pkg: &RegistryAppPackage,
    mirrors: &[String],
    version: &str,
) -> String {
    if let Some(ref name) = pkg.filename {
        let clean = Path::new(name)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let lower = clean.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".msi") {
            return clean;
        }
    }
    for url in mirrors {
        let path_part = url.split(['?', '#']).next().unwrap_or(url);
        if let Some(base) = path_part.rsplit('/').next() {
            let lower = base.to_ascii_lowercase();
            if lower.ends_with(".exe") || lower.ends_with(".msi") {
                return base.to_string();
            }
        }
    }
    format!("Hangar-Zero-{version}-setup.exe")
}

fn launch_installer_detached(installer_path: &Path) -> AppResult<()> {
    use std::process::{Command, Stdio};

    let ext = installer_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut cmd = match ext.as_str() {
        "exe" => Command::new(installer_path),
        "msi" => {
            let mut c = Command::new("msiexec");
            c.arg("/i").arg(installer_path);
            c
        }
        other => {
            return Err(AppError::InvalidParams(format!(
                "不支持的宿主安装包格式: .{other}（仅支持 .exe / .msi）"
            )));
        }
    };

    // Intentionally do NOT apply CREATE_NO_WINDOW so the installer wizard UI is visible.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::Internal(format!("拉起安装程序失败: {e}")))?;

    Ok(())
}

fn build_process_spec(
    task_id: &str,
    manifest: &ModuleManifest,
    params: &Value,
    proxy: ResolvedProxy,
    runtimes: &[RuntimeStatus],
) -> AppResult<(ProcessSpec, String)> {
    if manifest.id == BUILTIN_MOCK_MODULE_ID {
        #[cfg(debug_assertions)]
        {
            let label = params
                .get("task_label")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("链路自检任务")
                .to_string();

            let steps = params
                .get("steps")
                .and_then(|v| v.as_f64())
                .unwrap_or(20.0)
                .round() as i64;
            if !(5..=100).contains(&steps) {
                return Err(AppError::InvalidParams("模拟步数必须在 5 到 100 之间".to_string()));
            }

            let interval_ms = params
                .get("interval_ms")
                .and_then(|v| v.as_f64())
                .unwrap_or(250.0)
                .round() as i64;
            if !(50..=2000).contains(&interval_ms) {
                return Err(AppError::InvalidParams(
                    "步进间隔必须在 50ms 到 2000ms 之间".to_string(),
                ));
            }

            let scenario = params
                .get("scenario")
                .and_then(|v| v.as_str())
                .unwrap_or("normal")
                .to_string();

            let sample_path = params
                .get("sample_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let echo_proxy = params
                .get("echo_proxy")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let program = std::env::current_exe()
                .map_err(|e| AppError::Internal(format!("无法定位当前可执行文件: {e}")))?;

            let args = vec![
                MOCK_WORKER_FLAG.to_string(),
                "--label".to_string(),
                label.clone(),
                "--steps".to_string(),
                steps.to_string(),
                "--interval-ms".to_string(),
                interval_ms.to_string(),
                "--scenario".to_string(),
                scenario,
                "--sample-path".to_string(),
                sample_path,
                "--echo-proxy".to_string(),
                echo_proxy.to_string(),
            ];

            return Ok((
                ProcessSpec {
                    program,
                    args,
                    proxy,
                    cwd: None,
                    extra_env: Vec::new(),
                    cleanup_files: Vec::new(),
                },
                label,
            ));
        }
        #[cfg(not(debug_assertions))]
        {
            return Err(AppError::ModuleNotFound(manifest.id.clone()));
        }
    }

    // External module execution
    let install_dir = manifest
        .install_dir
        .as_ref()
        .map(PathBuf::from)
        .ok_or_else(|| AppError::Internal(format!("模块 {} 缺少安装目录信息", manifest.id)))?;

    let target = manifest
        .entry
        .as_ref()
        .and_then(|e| e.get("win-x64"))
        .ok_or_else(|| AppError::InvalidParams(format!("模块 {} 未声明 win-x64 入口", manifest.id)))?;

    validate_relative_entry_command(&target.command)?;
    let entry_path = install_dir.join(&target.command);
    if !entry_path.is_file() {
        return Err(AppError::ModuleNotFound(format!(
            "模块入口文件不存在: {}",
            entry_path.to_string_lossy()
        )));
    }

    let title = params
        .get("title")
        .or_else(|| params.get("task_label"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&manifest.name)
        .to_string();

    let params_json = serde_json::to_string(params)?;
    let params_file = std::env::temp_dir().join(format!("hangar-params-{task_id}.json"));
    fs::write(&params_file, params_json.as_bytes())?;

    let mut extra_env = vec![
        ("HANGAR_PARAMS_JSON".to_string(), params_json),
        (
            "HANGAR_PARAMS_FILE".to_string(),
            params_file.to_string_lossy().to_string(),
        ),
        (
            "HANGAR_MODULE_DIR".to_string(),
            install_dir.to_string_lossy().to_string(),
        ),
    ];

    for rt in runtimes {
        if rt.installed {
            match rt.id.as_str() {
                "ffmpeg" => extra_env.push(("HANGAR_FFMPEG_PATH".to_string(), rt.expected_path.clone())),
                "yt-dlp" => extra_env.push(("HANGAR_YTDLP_PATH".to_string(), rt.expected_path.clone())),
                "deno" => extra_env.push(("HANGAR_DENO_PATH".to_string(), rt.expected_path.clone())),
                _ => {}
            }
        }
    }

    let ext = entry_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (program, args) = if cfg!(windows) && (ext == "cmd" || ext == "bat") {
        let mut a = vec!["/C".to_string(), entry_path.to_string_lossy().to_string()];
        a.extend(target.args.clone());
        (PathBuf::from("cmd"), a)
    } else {
        (entry_path, target.args.clone())
    };

    Ok((
        ProcessSpec {
            program,
            args,
            proxy,
            cwd: Some(install_dir),
            extra_env,
            cleanup_files: vec![params_file],
        },
        title,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{create_demo_tgz, extract_and_install_module};
    use crate::config::ProxyConfig;
    use crate::config::resolve_proxy_env;

    #[tokio::test]
    async fn external_demo_tgz_module_executes_with_params_file_and_utf8_stream() {
        let root = std::env::temp_dir().join(format!("hz-ext-mod-{}", uuid::Uuid::new_v4()));
        let tgz_path = root.join("demo-tgz-echo-0.1.0.tgz");
        let modules_dir = root.join("modules");

        create_demo_tgz(&tgz_path).expect("create demo tgz");
        let manifest =
            extract_and_install_module(&tgz_path, &modules_dir, Some("demo-tgz-echo"))
                .expect("extract demo tgz");

        let params = json!({
            "title": "集成测试任务",
            "steps": 2,
            "preset": "verbose",
            "echo_params": true,
            "single_file": "C:\\test\\a.txt",
            "batch_files": ["C:\\test\\1.txt", "C:\\test\\2.txt"],
            "output_dir": "C:\\out"
        });

        let proxy = resolve_proxy_env(&ProxyConfig {
            mode: crate::config::ProxyMode::None,
            url: None,
        });
        let (spec, _title) =
            build_process_spec("task-integ", &manifest, &params, proxy, &[])
                .expect("build spec");
        let params_file_path = spec.cleanup_files[0].clone();
        assert!(params_file_path.exists());

        let outputs = Arc::new(std::sync::Mutex::new(Vec::<StreamOutput>::new()));
        let outputs_cb = outputs.clone();
        let (_tx, rx) = oneshot::channel();
        let outcome = run_process(spec, rx, move |ev| {
            outputs_cb.lock().expect("lock").push(ev);
        })
        .await;

        assert!(!params_file_path.exists(), "temp params file must be cleaned up");
        match outcome {
            ProcessOutcome::Exited { code } => assert_eq!(code, Some(0)),
            other => panic!("expected exit 0, got {other:?}"),
        }

        let items = outputs.lock().expect("lock");
        assert!(
            items.iter().any(|it| matches!(
                it,
                StreamOutput::Worker(WorkerMessage::Result { success: true, .. })
            )),
            "expected result JSON event, got {items:?}"
        );
        assert!(
            items.iter().any(|it| matches!(
                it,
                StreamOutput::Worker(WorkerMessage::Log { message, .. }) if message.contains("batch_files=2")
            )),
            "expected params snapshot echo, got {items:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
