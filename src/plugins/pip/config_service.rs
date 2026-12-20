//! 用户级 `uv.toml` 源配置读写：可视化表单背后的文件层。
//!
//! uv 没有修改配置的子命令，这里直接读写用户级配置文件：
//! - Windows：`%APPDATA%\uv\uv.toml`
//! - macOS/Linux：`$XDG_CONFIG_HOME/uv/uv.toml`（回退 `~/.config/uv/uv.toml`）
//!
//! 索引采用现代 `[[index]]` 表语法：主源标记 `default = true`，附加源为普通条目。
//! 读写只接管索引相关键，文件里其他配置项与注释通过 `toml_edit` 原样保留。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};

/// uv 索引配置（表单模型）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UvIndexConfig {
    /// 主源 URL（写入带 `default = true` 的 `[[index]]` 条目）。
    pub default_index: String,
    /// 附加源 URL 列表。
    pub extra_indexes: Vec<String>,
}

/// 一个可选用的 uv 镜像预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UvMirror {
    pub name: &'static str,
    pub index_url: &'static str,
}

/// 内置镜像预设：官方 PyPI 与常用国内镜像。
///
/// 视图选中预设后回填主源 URL；uv 没有 pip 的 `trusted-host` 概念，故不再提供该字段。
pub static UV_MIRRORS: &[UvMirror] = &[
    UvMirror {
        name: "官方 PyPI",
        index_url: "https://pypi.org/simple",
    },
    UvMirror {
        name: "清华大学",
        index_url: "https://pypi.tuna.tsinghua.edu.cn/simple",
    },
    UvMirror {
        name: "阿里云",
        index_url: "https://mirrors.aliyun.com/pypi/simple/",
    },
    UvMirror {
        name: "腾讯云",
        index_url: "https://mirrors.cloud.tencent.com/pypi/simple",
    },
    UvMirror {
        name: "中科大",
        index_url: "https://pypi.mirrors.ustc.edu.cn/simple",
    },
    UvMirror {
        name: "豆瓣",
        index_url: "https://pypi.douban.com/simple",
    },
];

#[derive(Debug, Clone, Default)]
pub struct UvConfigService;

impl UvConfigService {
    /// 用户级 uv.toml 路径。目录不存在时由保存流程创建。
    pub fn config_path() -> Result<PathBuf, String> {
        let base = config_base_dir().ok_or_else(|| "无法定位用户配置目录（缺少 APPDATA / HOME）".to_string())?;
        Ok(base.join("uv").join("uv.toml"))
    }

    /// 读取当前用户级 uv 索引配置；文件不存在时返回空配置，解析失败返回错误。
    pub fn load() -> Result<UvIndexConfig, String> {
        let path = Self::config_path()?;
        Self::load_from(&path)
    }

    /// 把表单配置写回用户级 uv.toml；返回实际写入的文件路径。
    pub fn save(&self, config: &UvIndexConfig) -> Result<PathBuf, String> {
        let path = Self::config_path()?;
        Self::save_to(&path, config)?;
        Ok(path)
    }

    fn load_from(path: &Path) -> Result<UvIndexConfig, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(_) => return Ok(UvIndexConfig::default()),
        };
        if text.trim().is_empty() {
            return Ok(UvIndexConfig::default());
        }
        let doc = parse_doc(&text)?;
        Ok(config_from_doc(&doc))
    }

    fn save_to(path: &Path, config: &UvIndexConfig) -> Result<(), String> {
        validate_urls(config)?;

        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(_) => String::new(),
        };
        let mut doc = if text.trim().is_empty() {
            DocumentMut::new()
        } else {
            parse_doc(&text)?
        };

        apply_to_doc(&mut doc, config);

        let main = trim(&config.default_index);
        let extras: Vec<&str> = config
            .extra_indexes
            .iter()
            .filter_map(|url| trim(url))
            .collect();
        if main.is_none() && extras.is_empty() {
            // 清空配置时不主动新建空文件；若原文件存在，仅移除索引段后回写。
            if path.exists() {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(io_error)?;
                }
                fs::write(path, doc.to_string()).map_err(io_error)?;
            }
            return Ok(());
        }

        let parent = path.parent().ok_or_else(|| "uv.toml 路径缺少父目录".to_string())?;
        fs::create_dir_all(parent).map_err(io_error)?;
        fs::write(path, doc.to_string()).map_err(io_error)?;
        Ok(())
    }
}

/// 从文档解析索引配置；兼容遗留的顶层 `index-url` / `extra-index-url` 写法。
fn config_from_doc(doc: &DocumentMut) -> UvIndexConfig {
    let mut default_index = String::new();
    let mut extras: Vec<String> = Vec::new();

    if let Some(indexes) = doc.get("index").and_then(|item| item.as_array_of_tables()) {
        for entry in indexes.iter() {
            let url = entry
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let is_default = entry
                .get("default")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            if is_default {
                default_index = url.to_string();
            } else {
                extras.push(url.to_string());
            }
        }
    }

    if default_index.is_empty() {
        if let Some(url) = doc.get("index-url").and_then(|value| value.as_str()) {
            let url = url.trim();
            if !url.is_empty() {
                default_index = url.to_string();
            }
        }
    }

    if extras.is_empty() {
        if let Some(item) = doc.get("extra-index-url") {
            match item {
                Item::Value(value) => match value {
                    Value::Array(array) => {
                        for value in array.iter() {
                            if let Some(url) = value.as_str() {
                                let url = url.trim();
                                if !url.is_empty() {
                                    extras.push(url.to_string());
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(url) = value.as_str() {
                            let url = url.trim();
                            if !url.is_empty() {
                                extras.push(url.to_string());
                            }
                        }
                    }
                },
                _ => {}
            }
        }
    }

    UvIndexConfig {
        default_index,
        extra_indexes: extras,
    }
}

/// 用表单配置覆盖文档中的索引段；其他顶层键、注释以及用户手写的特殊索引条目一律保留。
///
/// 保留策略：
/// - 与表单主源 / 附加源 URL 命中的已有条目，保留其原有字段（如 `name`、`explicit`），只更新 URL 与默认标记；
/// - 未被表单命中的条目，若带有项目不识别的自定义字段，按用户手写配置原样保留；
/// - 仅由 URL / default 构成的旧托管条目，在表单移除后才丢弃。
fn apply_to_doc(doc: &mut DocumentMut, config: &UvIndexConfig) {
    let main = trim(&config.default_index);
    let extras: Vec<&str> = config
        .extra_indexes
        .iter()
        .filter_map(|url| trim(url))
        .collect();

    let existing: Vec<Table> = doc
        .get("index")
        .and_then(|item| item.as_array_of_tables())
        .map(|array| array.iter().cloned().collect())
        .unwrap_or_default();
    let mut used = vec![false; existing.len()];

    // 主源：命中已有条目则沿用，否则新建。
    let mut main_table: Option<Table> = None;
    if let Some(main_url) = main {
        for (idx, table) in existing.iter().enumerate() {
            let url = index_url(table);
            if url == main_url {
                used[idx] = true;
                let mut table = table.clone();
                table["url"] = Item::from(Value::from(main_url.to_string()));
                table["default"] = Item::from(Value::from(true));
                main_table = Some(table);
                break;
            }
        }
        if main_table.is_none() {
            let mut table = Table::new();
            table["url"] = Item::from(Value::from(main_url.to_string()));
            table["default"] = Item::from(Value::from(true));
            main_table = Some(table);
        }
    }

    // 附加源：同样优先沿用已有条目，保留自定义字段。
    let mut extra_tables: Vec<Table> = Vec::new();
    for extra_url in extras {
        let mut matched: Option<Table> = None;
        for (idx, table) in existing.iter().enumerate() {
            if index_url(table) == extra_url {
                used[idx] = true;
                matched = Some(table.clone());
                break;
            }
        }
        match matched {
            Some(mut table) => {
                table["url"] = Item::from(Value::from(extra_url.to_string()));
                table.remove("default");
                extra_tables.push(table);
            }
            None => {
                let mut table = Table::new();
                table["url"] = Item::from(Value::from(extra_url.to_string()));
                extra_tables.push(table);
            }
        }
    }

    // 未命中的已有条目：手写自定义条目保留，旧托管条目丢弃。
    let mut preserved: Vec<Table> = Vec::new();
    for (idx, table) in existing.into_iter().enumerate() {
        if used[idx] || is_custom_index(&table) {
            preserved.push(table);
        }
    }

    let mut indexes = ArrayOfTables::new();
    if let Some(table) = main_table {
        indexes.push(table);
    }
    for table in extra_tables {
        indexes.push(table);
    }
    for table in preserved {
        indexes.push(table);
    }

    doc.remove("index");
    if !indexes.is_empty() {
        doc.insert("index", Item::ArrayOfTables(indexes));
    }
}

/// 读取条目 URL（已去空白）。
fn index_url(table: &Table) -> &str {
    table
        .get("url")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .unwrap_or_default()
}

/// 条目是否带有项目不识别的自定义字段（除 `url`、`default` 之外的键）。
fn is_custom_index(table: &Table) -> bool {
    table.iter().any(|(key, _)| key != "url" && key != "default")
}

fn validate_urls(config: &UvIndexConfig) -> Result<(), String> {
    if let Some(main) = trim(&config.default_index) {
        ensure_http_url(main)?;
    }
    for url in &config.extra_indexes {
        if let Some(url) = trim(url) {
            ensure_http_url(url)?;
        }
    }
    Ok(())
}

fn ensure_http_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("file://") {
        Ok(())
    } else {
        Err(format!("无效的源地址：{url}（需以 http://、https:// 或 file:// 开头）"))
    }
}

fn trim(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn config_base_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env::var_os("APPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("USERPROFILE")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
            })
    }
    #[cfg(not(windows))]
    {
        env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })
    }
}

fn parse_doc(text: &str) -> Result<DocumentMut, String> {
    text.parse::<DocumentMut>()
        .map_err(|err| format!("解析 uv.toml 失败：{err}"))
}

fn io_error(err: std::io::Error) -> String {
    err.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "dev-infra-uv-config-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("uv.toml")
    }

    #[test]
    fn read_index_table_default_and_extra() {
        let text = "\
# 保留一条注释
[[index]]
url = \"https://pypi.tuna.tsinghua.edu.cn/simple\"
default = true

[[index]]
url = \"https://mirror.example/simple\"
";
        let doc = text.parse::<DocumentMut>().unwrap();
        let config = config_from_doc(&doc);
        assert_eq!(
            config.default_index,
            "https://pypi.tuna.tsinghua.edu.cn/simple"
        );
        assert_eq!(
            config.extra_indexes,
            vec!["https://mirror.example/simple".to_string()]
        );
    }

    #[test]
    fn read_legacy_top_level_index_url_fallback() {
        let text = "\
index-url = \"https://legacy.example/simple\"
extra-index-url = [\"https://extra.example/simple\"]
";
        let doc = text.parse::<DocumentMut>().unwrap();
        let config = config_from_doc(&doc);
        assert_eq!(config.default_index, "https://legacy.example/simple");
        assert_eq!(
            config.extra_indexes,
            vec!["https://extra.example/simple".to_string()]
        );
    }

    #[test]
    fn apply_writes_index_table_default_and_extras() {
        let mut doc = DocumentMut::new();
        let config = UvIndexConfig {
            default_index: "https://pypi.tuna.tsinghua.edu.cn/simple".into(),
            extra_indexes: vec!["https://mirror.example/simple".into()],
        };
        apply_to_doc(&mut doc, &config);

        let serialized = doc.to_string();
        assert!(serialized.contains("[[index]]"));
        assert!(serialized.contains("default = true"));
        assert!(serialized.contains("https://pypi.tuna.tsinghua.edu.cn/simple"));
        assert!(serialized.contains("https://mirror.example/simple"));

        let reparsed = serialized.parse::<DocumentMut>().unwrap();
        let back = config_from_doc(&reparsed);
        assert_eq!(back, config);
    }

    #[test]
    fn apply_empty_config_removes_index_block_and_keeps_other_keys() {
        let text = "\
# 其他工具的配置也要保留
python-install-mirror = \"https://github.com/astral-sh/python-build-standalone\"

[[index]]
url = \"https://old.example/simple\"
default = true
";
        let mut doc = text.parse::<DocumentMut>().unwrap();
        apply_to_doc(&mut doc, &UvIndexConfig::default());

        let serialized = doc.to_string();
        assert!(!serialized.contains("[[index]]"));
        assert!(!serialized.contains("old.example"));
        assert!(serialized.contains("python-install-mirror"));
        assert!(serialized.contains("# 其他工具的配置也要保留"));
    }

    #[test]
    fn preserve_handwritten_custom_index_entry() {
        let text = "\
# 私有源是手写配置，项目不识别也不能丢
[[index]]
name = \"private\"
url = \"https://private.example/simple\"
explicit = true

[[index]]
url = \"https://old.example/simple\"
default = true
";
        let mut doc = text.parse::<DocumentMut>().unwrap();
        let config = UvIndexConfig {
            default_index: "https://pypi.tuna.tsinghua.edu.cn/simple".into(),
            extra_indexes: Vec::new(),
        };
        apply_to_doc(&mut doc, &config);

        let serialized = doc.to_string();
        assert!(serialized.contains("name = \"private\""));
        assert!(serialized.contains("https://private.example/simple"));
        assert!(serialized.contains("explicit = true"));
        assert!(!serialized.contains("old.example"));
    }

    #[test]
    fn matched_entry_keeps_custom_fields() {
        let text = "\
[[index]]
name = \"tuna\"
url = \"https://pypi.tuna.tsinghua.edu.cn/simple\"
default = true
";
        let mut doc = text.parse::<DocumentMut>().unwrap();
        let config = UvIndexConfig {
            default_index: "https://pypi.tuna.tsinghua.edu.cn/simple".into(),
            extra_indexes: Vec::new(),
        };
        apply_to_doc(&mut doc, &config);

        let serialized = doc.to_string();
        assert!(serialized.contains("name = \"tuna\""));
        assert!(serialized.contains("default = true"));
    }

    #[test]
    fn handwritten_legacy_top_level_keys_are_preserved() {
        let text = "\
# 手写遗留配置不动
index-url = \"https://legacy.example/simple\"
extra-index-url = [\"https://extra.example/simple\"]
";
        let mut doc = text.parse::<DocumentMut>().unwrap();
        let config = UvIndexConfig {
            default_index: "https://pypi.tuna.tsinghua.edu.cn/simple".into(),
            extra_indexes: Vec::new(),
        };
        apply_to_doc(&mut doc, &config);

        let serialized = doc.to_string();
        assert!(serialized.contains("https://legacy.example/simple"));
        assert!(serialized.contains("https://extra.example/simple"));
        assert!(serialized.contains("# 手写遗留配置不动"));
    }

    #[test]
    fn save_load_roundtrip_through_temp_file() {
        let path = temp_path("roundtrip");
        let config = UvIndexConfig {
            default_index: "  https://pypi.tuna.tsinghua.edu.cn/simple  ".into(),
            extra_indexes: vec!["https://mirror.example/simple".into()],
        };
        UvConfigService::save_to(&path, &config).expect("save");

        let loaded = UvConfigService::load_from(&path).expect("load");
        assert_eq!(loaded.default_index, "https://pypi.tuna.tsinghua.edu.cn/simple");
        assert_eq!(
            loaded.extra_indexes,
            vec!["https://mirror.example/simple".to_string()]
        );
    }

    #[test]
    fn empty_config_does_not_create_file() {
        let path = temp_path("empty");
        UvConfigService::save_to(&path, &UvIndexConfig::default())
            .expect("save empty");
        assert!(!path.exists(), "空配置不应新建 uv.toml");
    }

    #[test]
    fn save_rejects_non_http_url() {
        let path = temp_path("badurl");
        let bad = UvIndexConfig {
            default_index: "pypi.tuna.tsinghua.edu.cn/simple".into(),
            extra_indexes: Vec::new(),
        };
        let err = UvConfigService::save_to(&path, &bad).expect_err("应拒绝非法地址");
        assert!(err.contains("无效的源地址"));
        assert!(!path.exists());
    }

    #[test]
    fn mirrors_have_unique_names_and_http_urls() {
        let names: Vec<&str> = UV_MIRRORS.iter().map(|m| m.name).collect();
        let mut dedup = names.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(names.len(), dedup.len(), "镜像名称不能重复");
        for mirror in UV_MIRRORS {
            assert!(
                mirror.index_url.starts_with("https://"),
                "{} 缺少 https 前缀",
                mirror.name
            );
            assert!(!mirror.name.is_empty());
        }
        assert!(UV_MIRRORS.iter().any(|m| m.name == "官方 PyPI"));
    }

    #[test]
    fn config_serde_roundtrip() {
        let config = UvIndexConfig {
            default_index: "https://pypi.example/simple".into(),
            extra_indexes: vec!["https://extra.example/simple".into()],
        };
        let json = serde_json::to_string(&config).unwrap();
        let back: UvIndexConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, config);
        let tolerant: UvIndexConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(tolerant, UvIndexConfig::default());
    }
}
