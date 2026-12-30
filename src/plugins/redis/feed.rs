//! Redis 双来源在线目录与下载地址。
//!
//! Redis 官方不提供 Windows 原生版；这里提供两个明确标注的非官方来源，由用户选择：
//! - 社区移植 `tporadowski/redis` 5.0.14.1 zip：走 GitHub Release，可走加速镜像；
//! - Memurai Developer 4.1.2 MSI：官方 Windows 合作伙伴，仅限开发测试。
//!
//! MSI 仅用于离线解包（`msiexec /a`），不会注册 Memurai 自带的 Windows 服务。

use crate::core::gh_proxy;
use crate::plugins::redis::models::RedisSource;

/// 社区移植最新正式版。
pub const COMMUNITY_VERSION: &str = "5.0.14.1";
/// Memurai Developer 最新版（winget 清单核对）。
pub const MEMURAI_VERSION: &str = "4.1.2";

pub const COMMUNITY_ARCHIVE: &str = "Redis-x64-5.0.14.1.zip";
pub const COMMUNITY_URL: &str =
    "https://github.com/tporadowski/redis/releases/download/v5.0.14.1/Redis-x64-5.0.14.1.zip";

pub const MEMURAI_ARCHIVE: &str = "Memurai-Developer-v4.1.2.msi";
pub const MEMURAI_URL: &str =
    "https://dist.memurai.com/releases/Memurai-Developer/4.1.2/Memurai-Developer-v4.1.2.msi";
/// winget 清单中的 Memurai Developer 4.1.2 SHA-256。
pub const MEMURAI_SHA256: &str =
    "11d009c8e93912e1899b5263d0e7d78907903913e1672b30020612ada6d27446";

/// zip / msi 小于该体积视为错误页或不完整响应。
pub const MIN_ARCHIVE_BYTES: u64 = 1024 * 1024;

/// 某来源提供的可选版本（当前每个来源一个经过核实的稳定版本）。
pub fn versions_for(source: RedisSource) -> &'static [&'static str] {
    match source {
        RedisSource::Community => &[COMMUNITY_VERSION],
        RedisSource::Memurai => &[MEMURAI_VERSION],
    }
}

/// 稳定归档文件名：`Redis-x64-<版本>.zip` / `Memurai-Developer-v<版本>.msi`。
pub fn archive_name(source: RedisSource, version: &str) -> String {
    match source {
        RedisSource::Community => format!("Redis-x64-{version}.zip"),
        RedisSource::Memurai => format!("Memurai-Developer-v{version}.msi"),
    }
}

/// 版本是否为该来源的已知在线版本。
pub fn is_known_version(source: RedisSource, version: &str) -> bool {
    versions_for(source).contains(&version.trim())
}

/// 生成按优先级排列的下载候选地址；最后一个始终是原始地址。
pub fn download_candidates(
    source: RedisSource,
    version: &str,
    proxy_enabled: bool,
) -> Vec<String> {
    match source {
        RedisSource::Community => {
            if version == COMMUNITY_VERSION {
                gh_proxy::download_candidates(COMMUNITY_URL, proxy_enabled)
            } else {
                Vec::new()
            }
        }
        RedisSource::Memurai => {
            if version == MEMURAI_VERSION {
                vec![MEMURAI_URL.to_string()]
            } else {
                Vec::new()
            }
        }
    }
}

/// 已知归档的 SHA-256；社区 zip 上游未提供校验值，返回 `None` 时仍校验包内容。
pub fn expected_sha256(source: RedisSource, version: &str) -> Option<&'static str> {
    match source {
        RedisSource::Community => None,
        RedisSource::Memurai if version == MEMURAI_VERSION => Some(MEMURAI_SHA256),
        _ => None,
    }
}

/// 从离线文件名 / 顶层目录名中解析版本号。
pub fn parse_version(name: &str, source: RedisSource) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    match source {
        RedisSource::Community => {
            if !lower.ends_with(".zip") {
                return None;
            }
            let stem = name.trim().trim_end_matches(".zip").trim_end_matches(".ZIP");
            let idx = stem.find(|c: char| c.is_ascii_digit())?;
            let core: String = stem[idx..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let core = core.trim_end_matches('.');
            let mut parts = core.split('.');
            (parts.next().is_some_and(|p| !p.is_empty())
                && parts.next().is_some_and(|p| !p.is_empty()))
            .then_some(core.to_string())
        }
        RedisSource::Memurai => {
            if !lower.ends_with(".msi") {
                return None;
            }
            let stem = name.trim();
            let idx = stem.find(|c: char| c.is_ascii_digit())?;
            let core: String = stem[idx..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let core = core.trim_end_matches('.');
            let mut parts = core.split('.');
            (parts.next().is_some_and(|p| !p.is_empty())
                && parts.next().is_some_and(|p| !p.is_empty()))
            .then_some(core.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_names_follow_source_convention() {
        assert_eq!(
            archive_name(RedisSource::Community, COMMUNITY_VERSION),
            "Redis-x64-5.0.14.1.zip"
        );
        assert_eq!(
            archive_name(RedisSource::Memurai, MEMURAI_VERSION),
            "Memurai-Developer-v4.1.2.msi"
        );
    }

    #[test]
    fn parse_version_extracts_semver_for_both_sources() {
        assert_eq!(
            parse_version("Redis-x64-5.0.14.1.zip", RedisSource::Community).as_deref(),
            Some("5.0.14.1")
        );
        assert_eq!(
            parse_version("Memurai-Developer-v4.1.2.msi", RedisSource::Memurai).as_deref(),
            Some("4.1.2")
        );
        assert_eq!(parse_version("readme.txt", RedisSource::Community), None);
        assert_eq!(parse_version("Redis-x64-5.0.14.1.zip", RedisSource::Memurai), None);
    }

    #[test]
    fn download_candidates_respect_proxy_for_github_only() {
        let community = download_candidates(RedisSource::Community, COMMUNITY_VERSION, true);
        assert!(community.len() > 1);
        assert_eq!(community.last().unwrap(), COMMUNITY_URL);
        assert!(community[0].contains("gh-proxy.com"));

        let memurai = download_candidates(RedisSource::Memurai, MEMURAI_VERSION, true);
        assert_eq!(memurai, vec![MEMURAI_URL]);
        assert!(download_candidates(RedisSource::Community, "9.9.9", true).is_empty());
    }
}
