//! 应用级通用部署 / 服务运行环境配置：部署根目录、WinSW.exe、JAVA_HOME。
//!
//! 跨模块复用，不绑定 Nacos 等具体插件；后续其他服务部署模块从这里读取与保存。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;

const KEY_DEPLOY_ROOT: &str = "deploy.root";
const KEY_WINSW_EXE: &str = "service.winsw_exe";
const KEY_JAVA_HOME: &str = "service.java_home";

/// 旧 Nacos 命名空间遗留键：仅做兼容读取，不回写、不删除。
const LEGACY_DEPLOY_ROOT: &str = "nacos.deploy_root";
const LEGACY_WINSW_EXE: &str = "nacos.winsw_exe";
const LEGACY_JAVA_HOME: &str = "nacos.java_home";

/// 通用服务运行环境配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConfig {
    /// 各服务版本解压到该目录下的独立子目录。
    pub deploy_root: String,
    /// WinSW.exe 可执行文件路径。
    pub winsw_exe: String,
    /// JDK 目录（写入服务 xml 的 `JAVA_HOME` 环境变量）。
    pub java_home: String,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        let root = AppPaths::discover()
            .config_dir()
            .to_string_lossy()
            .into_owned();
        Self {
            deploy_root: root,
            winsw_exe: String::new(),
            java_home: String::new(),
        }
    }
}

impl ServiceConfig {
    /// 从默认 SQLite 读取配置；缺失或空值回退默认。旧 `nacos.*` 键仅作兼容回退读取。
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
        Self {
            deploy_root: pick(KEY_DEPLOY_ROOT, LEGACY_DEPLOY_ROOT).unwrap_or(default.deploy_root),
            winsw_exe: pick(KEY_WINSW_EXE, LEGACY_WINSW_EXE).unwrap_or_default(),
            java_home: pick(KEY_JAVA_HOME, LEGACY_JAVA_HOME).unwrap_or_default(),
        }
    }

    /// 持久化通用配置到 SQLite（只写新键，遗留键保留不清理）。
    pub fn save(&self) {
        let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
            return;
        };
        let _ = db.pref_set(KEY_DEPLOY_ROOT, &self.deploy_root);
        let _ = db.pref_set(KEY_WINSW_EXE, &self.winsw_exe);
        let _ = db.pref_set(KEY_JAVA_HOME, &self.java_home);
    }

    /// 部署根目录的 PathBuf 形态。
    pub fn deploy_root_path(&self) -> PathBuf {
        PathBuf::from(&self.deploy_root)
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
    fn roundtrip_persists_to_db_and_new_key_wins() {
        let dir = temp_dir("store");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(KEY_DEPLOY_ROOT, "D:\\Apps\\svc").expect("set root");
        db.pref_set(KEY_WINSW_EXE, "D:\\Tools\\WinSW.exe").expect("set winsw");
        db.pref_set(KEY_JAVA_HOME, "D:\\JDK\\jdk-21").expect("set java");

        // 旧键也写一份：新键存在时必须以新键为准。
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\nacos").expect("set legacy root");
        db.pref_set(LEGACY_WINSW_EXE, "D:\\Legacy\\WinSW.exe").expect("set legacy winsw");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.deploy_root, "D:\\Apps\\svc");
        assert_eq!(cfg.winsw_exe, "D:\\Tools\\WinSW.exe");
        assert_eq!(cfg.java_home, "D:\\JDK\\jdk-21");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_keys_fall_back_when_new_key_missing() {
        let dir = temp_dir("legacy");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        db.pref_set(LEGACY_DEPLOY_ROOT, "D:\\Legacy\\nacos").expect("set legacy root");
        db.pref_set(LEGACY_WINSW_EXE, "D:\\Legacy\\WinSW.exe").expect("set legacy winsw");
        db.pref_set(LEGACY_JAVA_HOME, "D:\\Legacy\\jdk").expect("set legacy java");

        let cfg = ServiceConfig::load_from(&db);
        assert_eq!(cfg.deploy_root, "D:\\Legacy\\nacos");
        assert_eq!(cfg.winsw_exe, "D:\\Legacy\\WinSW.exe");
        assert_eq!(cfg.java_home, "D:\\Legacy\\jdk");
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
