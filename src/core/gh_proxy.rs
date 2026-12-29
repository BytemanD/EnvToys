//! GitHub Releases 加速镜像候选生成。
//!
//! Adoptium 等目录源返回的 zip 下载链接指向 `github.com/.../releases/download/...`。
//! 开启加速时优先走镜像前缀，镜像失败再回退原址；关闭加速或非 GitHub 地址则直连。
//! 镜像可用性会随时间变化，因此这里保留多个候选而不是绑死单一域名。

/// 加速镜像前缀（拼接在完整 `https://github.com/...` 地址前）。
/// 顺序即优先级：实测 `cdn` 通常最快，`v4` 时快时慢，其余镜像与原地址依次兜底。
pub const GH_PROXIES: &[&str] = &[
    "https://cdn.gh-proxy.com/",
    "https://v4.gh-proxy.com/",
    "https://gh-proxy.com/",
];

/// 生成按优先级排列的下载候选地址；最后一个始终是原始地址作为兜底。
pub fn download_candidates(url: &str, enabled: bool) -> Vec<String> {
    if !enabled || !is_github_release_url(url) {
        return vec![url.to_string()];
    }
    let mut candidates: Vec<String> = GH_PROXIES
        .iter()
        .map(|prefix| format!("{prefix}{url}"))
        .collect();
    candidates.push(url.to_string());
    candidates
}

/// 只对 GitHub Release 下载链接做加速，避免把普通 API / 任意网页送到第三方镜像。
pub fn is_github_release_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://github.com/") && lower.contains("/releases/download/")
}

/// 生成 GitHub API / raw 文件请求的候选地址；最后一个始终是原始地址兜底。
/// 供在线 Skill 目录与文件内容拉取复用，与 Release 下载共用同一组镜像与开关。
pub fn api_candidates(url: &str, enabled: bool) -> Vec<String> {
    if !enabled || !is_github_api_or_raw_url(url) {
        return vec![url.to_string()];
    }
    let mut candidates: Vec<String> = GH_PROXIES
        .iter()
        .map(|prefix| format!("{prefix}{url}"))
        .collect();
    candidates.push(url.to_string());
    candidates
}

/// 仅对 GitHub API 与 raw 内容域名启用加速，其余地址直连。
pub fn is_github_api_or_raw_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://api.github.com/")
        || lower.starts_with("https://raw.githubusercontent.com/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/adoptium/temurin21-binaries/releases/download/jdk-21.0.13.1%2B2/OpenJDK21U-jdk_x64_windows_hotspot_21.0.13.1_2.zip";

    #[test]
    fn enabled_puts_proxies_first_and_keeps_original_fallback() {
        let candidates = download_candidates(URL, true);
        assert_eq!(candidates.len(), GH_PROXIES.len() + 1);
        assert!(candidates[0].starts_with("https://cdn.gh-proxy.com/https://github.com/"));
        assert_eq!(candidates.last().map(String::as_str), Some(URL));
    }

    #[test]
    fn disabled_or_non_github_url_uses_original_only() {
        assert_eq!(download_candidates(URL, false), vec![URL]);
        let other = "https://api.adoptium.net/v3/assets/latest/21/hotspot";
        assert_eq!(download_candidates(other, true), vec![other]);
        assert!(!is_github_release_url("https://github.com/adoptium/temurin21-binaries"));
    }

    #[test]
    fn api_candidates_only_rewrite_github_api_and_raw() {
        let api = "https://api.github.com/repos/vercel-labs/skills/git/trees/main?recursive=1";
        let raw = "https://raw.githubusercontent.com/vercel-labs/skills/main/skills/find-skills/SKILL.md";
        assert_eq!(api_candidates(api, true).len(), GH_PROXIES.len() + 1);
        assert_eq!(api_candidates(raw, true).last().map(String::as_str), Some(raw));
        assert_eq!(api_candidates(api, false), vec![api.to_string()]);
        assert_eq!(
            api_candidates("https://skills.sh/api/search?q=rust", true),
            vec!["https://skills.sh/api/search?q=rust".to_string()]
        );
    }
}
