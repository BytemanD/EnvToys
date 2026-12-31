//! RabbitMQ 实例持久化：与 Nacos / MySQL / Redis 共用同一个 SQLite 数据库文件。

use std::path::PathBuf;

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::rabbitmq::models::{RabbitInstance, ServiceStatus};

#[derive(Debug, Clone)]
pub struct RabbitStore {
    db: AppDatabase,
}

impl Default for RabbitStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl RabbitStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    /// 插入或按 `service_id` 覆盖更新；`created_at` 保留首次落库时间。
    pub fn upsert(&self, inst: &RabbitInstance) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO rabbitmq_instances
                (service_id, version, amqp_port, mgmt_port, dist_port, cookie,
                 erlang_version, service_name, install_dir, xml_path, source_archive,
                 status_snapshot, status_detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(service_id) DO UPDATE SET
                 version = excluded.version,
                 amqp_port = excluded.amqp_port,
                 mgmt_port = excluded.mgmt_port,
                 dist_port = excluded.dist_port,
                 cookie = excluded.cookie,
                 erlang_version = excluded.erlang_version,
                 service_name = excluded.service_name,
                 install_dir = excluded.install_dir,
                 xml_path = excluded.xml_path,
                 source_archive = excluded.source_archive,
                 status_snapshot = excluded.status_snapshot,
                 status_detail = excluded.status_detail",
            params![
                inst.service_id,
                inst.version,
                inst.amqp_port as i64,
                inst.mgmt_port as i64,
                inst.dist_port as i64,
                inst.cookie,
                inst.erlang_version,
                inst.service_name,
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

    pub fn list(&self) -> Vec<RabbitInstance> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT service_id, version, amqp_port, mgmt_port, dist_port, cookie,
                    erlang_version, service_name, install_dir, xml_path, source_archive,
                    status_snapshot, status_detail, created_at
             FROM rabbitmq_instances
             ORDER BY created_at, service_id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(RabbitInstance {
                service_id: row.get(0)?,
                version: row.get(1)?,
                amqp_port: row.get::<_, i64>(2)? as u16,
                mgmt_port: row.get::<_, i64>(3)? as u16,
                dist_port: row.get::<_, i64>(4)? as u16,
                cookie: row.get(5)?,
                erlang_version: row.get(6)?,
                service_name: row.get(7)?,
                install_dir: row.get(8)?,
                xml_path: row.get(9)?,
                source_archive: row.get(10)?,
                status: ServiceStatus::from_code(&row.get::<_, String>(11)?),
                status_detail: row.get(12)?,
                created_at: row.get(13)?,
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
            "UPDATE rabbitmq_instances SET status_snapshot = ?1, status_detail = ?2
             WHERE service_id = ?3",
            params![status.code(), detail, service_id],
        )
        .map_err(|e| format!("更新实例状态失败: {e}"))?;
        Ok(())
    }

    pub fn remove(&self, service_id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "DELETE FROM rabbitmq_instances WHERE service_id = ?1",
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
            "SELECT 1 FROM rabbitmq_instances WHERE service_id = ?1",
            params![service_id],
            |_| Ok(()),
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::rabbitmq::feed;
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
            "envtoys-rabbitmq-store-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample(id: &str, port: u16) -> RabbitInstance {
        let d = crate::plugins::rabbitmq::models::derived_ports(port).expect("ports");
        RabbitInstance {
            service_id: id.to_string(),
            version: feed::RABBITMQ_VERSION.to_string(),
            amqp_port: port,
            mgmt_port: d.mgmt_port,
            dist_port: d.dist_port,
            cookie: "envtoys_rabbitmq_4_4_2_5672".to_string(),
            erlang_version: feed::ERLANG_VERSION.to_string(),
            service_name: "RabbitMQService".to_string(),
            install_dir: format!("D:/apps/rabbitmq/{id}"),
            xml_path: format!("D:/apps/rabbitmq/{id}.xml"),
            source_archive: feed::RABBITMQ_ARCHIVE.to_string(),
            status: ServiceStatus::Running,
            status_detail: "Active (running)".to_string(),
            created_at: 1700000000,
        }
    }

    #[test]
    fn upsert_roundtrip_preserves_ports_and_cookie() {
        let dir = temp_dir("roundtrip");
        let store = RabbitStore::new(dir.join("rabbitmq.db"));
        let inst = sample("rabbitmq-4.4.2-5672", 5672);
        store.upsert(&inst).expect("upsert");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], inst);
        assert!(store.exists(&inst.service_id));

        store
            .update_status(&inst.service_id, ServiceStatus::Stopped, "Stopped")
            .expect("update");
        let row = store.list().into_iter().next().expect("row");
        assert_eq!(row.status, ServiceStatus::Stopped);
        assert_eq!(row.amqp_port, 5672);
        assert_eq!(row.mgmt_port, 15672);

        store.remove(&inst.service_id).expect("remove");
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
