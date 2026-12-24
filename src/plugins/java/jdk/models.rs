//! JDK 模块数据模型与纯函数：在线发行条目、本机安装记录、JAVA_HOME 识别与版本解析。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 可用的 JDK 归档发行条目（来自 Adoptium API 或用户挑选的本地 zip）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JdkRelease {
    /// 稳定标识，如 `Temurin-21.0.13.1+2`。
    pub id: String,
    /// 发行厂商，如 `Temurin`、`自定义`。
    pub vendor: String,
    /// 展示版本，如 `jdk-21.0.13.1+2`。
    pub version: String,
    /// 主版本号（8 / 11 / 17 / 21 ...）。
    pub major: u32,
    /// zip 下载地址（https）；本地 zip 可以为空。
    pub url: String,
    /// SHA-256 校验值（小写十六进制）；为空时跳过校验。
    pub sha256: String,
    /// 归档字节数，`0` 表示未知。
    pub size: u64,
    /// 归档文件名；本地 zip 为实际文件名。
    pub archive_name: String,
    /// 本地 zip 的完整路径（仅「从本地 zip 安装」使用）。
    pub local_path: Option<PathBuf>,
}

impl JdkRelease {
    /// 展示用简短标识：`厂商 版本`。
    pub fn display_name(&self) -> String {
        format!("{} {}", self.vendor, self.version)
    }
}

/// 一条已安装 / 已导入的 JDK 记录，落 SQLite `jdk_installs`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JdkInstall {
    pub id: String,
    pub vendor: String,
    pub version: String,
    pub major: u32,
    /// 安装根目录（由 EnvToys 管理或用户导入的 JAVA_HOME）。
    pub install_dir: String,
    /// 实际 JAVA_HOME（可能比 install_dir 多一层，如 macOS Bundle）。
    pub java_home: String,
    pub source_url: String,
    pub sha256: String,
    /// 是否是当前默认 JAVA_HOME。
    pub is_default: bool,
    /// `true` = 由 EnvToys 解压安装，可安全删除目录；`false` = 导入的本机已有 JDK，只删记录。
    pub managed: bool,
    pub created_at: i64,
}

impl JdkInstall {
    pub fn display_name(&self) -> String {
        format!("{} {}", self.vendor, self.version)
    }
}

/// 由厂商与版本生成稳定的安装 id，仅保留安全字符。
pub fn install_id(vendor: &str, version: &str) -> String {
    let raw = format!("{vendor}-{version}");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "jdk".to_string()
    } else {
        trimmed
    }
}

/// 平台上的 java 可执行文件名。
pub const fn java_exe_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

/// 平台上的 javac 可执行文件名。
pub const fn javac_exe_name() -> &'static str {
    if cfg!(windows) { "javac.exe" } else { "javac" }
}

pub fn java_executable(java_home: &Path) -> PathBuf {
    java_home.join("bin").join(java_exe_name())
}

/// 判断目录是否是可用的 JAVA_HOME（同时包含 `bin/java` 与 `bin/javac`）。
pub fn is_java_home(dir: &Path) -> bool {
    java_executable(dir).is_file() && dir.join("bin").join(javac_exe_name()).is_file()
}

/// 从解压根目录定位 JAVA_HOME：先查根，再查单层子目录与 `Contents/Home`。
/// 兼容标准 Temurin zip（根即 JAVA_HOME）与带外层目录 / macOS Bundle 的归档。
pub fn resolve_java_home(dir: &Path) -> Option<PathBuf> {
    if is_java_home(dir) {
        return Some(dir.to_path_buf());
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort();
    for child in children {
        if !child.is_dir() {
            continue;
        }
        if is_java_home(&child) {
            return Some(child);
        }
        let home = child.join("Contents").join("Home");
        if is_java_home(&home) {
            return Some(home);
        }
    }
    None
}

/// 从 `java -version` 输出中解析版本号（兼容 `openjdk version "21.0.13"` 与 `java version "1.8.0_421"`）。
pub fn parse_java_version(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if !(trimmed.starts_with("openjdk version") || trimmed.starts_with("java version")) {
            continue;
        }
        let start = trimmed.find('"')? + 1;
        let rest = &trimmed[start..];
        let end = rest.find('"')?;
        let version = rest[..end].trim();
        if !version.is_empty() {
            return Some(version.to_string());
        }
    }
    None
}

/// 从版本字符串中提取主版本号：`1.8.0_421` -> 8，`jdk-21.0.13.1+2` -> 21。
pub fn parse_major(version: &str) -> Option<u32> {
    let digits: Vec<&str> = version.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).collect();
    let first = digits.first()?.parse::<u32>().ok()?;
    let second = digits.get(1).and_then(|s| s.parse::<u32>().ok());
    if first == 1 {
        second
    } else {
        Some(first)
    }
}

/// 提取版本中的数字段：`jdk-21.0.13.1+2` -> `[21,0,13,1,2]`。
fn version_segments(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect()
}

/// 在线条目版本与本机探测版本的匹配分数：主版本相同且数字段前缀一致时，
/// 返回共同前缀长度；否则 `None`。共同前缀至少两段，忽略构建号差异。
pub fn version_match_score(
    major_a: u32,
    version_a: &str,
    major_b: u32,
    version_b: &str,
) -> Option<usize> {
    if major_a != major_b {
        return None;
    }
    let a = version_segments(version_a);
    let b = version_segments(version_b);
    let common = a.len().min(b.len());
    if common < 2 || a[..common] != b[..common] {
        return None;
    }
    Some(common)
}

/// 判断在线条目版本与本机探测版本是否指向同一个 JDK 版本。
pub fn is_same_version(major_a: u32, version_a: &str, major_b: u32, version_b: &str) -> bool {
    version_match_score(major_a, version_a, major_b, version_b).is_some()
}

/// 版本降序比较（按数字段逐段比较，缺失段视为 0），用于在线目录全局排序。
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let x = version_segments(a);
    let y = version_segments(b);
    let len = x.len().max(y.len());
    for i in 0..len {
        match x
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&y.get(i).copied().unwrap_or(0))
        {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// 人类可读的字节大小（用于列表展示）。
pub fn size_label(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if bytes == 0 {
        "未知".to_string()
    } else if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else {
        format!("{:.0} KB", value / KB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "envtoys-jdk-models-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn install_id_sanitizes_and_keeps_stable_key() {
        assert_eq!(install_id("Temurin", "jdk-21.0.13.1+2"), "temurin-jdk-21.0.13.1+2");
        assert_eq!(install_id("Oracle OpenJDK", "21"), "oracle-openjdk-21");
        assert_eq!(install_id("  ", ""), "jdk");
    }

    #[test]
    fn parse_java_version_handles_legacy_and_modern_output() {
        let modern = "openjdk version \"21.0.13\" 2026-10-20\nOpenJDK Runtime Environment Temurin-21.0.13+2";
        assert_eq!(parse_java_version(modern).as_deref(), Some("21.0.13"));
        let legacy = "java version \"1.8.0_421\"\nJava(TM) SE Runtime Environment";
        assert_eq!(parse_java_version(legacy).as_deref(), Some("1.8.0_421"));
        assert_eq!(parse_java_version("not a version line"), None);
    }

    #[test]
    fn parse_major_handles_jdk_prefix_and_legacy_one_eight() {
        assert_eq!(parse_major("1.8.0_421"), Some(8));
        assert_eq!(parse_major("21.0.13"), Some(21));
        assert_eq!(parse_major("jdk-17.0.12+7"), Some(17));
        assert_eq!(parse_major("unknown"), None);
    }

    #[test]
    fn same_version_matches_release_name_with_probed_version() {
        assert!(is_same_version(
            21,
            "jdk-21.0.13.1+2",
            21,
            "21.0.13.1"
        ));
        assert!(is_same_version(21, "jdk-21.0.13+2", 21, "21.0.13"));
        assert!(!is_same_version(21, "jdk-21.0.13+2", 21, "21.0.12"));
        assert!(!is_same_version(21, "21.0.13", 17, "17.0.13"));
        // 第三段不同不能被前缀规则误判（21.0.1 vs 21.0.10）。
        assert!(!is_same_version(21, "21.0.1", 21, "21.0.10"));
    }

    #[test]
    fn resolve_java_home_finds_standard_and_nested_layouts() {
        let dir = temp_dir("home");
        let root = dir.join("root");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("mkdir");
        fs::write(bin.join(java_exe_name()), b"").expect("java");
        fs::write(bin.join(javac_exe_name()), b"").expect("javac");
        assert_eq!(resolve_java_home(&root), Some(root.clone()));

        let nested = dir.join("archive");
        let inner = nested.join("jdk-21");
        let inner_bin = inner.join("bin");
        fs::create_dir_all(&inner_bin).expect("mkdir");
        fs::write(inner_bin.join(java_exe_name()), b"").expect("java");
        fs::write(inner_bin.join(javac_exe_name()), b"").expect("javac");
        assert_eq!(resolve_java_home(&nested), Some(inner));

        let empty = dir.join("empty");
        fs::create_dir_all(&empty).expect("mkdir");
        assert_eq!(resolve_java_home(&empty), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_label_formats_mb_and_unknown() {
        assert_eq!(size_label(0), "未知");
        assert_eq!(size_label(205_447_663), "196 MB");
    }
}
