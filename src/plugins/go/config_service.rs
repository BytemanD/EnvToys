//! Go 模块配置：安装根目录跟随应用「存储目录」下的 `apps` 子目录。
//!
//! 实际安装位置为 `<存储目录>/apps/go/<版本目录>`；每个版本独占一个子目录，
//! 用户在「设置 → 通用配置 → 存储目录」修改后即生效。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::service_config::ServiceConfig;

/// Go 模块配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoConfig {
    /// 归档解压安装根目录：`<存储目录>/apps/go`。
    pub install_root: PathBuf,
}

impl Default for GoConfig {
    fn default() -> Self {
        Self {
            install_root: default_root(),
        }
    }
}

/// 默认安装根目录：应用部署目录（`<存储目录>/apps`）下的 `go`。
pub fn default_root() -> PathBuf {
    ServiceConfig::load().deploy_root_path().join("go")
}

impl GoConfig {
    pub fn load() -> Self {
        Self {
            install_root: default_root(),
        }
    }

    pub fn load_from(db: &AppDatabase) -> Self {
        Self {
            install_root: ServiceConfig::load_from(db).deploy_root_path().join("go"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_root_follows_storage_dir_apps_layer() {
        let dir = std::env::temp_dir().join(format!("envtoys-go-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");

        assert_eq!(
            GoConfig::load_from(&db).install_root,
            ServiceConfig::load_from(&db).deploy_root_path().join("go")
        );

        let custom = dir.join("custom-storage");
        db.pref_set("storage.dir", &custom.to_string_lossy()).expect("set storage dir");
        assert_eq!(
            GoConfig::load_from(&db).install_root,
            custom.join("apps").join("go")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
