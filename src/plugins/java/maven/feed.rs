//! Maven 在线版本目录：解析 Apache 官方归档目录索引，生成 `*-bin.zip` 下载候选与 `.sha512` 校验源。
//!
//! 下载优先国内镜像（阿里云 → 清华 → 华为云），再回退 Apache 官方归档与 dlcdn；
//! 校验值在部署时按需从 Apache 官方 `.sha512` 文件获取，避免加载目录时发起大量请求。
//! 所有网络请求在后台执行器调用。

use std::time::Duration;

use crate::core::catalog_cache;
use crate::plugins::java::maven::models::{
    MavenRelease, compare_versions, install_id, is_sha512_hex, is_stable_version, version_family,
};

/// 在线目录缓存键（落在 `<存储目录>/cache`）。
const CATALOG_CACHE_KEY: &str = "maven-catalog-v1";

pub const ARCHIVE_BASE: &str = "https://archive.apache.org/dist/maven";
pub const SERIES: &[u32] = &[3, 4];
const CATALOG_LIMIT: usize = 80;

/// 目录索引来源：稳定版优先 3.x / 4.x 两个目录。
pub fn catalog_url(family: u32) -> String {
    format!("{ARCHIVE_BASE}/maven-{family}/")
}

/// 官方 zip 地址。
pub fn official_zip_url(version: &str, family: u32) -> String {
    format!(
        "{ARCHIVE_BASE}/maven-{family}/{version}/binaries/apache-maven-{version}-bin.zip"
    )
}

/// 官方 `.sha512` 校验文件地址。
pub fn checksum_url(version: &str, family: u32) -> String {
    format!("{}.sha512", official_zip_url(version, family))
}

/// 按「国内镜像优先 → 官方归档兜底」生成下载候选。
/// 国内镜像实测速度远好于官方，官方 `.sha512` 仍用于校验内容一致性。
pub fn download_candidates(version: &str, family: u32) -> Vec<String> {
    let tail = format!("{version}/binaries/apache-maven-{version}-bin.zip");
    let bases = [
        "https://mirrors.aliyun.com/apache/maven".to_string(),
        "https://mirrors.tuna.tsinghua.edu.cn/apache/maven".to_string(),
        "https://mirrors.huaweicloud.com/apache/maven".to_string(),
        ARCHIVE_BASE.to_string(),
        "https://dlcdn.apache.org/maven".to_string(),
    ];
    bases
        .into_iter()
        .map(|base| format!("{base}/maven-{family}/{tail}"))
        .collect()
}

/// 从实际下载成功的 URL 识别镜像源名称，用于已安装列表的「来源」列。
pub fn source_label(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.contains("mirrors.aliyun.com") {
        "阿里云".into()
    } else if lower.contains("mirrors.tuna.tsinghua.edu.cn") {
        "清华".into()
    } else if lower.contains("mirrors.huaweicloud.com") {
        "华为云".into()
    } else if lower.contains("archive.apache.org") {
        "Apache 官方".into()
    } else if lower.contains("dlcdn.apache.org") {
        "Apache CDN".into()
    } else if let Some(host) = lower
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .filter(|host| !host.is_empty())
    {
        host.to_string()
    } else {
        "未知来源".into()
    }
}

/// 在线目录展示的镜像回退顺序说明（与实际 `download_candidates` 一致）。
pub fn source_priority_label() -> &'static str {
    "阿里云 · 清华 · 华为云 · Apache 官方"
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
        .call()
        .map_err(|err| format!("请求目录源失败: {err}"))?;
    response
        .into_string()
        .map_err(|err| format!("读取目录源响应失败: {err}"))
}

/// 获取在线目录：TTL 内复用 `<存储目录>/cache` 缓存，网络失败回退旧缓存。
pub fn fetch_catalog() -> Result<Vec<MavenRelease>, String> {
    fetch_catalog_inner(false)
}

/// 跳过 TTL 强制重新拉取在线目录。
pub fn fetch_catalog_fresh() -> Result<Vec<MavenRelease>, String> {
    fetch_catalog_inner(true)
}

fn fetch_catalog_inner(force: bool) -> Result<Vec<MavenRelease>, String> {
    catalog_cache::load_or_fetch(
        CATALOG_CACHE_KEY,
        catalog_cache::CATALOG_TTL,
        force,
        fetch_catalog_remote,
    )
}

/// 拉取 3.x / 4.x 两个目录并合并为降序稳定版列表。
fn fetch_catalog_remote() -> Result<Vec<MavenRelease>, String> {
    let mut versions: Vec<(String, u32)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for &family in SERIES {
        match get_text(&catalog_url(family)) {
            Ok(html) => versions.extend(parse_archive_index(&html, family)),
            Err(err) => errors.push(format!("maven-{family}: {err}")),
        }
    }
    if versions.is_empty() {
        return Err(format!(
            "未获取到 Maven 在线版本{}",
            if errors.is_empty() {
                String::new()
            } else {
                format!("（{}）", errors.join("；"))
            }
        ));
    }
    versions.sort_by(|a, b| compare_versions(&b.0, &a.0));
    versions.dedup_by(|a, b| a.0 == b.0);
    versions.truncate(CATALOG_LIMIT);
    Ok(versions
        .into_iter()
        .map(|(version, family)| MavenRelease {
            id: install_id(&version),
            archive_name: format!("apache-maven-{version}-bin.zip"),
            url: official_zip_url(&version, family),
            version,
            family,
            sha512: String::new(),
            size: 0,
            local_path: None,
        })
        .collect())
}

/// 从 Apache 目录页 HTML 中提取稳定版本目录名，如 `href="3.9.16/"`。
pub fn parse_archive_index(html: &str, family: u32) -> Vec<(String, u32)> {
    let mut versions: Vec<(String, u32)> = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("href=\"") {
        rest = &rest[pos + "href=\"".len()..];
        let Some(end) = rest.find('"') else { break };
        let href = rest[..end].trim();
        rest = &rest[end + 1..];
        let dir = href.trim_end_matches('/');
        if dir.is_empty()
            || dir.starts_with('.')
            || dir.contains('/')
            || dir.contains('?')
            || dir.contains('&')
        {
            continue;
        }
        if version_family(dir) != Some(family) {
            continue;
        }
        let numeric_stable = dir.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        // Maven 4 尚未发布正式版，放宽到 rc 候选版，避免 4.x 筛选长期为空。
        let maven4_rc = family == 4 && dir.contains("-rc-");
        if (numeric_stable && is_stable_version(dir)) || maven4_rc {
            versions.push((dir.to_string(), family));
        }
    }
    versions.sort_by(|a, b| compare_versions(&b.0, &a.0));
    versions.dedup_by(|a, b| a.0 == b.0);
    versions
}

/// 获取并校验 `.sha512` 文件内容；拿不到时返回错误，由调用方决定是否继续。
pub fn fetch_checksum(url: &str) -> Result<String, String> {
    let text = get_text(url)?;
    let hash = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !is_sha512_hex(&hash) {
        return Err("校验文件不是有效的 SHA-512 十六进制".to_string());
    }
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_archive_index_keeps_only_stable_family_dirs() {
        let html = r#"
        <a href="../">Parent/</a>
        <a href="3.9.16/">3.9.16/</a>
        <a href="3.10.3/">3.10.3/</a>
        <a href="3.10.0-rc-1/">3.10.0-rc-1/</a>
        <a href="4.0.0/">4.0.0/</a>
        <a href="binaries/">binaries/</a>
        "#;
        let parsed = parse_archive_index(html, 3);
        assert_eq!(parsed, vec![("3.10.3".into(), 3), ("3.9.16".into(), 3)]);
        assert_eq!(
            parse_archive_index(html, 4),
            vec![("4.0.0".into(), 4), ("4.0.0-rc-1".into(), 4)]
        );
        assert_eq!(official_zip_url("3.9.16", 3), format!("{ARCHIVE_BASE}/maven-3/3.9.16/binaries/apache-maven-3.9.16-bin.zip"));
        assert_eq!(checksum_url("3.9.16", 3), format!("{}.sha512", official_zip_url("3.9.16", 3)));
    }

    #[test]
    fn download_candidates_cover_official_and_mirrors() {
        let urls = download_candidates("3.9.16", 3);
        assert_eq!(urls.len(), 5);
        assert_eq!(urls[0], "https://mirrors.aliyun.com/apache/maven/maven-3/3.9.16/binaries/apache-maven-3.9.16-bin.zip");
        assert!(urls[1].contains("tuna"));
        assert!(urls[2].contains("huaweicloud"));
        assert_eq!(urls[3], official_zip_url("3.9.16", 3));
        assert!(urls[4].contains("dlcdn.apache.org"));
        assert!(urls.iter().all(|u| u.contains("apache-maven-3.9.16-bin.zip")));
    }

    #[test]
    fn source_label_maps_domestic_mirrors_and_official() {
        assert_eq!(source_label(&download_candidates("3.9.16", 3)[0]), "阿里云");
        assert_eq!(source_label(&download_candidates("3.9.16", 3)[1]), "清华");
        assert_eq!(source_label(&download_candidates("3.9.16", 3)[2]), "华为云");
        assert_eq!(source_label(&download_candidates("3.9.16", 3)[3]), "Apache 官方");
        assert_eq!(source_label(&download_candidates("3.9.16", 3)[4]), "Apache CDN");
        assert_eq!(source_label(""), "未知来源");
    }
}
