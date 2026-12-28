//! 在线版本目录的本地磁盘缓存：落在应用「存储目录」下的 `cache/`，而不是 APPDATA。
//!
//! 只在后台线程调用：网络成功时写入缓存，TTL 内直接复用；网络失败时回退到已过期的
//! 旧缓存，使断网场景仍可浏览历史版本目录。损坏或非法缓存文件被静默丢弃。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::core::service_config::ServiceConfig;

/// 在线版本目录默认有效时长（6 小时）。
pub const CATALOG_TTL: Duration = Duration::from_secs(6 * 3600);
/// 校验值清单有效时长（24 小时）。
pub const CHECKSUMS_TTL: Duration = Duration::from_secs(24 * 3600);

/// 当前配置对应的缓存目录（`<存储目录>/cache`）。
pub fn cache_dir() -> PathBuf {
    ServiceConfig::load().cache_dir_path()
}

/// 读取未过期的缓存；缺失、过期或解析失败返回 `None`。
pub fn read<T: DeserializeOwned>(key: &str, ttl: Duration) -> Option<T> {
    read_from(&cache_dir(), key, Some(ttl))
}

/// 忽略有效期读取缓存（仅在网络失败时作为兜底）。
pub fn read_stale<T: DeserializeOwned>(key: &str) -> Option<T> {
    read_from(&cache_dir(), key, None)
}

/// 写入缓存：先写临时文件再重命名，避免读到半截 JSON。
pub fn write<T: Serialize>(key: &str, value: &T) {
    write_to(&cache_dir(), key, value);
}

/// 清空缓存目录里的全部 JSON 缓存，返回删除的文件数。
pub fn clear() -> usize {
    clear_dir(&cache_dir())
}

/// 先读缓存，未命中或 `force` 时调用 `fetch` 并写回；网络失败时回退到过期缓存。
pub fn load_or_fetch<T, F>(key: &str, ttl: Duration, force: bool, fetch: F) -> Result<T, String>
where
    T: Serialize + DeserializeOwned,
    F: FnOnce() -> Result<T, String>,
{
    if !force && let Some(cached) = read::<T>(key, ttl) {
        return Ok(cached);
    }
    match fetch() {
        Ok(value) => {
            write(key, &value);
            Ok(value)
        }
        Err(err) => match read_stale::<T>(key) {
            Some(stale) => {
                tracing::warn!("catalog_cache: 使用过期缓存 {key}（{err}）");
                Ok(stale)
            }
            None => Err(err),
        },
    }
}

fn safe_key(key: &str) -> Option<&str> {
    (!key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(key)
}

fn file_path(dir: &Path, key: &str) -> Option<PathBuf> {
    safe_key(key).map(|k| dir.join(format!("{k}.json")))
}

fn read_from<T: DeserializeOwned>(dir: &Path, key: &str, ttl: Option<Duration>) -> Option<T> {
    let path = file_path(dir, key)?;
    let meta = fs::metadata(&path).ok()?;
    if let Some(ttl) = ttl {
        let age = meta.modified().ok()?.elapsed().ok()?;
        if age > ttl {
            return None;
        }
    }
    let text = fs::read_to_string(&path).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(_) => {
            // 损坏的缓存文件删掉，避免每次启动反复解析失败。
            let _ = fs::remove_file(&path);
            None
        }
    }
}

fn write_to<T: Serialize>(dir: &Path, key: &str, value: &T) {
    let Some(path) = file_path(dir, key) else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(text) = serde_json::to_string(value) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, &path);
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn clear_dir(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_cache = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json") || e.eq_ignore_ascii_case("tmp"));
        if is_cache && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-catalog-cache-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn roundtrip_and_ttl_expiry() {
        let dir = temp_dir();
        write_to(&dir, "jdk-catalog", &vec!["21.0.1", "21.0.2"]);
        assert_eq!(
            read_from::<Vec<String>>(&dir, "jdk-catalog", Some(CATALOG_TTL)),
            Some(vec!["21.0.1".into(), "21.0.2".into()])
        );
        assert_eq!(
            read_from::<Vec<String>>(&dir, "jdk-catalog", Some(Duration::ZERO)),
            None
        );
        assert_eq!(
            read_from::<Vec<String>>(&dir, "jdk-catalog", None),
            Some(vec!["21.0.1".into(), "21.0.2".into()])
        );
        assert_eq!(clear_dir(&dir), 1);
        assert_eq!(read_from::<Vec<String>>(&dir, "jdk-catalog", None), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cache_is_discarded_and_unsafe_keys_rejected() {
        let dir = temp_dir();
        fs::write(dir.join("bad.json"), "{not json").expect("write bad cache");
        assert_eq!(read_from::<Vec<String>>(&dir, "bad", None), None);
        assert!(!dir.join("bad.json").exists());
        assert!(file_path(&dir, "../escape").is_none());
        assert!(file_path(&dir, "").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
