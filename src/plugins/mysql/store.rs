//! MySQL 实例持久化：实例记录落 SQLite，与 Nacos / pip 共用同一个数据库文件。
//!
//! 服务 id 为主键（唯一约束）；同版本重复部署走 upsert 覆盖更新目录 / 端口 / xml 路径，
//! 不产生重复行。读取失败或表为空时返回空列表，界面呈现空态。

use std::path::PathBuf;

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::mysql::models::{MysqlInstance, ServiceStatus};

#[derive(Debug, Clone)]
pub struct MysqlStore {
    db: AppDatabase,
}

impl Default for MysqlStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl MysqlStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    /// 插入或按 `service_id` 覆盖更新；主键冲突走 `ON CONFLICT DO UPDATE`。
    ///
    /// `created_at` 保留首次落库时间，不随更新刷新。
    pub fn upsert(&self, inst: &MysqlInstance) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO mysql_instances
                (service_id, version, service_name, port, install_dir, xml_path, source_zip,
                 status_snapshot, status_detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(service_id) DO UPDATE SET
                version = excluded.version,
                service_name = excluded.service_name,
                port = excluded.port,
                install_dir = excluded.install_dir,
                xml_path = excluded.xml_path,
                source_zip = excluded.source_zip,
                status_snapshot = excluded.status_snapshot,
                status_detail = excluded.status_detail",
            params![
                inst.service_id,
                inst.version,
                inst.service_name,
                inst.port as i64,
                inst.install_dir,
                inst.xml_path,
                inst.source_zip,
                inst.status.code(),
                inst.status_detail,
                inst.created_at
            ],
        )
        .map_err(|e| format!("写入实例记录失败: {e}"))?;
        Ok(())
    }

    /// 读取全部实例；数据库不可用或表为空时返回空列表。
    pub fn list(&self) -> Vec<MysqlInstance> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT service_id, version, service_name, port, install_dir, xml_path, source_zip,
                    status_snapshot, status_detail, created_at
             FROM mysql_instances
             ORDER BY created_at, service_id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(MysqlInstance {
                service_id: row.get(0)?,
                version: row.get(1)?,
                service_name: row.get(2)?,
                port: row.get::<_, i64>(3)? as u16,
                install_dir: row.get(4)?,
                xml_path: row.get(5)?,
                source_zip: row.get(6)?,
                status: ServiceStatus::from_code(&row.get::<_, String>(7)?),
                status_detail: row.get(8)?,
                created_at: row.get(9)?,
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    /// 对账回写：只更新指定实例的状态快照与原始输出，不改其它字段。
    pub fn update_status(
        &self,
        service_id: &str,
        status: ServiceStatus,
        detail: &str,
    ) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "UPDATE mysql_instances SET status_snapshot = ?1, status_detail = ?2
             WHERE service_id = ?3",
            params![status.code(), detail, service_id],
        )
        .map_err(|e| format!("更新实例状态失败: {e}"))?;
        Ok(())
    }

    /// 按服务 id 删除记录。
    pub fn remove(&self, service_id: &str) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "DELETE FROM mysql_instances WHERE service_id = ?1",
            params![service_id],
        )
        .map_err(|e| format!("删除实例记录失败: {e}"))?;
        Ok(())
    }

    /// 是否已存在该服务 id 的记录。
    pub fn exists(&self, service_id: &str) -> bool {
        let Ok(conn) = self.db.connect() else {
            return false;
        };
        conn.query_row(
            "SELECT 1 FROM mysql_instances WHERE service_id = ?1",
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
            "envtoys-mysql-store-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample(id: &str, version: &str, port: u16, install_dir: &str) -> MysqlInstance {
        MysqlInstance {
            service_id: id.to_string(),
            version: version.to_string(),
            service_name: "MysqlService".to_string(),
            port,
            install_dir: install_dir.to_string(),
            xml_path: format!("{install_dir}.xml"),
            source_zip: format!("mysql-{version}-winx64.zip"),
            status: ServiceStatus::Running,
            status_detail: "Active (running)".to_string(),
            created_at: 1700000000,
        }
    }

    #[test]
    fn upsert_roundtrip_persists_fields() {
        let dir = temp_dir("roundtrip");
        let store = MysqlStore::new(dir.join("mysql.db"));
        let inst = sample("mysql-8.0.40", "8.0.40", 3306, "D:/apps/mysql/mysql-8.0.40");

        store.upsert(&inst).expect("upsert");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], inst);
        assert!(store.exists("mysql-8.0.40"));
        assert!(!store.exists("mysql-8.0.39"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_same_id_updates_port_and_paths_and_keeps_created_at() {
        let dir = temp_dir("upsert");
        let store = MysqlStore::new(dir.join("mysql.db"));
        let inst = sample("mysql-8.0.40", "8.0.40", 3306, "D:/apps/mysql/mysql-8.0.40");
        store.upsert(&inst).expect("upsert first");

        let mut updated = inst.clone();
        updated.port = 3307;
        updated.install_dir = "D:/apps/mysql/mysql-8.0.40-r".to_string();
        updated.status = ServiceStatus::Stopped;
        store.upsert(&updated).expect("upsert update");

        let list = store.list();
        assert_eq!(list.len(), 1, "主键冲突不应产生重复行");
        let row = list.into_iter().next().unwrap();
        assert_eq!(row.port, 3307);
        assert_eq!(row.install_dir, updated.install_dir);
        assert_eq!(row.status, ServiceStatus::Stopped);
        assert_eq!(row.created_at, 1700000000, "创建时间保留首落库值");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_deletes_record() {
        let dir = temp_dir("remove");
        let store = MysqlStore::new(dir.join("mysql.db"));
        store
            .upsert(&sample("mysql-8.0.40", "8.0.40", 3306, "D:/apps/mysql/mysql-8.0.40"))
            .expect("upsert");
        assert!(store.exists("mysql-8.0.40"));

        store.remove("mysql-8.0.40").expect("remove");
        assert!(!store.exists("mysql-8.0.40"));
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_status_persists_snapshot_and_detail() {
        let dir = temp_dir("status");
        let store = MysqlStore::new(dir.join("mysql.db"));
        store
            .upsert(&sample("mysql-8.0.40", "8.0.40", 3306, "D:/apps/mysql/mysql-8.0.40"))
            .expect("upsert");
        store
            .update_status("mysql-8.0.40", ServiceStatus::NotInstalled, "SCM: 服务未安装")
            .expect("update status");
        let row = store.list().into_iter().next().expect("row");
        assert_eq!(row.status, ServiceStatus::NotInstalled);
        assert_eq!(row.status_detail, "SCM: 服务未安装");
        assert_eq!(row.port, 3306, "对账只更新状态，不影响其它字段");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_database_lists_empty() {
        let store = MysqlStore::new(":memory:");
        assert!(store.list().is_empty());
        assert!(!store.exists("mysql-8.0.40"));
    }
}
