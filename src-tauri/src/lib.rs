pub mod archive;
pub mod commands;
pub mod config;
pub mod constants;
pub mod downloader;
pub mod error;
#[cfg(any(debug_assertions, test))]
pub mod mock_worker;
pub mod module;
pub mod paths;
pub mod registry;
pub mod runtime;
pub mod task;

use std::sync::Arc;

use tokio::sync::RwLock;

use crate::config::AppConfig;
use crate::paths::AppPaths;
use crate::registry::RegistryProbeResult;
use crate::task::TaskManager;

pub struct AppState {
    pub paths: AppPaths,
    pub config: Arc<RwLock<AppConfig>>,
    pub task_manager: TaskManager,
    pub active_registry_source: Arc<RwLock<Option<RegistryProbeResult>>>,
}

pub fn run() {
    let paths = AppPaths::resolve_and_init().expect("failed to initialize app directories");
    let cfg = config::load_or_init(&paths).unwrap_or_default();
    let max_concurrent = cfg.max_concurrent_tasks;

    let state = AppState {
        paths,
        config: Arc::new(RwLock::new(cfg)),
        task_manager: TaskManager::new(max_concurrent),
        active_registry_source: Arc::new(RwLock::new(None)),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::config::get_app_paths,
            commands::config::get_app_version,
            commands::config::get_config,
            commands::config::save_config,
            commands::config::get_active_registry_source,
            commands::config::test_registry_connectivity,
            commands::config::check_updates,
            commands::config::download_and_install_app_update,
            commands::config::get_runtime_statuses,
            commands::config::set_runtime_path,
            commands::config::install_runtime,
            commands::config::import_local_runtime,
            commands::config::update_yt_dlp,
            commands::module::list_installed_modules,
            commands::module::fetch_registry,
            commands::module::install_module_from_registry,
            commands::module::import_local_module,
            commands::module::uninstall_module,
            commands::task::submit_task,
            commands::task::cancel_task,
            commands::task::list_tasks,
            commands::task::clear_finished_tasks,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Hangar Zero");
}
