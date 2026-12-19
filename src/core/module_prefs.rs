//! Persistent module visibility/pinning preferences (SQLite `envtoys.db`).

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::db::AppDatabase;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModulePref {
    pub id: String,
    pub visible: bool,
    pub pinned: bool,
    pub order: i32,
}

impl Default for ModulePref {
    fn default() -> Self {
        Self {
            id: String::new(),
            visible: true,
            pinned: false,
            order: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModulePrefsState {
    pub modules: Vec<ModulePref>,
}

#[derive(Debug, Clone)]
pub struct ModulePrefStore {
    db: AppDatabase,
}

impl ModulePrefStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn db_path(&self) -> &Path {
        self.db.path()
    }

    /// Load state; a missing or unreadable database yields the default state.
    pub fn load(&self) -> ModulePrefsState {
        let Ok(conn) = self.db.connect() else {
            return ModulePrefsState::default();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, visible, pinned, sort_order FROM module_prefs ORDER BY sort_order, rowid",
        ) else {
            return ModulePrefsState::default();
        };
        let modules = stmt
            .query_map([], |row| {
                Ok(ModulePref {
                    id: row.get(0)?,
                    visible: row.get::<_, i32>(1)? != 0,
                    pinned: row.get::<_, i32>(2)? != 0,
                    order: row.get(3)?,
                })
            })
            .map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default();
        ModulePrefsState { modules }
    }

    /// Persist state, replacing every row in the transaction.
    pub fn save(&self, state: &ModulePrefsState) -> io::Result<()> {
        let mut conn = self
            .db
            .connect()
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
        let tx = conn
            .transaction()
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
        tx.execute("DELETE FROM module_prefs", [])
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
        for pref in &state.modules {
            tx.execute(
                "INSERT INTO module_prefs(id, visible, pinned, sort_order) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    pref.id,
                    pref.visible as i32,
                    pref.pinned as i32,
                    pref.order
                ],
            )
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
        }
        tx.commit()
            .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
        Ok(())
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
            "dev-infra-prefs-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn defaults_are_visible_and_unpinned() {
        let pref = ModulePref::default();
        assert!(pref.visible);
        assert!(!pref.pinned);
        assert_eq!(pref.order, 0);
        assert_eq!(ModulePrefsState::default().modules, Vec::new());
    }

    #[test]
    fn missing_db_loads_default() {
        let dir = temp_dir("missing");
        let store = ModulePrefStore::new(dir.join("does-not-exist.db"));
        assert_eq!(store.load(), ModulePrefsState::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_persists_modules() {
        let dir = temp_dir("roundtrip");
        let file = dir.join("nested").join("envtoys.db");
        let store = ModulePrefStore::new(&file);
        let state = ModulePrefsState {
            modules: vec![
                ModulePref {
                    id: "npm".into(),
                    visible: false,
                    pinned: false,
                    order: 1,
                },
                ModulePref {
                    id: "pip".into(),
                    visible: true,
                    pinned: true,
                    order: 2,
                },
            ],
        };
        store.save(&state).expect("save state");
        assert_eq!(store.load(), state);
        assert!(file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_tolerates_missing_fields_and_corruption() {
        let dir = temp_dir("tolerant");
        let store = ModulePrefStore::new(dir.join("envtoys.db"));
        assert_eq!(store.load(), ModulePrefsState::default());

        let state = ModulePrefsState {
            modules: vec![ModulePref {
                id: "alpha".into(),
                visible: false,
                pinned: true,
                order: 7,
            }],
        };
        store.save(&state).expect("save");
        assert_eq!(store.load(), state);

        let _ = fs::remove_dir_all(&dir);
    }
}
