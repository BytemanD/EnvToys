//! 操作历史：把用户操作结果和失败命令落 SQLite，便于在应用内回溯与排障。
//!
//! 写入失败不影响主流程；历史表最多保留 [`MAX_RECORDS`] 条，避免无限增长。
//! 命令输出经 [`crate::core::command::mask_arg`] 脱敏后再落库，不记录环境变量值。

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::core::command::{CommandOutput, mask_arg};
use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;

/// 历史记录上限。
pub const MAX_RECORDS: i64 = 500;
/// 单条明细最大字节数。
pub const MAX_DETAIL_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationOutcome {
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct OperationLog {
    pub id: i64,
    pub created_at: i64,
    pub module: String,
    pub action: String,
    pub target: String,
    pub success: bool,
    pub summary: String,
    pub detail: String,
}

/// 记录一条操作结果；数据库不可用时静默跳过。
pub fn record(
    module: &str,
    action: &str,
    target: &str,
    outcome: OperationOutcome,
    summary: &str,
    detail: &str,
) {
    let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
        return;
    };
    let Ok(conn) = db.connect() else {
        return;
    };
    let _ = insert(&conn, module, action, target, outcome, summary, detail);
}

/// 记录一次用户操作结果（成功或失败），供面板回调使用。
pub fn record_outcome(
    module: &str,
    action: &str,
    target: &str,
    success: bool,
    summary: &str,
    detail: &str,
) {
    let outcome = if success {
        OperationOutcome::Success
    } else {
        OperationOutcome::Error
    };
    record(module, action, target, outcome, summary, detail);
}

/// 记录一次成功操作。
pub fn record_success(module: &str, action: &str, target: &str, summary: &str) {
    record_outcome(module, action, target, true, summary, "");
}

/// 记录一次失败操作。
pub fn record_failure(module: &str, action: &str, target: &str, summary: &str, detail: &str) {
    record_outcome(module, action, target, false, summary, detail);
}

/// 记录一次命令失败：脱敏命令与输出，按可执行文件名归类。
pub fn record_command_failure(output: &CommandOutput) {
    let program = output.command.first().cloned().unwrap_or_default();
    let name = program
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&program)
        .to_string();
    let target = output
        .command
        .get(1)
        .map(|s| mask_arg(s))
        .unwrap_or_default();
    let summary = if output.timed_out {
        "命令执行超时".to_string()
    } else {
        let line = output
            .stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .or_else(|| output.stdout.lines().find(|l| !l.trim().is_empty()))
            .unwrap_or("命令执行失败");
        clip(line, 200)
    };
    let detail = mask_command_summary(output);
    record(&name, "命令失败", &target, OperationOutcome::Error, &summary, &detail);
}

/// 读取历史（最新在前）；`only_failures` 为真时只返回失败/告警。
pub fn list(limit: i64, only_failures: bool) -> Vec<OperationLog> {
    let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
        return Vec::new();
    };
    let Ok(conn) = db.connect() else {
        return Vec::new();
    };
    let sql = if only_failures {
        "SELECT id, created_at, module, action, target, success, summary, detail \
         FROM operation_logs WHERE success = 0 ORDER BY id DESC LIMIT ?1"
    } else {
        "SELECT id, created_at, module, action, target, success, summary, detail \
         FROM operation_logs ORDER BY id DESC LIMIT ?1"
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    stmt.query_map(params![limit], |row| {
        Ok(OperationLog {
            id: row.get(0)?,
            created_at: row.get(1)?,
            module: row.get(2)?,
            action: row.get(3)?,
            target: row.get(4)?,
            success: row.get::<_, i64>(5)? != 0,
            summary: row.get(6)?,
            detail: row.get(7)?,
        })
    })
    .ok()
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// 清空历史记录。
pub fn clear() {
    let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
        return;
    };
    if let Ok(conn) = db.connect() {
        let _ = conn.execute("DELETE FROM operation_logs", []);
    }
}

fn insert(
    conn: &Connection,
    module: &str,
    action: &str,
    target: &str,
    outcome: OperationOutcome,
    summary: &str,
    detail: &str,
) -> rusqlite::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let success = outcome == OperationOutcome::Success;
    conn.execute(
        "INSERT INTO operation_logs (created_at, module, action, target, success, summary, detail) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            now,
            module,
            action,
            target,
            if success { 1 } else { 0 },
            clip(summary, 300),
            clip(detail, MAX_DETAIL_BYTES),
        ],
    )?;
    // 超过上限时删掉较早的记录（保留最新 MAX_RECORDS 条）。
    conn.execute(
        "DELETE FROM operation_logs WHERE id NOT IN \
         (SELECT id FROM operation_logs ORDER BY id DESC LIMIT ?1)",
        params![MAX_RECORDS],
    )?;
    Ok(())
}

fn mask_command_summary(output: &CommandOutput) -> String {
    let mut lines = Vec::new();
    for line in output.summary().lines() {
        if let Some(rest) = line.strip_prefix("Command: ") {
            let masked = rest
                .split_whitespace()
                .map(mask_arg)
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("Command: {masked}"));
        } else {
            lines.push(line.to_string());
        }
    }
    lines.join("\n")
}

fn clip(text: &str, max: usize) -> String {
    let bytes = text.as_bytes();
    if bytes.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// 时间戳格式化为 `MM-DD HH:MM:SS`（本地时间，仅用于展示）。
pub fn format_time(epoch_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "--".to_string();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        // Unix epoch (1601-01-01) 到 1970-01-01 的 100ns tick 数。
        let ticks = (epoch_secs as u64).saturating_mul(10_000_000) + 116_444_736_000_000_000;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut utc = SYSTEMTIME::default();
        let mut st = SYSTEMTIME::default();
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut st) == 0
            {
                return "--".to_string();
            }
        }
        format!(
            "{:02}-{:02} {:02}:{:02}:{:02}",
            st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
    #[cfg(not(windows))]
    {
        let _ = epoch_secs;
        "--".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_respects_utf8_boundaries() {
        assert_eq!(clip("abc", 10), "abc");
        let s = "中文测试内容";
        let out = clip(s, 4);
        assert!(out.ends_with('…'));
        assert!(out.len() <= 7);
    }

    #[test]
    fn mask_command_summary_hides_secret_argument() {
        let output = CommandOutput {
            command: vec![
                "uv".into(),
                "pip".into(),
                "install".into(),
                "--token=supersecret".into(),
            ],
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "error: unauthorized".into(),
            timed_out: false,
        };
        let detail = mask_command_summary(&output);
        assert!(detail.contains("--token=<redacted>"));
        assert!(!detail.contains("supersecret"));
    }

    #[test]
    fn insert_and_query_history_in_temp_db() {
        let dir = std::env::temp_dir().join(format!("envtoys-oplog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create dir");
        let db = AppDatabase::open(dir.join("envtoys.db")).expect("open db");
        let conn = db.connect().expect("connect");
        insert(
            &conn,
            "Nacos",
            "部署",
            "nacos-2.4.0",
            OperationOutcome::Error,
            "解压失败",
            "详细输出",
        )
        .expect("insert");
        let mut stmt = conn
            .prepare("SELECT module, target, success, summary FROM operation_logs")
            .expect("prepare");
        let row: (String, String, i64, String) = stmt
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .expect("query");
        assert_eq!(row, ("Nacos".into(), "nacos-2.4.0".into(), 0, "解压失败".into()));
        drop(stmt);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
