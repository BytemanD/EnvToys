//! Nacos 实例持久化：实例记录落 SQLite，与 pip 模块共用同一个数据库文件。
//!
//! 服务 id 为主键（唯一约束）；同版本重复部署走 upsert 覆盖更新目录 / xml 路径，
//! 不产生重复行。读取失败或表为空时返回空列表，界面呈现空态。

use std::path::{PathBuf};

use rusqlite::params;

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::nacos::models::{NacosInstance, ServiceStatus};

#[derive(Debug, Clone)]
pub struct NacosStore {
    db: AppDatabase,
}

impl Default for NacosStore {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl NacosStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    /// 插入或按 `service_id` 覆盖更新；主键冲突走 `ON CONFLICT DO UPDATE`。
    ///
    /// `created_at` 保留首次落库时间，不随更新刷新。
    pub fn upsert(&self, inst: &NacosInstance) -> Result<(), String> {
        let conn = self.db.connect().map_err(|e| format!("打开数据库失败: {e}"))?;
        conn.execute(
            "INSERT INTO nacos_instances
                (service_id, version, service_name, install_dir, xml_path, source_zip,
                 status_snapshot, status_detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(service_id) DO UPDATE SET
                version = excluded.version,
                service_name = excluded.service_name,
                install_dir = excluded.install_dir,
                xml_path = excluded.xml_path,
                source_zip = excluded.source_zip,
                status_snapshot = excluded.status_snapshot,
                status_detail = excluded.status_detail",
            params![
                inst.service_id,
                inst.version,
                inst.service_name,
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
    pub fn list(&self) -> Vec<NacosInstance> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT service_id, version, service_name, install_dir, xml_path, source_zip,
                    status_snapshot, status_detail, created_at
             FROM nacos_instances
             ORDER BY created_at, service_id",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(NacosInstance {
                service_id: row.get(0)?,
                version: row.get(1)?,
                service_name: row.get(2)?,
                install_dir: row.get(3)?,
                xml_path: row.get(4)?,
                source_zip: row.get(5)?,
                status: ServiceStatus::from_code(&row.get::<_, String>(6)?),
                status_detail: row.get(7)?,
                created_at: row.get(8)?,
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
            "UPDATE nacos_instances SET status_snapshot = ?1, status_detail = ?2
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
            "DELETE FROM nacos_instances WHERE service_id = ?1",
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
            "SELECT 1 FROM nacos_instances WHERE service_id = ?1",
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
            "envtoys-nacos-store-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample(id: &str, version: &str, install_dir: &str) -> NacosInstance {
        NacosInstance {
            service_id: id.to_string(),
            version: version.to_string(),
            service_name: "NacosService".to_string(),
            install_dir: install_dir.to_string(),
            xml_path: format!("{install_dir}.xml"),
            source_zip: format!("nacos-server-{version}.zip"),
            status: ServiceStatus::Running,
            status_detail: "Active (running)".to_string(),
            created_at: 1700000000,
        }
    }

    #[test]
    fn upsert_roundtrip_persists_fields() {
        let dir = temp_dir("roundtrip");
        let store = NacosStore::new(dir.join("nacos.db"));
        let inst = sample("nacos-3.3.1", "3.3.1", "D:/apps/nacos/nacos-3.3.1");

        store.upsert(&inst).expect("upsert");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], inst);
        assert!(store.exists("nacos-3.3.1"));
        assert!(!store.exists("nacos-2.3.2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_same_id_updates_paths_and_keeps_created_at() {
        let dir = temp_dir("upsert");
        let store = NacosStore::new(dir.join("nacos.db"));
        let inst = sample("nacos-3.3.1", "3.3.1", "D:/apps/nacos/nacos-3.3.1");
        store.upsert(&inst).expect("upsert first");

        let mut updated = inst.clone();
        updated.install_dir = "D:/apps/nacos/nacos-3.3.1-r".to_string();
        updated.xml_path = "D:/apps/nacos/nacos-3.3.1-r.xml".to_string();
        updated.status = ServiceStatus::Stopped;
        store.upsert(&updated).expect("upsert update");

        let list = store.list();
        assert_eq!(list.len(), 1, "主键冲突不应产生重复行");
        let row = list.into_iter().next().unwrap();
        assert_eq!(row.install_dir, updated.install_dir);
        assert_eq!(row.xml_path, updated.xml_path);
        assert_eq!(row.status, ServiceStatus::Stopped);
        assert_eq!(row.created_at, 1700000000, "创建时间保留首落库值");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_deletes_record() {
        let dir = temp_dir("remove");
        let store = NacosStore::new(dir.join("nacos.db"));
        store.upsert(&sample("nacos-3.3.1", "3.3.1", "D:/apps/nacos/nacos-3.3.1"))
            .expect("upsert");
        assert!(store.exists("nacos-3.3.1"));

        store.remove("nacos-3.3.1").expect("remove");
        assert!(!store.exists("nacos-3.3.1"));
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_database_lists_empty() {
        let store = NacosStore::new(":memory:");
        assert!(store.list().is_empty());
        assert!(!store.exists("nacos-3.3.1"));
    }
}
