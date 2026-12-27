//! Package operations backed by the selected package manager (`pip` or `uv pip`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::core::command::{CommandOutput, run_command_with_timeout};
use crate::plugins::pip::models::{
    OutdatedPackage, PackageDetails, PackageRow, PipPackage, PyPiPackageInfo,
};

#[derive(Debug, Clone, Default)]
pub struct PipPackageService;

/// 单次 `python -c` 自省得到的解释器元数据。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnvInspect {
    pub implementation: String,
    pub python_version: String,
    pub architecture: String,
    pub pointer_bits: String,
    pub prefix: String,
    pub base_prefix: String,
    pub executable: String,
}

impl EnvInspect {
    /// `sys.prefix` 与 `sys.base_prefix` 不同即说明位于虚拟环境中。
    pub fn is_virtual_env(&self) -> bool {
        !paths_equal(&self.prefix, &self.base_prefix)
    }
}

/// 批量自省脚本：一次 `python -c` 取齐实现 / 版本 / 架构 / 位数 / 前缀。
const INSPECT_SCRIPT: &str = "\
import sys, platform, struct
print(\"impl=\" + sys.implementation.name)
print(\"version=\" + sys.version.split()[0])
print(\"arch=\" + platform.machine())
print(\"bits=\" + str(struct.calcsize(\"P\") * 8))
print(\"prefix=\" + sys.prefix)
print(\"base_prefix=\" + sys.base_prefix)
print(\"executable=\" + sys.executable)
";

/// 解析自省脚本的 `key=value` 输出；缺字段或空值时如实报错，不填默认值。
fn parse_env_inspect(stdout: &str) -> Result<EnvInspect, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        map.insert(key.trim().to_string(), value.trim().to_string());
    }
    const REQUIRED: [&str; 7] = [
        "impl",
        "version",
        "arch",
        "bits",
        "prefix",
        "base_prefix",
        "executable",
    ];
    for key in REQUIRED {
        if map.get(key).map(String::is_empty).unwrap_or(true) {
            return Err(format!("解释器自省输出缺少字段: {key}"));
        }
    }
    Ok(EnvInspect {
        implementation: map["impl"].clone(),
        python_version: map["version"].clone(),
        architecture: map["arch"].clone(),
        pointer_bits: map["bits"].clone(),
        prefix: map["prefix"].clone(),
        base_prefix: map["base_prefix"].clone(),
        executable: map["executable"].clone(),
    })
}

fn paths_equal(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Result of `list --format=json`, sorted case-insensitively by package name.
pub fn sort_versions_desc(versions: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list: Vec<String> = versions
        .into_iter()
        .filter(|version| !version.trim().is_empty())
        .collect();
    let mut seen = HashSet::new();
    list.retain(|version| seen.insert(version.clone()));
    list.sort_by(|a, b| version_sort_key(b).cmp(&version_sort_key(a)));
    list
}

impl PipPackageService {
    pub fn detect_venv_root(python_path: &Path) -> Option<PathBuf> {
        self::detect_venv_root(python_path)
    }

    pub fn sort_versions_desc(versions: impl IntoIterator<Item = String>) -> Vec<String> {
        self::sort_versions_desc(versions)
    }

    pub fn list_installed(&self, python_path: &str, manager: &str) -> Result<Vec<PackageRow>, String> {
        let res = run_pkg(
            python_path,
            manager,
            &["list", "--format", "json"],
            Duration::from_secs(60),
        );
        if !res.success() {
            return Err(non_blank(&res.stderr)
                .or_else(|| non_blank(&res.stdout))
                .unwrap_or("包列表读取失败")
                .to_string());
        }
        let json = strip_uv_preamble(&res.stdout);
        self.parse_installed_json(json)
    }

    /// List installed packages and merge in latest versions from the outdated listing.
    ///
    /// If the outdated listing fails, installed packages are still returned with
    /// `latest_version = None` (matches the Kotlin service).
    pub fn list_packages(&self, python_path: &str, manager: &str) -> Result<Vec<PackageRow>, String> {
        let base = self.list_installed(python_path, manager)?;
        let outdated_map = self
            .list_outdated_map(python_path, manager)
            .unwrap_or_default();
        Ok(base
            .into_iter()
            .map(|mut row| {
                row.latest_version = outdated_map.get(&row.name.to_lowercase()).cloned();
                row
            })
            .collect())
    }

    pub fn list_outdated_map(
        &self,
        python_path: &str,
        manager: &str,
    ) -> Result<HashMap<String, String>, String> {
        let res = run_pkg(
            python_path,
            manager,
            &["list", "--outdated", "--format", "json"],
            Duration::from_secs(120),
        );
        if !res.success() {
            return Err(non_blank(&res.stderr)
                .or_else(|| non_blank(&res.stdout))
                .unwrap_or("获取过期包列表失败")
                .to_string());
        }
        let json = strip_uv_preamble(&res.stdout);
        self.parse_outdated_json(json)
    }

    pub fn parse_installed_json(&self, stdout: &str) -> Result<Vec<PackageRow>, String> {
        let packages: Vec<PipPackage> =
            serde_json::from_str(stdout).map_err(|err| err.to_string())?;
        let mut rows: Vec<PackageRow> = packages
            .into_iter()
            .map(|pkg| PackageRow {
                name: pkg.name,
                version: pkg.version,
                latest_version: None,
                location: pkg.location,
            })
            .collect();
        rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(rows)
    }

    pub fn parse_outdated_json(&self, stdout: &str) -> Result<HashMap<String, String>, String> {
        let packages: Vec<OutdatedPackage> =
            serde_json::from_str(stdout).map_err(|err| err.to_string())?;
        let mut map = HashMap::with_capacity(packages.len());
        for pkg in packages {
            map.insert(pkg.name.to_lowercase(), pkg.latest_version);
        }
        Ok(map)
    }

    pub fn install(&self, python_path: &str, spec: &str, manager: &str) -> CommandOutput {
        run_pkg(
            python_path,
            manager,
            &["install", spec],
            Duration::from_secs(300),
        )
    }

    pub fn upgrade(&self, python_path: &str, name: &str, manager: &str) -> CommandOutput {
        run_pkg(
            python_path,
            manager,
            &["install", "--upgrade", name],
            Duration::from_secs(300),
        )
    }

    pub fn uninstall(&self, python_path: &str, name: &str, manager: &str) -> CommandOutput {
        run_pkg(python_path, manager, &["uninstall", name], Duration::from_secs(120))
    }

    /// Read metadata for one installed package via `uv pip show --python <path> <name>`.
    pub fn show_details(
        &self,
        python_path: &str,
        name: &str,
        manager: &str,
    ) -> Result<PackageDetails, String> {
        let res = run_pkg(python_path, manager, &["show", name], Duration::from_secs(30));
        if !res.success() {
            return Err(
                non_blank(&res.stderr)
                    .or_else(|| non_blank(&res.stdout))
                    .unwrap_or("读取包详情失败")
                    .to_string(),
            );
        }
        Ok(parse_show_output(&res.stdout))
    }

    /// 单次 `python -c` 批量自省：解释器实现、版本、架构、位数、前缀等。
    pub fn inspect(&self, python_path: &str) -> Result<EnvInspect, String> {
        let res = run_with_env(
            python_path,
            &["-c", INSPECT_SCRIPT],
            &[],
            Duration::from_secs(15),
        );
        if !res.success() {
            return Err(
                non_blank(&res.stderr)
                    .or_else(|| non_blank(&res.stdout))
                    .unwrap_or("解释器自省失败")
                    .to_string(),
            );
        }
        parse_env_inspect(&res.stdout)
    }

    /// 工具链版本：统一走 uv，不再探测独立 pip。
    pub fn uv_version(&self) -> CommandOutput {
        let uv = resolve_uv_cmd();
        run_with_env(&uv, &["--version"], &[], Duration::from_secs(10))
    }

    /// Query candidate versions via the package manager (not part of the UI flow yet).
    pub fn index_versions(&self, python_path: &str, name: &str, manager: &str) -> CommandOutput {
        if manager == "uv" {
            let spec = format!("{name}==999999");
            run_pkg(
                python_path,
                manager,
                &["install", &spec],
                Duration::from_secs(60),
            )
        } else {
            run_with_env(
                python_path,
                &["-m", "pip", "index", "versions", name],
                &[],
                Duration::from_secs(60),
            )
        }
    }

    fn http_agent() -> &'static ureq::Agent {
        static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
        AGENT.get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(15))
                .timeout_write(Duration::from_secs(15))
                .build()
        })
    }

    /// Fetch package metadata and available release versions from PyPI.
    pub fn search_pypi_package(&self, name: &str) -> Result<PyPiPackageInfo, String> {
        let pkg = name.trim();
        if pkg.is_empty() {
            return Err("请输入包名".to_string());
        }

        let url = format!("https://pypi.org/pypi/{pkg}/json");
        let agent = Self::http_agent();
        let response = match agent
            .get(&url)
            .set("Accept", "application/json")
            .timeout(Duration::from_secs(15))
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Err(format!("PyPI 返回 {status}，请确认包名是否正确"));
            }
            Err(err) => return Err(format!("请求 PyPI 失败: {err}")),
        };
        let status = response.status();
        if status != 200 {
            return Err(format!("PyPI 返回 {status}，请确认包名是否正确"));
        }
        let body = response
            .into_string()
            .map_err(|err| format!("读取 PyPI 响应失败: {err}"))?;
        let root: serde_json::Value =
            serde_json::from_str(&body).map_err(|err| format!("解析 PyPI 响应失败: {err}"))?;
        parse_pypi_info(&root, pkg)
    }

    /// 通过已配置的 uv 源（PEP 503 simple 索引）查询包的可用版本，按版本号降序。
    ///
    /// 镜像地址为空时回退到 [`DEFAULT_INDEX`]；HTTP 或解析失败返回错误，
    /// 调用方仍可保留“直接按包名安装”的回退路径。
    pub fn query_index_versions(
        &self,
        index_url: &str,
        name: &str,
    ) -> Result<Vec<String>, String> {
        let pkg = name.trim();
        if pkg.is_empty() {
            return Err("请输入包名".to_string());
        }
        let base = if index_url.trim().is_empty() {
            DEFAULT_INDEX
        } else {
            index_url.trim()
        };
        let url = simple_url(base, pkg);

        let agent = Self::http_agent();
        let response = match agent.get(&url).set("Accept", "text/html").call() {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => {
                return Err(format!("索引源返回 {status}，请确认包名或镜像源"));
            }
            Err(err) => return Err(format!("请求索引源失败: {err}")),
        };
        let status = response.status();
        if status != 200 {
            return Err(format!("索引源返回 {status}，请确认包名或镜像源"));
        }
        let body = response
            .into_string()
            .map_err(|err| format!("读取索引响应失败: {err}"))?;
        let versions = parse_simple_index(&body, pkg);
        if versions.is_empty() {
            return Err("未在该源上查到可用版本".to_string());
        }
        Ok(versions)
    }
}

/// 默认回退镜像：清华 PyPI simple 索引（在线版本查询的兜底源）。
pub const DEFAULT_INDEX: &str = "https://pypi.tuna.tsinghua.edu.cn/simple";

/// 拼接 simple 索引 URL：`{base}/{name}/`。
fn simple_url(base: &str, name: &str) -> String {
    let base = base.trim_end_matches('/');
    format!("{}/{}", base, name.trim().to_ascii_lowercase())
}

/// 解析 PyPI simple 索引 HTML 中的发行文件名，提取版本号并去重降序。
pub(crate) fn parse_simple_index(html: &str, name: &str) -> Vec<String> {
    let mut versions: Vec<String> = Vec::new();
    let mut cursor = 0;
    while let Some(open) = html[cursor..].find("<a ") {
        let open_abs = cursor + open;
        let Some(tag_end) = html[open_abs..].find('>') else {
            break;
        };
        let after_tag = open_abs + tag_end + 1;
        let Some(close) = html[after_tag..].find("</a>") else {
            break;
        };
        let text = &html[after_tag..after_tag + close];
        if let Some(version) = version_from_filename(text, name) {
            versions.push(version);
        }
        cursor = after_tag + close + 4;
    }
    sort_versions_desc(versions)
}

/// 从发行文件名（anchor 文本）中提取版本号。
///
/// 兼容 wheel（`requests-2.32.3-py3-none-any.whl`）与 sdist
/// （`requests-2.32.3.tar.gz`）；提取失败返回 `None`。
fn version_from_filename(text: &str, name: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let stem = lower
        .trim_end_matches(".tar.bz2")
        .trim_end_matches(".tar.gz")
        .trim_end_matches(".whl")
        .trim_end_matches(".zip")
        .trim_end_matches(".tar");
    let name_l = name.trim().to_ascii_lowercase();
    let after = stem.strip_prefix(&format!("{name_l}-"))?;
    let version = after.split('-').next().unwrap_or(after).trim();
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

/// Locate the root directory of the virtual environment containing `python_path`.
///
/// Checks `<root>/Scripts` (Windows) or `<root>/bin` (Unix) with a sibling
/// `pyvenv.cfg`, then walks up to three ancestors looking for `pyvenv.cfg`.
pub fn detect_venv_root(python_path: &Path) -> Option<PathBuf> {
    let parent = python_path.parent()?;
    let parent_name = parent
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_ascii_lowercase())
        .unwrap_or_default();
    if parent_name == "scripts" || parent_name == "bin" {
        if let Some(root) = parent.parent() {
            if root.join("pyvenv.cfg").exists() {
                return Some(root.to_path_buf());
            }
        }
    }

    let mut current = Some(parent);
    for _ in 0..3 {
        let Some(dir) = current else { break };
        if dir.join("pyvenv.cfg").exists() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }
    None
}

/// First discovered `uv` executable path, if any.
pub(crate) fn find_uv() -> Option<String> {
    #[cfg(windows)]
    let (program, arg) = ("where.exe", "uv");
    #[cfg(not(windows))]
    let (program, arg) = ("which", "uv");
    let res = run_command_with_timeout(program, &[arg], &[], Duration::from_secs(10));
    if res.success() {
        res.stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
    } else {
        None
    }
}

fn resolve_uv_cmd() -> String {
    find_uv().unwrap_or_else(|| "uv".to_string())
}

fn build_uv_env(python_path: &str) -> Vec<(String, String)> {
    match detect_venv_root(Path::new(python_path)) {
        Some(root) => vec![(
            "VIRTUAL_ENV".to_string(),
            root.to_string_lossy().into_owned(),
        )],
        None => Vec::new(),
    }
}

fn run_with_env(
    program: &str,
    args: &[&str],
    envs: &[(String, String)],
    timeout: Duration,
) -> CommandOutput {
    let env_refs: Vec<(&str, &str)> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    run_command_with_timeout(program, args, &env_refs, timeout)
}

fn run_pkg(python_path: &str, manager: &str, args: &[&str], timeout: Duration) -> CommandOutput {
    // 统一走 uv pip，--python 指向目标解释器；manager 仅作兼容历史存储的占位。
    let _ = manager;
    let uv = resolve_uv_cmd();
    let env = build_uv_env(python_path);
    let mut full: Vec<&str> = vec!["pip"];
    full.extend(args);
    full.extend(["--python", python_path]);
    run_with_env(&uv, &full, &env, timeout)
}

/// 剥掉 uv 在 stdout 首行打印的环境提示，返回从 `[` 开始的 JSON 片段。
///
/// 输出形如：
/// ```text
/// Using Python 3.13.0 environment at: D:\...\python.exe
/// [{"name": "...", ...}]
/// ```
fn strip_uv_preamble(stdout: &str) -> &str {
    let Some(idx) = stdout.find('[') else {
        return stdout;
    };
    stdout[idx..].trim_start()
}

fn non_blank(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() { None } else { Some(trimmed) }
}

/// `pip show` 输出中的可识别字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowField {
    Name,
    Version,
    Summary,
    HomePage,
    Author,
    Location,
    Requires,
    RequiredBy,
}

fn show_field(key: &str) -> Option<ShowField> {
    match key {
        "name" => Some(ShowField::Name),
        "version" => Some(ShowField::Version),
        "summary" => Some(ShowField::Summary),
        "home-page" | "home_page" => Some(ShowField::HomePage),
        "author" => Some(ShowField::Author),
        "location" => Some(ShowField::Location),
        "requires" => Some(ShowField::Requires),
        "required-by" | "required_by" => Some(ShowField::RequiredBy),
        _ => None,
    }
}

/// 解析 `uv pip show` 的键值文本。
///
/// 容错处理：
/// - 首行可能是 `Using Python ... environment at: ...` 的 uv preamble，未识别字段直接忽略；
/// - 每行按第一个 `:` 切分，Windows 路径里的盘符冒号不会被误切；
/// - 键名兼容连字符与下划线（`home-page` / `home_page`）；
/// - 不带冒号的续行追加到上一个已识别字段；
/// - 缺失字段保持空串，不编造内容。
pub(crate) fn parse_show_output(stdout: &str) -> PackageDetails {
    let mut details = PackageDetails::default();
    let mut current: Option<ShowField> = None;

    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            // 续行：拼接到上一个已知字段。
            if let Some(field) = current {
                push_field(&mut details, field, line);
            }
            continue;
        };
        let field = show_field(key.trim().to_ascii_lowercase().as_str());
        current = field;
        if let Some(field) = field {
            set_field(&mut details, field, value.trim().to_string());
        }
    }
    details
}

fn set_field(details: &mut PackageDetails, field: ShowField, value: String) {
    match field {
        ShowField::Name => details.name = value,
        ShowField::Version => details.version = value,
        ShowField::Summary => details.summary = value,
        ShowField::HomePage => details.home_page = value,
        ShowField::Author => details.author = value,
        ShowField::Location => details.location = value,
        ShowField::Requires => details.requires = value,
        ShowField::RequiredBy => details.required_by = value,
    }
}

fn push_field(details: &mut PackageDetails, field: ShowField, part: &str) {
    let target = match field {
        ShowField::Name => &mut details.name,
        ShowField::Version => &mut details.version,
        ShowField::Summary => &mut details.summary,
        ShowField::HomePage => &mut details.home_page,
        ShowField::Author => &mut details.author,
        ShowField::Location => &mut details.location,
        ShowField::Requires => &mut details.requires,
        ShowField::RequiredBy => &mut details.required_by,
    };
    if !target.is_empty() {
        target.push(' ');
    }
    target.push_str(part);
}

fn parse_pypi_info(root: &serde_json::Value, fallback_name: &str) -> Result<PyPiPackageInfo, String> {
    let info = root
        .get("info")
        .and_then(|value| value.as_object())
        .ok_or_else(|| "响应缺少 info".to_string())?;
    let text_field = |key: &str| -> String {
        info.get(key)
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let name = info
        .get("name")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| fallback_name.to_string());
    let versions = root
        .get("releases")
        .and_then(|value| value.as_object())
        .map(|releases| sort_versions_desc(releases.keys().cloned()))
        .unwrap_or_default();
    Ok(PyPiPackageInfo {
        name,
        latest_version: text_field("version"),
        summary: text_field("summary"),
        requires_python: text_field("requires_python"),
        versions,
    })
}

fn version_sort_key(version: &str) -> String {
    let mut parts: Vec<&str> = version
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
        .into_iter()
        .map(|part| {
            if let Ok(number) = part.parse::<i32>() {
                format!("{:0>10}", number)
            } else {
                format!("{:0>10}", part.to_ascii_lowercase())
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-pkg-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn inspect_parses_key_value_output_and_detects_venv() {
        let stdout = concat!(
            "impl=cpython\n",
            "version=3.12.4\n",
            "arch=AMD64\n",
            "bits=64\n",
            "prefix=D:\\proj\\venv\n",
            "base_prefix=C:\\Python312\n",
            "executable=D:\\proj\\venv\\Scripts\\python.exe\n",
        );
        let inspect = parse_env_inspect(stdout).expect("应解析成功");
        assert_eq!(inspect.implementation, "cpython");
        assert_eq!(inspect.python_version, "3.12.4");
        assert_eq!(inspect.architecture, "AMD64");
        assert_eq!(inspect.pointer_bits, "64");
        assert!(inspect.is_virtual_env());

        let system = EnvInspect {
            prefix: "C:\\Python312".into(),
            base_prefix: "C:\\Python312".into(),
            ..Default::default()
        };
        assert!(!system.is_virtual_env());
    }

    #[test]
    fn inspect_reports_missing_or_empty_field() {
        let missing = "impl=cpython\nversion=3.12.4\n";
        assert!(parse_env_inspect(missing).is_err());

        let empty = concat!(
            "impl=\nversion=3.12.4\narch=AMD64\nbits=64\n",
            "prefix=/p\nbase_prefix=/p\nexecutable=/p/bin/python\n",
        );
        assert!(parse_env_inspect(empty).is_err());
    }

    #[test]
    fn parse_installed_json_maps_rows_and_sorts_case_insensitively() {
        let service = PipPackageService;
        let stdout = r#"[
            {"name":"Requests","version":"2.31.0","location":"/venv/site-packages"},
            {"name":"attrs","version":"23.1.0","editable_project_location":"/src/attrs","location":"/venv/site-packages"},
            {"name":"zeta","version":"1.0"},
            {"name":"Beta","version":"2.0","location":null}
        ]"#;
        let rows = service.parse_installed_json(stdout).expect("parse installed");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["attrs", "Beta", "Requests", "zeta"]);
        assert!(rows.iter().all(|row| row.latest_version.is_none()));
        assert_eq!(rows[2].version, "2.31.0");
        assert_eq!(rows[2].location.as_deref(), Some("/venv/site-packages"));
        assert_eq!(rows[0].location.as_deref(), Some("/venv/site-packages"));
        assert_eq!(rows[3].location, None);

        assert!(service.parse_installed_json("not json").is_err());
        assert!(service.parse_installed_json(r#"{"name":"oops"}"#).is_err());
        assert_eq!(service.parse_installed_json("[]").unwrap(), Vec::new());
    }

    #[test]
    fn parse_outdated_json_maps_lowercase_names_to_latest_versions() {
        let service = PipPackageService;
        let stdout = r#"[
            {"name":"Requests","version":"2.31.0","latest_version":"2.32.3","latest_filetype":"wheel"},
            {"name":"attrs","version":"23.1.0","latest_version":"24.2.0","latest_filetype":"wheel"}
        ]"#;
        let map = service.parse_outdated_json(stdout).expect("parse outdated");
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("requests").map(String::as_str), Some("2.32.3"));
        assert_eq!(map.get("attrs").map(String::as_str), Some("24.2.0"));
        assert!(!map.contains_key("Requests"));

        assert!(service.parse_outdated_json("{broken").is_err());
        assert!(service.parse_outdated_json("").is_err());
    }

    #[test]
    fn sort_versions_desc_orders_numerically_and_removes_duplicates_and_blanks() {
        let versions = vec![
            "1.2.0".to_string(),
            "1.10.0".to_string(),
            "1.2.0a1".to_string(),
            "2.0.0".to_string(),
            "1.2.0.post1".to_string(),
            "1.2.0".to_string(),
            "1.9.0".to_string(),
            "0.9".to_string(),
            "  ".to_string(),
            "".to_string(),
        ];
        let sorted = sort_versions_desc(versions);
        assert_eq!(
            sorted,
            vec![
                "2.0.0",
                "1.10.0",
                "1.9.0",
                "1.2.0a1",
                "1.2.0.post1",
                "1.2.0",
                "0.9",
            ]
        );
        let via_service = PipPackageService::sort_versions_desc(
            ["1.0.0".to_string(), "10.0.0".to_string()],
        );
        assert_eq!(via_service, vec!["10.0.0", "1.0.0"]);
        assert_eq!(sort_versions_desc(Vec::<String>::new()), Vec::<String>::new());
    }

    #[test]
    fn version_sort_key_pads_numeric_and_alpha_segments() {
        assert_eq!(version_sort_key("1.2.10"), "0000000001.0000000002.0000000010");
        assert_eq!(version_sort_key("1.2.9"), "0000000001.0000000002.0000000009");
        assert_eq!(
            version_sort_key("2.0.0B1"),
            "0000000002.0000000000.00000000b1"
        );
        assert_eq!(version_sort_key("1.0.0-"), "0000000001.0000000000.0000000000");
        assert!(version_sort_key("1.10.0") > version_sort_key("1.9.0"));
    }

    #[test]
    fn pypi_parser_extracts_fields_and_sorted_versions() {
        let root: serde_json::Value = serde_json::from_str(
            r#"{
                "info": {
                    "name": "requests",
                    "version": "2.32.3",
                    "summary": "Python HTTP for Humans.",
                    "requires_python": ">=3.8"
                },
                "releases": {
                    "2.9.0": [],
                    "2.32.3": [],
                    "2.10.0": [],
                    "2.9.0": [],
                    "": [],
                    "   ": []
                }
            }"#,
        )
        .unwrap();
        let info = parse_pypi_info(&root, "requests").unwrap();
        assert_eq!(info.name, "requests");
        assert_eq!(info.latest_version, "2.32.3");
        assert_eq!(info.summary, "Python HTTP for Humans.");
        assert_eq!(info.requires_python, ">=3.8");
        assert_eq!(info.versions, vec!["2.32.3", "2.10.0", "2.9.0"]);

        let minimal: serde_json::Value = serde_json::from_str(r#"{"info":{}}"#).unwrap();
        let info = parse_pypi_info(&minimal, "fallback").unwrap();
        assert_eq!(info.name, "fallback");
        assert_eq!(info.latest_version, "");
        assert_eq!(info.summary, "");
        assert_eq!(info.requires_python, "");
        assert!(info.versions.is_empty());

        let missing = serde_json::json!({"releases": {}});
        assert_eq!(parse_pypi_info(&missing, "x").unwrap_err(), "响应缺少 info");
    }

    #[test]
    fn parse_simple_index_extracts_wheel_and_sdist_versions() {
        let html = r##"
        <!html><body>
          <a href="/req-2.32.3.whl">requests-2.32.3-py3-none-any.whl</a>
          <a href="/req-2.31.0.tar.gz">requests-2.31.0.tar.gz</a>
          <a href="/req-2.32.3b.tar.gz">requests-2.32.3.tar.gz</a>
          <a href="/other/1.0.0.tar.gz">other-1.0.0.tar.gz</a>
        </body></html>"##;
        let versions = parse_simple_index(html, "requests");
        assert_eq!(versions, vec!["2.32.3", "2.31.0"]);
    }

    #[test]
    fn parse_simple_index_handles_mixed_case_and_ignores_garbage() {
        let html = r##"
        <a href="/x">Requests-2.32.1-py3-none-any.whl</a>
        <a href="/y">requests-2.32.2-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl</a>
        <a href="/z">readme.txt</a>
        "##;
        let versions = parse_simple_index(html, "requests");
        assert_eq!(versions, vec!["2.32.2", "2.32.1"]);
        assert!(parse_simple_index("<a>not-a-link</a>", "requests").is_empty());
    }

    #[test]
    fn version_from_filename_handles_wheel_sdist_and_garbage() {
        assert_eq!(
            version_from_filename("Requests-2.32.3-py3-none-any.whl", "requests").unwrap(),
            "2.32.3"
        );
        assert_eq!(
            version_from_filename("requests-2.31.0.tar.gz", "requests").unwrap(),
            "2.31.0"
        );
        assert!(version_from_filename("not-a-package.txt", "requests").is_none());
        assert!(version_from_filename("", "requests").is_none());
    }

    #[test]
    fn empty_pypi_name_is_rejected_without_network() {
        let service = PipPackageService;
        assert_eq!(service.search_pypi_package("   ").unwrap_err(), "请输入包名");
        assert_eq!(service.search_pypi_package("").unwrap_err(), "请输入包名");
    }

    #[test]
    fn strip_uv_preamble_keeps_json_after_usage_line() {
        let raw = "Using Python 3.13.0 environment at: D:\\x\\python.exe\n[{\"name\":\"pip\",\"version\":\"24.2\"}]";
        assert_eq!(strip_uv_preamble(raw), "[{\"name\":\"pip\",\"version\":\"24.2\"}]");

        let already_json = "[{\"name\":\"pip\"}]";
        assert_eq!(strip_uv_preamble(already_json), already_json);
    }

    #[test]
    fn detect_venv_root_finds_standard_layout_and_nested_cfg() {
        let dir = temp_dir("venv-root");

        // Standard Windows layout: <root>/Scripts/python.exe
        let win_root = dir.join("winvenv");
        fs::create_dir_all(win_root.join("Scripts")).unwrap();
        let win_exe = win_root.join("Scripts").join("python.exe");
        fs::write(&win_exe, b"").unwrap();
        fs::write(win_root.join("pyvenv.cfg"), b"home = C:\\Python312\n").unwrap();
        assert_eq!(detect_venv_root(&win_exe), Some(win_root.clone()));
        assert_eq!(PipPackageService::detect_venv_root(&win_exe), Some(win_root));

        // Standard Unix layout: <root>/bin/python
        let unix_root = dir.join("unixvenv");
        fs::create_dir_all(unix_root.join("bin")).unwrap();
        let unix_exe = unix_root.join("bin").join("python");
        fs::write(&unix_exe, b"").unwrap();
        fs::write(unix_root.join("pyvenv.cfg"), b"home = /usr/bin\n").unwrap();
        assert_eq!(detect_venv_root(&unix_exe), Some(unix_root));

        // Fallback: pyvenv.cfg in an ancestor of a non-standard layout.
        let custom_root = dir.join("custom");
        let custom_bin = custom_root.join("nested").join("env").join("custom-bin");
        fs::create_dir_all(&custom_bin).unwrap();
        let custom_exe = custom_bin.join("python3.12");
        fs::write(&custom_exe, b"").unwrap();
        fs::write(custom_root.join("nested").join("env").join("pyvenv.cfg"), b"").unwrap();
        assert_eq!(detect_venv_root(&custom_exe), Some(custom_root.join("nested").join("env")));

        // No cfg anywhere -> None.
        let plain_root = dir.join("plain");
        fs::create_dir_all(plain_root.join("bin")).unwrap();
        let plain_exe = plain_root.join("bin").join("python");
        fs::write(&plain_exe, b"").unwrap();
        assert_eq!(detect_venv_root(&plain_exe), None);

        // A bare file path with no parent directory chain having pyvenv.cfg.
        assert_eq!(detect_venv_root(Path::new("")), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_uv_env_sets_virtual_env_when_cfg_present() {
        let dir = temp_dir("uv-env");
        let root = dir.join("venv");
        let scripts = root.join("Scripts");
        fs::create_dir_all(&scripts).unwrap();
        let exe = scripts.join("python.exe");
        fs::write(&exe, b"").unwrap();
        fs::write(root.join("pyvenv.cfg"), b"home = C:\\Python312\n").unwrap();
        let envs = build_uv_env(&exe.to_string_lossy());
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].0, "VIRTUAL_ENV");
        assert_eq!(Path::new(&envs[0].1), root);

        let no_env = build_uv_env(&dir.join("missing").join("python").to_string_lossy());
        assert!(no_env.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_show_output_maps_known_fields_and_ignores_preamble() {
        let sample = "Using Python 3.13.0 environment at: D:\\py\\python.exe\n\
Name: httpx\n\
Version: 0.28.1\n\
Summary: The next generation HTTP client for Python.\n\
Home-page: https://www.python-httpx.org/\n\
Author: Tom Christie\n\
Location: C:\\venv\\Lib\\site-packages\n\
Requires: anyio, certifi, httpcore, idna, sniffio\n\
Required-by: fastapi, httpx-sse\n";
        let details = parse_show_output(sample);
        assert_eq!(details.name, "httpx");
        assert_eq!(details.version, "0.28.1");
        assert_eq!(details.summary, "The next generation HTTP client for Python.");
        assert_eq!(details.home_page, "https://www.python-httpx.org/");
        assert_eq!(details.author, "Tom Christie");
        assert_eq!(details.location, "C:\\venv\\Lib\\site-packages");
        assert_eq!(details.requires, "anyio, certifi, httpcore, idna, sniffio");
        assert_eq!(details.required_by, "fastapi, httpx-sse");
    }

    #[test]
    fn parse_show_output_tolerates_missing_and_unknown_fields() {
        let sample = "Name: localpkg\nVersion: 0.1.0\nUnknown: keep me out\nLocation: /usr/lib/python3.12/site-packages\n";
        let details = parse_show_output(sample);
        assert_eq!(details.name, "localpkg");
        assert_eq!(details.version, "0.1.0");
        assert_eq!(details.location, "/usr/lib/python3.12/site-packages");
        assert!(details.summary.is_empty());
        assert!(details.home_page.is_empty());
        assert!(details.author.is_empty());
        assert!(details.requires.is_empty());
        assert!(details.required_by.is_empty());
    }

    #[test]
    fn parse_show_output_appends_continuation_lines() {
        let sample = "Name: httpx\nRequires: anyio, certifi,\n  httpcore, idna\n";
        let details = parse_show_output(sample);
        assert_eq!(details.requires, "anyio, certifi, httpcore, idna");
    }
}
