//! Redis 实例持久化：与 Nacos / MySQL / pip 共用同一个 SQLite 数据库文件。

use std::path::PathBuf;

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::redis::models::{RedisInstance, RedisSource, ServiceStatus};

#[derive(Debug, Clone)]
pub struct RedisStore {
    db: AppDatabase,
}

impl Default for RedisStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl RedisStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    /// 插入或按 `service_id` 覆盖更新；`created_at` 保留首次落库时间。
    pub fn upsert(&self, inst: &RedisInstance) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO redis_instances
                (service_id, version, source, service_name, port, install_dir, xml_path,
                 source_archive, status_snapshot, status_detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(service_id) DO UPDATE SET
                 version = excluded.version,
                 source = excluded.source,
                 service_name = excluded.service_name,
                 port = excluded.port,
                 install_dir = excluded.install_dir,
                 xml_path = excluded.xml_path,
                 source_archive = excluded.source_archive,
                 status_snapshot = excluded.status_snapshot,
                 status_detail = excluded.status_detail",
            params![
                inst.service_id,
                inst.version,
                inst.source.code(),
                inst.service_name,
                inst.port as i64,
                inst.install_dir,
                inst.xml_path,
                inst.source_archive,
                inst.status.code(),
                inst.status_detail,
                inst.created_at
            ],
        )
        .map_err(|e| format!("写入实例记录失败: {e}"))?;
        Ok(())
    }

    pub fn list(&self) -> Vec<RedisInstance> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT service_id, version, source, service_name, port, install_dir, xml_path,
                    source_archive, status_snapshot, status_detail, created_at
             FROM redis_instances
             ORDER BY created_at, service_id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(RedisInstance {
                service_id: row.get(0)?,
                version: row.get(1)?,
                source: RedisSource::from_code(&row.get::<_, String>(2)?),
                service_name: row.get(3)?,
                port: row.get::<_, i64>(4)? as u16,
                install_dir: row.get(5)?,
                xml_path: row.get(6)?,
                source_archive: row.get(7)?,
                status: ServiceStatus::from_code(&row.get::<_, String>(8)?),
                status_detail: row.get(9)?,
                created_at: row.get(10)?,
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    /// 对账回写：只更新状态快照与原始输出。
    pub fn update_status(
        &self,
        service_id: &str,
        status: ServiceStatus,
        detail: &str,
    ) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "UPDATE redis_instances SET status_snapshot = ?1, status_detail = ?2
             WHERE service_id = ?3",
            params![status.code(), detail, service_id],
        )
        .map_err(|e| format!("更新实例状态失败: {e}"))?;
        Ok(())
    }

    pub fn remove(&self, service_id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "DELETE FROM redis_instances WHERE service_id = ?1",
            params![service_id],
        )
        .map_err(|e| format!("删除实例记录失败: {e}"))?;
        Ok(())
    }

    pub fn exists(&self, service_id: &str) -> bool {
        let Ok(conn) = self.db.connect() else {
            return false;
        };
        conn.query_row(
            "SELECT 1 FROM redis_instances WHERE service_id = ?1",
            params![service_id],
            |_| Ok(()),
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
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
            "envtoys-redis-store-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample(source: RedisSource, id: &str, version: &str, port: u16) -> RedisInstance {
        RedisInstance {
            service_id: id.to_string(),
            version: version.to_string(),
            source,
            service_name: source.service_name().to_string(),
            port,
            install_dir: format!("D:/apps/redis/{id}"),
            xml_path: format!("D:/apps/redis/{id}.xml"),
            source_archive: feed_name(source, version),
            status: ServiceStatus::Running,
            status_detail: "Active (running)".to_string(),
            created_at: 1700000000,
        }
    }

    fn feed_name(source: RedisSource, version: &str) -> String {
        crate::plugins::redis::feed::archive_name(source, version)
    }

    #[test]
    fn upsert_roundtrip_preserves_source_and_port() {
        let dir = temp_dir("roundtrip");
        let store = RedisStore::new(dir.join("redis.db"));
        let inst = sample(RedisSource::Memurai, "redis-memurai-4.1.2", "4.1.2", 6379);
        store.upsert(&inst).expect("upsert");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], inst);
        assert!(store.exists(&inst.service_id));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_status_only_changes_status() {
        let dir = temp_dir("status");
        let store = RedisStore::new(dir.join("redis.db"));
        let inst = sample(RedisSource::Community, "redis-community-5.0.14.1", "5.0.14.1", 6379);
        store.upsert(&inst).expect("upsert");
        store
            .update_status(&inst.service_id, ServiceStatus::NotInstalled, "SCM: 服务未安装")
            .expect("update");
        let row = store.list().into_iter().next().expect("row");
        assert_eq!(row.status, ServiceStatus::NotInstalled);
        assert_eq!(row.port, 6379);
        assert_eq!(row.source, RedisSource::Community);
        store.remove(&inst.service_id).expect("remove");
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
