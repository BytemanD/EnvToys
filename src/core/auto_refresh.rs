//! 后台自动状态对账间隔偏好：只刷新当前可见的已加载模块，关闭时不产生后台轮询。

use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;

const KEY_INTERVAL: &str = "app.auto_refresh_secs";
pub const DEFAULT_INTERVAL_SECS: u64 = 60;

/// 下拉选项：(秒数, 文案)。0 表示关闭。
pub const OPTIONS: &[(u64, &str)] = &[
    (0, "关闭"),
    (30, "30 秒"),
    (60, "60 秒"),
    (300, "5 分钟"),
];

pub fn interval_secs() -> u64 {
    let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
        return DEFAULT_INTERVAL_SECS;
    };
    db.pref_get(KEY_INTERVAL)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| OPTIONS.iter().any(|(secs, _)| secs == v))
        .unwrap_or(DEFAULT_INTERVAL_SECS)
}

pub fn set_interval_secs(secs: u64) {
    if !OPTIONS.iter().any(|(v, _)| *v == secs) {
        return;
    }
    let Ok(db) = AppDatabase::open(AppPaths::discover().db_file()) else {
        return;
    };
    let _ = db.pref_set(KEY_INTERVAL, &secs.to_string());
}
