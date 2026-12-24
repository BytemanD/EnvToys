//! JDK 安装记录持久化：落统一 SQLite `jdk_installs` 表。
//!
//! `is_default` 全局最多一条，切换默认 JAVA_HOME 在事务内完成；记录缺失或读取失败
//! 时返回空列表，界面呈现空态。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::java::jdk::models::JdkInstall;

#[derive(Debug, Clone)]
pub struct JdkStore {
    db: AppDatabase,
}

impl Default for JdkStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl JdkStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn from_db(db: AppDatabase) -> Self {
        Self { db }
    }

    pub fn upsert(&self, install: &JdkInstall) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO jdk_installs
                (id, vendor, version, major, install_dir, java_home, source_url, sha256,
                 is_default, managed, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                vendor = excluded.vendor,
                version = excluded.version,
                major = excluded.major,
                install_dir = excluded.install_dir,
                java_home = excluded.java_home,
                source_url = excluded.source_url,
                sha256 = excluded.sha256,
                managed = excluded.managed",
            params![
                install.id,
                install.vendor,
                install.version,
                install.major as i64,
                install.install_dir,
                install.java_home,
                install.source_url,
                install.sha256,
                install.is_default as i32,
                install.managed as i32,
                install.created_at
            ],
        )
        .map_err(|e| format!("写入 JDK 安装记录失败: {e}"))?;
        Ok(())
    }

    pub fn list(&self) -> Vec<JdkInstall> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, vendor, version, major, install_dir, java_home, source_url, sha256,
                    is_default, managed, created_at
             FROM jdk_installs
             ORDER BY major DESC, version DESC, id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(JdkInstall {
                id: row.get(0)?,
                vendor: row.get(1)?,
                version: row.get(2)?,
                major: row.get::<_, i64>(3)? as u32,
                install_dir: row.get(4)?,
                java_home: row.get(5)?,
                source_url: row.get(6)?,
                sha256: row.get(7)?,
                is_default: row.get::<_, i32>(8)? != 0,
                managed: row.get::<_, i32>(9)? != 0,
                created_at: row.get(10)?,
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    pub fn find(&self, id: &str) -> Option<JdkInstall> {
        self.list().into_iter().find(|install| install.id == id)
    }

    pub fn exists(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute("DELETE FROM jdk_installs WHERE id = ?1", params![id])
            .map_err(|e| format!("删除 JDK 记录失败: {e}"))?;
        Ok(())
    }

    /// 设置唯一默认 JAVA_HOME；事务内先清空再设置，避免多条并存。
    pub fn set_default(&self, id: &str) -> Result<(), String> {
        if !self.exists(id) {
            return Err("未找到对应的 JDK 记录".to_string());
        }
        let mut conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
        tx.execute("UPDATE jdk_installs SET is_default = 0", [])
            .map_err(|e| format!("清除默认标记失败: {e}"))?;
        tx.execute(
            "UPDATE jdk_installs SET is_default = 1 WHERE id = ?1",
            params![id],
        )
        .map_err(|e| format!("设置默认 JDK 失败: {e}"))?;
        tx.commit().map_err(|e| format!("提交默认 JDK 设置失败: {e}"))?;
        Ok(())
    }

    pub fn default_install(&self) -> Option<JdkInstall> {
        self.list().into_iter().find(|install| install.is_default)
    }
}

pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, major: u32) -> JdkInstall {
        JdkInstall {
            id: id.to_string(),
            vendor: "Temurin".into(),
            version: format!("jdk-{major}.0.1+1"),
            major,
            install_dir: format!("C:\\jdks\\{id}"),
            java_home: format!("C:\\jdks\\{id}"),
            source_url: String::new(),
            sha256: String::new(),
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        }
    }

    #[test]
    fn upsert_list_set_default_and_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("envtoys-jdk-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let store = JdkStore::new(dir.join("envtoys.db"));
        assert!(store.list().is_empty());

        store.upsert(&sample("temurin-21", 21)).unwrap();
        store.upsert(&sample("temurin-17", 17)).unwrap();
        assert_eq!(store.list().len(), 2);
        assert_eq!(store.list()[0].id, "temurin-21");

        store.set_default("temurin-21").unwrap();
        assert_eq!(store.default_install().map(|i| i.id).as_deref(), Some("temurin-21"));
        store.set_default("temurin-17").unwrap();
        let list = store.list();
        let defaults: Vec<&str> = list.iter().filter(|i| i.is_default).map(|i| i.id.as_str()).collect();
        assert_eq!(defaults, vec!["temurin-17"]);
        assert!(store.set_default("missing").is_err());

        store.remove("temurin-17").unwrap();
        assert_eq!(store.list().len(), 1);
        assert!(store.default_install().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
