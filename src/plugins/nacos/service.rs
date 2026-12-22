//! Nacos 服务层：WinSW 命令封装、zip 解压、版本解析与 xml 生成。
//!
//! 命令一律经 `core::command::run_command_with_timeout` 直传子进程（无 shell），
//! 失败时把 stderr/stdout 如实带回；状态解析只做保守匹配，识别不出标 `Unknown`。

use std::fs;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zip::ZipArchive;

use crate::core::command::{CommandOutput, run_command_with_timeout, spawn_detached};
use crate::plugins::nacos::config_service::NacosConfig;
use crate::plugins::nacos::models::{NacosInstance, ServiceStatus};
use crate::plugins::nacos::store::NacosStore;

/// WinSW 命令超时（安装 / 卸载给 90 秒，状态查询 15 秒）。
const INSTALL_TIMEOUT: Duration = Duration::from_secs(90);
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Default)]
pub struct NacosService {
    store: NacosStore,
}

impl NacosService {
    pub fn new(store: NacosStore) -> Self {
        Self { store }
    }

    /// 从数据库读取全部实例，并对每条记录实时查询 WinSW 状态刷新展示。
    pub fn list_instances(&self, cfg: &NacosConfig) -> Vec<NacosInstance> {
        let mut instances = self.store.list();
        for inst in instances.iter_mut() {
            let output = self.run_winsw(cfg, "status", &inst.xml_path, STATUS_TIMEOUT);
            let (status, detail) = parse_status(&output);
            inst.status = status;
            inst.status_detail = detail;
        }
        instances.sort_by(|a, b| a.version.cmp(&b.version));
        instances
    }

    /// 部署一个离线 nacos zip：解压 → 生成 WinSW xml → 安装服务。
    ///
    /// 成功返回新实例；失败时命令输出透传，不编造成功。解压出的本地目录在
    /// 安装失败时保留，便于排查（与「删除」操作区分）。
    pub fn deploy(&self, cfg: &NacosConfig, zip_path: &Path) -> Result<NacosInstance, String> {
        if let Some(missing) = cfg.missing_required() {
            return Err(missing.to_string());
        }
        if !zip_path.is_file() {
            return Err("选择的压缩包不存在".to_string());
        }

        let archive_file = fs::File::open(zip_path).map_err(|e| format!("打开压缩包失败: {e}"))?;
        let mut archive =
            ZipArchive::new(archive_file).map_err(|e| format!("读取压缩包失败: {e}"))?;

        let zip_name = zip_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let top_dir = common_top_dir(&archive);

        // 版本号：优先 zip 文件名，其次解压顶层目录名；都解析不出时兜底为目录名。
        let version = parse_version(zip_name)
            .or_else(|| top_dir.as_deref().and_then(parse_version))
            .unwrap_or_else(|| top_dir.clone().unwrap_or_else(|| "unknown".to_string()));
        let service_id = service_id_for(&version);

        // 部署前校验：同版本（服务 id 一致）已存在则禁止重复部署，不解压 / 不写 xml / 不 install。
        if self.store.exists(&service_id) {
            return Err(format!("该版本 {version} 已部署，请勿重复部署"));
        }

        let target_dir = target_dir_for(&cfg.deploy_root_path(), &version);
        let strip_top = top_dir.as_deref();
        extract_zip(&mut archive, &target_dir, strip_top)?;
        write_auth_config(&target_dir, cfg)?;
        tracing::info!(
            version = %version,
            service_id = %service_id,
            dir = %target_dir.display(),
            "nacos package extracted to version dir"
        );

        let xml = generate_xml(cfg, &version, &target_dir);
        let xml_path = xml_path_for(&target_dir);
        fs::write(&xml_path, xml).map_err(|e| format!("写入服务配置 xml 失败: {e}"))?;

        let install = self.run_winsw(cfg, "install", &xml_path.to_string_lossy(), INSTALL_TIMEOUT);
        if !install.success() {
            return Err(format!("WinSW 安装失败：{}", first_line(&install.summary())));
        }

        let status_out = self.run_winsw(cfg, "status", &xml_path.to_string_lossy(), STATUS_TIMEOUT);
        let (status, detail) = parse_status(&status_out);

        let instance = NacosInstance {
            service_id,
            version,
            service_name: "NacosService".to_string(),
            install_dir: target_dir.to_string_lossy().into_owned(),
            xml_path: xml_path.to_string_lossy().into_owned(),
            source_zip: zip_name.to_string(),
            status,
            status_detail: detail,
            created_at: now_epoch_secs(),
        };
        self.store
            .upsert(&instance)
            .map_err(|e| format!("保存实例记录失败: {e}"))?;

        Ok(instance)
    }

    /// 启动服务：`<WinSW.exe> start <xml路径> --no-wait`。
    ///
    /// fire-and-forget：拉起子进程后立即返回，不等 CLI 收尾；服务是否到位由
    /// 面板轮询 status 收敛。返回 spawn 是否成功，不收集退出码 / 输出。
    pub fn start(&self, cfg: &NacosConfig, xml_path: &str) -> bool {
        spawn_detached(cfg.winsw_exe(), &action_args("start", xml_path), &[])
    }

    /// 停止服务：`<WinSW.exe> stop <xml路径> --no-wait`。
    pub fn stop(&self, cfg: &NacosConfig, xml_path: &str) -> bool {
        spawn_detached(cfg.winsw_exe(), &action_args("stop", xml_path), &[])
    }

    /// 卸载服务：`<WinSW.exe> uninstall <xml路径>`（走 WinSW 注册表里移除，本地文件保留）。
    pub fn uninstall(&self, cfg: &NacosConfig, xml_path: &str) -> CommandOutput {
        self.run_winsw(cfg, "uninstall", xml_path, ACTION_TIMEOUT)
    }

    /// 删除实例：先尽力走 WinSW 卸载，再移除本地部署目录与 xml。
    ///
    /// 本地文件全部清理后才删除 DB 记录；若目录 / xml 仍残留，保留 DB 记录并返回错误，
    /// 便于重试，不编造删除成功。
    pub fn delete_local(&self, cfg: &NacosConfig, instance: &NacosInstance) -> Result<(), String> {
        if instance.xml_path.trim().is_empty() {
            return Err("缺少 WinSW 配置文件路径".to_string());
        }
        let uninstall = self.uninstall(cfg, &instance.xml_path);
        let mut errs: Vec<String> = Vec::new();
        if !uninstall.success() {
            errs.push(format!("卸载服务: {}", first_line(&uninstall.summary())));
        }

        let dir = PathBuf::from(&instance.install_dir);
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        let xml = PathBuf::from(&instance.xml_path);
        if xml.exists() {
            let _ = fs::remove_file(&xml);
        }

        if dir.exists() {
            errs.push("部署目录未能删除".to_string());
        }
        if xml.exists() {
            errs.push("服务配置 xml 未能删除".to_string());
        }

        if errs.is_empty() {
            self.store
                .remove(&instance.service_id)
                .map_err(|e| format!("删除数据库记录: {e}"))?;
            Ok(())
        } else {
            Err(errs.join("；"))
        }
    }

    /// 执行一条 WinSW 命令；该版本 WinSW 全部子命令都接配置 xml 路径。
    fn run_winsw(
        &self,
        cfg: &NacosConfig,
        cmd: &str,
        target: &str,
        timeout: Duration,
    ) -> CommandOutput {
        run_command_with_timeout(cfg.winsw_exe(), &[cmd, target], &[], timeout)
    }

    /// 查询单个实例当前状态；status 命令经统一封装，输出与退出码由命令层记录。
    pub fn check_status(&self, cfg: &NacosConfig, xml_path: &str) -> (ServiceStatus, String) {
        let output = self.run_winsw(cfg, "status", xml_path, STATUS_TIMEOUT);
        parse_status(&output)
    }
}

/// start/stop 的命令参数：附加 `--no-wait`，不等服务真正到位，终态交给面板轮询。
pub(crate) fn action_args<'a>(cmd: &'a str, target: &'a str) -> Vec<&'a str> {
    vec![cmd, target, "--no-wait"]
}

/// 从文件名 / 目录名中解析版本号；识别不出返回 `None`。
///
/// 主命名 `nacos-server-<version>.zip`，兼容 `nacos-<version>.zip`、`nacos-3.2.0.tar.gz`
/// 等形态：先去压缩后缀与 `nacos-server-` / `nacos-` 前缀，再从首个数字开始
/// 截取版本片段，要求含 `.`；前缀本身不会被误当版本。
pub(crate) fn parse_version(name: &str) -> Option<String> {
    let mut trimmed = name.trim();
    for suffix in [".zip", ".tar.gz", ".tar"] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            trimmed = stripped;
        }
    }
    for prefix in ["nacos-server-", "nacos-"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            trimmed = rest;
        }
    }

    let chunk = trimmed.split([' ', '/', '\\']).next()?;
    let start = chunk.find(|c: char| c.is_ascii_digit())?;
    let rest = &chunk[start..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();

    if token.contains('.') {
        Some(token.trim_matches(|c: char| c == '-' || c == '_').to_string())
    } else {
        None
    }
}

/// 由版本号生成 WinSW 服务 id：`nacos-<版本>`；非法字符收敛为 `-`。
pub(crate) fn service_id_for(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("nacos-{cleaned}")
}

/// 版本部署目录：`<部署根>/nacos/nacos-<版本>`。
pub(crate) fn target_dir_for(root: &Path, version: &str) -> PathBuf {
    root.join("nacos").join(service_id_for(version))
}

/// 生成部署目录旁的 xml 路径：`<安装目录>.xml`。
pub(crate) fn xml_path_for(install_dir: &Path) -> PathBuf {
    let Some(name) = install_dir.file_name() else {
        return install_dir.join("service.xml");
    };
    let mut xml_name = name.to_os_string();
    xml_name.push(".xml");
    match install_dir.parent() {
        Some(parent) => parent.join(&xml_name),
        None => PathBuf::from(&xml_name),
    }
}

/// 部署前把鉴权三项写入 `conf/application.properties`：
/// 已存在同名活动键则原地替换值，不存在则追加；注释行与其他键保持不动。
fn write_auth_config(install_dir: &Path, cfg: &NacosConfig) -> Result<(), String> {
    let conf_path = install_dir.join("conf").join("application.properties");
    let existing = fs::read_to_string(&conf_path).map_err(|e| format!("读取服务配置文件失败: {e}"))?;

    let entries: [(&str, &str); 3] = [
        ("nacos.core.auth.server.identity.key", cfg.auth_identity_key.trim()),
        ("nacos.core.auth.server.identity.value", cfg.auth_identity_value.trim()),
        (
            "nacos.plugin.auth.nacos.token.secret.key",
            cfg.auth_token_secret.trim(),
        ),
    ];

    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let mut present = [false; 3];

    for line in lines.iter_mut() {
        let trimmed = line.trim_start().to_string();
        if trimmed.starts_with('#') {
            continue;
        }
        for (i, (key, _)) in entries.iter().enumerate() {
            if let Some(rest) = trimmed.strip_prefix(key) {
                if rest.starts_with('=') {
                    *line = format!("{key}={value}", key = key, value = entries[i].1);
                    present[i] = true;
                }
            }
        }
    }

    for (i, (key, value)) in entries.iter().enumerate() {
        if !present[i] {
            lines.push(format!("{key}={value}"));
        }
    }

    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    fs::write(&conf_path, out).map_err(|e| format!("写入鉴权配置失败: {e}"))?;
    Ok(())
}

/// 生成 WinSW 服务配置 xml；文本值做 XML 转义，路径含空格 / 特殊字符安全写入。
pub(crate) fn generate_xml(cfg: &NacosConfig, version: &str, install_dir: &Path) -> String {
    let service_id = service_id_for(version);
    let workdir = install_dir.to_string_lossy();
    let log_dir = install_dir.join("logs");
    let logpath = log_dir.to_string_lossy();

    format!(
        concat!(
            "<service>\n",
            "  <id>{id}</id>\n",
            "  <name>NacosService</name>\n",
            "  <description>Nacos 服务</description>\n",
            "  <env name=\"JAVA_HOME\" value=\"{java_home}\"/>\n",
            "  <executable>bin\\startup.cmd</executable>\n",
            "  <arguments>-m standalone</arguments>\n",
            "  <workingdirectory>{workdir}</workingdirectory>\n",
            "  <logpath>{logpath}</logpath>\n",
            "  <logmode>roll</logmode>\n",
            "  <startmode>Automatic</startmode>\n",
            "</service>"
        ),
        id = escape_xml(&service_id),
        java_home = escape_xml(cfg.java_home()),
        workdir = escape_xml(&workdir),
        logpath = escape_xml(&logpath),
    )
}

/// XML 文本转义：`& < > " '`。
fn escape_xml(text: &str) -> String {    text.chars()
        .flat_map(|ch| match ch {
            '&' => "&amp;".chars().collect(),
            '<' => "&lt;".chars().collect(),
            '>' => "&gt;".chars().collect(),
            '"' => "&quot;".chars().collect(),
            '\'' => "&apos;".chars().collect(),
            other => vec![other],
        })
        .collect()
}

/// 解析 WinSW status 输出：保守关键词匹配。
///
/// 过渡态先判（`starting` / `stopping`），再判运行 / 停止，避免 `Active (starting)`
/// 里的 `active` 被误判成 Running；其余（含空输出、未识别文本）一律标 `Unknown`，
/// 不按退出码臆断。`NonExistent` 等未注册情形并入 Unknown，原始文本留 status_detail。
fn parse_status(output: &CommandOutput) -> (ServiceStatus, String) {
    let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    let text = text.trim().to_string();
    let lower = text.to_lowercase();
    let status = if lower.contains("starting") {
        ServiceStatus::Starting
    } else if lower.contains("stopping") {
        ServiceStatus::Stopping
    } else if lower.contains("stopped") || lower.contains("inactive") {
        ServiceStatus::Stopped
    } else if lower.contains("active")
        || lower.contains("running")
        || lower.contains("started")
    {
        ServiceStatus::Running
    } else {
        ServiceStatus::Unknown
    };
    (status, text)
}

/// 压缩包内是否所有条目共享同一个顶层目录；返回该目录名。
fn common_top_dir<R: Read + Seek>(archive: &ZipArchive<R>) -> Option<String> {
    let mut top: Option<String> = None;
    for name in archive.file_names() {
        let first = name.split(|c: char| c == '/' || c == '\\').next()?;
        if first.is_empty() || first == ".." {
            continue;
        }
        match &top {
            None => top = Some(first.to_string()),
            Some(existing) if existing != first => return None,
            Some(_) => {}
        }
    }
    top
}

/// 解压 zip 到目标目录；`strip_top` 为压缩包公共顶层目录名时剥离该前缀。
/// 拒绝 `..` 路径穿越，目录 / 文件分别落盘。
fn extract_zip<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    target_dir: &Path,
    strip_top: Option<&str>,
) -> Result<(), String> {
    fs::create_dir_all(target_dir).map_err(|e| format!("创建部署目录失败: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("读取压缩条目失败: {e}"))?;
        let rel_name = match strip_top {
            Some(top) => strip_top_prefix(entry.name(), top),
            None => entry.name(),
        };
        if rel_name.is_empty() {
            continue;
        }
        let rel = sanitize_entry(rel_name)?;
        let out_path = target_dir.join(&rel);

        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("创建目录失败: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {e}"))?;
            }
            let mut out = fs::File::create(&out_path).map_err(|e| format!("写入文件失败: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("解压文件失败: {e}"))?;
        }
    }
    Ok(())
}

/// 剥离压缩条目顶层目录前缀（兼容 `/` 与 `\` 分隔符）。
fn strip_top_prefix<'a>(name: &'a str, top: &str) -> &'a str {
    let forward = format!("{top}/");
    let back = format!("{top}\\");
    if let Some(rest) = name.strip_prefix(&forward) {
        rest
    } else if let Some(rest) = name.strip_prefix(&back) {
        rest
    } else {
        name
    }
}

/// 校验 zip 条目相对路径：拒绝绝对路径与 `..` 穿越；返回安全的相对路径。
fn sanitize_entry(name: &str) -> Result<PathBuf, String> {
    let cleaned = name.replace('\\', "/");
    let mut rel = PathBuf::new();
    for component in cleaned.split('/') {
        match component {
            "" | "." => {}
            ".." => return Err(format!("压缩包包含非法路径条目: {name}")),
            other => rel.push(other),
        }
    }
    if rel.as_os_str().is_empty() {
        Err(format!("压缩包包含空路径条目: {name}"))
    } else {
        Ok(rel)
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

/// 当前时间 epoch 秒；取不到回落 0。
fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::service_config::ServiceConfig;
    use crate::plugins::nacos::config_service::NacosConfig;
    use std::env;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-nacos-svc-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parse_version_extracts_semver_from_names() {
        assert_eq!(parse_version("nacos-3.3.1.zip").as_deref(), Some("3.3.1"));
        assert_eq!(parse_version("nacos-server-3.3.1.zip").as_deref(), Some("3.3.1"));
        assert_eq!(parse_version("nacos-server-3.3.1").as_deref(), Some("3.3.1"));
        assert_eq!(parse_version("nacos-3.2.0.tar.gz").as_deref(), Some("3.2.0"));
        assert_eq!(
            parse_version("nacos-2.3.2-alibaba.zip").as_deref(),
            Some("2.3.2-alibaba")
        );
        assert_eq!(
            parse_version("nacos-server-2.3.2-alibaba.zip").as_deref(),
            Some("2.3.2-alibaba")
        );
        assert_eq!(parse_version("unknown.zip"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("nacos-server.zip"), None);
    }

    #[test]
    fn service_id_normalizes_version() {
        assert_eq!(service_id_for("3.3.1"), "nacos-3.3.1");
        assert_eq!(service_id_for("2.3.2-alibaba"), "nacos-2.3.2-alibaba");
        assert_eq!(service_id_for("JDK 21"), "nacos-jdk-21");
    }

    #[test]
    fn action_args_attach_no_wait_for_start_stop() {
        let xml = "D:/EnvToys/apps/nacos/nacos-3.3.1.xml";
        assert_eq!(
            action_args("start", xml),
            vec!["start", xml, "--no-wait"]
        );
        assert_eq!(
            action_args("stop", xml),
            vec!["stop", xml, "--no-wait"]
        );
    }

    #[test]
    fn detached_start_stop_report_spawn_failure_for_missing_binary() {
        let dir = temp_dir("detached-missing");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store);
        let mut cfg = test_config(&dir);
        cfg.service.winsw_exe = "envtoys-definitely-missing-binary-xyz".into();
        let xml = dir.join("nacos/nacos-3.3.1.xml").to_string_lossy().into_owned();

        assert!(!service.start(&cfg, &xml));
        assert!(!service.stop(&cfg, &xml));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_local_rejects_missing_xml_path() {
        let dir = temp_dir("delete-no-xml");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store);
        let instance = NacosInstance {
            service_id: "nacos-3.3.1".into(),
            install_dir: dir.join("nacos/nacos-3.3.1").to_string_lossy().into_owned(),
            xml_path: String::new(),
            ..Default::default()
        };
        let err = service
            .delete_local(&test_config(&dir), &instance)
            .expect_err("缺少 xml 路径应报错");
        assert!(err.contains("WinSW 配置文件路径"), "message: {err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn xml_path_is_sibling_with_xml_suffix() {
        let dir = PathBuf::from("D:/Apps/nacos/nacos-server-3.3.1");
        assert_eq!(
            xml_path_for(&dir),
            PathBuf::from("D:/Apps/nacos/nacos-server-3.3.1.xml")
        );
    }

    #[test]
    fn generate_xml_escapes_special_chars_and_keeps_layout() {
        let cfg = NacosConfig {
            service: ServiceConfig {
                deploy_root: "D:/Apps/nacos".into(),
                winsw_exe: "D:/Tools/WinSW.exe".into(),
                java_home: "D:\\Users\\byteman\\.jdks\\jdk-21".into(),
            },
            ..Default::default()
        };
        let install_dir = PathBuf::from("D:/Apps/nacos/nacos-server-3.3.1");
        let xml = generate_xml(&cfg, "3.3.1", &install_dir);

        assert!(xml.contains("<id>nacos-3.3.1</id>"));
        assert!(xml.contains("<name>NacosService</name>"));
        assert!(xml.contains("<description>Nacos 服务</description>"));
        assert!(xml.contains("bin\\startup.cmd"));
        assert!(xml.contains("<arguments>-m standalone</arguments>"));
        assert!(xml.contains("<startmode>Automatic</startmode>"));
        assert!(xml.contains("<logmode>roll</logmode>"));
        assert!(xml.contains("D:/Apps/nacos/nacos-server-3.3.1"));
        assert!(xml.contains(r"D:\Users\byteman\.jdks\jdk-21"));

        // 特殊字符转义
        let special = NacosConfig {
            service: ServiceConfig {
                deploy_root: String::new(),
                winsw_exe: String::new(),
                java_home: "C:\\JDK\\path & \"quoted\" <tag>".into(),
            },
            ..Default::default()
        };
        let xml = generate_xml(&special, "1.0.0", &install_dir);
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&quot;"));
        assert!(xml.contains("&lt;tag&gt;"));
        assert!(!xml.contains("\"quoted\" <tag>"));
    }

    #[test]
    fn parse_status_classifies_output_conservatively() {
        let active = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: "Active (running)".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&active).0, ServiceStatus::Running);

        let started = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: "Started".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&started).0, ServiceStatus::Running);

        let stopped = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(1),
            stdout: "Stopped".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&stopped).0, ServiceStatus::Stopped);

        let inactive = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(1),
            stdout: "Inactive".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&inactive).0, ServiceStatus::Stopped);

        // 实机输出 `Inactive (stopped)`：stopped/inactive 子串不应落到 Stopping/Unknown。
        let stopped_full = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: "Inactive (stopped)".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&stopped_full).0, ServiceStatus::Stopped);

        let unknown = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "service not found".into(),
            timed_out: false,
        };
        assert_eq!(parse_status(&unknown).0, ServiceStatus::Unknown);
        assert!(parse_status(&unknown).1.contains("service not found"));

        let empty = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&empty).0, ServiceStatus::Unknown);

        // 中间态：先于 active 识别，避免 "starting" 被误判 Running。
        let starting = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: "Active (starting)".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&starting).0, ServiceStatus::Starting);

        let stopping = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(0),
            stdout: "Active (stopping)".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&stopping).0, ServiceStatus::Stopping);

        // NonExistent 并入 Unknown。
        let nonexistent = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(1),
            stdout: "NonExistent".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&nonexistent).0, ServiceStatus::Unknown);
    }

    #[test]
    fn sanitize_entry_rejects_traversal() {
        assert!(sanitize_entry("../etc/passwd").is_err());
        assert!(sanitize_entry("a/../../b").is_err());
        let ok = sanitize_entry("nacos-server-3.3.1/bin/startup.cmd").expect("valid");
        assert_eq!(
            ok,
            PathBuf::from("nacos-server-3.3.1/bin/startup.cmd")
        );
    }

    #[test]
    fn target_dir_for_uses_nacos_version_layout() {
        let root = PathBuf::from("D:/EnvToys/apps");
        assert_eq!(
            target_dir_for(&root, "3.3.1"),
            PathBuf::from("D:/EnvToys/apps/nacos/nacos-3.3.1")
        );
    }

    fn make_minimal_zip(dir: &Path, name: &str) -> PathBuf {
        let zip_path = dir.join(name);
        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer
            .start_file("nacos/bin/startup.cmd", options)
            .expect("start file");
        writer.write_all(b"@echo off").expect("write");
        writer.finish().expect("finish zip");
        zip_path
    }

    fn test_config(root: &Path) -> NacosConfig {
        NacosConfig {
            service: ServiceConfig {
                deploy_root: root.to_string_lossy().into_owned(),
                winsw_exe: "winsw.exe".into(),
                java_home: "C:\\jdk".into(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn deploy_blocked_when_version_already_installed() {
        let dir = temp_dir("deploy-dup");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store);
        let seeded = NacosInstance {
            service_id: "nacos-3.3.1".into(),
            version: "3.3.1".into(),
            service_name: "NacosService".into(),
            install_dir: dir.join("nacos/nacos-3.3.1").to_string_lossy().into_owned(),
            xml_path: dir.join("nacos/nacos-3.3.1.xml").to_string_lossy().into_owned(),
            source_zip: "nacos-server-3.3.1.zip".into(),
            status: ServiceStatus::Unknown,
            status_detail: String::new(),
            created_at: 0,
        };
        service.store.upsert(&seeded).expect("seed record");

        let zip_path = make_minimal_zip(&dir, "nacos-server-3.3.1.zip");
        let err = service
            .deploy(&test_config(&dir), &zip_path)
            .expect_err("同版本应被拦截");
        assert!(err.contains("已部署"), "message: {err}");
        assert_eq!(service.store.list().len(), 1, "拦截后不得落第二条记录");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deploy_gate_passes_when_no_existing_record() {
        let dir = temp_dir("deploy-fresh");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store);
        assert!(!service.store.exists("nacos-3.3.1"));

        let zip_path = make_minimal_zip(&dir, "nacos-server-3.3.1.zip");
        let result = service.deploy(&test_config(&dir), &zip_path);
        // 门禁已放行；winsw 不可用导致后续 install 失败属预期，且不得报重复部署。
        assert!(result.is_err());
        assert!(!result.unwrap_err().contains("已部署"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_auth_config_replaces_active_and_appends_missing() {
        let dir = temp_dir("auth-conf");
        let conf_dir = dir.join("conf");
        fs::create_dir_all(&conf_dir).expect("create conf");
        let conf = conf_dir.join("application.properties");
        fs::write(
            &conf,
            concat!(
                "nacos.core.auth.enabled=true\n",
                "nacos.core.auth.server.identity.key=old-key\n",
                "#nacos.plugin.auth.nacos.token.secret.key=old-commented\n"
            ),
        )
        .expect("write");

        let cfg = NacosConfig {
            service: ServiceConfig::default(),
            auth_identity_key: "my-key".into(),
            auth_identity_value: "my-value".into(),
            auth_token_secret: "c2VjcmV0MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0NTY3ODk=".into(),
        };
        write_auth_config(&dir, &cfg).expect("write auth");

        let text = fs::read_to_string(&conf).expect("read");
        assert!(text.contains("nacos.core.auth.server.identity.key=my-key"));
        assert!(text.contains("nacos.core.auth.server.identity.value=my-value"));
        assert!(text.contains("nacos.plugin.auth.nacos.token.secret.key=c2Vj"));
        // 注释行原样保留
        assert!(text.contains("#nacos.plugin.auth.nacos.token.secret.key=old-commented"));
        // 旧活动值被替换
        assert!(!text.contains("identity.key=old-key"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_strips_common_top_dir() {
        let dir = temp_dir("extract-top");
        let zip_path = dir.join("nacos-3.3.1.zip");

        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer
            .start_file("nacos-server-3.3.1/bin/startup.cmd", options)
            .expect("start file");
        writer.write_all(b"@echo off").expect("write");
        writer
            .start_file("nacos-server-3.3.1/conf/application.properties", options)
            .expect("start conf");
        writer.write_all(b"server.port=8848").expect("write");
        writer.finish().expect("finish zip");

        let archive_file = fs::File::open(&zip_path).expect("open");
        let mut archive = ZipArchive::new(archive_file).expect("archive");
        let top = common_top_dir(&archive).expect("common top dir");

        let target = target_dir_for(&dir, "3.3.1");
        extract_zip(&mut archive, &target, Some(&top)).expect("extract");

        assert!(target.join("bin/startup.cmd").is_file());
        assert!(target.join("conf/application.properties").is_file());
        // 顶层目录已被规整，不再多嵌套一层 nacos-server-3.3.1。
        assert!(!target.join("nacos-server-3.3.1/bin/startup.cmd").exists());
        let conf = fs::read_to_string(target.join("conf/application.properties")).expect("read");
        assert!(conf.contains("8848"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_strips_nacos_top_dir() {
        let dir = temp_dir("extract-nacos-top");
        let zip_path = dir.join("nacos-3.3.1.zip");

        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer
            .start_file("nacos/bin/startup.cmd", options)
            .expect("start file");
        writer.write_all(b"@echo off").expect("write");
        writer
            .start_file("nacos/conf/application.properties", options)
            .expect("start conf");
        writer.write_all(b"server.port=8848").expect("write");
        writer.finish().expect("finish zip");

        let archive_file = fs::File::open(&zip_path).expect("open");
        let mut archive = ZipArchive::new(archive_file).expect("archive");
        let top = common_top_dir(&archive).expect("common top dir");
        assert_eq!(top, "nacos");

        let target = target_dir_for(&dir, "3.3.1");
        extract_zip(&mut archive, &target, Some(&top)).expect("extract");

        // 目标目录下一层直接是 bin/、conf/，不再多嵌一层 nacos/。
        assert!(target.join("bin/startup.cmd").is_file());
        assert!(target.join("conf/application.properties").is_file());
        assert!(!target.join("nacos/bin/startup.cmd").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_flat_archive_lands_in_version_dir() {
        let dir = temp_dir("extract-flat");
        let zip_path = dir.join("nacos-3.3.1.zip");

        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer
            .start_file("bin/startup.cmd", options)
            .expect("start file");
        writer.write_all(b"@echo off").expect("write");
        writer
            .start_file("conf/application.properties", options)
            .expect("start conf");
        writer.write_all(b"server.port=8848").expect("write");
        writer.finish().expect("finish zip");

        let archive_file = fs::File::open(&zip_path).expect("open");
        let mut archive = ZipArchive::new(archive_file).expect("archive");
        assert_eq!(common_top_dir(&archive), None);

        let target = target_dir_for(&dir, "3.3.1");
        extract_zip(&mut archive, &target, None).expect("extract");

        assert!(target.join("bin/startup.cmd").is_file());
        assert!(target.join("conf/application.properties").is_file());
        let _ = fs::remove_dir_all(&dir);
    }
}
