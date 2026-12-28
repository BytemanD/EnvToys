//! Maven 模块数据模型与纯函数：在线发行条目、本机安装记录、Maven 目录识别、
//! 版本排序与基础 `settings.xml` 生成 / 解析。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 一条可安装的 Maven 归档（Apache 官方归档或用户挑选的本地 zip）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MavenRelease {
    /// 稳定标识，如 `apache-maven-3.9.16`。
    pub id: String,
    /// 展示版本，如 `3.9.16`。
    pub version: String,
    /// 主系列（3 / 4）。
    pub family: u32,
    /// Apache 官方 `.sha512` 内容（128 位小写十六进制）；为空表示尚未获取或跳过校验。
    pub sha512: String,
    /// 归档字节数，`0` 表示未知。
    pub size: u64,
    /// 归档文件名。
    pub archive_name: String,
    /// 官方 zip 下载地址；本地 zip 为空。
    pub url: String,
    /// 本地 zip 完整路径（仅「从本地 zip 安装」使用）。
    pub local_path: Option<PathBuf>,
}

impl MavenRelease {
    pub fn display_name(&self) -> String {
        format!("Apache Maven {}", self.version)
    }
}

/// 一条已安装 / 已导入的 Maven 记录，落 SQLite `maven_installs`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MavenInstall {
    pub id: String,
    pub version: String,
    pub family: u32,
    /// 由 EnvToys 管理的安装根目录或用户导入的 MAVEN_HOME 父目录。
    pub install_dir: String,
    /// 实际 MAVEN_HOME（包含 `bin/mvn.cmd`）。
    pub maven_home: String,
    pub source_url: String,
    pub sha512: String,
    pub is_default: bool,
    /// `true` = EnvToys 解压安装，可安全删除目录；`false` = 导入的本机已有 Maven，只删记录。
    pub managed: bool,
    pub created_at: i64,
}

impl MavenInstall {
    pub fn display_name(&self) -> String {
        format!("Apache Maven {}", self.version)
    }

    /// 「来源」列文案：实际下载镜像名 / 本地 zip / 本机导入。
    pub fn source_label(&self) -> String {
        if !self.managed {
            "本机导入".into()
        } else if self.source_url.is_empty() {
            "本地 zip".into()
        } else {
            crate::plugins::java::maven::feed::source_label(&self.source_url)
        }
    }
}

/// 由版本生成稳定 id。
pub fn install_id(version: &str) -> String {
    let cleaned: String = format!("apache-maven-{version}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    cleaned.trim_matches('-').to_string()
}

/// 平台上的 mvn 可执行文件名。
pub const fn mvn_exe_name() -> &'static str {
    if cfg!(windows) {
        "mvn.cmd"
    } else {
        "mvn"
    }
}

pub fn mvn_executable(maven_home: &Path) -> PathBuf {
    maven_home.join("bin").join(mvn_exe_name())
}

/// 判断目录是否是可用的 MAVEN_HOME（包含 `bin/mvn.cmd` 与 `conf/settings.xml`）。
pub fn is_maven_home(dir: &Path) -> bool {
    mvn_executable(dir).is_file() && dir.join("conf").join("settings.xml").is_file()
}

/// 从解压根目录定位 MAVEN_HOME：先查根，再查单层子目录。
pub fn resolve_maven_home(dir: &Path) -> Option<PathBuf> {
    if is_maven_home(dir) {
        return Some(dir.to_path_buf());
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort();
    children.into_iter().find(|child| child.is_dir() && is_maven_home(child))
}

/// 主系列号（`3.9.16` -> 3，`4.0.0` -> 4）。
pub fn version_family(version: &str) -> Option<u32> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .find(|s| !s.is_empty())
        .and_then(|s| s.parse::<u32>().ok())
}

/// 稳定版判定：跳过 alpha / beta / rc / milestone 等预发布版本。
pub fn is_stable_version(version: &str) -> bool {
    let lower = version.to_ascii_lowercase();
    !["alpha", "beta", "rc", "milestone", "-m", "snapshot"]
        .iter()
        .any(|tag| lower.contains(tag))
}

/// 按数值段比较版本号，用于在线目录降序展示。
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |text: &str| -> Vec<u64> {
        text.split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<u64>().ok())
            .collect()
    };
    let left = parse(a);
    let right = parse(b);
    for (l, r) in left.iter().zip(right.iter()) {
        match l.cmp(r) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    left.len().cmp(&right.len())
}

/// 版本匹配分数：主系列一致且版本段前缀一致时返回匹配段数。
///
/// 允许本机探测版本省略尾段（如 `3.9.9` 可匹配在线 `3.9.9`，
/// 也兼容带前缀的 `apache-maven-3.9.9`）。
pub fn version_match_score(
    major_a: u32,
    version_a: &str,
    major_b: u32,
    version_b: &str,
) -> Option<usize> {
    if major_a != major_b {
        return None;
    }
    let parse = |text: &str| -> Vec<u64> {
        text.split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<u64>().ok())
            .collect()
    };
    let left = parse(version_a);
    let right = parse(version_b);
    if left.is_empty() || right.is_empty() {
        return None;
    }
    let common = left.iter().zip(right.iter()).take_while(|(l, r)| l == r).count();
    let matched = common == left.len().min(right.len());
    matched.then_some(common)
}

pub fn is_same_version(major_a: u32, version_a: &str, major_b: u32, version_b: &str) -> bool {
    version_match_score(major_a, version_a, major_b, version_b).is_some()
}

/// 从 `Apache Maven 3.9.16 (...)` 输出中解析版本。
pub fn parse_maven_version(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Apache Maven ") {
            let version = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-')
                .next()
                .unwrap_or("");
            if !version.is_empty() {
                return Some(version.to_string());
            }
        }
    }
    None
}

/// 校验 SHA-512 字符串格式（128 位十六进制）。
pub fn is_sha512_hex(text: &str) -> bool {
    text.len() == 128 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `settings.xml` 镜像预设。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MirrorPreset {
    #[default]
    Aliyun,
    Huawei,
    Tencent,
    Central,
}

impl MirrorPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::Aliyun => "阿里云",
            Self::Huawei => "华为云",
            Self::Tencent => "腾讯云",
            Self::Central => "Maven 中央仓库（不设镜像）",
        }
    }

    pub fn mirror_id(self) -> &'static str {
        match self {
            Self::Aliyun => "aliyunmaven",
            Self::Huawei => "huaweicloud",
            Self::Tencent => "tencent",
            Self::Central => "",
        }
    }

    pub fn mirror_url(self) -> &'static str {
        match self {
            Self::Aliyun => "https://maven.aliyun.com/repository/public",
            Self::Huawei => "https://repo.huaweicloud.com/repository/maven/",
            Self::Tencent => "https://mirrors.cloud.tencent.com/nexus/repository/maven-public/",
            Self::Central => "",
        }
    }

    /// 从已有 `settings.xml` 内容识别当前镜像预设。
    pub fn detect(xml: &str) -> Self {
        let lower = xml.to_ascii_lowercase();
        if lower.contains("maven.aliyun.com") {
            Self::Aliyun
        } else if lower.contains("repo.huaweicloud.com") {
            Self::Huawei
        } else if lower.contains("mirrors.cloud.tencent.com") {
            Self::Tencent
        } else {
            Self::Central
        }
    }
}

/// 生成一份简洁可用的 `settings.xml`：可选镜像与本地仓库路径。
pub fn render_settings_xml(mirror: MirrorPreset, local_repository: Option<&str>) -> String {
    let local_repo = local_repository.map(str::trim).filter(|s| !s.is_empty());
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<settings xmlns=\"http://maven.apache.org/SETTINGS/1.2.0\"\n          xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n          xsi:schemaLocation=\"http://maven.apache.org/SETTINGS/1.2.0 https://maven.apache.org/xsd/settings-1.2.0.xsd\">\n");
    if let Some(path) = local_repo {
        out.push_str(&format!(
            "  <localRepository>{}</localRepository>\n",
            escape_xml(path)
        ));
    }
    if !mirror.mirror_url().is_empty() {
        out.push_str("  <mirrors>\n    <mirror>\n");
        out.push_str(&format!("      <id>{}</id>\n", mirror.mirror_id()));
        out.push_str("      <name>EnvToys mirror</name>\n");
        out.push_str(&format!("      <url>{}</url>\n", mirror.mirror_url()));
        out.push_str("      <mirrorOf>central</mirrorOf>\n");
        out.push_str("    </mirror>\n  </mirrors>\n");
    }
    out.push_str("</settings>\n");
    out
}

/// 从 `settings.xml` 中提取 `<localRepository>` 文本。
pub fn parse_local_repository(xml: &str) -> Option<String> {
    let start = xml.find("<localRepository>")? + "<localRepository>".len();
    let rest = &xml[start..];
    let end = rest.find("</localRepository>")?;
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "envtoys-maven-models-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn versions_sort_numerically_and_skip_prereleases() {
        assert!(compare_versions("3.10.3", "3.9.16").is_gt());
        assert!(compare_versions("4.0.0", "3.10.3").is_gt());
        assert_eq!(version_family("3.9.16"), Some(3));
        assert_eq!(version_family("4.0.0-rc-7"), Some(4));
        assert!(is_stable_version("3.9.16"));
        assert!(!is_stable_version("4.0.0-rc-7"));
        assert!(!is_stable_version("3.9.0-beta-1"));
    }

    #[test]
    fn parse_maven_version_reads_apache_banner() {
        let text = "Apache Maven 3.9.16 (3.9.16)\nMaven home: C:\\apps\\maven";
        assert_eq!(parse_maven_version(text).as_deref(), Some("3.9.16"));
        assert_eq!(parse_maven_version("no banner"), None);
    }

    #[test]
    fn settings_xml_generation_and_detection() {
        let xml = render_settings_xml(MirrorPreset::Aliyun, Some("D:\\m2\\repository"));
        assert_eq!(MirrorPreset::detect(&xml), MirrorPreset::Aliyun);
        assert_eq!(parse_local_repository(&xml).as_deref(), Some("D:\\m2\\repository"));
        assert!(xml.contains("<mirrorOf>central</mirrorOf>"));
        let plain = render_settings_xml(MirrorPreset::Central, None);
        assert_eq!(MirrorPreset::detect(&plain), MirrorPreset::Central);
        assert!(!plain.contains("<mirrors>"));
    }

    #[test]
    fn resolve_maven_home_finds_standard_and_nested_layout() {
        let dir = temp_dir("home");
        let root = dir.join("root");
        let bin = root.join("bin");
        let conf = root.join("conf");
        fs::create_dir_all(&bin).expect("mkdir");
        fs::create_dir_all(&conf).expect("mkdir");
        fs::write(bin.join(mvn_exe_name()), b"").expect("mvn");
        fs::write(conf.join("settings.xml"), b"<settings/>").expect("settings");
        assert_eq!(resolve_maven_home(&root), Some(root.clone()));

        let nested = dir.join("archive");
        let inner = nested.join("apache-maven-3.9.16");
        fs::create_dir_all(inner.join("bin")).expect("mkdir");
        fs::create_dir_all(inner.join("conf")).expect("mkdir");
        fs::write(inner.join("bin").join(mvn_exe_name()), b"").expect("mvn");
        fs::write(inner.join("conf").join("settings.xml"), b"<settings/>").expect("settings");
        assert_eq!(resolve_maven_home(&nested), Some(inner));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha512_format_validation() {
        assert!(is_sha512_hex(&"ab".repeat(64)));
        assert!(!is_sha512_hex(&"ab".repeat(63)));
        assert!(!is_sha512_hex(&"zz".repeat(64)));
    }
}
