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

    /// 来源仓库的 owner 段，用于同名 skill 的目录区分。
    pub fn owner(&self) -> &str {
        self.source.split('/').next().unwrap_or_default()
    }
}

/// 安装目标目录名：同名 skill 可能来自不同仓库。
///
/// 目录名空闲时直接用目录名；已被同一来源占用时仍是目录名（表示已安装）；
/// 被其他来源或用户手工放的目录占用时退化为 `<目录>-<owner>`，避免覆盖别人的内容。
pub fn install_target(item: &SkillSearchItem, installed: &[InstalledSkill]) -> String {
    let base = item.folder_name();
    let occupant = installed
        .iter()
        .find(|skill| skill.folder.eq_ignore_ascii_case(base));
    match occupant {
        Some(skill)
            if skill
                .source
                .as_deref()
                .is_some_and(|source| source.eq_ignore_ascii_case(&item.source)) =>
        {
            base.to_string()
        }
        Some(_) => format!("{base}-{}", item.owner()),
        None => base.to_string(),
    }
}

/// 把安装量换算成紧凑单位：`999` / `1.2K` / `12K` / `1.5M`。
///
/// 换算、进位与单位由 `human_format` 负责，这里只决定两件事：
/// 后缀用大写的 `K` / `M`，以及保留几位小数——单位内数值小于 10 时留一位（`1.2K`），
/// 否则取整（`12K`），避免出现 `12.3K` 这种过长的数字。
pub fn format_installs(installs: u64) -> String {
    // 只有「1.x 千 / 1.x 兆」这种有零头的小数才显示 1 位，其余取整，列宽才不跳。
    let has_fraction = ((1_000..10_000).contains(&installs) && installs % 1_000 != 0)
        || ((1_000_000..10_000_000).contains(&installs) && installs % 1_000_000 != 0);
    let decimals = if has_fraction { 1 } else { 0 };

    let mut scales = human_format::Scales::new();
    scales.with_suffixes(vec!["", "K", "M", "G"]);

    let mut formatter = human_format::Formatter::new();
    formatter
        .with_scales(scales)
        .with_separator("")
        .with_decimals(decimals);
    formatter.format(installs as f64)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_target_disambiguates_same_folder_from_other_source() {
        let anthropic = SkillSearchItem {
            id: "anthropics/skills/pdf".into(),
            source: "anthropics/skills".into(),
            skill_id: "pdf".into(),
            name: "pdf".into(),
            installs: 1,
        };
        let openai = SkillSearchItem {
            id: "openai/skills/pdf".into(),
            source: "openai/skills".into(),
            skill_id: "pdf".into(),
            name: "pdf".into(),
            installs: 1,
        };
        let installed = |folder: &str, source: Option<&str>| InstalledSkill {
            folder: folder.to_string(),
            name: folder.to_string(),
            description: String::new(),
            path: PathBuf::new(),
            source: source.map(str::to_string),
            installed_at: None,
        };

        // 目录空闲：直接用目录名。
        assert_eq!(install_target(&anthropic, &[]), "pdf");
        // 同一来源已装：仍是目录名，调用方据此判定「已安装」。
        assert_eq!(install_target(&anthropic, &[installed("pdf", Some("anthropics/skills"))]), "pdf");
        // 别的来源先占了目录：退化为「目录-owner」，两个都装得下。
        assert_eq!(install_target(&openai, &[installed("pdf", Some("anthropics/skills"))]), "pdf-openai");
        // 用户手工放的目录（没有来源信息）同样不覆盖。
        assert_eq!(install_target(&openai, &[installed("pdf", None)]), "pdf-openai");
    }

    #[test]
    fn installs_use_compact_units() {
        assert_eq!(format_installs(0), "0");
        assert_eq!(format_installs(999), "999");
        assert_eq!(format_installs(1_000), "1K");
        assert_eq!(format_installs(1_200), "1.2K");
        assert_eq!(format_installs(12_345), "12K");
        assert_eq!(format_installs(1_000_000), "1M");
        assert_eq!(format_installs(1_500_000), "1.5M");
        assert_eq!(format_installs(12_000_000), "12M");
    }
}
