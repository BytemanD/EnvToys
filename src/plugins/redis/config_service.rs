//! Redis 模块配置：默认端口与默认来源；通用存储 / WinSW 配置复用 `core::service_config`。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::core::service_config::ServiceConfig;
use crate::plugins::redis::models::RedisSource;

const KEY_DEFAULT_PORT: &str = "redis.default_port";
const KEY_DEFAULT_SOURCE: &str = "redis.default_source";

/// Redis 默认端口。
pub const DEFAULT_PORT: u16 = 6379;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisConfig {
    pub service: ServiceConfig,
    pub default_port: u16,
    pub default_source: RedisSource,
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            service: ServiceConfig::default(),
            default_port: DEFAULT_PORT,
            default_source: RedisSource::Community,
        }
    }
}

impl RedisConfig {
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
            default_source: db
                .pref_get(KEY_DEFAULT_SOURCE)
                .as_deref()
                .map(RedisSource::from_code)
                .unwrap_or(default.default_source),
        }
    }

    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        self.service.save();
        let _ = db.pref_set(KEY_DEFAULT_PORT, &self.default_port.to_string());
        let _ = db.pref_set(KEY_DEFAULT_SOURCE, self.default_source.code());
    }

    pub fn storage_dir(&self) -> &str {
        &self.service.storage_dir
    }

    pub fn winsw_exe(&self) -> String {
        self.service.winsw_exe_path().to_string_lossy().into_owned()
    }

    pub fn deploy_root_path(&self) -> PathBuf {
        self.service.deploy_root_path()
    }

    pub fn ensure_winsw(&self) -> Result<PathBuf, String> {
        self.service.ensure_winsw()
    }
}
