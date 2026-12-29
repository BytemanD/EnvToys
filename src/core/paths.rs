//! Application configuration path discovery.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const APP_DIR_NAME: &str = "envtoys";
const UI_MODULES_FILE: &str = "ui-modules.json";
const PIP_ENVS_FILE: &str = "pip-envs.json";
const DB_FILE: &str = "envtoys.db";

#[derive(Debug, Clone)]
pub struct AppPaths {
    config_dir: PathBuf,
}

impl AppPaths {
    /// Resolve the platform config directory for the application and ensure it exists.
    ///
    /// - Windows: `%APPDATA%\envtoys`, falling back to `%USERPROFILE%\AppData\Roaming\envtoys`.
    /// - Other platforms: `$XDG_CONFIG_HOME/envtoys`, falling back to `$HOME/.config/envtoys`.
    pub fn discover() -> Self {
        let dir = default_config_base().join(APP_DIR_NAME);
        let _ = fs::create_dir_all(&dir);
        Self { config_dir: dir }
    }

    /// Build paths rooted at an explicit config directory (creating it if needed).
    pub fn from_config_dir(dir: impl Into<PathBuf>) -> Self {
        let config_dir = dir.into();
        let _ = fs::create_dir_all(&config_dir);
        Self { config_dir }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn config_file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }

    /// SQLite 数据库文件路径（环境列表、模块偏好、应用偏好统一落此文件）。
    pub fn db_file(&self) -> PathBuf {
        self.config_file(DB_FILE)
    }

    /// 旧版 JSON 备份路径（仅用于一次性兼容迁移）。
    pub fn module_prefs_file(&self) -> PathBuf {
        self.config_file(UI_MODULES_FILE)
    }

    /// 旧版 JSON 备份路径（仅用于一次性兼容迁移）。
    pub fn pip_envs_file(&self) -> PathBuf {
        self.config_file(PIP_ENVS_FILE)
    }

    /// 日志目录（应用数据目录下的 `logs/`）。
    pub fn logs_dir(&self) -> PathBuf {
        self.config_dir.join("logs")
    }
}

/// 在系统文件管理器中打开目录；目录不存在时先创建，再交给系统默认程序打开。
pub fn open_in_explorer(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|err| format!("创建目录失败：{err}"))?;
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(not(windows))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map_err(|err| format!("打开目录失败：{err}"))?;
    Ok(())
}

#[cfg(windows)]
fn default_config_base() -> PathBuf {
    if let Some(appdata) = non_empty_env("APPDATA") {
        return PathBuf::from(appdata);
    }
    let home = non_empty_env("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("AppData").join("Roaming")
}

#[cfg(not(windows))]
fn default_config_base() -> PathBuf {
    if let Some(xdg) = non_empty_env("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg);
    }
    let home = non_empty_env("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config")
}

fn non_empty_env(key: &str) -> Option<std::ffi::OsString> {
    env::var_os(key).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-paths-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn config_file_names_match_kotlin_store() {
        let root = temp_dir("names");
        let paths = AppPaths::from_config_dir(root.join("nested"));
        assert!(paths.config_dir().is_dir());
        assert_eq!(paths.config_file("other.json"), paths.config_dir().join("other.json"));
        assert_eq!(paths.db_file().file_name().unwrap(), "envtoys.db");
        assert_eq!(paths.db_file().parent().unwrap(), paths.config_dir());
        assert_eq!(paths.module_prefs_file().file_name().unwrap(), "ui-modules.json");
        assert_eq!(paths.pip_envs_file().file_name().unwrap(), "pip-envs.json");
        assert_eq!(paths.module_prefs_file().parent().unwrap(), paths.config_dir());
        assert_eq!(paths.pip_envs_file().parent().unwrap(), paths.config_dir());
        assert_eq!(paths.logs_dir().parent().unwrap(), paths.config_dir());
        assert_eq!(paths.logs_dir().file_name().unwrap(), "logs");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_creates_envtoys_directory() {
        let paths = AppPaths::discover();
        assert_eq!(paths.config_dir().file_name().unwrap(), APP_DIR_NAME);
        assert!(paths.config_dir().is_dir());
        #[cfg(windows)]
        assert_eq!(
            paths.config_dir().parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
            Some("Roaming")
        );
        #[cfg(not(windows))]
        assert_eq!(
            paths.config_dir().parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
            Some(".config")
        );
    }
}
