//! WinSW 服务日志读取：按尾部截断读取 `<部署目录>/logs/<service_id>.{out,err}.log`。
//!
//! 仅做只读文件访问，不解析或篡改服务日志；限制读取字节与行数，避免大日志拖慢 UI。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// 单个日志文件最多读取的尾部字节数。
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024;
/// 界面展示的最大行数。
pub const DEFAULT_MAX_LINES: usize = 400;

/// 返回 WinSW 生成的 stdout / stderr 日志路径（`<logmode>roll</logmode>` 口径）。
pub fn log_paths(install_dir: &Path, service_id: &str) -> (PathBuf, PathBuf) {
    let dir = install_dir.join("logs");
    (
        dir.join(format!("{service_id}.out.log")),
        dir.join(format!("{service_id}.err.log")),
    )
}

/// 读取文件末尾最多 `max_bytes` 字节，丢弃被截断的第一行，返回 UTF-8 无损文本。
pub fn read_tail(path: &Path, max_bytes: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return String::new();
    };
    let start = len.saturating_sub(max_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let to_read = (len - start) as usize;
    if file.take(to_read as u64).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    if start > 0 {
        // 从行首开始展示，避免半截字符/半行误导排障。
        match text.find('\n') {
            Some(pos) => text[pos + 1..].to_string(),
            None => String::new(),
        }
    } else {
        text.into_owned()
    }
}

/// 读取文件尾部并只保留最后 `max_lines` 行。
pub fn tail_lines(path: &Path, max_lines: usize, max_bytes: u64) -> String {
    let text = read_tail(path, max_bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        return text;
    }
    let skipped = lines.len() - max_lines;
    let mut out = format!("… 已省略前 {skipped} 行\n");
    for line in &lines[skipped..] {
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_path() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        env::temp_dir().join(format!(
            "envtoys-service-log-{}-{nanos}-{seq}.log",
            std::process::id()
        ))
    }

    #[test]
    fn log_paths_follow_winsw_roll_convention() {
        let (out, err) = log_paths(Path::new("D:\\EnvToys\\apps\\mysql-8.0.40"), "mysql-8.0.40");
        assert_eq!(out, Path::new("D:\\EnvToys\\apps\\mysql-8.0.40\\logs\\mysql-8.0.40.out.log"));
        assert_eq!(err, Path::new("D:\\EnvToys\\apps\\mysql-8.0.40\\logs\\mysql-8.0.40.err.log"));
    }

    #[test]
    fn tail_lines_keeps_ending_lines_and_reports_omission() {
        let path = temp_path();
        let content: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        fs::write(&path, content).expect("write log");
        let tail = tail_lines(&path, 5, DEFAULT_MAX_BYTES);
        assert!(tail.starts_with("… 已省略前 15 行"));
        assert!(tail.contains("line 16\n"));
        assert!(tail.ends_with("line 20\n"));
        assert!(!tail.contains("line 15"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn read_tail_drops_partial_first_line_when_truncated() {
        let path = temp_path();
        fs::write(&path, "aaaaaaaaaabbbbb\nsecond line\n").expect("write log");
        let tail = read_tail(&path, 16);
        assert_eq!(tail, "second line\n");
        let _ = fs::remove_file(&path);
    }
}
