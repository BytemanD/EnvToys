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
const KEY_WINSW_EXE: &str = "service.winsw_exe";
const KEY_JAVA_HOME: &str = "service.java_home";
const KEY_GH_PROXY_ENABLED: &str = "service.gh_proxy_enabled";

/// 旧「部署目录」键：其值是 `<存储目录>/apps`，迁移为存储目录时需剥去 `apps`。
const LEGACY_DEPLOY_ROOT: &str = "deploy.root";
/// 更早的 Nacos 命名空间遗留键：仅做兼容读取，不回写、不删除。
const LEGACY_NACOS_DEPLOY_ROOT: &str = "nacos.deploy_root";
const LEGACY_WINSW_EXE: &str = "nacos.winsw_exe";
const LEGACY_JAVA_HOME: &str = "nacos.java_home";

/// 应用级通用存储与服务运行环境配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    /// 应用存储根目录：数据库、日志、服务安装等都位于其下；服务实际部署在 `apps` 子目录。
    pub storage_dir: String,
    /// WinSW.exe 可执行文件路径。
    pub winsw_exe: String,
    /// JDK 目录（写入服务 xml 的 `JAVA_HOME` 环境变量）。
    pub java_home: String,
    /// 是否通过 GitHub 加速镜像下载 GitHub Releases 归档（如 Temurin JDK）。
    pub gh_proxy_enabled: bool,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        let root = AppPaths::discover()
            .config_dir()
            .to_string_lossy()
            .into_owned();
        Self {
            storage_dir: root,
            winsw_exe: String::new(),
            java_home: String::new(),
            gh_proxy_enabled: true,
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
            winsw_exe: pick(KEY_WINSW_EXE, LEGACY_WINSW_EXE).unwrap_or_default(),
            java_home: pick(KEY_JAVA_HOME, LEGACY_JAVA_HOME).unwrap_or_default(),
            gh_proxy_enabled: db
                .pref_get(KEY_GH_PROXY_ENABLED)
                .map(|v| parse_bool(&v))
                .unwrap_or(true),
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
        let _ = db.pref_set(KEY_WINSW_EXE, &self.winsw_exe);
        let _ = db.pref_set(KEY_JAVA_HOME, &self.java_home);
        let _ = db.pref_set(KEY_GH_PROXY_ENABLED, if self.gh_proxy_enabled { "true" } else { "false" });
    }

    /// 存储目录的 PathBuf 形态。
    pub fn storage_dir_path(&self) -> PathBuf {
        PathBuf::from(&self.storage_dir)
    }

    /// 实际部署目录：`<存储目录>/apps`，各服务 / 模块在其下建独立子目录。
    pub fn deploy_root_path(&self) -> PathBuf {
        self.storage_dir_path().join("apps")
    }

    /// 必备配置是否齐全（WinSW 与 JAVA_HOME 为空时不执行安装 / 部署）。
    pub fn missing_required(&self) -> Option<&'static str> {
        if self.winsw_exe.trim().is_empty() {
            Some("未配置 WinSW.exe 路径")
        } else if self.java_home.trim().is_empty() {
            Some("未配置 JAVA_HOME 目录")
        } else {
            None
        }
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
        db.pref_set(KEY_WINSW_EXE, "D:\\Tools\\WinSW.exe").expect("set winsw");
        db.pref_set(KEY_JAVA_HOME, "D:\\JDK\\jdk-21").expect("set java");

        // 旧键也写一份：新键存在时必须以新键为准。
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\apps").expect("set legacy root");
        db.pref_set(LEGACY_NACOS_DEPLOY_ROOT, "D:\\Legacy\\nacos").expect("set nacos root");
        db.pref_set(LEGACY_WINSW_EXE, "D:\\Legacy\\WinSW.exe").expect("set legacy winsw");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.storage_dir, "D:\\EnvToys");
        assert_eq!(cfg.deploy_root_path(), PathBuf::from("D:\\EnvToys\\apps"));
        assert_eq!(cfg.winsw_exe, "D:\\Tools\\WinSW.exe");
        assert_eq!(cfg.java_home, "D:\\JDK\\jdk-21");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_keys_fall_back_when_new_key_missing() {
        let dir = temp_dir("legacy");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\apps").expect("set legacy root");
        db.pref_set(LEGACY_WINSW_EXE, "D:\\Legacy\\WinSW.exe").expect("set legacy winsw");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.storage_dir, "D:\\Legacy");
        assert_eq!(cfg.deploy_root_path(), PathBuf::from("D:\\Legacy\\apps"));
        assert_eq!(cfg.winsw_exe, "D:\\Legacy\\WinSW.exe");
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
    fn missing_required_reports_first_missing() {
        let mut cfg = ServiceConfig::default();
        cfg.winsw_exe = String::new();
        cfg.java_home = String::new();
        assert_eq!(cfg.missing_required(), Some("未配置 WinSW.exe 路径"));

        cfg.winsw_exe = "winsw.exe".into();
        assert_eq!(cfg.missing_required(), Some("未配置 JAVA_HOME 目录"));

        cfg.java_home = "C:\\jdk".into();
        assert_eq!(cfg.missing_required(), None);
    }
}
