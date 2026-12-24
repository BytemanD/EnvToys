//! Maven 模块配置：安装根目录跟随应用「存储目录」下的 `apps/maven`。
//!
//! 用户在「设置 → 通用配置 → 存储目录」修改后即生效；每个版本独占一个子目录，
//! 用户级 `settings.xml` 仍位于 `~/.m2/settings.xml`，不随存储目录迁移。

use std::path::PathBuf;

use crate::core::db::AppDatabase;
use crate::core::service_config::ServiceConfig;

/// Maven 模块配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MavenConfig {
    pub install_root: PathBuf,
}

impl Default for MavenConfig {
    fn default() -> Self {
        Self {
            install_root: default_root(),
        }
    }
}

pub fn default_root() -> PathBuf {
    ServiceConfig::load().deploy_root_path().join("maven")
}

impl MavenConfig {
    pub fn load() -> Self {
        Self {
            install_root: default_root(),
        }
    }

    pub fn load_from(db: &AppDatabase) -> Self {
        Self {
            install_root: ServiceConfig::load_from(db)
                .deploy_root_path()
                .join("maven"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_root_follows_storage_dir_apps_layer() {
        let dir = std::env::temp_dir().join(format!("envtoys-maven-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let db_path = dir.join("envtoys.db");
        let db = AppDatabase::open(&db_path).expect("open db");

        assert_eq!(
            MavenConfig::load_from(&db).install_root,
            ServiceConfig::load_from(&db).deploy_root_path().join("maven")
        );

        let custom = dir.join("custom-storage");
        db.pref_set("storage.dir", &custom.to_string_lossy()).expect("set storage dir");
        assert_eq!(
            MavenConfig::load_from(&db).install_root,
            custom.join("apps").join("maven")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
