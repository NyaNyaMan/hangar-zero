use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::AppResult;

pub const APP_DIR_NAME: &str = "HangarZero";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPaths {
    pub root_dir: PathBuf,
    pub runtimes_dir: PathBuf,
    pub modules_dir: PathBuf,
    pub config_path: PathBuf,
}

impl AppPaths {
    pub fn from_root(root_dir: PathBuf) -> Self {
        let runtimes_dir = root_dir.join("runtimes");
        let modules_dir = root_dir.join("modules");
        let config_path = root_dir.join("config.json");
        Self {
            root_dir,
            runtimes_dir,
            modules_dir,
            config_path,
        }
    }

    pub fn ensure_dirs(&self) -> AppResult<()> {
        fs::create_dir_all(&self.root_dir)?;
        fs::create_dir_all(&self.runtimes_dir)?;
        fs::create_dir_all(&self.modules_dir)?;
        Ok(())
    }

    pub fn resolve_and_init() -> AppResult<Self> {
        let base_dir = dirs::data_local_dir().unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join("data")))
                .unwrap_or_else(|| PathBuf::from("data"))
        });

        let paths = Self::from_root(base_dir.join(APP_DIR_NAME));
        paths.ensure_dirs()?;
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_root_creates_expected_subdirectories() {
        let temp_root = std::env::temp_dir().join(format!("hangar-zero-paths-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths::from_root(temp_root.clone());
        paths.ensure_dirs().expect("should create directories");

        assert!(paths.root_dir.is_dir());
        assert!(paths.runtimes_dir.is_dir());
        assert!(paths.modules_dir.is_dir());
        assert_eq!(paths.config_path, temp_root.join("config.json"));

        let _ = fs::remove_dir_all(&temp_root);
    }
}
