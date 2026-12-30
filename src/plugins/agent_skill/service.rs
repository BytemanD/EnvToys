//! Agent Skill 安装服务：扫描全局 `.agents/skills`、从 GitHub 拉取目录并原子安装。
//!
//! 只写文件，不执行任何脚本或包管理器命令；全部校验在写入目标目录前完成。
//!
//! 落盘分两段，兼顾「跨盘」与「原子可见」：
//! 1. 网络下载与校验在应用缓存盘（`<存储目录>/cache/agent-skill`）完成，失败只污染缓存；
//! 2. 校验通过后复制到目标盘的同盘中转目录 `.envtoys-staging`，再 `rename` 到最终目录。
//!
//! 同盘 `rename` 是原子的，因此列表里出现的目录一定是完整的；卸载同样先 `rename`
//! 进 `.envtoys-trash` 再删除，避免出现「删到一半」的可读目录。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::{archive, download, gh_proxy, service_config::ServiceConfig};
use crate::plugins::agent_skill::feed::{self, GitHubTreeEntry};
use crate::plugins::agent_skill::lock;
use crate::plugins::agent_skill::models::{
    InstalledSkill, SkillSearchItem, install_target, parse_frontmatter, safe_folder_name,
};

/// 单个 skill 的文件数与总大小上限，防止误装超大或异常仓库目录。
const MAX_FILES: usize = 200;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

/// 目标盘上的同盘中转目录；以 `.` 开头，列表扫描会跳过。
const STAGING_DIR: &str = ".envtoys-staging";
/// 卸载时的同盘回收目录，删除失败也不影响列表。
const TRASH_DIR: &str = ".envtoys-trash";
/// 中转 / 回收目录的残留清理阈值：超过该时长的目录视为异常退出的遗留。
const STALE_AGE: Duration = Duration::from_secs(3600);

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
            let folder = entry.file_name().to_string_lossy().to_string();
            // `.` 开头的目录是中转 / 回收区，永远不当作已安装。
            if folder.starts_with('.') {
                continue;
            }
            let md_path = path.join("SKILL.md");
            if !md_path.is_file() {
                continue;
            }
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
        let root = Self::skills_root()?;
        fs::create_dir_all(&root).map_err(|err| format!("创建 skill 根目录失败：{err}"))?;
        // 同名 skill 可能来自不同仓库：目录被别的来源占用时换一个带 owner 的目录名。
        let installed = self.list_installed().unwrap_or_default();
        let folder = install_target(item, &installed);
        if !safe_folder_name(&folder) {
            return Err(format!("非法的 skill 目录名：{folder}"));
        }
        let target = root.join(&folder);
        if target.exists() {
            return Err(format!("本地已存在 {folder}，为避免覆盖改动已禁止重复安装"));
        }

        let tree = feed::fetch_tree(source)?;
        let (skill_md, folder_path) = locate_skill(&tree.tree, item.folder_name())?;
        // 仓库本身就是一个 skill 时 SKILL.md 在根，前缀为空，整仓文件都算这个 skill 的内容。
        let prefix = if folder_path.is_empty() {
            String::new()
        } else {
            format!("{folder_path}/")
        };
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
        // 整仓即一个 skill（SKILL.md 在根）时没有对应文件夹，退化为 commit 本身。
        let skill_folder_hash = if folder_path.is_empty() {
            tree.sha.clone()
        } else {
            tree.tree
                .iter()
                .find(|e| e.kind == "tree" && e.path == folder_path)
                .map(|e| e.sha.clone())
                .unwrap_or_else(|| {
                    feed::fetch_folder_tree_sha(source, &tree.sha, &folder_path).unwrap_or_default()
                })
        };

        // 第一段：在应用缓存盘下载并校验，失败只留下可清理的缓存目录。
        let stamp = nanos();
        let work = ServiceConfig::load()
            .cache_dir_path()
            .join("agent-skill")
            .join(format!("{folder}-{stamp}"));
        let work_cleanup = StagingCleanup::new(work.clone());
        fs::create_dir_all(&work).map_err(|err| format!("创建缓存目录失败：{err}"))?;

        let proxy = ServiceConfig::load().gh_proxy_enabled;
        let policy = download::DownloadPolicy::timeouts(
            Duration::from_secs(10),
            Duration::from_secs(30),
        );
        let mut downloaded = 0_u64;
        for entry in &files {
            let rel = archive::sanitize_entry(entry.path.strip_prefix(&prefix).unwrap_or_default())?;
            let dest = work.join(rel);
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

        let skill_text = fs::read_to_string(work.join("SKILL.md"))
            .map_err(|err| format!("读取 SKILL.md 失败：{err}"))?;
        let (name, description) = parse_frontmatter(&skill_text);
        let name = name.ok_or_else(|| "SKILL.md 缺少必需的 name frontmatter".to_string())?;

        // 第二段：复制到目标盘的同盘中转目录，再原子 rename——跨盘只复制一次，
        // 且发生在内容已确认合法之后。
        let staging = root.join(STAGING_DIR).join(format!("{folder}-{stamp}"));
        let staging_cleanup = StagingCleanup::new(staging.clone());
        if let Some(parent) = staging.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("创建中转目录失败：{err}"))?;
        }
        archive::copy_dir_tree(&work, &staging)
            .map_err(|err| format!("写入中转目录失败：{err}"))?;
        commit_staging(&staging, &target)
            .map_err(|err| format!("安装到 {folder} 失败：{err}"))?;
        staging_cleanup.disarm();
        work_cleanup.disarm();
        let _ = archive::remove_dir_tree(&work);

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
            folder: folder.clone(),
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

        // 先同盘 rename 进回收目录：列表立刻看不到它，删除失败也只是留垃圾。
        let trash = root.join(TRASH_DIR).join(format!("{folder}-{}", nanos()));
        if let Some(parent) = trash.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("创建回收目录失败：{err}"))?;
        }
        match fs::rename(&target, &trash) {
            Ok(()) => {
                let _ = archive::remove_dir_tree(&trash);
            }
            // 跨盘或目录被占用时退回就地删除，至少不留下“半删”的可见目录。
            Err(_) => {
                archive::remove_dir_tree(&target)
                    .map_err(|err| format!("删除 skill 目录失败：{err}"))?;
            }
        }
        if let Err(err) = lock::remove(folder, &display) {
            tracing::warn!(folder, error = %err, "agent_skill: 清理 .skill-lock.json 失败");
        }
        Ok(display)
    }

    /// 清理异常退出遗留的中转 / 回收目录（超过 [`STALE_AGE`] 才动，避免碰到正在进行的安装）。
    pub fn cleanup_stale(&self) {
        let mut roots = Vec::new();
        if let Ok(root) = Self::skills_root() {
            roots.push(root.join(STAGING_DIR));
            roots.push(root.join(TRASH_DIR));
        }
        roots.push(ServiceConfig::load().cache_dir_path().join("agent-skill"));
        for dir in roots {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let stale = entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
                    .is_some_and(|age| age > STALE_AGE);
                if stale {
                    let _ = archive::remove_dir_tree(&entry.path());
                }
            }
        }
    }
}

/// 纳秒时间戳：中转与回收目录的唯一后缀。
fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 把中转目录落到最终目录：同盘走原子 `rename`，跨盘（EXDEV）退化为复制后删除中转。
fn commit_staging(staging: &Path, target: &Path) -> std::io::Result<()> {
    match fs::rename(staging, target) {
        Ok(()) => Ok(()),
        // Windows ERROR_NOT_SAME_DEVICE = 17，与 POSIX EXDEV 同值。
        Err(err) if err.raw_os_error() == Some(17) => {
            archive::copy_dir_tree(staging, target)?;
            let _ = archive::remove_dir_tree(staging);
            Ok(())
        }
        Err(err) => Err(err),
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

/// 在仓库 Git 树里定位要安装的 SKILL.md，返回条目与所在目录（根目录时为空串）。
///
/// 优先按 skills.sh 给出的目录名匹配；仓库本身就是 skill（SKILL.md 在根）、或目录名与
/// skillId 不一致（改名、fork）时，退化为根目录的 SKILL.md，再退化为仓库里唯一的那个。
fn locate_skill<'a>(
    entries: &'a [GitHubTreeEntry],
    folder: &str,
) -> Result<(&'a GitHubTreeEntry, String), String> {
    let is_skill_md = |entry: &&GitHubTreeEntry| {
        entry.kind == "blob"
            && entry
                .path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
    };
    let candidates: Vec<&GitHubTreeEntry> = entries.iter().filter(is_skill_md).collect();
    if candidates.is_empty() {
        return Err("该仓库里没有 SKILL.md，可能不是 Agent Skill 仓库".into());
    }

    let by_folder = candidates.iter().copied().find(|entry| {
        parent_path(&entry.path)
            .and_then(|path| path.rsplit('/').next().map(str::to_string))
            .is_some_and(|name| name.eq_ignore_ascii_case(folder))
    });
    let entry = by_folder
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .find(|entry| entry.path.eq_ignore_ascii_case("SKILL.md"))
        })
        .or_else(|| (candidates.len() == 1).then(|| candidates[0]))
        .ok_or_else(|| {
            format!(
                "仓库里有 {} 个 SKILL.md，没有与 {folder} 对应的那个",
                candidates.len()
            )
        })?;
    Ok((entry, parent_path(&entry.path).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(paths: &[(&str, &str)]) -> Vec<GitHubTreeEntry> {
        paths
            .iter()
            .map(|(path, kind)| GitHubTreeEntry {
                path: path.to_string(),
                kind: kind.to_string(),
                sha: String::new(),
                size: None,
                mode: None,
            })
            .collect()
    }

    #[test]
    fn locate_skill_matches_folder_by_dir_name() {
        let entries = tree(&[
            ("README.md", "blob"),
            ("skills/pdf/SKILL.md", "blob"),
            ("skills/pdf/ref/a.pdf", "blob"),
            ("skills/rust-best-practices/SKILL.md", "blob"),
        ]);
        let (entry, folder) = locate_skill(&entries, "PDF").unwrap();
        assert_eq!(entry.path, "skills/pdf/SKILL.md");
        assert_eq!(folder, "skills/pdf");
    }

    #[test]
    fn locate_skill_falls_back_to_repo_root_skill_md() {
        // 仓库本身就是一个 skill：SKILL.md 在根，目录名与仓库名一致但没有同名子目录。
        let entries = tree(&[
            ("SKILL.md", "blob"),
            ("references/guide.md", "blob"),
            ("scripts/run.py", "blob"),
        ]);
        let (entry, folder) = locate_skill(&entries, "huashu-design").unwrap();
        assert_eq!(entry.path, "SKILL.md");
        // 根目录返回空串，调用方据此把整仓当作这个 skill 的内容。
        assert!(folder.is_empty());
    }

    #[test]
    fn locate_skill_reports_ambiguous_repo() {
        let entries = tree(&[
            ("a/SKILL.md", "blob"),
            ("b/SKILL.md", "blob"),
        ]);
        let err = locate_skill(&entries, "c").unwrap_err();
        assert!(err.contains("没有与 c 对应"));
    }
}
