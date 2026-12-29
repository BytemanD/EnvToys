//! 兼容 `npx skills` 的 `~/.agents/.skill-lock.json`（v3）读写。
//!
//! 锁文件不是 Agent Skills 标准的一部分，但 `npx skills` 与 `skills-cli` 等工具
//! 共用它记录安装来源与 `skillFolderHash`（GitHub 文件夹 tree SHA）。我们只在
//! 安装 / 卸载时按 v3 格式补写与清理对应条目，已安装列表仍以扫描目录为准。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

pub const LOCK_FILE_NAME: &str = ".skill-lock.json";

/// 只序列化本进程内的锁文件读改写；下载与安装目录操作仍可并行。
static LOCK_FILE_WRITE: Mutex<()> = Mutex::new(());

///  `%USERPROFILE%\.agents\.skill-lock.json`。
pub fn lock_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or_else(|| "无法确定用户主目录".to_string())?;
    Ok(PathBuf::from(home).join(".agents").join(LOCK_FILE_NAME))
}

/// 读取锁文件；缺失或损坏时返回空白 v3 结构，保留其余顶层字段。
pub fn read() -> Value {
    let path = lock_path().unwrap_or_default();
    read_from(&path)
}

fn read_from(path: &Path) -> Value {
    let mut root: Value = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(|value: &Value| value.is_object())
        .unwrap_or_else(|| json!({ "version": 3, "skills": {} }));
    if root.get("version").is_none() {
        root["version"] = json!(3);
    }
    if !root.get("skills").is_some_and(Value::is_object) {
        root["skills"] = json!({});
    }
    root
}

fn write(path: &Path, root: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("创建 .agents 目录失败：{err}"))?;
    }
    let text = serde_json::to_string_pretty(root)
        .map_err(|err| format!("序列化 skill lock 失败：{err}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|err| format!("写入 skill lock 失败：{err}"))?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(format!("替换 skill lock 失败：{err}"))
        }
    }
}

/// 按 `skillPath` 末尾的 `<folder>/SKILL.md` 查找对应条目。
pub fn find_by_folder<'a>(root: &'a Value, folder: &str) -> Option<(&'a String, &'a Value)> {
    let skills = root.get("skills")?.as_object()?;
    let suffix = format!("/{folder}/SKILL.md");
    skills.iter().find(|(_, value)| {
        value
            .get("skillPath")
            .and_then(Value::as_str)
            .is_some_and(|path| {
                path.eq_ignore_ascii_case(&suffix)
                    || path.eq_ignore_ascii_case(&format!("{folder}/SKILL.md"))
            })
    })
}

/// 安装成功后补写 v3 条目。
pub fn upsert(
    name: &str,
    source: &str,
    skill_path: &str,
    commit: &str,
    skill_folder_hash: &str,
) -> Result<(), String> {
    let _guard = LOCK_FILE_WRITE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = lock_path()?;
    let mut root = read_from(&path);
    let now = timestamp_now();
    let entry = json!({
        "commit": commit,
        "installMode": "copy",
        "installedAt": now,
        "skillFolderHash": skill_folder_hash,
        "skillPath": skill_path,
        "source": source,
        "sourceType": "github",
        "sourceUrl": format!("https://github.com/{source}.git"),
        "updatedAt": now,
    });
    if let Some(skills) = root.get_mut("skills").and_then(Value::as_object_mut) {
        let key = if name.is_empty() {
            skill_path
                .rsplit('/')
                .nth(1)
                .unwrap_or(name)
                .to_string()
        } else {
            name.to_string()
        };
        skills.insert(key, entry);
    }
    write(&path, &root)
}

/// 卸载后清理对应条目（按展示名 / 文件夹名 / `skillPath` 匹配）。
pub fn remove(folder: &str, name: &str) -> Result<(), String> {
    let _guard = LOCK_FILE_WRITE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = lock_path()?;
    let mut root = read_from(&path);
    let suffix = format!("/{folder}/SKILL.md");
    let direct = format!("{folder}/SKILL.md");
    let mut removed = false;
    if let Some(skills) = root.get_mut("skills").and_then(Value::as_object_mut) {
        let keys: Vec<String> = skills
            .iter()
            .filter(|(key, value)| {
                key.eq_ignore_ascii_case(name)
                    || key.eq_ignore_ascii_case(folder)
                    || value
                        .get("skillPath")
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.eq_ignore_ascii_case(&suffix) || p.eq_ignore_ascii_case(&direct))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            skills.remove(&key);
            removed = true;
        }
    }
    if removed {
        write(&path, &root)?;
    }
    Ok(())
}

/// ISO8601 UTC 毫秒时间戳，例如 `2026-12-29T07:12:49.457Z`。
fn timestamp_now() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let days = millis.div_euclid(86_400_000);
    let rem = millis.rem_euclid(86_400_000);
    let hour = rem / 3_600_000;
    let minute = (rem % 3_600_000) / 60_000;
    let second = (rem % 60_000) / 1_000;
    let ms = rem % 1_000;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// Howard Hinnant 的公历日期换算（自 1970-01-01 起的天数）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_816), (2026, 12, 29));
    }
}
