//! 下载包统一落盘、复用与过期清理：所有在线归档都落在 `<存储目录>/downloads/<模块>`。
//!
//! 下载期间统一使用 `<最终文件名>.downloading` 作为临时名，下载并校验通过后原子改名为
//! 最终文件，避免半截包被误当可用归档；安装成功后按配置决定立即删除或保留若干天复用。
//! 应用启动时后台静默清理一次残留 `.downloading` 与过期归档，之后每 24 小时复查一次。

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::core::service_config::ServiceConfig;

/// 未完成下载文件的统一后缀。
pub const DOWNLOADING_SUFFIX: &str = ".downloading";
/// 后台复查间隔：首次启动立即执行，之后每 24 小时一次。
pub const CLEANUP_INTERVAL: Duration = Duration::from_secs(24 * 3600);

/// 复用本地缓存时的校验条件（`0` / `None` 表示不做该项校验）。
#[derive(Clone, Copy, Default)]
pub struct ArchiveCheck<'a> {
    pub min_bytes: u64,
    pub expected_size: Option<u64>,
    pub expected_sha256: Option<&'a str>,
    pub expected_sha512: Option<&'a str>,
}

/// 某模块的下载目录：`<存储目录>/downloads/<module>`。
pub fn module_dir(module: &str) -> PathBuf {
    ServiceConfig::load().downloads_dir_path().join(module)
}

/// 按稳定文件名返回某模块的归档路径；只取文件名，避免目录条目注入子路径。
pub fn archive_path(module: &str, file_name: &str) -> PathBuf {
    let name = Path::new(file_name)
        .file_name()
        .unwrap_or_else(|| OsStr::new("archive"));
    module_dir(module).join(name)
}

/// 返回下载中的临时文件路径：在最终文件名后追加 `.downloading`。
pub fn downloading_path(final_path: &Path) -> PathBuf {
    let mut name = final_path.as_os_str().to_os_string();
    name.push(DOWNLOADING_SUFFIX);
    PathBuf::from(name)
}

/// 若最终归档已存在且通过本地校验，直接复用；损坏或过期校验失败的文件会删除后返回 `None`。
/// 不发起任何网络请求，也不刷新 mtime，保证保留期仍从下载完成时刻计算。
pub fn cached_archive(path: &Path, check: &ArchiveCheck<'_>) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let Ok(meta) = fs::metadata(path) else {
        return None;
    };
    let size = meta.len();
    if (check.min_bytes > 0 && size < check.min_bytes)
        || check.expected_size.is_some_and(|expected| expected > 0 && expected != size)
    {
        tracing::debug!(path = %path.display(), size, "download_store: drop invalid cached archive");
        let _ = fs::remove_file(path);
        return None;
    }
    let want_sha256 = check.expected_sha256.filter(|v| !v.is_empty());
    let want_sha512 = check.expected_sha512.filter(|v| !v.is_empty());
    if want_sha256.is_some() || want_sha512.is_some() {
        let (sha256, sha512) = match hash_archive(path, want_sha256.is_some(), want_sha512.is_some()) {
            Ok(pair) => pair,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "download_store: hash cached archive failed");
                let _ = fs::remove_file(path);
                return None;
            }
        };
        if want_sha256.is_some_and(|expected| sha256.as_deref() != Some(&expected.to_ascii_lowercase()))
            || want_sha512.is_some_and(|expected| sha512.as_deref() != Some(&expected.to_ascii_lowercase()))
        {
            tracing::debug!(path = %path.display(), "download_store: drop cached archive with hash mismatch");
            let _ = fs::remove_file(path);
            return None;
        }
    }
    tracing::info!(path = %path.display(), "download_store: reuse cached archive");
    Some(path.to_path_buf())
}

/// 流式计算本地归档的 SHA-256 / SHA-512（按需要计算）。
pub fn hash_archive(path: &Path, sha256: bool, sha512: bool) -> Result<(Option<String>, Option<String>), String> {
    use sha2::{Digest, Sha256, Sha512};
    use std::io::Read;

    let mut file = fs::File::open(path).map_err(|err| format!("打开归档失败：{err}"))?;
    let mut h256 = Sha256::new();
    let mut h512 = Sha512::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|err| format!("读取归档失败：{err}"))?;
        if n == 0 {
            break;
        }
        if sha256 {
            h256.update(&buf[..n]);
        }
        if sha512 {
            h512.update(&buf[..n]);
        }
    }
    Ok((
        sha256.then(|| hex::encode(h256.finalize())),
        sha512.then(|| hex::encode(h512.finalize())),
    ))
}

/// 下载完成并校验通过后，把 `.downloading` 原子改名为最终文件；失败时清理临时文件。
pub fn finalize_download(downloading: &Path, final_path: &Path) -> Result<(), String> {
    if let Some(parent) = final_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| format!("创建下载目录失败：{err}"))?;
    }
    if let Err(err) = fs::rename(downloading, final_path) {
        let _ = fs::remove_file(downloading);
        return Err(format!("保存下载归档失败：{err}"));
    }
    tracing::info!(path = %final_path.display(), "download_store: download finalized");
    Ok(())
}

/// 删除校验失败或中途放弃的归档文件。
pub fn discard_archive(path: &Path) {
    let _ = fs::remove_file(path);
}

/// 安装成功后按配置处理 EnvToys 下载的归档；用户手选的本地 zip 不传进来。
pub fn delete_after_install(path: &Path) {
    if ServiceConfig::load().download_delete_immediately {
        if let Err(err) = fs::remove_file(path) {
            tracing::warn!(path = %path.display(), error = %err, "download_store: delete archive after install failed");
        } else {
            tracing::info!(path = %path.display(), "download_store: deleted archive after install");
        }
    }
}

/// 清理一次 `<存储目录>/downloads`：删除所有残留 `.downloading`，以及超过保留期的归档；
/// 当配置为「安装后立即删除」时，残留的最终归档也一并清理。仅写日志，不触碰 UI。
pub fn cleanup_expired() -> (usize, usize) {
    let cfg = ServiceConfig::load();
    let root = cfg.downloads_dir_path();
    if !root.is_dir() {
        return (0, 0);
    }
    let retain = Duration::from_secs(u64::from(cfg.download_retain_days) * 24 * 3600);
    let now = SystemTime::now();
    let mut stacks = vec![root.clone()];
    let mut dirs = Vec::new();
    let mut partial_removed = 0usize;
    let mut expired_removed = 0usize;

    while let Some(dir) = stacks.pop() {
        dirs.push(dir.clone());
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                stacks.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let is_partial = entry
                .file_name()
                .to_string_lossy()
                .ends_with(DOWNLOADING_SUFFIX);
            let expired = cfg.download_delete_immediately
                || entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .is_some_and(|mtime| now.duration_since(mtime).unwrap_or_default() >= retain);
            if !is_partial && !expired {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                if is_partial {
                    partial_removed += 1;
                } else {
                    expired_removed += 1;
                }
                tracing::debug!(path = %path.display(), "download_store: removed stale download");
            }
        }
    }

    // 自底向上清理空子目录，保留 downloads 根目录本身。
    for dir in dirs.into_iter().rev().filter(|d| d != &root) {
        let _ = fs::remove_dir(dir);
    }
    if partial_removed > 0 || expired_removed > 0 {
        tracing::info!(partial_removed, expired_removed, "download_store: cleanup completed");
    }
    (partial_removed, expired_removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_root(tag: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "envtoys-download-store-{tag}-{}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn downloading_suffix_and_finalize() {
        let root = temp_root("finalize");
        let final_path = root.join("jdk").join("jdk.zip");
        let partial = downloading_path(&final_path);
        assert!(partial.to_string_lossy().ends_with("jdk.zip.downloading"));
        fs::create_dir_all(partial.parent().unwrap()).unwrap();
        let mut f = fs::File::create(&partial).unwrap();
        f.write_all(b"payload").unwrap();
        drop(f);
        finalize_download(&partial, &final_path).unwrap();
        assert!(!partial.exists());
        assert_eq!(fs::read(&final_path).unwrap(), b"payload");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cached_archive_rejects_bad_size_and_hash() {
        let root = temp_root("cache");
        let path = root.join("maven.zip");
        fs::write(&path, b"payload").unwrap();
        assert!(cached_archive(&path, &ArchiveCheck { min_bytes: 1, ..Default::default() }).is_some());
        assert!(cached_archive(&path, &ArchiveCheck { expected_size: Some(999), ..Default::default() }).is_none());
        assert!(!path.exists());
        fs::write(&path, b"payload").unwrap();
        let bad_hash = "00".repeat(32);
        assert!(cached_archive(&path, &ArchiveCheck { expected_sha256: Some(&bad_hash), ..Default::default() }).is_none());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(root);
    }
}
