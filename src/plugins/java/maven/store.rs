//! Maven 安装记录持久化：落统一 SQLite `maven_installs` 表。
//!
//! `is_default` 全局最多一条，切换默认 Maven 在事务内完成；记录缺失或读取失败
//! 时返回空列表，界面呈现空态。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::java::maven::models::MavenInstall;

#[derive(Debug, Clone)]
pub struct MavenStore {
    db: AppDatabase,
}

impl Default for MavenStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl MavenStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn from_db(db: AppDatabase) -> Self {
        Self { db }
    }

    pub fn upsert(&self, install: &MavenInstall) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO maven_installs
                (id, version, family, install_dir, maven_home, source_url, sha512,
                 is_default, managed, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                 version = excluded.version,
                 family = excluded.family,
                 install_dir = excluded.install_dir,
                 maven_home = excluded.maven_home,
                 source_url = excluded.source_url,
                 sha512 = excluded.sha512,
                 managed = excluded.managed",
            params![
                install.id,
                install.version,
                install.family as i64,
                install.install_dir,
                install.maven_home,
                install.source_url,
                install.sha512,
                install.is_default as i32,
                install.managed as i32,
                install.created_at
            ],
        )
        .map_err(|e| format!("写入 Maven 安装记录失败: {e}"))?;
        Ok(())
    }

    pub fn list(&self) -> Vec<MavenInstall> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, version, family, install_dir, maven_home, source_url, sha512,
                    is_default, managed, created_at
             FROM maven_installs
             ORDER BY family DESC, version DESC, id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(MavenInstall {
                id: row.get(0)?,
                version: row.get(1)?,
                family: row.get::<_, i64>(2)? as u32,
                install_dir: row.get(3)?,
                maven_home: row.get(4)?,
                source_url: row.get(5)?,
                sha512: row.get(6)?,
                is_default: row.get::<_, i32>(7)? != 0,
                managed: row.get::<_, i32>(8)? != 0,
                created_at: row.get(9)?,
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    pub fn find(&self, id: &str) -> Option<MavenInstall> {
        self.list().into_iter().find(|install| install.id == id)
    }

    pub fn exists(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute("DELETE FROM maven_installs WHERE id = ?1", params![id])
            .map_err(|e| format!("删除 Maven 记录失败: {e}"))?;
        Ok(())
    }

    /// 设置唯一默认 Maven；事务内先清空再设置，避免多条并存。
    pub fn set_default(&self, id: &str) -> Result<(), String> {
        if !self.exists(id) {
            return Err("未找到对应的 Maven 记录".to_string());
        }
        let mut conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
        tx.execute("UPDATE maven_installs SET is_default = 0", [])
            .map_err(|e| format!("清除默认标记失败: {e}"))?;
        tx.execute(
            "UPDATE maven_installs SET is_default = 1 WHERE id = ?1",
            params![id],
        )
        .map_err(|e| format!("设置默认 Maven 失败: {e}"))?;
        tx.commit().map_err(|e| format!("提交默认 Maven 设置失败: {e}"))?;
        Ok(())
    }

    pub fn default_install(&self) -> Option<MavenInstall> {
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
    use crate::plugins::java::maven::models::version_family;

    fn sample(id: &str, version: &str) -> MavenInstall {
        MavenInstall {
            id: id.to_string(),
            version: version.to_string(),
            family: version_family(version).unwrap_or(3),
            install_dir: format!("C:\\apps\\maven\\{id}"),
            maven_home: format!("C:\\apps\\maven\\{id}"),
            source_url: String::new(),
            sha512: String::new(),
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        }
    }

    #[test]
    fn upsert_list_set_default_and_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("envtoys-maven-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let store = MavenStore::new(dir.join("envtoys.db"));
        assert!(store.list().is_empty());

        store.upsert(&sample("apache-maven-3.9.16", "3.9.16")).unwrap();
        store.upsert(&sample("apache-maven-3.10.3", "3.10.3")).unwrap();
        assert_eq!(store.list().len(), 2);
        assert_eq!(store.list()[0].version, "3.10.3");

        store.set_default("apache-maven-3.9.16").unwrap();
        assert_eq!(store.default_install().map(|i| i.id).as_deref(), Some("apache-maven-3.9.16"));
        assert!(store.set_default("missing").is_err());

        store.remove("apache-maven-3.9.16").unwrap();
        assert_eq!(store.list().len(), 1);
        assert!(store.default_install().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
