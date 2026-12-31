//! Go 安装记录持久化：落统一 SQLite `go_installs` 表。
//!
//! `is_default` 全局最多一条，切换默认 GOROOT 在事务内完成；记录缺失或读取失败
//! 时返回空列表，界面呈现空态。

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::go::models::GoInstall;

#[derive(Debug, Clone)]
pub struct GoStore {
    db: AppDatabase,
}

impl Default for GoStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl GoStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn from_db(db: AppDatabase) -> Self {
        Self { db }
    }

    pub fn upsert(&self, install: &GoInstall) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO go_installs
                (id, version, goroot, install_dir, source_url, sha256,
                 is_default, managed, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                version = excluded.version,
                goroot = excluded.goroot,
                install_dir = excluded.install_dir,
                source_url = excluded.source_url,
                sha256 = excluded.sha256,
                managed = excluded.managed",
            params![
                install.id,
                install.version,
                install.goroot,
                install.install_dir,
                install.source_url,
                install.sha256,
                install.is_default as i32,
                install.managed as i32,
                install.created_at
            ],
        )
        .map_err(|e| format!("写入 Go 安装记录失败: {e}"))?;
        Ok(())
    }

    pub fn list(&self) -> Vec<GoInstall> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, version, goroot, install_dir, source_url, sha256,
                    is_default, managed, created_at
             FROM go_installs
             ORDER BY version DESC, id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(GoInstall {
                id: row.get(0)?,
                version: row.get(1)?,
                goroot: row.get(2)?,
                install_dir: row.get(3)?,
                source_url: row.get(4)?,
                sha256: row.get(5)?,
                is_default: row.get::<_, i32>(6)? != 0,
                managed: row.get::<_, i32>(7)? != 0,
                created_at: row.get(8)?,
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    pub fn find(&self, id: &str) -> Option<GoInstall> {
        self.list().into_iter().find(|install| install.id == id)
    }

    pub fn exists(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute("DELETE FROM go_installs WHERE id = ?1", params![id])
            .map_err(|e| format!("删除 Go 记录失败: {e}"))?;
        Ok(())
    }

    /// 设置唯一默认 GOROOT；事务内先清空再设置，避免多条并存。
    pub fn set_default(&self, id: &str) -> Result<(), String> {
        if !self.exists(id) {
            return Err("未找到对应的 Go 记录".to_string());
        }
        let mut conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        let tx = conn.transaction().map_err(|e| format!("开启事务失败: {e}"))?;
        tx.execute("UPDATE go_installs SET is_default = 0", [])
            .map_err(|e| format!("清除默认标记失败: {e}"))?;
        tx.execute(
            "UPDATE go_installs SET is_default = 1 WHERE id = ?1",
            params![id],
        )
        .map_err(|e| format!("设置默认 Go 失败: {e}"))?;
        tx.commit().map_err(|e| format!("提交默认 Go 设置失败: {e}"))?;
        Ok(())
    }

    pub fn default_install(&self) -> Option<GoInstall> {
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

    fn sample(id: &str, version: &str) -> GoInstall {
        GoInstall {
            id: id.to_string(),
            version: version.to_string(),
            goroot: format!("C:\\apps\\go\\{id}"),
            install_dir: format!("C:\\apps\\go\\{id}"),
            source_url: String::new(),
            sha256: String::new(),
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        }
    }

    #[test]
    fn upsert_list_set_default_and_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("envtoys-go-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let store = GoStore::new(dir.join("envtoys.db"));
        assert!(store.list().is_empty());

        store.upsert(&sample("go-1.27.5", "go1.27.5")).unwrap();
        store.upsert(&sample("go-1.27.4", "go1.27.4")).unwrap();
        assert_eq!(store.list().len(), 2);

        store.set_default("go-1.27.5").unwrap();
        assert_eq!(store.default_install().map(|i| i.id).as_deref(), Some("go-1.27.5"));
        store.set_default("go-1.27.4").unwrap();
        let defaults: Vec<String> = store
            .list()
            .into_iter()
            .filter(|i| i.is_default)
            .map(|i| i.id)
            .collect();
        assert_eq!(defaults, vec!["go-1.27.4".to_string()]);
        assert!(store.set_default("missing").is_err());

        store.remove("go-1.27.4").unwrap();
        assert_eq!(store.list().len(), 1);
        assert!(store.default_install().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
