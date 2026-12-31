//! Go 在线目录源：官方 `https://go.dev/dl/?mode=json&include=all`。
//!
//! 只选 `windows/amd64` 的 `.zip` 归档（非 `.msi` 安装器），带官方 size 与 SHA-256。
//! 目录 TTL 内复用 `<存储目录>/cache`，网络失败时回退旧缓存；下载本身按候选镜像尝试。
//! 所有网络请求在后台执行器里调用，UI 线程不阻塞。

use std::time::Duration;

use serde_json::Value;

use crate::core::catalog_cache;
use crate::core::gh_proxy;
use crate::plugins::go::models::{GoRelease, compare_versions, install_id};

/// 在线目录缓存键（落在 `<存储目录>/cache`）。
const CATALOG_CACHE_KEY: &str = "go-catalog-v1";

pub const GO_RELEASES_URL: &str = "https://go.dev/dl/?mode=json&include=all";

/// 目录最多展示的稳定版本条数。
const CATALOG_LIMIT: usize = 36;
/// 归档最小体积（防错误页）。
pub const MIN_ARCHIVE_BYTES: u64 = 20 * 1024 * 1024;

fn http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(45))
            .timeout_write(Duration::from_secs(45))
            .build()
    })
}

fn get_json(url: &str) -> Result<Value, String> {
    let response = http_agent()
        .get(url)
        .set("Accept", "application/json")
        .call()
        .map_err(|err| format!("请求 Go 官方目录失败: {err}"))?;
    let body = response
        .into_string()
        .map_err(|err| format!("读取 Go 官方目录响应失败: {err}"))?;
    serde_json::from_str(&body).map_err(|err| format!("解析 Go 官方目录响应失败: {err}"))
}

/// 获取在线目录：TTL 内复用缓存，网络失败回退旧缓存。
pub fn fetch_catalog() -> Result<Vec<GoRelease>, String> {
    fetch_catalog_inner(false)
}

/// 跳过 TTL 强制重新拉取在线目录（仍保留网络失败时的旧缓存兜底）。
pub fn fetch_catalog_fresh() -> Result<Vec<GoRelease>, String> {
    fetch_catalog_inner(true)
}

fn fetch_catalog_inner(force: bool) -> Result<Vec<GoRelease>, String> {
    catalog_cache::load_or_fetch(
        CATALOG_CACHE_KEY,
        catalog_cache::CATALOG_TTL,
        force,
        fetch_catalog_remote,
    )
}

fn fetch_catalog_remote() -> Result<Vec<GoRelease>, String> {
    let root = get_json(GO_RELEASES_URL)?;
    parse_releases(&root)
}

/// 解析 go.dev JSON：仅保留稳定版、当前平台 zip 归档且带合法 SHA-256 的条目。
pub fn parse_releases(root: &Value) -> Result<Vec<GoRelease>, String> {
    let items = root.as_array().ok_or_else(|| "目录源响应格式不正确".to_string())?;
    let mut releases = Vec::new();
    for item in items {
        if item.get("stable").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(version) = item.get("version").and_then(Value::as_str) else {
            continue;
        };
        let Some(files) = item.get("files").and_then(Value::as_array) else {
            continue;
        };
        for file in files {
            if file.get("os").and_then(Value::as_str) != Some("windows")
                || file.get("arch").and_then(Value::as_str) != Some("amd64")
                || file.get("kind").and_then(Value::as_str) != Some("archive")
            {
                continue;
            }
            let Some(filename) = file.get("filename").and_then(Value::as_str) else {
                continue;
            };
            if !filename.to_ascii_lowercase().ends_with(".zip") {
                continue;
            }
            let Some(sha256) = file.get("sha256").and_then(Value::as_str) else {
                continue;
            };
            let sha256 = sha256.trim().to_ascii_lowercase();
            if !is_sha256_hex(&sha256) {
                continue;
            }
            releases.push(GoRelease {
                id: install_id(version),
                version: version.to_string(),
                url: format!("https://go.dev/dl/{filename}"),
                sha256,
                size: file.get("size").and_then(Value::as_u64).unwrap_or(0),
                archive_name: filename.to_string(),
                local_path: None,
            });
        }
    }
    if releases.is_empty() {
        return Err("当前平台未找到带 SHA-256 的 Go zip 归档".to_string());
    }
    releases.sort_by(|a, b| compare_versions(&b.version, &a.version));
    releases.dedup_by(|a, b| a.version == b.version);
    releases.truncate(CATALOG_LIMIT);
    Ok(releases)
}

/// 校验 SHA-256 字符串格式（64 位十六进制）。
pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 生成按优先级排列的下载候选地址；非 GitHub 归档直连官方地址。
pub fn download_candidates(url: &str, gh_proxy_enabled: bool) -> Vec<String> {
    gh_proxy::download_candidates(url, gh_proxy_enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_releases_keeps_only_stable_windows_zip_with_sha256() {
        let sha = "a".repeat(64);
        let root = json!([
            {
                "version": "go1.27.5",
                "stable": true,
                "files": [
                    {
                        "filename": "go1.27.5.windows-amd64.zip",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "archive",
                        "sha256": sha,
                        "size": 79174232
                    },
                    {
                        "filename": "go1.27.5.windows-amd64.msi",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "installer",
                        "sha256": sha,
                        "size": 70000000
                    }
                ]
            },
            {
                "version": "go1.28rc1",
                "stable": false,
                "files": [
                    {
                        "filename": "go1.28rc1.windows-amd64.zip",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "archive",
                        "sha256": sha,
                        "size": 84648566
                    }
                ]
            },
            {
                "version": "go1.27.4",
                "stable": true,
                "files": [
                    {
                        "filename": "go1.27.4.windows-amd64.zip",
                        "os": "windows",
                        "arch": "amd64",
                        "kind": "archive",
                        "sha256": "invalid",
                        "size": 79077744
                    }
                ]
            }
        ]);
        let releases = parse_releases(&root).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].version, "go1.27.5");
        assert_eq!(releases[0].id, "go-1.27.5");
        assert_eq!(releases[0].url, "https://go.dev/dl/go1.27.5.windows-amd64.zip");
        assert_eq!(releases[0].sha256, sha);
        assert_eq!(releases[0].size, 79174232);
        assert!(releases[0].local_path.is_none());
    }

    #[test]
    fn sha256_format_validation() {
        assert!(is_sha256_hex(&"0f".repeat(32)));
        assert!(!is_sha256_hex(&"0f".repeat(31)));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }
}
