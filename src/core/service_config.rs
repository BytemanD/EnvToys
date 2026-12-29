//! 应用级通用存储 / 服务运行环境配置：存储目录、WinSW.exe、JAVA_HOME。
//!
//! 跨模块复用，不绑定 Nacos 等具体插件；存储目录用于存放应用数据（如数据库、日志），
//! 服务与插件实际部署在其 `apps` 子目录下（Nacos、JDK、后续数据库服务等）。
//!
//! 配置键演进：`nacos.deploy_root` / `deploy.root` 曾是「部署目录」本身（形如 `xxxx\apps`），
//! 现统一为 `storage.dir`（形如 `xxxx`）；读取旧键时自动剥去末尾的 `apps` 段完成迁移。

use std::path::{Path, PathBuf};

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;

const KEY_STORAGE_DIR: &str = "storage.dir";
const KEY_JAVA_HOME: &str = "service.java_home";
const KEY_GH_PROXY_ENABLED: &str = "service.gh_proxy_enabled";
const KEY_DOWNLOAD_DELETE_IMMEDIATELY: &str = "download.delete_immediately";
const KEY_DOWNLOAD_RETAIN_DAYS: &str = "download.retain_days";

/// 下载包保留时间可选项（天）。
pub const DOWNLOAD_RETAIN_DAY_OPTIONS: &[u32] = &[1, 3, 7, 14, 30];
/// 默认下载包保留时间：1 周。
pub const DEFAULT_DOWNLOAD_RETAIN_DAYS: u32 = 7;

/// 旧「部署目录」键：其值是 `<存储目录>/apps`，迁移为存储目录时需剥去 `apps`。
const LEGACY_DEPLOY_ROOT: &str = "deploy.root";
/// 更早的 Nacos 命名空间遗留键：仅做兼容读取，不回写、不删除。
const LEGACY_NACOS_DEPLOY_ROOT: &str = "nacos.deploy_root";
const LEGACY_JAVA_HOME: &str = "nacos.java_home";

/// 应用级通用存储与服务运行环境配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    /// 应用存储根目录：数据库、日志、服务安装等都位于其下；服务实际部署在 `apps` 子目录。
    pub storage_dir: String,
    /// JDK 目录（写入服务 xml 的 `JAVA_HOME` 环境变量）。
    pub java_home: String,
    /// 是否通过 GitHub 加速镜像下载 GitHub Releases 归档（如 Temurin JDK）。
    pub gh_proxy_enabled: bool,
    /// 安装成功后是否立即删除下载包；关闭时按 `download_retain_days` 保留复用。
    pub download_delete_immediately: bool,
    /// 下载包保留天数（后台按此清理过期文件）。
    pub download_retain_days: u32,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        let root = AppPaths::discover()
            .config_dir()
            .to_string_lossy()
            .into_owned();
        Self {
            storage_dir: root,
            java_home: String::new(),
            gh_proxy_enabled: true,
            download_delete_immediately: false,
            download_retain_days: DEFAULT_DOWNLOAD_RETAIN_DAYS,
        }
    }
}

impl ServiceConfig {
    /// 从默认 SQLite 读取配置；缺失或空值回退默认。旧键仅作兼容回退读取。
    pub fn load() -> Self {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return Self::default();
        };
        Self::load_from(&db)
    }

    /// 从已打开的数据库读取配置（供复用与测试）。
    pub fn load_from(db: &AppDatabase) -> Self {
        let default = Self::default();
        let pick = |new: &str, legacy: &str| -> Option<String> {
            non_empty(db.pref_get(new)).or_else(|| non_empty(db.pref_get(legacy)))
        };
        let storage_dir = non_empty(db.pref_get(KEY_STORAGE_DIR))
            .or_else(|| {
                non_empty(db.pref_get(LEGACY_DEPLOY_ROOT))
                    .or_else(|| non_empty(db.pref_get(LEGACY_NACOS_DEPLOY_ROOT)))
                    .map(storage_dir_from_legacy_deploy_root)
            })
            .unwrap_or(default.storage_dir);
        Self {
            storage_dir,
            java_home: pick(KEY_JAVA_HOME, LEGACY_JAVA_HOME).unwrap_or_default(),
            gh_proxy_enabled: db
                .pref_get(KEY_GH_PROXY_ENABLED)
                .map(|v| parse_bool(&v))
                .unwrap_or(true),
            download_delete_immediately: db
                .pref_get(KEY_DOWNLOAD_DELETE_IMMEDIATELY)
                .map(|v| parse_bool(&v))
                .unwrap_or(false),
            download_retain_days: db
                .pref_get(KEY_DOWNLOAD_RETAIN_DAYS)
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map(|days| days.clamp(1, 365))
                .unwrap_or(DEFAULT_DOWNLOAD_RETAIN_DAYS),
        }
    }

    /// 持久化通用配置到 SQLite（只写新键，遗留键保留不清理）。
    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        self.save_to_db(&db);
    }

    /// 写入指定数据库实例（供测试注入临时库）。
    fn save_to_db(&self, db: &AppDatabase) {
        let _ = db.pref_set(KEY_STORAGE_DIR, &self.storage_dir);
        let _ = db.pref_set(KEY_JAVA_HOME, &self.java_home);
        let _ = db.pref_set(KEY_GH_PROXY_ENABLED, if self.gh_proxy_enabled { "true" } else { "false" });
        let _ = db.pref_set(
            KEY_DOWNLOAD_DELETE_IMMEDIATELY,
            if self.download_delete_immediately { "true" } else { "false" },
        );
        let _ = db.pref_set(KEY_DOWNLOAD_RETAIN_DAYS, &self.download_retain_days.to_string());
    }

    /// 存储目录的 PathBuf 形态。
    pub fn storage_dir_path(&self) -> PathBuf {
        PathBuf::from(&self.storage_dir)
    }

    /// 实际部署目录：`<存储目录>/apps`，各服务 / 模块在其下建独立子目录。
    pub fn deploy_root_path(&self) -> PathBuf {
        self.storage_dir_path().join("apps")
    }

    /// 在线版本目录等临时缓存目录：`<存储目录>/cache`（不使用 APPDATA）。
    pub fn cache_dir_path(&self) -> PathBuf {
        self.storage_dir_path().join("cache")
    }

    /// 在线下载归档与临时下载文件根目录：`<存储目录>/downloads`，其下按模块分子目录。
    pub fn downloads_dir_path(&self) -> PathBuf {
        self.storage_dir_path().join("downloads")
    }

    /// 应用日志目录：`<存储目录>/logs`。
    pub fn logs_dir_path(&self) -> PathBuf {
        self.storage_dir_path().join("logs")
    }

    /// WinSW 可执行文件路径：固定在存储根目录下，缺失时由部署流程自动下载。
    pub fn winsw_exe_path(&self) -> PathBuf {
        self.storage_dir_path().join(crate::core::winsw::WINSW_FILE_NAME)
    }

    /// 确保 WinSW 存在（缺失时按加速偏好下载到存储根目录）。
    pub fn ensure_winsw(&self) -> Result<PathBuf, String> {
        crate::core::winsw::ensure_winsw(&self.storage_dir_path(), self.gh_proxy_enabled)
    }

    /// 服务实际使用的 JAVA_HOME：显式配置优先，其次用户级环境变量（由 JDK 模块写入）。
    pub fn effective_java_home(&self) -> Option<String> {
        let explicit = self.java_home.trim();
        if !explicit.is_empty() {
            return Some(explicit.to_string());
        }
        crate::core::user_env::read_java_home()
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

fn parse_bool(value: &str) -> bool {
    !matches!(value.trim().to_ascii_lowercase().as_str(), "false" | "0" | "no" | "off")
}

/// 旧部署目录形如 `xxxx\apps`；剥去末尾 `apps` 段得到存储目录 `xxxx`。
fn storage_dir_from_legacy_deploy_root(value: String) -> String {
    let trimmed = value.trim().trim_end_matches(['\\', '/']).to_string();
    let path = Path::new(&trimmed);
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("apps"))
    {
        if let Some(parent) = path.parent() {
            return parent.to_string_lossy().into_owned();
        }
    }
    value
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
            "envtoys-svc-cfg-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn deploy_root_adds_apps_layer_above_storage_dir() {
        let mut cfg = ServiceConfig::default();
        cfg.storage_dir = "D:\\EnvToys".into();
        assert_eq!(cfg.storage_dir_path(), PathBuf::from("D:\\EnvToys"));
        assert_eq!(cfg.deploy_root_path(), PathBuf::from("D:\\EnvToys\\apps"));
    }

    #[test]
    fn legacy_deploy_root_migrates_to_storage_dir_without_apps_suffix() {
        assert_eq!(
            storage_dir_from_legacy_deploy_root("D:\\EnvToys\\apps".into()),
            "D:\\EnvToys"
        );
        assert_eq!(
            storage_dir_from_legacy_deploy_root("D:\\EnvToys\\apps\\".into()),
            "D:\\EnvToys"
        );
        assert_eq!(
            storage_dir_from_legacy_deploy_root("D:\\EnvToys".into()),
            "D:\\EnvToys"
        );
    }

    #[test]
    fn roundtrip_persists_to_db_and_new_key_wins() {
        let dir = temp_dir("store");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(KEY_STORAGE_DIR, "D:\\EnvToys").expect("set storage");
        db.pref_set(KEY_JAVA_HOME, "D:\\JDK\\jdk-21").expect("set java");

        // 旧键也写一份：新键存在时必须以新键为准。
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\apps").expect("set legacy root");
        db.pref_set(LEGACY_NACOS_DEPLOY_ROOT, "D:\\Legacy\\nacos").expect("set nacos root");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.storage_dir, "D:\\EnvToys");
        assert_eq!(cfg.deploy_root_path(), PathBuf::from("D:\\EnvToys\\apps"));
        assert_eq!(
            cfg.winsw_exe_path(),
            PathBuf::from("D:\\EnvToys").join(crate::core::winsw::WINSW_FILE_NAME)
        );
        assert_eq!(cfg.java_home, "D:\\JDK\\jdk-21");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_keys_fall_back_when_new_key_missing() {
        let dir = temp_dir("legacy");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\apps").expect("set legacy root");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.storage_dir, "D:\\Legacy");
        assert_eq!(cfg.deploy_root_path(), PathBuf::from("D:\\Legacy\\apps"));
        assert_eq!(cfg.java_home, "D:\\Legacy\\jdk");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gh_proxy_switch_defaults_on_and_roundtrips() {
        let dir = temp_dir("gh-proxy");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        assert!(ServiceConfig::load_from(&db).gh_proxy_enabled);

        let mut cfg = ServiceConfig::load_from(&db);
        cfg.gh_proxy_enabled = false;
        cfg.save_to_db(&db);
        assert!(!ServiceConfig::load_from(&db).gh_proxy_enabled);

        cfg.gh_proxy_enabled = true;
        cfg.save_to_db(&db);
        assert!(ServiceConfig::load_from(&db).gh_proxy_enabled);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn winsw_path_is_derived_from_storage_dir() {
        let mut cfg = ServiceConfig::default();
        cfg.storage_dir = "D:\\EnvToys".into();
        assert_eq!(
            cfg.winsw_exe_path(),
            PathBuf::from("D:\\EnvToys").join(crate::core::winsw::WINSW_FILE_NAME)
        );
    }

    #[test]
    fn cache_dir_is_under_configured_storage_dir() {
        let mut cfg = ServiceConfig::default();
        cfg.storage_dir = "D:\\EnvToys".into();
        assert_eq!(cfg.cache_dir_path(), PathBuf::from("D:\\EnvToys\\cache"));
    }

    #[test]
    fn logs_dir_is_under_configured_storage_dir() {
        let mut cfg = ServiceConfig::default();
        cfg.storage_dir = "D:\\EnvToys".into();
        assert_eq!(cfg.logs_dir_path(), PathBuf::from("D:\\EnvToys\\logs"));
    }
}
