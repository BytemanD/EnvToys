//! RabbitMQ 便携 zip 与 Erlang/OTP zip 的在线目录、校验值与文件名解析。
//!
//! 均使用官方 GitHub Release 的原始 zip（不使用官方 .exe 安装器），下载可走加速镜像；
//! SHA-256 来自对应 Release 的官方 checksum 文件，校验失败一律拒绝安装。

use crate::core::gh_proxy;

/// RabbitMQ 服务端便携版。
pub const RABBITMQ_VERSION: &str = "4.4.2";
/// 与 RabbitMQ 4.4.x 匹配的 64 位 Erlang/OTP。
pub const ERLANG_VERSION: &str = "28.5.0.11";

pub const RABBITMQ_ARCHIVE: &str = "rabbitmq-server-windows-4.4.2.zip";
pub const RABBITMQ_URL: &str = "https://github.com/rabbitmq/rabbitmq-server/releases/download/v4.4.2/rabbitmq-server-windows-4.4.2.zip";
pub const RABBITMQ_SHA256: &str =
    "dee31c532f3a8cc83aff202d2c07f0d0c076ea4122d3164bbc2be17cff5f331f";

pub const ERLANG_ARCHIVE: &str = "otp_win64_28.5.0.11.zip";
pub const ERLANG_URL: &str =
    "https://github.com/erlang/otp/releases/download/OTP-28.5.0.11/otp_win64_28.5.0.11.zip";
pub const ERLANG_SHA256: &str =
    "ec976eb29b8a711d3a385cafd1f210a4678bb81beaba656e8e6b5ec3ae33e91c";

/// 错误页 / 半截包的最小体积兜底。
pub const RABBITMQ_MIN_BYTES: u64 = 10 * 1024 * 1024;
pub const ERLANG_MIN_BYTES: u64 = 50 * 1024 * 1024;

/// 需要准备的两种归档。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    RabbitMq,
    Erlang,
}

impl ArchiveKind {
    pub fn version(self) -> &'static str {
        match self {
            Self::RabbitMq => RABBITMQ_VERSION,
            Self::Erlang => ERLANG_VERSION,
        }
    }

    pub fn archive_name(self) -> &'static str {
        match self {
            Self::RabbitMq => RABBITMQ_ARCHIVE,
            Self::Erlang => ERLANG_ARCHIVE,
        }
    }

    pub fn expected_sha256(self) -> &'static str {
        match self {
            Self::RabbitMq => RABBITMQ_SHA256,
            Self::Erlang => ERLANG_SHA256,
        }
    }

    pub fn min_bytes(self) -> u64 {
        match self {
            Self::RabbitMq => RABBITMQ_MIN_BYTES,
            Self::Erlang => ERLANG_MIN_BYTES,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RabbitMq => "RabbitMQ",
            Self::Erlang => "Erlang/OTP",
        }
    }
}

/// 按优先级生成下载候选地址；最后一个始终是官方原始地址。
pub fn download_candidates(kind: ArchiveKind, proxy_enabled: bool) -> Vec<String> {
    let url = match kind {
        ArchiveKind::RabbitMq => RABBITMQ_URL,
        ArchiveKind::Erlang => ERLANG_URL,
    };
    gh_proxy::download_candidates(url, proxy_enabled)
}

/// 从离线包名或解压顶层目录名解析 RabbitMQ 版本号。
pub fn parse_rabbitmq_version(name: &str) -> Option<String> {
    let cleaned = name.trim().trim_end_matches(['/', '\\']);
    let lower = cleaned.to_ascii_lowercase();
    let stem = lower.strip_suffix(".zip").unwrap_or(&lower);
    let prefix = if stem.contains("rabbitmq_server-") {
        "rabbitmq_server-"
    } else if stem.starts_with("rabbitmq-server-windows-") {
        "rabbitmq-server-windows-"
    } else {
        return None;
    };
    let idx = stem.find(prefix)? + prefix.len();
    let version: String = stem[idx..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let version = version.trim_end_matches('.');
    (version.matches('.').count() >= 2).then_some(version.to_string())
}

/// 从离线包名解析 Erlang/OTP 版本号。
pub fn parse_erlang_version(name: &str) -> Option<String> {
    let cleaned = name.trim().trim_end_matches(['/', '\\']);
    let lower = cleaned.to_ascii_lowercase();
    let stem = lower.strip_suffix(".zip").unwrap_or(&lower);
    let idx = stem.find("otp_win64_")? + "otp_win64_".len();
    let version: String = stem[idx..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let version = version.trim_end_matches('.');
    (version.matches('.').count() >= 2).then_some(version.to_string())
}

/// 版本已知时返回官方 SHA-256，否则返回 `None`（仍做体积与内容校验）。
pub fn expected_sha256(kind: ArchiveKind, version: &str) -> Option<&'static str> {
    (version == kind.version()).then(|| kind.expected_sha256())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_versions_and_archive_names_match_release_assets() {
        assert_eq!(ArchiveKind::RabbitMq.archive_name(), RABBITMQ_ARCHIVE);
        assert_eq!(ArchiveKind::Erlang.archive_name(), ERLANG_ARCHIVE);
        assert_eq!(
            parse_rabbitmq_version(RABBITMQ_ARCHIVE).as_deref(),
            Some(RABBITMQ_VERSION)
        );
        assert_eq!(
            parse_rabbitmq_version("rabbitmq_server-4.4.2/").as_deref(),
            Some(RABBITMQ_VERSION)
        );
        assert_eq!(
            parse_erlang_version(ERLANG_ARCHIVE).as_deref(),
            Some(ERLANG_VERSION)
        );
        assert_eq!(parse_rabbitmq_version("readme.txt"), None);
        assert_eq!(parse_erlang_version(RABBITMQ_ARCHIVE), None);
    }

    #[test]
    fn download_candidates_respect_proxy_and_end_with_official_url() {
        let rmq = download_candidates(ArchiveKind::RabbitMq, true);
        assert!(rmq.len() > 1);
        assert_eq!(rmq.last().unwrap(), RABBITMQ_URL);
        assert!(rmq[0].contains("gh-proxy.com"));
        let otp = download_candidates(ArchiveKind::Erlang, false);
        assert_eq!(otp, vec![ERLANG_URL]);
    }
}
