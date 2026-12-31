//! RabbitMQ 模块配置：默认 AMQP 端口；通用存储 / WinSW 配置复用 `core::service_config`。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::core::service_config::ServiceConfig;

const KEY_DEFAULT_PORT: &str = "rabbitmq.default_port";

/// RabbitMQ 默认 AMQP 端口。
pub const DEFAULT_PORT: u16 = 5672;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RabbitConfig {
    pub service: ServiceConfig,
    pub default_port: u16,
}

impl Default for RabbitConfig {
    fn default() -> Self {
        Self {
            service: ServiceConfig::default(),
            default_port: DEFAULT_PORT,
        }
    }
}

impl RabbitConfig {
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

    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        self.service.save();
        let _ = db.pref_set(KEY_DEFAULT_PORT, &self.default_port.to_string());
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

    /// 共享 Erlang/OTP 运行时目录：`<存储目录>/apps/rabbitmq/runtime/otp-<版本>`。
    pub fn erlang_dir(&self, version: &str) -> PathBuf {
        self.deploy_root_path()
            .join("rabbitmq")
            .join("runtime")
            .join(format!("otp-{version}"))
    }

    /// 共享 Erlang/OTP 运行时是否已就绪。
    pub fn erlang_ready(&self) -> bool {
        self.erlang_dir(crate::plugins::rabbitmq::feed::ERLANG_VERSION)
            .join("bin")
            .join("erl.exe")
            .is_file()
    }
}
