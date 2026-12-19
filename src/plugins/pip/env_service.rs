//! Python environment discovery, import and persistence (SQLite `envtoys.db`).
//!
//! 统一走 uv：已安装系统解释器由 `uv python list --no-managed-python --only-installed`
//! 解析；虚拟环境仍由用户导入目录后定位其解释器。所有包管理操作在
//! [`crate::plugins::pip::package_service`] 中统一通过 `uv pip --python <路径>` 执行。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;

use crate::core::command::{CommandOutput, run_command_with_timeout};
use crate::core::db::AppDatabase;
use crate::core::paths::AppPaths;
use crate::plugins::pip::models::PythonEnvironment;
use crate::plugins::pip::package_service::find_uv;

#[derive(Debug, Clone)]
pub struct PythonEnvService {
    db: AppDatabase,
}

impl Default for PythonEnvService {
    fn default() -> Self {
        Self::new(AppPaths::discover().db_file())
    }
}

impl PythonEnvService {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        let db = AppDatabase::open(db_path).unwrap_or_else(|_| AppDatabase::open_in_memory());
        Self { db }
    }

    pub fn db_path(&self) -> &Path {
        self.db.path()
    }

    /// Load imported environments; a missing or unreadable database yields an empty list.
    pub fn load_imported(&self) -> Vec<PythonEnvironment> {
        let Ok(conn) = self.db.connect() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, python_path, python_version, pip_version, manager
             FROM pip_envs ORDER BY rowid",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map([], |row| {
            Ok(PythonEnvironment {
                id: row.get(0)?,
                name: row.get(1)?,
                python_path: row.get(2)?,
                python_version: row.get(3)?,
                pip_version: row.get(4)?,
                // 历史记录可能标记为 pip；包管理已统一走 uv，运行时归一化。
                manager: "uv".to_string(),
            })
        });
        rows.map(|iter| iter.filter_map(|item| item.ok()).collect())
            .unwrap_or_default()
    }

    /// Persist the imported environments, replacing every row in the transaction.
    pub fn save_imported(&self, envs: &[PythonEnvironment]) {
        let Ok(mut conn) = self.db.connect() else {
            return;
        };
        let _ = conn.transaction().and_then(|tx| {
            tx.execute("DELETE FROM pip_envs", [])?;
            for env in envs {
                tx.execute(
                    "INSERT INTO pip_envs
                        (id, name, python_path, python_version, pip_version, manager)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        env.id,
                        env.name,
                        env.python_path,
                        env.python_version,
                        env.pip_version,
                        env.manager
                    ],
                )?;
            }
            tx.commit()
        });
    }

    /// Insert or replace an environment (deduplicated by python path) and persist.
    pub fn add_imported(&self, env: PythonEnvironment) -> Vec<PythonEnvironment> {
        let mut next: Vec<PythonEnvironment> = self
            .load_imported()
            .into_iter()
            .filter(|existing| !paths_match(&existing.python_path, &env.python_path))
            .collect();
        next.push(env);
        self.save_imported(&next);
        next
    }

    /// Remove an environment by python path and persist.
    pub fn remove_imported(&self, python_path: &str) -> Vec<PythonEnvironment> {
        let next: Vec<PythonEnvironment> = self
            .load_imported()
            .into_iter()
            .filter(|existing| !paths_match(&existing.python_path, python_path))
            .collect();
        self.save_imported(&next);
        next
    }

    /// Detect installed system Python interpreters via uv.
    ///
    /// 解析 `uv python list --no-managed-python --only-installed` 的文本行：首列版本
    /// 标识，末列为解释器路径；stderr 中的失效注册表条目（warning / not found）
    /// 不进入结果。解释器路径不存在的条目一并跳过。
    pub fn detect_system_envs(&self) -> Vec<PythonEnvironment> {
        let Some(uv_path) = find_uv() else {
            return Vec::new();
        };

        let res = run_command_with_timeout(
            &uv_path,
            &[
                "python",
                "list",
                "--no-managed-python",
                "--only-installed",
            ],
            &[],
            Duration::from_secs(20),
        );
        if !res.success() {
            return Vec::new();
        }

        let mut result: Vec<PythonEnvironment> = Vec::new();
        for line in res.stdout.lines() {
            let Some(path) = parse_uv_python_list_line(line) else {
                continue;
            };
            let file = Path::new(&path);
            if !file.is_file() {
                continue;
            }
            let version = parse_version_from_line(line);
            let abs = absolute_path(file);
            let abs_str = abs.to_string_lossy().into_owned();
            let uv_ver = uv_version(&uv_path);

            result.push(PythonEnvironment::new(
                auto_id(&abs_str),
                format!("Python {version} (系统)"),
                abs_str,
                version,
                format!("{uv_ver} (uv pip)"),
                "uv",
            ));
        }

        let mut seen = HashSet::new();
        result.retain(|env| seen.insert(env.python_path.to_lowercase()));
        result
    }

    /// Resolve and probe a virtual environment directory imported by the user.
    ///
    /// 只接受包含 `Scripts/python.exe`（Windows）或 `bin/python*`（Unix）的 venv 根；
    /// 探测通过 uv 识别解释器版本，包管理统一标记为 uv。
    pub fn import_from_path(&self, input_path: &str) -> Result<PythonEnvironment, String> {
        let python = self
            .resolve_python_executable(Path::new(input_path.trim()))
            .ok_or_else(|| {
                format!("在目录中未找到虚拟环境解释器: {input_path}（应包含 Scripts/python.exe）")
            })?;
        let abs = absolute_path(&python);
        let abs_str = abs.to_string_lossy().into_owned();

        let Some(uv_path) = find_uv() else {
            return Err("未检测到 uv，请先安装 uv 后再导入虚拟环境".to_string());
        };

        let version_res = run_program(&abs_str, &["--version"], Duration::from_secs(15));
        if !version_res.success() {
            return Err(format!(
                "无法执行 Python: {}",
                pick_output(&version_res.stderr, &version_res.stdout)
            ));
        }
        let python_version = parse_python_version(&version_res);
        let prompt_name = self.read_venv_prompt(&abs);
        let display_name = prompt_name
            .or_else(|| venv_dir_name(&abs))
            .unwrap_or_else(|| format!("Python {python_version}"));
        let uv_ver = uv_version(&uv_path);

        Ok(PythonEnvironment::new(
            Uuid::new_v4().to_string(),
            display_name,
            abs_str,
            python_version,
            format!("{uv_ver} (uv pip)"),
            "uv",
        ))
    }

    /// Resolve a Python executable from a venv-root directory or the interpreter file itself.
    pub fn resolve_python_executable(&self, input: &Path) -> Option<PathBuf> {
        if input.is_file() {
            return Some(input.to_path_buf());
        }
        if !input.is_dir() {
            return None;
        }
        let dir_name = input
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase);
        if matches!(dir_name.as_deref(), Some("scripts") | Some("bin")) {
            return None;
        }
        let candidates: &[&str] = if cfg!(windows) {
            &["Scripts/python.exe", "python.exe", "python3.exe"]
        } else {
            &["bin/python3", "bin/python", "python3", "python"]
        };
        candidates
            .iter()
            .map(|relative| input.join(relative))
            .find(|candidate| candidate.is_file())
    }

    /// Read the `prompt` value from `pyvenv.cfg` near the executable.
    pub fn read_venv_prompt(&self, python_exe: &Path) -> Option<String> {
        let exe = absolute_path(python_exe);
        let parent = exe.parent()?;
        let grandparent = parent.parent();
        let great_grandparent = grandparent.and_then(|dir| dir.parent());
        let cfg_path = [Some(parent), grandparent, great_grandparent]
            .into_iter()
            .flatten()
            .map(|dir| dir.join("pyvenv.cfg"))
            .find(|cfg| cfg.is_file())?;

        let bytes = fs::read(&cfg_path).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let line = text
            .lines()
            .find(|line| line.trim().to_lowercase().starts_with("prompt"))?;
        let raw = line
            .split_once('=')
            .map(|(_, value)| value)
            .unwrap_or_default()
            .trim();
        if raw.is_empty() {
            return None;
        }
        let raw = remove_surrounding(raw, '\'');
        let raw = remove_surrounding(raw, '"').trim();
        if raw.is_empty() {
            None
        } else {
            Some(raw.to_string())
        }
    }
}

/// Read the venv root directory name (`<root>/Scripts/python.exe` 或 `<root>/bin/python`).
fn venv_dir_name(python_exe: &Path) -> Option<String> {
    let exe = absolute_path(python_exe);
    let bin_dir = exe.parent()?;
    let root = bin_dir.parent()?;
    root.file_name()?.to_str().map(str::to_string)
}

fn run_program(program: &str, args: &[&str], timeout: Duration) -> CommandOutput {
    run_command_with_timeout(program, args, &[], timeout)
}

/// Parse one `uv python list` line like:
/// `cpython-3.13.0-windows-x86_64-none     D:\Users\...\python.exe`
///
/// 末段为路径；含空格的路径由 uv 输出时位于行末，按空白拆分取最后一段即可。
fn parse_uv_python_list_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("warning") || trimmed.starts_with("cause:") {
        return None;
    }
    let mut parts = trimmed.split_whitespace();
    let _tag = parts.next()?;
    let path = parts.next_back()?;
    if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    }
}

/// 从版本标识 `cpython-3.13.0-windows-x86_64-none` 中提取 `3.13.0`。
fn parse_version_from_line(line: &str) -> String {
    let tag = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    tag.split('-')
        .nth(1)
        .unwrap_or("")
        .to_string()
}

fn paths_match(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    #[cfg(windows)]
    {
        PathBuf::from(abs.to_string_lossy().replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        abs
    }
}

/// Trimmed `stdout` when non-blank, otherwise trimmed `stderr` (Kotlin `ifBlank`).
fn pick_output(stdout: &str, stderr: &str) -> String {
    if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim().to_string()
    }
}

fn parse_python_version(res: &CommandOutput) -> String {
    let raw = pick_output(&res.stdout, &res.stderr);
    raw.strip_prefix("Python ")
        .unwrap_or(&raw)
        .trim()
        .to_string()
}

fn uv_version(uv_path: &str) -> String {
    let res = run_program(uv_path, &["--version"], Duration::from_secs(10));
    let version = res.stdout.lines().next().unwrap_or_default().trim();
    if version.is_empty() {
        "uv".to_string()
    } else {
        version.to_string()
    }
}

fn remove_surrounding(value: &str, quote: char) -> &str {
    let quote_len = quote.len_utf8();
    if value.len() >= quote_len * 2 && value.starts_with(quote) && value.ends_with(quote) {
        &value[quote_len..value.len() - quote_len]
    } else {
        value
    }
}

fn auto_id(python_path: &str) -> String {
    format!("auto-{}", stable_path_hash(python_path))
}

/// Deterministic Java-compatible `String.hashCode()` of the lowercased path.
fn stable_path_hash(path: &str) -> i32 {
    let lower = path.to_lowercase();
    let mut hash: i32 = 0;
    for unit in lower.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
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
            "dev-infra-env-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn env(id: &str, name: &str, path: &str) -> PythonEnvironment {
        PythonEnvironment::new(id, name, path, "3.12.1", "uv 0.14.0", "uv")
    }

    fn create_fake_venv(root: &Path, cfg_contents: &str) -> PathBuf {
        let exe_dir = if cfg!(windows) {
            root.join("Scripts")
        } else {
            root.join("bin")
        };
        fs::create_dir_all(&exe_dir).unwrap();
        let exe_name = if cfg!(windows) { "python.exe" } else { "python3" };
        let exe = exe_dir.join(exe_name);
        fs::write(&exe, b"").unwrap();
        fs::write(root.join("pyvenv.cfg"), cfg_contents).unwrap();
        exe
    }

    #[test]
    fn db_roundtrip_persists_envs() {
        let dir = temp_dir("store");
        let db = dir.join("envtoys.db");
        let service = PythonEnvService::new(&db);
        assert!(service.load_imported().is_empty());

        let first = PythonEnvironment::new(
            "uuid-1",
            "Project Venv",
            "C:/work/venv/Scripts/python.exe",
            "3.12.4",
            "uv 0.14.0 (uv pip)",
            "uv",
        );
        let second = PythonEnvironment::new(
            "uuid-2",
            "Uv Venv",
            "/home/me/venv/bin/python",
            "3.11.9",
            "uv 0.4.0 (uv pip)",
            "uv",
        );
        service.save_imported(&[first.clone(), second.clone()]);
        let loaded = service.load_imported();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "uuid-1");
        assert!(db.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_db_loads_empty_and_normalizes_manager() {
        let dir = temp_dir("missing");
        let service = PythonEnvService::new(dir.join("envtoys.db"));
        assert!(service.load_imported().is_empty());

        let env = PythonEnvironment::new(
            "k1",
            "Kotlin Env",
            "C:\\Python312\\python.exe",
            "3.12.1",
            "uv 0.14.0",
            "pip",
        );
        service.save_imported(&[env]);
        let loaded = service.load_imported();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].manager, "uv");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_replaces_existing_path_appends_new_and_remove_persists() {
        let dir = temp_dir("dedupe");
        let file = dir.join("envtoys.db");
        let service = PythonEnvService::new(&file);
        let path_a = "/opt/env-a/bin/python";
        let path_b = "/opt/env-b/bin/python";

        let a = env("1", "A", path_a);
        let b = env("2", "B", path_b);
        assert_eq!(service.add_imported(a.clone()), vec![a.clone()]);
        assert_eq!(service.add_imported(b.clone()), vec![a.clone(), b.clone()]);
        let a_updated = PythonEnvironment::new("3", "A updated", path_a, "3.12.9", "uv 0.14.0", "uv");
        let after_replace = service.add_imported(a_updated.clone());
        assert_eq!(after_replace, vec![b.clone(), a_updated.clone()]);
        let after_remove = service.remove_imported(path_a);
        assert_eq!(after_remove, vec![b]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_uv_python_list_line_extracts_path_and_skips_warnings() {
        let line = "cpython-3.13.0-windows-x86_64-none     D:\\Users\\me\\Python313\\python.exe";
        let path = parse_uv_python_list_line(line).unwrap();
        assert_eq!(path, "D:\\Users\\me\\Python313\\python.exe");
        assert_eq!(parse_version_from_line(line), "3.13.0");

        assert_eq!(parse_uv_python_list_line(""), None);
        assert_eq!(
            parse_uv_python_list_line(
                "warning: Failed to inspect Python interpreter from registry at `D:\\x`"
            ),
            None
        );
        assert_eq!(
            parse_uv_python_list_line("  cause: Python interpreter not found"),
            None
        );
    }

    #[test]
    fn resolve_python_executable_and_read_venv_prompt_from_directory() {
        let dir = temp_dir("resolve");
        let service = PythonEnvService::new(dir.join("envtoys.db"));
        let venv = dir.join("my venv");
        let exe = create_fake_venv(&venv, "home = /usr/bin\nprompt = 'My Project'\n");

        assert_eq!(service.resolve_python_executable(&venv), Some(exe.clone()));
        assert_eq!(service.resolve_python_executable(&exe), Some(exe.clone()));
        assert_eq!(service.resolve_python_executable(&dir.join("missing")), None);
        let exe_dir = exe.parent().unwrap().to_path_buf();
        assert_eq!(service.resolve_python_executable(&exe_dir), None);
        assert_eq!(
            service.read_venv_prompt(&exe).as_deref(),
            Some("My Project")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn venv_dir_name_reads_root_folder() {
        let dir = temp_dir("dirname");
        let venv = dir.join("my-project-venv");
        let exe = create_fake_venv(&venv, "home = /usr/bin\nversion_info = 3.13.0\n");
        assert_eq!(venv_dir_name(&exe).as_deref(), Some("my-project-venv"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_venv_prompt_handles_quotes_case_and_missing_prompt() {
        let dir = temp_dir("prompt");
        let service = PythonEnvService::new(dir.join("envtoys.db"));

        let venv = dir.join("venv2");
        let exe = create_fake_venv(&venv, "  Prompt = \"Quote Venv\"\nhome = /usr/bin\n");
        assert_eq!(service.read_venv_prompt(&exe).as_deref(), Some("Quote Venv"));

        fs::write(venv.join("pyvenv.cfg"), "prompt = ''\n").unwrap();
        assert_eq!(service.read_venv_prompt(&exe), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_hash_matches_java_hash_code_and_ignores_case() {
        assert_eq!(stable_path_hash("hello"), 99_162_322);
        assert_eq!(stable_path_hash("HELLO"), 99_162_322);
        assert_eq!(auto_id("hello"), "auto-99162322");
    }

    #[test]
    fn parse_python_version_prefers_stdout_and_strips_prefix() {
        let ok = CommandOutput {
            command: vec![],
            exit_code: Some(0),
            stdout: "Python 3.12.4\r\n".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_python_version(&ok), "3.12.4");

        let stderr_only = CommandOutput {
            command: vec![],
            exit_code: Some(0),
            stdout: "  \n".into(),
            stderr: "Python 3.11.9\n".into(),
            timed_out: false,
        };
        assert_eq!(parse_python_version(&stderr_only), "3.11.9");
        assert_eq!(pick_output("", "  err detail \n"), "err detail");
        let _ = fs::remove_dir_all(&temp_dir("cleanup"));
    }
}
