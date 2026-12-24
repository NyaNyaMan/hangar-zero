use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
#[cfg(any(debug_assertions, test))]
use serde_json::json;
use serde_json::Value;

use crate::error::{AppError, AppResult};
use crate::paths::AppPaths;

pub const BUILTIN_MOCK_MODULE_ID: &str = "builtin-mock-runner";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkScope {
    Offline,
    Cn,
    Global,
}

impl Default for NetworkScope {
    fn default() -> Self {
        Self::Offline
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectOption {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldType {
    Text,
    Number,
    Select,
    #[serde(alias = "boolean")]
    Checkbox,
    File,
    Files,
    Directory,
    Path,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathMode {
    File,
    Directory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSchemaField {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: FieldType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default)]
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<SelectOption>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<PathMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleEntryTarget {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub network_scope: NetworkScope,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub requires_runtimes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<HashMap<String, ModuleEntryTarget>>,
    #[serde(default)]
    pub ui_schema: Vec<UiSchemaField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
}

fn default_category() -> String {
    "utility".to_string()
}

pub fn validate_module_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn validate_relative_entry_command(command: &str) -> AppResult<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(AppError::Archive("entry command 不能为空".to_string()));
    }
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::Archive(format!(
                    "entry command 不允许越界路径: {trimmed}"
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn validate_manifest(manifest: &ModuleManifest) -> AppResult<()> {
    if !validate_module_id(&manifest.id) {
        return Err(AppError::Archive(format!(
            "非法的模块 id '{}'（仅允许小写字母、数字、- 和 _）",
            manifest.id
        )));
    }
    if manifest.name.trim().is_empty() {
        return Err(AppError::Archive("manifest.json 缺少 name".to_string()));
    }
    semver::Version::parse(manifest.version.trim()).map_err(|e| {
        AppError::Archive(format!(
            "manifest.json 版本号 '{}' 不符合 SemVer 规范: {e}",
            manifest.version
        ))
    })?;

    if let Some(entries) = &manifest.entry {
        if let Some(target) = entries.get("win-x64") {
            validate_relative_entry_command(&target.command)?;
        }
    }
    Ok(())
}

#[cfg(any(debug_assertions, test))]
pub fn builtin_mock_module() -> ModuleManifest {
    ModuleManifest {
        id: BUILTIN_MOCK_MODULE_ID.to_string(),
        name: "链路自检（本地 Mock 子进程）".to_string(),
        version: "0.1.0".to_string(),
        description: "启动真实无窗口子进程输出 JSON-Lines 进度流，用于验证自定义表单、实时进度、日志零重复、代理透传与强制终止。".to_string(),
        category: "diagnostic".to_string(),
        network_scope: NetworkScope::Offline,
        builtin: true,
        requires_runtimes: Vec::new(),
        entry: None,
        install_dir: None,
        ui_schema: vec![
            UiSchemaField {
                key: "task_label".to_string(),
                label: "任务名称".to_string(),
                field_type: FieldType::Text,
                description: Some("显示在任务队列中的自定义标题".to_string()),
                placeholder: Some("例如：链路自检任务".to_string()),
                default: Some(json!("链路自检任务")),
                required: true,
                min: None,
                max: None,
                step: None,
                options: None,
                mode: None,
                accept: None,
            },
            UiSchemaField {
                key: "steps".to_string(),
                label: "模拟步数".to_string(),
                field_type: FieldType::Number,
                description: Some("范围 5–100，每步向 stdout 推送一条 JSON 进度事件".to_string()),
                placeholder: None,
                default: Some(json!(20)),
                required: true,
                min: Some(5.0),
                max: Some(100.0),
                step: Some(1.0),
                options: None,
                mode: None,
                accept: None,
            },
            UiSchemaField {
                key: "interval_ms".to_string(),
                label: "步进间隔 (ms)".to_string(),
                field_type: FieldType::Number,
                description: Some("增大间隔便于观察实时进度条与测试手动中止".to_string()),
                placeholder: None,
                default: Some(json!(250)),
                required: true,
                min: Some(50.0),
                max: Some(2000.0),
                step: Some(50.0),
                options: None,
                mode: None,
                accept: None,
            },
            UiSchemaField {
                key: "scenario".to_string(),
                label: "执行场景".to_string(),
                field_type: FieldType::Select,
                description: Some("切换正常完成、60% 失败退出或混合日志输出".to_string()),
                placeholder: None,
                default: Some(json!("normal")),
                required: true,
                min: None,
                max: None,
                step: None,
                options: Some(vec![
                    SelectOption {
                        label: "正常完成".to_string(),
                        value: "normal".to_string(),
                    },
                    SelectOption {
                        label: "60% 处模拟失败".to_string(),
                        value: "fail_midway".to_string(),
                    },
                    SelectOption {
                        label: "混合普通文本与 stderr 日志".to_string(),
                        value: "verbose_logs".to_string(),
                    },
                ]),
                mode: None,
                accept: None,
            },
            UiSchemaField {
                key: "sample_path".to_string(),
                label: "示例目录（可选）".to_string(),
                field_type: FieldType::Directory,
                description: Some("用于验证原生目录选择器与等宽路径展示，不会写入任何文件".to_string()),
                placeholder: Some("未选择".to_string()),
                default: Some(json!("")),
                required: false,
                min: None,
                max: None,
                step: None,
                options: None,
                mode: Some(PathMode::Directory),
                accept: None,
            },
            UiSchemaField {
                key: "echo_proxy".to_string(),
                label: "输出代理环境变量快照".to_string(),
                field_type: FieldType::Checkbox,
                description: Some("在日志中打印子进程实际接收到的 HTTP_PROXY / HTTPS_PROXY / ALL_PROXY".to_string()),
                placeholder: None,
                default: Some(json!(true)),
                required: false,
                min: None,
                max: None,
                step: None,
                options: None,
                mode: None,
                accept: None,
            },
        ],
    }
}

pub fn list_installed_modules(paths: &AppPaths) -> Vec<ModuleManifest> {
    let mut external = Vec::new();
    if let Ok(entries) = fs::read_dir(&paths.modules_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let manifest_path = dir.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(mut manifest) = serde_json::from_str::<ModuleManifest>(&raw) else {
                continue;
            };
            if validate_manifest(&manifest).is_err() {
                continue;
            }
            manifest.builtin = false;
            manifest.install_dir = Some(dir.to_string_lossy().to_string());
            external.push(manifest);
        }
    }

    external.sort_by(|a, b| a.id.cmp(&b.id));
    #[cfg(debug_assertions)]
    {
        let mut all = vec![builtin_mock_module()];
        all.extend(external);
        all
    }
    #[cfg(not(debug_assertions))]
    {
        external
    }
}

pub fn uninstall_module(paths: &AppPaths, module_id: &str) -> AppResult<()> {
    if module_id == BUILTIN_MOCK_MODULE_ID {
        return Err(AppError::Conflict("内置自检模块不允许卸载".to_string()));
    }
    if !validate_module_id(module_id) {
        return Err(AppError::InvalidParams(format!("非法模块 id: {module_id}")));
    }

    let target_dir = paths.modules_dir.join(module_id);
    if !target_dir.exists() {
        return Err(AppError::ModuleNotFound(module_id.to_string()));
    }

    fs::remove_dir_all(&target_dir)?;
    Ok(())
}
