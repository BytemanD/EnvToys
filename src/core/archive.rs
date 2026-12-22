//! 共享 zip 安全解压工具：Nacos 离线包与 JDK 归档包复用。
//!
//! 归档安装的关键约束：拒绝绝对路径与 `..` 路径穿越，支持剥离公共顶层目录
//! （各 JDK 发行版 zip 通常都带同一层根目录），解压到临时目录校验通过后再原子改名。

use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

/// 压缩包内是否所有条目共享同一个顶层目录；返回该目录名。
pub fn common_top_dir<R: Read + Seek>(archive: &ZipArchive<R>) -> Option<String> {
    let mut top: Option<String> = None;
    for name in archive.file_names() {
        let first = name.split(|c: char| c == '/' || c == '\\').next()?;
        if first.is_empty() || first == ".." {
            continue;
        }
        match &top {
            None => top = Some(first.to_string()),
            Some(existing) if existing != first => return None,
            Some(_) => {}
        }
    }
    top
}

/// 解压 zip 到目标目录；`strip_top` 为压缩包公共顶层目录名时剥离该前缀。
/// 拒绝 `..` 路径穿越，目录 / 文件分别落盘。
pub fn extract_zip<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    target_dir: &Path,
    strip_top: Option<&str>,
) -> Result<(), String> {
    fs::create_dir_all(target_dir).map_err(|e| format!("创建部署目录失败: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("读取压缩条目失败: {e}"))?;
        let rel_name = match strip_top {
            Some(top) => strip_top_prefix(entry.name(), top),
            None => entry.name(),
        };
        if rel_name.is_empty() {
            continue;
        }
        let rel = sanitize_entry(rel_name)?;
        let out_path = target_dir.join(&rel);

        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("创建目录失败: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out = fs::File::create(&out_path).map_err(|e| format!("写入文件失败: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("解压文件失败: {e}"))?;
        }
    }
    Ok(())
}

/// 剥离压缩条目顶层目录前缀（兼容 `/` 与 `\` 分隔符）。
pub fn strip_top_prefix<'a>(name: &'a str, top: &str) -> &'a str {
    let forward = format!("{top}/");
    let back = format!("{top}\\");
    if let Some(rest) = name.strip_prefix(&forward) {
        rest
    } else if let Some(rest) = name.strip_prefix(&back) {
        rest
    } else {
        name
    }
}

/// 校验 zip 条目相对路径：拒绝绝对路径与 `..` 穿越；返回安全的相对路径。
pub fn sanitize_entry(name: &str) -> Result<PathBuf, String> {
    let cleaned = name.replace('\\', "/");
    if cleaned.starts_with('/') || cleaned.split('/').next().is_some_and(|first| first.contains(':')) {
        return Err(format!("压缩包包含绝对路径条目: {name}"));
    }
    let mut rel = PathBuf::new();
    for component in cleaned.split('/') {
        match component {
            "" | "." => {}
            ".." => return Err(format!("压缩包包含非法路径条目: {name}")),
            other => rel.push(other),
        }
    }
    if rel.as_os_str().is_empty() {
        Err(format!("压缩包包含空路径条目: {name}"))
    } else {
        Ok(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_entry_rejects_absolute_and_traversal() {
        assert_eq!(sanitize_entry("bin/java.exe").unwrap(), PathBuf::from("bin/java.exe"));
        assert_eq!(sanitize_entry("bin\\java.exe").unwrap(), PathBuf::from("bin/java.exe"));
        assert!(sanitize_entry("../evil").is_err());
        assert!(sanitize_entry("bin/../../evil").is_err());
        assert!(sanitize_entry("/etc/passwd").is_err());
        assert!(sanitize_entry("C:/Windows/win.ini").is_err());
        assert!(sanitize_entry("").is_err());
    }

    #[test]
    fn strip_top_prefix_handles_both_separators() {
        assert_eq!(strip_top_prefix("jdk-21/bin/java", "jdk-21"), "bin/java");
        assert_eq!(strip_top_prefix("jdk-21\\bin\\java", "jdk-21"), "bin\\java");
        assert_eq!(strip_top_prefix("bin/java", "jdk-21"), "bin/java");
    }
}
