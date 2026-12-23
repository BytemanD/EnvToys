//! MySQL 模块配置：部署端口与通用部署 / 运行环境配置复用 `core::service_config`。
//!
//! 复用统一 SQLite `app_prefs` 键值表，不新建表；空值或非法值回退到默认端口 3306。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::core::service_config::ServiceConfig;

const KEY_DEFAULT_PORT: &str = "mysql.default_port";

/// MySQL 默认端口。
pub const DEFAULT_PORT: u16 = 3306;

/// MySQL 模块配置：模块级部署端口 + 应用级通用服务配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MysqlConfig {
    /// 通用部署 / 运行环境配置（跨模块复用）。
    pub service: ServiceConfig,
    /// 新实例部署端口（默认 3306）。
    pub default_port: u16,
}

impl Default for MysqlConfig {
    fn default() -> Self {
        Self {
            service: ServiceConfig::default(),
            default_port: DEFAULT_PORT,
        }
    }
}

impl MysqlConfig {
    /// 从 SQLite 读取配置；缺失或非法回退默认。
    pub fn load() -> Self {
        let default = Self::default();
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return default;
        };
        Self {
            service: ServiceConfig::load_from(&db),
            default_port: db
                .pref_get(KEY_DEFAULT_PORT)
                .and_then(|v| v.trim().parse::<u16>().ok())
                .filter(|p| *p > 0)
                .unwrap_or(default.default_port),
        }
    }

    /// 持久化配置到 SQLite。
    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        self.service.save();
        let _ = db.pref_set(KEY_DEFAULT_PORT, &self.default_port.to_string());
    }

    /// 通用服务配置（只读）。
    pub fn service_config(&self) -> &ServiceConfig {
        &self.service
    }

    /// 存储目录（服务实际部署在其 `apps` 子目录下）。
    pub fn storage_dir(&self) -> &str {
        &self.service.storage_dir
    }

    /// WinSW.exe 路径。
    pub fn winsw_exe(&self) -> &str {
        &self.service.winsw_exe
    }

    /// 服务部署目录（`<存储目录>/apps`）的 PathBuf 形态。
    pub fn deploy_root_path(&self) -> PathBuf {
        self.service.deploy_root_path()
    }

    /// 必备配置是否齐全（WinSW 为空时不执行部署）。
    pub fn missing_required(&self) -> Option<&'static str> {
        if self.service.winsw_exe.trim().is_empty() {
            return Some("未配置 WinSW.exe 路径");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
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
            "envtoys-mysql-cfg-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn default_port_falls_back_on_invalid_values() {
        let dir = temp_dir("fallback");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        assert_eq!(DEFAULT_PORT, 3306);
        db.pref_set(KEY_DEFAULT_PORT, "").expect("set empty");
        assert_eq!(
            db.pref_get(KEY_DEFAULT_PORT)
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p > 0)
                .unwrap_or(DEFAULT_PORT),
            3306
        );
        db.pref_set(KEY_DEFAULT_PORT, "0").expect("set zero");
        assert_eq!(
            db.pref_get(KEY_DEFAULT_PORT)
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p > 0)
                .unwrap_or(DEFAULT_PORT),
            3306
        );
        db.pref_set(KEY_DEFAULT_PORT, "3307").expect("set 3307");
        assert_eq!(
            db.pref_get(KEY_DEFAULT_PORT)
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|p| *p > 0)
                .unwrap_or(DEFAULT_PORT),
            3307
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_required_reports_winsw_only() {
        let mut cfg = MysqlConfig::default();
        assert_eq!(cfg.missing_required(), Some("未配置 WinSW.exe 路径"));
        cfg.service.winsw_exe = "winsw.exe".into();
        assert_eq!(cfg.missing_required(), None, "MySQL 不依赖 JAVA_HOME");
    }
}
