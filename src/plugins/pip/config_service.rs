//! Read and write pip configuration through `python -m pip config`.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::core::command::{CommandOutput, run_command_with_timeout};

const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipConfig {
    pub index_url: String,
    pub extra_index_url: String,
    pub timeout: String,
    pub trusted_host: String,
}

#[derive(Debug, Clone, Default)]
pub struct PipConfigService;

/// 一个可选用的 pip 镜像预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipMirror {
    pub name: &'static str,
    pub index_url: &'static str,
    /// 建议填入 trusted-host 的主机名；`None` 表示不建议。
    pub trusted_host: Option<&'static str>,
}

/// 内置 pip 镜像预设：官方 PyPI 与常用国内镜像。
///
/// 视图选中预设后回填 index-url；trusted-host 仅在留空时给出建议，不强制写死。
pub static PIP_MIRRORS: &[PipMirror] = &[
    PipMirror {
        name: "官方 PyPI",
        index_url: "https://pypi.org/simple",
        trusted_host: Some("pypi.org"),
    },
    PipMirror {
        name: "清华大学",
        index_url: "https://pypi.tuna.tsinghua.edu.cn/simple",
        trusted_host: Some("pypi.tuna.tsinghua.edu.cn"),
    },
    PipMirror {
        name: "阿里云",
        index_url: "https://mirrors.aliyun.com/pypi/simple/",
        trusted_host: Some("mirrors.aliyun.com"),
    },
    PipMirror {
        name: "腾讯云",
        index_url: "https://mirrors.cloud.tencent.com/pypi/simple",
        trusted_host: Some("mirrors.cloud.tencent.com"),
    },
    PipMirror {
        name: "中科大",
        index_url: "https://pypi.mirrors.ustc.edu.cn/simple",
        trusted_host: Some("pypi.mirrors.ustc.edu.cn"),
    },
    PipMirror {
        name: "豆瓣",
        index_url: "https://pypi.douban.com/simple",
        trusted_host: Some("pypi.douban.com"),
    },
];

impl PipConfigService {
    /// Load the effective/global pip configuration for the given interpreter.
    pub fn load(&self, python_path: &str) -> Result<PipConfig, String> {
        let res = run_python(python_path, &["-m", "pip", "config", "list"]);
        if !res.success() && res.stdout.trim().is_empty() {
            let detail = res.stderr.trim();
            return Err(if detail.is_empty() {
                "读取 pip 配置失败".to_string()
            } else {
                detail.to_string()
            });
        }
        Ok(Self::config_from_map(&Self::parse_config_list(&res.stdout)))
    }

    /// Set a single pip config key for the current user.
    pub fn set(&self, python_path: &str, key: &str, value: &str) -> CommandOutput {
        run_python(python_path, &["-m", "pip", "config", "set", "--user", key, value])
    }

    /// Remove a single pip config key for the current user.
    pub fn unset(&self, python_path: &str, key: &str) -> CommandOutput {
        run_python(python_path, &["-m", "pip", "config", "unset", "--user", key])
    }

    /// Apply all four supported keys in order; blank values unset the key, others set it.
    ///
    /// 调用方负责在后台线程执行；返回每条命令的输出，便于在界面上汇总成败。
    pub fn apply(&self, python_path: &str, config: &PipConfig) -> Vec<CommandOutput> {
        let entries = [
            ("global.index-url", trimmed_non_empty(&config.index_url)),
            ("global.extra-index-url", trimmed_non_empty(&config.extra_index_url)),
            ("global.timeout", trimmed_non_empty(&config.timeout)),
            ("global.trusted-host", trimmed_non_empty(&config.trusted_host)),
        ];
        entries
            .into_iter()
            .map(|(key, value)| match value {
                Some(value) => self.set(python_path, key, value),
                None => self.unset(python_path, key),
            })
            .collect()
    }

    /// Parse `pip config list` output into `key -> value`.
    ///
    /// Handles `key=value`, surrounding single/double quotes, values containing `=`,
    /// blank lines and `#` comments.
    pub fn parse_config_list(text: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for line in text.lines() {
            let raw = line.trim();
            if raw.is_empty() || raw.starts_with('#') {
                continue;
            }
            let Some((key, value)) = raw.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let value = remove_surrounding(value.trim(), '\'');
            let value = remove_surrounding(value, '"');
            map.insert(key.to_string(), value.to_string());
        }
        map
    }

    fn config_from_map(map: &HashMap<String, String>) -> PipConfig {
        let index_url = map
            .get("global.index-url")
            .or_else(|| map.get(":env:.index-url"))
            .cloned()
            .unwrap_or_default();
        PipConfig {
            index_url,
            extra_index_url: map.get("global.extra-index-url").cloned().unwrap_or_default(),
            timeout: map.get("global.timeout").cloned().unwrap_or_default(),
            trusted_host: map.get("global.trusted-host").cloned().unwrap_or_default(),
        }
    }
}

fn run_python(python_path: &str, args: &[&str]) -> CommandOutput {
    run_command_with_timeout(python_path, args, &[], CONFIG_TIMEOUT)
}

fn trimmed_non_empty(value: &str) -> Option<&str> {
    let value = value.trim();
    if value.is_empty() { None } else { Some(value) }
}

fn remove_surrounding(value: &str, quote: char) -> &str {
    let quote_len = quote.len_utf8();
    if value.len() >= quote_len * 2 && value.starts_with(quote) && value.ends_with(quote) {
        &value[quote_len..value.len() - quote_len]
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_config_list_handles_quotes_comments_equals_and_scopes() {
        let text = "\
# comment line
global.index-url='https://pypi.tuna.tsinghua.edu.cn/simple'
global.extra-index-url=\"https://mirror.example/simple?token=abc=def\"
global.timeout=30
global.trusted-host = mirror.example
:env:.index-url='https://env.example/simple'
global.no-value=
line-without-equals
  # indented comment = ignored
=missing-key
";
        let map = PipConfigService::parse_config_list(text);
        assert_eq!(
            map.get("global.index-url").map(String::as_str),
            Some("https://pypi.tuna.tsinghua.edu.cn/simple")
        );
        assert_eq!(
            map.get("global.extra-index-url").map(String::as_str),
            Some("https://mirror.example/simple?token=abc=def")
        );
        assert_eq!(map.get("global.timeout").map(String::as_str), Some("30"));
        assert_eq!(map.get("global.trusted-host").map(String::as_str), Some("mirror.example"));
        assert_eq!(
            map.get(":env:.index-url").map(String::as_str),
            Some("https://env.example/simple")
        );
        assert_eq!(map.get("global.no-value").map(String::as_str), Some(""));
        assert!(!map.contains_key("line-without-equals"));
        assert!(!map.contains_key(""));
        assert!(!map.contains_key("# indented comment"));
        assert_eq!(map.len(), 6);
    }

    #[test]
    fn parse_config_list_strips_quotes_like_kotlin() {
        let map = PipConfigService::parse_config_list(
            "global.index-url='https://a.example/simple'\n:env:.index-url=\"\"\nglobal.timeout=' 15 '\n",
        );
        assert_eq!(map["global.index-url"], "https://a.example/simple");
        assert_eq!(map[":env:.index-url"], "");
        // Kotlin only removes quotes when they surround the whole value, then does not re-trim.
        assert_eq!(map["global.timeout"], " 15 ");
    }

    #[test]
    fn config_from_map_prefers_global_and_falls_back_to_env_index() {
        let map = PipConfigService::parse_config_list(
            ":env:.index-url='https://env.example/simple'\nglobal.extra-index-url=https://extra.example/simple\nglobal.timeout=60\nglobal.trusted-host=extra.example\n",
        );
        let config = PipConfigService::config_from_map(&map);
        assert_eq!(
            config,
            PipConfig {
                index_url: "https://env.example/simple".into(),
                extra_index_url: "https://extra.example/simple".into(),
                timeout: "60".into(),
                trusted_host: "extra.example".into(),
            }
        );

        let mut with_global = map.clone();
        with_global.insert("global.index-url".into(), "https://global.example/simple".into());
        let config = PipConfigService::config_from_map(&with_global);
        assert_eq!(config.index_url, "https://global.example/simple");

        let empty = PipConfigService::config_from_map(&HashMap::new());
        assert_eq!(empty, PipConfig::default());
    }

    #[test]
    fn blank_values_unset_and_non_blank_values_are_trimmed() {
        // Mirrors what `apply` sends to `set`/`unset` without executing pip.
        let config = PipConfig {
            index_url: "  https://pypi.example/simple  ".into(),
            extra_index_url: "   ".into(),
            timeout: String::new(),
            trusted_host: "\tmirror.example\n".into(),
        };
        let entries = [
            ("global.index-url", trimmed_non_empty(&config.index_url)),
            ("global.extra-index-url", trimmed_non_empty(&config.extra_index_url)),
            ("global.timeout", trimmed_non_empty(&config.timeout)),
            ("global.trusted-host", trimmed_non_empty(&config.trusted_host)),
        ];
        assert_eq!(entries, [
            ("global.index-url", Some("https://pypi.example/simple")),
            ("global.extra-index-url", None),
            ("global.timeout", None),
            ("global.trusted-host", Some("mirror.example")),
        ]);
    }

    #[test]
    fn pip_mirrors_have_unique_names_and_valid_urls() {
        let names: Vec<&str> = PIP_MIRRORS.iter().map(|m| m.name).collect();
        let mut dedup = names.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(names.len(), dedup.len(), "镜像名称不能重复");
        for mirror in PIP_MIRRORS {
            assert!(mirror.index_url.starts_with("https://"), "{} 缺少 https 前缀", mirror.name);
            assert!(!mirror.name.is_empty());
        }
        assert!(PIP_MIRRORS.iter().any(|m| m.name == "官方 PyPI"));
    }

    #[test]
    fn pip_config_serde_roundtrip() {
        let config = PipConfig {
            index_url: "https://pypi.example/simple".into(),
            extra_index_url: "https://extra.example/simple".into(),
            timeout: "30".into(),
            trusted_host: "mirror.example".into(),
        };
        let json = serde_json::to_string(&config).unwrap();
        let back: PipConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, config);
        let tolerant: PipConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(tolerant, PipConfig::default());
    }
}
