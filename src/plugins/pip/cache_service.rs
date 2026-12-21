//! uv 缓存查询与清理：封装 `uv cache dir / size / clean / prune`。
//!
//! 这些是 uv 顶层命令（不经过 `uv pip`、不绑定具体解释器）：
//! - `dir`：输出缓存目录路径；
//! - `size --human`：输出人类可读大小（如 `1.8GiB`），原样展示，不在界面层做换算；
//! - `clean`：清空全部缓存条目；
//! - `prune`：只清理过期 / 不可用条目，保留仍被引用的内容。

use std::time::Duration;

use crate::core::command::{CommandOutput, run_command_with_timeout};
use crate::plugins::pip::package_service::find_uv;

/// 缓存操作无状态，可在后台执行器里直接持有。
#[derive(Debug, Clone, Default)]
pub struct UvCacheService;

impl UvCacheService {
    /// `uv cache dir`：返回缓存目录路径。
    pub fn dir(&self) -> Result<String, String> {
        let uv = resolve_uv();
        let res = run_with_timeout(&uv, &["cache", "dir"], Duration::from_secs(15));
        if !res.success() {
            return Err(error_message(&res));
        }
        parse_cache_value(&res.stdout).ok_or_else(|| "未解析到缓存目录".to_string())
    }

    /// `uv cache size --human`：返回人类可读缓存大小（如 `1.8GiB`），原样展示。
    pub fn size(&self) -> Result<String, String> {
        let uv = resolve_uv();
        let res = run_with_timeout(
            &uv,
            &["cache", "size", "--human"],
            Duration::from_secs(30),
        );
        if !res.success() {
            return Err(error_message(&res));
        }
        parse_cache_value(&res.stdout).ok_or_else(|| "未解析到缓存大小".to_string())
    }

    /// `uv cache clean`：清空全部缓存。原始输出如实返回，由调用方判断成败。
    pub fn clean(&self) -> CommandOutput {
        let uv = resolve_uv();
        run_with_timeout(&uv, &["cache", "clean"], Duration::from_secs(120))
    }

    /// `uv cache prune`：只清理过期 / 不可用缓存条目。
    pub fn prune(&self) -> CommandOutput {
        let uv = resolve_uv();
        run_with_timeout(&uv, &["cache", "prune"], Duration::from_secs(120))
    }
}

fn resolve_uv() -> String {
    find_uv().unwrap_or_else(|| "uv".to_string())
}

fn run_with_timeout(program: &str, args: &[&str], timeout: Duration) -> CommandOutput {
    run_command_with_timeout(program, args, &[], timeout)
}

/// 取 stdout 中最后一条非空、非前导提示的文本行。
///
/// `uv cache size` 会先打印一条 experimental warning；大小值在后续行。
/// 路径 / 大小均可能被 uv 加一行 `Using Python ...` 之类的前导说明，一并跳过。
pub(crate) fn parse_cache_value(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && !is_preamble(line))
        .map(str::to_string)
}

fn is_preamble(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("warning")
        || lower.starts_with("cause:")
        || lower.starts_with("using ")
}

/// 命令失败时优先透出 stderr，其次 stdout；两者为空时给兜底文案。
fn error_message(res: &CommandOutput) -> String {
    let stderr = res.stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_string();
    }
    let stdout = res.stdout.trim();
    if !stdout.is_empty() {
        return stdout.to_string();
    }
    "命令执行失败".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cache_value_returns_last_non_preamble_line() {
        let human = "warning: `uv cache size` is experimental and may change without warning.\n1.8GiB";
        assert_eq!(parse_cache_value(human).as_deref(), Some("1.8GiB"));

        let machine = "warning: experimental\n1904187561";
        assert_eq!(parse_cache_value(machine).as_deref(), Some("1904187561"));

        let dir = "D:\\Users\\me\\AppData\\Roaming\\uv\\cache";
        assert_eq!(parse_cache_value(dir).as_deref(), Some(dir));

        let with_using = "Using Python 3.13.0 environment at: D:\\py\\python.exe\n/root/.cache/uv";
        assert_eq!(parse_cache_value(with_using).as_deref(), Some("/root/.cache/uv"));
    }

    #[test]
    fn parse_cache_value_returns_none_for_empty_or_preamble_only() {
        assert_eq!(parse_cache_value(""), None);
        assert_eq!(parse_cache_value("   \n  \n"), None);
        let warnings_only = "warning: experimental\ncause: cache unavailable";
        assert_eq!(parse_cache_value(warnings_only), None);
    }

    #[test]
    fn error_message_prefers_stderr_over_stdout() {
        let stderr_only = CommandOutput {
            command: vec![],
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "cache locked\n".into(),
            timed_out: false,
        };
        assert_eq!(error_message(&stderr_only), "cache locked");

        let stdout_fallback = CommandOutput {
            command: vec![],
            exit_code: Some(1),
            stdout: "stdout failure\n".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(error_message(&stdout_fallback), "stdout failure");

        let empty = CommandOutput {
            command: vec![],
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(error_message(&empty), "命令执行失败");
    }
}
