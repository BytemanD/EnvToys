//! Go 模块数据模型与纯函数：官方 zip 发行条目、安装记录、GOROOT 识别与版本解析。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 可用的 Go 归档发行条目（来自 go.dev 官方 JSON 或用户挑选的本地 zip）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoRelease {
    /// 稳定标识，如 `go-1.27.5`；本地 zip 使用 `local-<版本>`。
    pub id: String,
    /// 官方版本字符串，如 `go1.27.5`；本地 zip 为从归档名推断的版本。
    pub version: String,
    /// zip 下载地址（https）；本地 zip 为空。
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

impl GoRelease {
    pub fn display_name(&self) -> String {
        format!("Go {}", canonical_version(&self.version))
    }
}

/// 一条已安装 / 已导入的 Go 记录，落 SQLite `go_installs`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoInstall {
    pub id: String,
    /// 如 `go1.27.5`。
    pub version: String,
    /// GOROOT 目录（含 `bin/go.exe`）。
    pub goroot: String,
    /// 安装根目录；引用本机 Go 时与 `goroot` 相同。
    pub install_dir: String,
    pub source_url: String,
    pub sha256: String,
    /// 是否是当前默认 GOROOT。
    pub is_default: bool,
    /// `true` = 由 EnvToys 解压安装，可安全删除目录；`false` = 导入的本机 Go，只删记录。
    pub managed: bool,
    pub created_at: i64,
}

impl GoInstall {
    pub fn display_name(&self) -> String {
        format!("Go {}", canonical_version(&self.version))
    }
}

/// 由版本号生成稳定的安装 id，仅保留安全字符。
pub fn install_id(version: &str) -> String {
    let cleaned: String = format!("go-{version}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() || trimmed == "go" {
        "go".to_string()
    } else {
        trimmed
    }
}

/// 归一化版本号：去掉开头的 `go` 前缀与空白，如 `go1.27.5` → `1.27.5`。
pub fn canonical_version(version: &str) -> String {
    let trimmed = version.trim();
    let rest = trimmed
        .strip_prefix("go")
        .or_else(|| trimmed.strip_prefix("Go"))
        .unwrap_or(trimmed);
    rest.trim().to_string()
}

/// 平台上的 go 可执行文件名。
pub const fn go_exe_name() -> &'static str {
    if cfg!(windows) { "go.exe" } else { "go" }
}

pub fn go_executable(goroot: &Path) -> PathBuf {
    goroot.join("bin").join(go_exe_name())
}

/// 判断目录是否是可用的 GOROOT（含 `bin/go` 与标准库 `src`）。
pub fn is_goroot(dir: &Path) -> bool {
    go_executable(dir).is_file() && dir.join("src").is_dir()
}

/// 从解压根目录定位 GOROOT：先查根，再查单层子目录。
/// 官方 zip 剥离顶层 `go/` 后根目录即 GOROOT；这里也兼容未剥离的归档。
pub fn resolve_goroot(dir: &Path) -> Option<PathBuf> {
    if is_goroot(dir) {
        return Some(dir.to_path_buf());
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort();
    for child in children {
        if child.is_dir() && is_goroot(&child) {
            return Some(child);
        }
    }
    None
}

/// 从 `go version` 输出解析版本号，如 `go version go1.27.5 windows/amd64` → `go1.27.5`。
pub fn parse_go_version(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("go version ") {
            continue;
        }
        let token = trimmed
            .split_whitespace()
            .nth(2)
            .or_else(|| trimmed.split_whitespace().nth(1))?;
        if token.starts_with("go")
            && token[2..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            return Some(token.to_string());
        }
    }
    None
}

/// 从离线包名推断版本：`go1.27.5.windows-amd64.zip` → `go1.27.5`。
pub fn parse_version_from_archive(name: &str) -> Option<String> {
    let stem = name
        .trim()
        .trim_end_matches(['/', '\\'])
        .to_ascii_lowercase();
    let stem = stem.strip_suffix(".zip").unwrap_or(&stem);
    let raw = stem.split(".windows-").next()?;
    let version: String = raw
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let version = version.trim_end_matches('.');
    (version.matches('.').count() >= 2).then(|| format!("go{version}"))
}

/// 提取版本中的数字段：`go1.27.5` → `[1, 27, 5]`。
fn version_segments(version: &str) -> Vec<u64> {
    canonical_version(version)
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect()
}

/// 判断两处版本是否相同（归一化后比较，忽略 `go` 前缀与大小写）。
pub fn is_same_version(a: &str, b: &str) -> bool {
    canonical_version(a).eq_ignore_ascii_case(&canonical_version(b))
}

/// 版本降序比较（按数字段逐段比较，缺失段视为 0）。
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
    canonical_version(a).cmp(&canonical_version(b))
}

/// 人类可读的字节大小。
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

    #[test]
    fn canonical_and_install_id() {
        assert_eq!(canonical_version("go1.27.5"), "1.27.5");
        assert_eq!(canonical_version("1.27.5"), "1.27.5");
        assert_eq!(install_id("go1.27.5"), "go-1.27.5");
        assert_eq!(install_id(""), "go");
        assert!(is_same_version("go1.27.5", "1.27.5"));
        assert!(!is_same_version("go1.27.5", "go1.27.4"));
    }

    #[test]
    fn parse_go_version_output() {
        assert_eq!(
            parse_go_version("go version go1.27.5 windows/amd64").as_deref(),
            Some("go1.27.5")
        );
        assert_eq!(
            parse_go_version("go version go1.28rc1 windows/amd64").as_deref(),
            Some("go1.28rc1")
        );
        assert_eq!(parse_go_version("go env output"), None);
    }

    #[test]
    fn parse_version_from_archive_name() {
        assert_eq!(
            parse_version_from_archive("go1.27.5.windows-amd64.zip").as_deref(),
            Some("go1.27.5")
        );
        assert_eq!(parse_version_from_archive("go.zip"), None);
    }

    #[test]
    fn compare_versions_descending() {
        assert!(compare_versions("go1.27.5", "go1.27.4") == std::cmp::Ordering::Greater);
        assert!(compare_versions("go1.27.10", "go1.27.5") == std::cmp::Ordering::Greater);
        assert!(compare_versions("go1.27.0", "go1.26.9") == std::cmp::Ordering::Greater);
    }

    #[test]
    fn resolve_goroot_finds_standard_and_nested_layouts() {
        let dir = std::env::temp_dir().join(format!(
            "envtoys-go-models-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let root = dir.join("root");
        fs::create_dir_all(root.join("bin")).expect("mkdir");
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::write(root.join("bin").join(go_exe_name()), b"").expect("go");
        assert_eq!(resolve_goroot(&root), Some(root.clone()));

        let nested = dir.join("archive").join("go");
        fs::create_dir_all(nested.join("bin")).expect("mkdir");
        fs::create_dir_all(nested.join("src")).expect("mkdir");
        fs::write(nested.join("bin").join(go_exe_name()), b"").expect("go");
        assert_eq!(resolve_goroot(&dir.join("archive")), Some(nested));

        let _ = fs::remove_dir_all(&dir);
    }
}
