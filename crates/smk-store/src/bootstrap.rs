//! 工作区引导配置（`bootstrap.json`）与目录布局管理。

use crate::error::StoreError;
use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode};
use std::fs;
use std::path::{Path, PathBuf};

/// 引导配置文件结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapConfig {
    /// 用户工作区根目录
    pub workspace_dir: PathBuf,
}

/// 应用核心目录与文件路径集合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// `bootstrap.json` 路径
    pub bootstrap_file: PathBuf,
    /// 工作区根目录
    pub workspace_dir: PathBuf,
    /// `catalog.sqlite` 路径
    pub catalog_db: PathBuf,
    /// `tiles/` 目录
    pub tiles_dir: PathBuf,
    /// `grids/` 目录
    pub grids_dir: PathBuf,
    /// `exports/` 目录
    pub exports_dir: PathBuf,
    /// `logs/` 目录
    pub logs_dir: PathBuf,
}

impl AppPaths {
    /// 根据指定工作区路径构建 [`AppPaths`]（并补齐目录）。
    pub fn from_workspace(
        bootstrap_file: PathBuf,
        workspace_dir: PathBuf,
    ) -> Result<Self, StoreError> {
        let paths = Self {
            bootstrap_file,
            catalog_db: workspace_dir.join("catalog.sqlite"),
            tiles_dir: workspace_dir.join("tiles"),
            grids_dir: workspace_dir.join("grids"),
            exports_dir: workspace_dir.join("exports"),
            logs_dir: workspace_dir.join("logs"),
            workspace_dir,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    /// 自动补齐工作区下各子目录。
    pub fn ensure_dirs(&self) -> Result<(), StoreError> {
        fs::create_dir_all(&self.workspace_dir)?;
        fs::create_dir_all(&self.tiles_dir)?;
        fs::create_dir_all(&self.grids_dir)?;
        fs::create_dir_all(&self.exports_dir)?;
        fs::create_dir_all(&self.logs_dir)?;
        Ok(())
    }
}

/// 默认引导配置文件位置：`%APPDATA%\SparrowMapKit\bootstrap.json`。
pub fn default_bootstrap_file() -> Result<PathBuf, StoreError> {
    let base =
        BaseDirs::new().ok_or_else(|| AppError::new(ErrorCode::Io, "无法定位系统应用配置目录"))?;
    Ok(base
        .config_dir()
        .join("SparrowMapKit")
        .join("bootstrap.json"))
}

/// 默认工作区路径：`%USERPROFILE%\Documents\SparrowMapKit`。
pub fn default_workspace_dir() -> Result<PathBuf, StoreError> {
    let base =
        BaseDirs::new().ok_or_else(|| AppError::new(ErrorCode::Io, "无法定位用户文档目录"))?;
    let docs = base.home_dir().join("Documents").join("SparrowMapKit");
    Ok(docs)
}

/// 读取或首次初始化引导配置，并创建完整工作区目录树。
pub fn load_or_init_paths(override_workspace: Option<&Path>) -> Result<AppPaths, StoreError> {
    let bootstrap_file = default_bootstrap_file()?;
    load_or_init_paths_at(&bootstrap_file, override_workspace)
}

/// 在指定 `bootstrap_file` 位置读取或初始化工作区路径（便于测试）。
pub fn load_or_init_paths_at(
    bootstrap_file: &Path,
    override_workspace: Option<&Path>,
) -> Result<AppPaths, StoreError> {
    if let Some(ws) = override_workspace {
        return AppPaths::from_workspace(bootstrap_file.to_path_buf(), ws.to_path_buf());
    }

    let workspace_dir = if bootstrap_file.exists() {
        let text = fs::read_to_string(bootstrap_file)?;
        let cfg: BootstrapConfig = serde_json::from_str(&text)?;
        cfg.workspace_dir
    } else {
        let def = default_workspace_dir()?;
        write_bootstrap_config(bootstrap_file, &def)?;
        def
    };

    AppPaths::from_workspace(bootstrap_file.to_path_buf(), workspace_dir)
}

/// 校验新工作区可写，然后更新 `bootstrap.json`（修改后需重启应用生效）。
pub fn set_workspace_dir(bootstrap_file: &Path, dir: &Path) -> Result<(), StoreError> {
    fs::create_dir_all(dir)?;
    let probe = dir.join(".smk_write_probe");
    fs::write(&probe, b"ok").map_err(|e| {
        AppError::new(ErrorCode::InvalidArgument, "所选工作区目录不可写").with_detail(e.to_string())
    })?;
    let _ = fs::remove_file(&probe);

    write_bootstrap_config(bootstrap_file, dir)?;
    Ok(())
}

fn write_bootstrap_config(bootstrap_file: &Path, workspace_dir: &Path) -> Result<(), StoreError> {
    if let Some(parent) = bootstrap_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let cfg = BootstrapConfig {
        workspace_dir: workspace_dir.to_path_buf(),
    };
    let json = serde_json::to_string_pretty(&cfg)?;
    fs::write(bootstrap_file, json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_creates_dirs_and_persists_workspace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bootstrap = dir.path().join("cfg/bootstrap.json");
        let ws = dir.path().join("ws");

        let paths = load_or_init_paths_at(&bootstrap, Some(&ws)).expect("init");
        assert!(paths.tiles_dir.is_dir());
        assert!(paths.logs_dir.is_dir());

        let ws2 = dir.path().join("ws2");
        set_workspace_dir(&bootstrap, &ws2).expect("set workspace");
        let loaded = load_or_init_paths_at(&bootstrap, None).expect("reload");
        assert_eq!(loaded.workspace_dir, ws2);
    }
}
