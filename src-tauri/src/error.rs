use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 解析或序列化错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("配置无效: {0}")]
    Config(String),
    #[error("任务不存在: {0}")]
    TaskNotFound(String),
    #[error("模块不存在: {0}")]
    ModuleNotFound(String),
    #[error("参数无效: {0}")]
    InvalidParams(String),
    #[error("网络请求失败: {0}")]
    Network(String),
    #[error("完整性校验失败: {0}")]
    Checksum(String),
    #[error("模块包解析或安装失败: {0}")]
    Archive(String),
    #[error("操作冲突: {0}")]
    Conflict(String),
    #[error("内部错误: {0}")]
    Internal(String),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;
