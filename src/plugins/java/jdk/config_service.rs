//! JDK 模块配置：安装根目录跟随应用「存储目录」下的 `apps` 子目录，不再单独配置。
//!
//! 实际安装位置为 `<存储目录>/apps/jdks/<版本目录>`，与 Nacos 等服务共用同一个部署根，
//! 用户在「设置 → 通用配置 → 存储目录」修改后即生效；每个版本独占一个子目录。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::service_config::ServiceConfig;

/// JDK 模块配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JdkConfig {
    /// 归档解压安装根目录：`<存储目录>/apps/jdks`，其下每个版本一个子目录。
    pub install_root: PathBuf,
}

impl Default for JdkConfig {
    fn default() -> Self {
        Self {
            install_root: default_root(),
        }
    }
}

/// 默认安装根目录：应用部署目录（`<存储目录>/apps`）下的 `jdks`。
pub fn default_root() -> PathBuf {
    ServiceConfig::load().deploy_root_path().join("jdks")
}

impl JdkConfig {
    pub fn load() -> Self {
        Self {
            install_root: default_root(),
        }
    }

    pub fn load_from(db: &AppDatabase) -> Self {
        Self {
            install_root: ServiceConfig::load_from(db).deploy_root_path().join("jdks"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_root_follows_storage_dir_apps_layer() {
        let dir = std::env::temp_dir().join(format!("envtoys-jdk-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let db_path = dir.join("envtoys.db");
        let db = AppDatabase::open(&db_path).expect("open db");

        assert_eq!(
            JdkConfig::load_from(&db).install_root,
            ServiceConfig::load_from(&db).deploy_root_path().join("jdks")
        );

        let custom = dir.join("custom-storage");
        db.pref_set("storage.dir", &custom.to_string_lossy()).expect("set storage dir");
        assert_eq!(
            JdkConfig::load_from(&db).install_root,
            custom.join("apps").join("jdks")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
