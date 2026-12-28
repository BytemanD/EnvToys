//! 标准日志初始化：`tracing` 门面 + `tracing-subscriber` 文件层，按日期滚动落盘。
//!
//! - 日志文件落在应用配置「存储目录」的 `logs/` 下（[`ServiceConfig::logs_dir_path()`]），
//!   前缀 `envtoys`、后缀 `log`，按天滚动；未配置时回退默认配置目录下的 `logs/`；
//! - 级别由 `ENVTOYS_LOG` 覆盖（trace/debug/info/warn/error），默认 debug 构建走
//!   DEBUG、release 构建走 INFO；
//! - 重复初始化（测试 / 二次调用）静默忽略，不影响启动；
//! - 测试环境不主动调用本函数，不强制写日志文件。
//!
//! 敏感口径：命令参数 / 环境变量只在 [`crate::core::command`] 审计点按脱敏规则记录，
//! 鉴权 secret、JAVA_HOME 等不在这里整值打印。

use std::env;

use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::layer;
use tracing_subscriber::prelude::*;

use crate::core::service_config::ServiceConfig;

/// 日志文件名前缀；日期落在前缀与后缀之间。
const LOG_PREFIX: &str = "envtoys";
/// 日志文件名后缀（不含点号）。
const LOG_SUFFIX: &str = "log";

/// 在应用启动入口初始化全局日志 subscriber。
///
/// 应在 GPUI 初始化之前调用；多次调用不会 panic。
pub fn init() {
    let logs_dir = ServiceConfig::load().logs_dir_path();
    let _ = std::fs::create_dir_all(&logs_dir);

    // 文件名格式 `envtoys.YYYY-MM-DD.log`：前缀在前、日期居中、后缀在后。
    let file_appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_PREFIX)
        .filename_suffix(LOG_SUFFIX)
        .build(&logs_dir);

    let Ok(file_appender) = file_appender else {
        return;
    };
    let file_layer = layer().with_writer(file_appender).with_ansi(false);

    let collector = tracing_subscriber::registry()
        .with(file_layer)
        .with(resolve_level());

    // 已被其他组件注册时保持现状，不报错。
    let _ = tracing::subscriber::set_global_default(collector);
}

/// 解析日志级别：`ENVTOYS_LOG` 显式指定优先；否则按 profile 分环境。
fn resolve_level() -> LevelFilter {
    let from_env = env::var("ENVTOYS_LOG")
        .ok()
        .and_then(|var| level_from_str(var.trim()));
    from_env.unwrap_or_else(|| {
        if cfg!(debug_assertions) {
            LevelFilter::DEBUG
        } else {
            LevelFilter::INFO
        }
    })
}

fn level_from_str(var: &str) -> Option<LevelFilter> {
    match var.to_ascii_lowercase().as_str() {
        "trace" => Some(LevelFilter::TRACE),
        "debug" => Some(LevelFilter::DEBUG),
        "info" => Some(LevelFilter::INFO),
        "warn" => Some(LevelFilter::WARN),
        "error" => Some(LevelFilter::ERROR),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_from_str_parses_known_levels_and_ignores_unknown() {
        assert_eq!(level_from_str("trace"), Some(LevelFilter::TRACE));
        assert_eq!(level_from_str("DEBUG"), Some(LevelFilter::DEBUG));
        assert_eq!(level_from_str("info"), Some(LevelFilter::INFO));
        assert_eq!(level_from_str("warn"), Some(LevelFilter::WARN));
        assert_eq!(level_from_str("error"), Some(LevelFilter::ERROR));
        assert_eq!(level_from_str("verbose"), None);
        assert_eq!(level_from_str(""), None);
    }

    #[test]
    fn log_file_name_pieces_match_prefix_date_suffix() {
        // 滚动文件名形如 `envtoys.2026-12-22.log`，日期夹在前缀与后缀之间。
        assert_eq!(LOG_PREFIX, "envtoys");
        assert_eq!(LOG_SUFFIX, "log");
        let name = format!("{LOG_PREFIX}.2026-12-22.{LOG_SUFFIX}");
        assert_eq!(name, "envtoys.2026-12-22.log");
    }
}
