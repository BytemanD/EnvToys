//! 统一 SQLite 存储：环境列表、模块偏好、应用偏好落到同一个 `envtoys.db`。
//!
//! 连接按需打开、用完即放，不跨线程共享；数据访问由调用方在后台执行器里发起，
//! 避免阻塞 UI 线程。旧版 `pip-envs.json` / `ui-modules.json` 仅在首次打开数据库时
//! 做一次性兼容迁移，之后以 SQLite 为准。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use rusqlite::{Connection, params};

use crate::core::module_prefs::ModulePrefsState;
use crate::core::paths::AppPaths;
use crate::plugins::pip::models::EnvStore;

/// 应用数据库句柄。只保存文件路径，连接在每次访问时按需打开。
#[derive(Debug, Clone)]
pub struct AppDatabase {
    path: PathBuf,
}

impl AppDatabase {
    /// 打开（必要时创建）数据库文件，初始化表结构并完成旧 JSON 一次性迁移。
    pub fn open(path: impl Into<PathBuf>) -> rusqlite::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        let conn = Connection::open(&path)?;
        // 同一文件仅在本进程首次打开时做建表与旧 JSON 迁移；
        // 以文件创建时间识别「删除后重建」的情况，避免漏初始化。
        if let Some(created) = file_created(&path) {
            let already = initialized_paths()
                .lock()
                .ok()
                .and_then(|paths| paths.get(&path).copied())
                == Some(created);
            if !already {
                init_schema(&conn)?;
                migrate_legacy_json(&conn, &path)?;
                if let Ok(mut paths) = initialized_paths().lock() {
                    paths.insert(path.clone(), created);
                }
            }
        } else {
            init_schema(&conn)?;
            migrate_legacy_json(&conn, &path)?;
        }
        Ok(Self { path })
    }

    /// 打开一个新的数据库连接。调用方持有连接期间不要跨线程传递。
    pub fn connect(&self) -> rusqlite::Result<Connection> {
        Connection::open(&self.path)
    }

    /// 内存数据库兜底：仅在文件数据库打开失败时使用，不做跨调用持久化。
    pub fn open_in_memory() -> Self {
        Self {
            path: PathBuf::from(":memory:"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取字符串偏好；缺失或读取失败返回 `None`。
    pub fn pref_get(&self, key: &str) -> Option<String> {
        let conn = self.connect().ok()?;
        conn.query_row(
            "SELECT value FROM app_prefs WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .ok()
    }

    /// 写入字符串偏好（ upsert ）。
    pub fn pref_set(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO app_prefs(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS pip_envs (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            python_path TEXT NOT NULL UNIQUE,
            python_version TEXT NOT NULL,
            pip_version TEXT NOT NULL,
            manager TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS module_prefs (
            id TEXT PRIMARY KEY,
            visible INTEGER NOT NULL,
            pinned INTEGER NOT NULL,
            sort_order INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS app_prefs (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS nacos_instances (
            service_id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            service_name TEXT NOT NULL,
            install_dir TEXT NOT NULL,
            xml_path TEXT NOT NULL,
            source_zip TEXT NOT NULL DEFAULT '',
            status_snapshot TEXT NOT NULL DEFAULT '',
            status_detail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mysql_instances (
            service_id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            service_name TEXT NOT NULL,
            port INTEGER NOT NULL,
            install_dir TEXT NOT NULL,
            xml_path TEXT NOT NULL,
            source_zip TEXT NOT NULL DEFAULT '',
            status_snapshot TEXT NOT NULL DEFAULT '',
            status_detail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS redis_instances (
            service_id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            source TEXT NOT NULL,
            service_name TEXT NOT NULL,
            port INTEGER NOT NULL,
            install_dir TEXT NOT NULL,
            xml_path TEXT NOT NULL,
            source_archive TEXT NOT NULL DEFAULT '',
            status_snapshot TEXT NOT NULL DEFAULT '',
            status_detail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS rabbitmq_instances (
            service_id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            amqp_port INTEGER NOT NULL,
            mgmt_port INTEGER NOT NULL,
            dist_port INTEGER NOT NULL,
            cookie TEXT NOT NULL DEFAULT '',
            erlang_version TEXT NOT NULL DEFAULT '',
            service_name TEXT NOT NULL,
            install_dir TEXT NOT NULL,
            xml_path TEXT NOT NULL,
            source_archive TEXT NOT NULL DEFAULT '',
            status_snapshot TEXT NOT NULL DEFAULT '',
            status_detail TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS jdk_installs (
            id TEXT PRIMARY KEY,
            vendor TEXT NOT NULL,
            version TEXT NOT NULL,
            major INTEGER NOT NULL,
            install_dir TEXT NOT NULL,
            java_home TEXT NOT NULL,
            source_url TEXT NOT NULL DEFAULT '',
            sha256 TEXT NOT NULL DEFAULT '',
            is_default INTEGER NOT NULL DEFAULT 0,
            managed INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS maven_installs (
            id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            family INTEGER NOT NULL,
            install_dir TEXT NOT NULL,
            maven_home TEXT NOT NULL,
            source_url TEXT NOT NULL DEFAULT '',
            sha512 TEXT NOT NULL DEFAULT '',
            is_default INTEGER NOT NULL DEFAULT 0,
            managed INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS go_installs (
            id TEXT PRIMARY KEY,
            version TEXT NOT NULL,
            goroot TEXT NOT NULL,
            install_dir TEXT NOT NULL,
            source_url TEXT NOT NULL DEFAULT '',
            sha256 TEXT NOT NULL DEFAULT '',
            is_default INTEGER NOT NULL DEFAULT 0,
            managed INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS operation_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            created_at INTEGER NOT NULL,
            module TEXT NOT NULL,
            action TEXT NOT NULL,
            target TEXT NOT NULL,
            success INTEGER NOT NULL,
            summary TEXT NOT NULL,
            detail TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_operation_logs_created ON operation_logs(created_at DESC);
        "#,
    )
}

/// 本进程已执行过建表与迁移的数据库文件（键为文件路径，值为文件创建时间）。
fn initialized_paths() -> &'static Mutex<HashMap<PathBuf, SystemTime>> {
    static INITIALIZED: OnceLock<Mutex<HashMap<PathBuf, SystemTime>>> = OnceLock::new();
    INITIALIZED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 仅用于识别同一文件是否被删除后重建；不支持创建时间的文件系统返回 `None`。
fn file_created(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|meta| meta.created().ok())
}

/// 把旧版 JSON 文件中的数据一次性导入 SQLite；表已有数据时跳过。
fn migrate_legacy_json(conn: &Connection, db_path: &Path) -> rusqlite::Result<()> {
    let Some(config_dir) = db_path.parent() else {
        return Ok(());
    };
    let legacy = AppPaths::from_config_dir(config_dir);

    let env_count: i64 = conn.query_row("SELECT COUNT(*) FROM pip_envs", [], |row| row.get(0))?;
    if env_count == 0 {
        if let Ok(text) = fs::read_to_string(legacy.pip_envs_file()) {
            if let Ok(store) = serde_json::from_str::<EnvStore>(&text) {
                for env in store.envs {
                    conn.execute(
                        "INSERT OR IGNORE INTO pip_envs
                            (id, name, python_path, python_version, pip_version, manager)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            env.id,
                            env.name,
                            env.python_path,
                            env.python_version,
                            env.pip_version,
                            env.manager
                        ],
                    )?;
                }
            }
        }
    }

    let pref_count: i64 = conn.query_row("SELECT COUNT(*) FROM module_prefs", [], |row| row.get(0))?;
    if pref_count == 0 {
        if let Ok(text) = fs::read_to_string(legacy.module_prefs_file()) {
            if let Ok(state) = serde_json::from_str::<ModulePrefsState>(&text) {
                for pref in state.modules {
                    conn.execute(
                        "INSERT OR IGNORE INTO module_prefs(id, visible, pinned, sort_order)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![
                            pref.id,
                            pref.visible as i32,
                            pref.pinned as i32,
                            pref.order
                        ],
                    )?;
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::module_prefs::ModulePref;
    use std::env;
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
            "envtoys-db-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn app_prefs_roundtrip_upsert() {
        let dir = temp_dir("prefs");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        assert_eq!(db.pref_get("theme_mode"), None);
        db.pref_set("theme_mode", "dark").expect("set");
        db.pref_set("theme_accent", "iris").expect("set");
        assert_eq!(db.pref_get("theme_mode").as_deref(), Some("dark"));
        assert_eq!(db.pref_get("theme_accent").as_deref(), Some("iris"));
        db.pref_set("theme_mode", "light").expect("overwrite");
        assert_eq!(db.pref_get("theme_mode").as_deref(), Some("light"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_json_migrated_once() {
        let dir = temp_dir("migrate");
        fs::write(
            dir.join("pip-envs.json"),
            r#"{"envs":[{"id":"k1","name":"Kotlin Env","pythonPath":"C:\\Python312\\python.exe","pythonVersion":"3.12.1","pipVersion":"uv 0.14.0","manager":"uv"}]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("ui-modules.json"),
            r#"{"modules":[{"id":"pip","visible":true,"pinned":true,"order":2}]}"#,
        )
        .unwrap();

        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        let conn = db.connect().expect("connect");
        let env_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM pip_envs", [], |r| r.get(0))
            .unwrap();
        let pref_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM module_prefs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(env_count, 1);
        assert_eq!(pref_count, 1);

        let pref: ModulePref = conn
            .query_row(
                "SELECT id, visible, pinned, sort_order FROM module_prefs WHERE id = ?1",
                params!["pip"],
                |r| {
                    Ok(ModulePref {
                        id: r.get(0)?,
                        visible: r.get::<_, i32>(1)? != 0,
                        pinned: r.get::<_, i32>(2)? != 0,
                        order: r.get(3)?,
                    })
                },
            )
            .unwrap();
        assert_eq!(pref.id, "pip");
        assert!(pref.pinned);
        let _ = fs::remove_dir_all(&dir);
    }
}
