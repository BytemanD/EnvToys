//! Persistent module visibility/pinning preferences (`ui-modules.json`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    path: PathBuf,
}

impl ModulePrefStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load state; a missing, unreadable or corrupt file yields the default state.
    pub fn load(&self) -> ModulePrefsState {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return ModulePrefsState::default();
        };
        serde_json::from_str::<ModulePrefsState>(&text).unwrap_or_default()
    }

    /// Persist state as pretty-printed JSON, creating parent directories as needed.
    pub fn save(&self, state: &ModulePrefsState) -> io::Result<()> {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(state)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        fs::write(&self.path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn missing_file_loads_default() {
        let dir = temp_dir("missing");
        let store = ModulePrefStore::new(dir.join("does-not-exist.json"));
        assert_eq!(store.load(), ModulePrefsState::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrip_creates_parents_and_matches_kotlin_json() {
        let dir = temp_dir("roundtrip");
        let file = dir.join("nested").join("ui-modules.json");
        let store = ModulePrefStore::new(&file);
        let state = ModulePrefsState {
            modules: vec![
                ModulePref {
                    id: "pip".into(),
                    visible: true,
                    pinned: true,
                    order: 2,
                },
                ModulePref {
                    id: "npm".into(),
                    visible: false,
                    pinned: false,
                    order: 1,
                },
            ],
        };
        store.save(&state).expect("save state");
        assert_eq!(store.load(), state);

        let raw = fs::read_to_string(&file).expect("read saved file");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        let modules = value["modules"].as_array().expect("modules array");
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0]["id"], "pip");
        assert_eq!(modules[0]["visible"], true);
        assert_eq!(modules[0]["pinned"], true);
        assert_eq!(modules[0]["order"], 2);
        assert!(raw.contains('\n'), "expected pretty printed json");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_tolerates_missing_fields_unknown_fields_and_corruption() {
        let dir = temp_dir("tolerant");
        let file = dir.join("ui-modules.json");
        let store = ModulePrefStore::new(&file);

        fs::write(
            &file,
            r#"{"modules":[{"id":"alpha","pinned":true,"unknown":"ignored","visible":false,"order":7}],"extra":1}"#,
        )
        .unwrap();
        assert_eq!(
            store.load(),
            ModulePrefsState {
                modules: vec![ModulePref {
                    id: "alpha".into(),
                    visible: false,
                    pinned: true,
                    order: 7,
                }],
            }
        );

        fs::write(&file, r#"{"modules":[{"id":"beta"}]}"#).unwrap();
        assert_eq!(
            store.load(),
            ModulePrefsState {
                modules: vec![ModulePref {
                    id: "beta".into(),
                    visible: true,
                    pinned: false,
                    order: 0,
                }],
            }
        );

        fs::write(&file, r#"{"other":true}"#).unwrap();
        assert_eq!(store.load(), ModulePrefsState::default());

        fs::write(&file, "{not valid json").unwrap();
        assert_eq!(store.load(), ModulePrefsState::default());

        fs::write(&file, r#"{"modules":"oops"}"#).unwrap();
        assert_eq!(store.load(), ModulePrefsState::default());

        let _ = fs::remove_dir_all(&dir);
    }
}
