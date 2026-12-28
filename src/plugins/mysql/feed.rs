//! MySQL 在线版本目录：通过 release-monitoring.org（Anitya）公开 API 查询社区版版本列表，
//! 并生成官方 CDN / 归档与国内镜像的 Windows x64 zip 下载候选地址。
//!
//! 可按 8.0 / 8.4 / 9.x 系列筛选，默认展示全部版本并按版本从高到低排序。
//! 校验值优先从社区维护的 windows-clients.txt 清单获取（仅覆盖最新版本），
//! 获取不到时仍可下载，但部署前会校验 zip 内的 `bin/mysqld.exe`。
//! 所有网络请求都在后台执行器里调用，UI 线程不阻塞。

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;

use crate::core::catalog_cache;

const VERSIONS_CACHE_KEY: &str = "mysql-versions-v1";
const CHECKSUMS_CACHE_KEY: &str = "mysql-checksums-v1";

/// Anitya（Fedora release-monitoring）的 community-mysql 项目版本 API。
pub const ANITYA_VERSIONS_URL: &str = "https://release-monitoring.org/api/v2/versions/?project_id=334";
/// 社区维护的 Windows 客户端压缩包 SHA-256 清单（覆盖各系列最新版）。
pub const CHECKSUMS_URL: &str =
    "https://raw.githubusercontent.com/databasus/databasus/main/tools/dependencies/windows-clients.txt";

/// 目录筛选系列。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VersionFamily {
    V80,
    V84,
    V9x,
    /// 默认：全部版本。
    #[default]
    All,
}

impl VersionFamily {
    pub fn label(self) -> &'static str {
        match self {
            Self::V80 => "8.0",
            Self::V84 => "8.4",
            Self::V9x => "9.x",
            Self::All => "全部",
        }
    }

    pub fn matches(self, version: &str) -> bool {
        match self {
            Self::V80 => version.starts_with("8.0."),
            Self::V84 => version.starts_with("8.4."),
            Self::V9x => version.starts_with("9."),
            Self::All => true,
        }
    }
}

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

fn get_text(url: &str) -> Result<String, String> {
    let response = http_agent()
        .get(url)
        .set("Accept", "*/*")
        .call()
        .map_err(|err| format!("请求目录源失败: {err}"))?;
    response
        .into_string()
        .map_err(|err| format!("读取目录源响应失败: {err}"))
}

/// 拉取在线稳定版本列表（按版本降序）；复用 `<存储目录>/cache`，断网回退旧缓存。
pub fn fetch_versions() -> Result<Vec<String>, String> {
    fetch_versions_inner(false)
}

/// 跳过 TTL 强制刷新版本列表。
pub fn fetch_versions_fresh() -> Result<Vec<String>, String> {
    fetch_versions_inner(true)
}

fn fetch_versions_inner(force: bool) -> Result<Vec<String>, String> {
    catalog_cache::load_or_fetch(
        VERSIONS_CACHE_KEY,
        catalog_cache::CATALOG_TTL,
        force,
        fetch_versions_remote,
    )
}

fn fetch_versions_remote() -> Result<Vec<String>, String> {
    let body = get_text(ANITYA_VERSIONS_URL)?;
    let root: Value =
        serde_json::from_str(&body).map_err(|err| format!("解析目录源响应失败: {err}"))?;
    let versions = parse_versions(&root);
    if versions.is_empty() {
        return Err("目录源未返回可用 MySQL 版本".to_string());
    }
    Ok(versions)
}

/// 从 Anitya 响应中提取纯数字稳定版本（排除 `5.5.2-respin`、`9.7.4.1-er` 等变体）。
pub fn parse_versions(root: &Value) -> Vec<String> {
    let mut versions: Vec<String> = root
        .get("stable_versions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter(|v| is_numeric_version(v))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    versions.sort_unstable_by(|a, b| version_sort_key(b).cmp(&version_sort_key(a)));
    versions.dedup();
    versions
}

fn is_numeric_version(text: &str) -> bool {
    let mut parts = text.split('.');
    let major = parts.next().unwrap_or_default();
    let minor = parts.next().unwrap_or_default();
    let patch = parts.next().unwrap_or_default();
    [major, minor, patch]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        && parts.all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// 数值化版本排序键：各段左侧补零到 6 位，保证 8.0.46 > 8.0.9。
fn version_sort_key(version: &str) -> Vec<String> {
    version
        .split('.')
        .map(|part| format!("{:0>6}", part))
        .collect()
}

/// 按系列与关键字筛选版本，结果按版本从高到低排序；关键字为空时返回该系列全部版本。
pub fn filter_versions(versions: &[String], family: VersionFamily, query: &str) -> Vec<String> {
    let query = query.trim().to_lowercase();
    let mut filtered: Vec<String> = versions
        .iter()
        .filter(|v| family.matches(v) && (query.is_empty() || v.to_lowercase().contains(&query)))
        .cloned()
        .collect();
    filtered.sort_unstable_by(|a, b| version_sort_key(b).cmp(&version_sort_key(a)));
    filtered
}

/// 版本所属系列（`主版本.次版本`），用于拼接 CDN 目录路径。
pub fn series_for(version: &str) -> Option<&str> {
    let mut parts = version.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let end = major.len() + 1 + minor.len();
    version.get(..end)
}

/// 离线包文件名：`mysql-<版本>-winx64.zip`。
pub fn archive_name(version: &str) -> String {
    format!("mysql-{version}-winx64.zip")
}

/// 生成按优先级排列的下载候选地址：官方 CDN 新版 → 官方 CDN 归档 → 国内镜像 → 官方归档页。
/// 当前版本在 `Downloads/MySQL-<系列>`，旧版本移到 `archives/mysql-<系列>`（同属 Akamai CDN，
/// 国内速度通常远好于 `downloads.mysql.com`）；后者再兜底国内镜像与官方归档页。
pub fn download_candidates(version: &str) -> Vec<String> {
    let name = archive_name(version);
    let Some(series) = series_for(version) else {
        return Vec::new();
    };
    vec![
        format!("https://cdn.mysql.com/Downloads/MySQL-{series}/{name}"),
        format!("https://cdn.mysql.com/archives/mysql-{series}/{name}"),
        format!("https://repo.huaweicloud.com/mysql/Downloads/MySQL-{series}/{name}"),
        format!("https://mirrors.aliyun.com/mysql/MySQL-{series}/{name}"),
        format!("https://ftp.ntu.edu.tw/MySQL/Downloads/MySQL-{series}/{name}"),
        format!("https://downloads.mysql.com/archives/get/p/23/file/{name}"),
    ]
}

/// 拉取 Windows 离线包的 SHA-256 清单；复用 `<存储目录>/cache`，失败回退旧缓存。
pub fn fetch_checksums() -> HashMap<String, String> {
    fetch_checksums_inner(false)
}

/// 跳过 TTL 强制刷新校验清单。
pub fn fetch_checksums_fresh() -> HashMap<String, String> {
    fetch_checksums_inner(true)
}

fn fetch_checksums_inner(force: bool) -> HashMap<String, String> {
    catalog_cache::load_or_fetch(
        CHECKSUMS_CACHE_KEY,
        catalog_cache::CHECKSUMS_TTL,
        force,
        fetch_checksums_remote,
    )
    .unwrap_or_default()
}

fn fetch_checksums_remote() -> Result<HashMap<String, String>, String> {
    get_text(CHECKSUMS_URL).map(|text| parse_checksums(&text))
}

/// 解析 `<sha256> <url>` 清单，按压缩包文件名索引。
pub fn parse_checksums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        for url in parts {
            if let Some(name) = url.rsplit('/').next()
                && name.ends_with("-winx64.zip")
            {
                map.insert(name.to_string(), hash.to_ascii_lowercase());
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_versions_keeps_numeric_stable_only_and_sorts_descending() {
        let root = json!({
            "stable_versions": ["8.0.9", "8.0.46", "8.4.13.1", "9.7.4.1", "9.5.2-respin", "8.0.4-rc", "abc"]
        });
        assert_eq!(
            parse_versions(&root),
            vec!["9.7.4.1", "8.4.13.1", "8.0.46", "8.0.9"]
        );
        assert!(parse_versions(&json!({})).is_empty());
    }

    #[test]
    fn filter_versions_respects_family_and_query() {
        let versions = vec![
            "8.0.9".into(),
            "26.10.0".into(),
            "9.7.4.1".into(),
            "8.4.13.1".into(),
            "8.0.46".into(),
            "5.7.44".into(),
        ];
        // 默认「全部」：不过滤系列，且从高到低排序（含输入乱序场景）。
        assert_eq!(
            filter_versions(&versions, VersionFamily::All, ""),
            vec!["26.10.0", "9.7.4.1", "8.4.13.1", "8.0.46", "8.0.9", "5.7.44"]
        );
        assert_eq!(
            filter_versions(&versions, VersionFamily::V80, ""),
            vec!["8.0.46", "8.0.9"]
        );
        assert_eq!(
            filter_versions(&versions, VersionFamily::V84, "13"),
            vec!["8.4.13.1"]
        );
        assert_eq!(filter_versions(&versions, VersionFamily::V80, "9.").len(), 0);
        assert_eq!(filter_versions(&versions, VersionFamily::All, "5.7"), vec!["5.7.44"]);
    }

    #[test]
    fn download_candidates_use_series_and_archive_fallback() {
        let candidates = download_candidates("8.4.13.1");
        assert_eq!(candidates.len(), 6);
        assert_eq!(
            candidates[0],
            "https://cdn.mysql.com/Downloads/MySQL-8.4/mysql-8.4.13.1-winx64.zip"
        );
        assert_eq!(
            candidates[1],
            "https://cdn.mysql.com/archives/mysql-8.4/mysql-8.4.13.1-winx64.zip"
        );
        assert_eq!(
            candidates.last().unwrap(),
            "https://downloads.mysql.com/archives/get/p/23/file/mysql-8.4.13.1-winx64.zip"
        );
        assert!(download_candidates("bad-version").is_empty());
    }

    #[test]
    fn parse_checksums_indexes_windows_zip_by_filename() {
        let sha = "a".repeat(64);
        let text = format!(
            "# comment\n{sha} https://cdn.mysql.com/Downloads/MySQL-8.0/mysql-8.0.46-winx64.zip\nshort https://cdn.mysql.com/Downloads/MySQL-8.0/mysql-8.0.45-winx64.zip"
        );
        let map = parse_checksums(&text);
        assert_eq!(map.len(), 1);
        assert_eq!(
            map.get("mysql-8.0.46-winx64.zip").map(String::as_str),
            Some(sha.as_str())
        );
    }
}
