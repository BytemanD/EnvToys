//! Agent Skill 模块的数据模型：skills.sh 搜索结果、本机已安装条目与合并后的表格行。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// skills.sh `/api/search` 返回的单条结果。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SkillSearchItem {
    /// 形如 `owner/repo/skill-id`。
    #[serde(default)]
    pub id: String,
    /// 来源 GitHub 仓库 `owner/repo`。
    #[serde(default)]
    pub source: String,
    /// 仓库内的 skill 目录名。
    #[serde(default, rename = "skillId")]
    pub skill_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub installs: u64,
}

impl SkillSearchItem {
    /// 安装到全局目录时使用的文件夹名，优先取仓库内 skill 目录名。
    pub fn folder_name(&self) -> &str {
        if !self.skill_id.is_empty() {
            &self.skill_id
        } else {
            &self.name
        }
    }
}

/// skills.sh `/api/search` 响应。
#[derive(Debug, Deserialize)]
pub struct SkillSearchResponse {
    #[serde(default)]
    pub skills: Vec<SkillSearchItem>,
}

/// 扫描 `%USERPROFILE%\.agents\skills` 得到的本机 skill。
#[derive(Debug, Clone)]
pub struct InstalledSkill {
    /// 文件夹名（与 `<skills>/<folder>/SKILL.md` 对应）。
    pub folder: String,
    /// frontmatter 中的 `name`，缺失时回退文件夹名。
    pub name: String,
    /// frontmatter 中的 `description`。
    pub description: String,
    /// 本地目录绝对路径。
    pub path: PathBuf,
    /// 来自 `.skill-lock.json` 的来源仓库（若有）。
    pub source: Option<String>,
    /// 来自 `.skill-lock.json` 的安装时间（若有）。
    pub installed_at: Option<String>,
}

/// 解析 SKILL.md 的 YAML frontmatter，取 `name` 与 `description`。
/// 仅覆盖 install/list 所需的单行引号值与 `>` / `|` 块标量，不引入 YAML 依赖。
pub fn parse_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut block: Vec<String> = Vec::new();
    let mut block_folded = false;
    let mut in_block = false;

    for raw in lines {
        let line = raw.trim_end();
        if line.trim() == "---" {
            break;
        }
        if in_block && (line.starts_with(' ') || line.starts_with('\t')) {
            block.push(line.trim().to_string());
            continue;
        }
        flush_block(&mut block, block_folded, &mut description);
        in_block = false;
        block_folded = false;

        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "name" => name = Some(unquote(value)),
            "description" => {
                if matches!(value, ">" | ">-" | "|" | "|-") {
                    in_block = true;
                    block_folded = value.starts_with('>');
                } else {
                    description = Some(unquote(value));
                }
            }
            _ => {}
        }
    }
    flush_block(&mut block, block_folded, &mut description);

    (
        name.filter(|s| !s.is_empty()),
        description.filter(|s| !s.is_empty()),
    )
}

fn flush_block(block: &mut Vec<String>, folded: bool, description: &mut Option<String>) {
    if !block.is_empty() {
        let joined = if folded {
            block.join(" ").trim().to_string()
        } else {
            block.join("\n").trim_end().to_string()
        };
        if !joined.is_empty() {
            *description = Some(joined);
        }
        block.clear();
    }
}

fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

/// 校验单个目录名：不能为空、不能含路径分隔符、不能是 `.` 或 `..`。
pub fn safe_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.contains(['\\', '/', ':', '\0'])
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}
