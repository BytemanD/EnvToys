//! JDK 在线目录源：默认使用 Adoptium（Temurin）官方 API 获取 zip 归档及 SHA-256。
//!
//! 只选 `binary.package`（zip），不选 `binary.installer`（exe/msi）：归档包可解压到
//! 应用指定目录、免提权、不写注册表，与 JetBrains 的 JDK 下载机制一致。
//! 所有网络请求在后台执行器里调用，UI 线程不阻塞。

use std::time::Duration;

use serde_json::Value;

use crate::core::catalog_cache;
use crate::plugins::java::jdk::models::{JdkRelease, compare_versions, install_id};

/// 在线目录缓存键（落在 `<存储目录>/cache`）。
const CATALOG_CACHE_KEY: &str = "jdk-catalog-v1";

pub const ADOPTIUM_RELEASES_URL: &str = "https://api.adoptium.net/v3/info/available_releases";
pub const ADOPTIUM_VENDOR: &str = "Temurin";

/// 目录可展示的最低主版本号；低于此版本（如 8/11/16）不在在线目录中列出。
pub const MIN_MAJOR: u32 = 17;

/// 每个活跃主版本拉取的最近 GA 数量。
const PAGE_SIZE: u32 = 5;
/// 聚合后目录的最大条数。
const CATALOG_LIMIT: usize = 50;

fn http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .timeout_write(Duration::from_secs(20))
            .build()
    })
}

fn get_json(url: &str) -> Result<Value, String> {
    let response = http_agent()
        .get(url)
        .set("Accept", "application/json")
        .call()
        .map_err(|err| format!("请求目录源失败: {err}"))?;
    let body = response
        .into_string()
        .map_err(|err| format!("读取目录源响应失败: {err}"))?;
    serde_json::from_str(&body).map_err(|err| format!("解析目录源响应失败: {err}"))
}

/// 当前平台对应的 Adoptium `os` / `architecture` 参数。
pub fn platform_target() -> (&'static str, &'static str) {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "x64"
    };
    (os, arch)
}

/// 查询可安装的主版本号，按降序排列。
pub fn fetch_available_majors() -> Result<Vec<u32>, String> {
    let root = get_json(ADOPTIUM_RELEASES_URL)?;
    parse_available_majors(&root)
}

pub fn parse_available_majors(root: &Value) -> Result<Vec<u32>, String> {
    let mut majors: Vec<u32> = root
        .get("available_releases")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_u64)
                .filter_map(|n| u32::try_from(n).ok())
                .collect()
        })
        .unwrap_or_default();
    if majors.is_empty() {
        return Err("目录源未返回可用 JDK 版本".to_string());
    }
    majors.sort_unstable_by(|a, b| b.cmp(a));
    majors.dedup();
    Ok(majors)
}

/// 选择需要聚合的活跃主版本：所有在维护的 LTS 加最新特性版本，且不低于 [`MIN_MAJOR`]。
///
/// 缺失对应字段时回退到 `available_releases` 中最高的几个版本，避免目录源字段调整导致空列表。
pub fn active_majors(root: &Value) -> Vec<u32> {
    let push_u64 = |out: &mut Vec<u32>, value: Option<&Value>| {
        if let Some(n) = value.and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()) {
            if n >= MIN_MAJOR && !out.contains(&n) {
                out.push(n);
            }
        }
    };

    let mut majors = Vec::new();
    if let Some(lts) = root.get("available_lts_releases").and_then(Value::as_array) {
        for n in lts {
            push_u64(&mut majors, Some(n));
        }
    }
    push_u64(&mut majors, root.get("most_recent_feature_release"));

    if majors.is_empty() {
        if let Ok(all) = parse_available_majors(root) {
            majors = all.into_iter().filter(|m| *m >= MIN_MAJOR).take(4).collect();
        }
    }
    majors.sort_unstable_by(|a, b| b.cmp(a));
    majors
}

/// 某个主版本最近 GA 归档列表地址（`feature_releases`，含多个历史点版本）。
pub fn feature_releases_url(major: u32, page_size: u32) -> String {
    let (os, arch) = platform_target();
    format!(
        "https://api.adoptium.net/v3/assets/feature_releases/{major}/ga?architecture={arch}&image_type=jdk&os={os}&page=0&page_size={page_size}&sort_order=DESC&vendor=eclipse"
    )
}

/// 获取在线目录：TTL 内复用 `<存储目录>/cache` 缓存，网络失败回退旧缓存。
pub fn fetch_catalog() -> Result<Vec<JdkRelease>, String> {
    fetch_catalog_inner(false)
}

/// 跳过 TTL 强制重新拉取在线目录（仍保留网络失败时的旧缓存兜底）。
pub fn fetch_catalog_fresh() -> Result<Vec<JdkRelease>, String> {
    fetch_catalog_inner(true)
}

fn fetch_catalog_inner(force: bool) -> Result<Vec<JdkRelease>, String> {
    catalog_cache::load_or_fetch(
        CATALOG_CACHE_KEY,
        catalog_cache::CATALOG_TTL,
        force,
        fetch_catalog_remote,
    )
}

/// 聚合所有活跃主版本的最近 GA，按版本号全局降序、按 id 去重并截断到 [`CATALOG_LIMIT`]。
///
/// 各主版本请求在线程内并发执行；单个主版本失败不影响其他版本，全部失败才返回错误。
fn fetch_catalog_remote() -> Result<Vec<JdkRelease>, String> {
    let root = get_json(ADOPTIUM_RELEASES_URL)?;
    let majors = active_majors(&root);
    if majors.is_empty() {
        return Err("目录源未返回可用的活跃 JDK 主版本".to_string());
    }

    let outcomes: Vec<Result<Vec<JdkRelease>, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = majors
            .iter()
            .map(|&major| {
                scope.spawn(move || {
                    let url = feature_releases_url(major, PAGE_SIZE);
                    get_json(&url).and_then(|value| parse_feature_releases(&value, major))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("目录请求线程失败".into()))).collect()
    });

    let mut releases = Vec::new();
    let mut errors = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(items) => releases.extend(items),
            Err(err) => errors.push(err),
        }
    }
    if releases.is_empty() {
        return Err(errors.into_iter().next().unwrap_or_else(|| "未获取到任何 JDK 归档".into()));
    }

    releases.sort_by(|a, b| compare_versions(&b.version, &a.version));
    releases.dedup_by(|a, b| a.id == b.id);
    releases.truncate(CATALOG_LIMIT);
    Ok(releases)
}

/// 解析 `/v3/assets/feature_releases/{major}/ga` 响应。
///
/// 与 `assets/latest` 不同，每个 release 节点下是 `binaries` 数组；只保留带 SHA-256 的 zip 包。
pub fn parse_feature_releases(root: &Value, major: u32) -> Result<Vec<JdkRelease>, String> {
    let items = root.as_array().ok_or_else(|| "目录源响应格式不正确".to_string())?;
    let mut releases = Vec::new();
    for item in items {
        let version_name = item
            .get("release_name")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let detected_major = item
            .get("version")
            .and_then(|v| v.get("major"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(major);
        let Some(binaries) = item.get("binaries").and_then(Value::as_array) else {
            continue;
        };
        for binary in binaries {
            let Some(package) = binary.get("package") else {
                continue;
            };
            let Some(link) = package.get("link").and_then(Value::as_str) else {
                continue;
            };
            if !link.to_ascii_lowercase().ends_with(".zip") {
                continue;
            }
            let Some(sha256) = package.get("checksum").and_then(Value::as_str) else {
                continue;
            };
            let sha256 = sha256.trim().to_ascii_lowercase();
            if !is_sha256_hex(&sha256) {
                continue;
            }
            let name = package
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| link.rsplit('/').next().unwrap_or("jdk.zip"));
            releases.push(JdkRelease {
                id: install_id(ADOPTIUM_VENDOR, version_name),
                vendor: ADOPTIUM_VENDOR.to_string(),
                version: version_name.to_string(),
                major: detected_major,
                url: link.to_string(),
                sha256,
                size: package.get("size").and_then(Value::as_u64).unwrap_or(0),
                archive_name: name.to_string(),
                local_path: None,
            });
        }
    }
    if releases.is_empty() {
        return Err("当前平台未找到带 SHA-256 的 JDK zip 归档".to_string());
    }
    Ok(releases)
}

/// 校验 SHA-256 字符串格式（64 位十六进制）。
pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_available_majors_sorts_descending_and_dedups() {
        let root = json!({ "available_releases": [8, 21, 17, 21, 11, 16] });
        assert_eq!(parse_available_majors(&root).unwrap(), vec![21, 17, 16, 11, 8]);
        assert!(parse_available_majors(&json!({})).is_err());
    }

    #[test]
    fn active_majors_prefers_lts_and_latest() {
        let root = json!({
            "available_releases": [8, 11, 17, 21, 25],
            "available_lts_releases": [17, 21],
            "most_recent_feature_release": 25
        });
        assert_eq!(active_majors(&root), vec![25, 21, 17]);

        // 字段缺失时回退到 available_releases 中 >=17 的前 4 个。
        let fallback = json!({ "available_releases": [8, 11, 17, 21, 22, 23, 24] });
        assert_eq!(active_majors(&fallback), vec![24, 23, 22, 21]);
    }

    #[test]
    fn parse_feature_releases_keeps_only_zip_with_sha256() {
        let sha = "a".repeat(64);
        let root = json!([
            {
                "release_name": "jdk-21.0.13+2",
                "version": { "major": 21 },
                "binaries": [
                    {
                        "package": {
                            "link": "https://example.com/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_2.zip",
                            "name": "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_2.zip",
                            "checksum": sha,
                            "size": 205447663
                        }
                    },
                    {
                        "package": {
                            "link": "https://example.com/jdk-21.msi",
                            "name": "jdk-21.msi",
                            "checksum": sha
                        }
                    }
                ]
            },
            {
                "release_name": "jdk-21.0.12+1",
                "version": { "major": 21 },
                "binaries": [
                    { "package": { "link": "https://example.com/no-checksum.zip" } }
                ]
            }
        ]);
        let releases = parse_feature_releases(&root, 21).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].vendor, "Temurin");
        assert_eq!(releases[0].major, 21);
        assert_eq!(releases[0].version, "jdk-21.0.13+2");
        assert_eq!(releases[0].id, "temurin-jdk-21.0.13+2");
        assert_eq!(releases[0].sha256, sha);
        assert_eq!(releases[0].size, 205447663);
        assert!(releases[0].local_path.is_none());
    }

    #[test]
    fn sha256_format_validation() {
        assert!(is_sha256_hex(&"0f".repeat(32)));
        assert!(!is_sha256_hex(&"0f".repeat(31)));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }
}
