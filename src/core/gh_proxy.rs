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
}
