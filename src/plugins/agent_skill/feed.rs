//! 在线 Skill 目录与 GitHub 内容拉取：skills.sh 搜索 + GitHub Trees / raw 文件。
//!
//! 全部在后台线程调用；`api.github.com` 与 `raw.githubusercontent.com` 复用
//! `gh_proxy::api_candidates` 的加速镜像与开关，最后一个候选始终是原址兜底。

use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::core::{catalog_cache, gh_proxy, service_config::ServiceConfig};
use crate::plugins::agent_skill::models::SkillSearchItem;

/// 搜索结果缓存有效期。
pub const SEARCH_TTL: Duration = catalog_cache::CATALOG_TTL;
const SEARCH_LIMIT: u32 = 50;

fn http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(25))
            .timeout_write(Duration::from_secs(25))
            .build()
    })
}

fn proxy_enabled() -> bool {
    ServiceConfig::load().gh_proxy_enabled
}

fn get_text(url: &str) -> Result<String, String> {
    let mut errors = Vec::new();
    for candidate in gh_proxy::api_candidates(url, proxy_enabled()) {
        match http_agent().get(&candidate).call() {
            Ok(response) => match response.into_string() {
                Ok(text) => return Ok(text),
                Err(err) => errors.push(format!("{candidate}: 读取响应失败 {err}")),
            },
            Err(err) => errors.push(format!("{candidate}: {err}")),
        }
    }
    Err(errors.join("；"))
}

fn get_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T, String> {
    let text = get_text(url)?;
    serde_json::from_str(&text).map_err(|err| format!("解析响应失败：{err}"))
}

/// 搜索缓存键：查询词哈希（归一化大小写与空白），保证只含安全字符。
fn cache_key(query: &str) -> String {
    let normalized = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    format!("skill-search-{}", &hex::encode(digest)[..24])
}

/// 获取在线搜索结果：TTL 内复用 `<存储目录>/cache`，失败回退过期缓存。
pub fn search_catalog(query: &str, force: bool) -> Result<Vec<SkillSearchItem>, String> {
    let key = cache_key(query);
    catalog_cache::load_or_fetch(&key, SEARCH_TTL, force, || fetch_search_remote(query))
}

fn fetch_search_remote(query: &str) -> Result<Vec<SkillSearchItem>, String> {
    let url = format!(
        "https://skills.sh/api/search?q={}&limit={SEARCH_LIMIT}",
        percent_encode(query.trim())
    );
    let response: super::models::SkillSearchResponse = get_json(&url)?;
    let skills = response
        .skills
        .into_iter()
        .filter(|item| {
            !item.skill_id.is_empty()
                && item.source.contains('/')
                && super::models::safe_folder_name(item.folder_name())
        })
        .collect();
    Ok(skills)
}

/// GitHub Trees API 返回结构。
#[derive(Debug, Deserialize)]
pub struct GitHubTreeResponse {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub tree: Vec<GitHubTreeEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GitHubTreeEntry {
    #[serde(default)]
    pub path: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub mode: Option<String>,
}

impl GitHubTreeEntry {
    pub fn is_symlink(&self) -> bool {
        self.mode.as_deref() == Some("120000")
    }
}

/// 拉取仓库的完整 Git 树（用于定位 skill 目录与文件列表）。
pub fn fetch_tree(source: &str) -> Result<GitHubTreeResponse, String> {
    let url = format!("https://api.github.com/repos/{source}/git/trees/HEAD?recursive=1");
    let response: GitHubTreeResponse = get_json(&url)?;
    if response.sha.is_empty() {
        return Err("GitHub 未返回 commit SHA".into());
    }
    Ok(response)
}

/// 沿 Git 树逐层定位文件夹的 tree SHA；`truncated` 时仍能准确取得 `skillFolderHash`。
pub fn fetch_folder_tree_sha(
    source: &str,
    commit: &str,
    folder_path: &str,
) -> Result<String, String> {
    let mut tree_sha = commit.to_string();
    for segment in folder_path.split('/').filter(|s| !s.is_empty()) {
        let url = format!("https://api.github.com/repos/{source}/git/trees/{tree_sha}");
        let response: GitHubTreeResponse = get_json(&url)?;
        let entry = response
            .tree
            .into_iter()
            .find(|entry| entry.path == segment && entry.kind == "tree")
            .ok_or_else(|| format!("GitHub 树中未找到目录 {segment}"))?;
        tree_sha = entry.sha;
    }
    Ok(tree_sha)
}

/// 生成 `raw.githubusercontent.com` 文件地址（逐段转义路径）。
pub fn raw_url(source: &str, commit: &str, path: &str) -> String {
    let encoded = path
        .split('/')
        .map(percent_encode)
        .collect::<Vec<_>>()
        .join("/");
    format!("https://raw.githubusercontent.com/{source}/{commit}/{encoded}")
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_is_safe_and_query_sensitive() {
        let a = cache_key("Rust  Best");
        let b = cache_key("rust best");
        assert_eq!(a, b);
        assert_ne!(a, cache_key("python"));
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }

    #[test]
    fn percent_encode_escapes_spaces_and_unicode() {
        // 按路径段调用，`/` 由调用方拼接，不参与转义。
        assert_eq!(percent_encode("a b中"), "a%20b%E4%B8%AD");
    }
}
