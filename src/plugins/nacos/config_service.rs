//! Nacos 模块配置：鉴权三项（模块级），通用部署 / 运行环境配置复用 `core::service_config`。
//!
//! 复用统一 SQLite `app_prefs` 键值表，不新建表；空值回退到默认配置。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::core::service_config::ServiceConfig;

const KEY_AUTH_IDENTITY_KEY: &str = "nacos.auth.identity_key";
const KEY_AUTH_IDENTITY_VALUE: &str = "nacos.auth.identity_value";
const KEY_AUTH_TOKEN_SECRET: &str = "nacos.auth.token_secret";

/// 鉴权默认值：留空回退到这组默认配置。
pub const DEFAULT_AUTH_IDENTITY_KEY: &str = "nacos";
pub const DEFAULT_AUTH_IDENTITY_VALUE: &str = "nacos";
pub const DEFAULT_AUTH_TOKEN_SECRET: &str =
    "VGhpc0lzTXlDdXN0b21TZWNyZXRLZXkwMTIzNDU2Nzg=";

/// Nacos 模块配置：模块级鉴权三项 + 应用级通用服务配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NacosConfig {
    /// 通用部署 / 运行环境配置（跨模块复用）。
    pub service: ServiceConfig,
    /// 服务身份 key（`nacos.core.auth.server.identity.key`）。
    pub auth_identity_key: String,
    /// 服务身份 value（`nacos.core.auth.server.identity.value`）。
    pub auth_identity_value: String,
    /// 令牌密钥（`nacos.plugin.auth.nacos.token.secret.key`，Base64）。
    pub auth_token_secret: String,
}

impl Default for NacosConfig {
    fn default() -> Self {
        Self {
            service: ServiceConfig::default(),
            auth_identity_key: DEFAULT_AUTH_IDENTITY_KEY.to_string(),
            auth_identity_value: DEFAULT_AUTH_IDENTITY_VALUE.to_string(),
            auth_token_secret: DEFAULT_AUTH_TOKEN_SECRET.to_string(),
        }
    }
}

impl NacosConfig {
    /// 从 SQLite 读取配置；缺失或空值回退默认。
    pub fn load() -> Self {
        let default = Self::default();
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return default;
        };
        Self {
            service: ServiceConfig::load_from(&db),
            auth_identity_key: non_empty(db.pref_get(KEY_AUTH_IDENTITY_KEY))
                .unwrap_or(default.auth_identity_key),
            auth_identity_value: non_empty(db.pref_get(KEY_AUTH_IDENTITY_VALUE))
                .unwrap_or(default.auth_identity_value),
            auth_token_secret: non_empty(db.pref_get(KEY_AUTH_TOKEN_SECRET))
                .unwrap_or(default.auth_token_secret),
        }
    }

    /// 持久化配置到 SQLite。
    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        self.service.save();
        let _ = db.pref_set(KEY_AUTH_IDENTITY_KEY, &self.auth_identity_key);
        let _ = db.pref_set(KEY_AUTH_IDENTITY_VALUE, &self.auth_identity_value);
        let _ = db.pref_set(KEY_AUTH_TOKEN_SECRET, &self.auth_token_secret);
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

    /// JDK 目录。
    pub fn java_home(&self) -> &str {
        &self.service.java_home
    }

    /// 服务部署目录（`<存储目录>/apps`）的 PathBuf 形态。
    pub fn deploy_root_path(&self) -> PathBuf {
        self.service.deploy_root_path()
    }

    /// 必备配置是否齐全（WinSW 与 JAVA_HOME 为空时不执行安装 / 部署）。
    pub fn missing_required(&self) -> Option<&'static str> {
        self.service.missing_required()
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::path::PathBuf;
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
            "envtoys-nacos-cfg-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn config_roundtrip_persists_to_db() {
        let dir = temp_dir("store");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(KEY_AUTH_IDENTITY_KEY, "my-key").expect("set auth key");
        db.pref_set(KEY_AUTH_IDENTITY_VALUE, "my-value").expect("set auth value");
        db.pref_set(KEY_AUTH_TOKEN_SECRET, "c2VjcmV0MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0NTY3ODk=")
            .expect("set secret");

        assert_eq!(db.pref_get(KEY_AUTH_IDENTITY_KEY).expect("auth key"), "my-key");
        assert_eq!(db.pref_get(KEY_AUTH_IDENTITY_VALUE).expect("auth value"), "my-value");
        assert!(db.pref_get(KEY_AUTH_TOKEN_SECRET).expect("secret").starts_with("c2Vj"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_auth_values_fall_back_to_defaults() {
        let cfg = NacosConfig::default();
        assert_eq!(cfg.auth_identity_key, DEFAULT_AUTH_IDENTITY_KEY);
        assert_eq!(cfg.auth_identity_value, DEFAULT_AUTH_IDENTITY_VALUE);
        assert_eq!(cfg.auth_token_secret, DEFAULT_AUTH_TOKEN_SECRET);
    }

    #[test]
    fn missing_required_reports_first_missing() {
        let mut cfg = NacosConfig::default();
        cfg.service.winsw_exe = String::new();
        cfg.service.java_home = String::new();
        assert_eq!(cfg.missing_required(), Some("未配置 WinSW.exe 路径"));

        cfg.service.winsw_exe = "winsw.exe".into();
        assert_eq!(cfg.missing_required(), Some("未配置 JAVA_HOME 目录"));

        cfg.service.java_home = "jdk".into();
        assert_eq!(cfg.missing_required(), None);
    }
}
