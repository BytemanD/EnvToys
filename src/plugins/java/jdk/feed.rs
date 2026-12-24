//! JDK 在线目录源：默认使用 Adoptium（Temurin）官方 API 获取 zip 归档及 SHA-256。
//!
//! 只选 `binary.package`（zip），不选 `binary.installer`（exe/msi）：归档包可解压到
//! 应用指定目录、免提权、不写注册表，与 JetBrains 的 JDK 下载机制一致。
//! 所有网络请求在后台执行器里调用，UI 线程不阻塞。

use std::time::Duration;

use serde_json::Value;

use crate::plugins::java::jdk::models::{JdkRelease, install_id};

pub const ADOPTIUM_RELEASES_URL: &str = "https://api.adoptium.net/v3/info/available_releases";
pub const ADOPTIUM_VENDOR: &str = "Temurin";

/// 目录可展示的最低主版本号；低于此版本（如 8/11/16）不在在线目录中列出。
pub const MIN_MAJOR: u32 = 17;

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .timeout_write(Duration::from_secs(20))
        .build()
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

/// 某个主版本的最新 zip 资产地址。
pub fn assets_url(major: u32) -> String {
    let (os, arch) = platform_target();
    format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={arch}&image_type=jdk&os={os}&vendor=eclipse"
    )
}

/// 拉取指定主版本的可用 zip 发行条目。
pub fn fetch_releases(major: u32) -> Result<Vec<JdkRelease>, String> {
    let root = get_json(&assets_url(major))?;
    parse_adoptium_assets(&root, major)
}

/// 解析 Adoptium `/v3/assets/latest/{major}/hotspot` 响应；只保留带 SHA-256 的 zip 包。
pub fn parse_adoptium_assets(root: &Value, major: u32) -> Result<Vec<JdkRelease>, String> {
    let items = root.as_array().ok_or_else(|| "目录源响应格式不正确".to_string())?;
    let releases: Vec<JdkRelease> = items
        .iter()
        .filter_map(|item| {
            let binary = item.get("binary")?;
            let package = binary.get("package")?;
            let link = package.get("link")?.as_str()?;
            if !link.to_ascii_lowercase().ends_with(".zip") {
                return None;
            }
            let sha256 = package.get("checksum")?.as_str()?.trim().to_ascii_lowercase();
            if !is_sha256_hex(&sha256) {
                return None;
            }
            let name = package
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| link.rsplit('/').next().unwrap_or("jdk.zip"));
            let version = item
                .get("release_name")
                .and_then(Value::as_str)
                .or_else(|| binary.get("scm_ref").and_then(Value::as_str))
                .unwrap_or("unknown");
            let detected_major = item
                .get("version")
                .and_then(|v| v.get("major"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(major);
            Some(JdkRelease {
                id: install_id(ADOPTIUM_VENDOR, version),
                vendor: ADOPTIUM_VENDOR.to_string(),
                version: version.to_string(),
                major: detected_major,
                url: link.to_string(),
                sha256,
                size: package.get("size").and_then(Value::as_u64).unwrap_or(0),
                archive_name: name.to_string(),
                local_path: None,
            })
        })
        .collect();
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
    fn parse_adoptium_assets_keeps_only_zip_with_sha256() {
        let sha = "a".repeat(64);
        let root = json!([
            {
                "release_name": "jdk-21.0.13+2",
                "version": { "major": 21 },
                "binary": {
                    "package": {
                        "link": "https://example.com/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_2.zip",
                        "name": "OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_2.zip",
                        "checksum": sha,
                        "size": 205447663
                    },
                    "installer": {
                        "link": "https://example.com/jdk-21.msi",
                        "checksum": sha
                    }
                }
            },
            {
                "release_name": "jdk-21.0.12+1",
                "version": { "major": 21 },
                "binary": { "package": { "link": "https://example.com/no-checksum.zip" } }
            }
        ]);
        let releases = parse_adoptium_assets(&root, 21).unwrap();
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
