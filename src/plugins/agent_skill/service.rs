//! Agent Skill 安装服务：扫描全局 `.agents/skills`、从 GitHub 拉取目录并原子安装。
//!
//! 只写文件，不执行任何脚本或包管理器命令；全部校验在写入目标目录前完成。

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::{archive, download, gh_proxy, service_config::ServiceConfig};
use crate::plugins::agent_skill::feed::{self, GitHubTreeEntry};
use crate::plugins::agent_skill::lock;
use crate::plugins::agent_skill::models::{InstalledSkill, SkillSearchItem, parse_frontmatter, safe_folder_name};

/// 单个 skill 的文件数与总大小上限，防止误装超大或异常仓库目录。
const MAX_FILES: usize = 200;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub struct AgentSkillService;

impl AgentSkillService {
    /// 全局 skill 根目录：`%USERPROFILE%\.agents\skills`。
    pub fn skills_root() -> Result<PathBuf, String> {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .ok_or_else(|| "无法确定用户主目录".to_string())?;
        Ok(PathBuf::from(home).join(".agents").join("skills"))
    }

    /// 直接扫描全局目录列出已安装 skill（含 `npx skills` 或其他工具安装的）。
    pub fn list_installed(&self) -> Result<Vec<InstalledSkill>, String> {
        let root = Self::skills_root()?;
        if !root.exists() {
            return Ok(Vec::new());
        }
        let lock_root = lock::read();
        let mut items = Vec::new();
        let entries = fs::read_dir(&root)
            .map_err(|err| format!("读取 skill 目录失败：{err}"))?;
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let path = entry.path();
            let md_path = path.join("SKILL.md");
            if !md_path.is_file() {
                continue;
            }
            let folder = entry.file_name().to_string_lossy().to_string();
            let text = fs::read_to_string(&md_path).unwrap_or_default();
            let (name, description) = parse_frontmatter(&text);
            let name = name.unwrap_or_else(|| folder.clone());
            let description = description.unwrap_or_default();
            let locked = lock::find_by_folder(&lock_root, &folder)
                .or_else(|| {
                    lock_root
                        .get("skills")
                        .and_then(|s| s.get(&name))
                        .map(|v| (&name, v))
                });
            let source = locked
                .and_then(|(_, v)| v.get("source"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let installed_at = locked
                .and_then(|(_, v)| v.get("installedAt"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            items.push(InstalledSkill {
                folder,
                name,
                description,
                path,
                source,
                installed_at,
            });
        }
        items.sort_by(|a, b| a.folder.to_lowercase().cmp(&b.folder.to_lowercase()));
        Ok(items)
    }

    /// 从 GitHub 下载指定 skill 目录，校验后原子安装，并补写 `.skill-lock.json`。
    pub fn install(&self, item: &SkillSearchItem) -> Result<InstalledSkill, String> {
        let source = validate_source(&item.source)?;
        let folder = item.folder_name();
        if !safe_folder_name(folder) {
            return Err(format!("非法的 skill 目录名：{folder}"));
        }
        let root = Self::skills_root()?;
        fs::create_dir_all(&root).map_err(|err| format!("创建 skill 根目录失败：{err}"))?;
        let target = root.join(folder);
        if target.exists() {
            return Err(format!("本地已存在 {folder}，为避免覆盖改动已禁止重复安装"));
        }

        let tree = feed::fetch_tree(source)?;
        let skill_md = locate_skill_md(&tree.tree, folder)
            .ok_or_else(|| format!("仓库 {source} 中未找到 {folder}/SKILL.md"))?;
        let folder_path = parent_path(&skill_md.path)
            .ok_or_else(|| "无法确定 skill 目录路径".to_string())?;
        let prefix = format!("{folder_path}/");
        let files: Vec<&GitHubTreeEntry> = tree
            .tree
            .iter()
            .filter(|entry| {
                entry.kind == "blob" && entry.path.starts_with(&prefix)
            })
            .collect();

        if files.is_empty() {
            return Err("skill 目录为空".into());
        }
        if files.len() > MAX_FILES {
            return Err(format!("文件数超过上限（{} > {MAX_FILES}）", files.len()));
        }
        let total_size: u64 = files.iter().map(|e| e.size.unwrap_or(0)).sum();
        if total_size > MAX_TOTAL_BYTES {
            return Err(format!(
                "文件总大小超过上限（{} > {MAX_TOTAL_BYTES} 字节）",
                total_size
            ));
        }
        // 拒绝符号链接与子模块条目，防止路径穿越到目标目录之外。
        for entry in &files {
            if entry.is_symlink() {
                return Err(format!("拒绝安装包含符号链接的 skill：{}", entry.path));
            }
            let rel = entry.path.strip_prefix(&prefix).unwrap_or_default();
            archive::sanitize_entry(rel)?;
        }
        if tree.tree.iter().any(|e| {
            e.kind == "commit" && e.path.starts_with(&prefix)
        }) {
            return Err("拒绝安装包含子模块的 skill".into());
        }

        // `skillFolderHash` 即 GitHub 该文件夹的 tree SHA；与 npx skills 的口径一致。
        let skill_folder_hash = tree
            .tree
            .iter()
            .find(|e| e.kind == "tree" && e.path == folder_path)
            .map(|e| e.sha.clone())
            .unwrap_or_else(|| {
                feed::fetch_folder_tree_sha(source, &tree.sha, &folder_path).unwrap_or_default()
            });

        let staging = root.join(format!(
            ".staging-{folder}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let cleanup = StagingCleanup::new(staging.clone());
        let proxy = ServiceConfig::load().gh_proxy_enabled;
        let policy = download::DownloadPolicy::timeouts(
            Duration::from_secs(10),
            Duration::from_secs(30),
        );
        let mut downloaded = 0_u64;
        for entry in &files {
            let rel = archive::sanitize_entry(entry.path.strip_prefix(&prefix).unwrap_or_default())?;
            let dest = staging.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("创建临时目录失败：{err}"))?;
            }
            let url = feed::raw_url(source, &tree.sha, &entry.path);
            let candidates = gh_proxy::api_candidates(&url, proxy);
            let outcome = download::download_to_file(&candidates, &dest, &policy)?;
            downloaded = downloaded.saturating_add(outcome.size);
            if downloaded > MAX_TOTAL_BYTES {
                return Err(format!("下载内容超过上限（{MAX_TOTAL_BYTES} 字节）"));
            }
        }

        let skill_text = fs::read_to_string(staging.join("SKILL.md"))
            .map_err(|err| format!("读取 SKILL.md 失败：{err}"))?;
        let (name, description) = parse_frontmatter(&skill_text);
        let name = name.ok_or_else(|| "SKILL.md 缺少必需的 name frontmatter".to_string())?;

        // 原子替换：Windows 下目标已存在时 rename 会失败，天然避免覆盖。
        fs::rename(&staging, &target)
            .map_err(|err| format!("安装到 {folder} 失败：{err}"))?;
        cleanup.disarm();

        if let Err(err) = lock::upsert(
            &name,
            source,
            &skill_md.path,
            &tree.sha,
            &skill_folder_hash,
        ) {
            tracing::warn!(folder, error = %err, "agent_skill: 写入 .skill-lock.json 失败");
        }

        Ok(InstalledSkill {
            folder: folder.to_string(),
            name,
            description: description.unwrap_or_default(),
            path: target,
            source: Some(source.to_string()),
            installed_at: None,
        })
    }

    /// 删除已安装 skill 目录与锁文件中对应条目；仅限全局 skills 根目录下的直接子目录。
    pub fn uninstall(&self, folder: &str) -> Result<String, String> {
        if !safe_folder_name(folder) {
            return Err(format!("非法的 skill 目录名：{folder}"));
        }
        let root = Self::skills_root()?;
        let target = root.join(folder);
        if !target.is_dir() {
            return Err(format!("本地未找到 skill：{folder}"));
        }
        let canonical_root = fs::canonicalize(&root)
            .map_err(|err| format!("解析 skill 根目录失败：{err}"))?;
        let canonical_target = fs::canonicalize(&target)
            .map_err(|err| format!("解析 skill 目录失败：{err}"))?;
        if canonical_target.parent() != Some(canonical_root.as_path()) {
            return Err("拒绝删除非 skills 根目录下的目录".into());
        }

        let text = fs::read_to_string(target.join("SKILL.md")).unwrap_or_default();
        let (name, _) = parse_frontmatter(&text);
        let display = name.unwrap_or_else(|| folder.to_string());

        archive::remove_dir_tree(&target)
            .map_err(|err| format!("删除 skill 目录失败：{err}"))?;
        if let Err(err) = lock::remove(folder, &display) {
            tracing::warn!(folder, error = %err, "agent_skill: 清理 .skill-lock.json 失败");
        }
        Ok(display)
    }
}

/// 安装中途失败时清理临时目录。
struct StagingCleanup {
    path: PathBuf,
    disarmed: bool,
}

impl StagingCleanup {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            disarmed: false,
        }
    }

    fn disarm(mut self) {
        self.disarmed = true;
    }
}

impl Drop for StagingCleanup {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = archive::remove_dir_tree(&self.path);
        }
    }
}

fn validate_source(source: &str) -> Result<&str, String> {
    let parts: Vec<&str> = source.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || part.len() > 80
                || !part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    {
        return Err(format!("非法的 GitHub 仓库来源：{source}"));
    }
    Ok(source)
}

fn parent_path(path: &str) -> Option<String> {
    let (parent, _) = path.rsplit_once('/')?;
    (!parent.is_empty()).then(|| parent.to_string())
}

fn locate_skill_md<'a>(entries: &'a [GitHubTreeEntry], folder: &str) -> Option<&'a GitHubTreeEntry> {
    entries.iter().find(|entry| {
        if entry.kind != "blob" || !entry.path.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case("SKILL.md")) {
            return false;
        }
        parent_path(&entry.path)
            .and_then(|p| p.rsplit('/').next().map(str::to_string))
            .is_some_and(|name| name.eq_ignore_ascii_case(folder))
    })
}
