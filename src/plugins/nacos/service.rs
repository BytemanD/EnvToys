//! Nacos 服务层：WinSW 命令封装、zip 解压、版本解析与 xml 生成。
//!
//! 命令一律经 `core::command::run_command_with_timeout` 直传子进程（无 shell），
//! 失败时把 stderr/stdout 如实带回；状态解析只做保守匹配，识别不出标 `Unknown`。

use std::fs;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

pub(crate) use crate::core::archive::{common_top_dir, extract_zip, remove_dir_tree};
use crate::core::command::{CommandOutput, spawn_detached};
pub(crate) use crate::core::winsw::{
    ACTION_TIMEOUT, INSTALL_TIMEOUT, STATUS_TIMEOUT, action_args, escape_xml, failed_output,
    first_line, is_not_installed, now_epoch_secs, parse_status, probe_service_status, run_winsw,
    uninstall_service, xml_path_for,
};
use crate::plugins::nacos::config_service::NacosConfig;
use crate::plugins::nacos::models::{NacosInstance, ServiceStatus};
use crate::plugins::nacos::store::NacosStore;

#[derive(Debug, Clone, Default)]
pub struct NacosService {
    store: NacosStore,
}

impl NacosService {
    pub fn new(store: NacosStore) -> Self {
        Self { store }
    }

    /// 对账并刷新全部实例：并发探测各实例的真实服务状态（WinSW status + SCM 兜底），
    /// 与数据库快照不一致时回写数据库，修复应用记录与系统实际状态长期不一致的问题。
    pub fn list_instances(&self, cfg: &NacosConfig) -> Vec<NacosInstance> {
        let mut instances = self.store.list();
        if instances.is_empty() {
            return instances;
        }
        let winsw_exe = cfg.winsw_exe();
        let results: Vec<(ServiceStatus, String)> = std::thread::scope(|scope| {
            let handles: Vec<_> = instances
                .iter()
                .map(|inst| {
                    let winsw_exe = winsw_exe.clone();
                    let service_id = inst.service_id.clone();
                    let xml_path = inst.xml_path.clone();
                    scope.spawn(move || {
                        probe_service_status(&winsw_exe, &service_id, &xml_path)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|_| (ServiceStatus::Unknown, "状态查询线程异常".to_string()))
                })
                .collect()
        });
        for (inst, (status, detail)) in instances.iter_mut().zip(results) {
            if inst.status != status || inst.status_detail != detail {
                // 对账回写：数据库快照与系统实际状态保持一致。
                let _ = self.store.update_status(&inst.service_id, status, &detail);
            }
            inst.status = status;
            inst.status_detail = detail;
        }
        instances.sort_by(|a, b| a.version.cmp(&b.version));
        instances
    }

    /// 部署一个离线 nacos zip：解压 → 写鉴权配置 → 生成 WinSW xml → 安装服务。
    ///
    /// 成功返回新实例；任一步失败都会清理残留目录 / xml，便于重试且不留孤儿文件。
    pub fn deploy(&self, cfg: &NacosConfig, zip_path: &Path) -> Result<NacosInstance, String> {
        if let Err(err) = cfg.ensure_winsw() {
            return Err(err);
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
        if let Err(err) = extract_zip(&mut archive, &target_dir, strip_top) {
            let _ = remove_dir_tree(&target_dir);
            return Err(err);
        }

        let result = self.finish_deploy(cfg, &service_id, &version, &target_dir, zip_name);
        if result.is_err() {
            // 任一步失败都清理残留目录 / xml，便于重试且不留孤儿文件。
            self.cleanup_failed_deploy(&target_dir);
        }
        result
    }

    /// 部署收尾：写鉴权配置 → 生成 xml → install → 查询状态 → 落库。
    ///
    /// 任一步失败直接返回错误，由 [`Self::deploy`] 统一清理残留。
    fn finish_deploy(
        &self,
        cfg: &NacosConfig,
        service_id: &str,
        version: &str,
        target_dir: &Path,
        source_zip: &str,
    ) -> Result<NacosInstance, String> {
        write_auth_config(target_dir, cfg)?;
        tracing::info!(
            version = %version,
            service_id = %service_id,
            dir = %target_dir.display(),
            "nacos package extracted to version dir"
        );

        let xml = generate_xml(cfg, version, target_dir);
        let xml_path = xml_path_for(target_dir);
        fs::write(&xml_path, xml).map_err(|e| format!("写入服务配置 xml 失败: {e}"))?;

        let install = run_winsw(
            &cfg.winsw_exe(),
            "install",
            &xml_path.to_string_lossy(),
            INSTALL_TIMEOUT,
        );
        if !install.success() {
            return Err(format!("WinSW 安装失败：{}", first_line(&install.summary())));
        }

        let status_out = run_winsw(
            &cfg.winsw_exe(),
            "status",
            &xml_path.to_string_lossy(),
            STATUS_TIMEOUT,
        );
        let (status, detail) = parse_status(&status_out);

        let instance = NacosInstance {
            service_id: service_id.to_string(),
            version: version.to_string(),
            service_name: "NacosService".to_string(),
            install_dir: target_dir.to_string_lossy().into_owned(),
            xml_path: xml_path.to_string_lossy().into_owned(),
            source_zip: source_zip.to_string(),
            status,
            status_detail: detail,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&instance).map_err(|e| {
            // 服务已注册但记录落库失败：回滚刚注册的服务，避免留下无记录的孤儿服务。
            let _ = run_winsw(
                &cfg.winsw_exe(),
                "uninstall",
                &xml_path.to_string_lossy(),
                ACTION_TIMEOUT,
            );
            format!("保存实例记录失败: {e}")
        })?;

        Ok(instance)
    }

    /// 失败部署清理：删除残留的 xml 与部署目录。
    ///
    /// 不主动卸载服务：install 失败可能是同名服务已存在（非本次创建），误卸载会破坏既有服务；
    /// 仅对本次已成功注册但落库失败的场景在 [`Self::finish_deploy`] 内定向回滚。
    fn cleanup_failed_deploy(&self, target_dir: &Path) {
        let xml_path = xml_path_for(target_dir);
        if xml_path.is_file() {
            let _ = fs::remove_file(&xml_path);
        }
        let _ = remove_dir_tree(target_dir);
    }

    /// 启动服务：`<WinSW.exe> start <xml路径> --no-wait`。
    ///
    /// fire-and-forget：拉起子进程后立即返回，不等 CLI 收尾；服务是否到位由
    /// 面板轮询 status 收敛。返回 spawn 是否成功，不收集退出码 / 输出。
    pub fn start(&self, cfg: &NacosConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("start", xml_path), &[])
    }

    /// 停止服务：`<WinSW.exe> stop <xml路径> --no-wait`。
    pub fn stop(&self, cfg: &NacosConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("stop", xml_path), &[])
    }

    /// 重新安装服务：`<WinSW.exe> install <xml路径>`（复用现有部署目录与配置，不重新解压）。
    ///
    /// 自愈：xml 丢失但部署目录仍在时按实例记录重新生成 xml，保证「安装」可用；
    /// 部署目录已被删除则明确报错，引导删除记录后重新部署。
    pub fn install(&self, cfg: &NacosConfig, instance: &NacosInstance) -> CommandOutput {
        // WinSW 缺失时兜底下载，避免「重新安装」因存储目录被清理而直接失败。
        if let Err(err) = cfg.ensure_winsw() {
            return failed_output(&cfg.winsw_exe(), "install", &instance.xml_path, err);
        }
        let install_dir = PathBuf::from(&instance.install_dir);
        if !install_dir.is_dir() {
            return failed_output(
                &cfg.winsw_exe(),
                "install",
                &instance.xml_path,
                format!("部署目录不存在：{}，请删除该实例后重新部署", instance.install_dir),
            );
        }
        let xml_path = if instance.xml_path.trim().is_empty() {
            xml_path_for(&install_dir)
        } else {
            PathBuf::from(&instance.xml_path)
        };
        if !xml_path.is_file() {
            let xml = generate_xml(cfg, &instance.version, &install_dir);
            if let Err(err) = fs::write(&xml_path, xml) {
                return failed_output(
                    &cfg.winsw_exe(),
                    "install",
                    &xml_path.to_string_lossy(),
                    format!("重新生成服务配置 xml 失败: {err}"),
                );
            }
        }
        run_winsw(&cfg.winsw_exe(), "install", &xml_path.to_string_lossy(), INSTALL_TIMEOUT)
    }

    /// 幂等卸载服务：已卸载直接成功；运行中先停止；xml 缺失或 WinSW 卸载失败时回退 `sc delete`；
    /// 最终以 SCM 复核服务已移除（本地文件保留）。
    pub fn uninstall(&self, cfg: &NacosConfig, instance: &NacosInstance) -> CommandOutput {
        uninstall_service(&cfg.winsw_exe(), &instance.service_id, &instance.xml_path)
    }

    /// 删除实例：先走幂等卸载（SCM 兜底），再移除本地部署目录与 xml。
    ///
    /// 异常状态下 xml 路径可能缺失，此时仍允许删除记录与残留目录（卸载由 SCM 兜底）。
    /// 本地文件全部清理后才删除 DB 记录；若目录 / xml 仍残留，保留 DB 记录并返回错误，
    /// 便于重试，不编造删除成功。
    pub fn delete_local(&self, cfg: &NacosConfig, instance: &NacosInstance) -> Result<(), String> {
        let uninstall = self.uninstall(cfg, instance);
        let mut errs: Vec<String> = Vec::new();
        // 已卸载（服务未注册）的实例直接删本地文件，不把 uninstall 的 1060 当作失败。
        if !uninstall.success() && !is_not_installed(&uninstall) {
            errs.push(format!("卸载服务: {}", first_line(&uninstall.summary())));
        }

        let dir = PathBuf::from(&instance.install_dir);
        if dir.exists() {
            let _ = remove_dir_tree(&dir);
        }
        let xml = (!instance.xml_path.trim().is_empty())
            .then(|| PathBuf::from(instance.xml_path.trim()));
        if let Some(path) = &xml {
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }

        if dir.exists() {
            errs.push("部署目录未能删除".to_string());
        }
        if xml.as_ref().is_some_and(|path| path.exists()) {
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

    /// 查询单个实例当前状态；status 命令经统一封装，输出与退出码由命令层记录。
    pub fn check_status(&self, cfg: &NacosConfig, xml_path: &str) -> (ServiceStatus, String) {
        let output = run_winsw(&cfg.winsw_exe(), "status", xml_path, STATUS_TIMEOUT);
        parse_status(&output)
    }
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

/// 版本部署目录：`<存储目录>/apps/nacos/nacos-<版本>`。
pub(crate) fn target_dir_for(root: &Path, version: &str) -> PathBuf {
    root.join("nacos").join(service_id_for(version))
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
    // 显式配置优先，未配置时回退到用户级 JAVA_HOME（JDK 模块「设为默认」写入）。
    // 服务以 LocalSystem 运行，读不到用户级变量，所以解析到值时必须写进 XML；
    // 解析不到则整行省略，由 startup.cmd 自己去环境里找 JDK。
    let env_line = cfg
        .service_config()
        .effective_java_home()
        .map(|home| format!("  <env name=\"JAVA_HOME\" value=\"{}\"/>\n", escape_xml(&home)))
        .unwrap_or_default();

    format!(
        concat!(
            "<service>\n",
            "{env_line}",
            "  <id>{id}</id>\n",
            "  <name>NacosService</name>\n",
            "  <description>Nacos 服务</description>\n",
            "  <executable>bin\\startup.cmd</executable>\n",
            "  <arguments>-m standalone</arguments>\n",
            "  <workingdirectory>{workdir}</workingdirectory>\n",
            "  <logpath>{logpath}</logpath>\n",
            "  <logmode>roll</logmode>\n",
            "  <startmode>Manual</startmode>\n",
            "</service>"
        ),
        env_line = env_line,
        id = escape_xml(&service_id),
        workdir = escape_xml(&workdir),
        logpath = escape_xml(&logpath),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::archive::sanitize_entry;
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
        let cfg = test_config(&dir);
        // 存储根目录下的 WinSW 并不存在，spawn 必然失败，正好覆盖失败分支。
        let xml = dir.join("nacos/nacos-3.3.1.xml").to_string_lossy().into_owned();

        assert!(!service.start(&cfg, &xml));
        assert!(!service.stop(&cfg, &xml));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_local_allows_missing_xml_path_when_service_absent() {
        let dir = temp_dir("delete-no-xml");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store.clone());
        let instance = NacosInstance {
            // 不存在的服务 id：SCM 判定未安装，卸载为 no-op，允许清理异常记录。
            service_id: "nacos-envtoys-test-missing-delete".into(),
            install_dir: dir.join("nacos/nacos-3.3.1").to_string_lossy().into_owned(),
            xml_path: String::new(),
            ..Default::default()
        };
        store.upsert(&instance).expect("seed");
        service
            .delete_local(&test_config(&dir), &instance)
            .expect("缺少 xml 路径时也应能删除异常记录");
        assert!(store.list().is_empty());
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
                storage_dir: "D:/Apps/nacos".into(),
                java_home: "D:\\Users\\byteman\\.jdks\\jdk-21".into(),
                ..Default::default()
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
        assert!(xml.contains("<startmode>Manual</startmode>"));
        assert!(xml.contains("<logmode>roll</logmode>"));
        assert!(xml.contains("D:/Apps/nacos/nacos-server-3.3.1"));
        assert!(xml.contains(r"D:\Users\byteman\.jdks\jdk-21"));

        // 特殊字符转义
        let special = NacosConfig {
            service: ServiceConfig {
                storage_dir: String::new(),
                java_home: "C:\\JDK\\path & \"quoted\" <tag>".into(),
                ..Default::default()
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

        // NonExistent 文本统一归为未安装（与 core::winsw 共享契约一致）。
        let nonexistent = CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code: Some(1),
            stdout: "NonExistent".into(),
            stderr: String::new(),
            timed_out: false,
        };
        assert_eq!(parse_status(&nonexistent).0, ServiceStatus::NotInstalled);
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
                storage_dir: root.to_string_lossy().into_owned(),
                java_home: "C:\\jdk".into(),
                ..Default::default()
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
        let cfg = test_config(&dir);
        let result = service.deploy(&cfg, &zip_path);
        // 门禁已放行；winsw 不可用导致后续 install 失败属预期，且不得报重复部署。
        assert!(result.is_err());
        assert!(!result.unwrap_err().contains("已部署"));
        // 失败部署必须清理解压目录与 xml，避免残留文件影响重试。
        let target = target_dir_for(&cfg.deploy_root_path(), "3.3.1");
        assert!(!target.exists(), "部署失败应清理解压目录");
        assert!(!xml_path_for(&target).exists(), "部署失败不应残留 xml");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_instances_refreshes_status_for_all_rows() {
        let dir = temp_dir("list");
        let store = NacosStore::new(dir.join("nacos.db"));
        let service = NacosService::new(store.clone());
        for (idx, version) in ["3.3.1", "3.2.0"].into_iter().enumerate() {
            store
                .upsert(&NacosInstance {
                    // 不存在的服务 id：WinSW 不可用时由 SCM 兜底判定为未安装。
                    service_id: format!("nacos-envtoys-test-missing-{idx}"),
                    version: version.into(),
                    service_name: "NacosService".into(),
                    install_dir: dir.join(format!("nacos/nacos-{version}")).to_string_lossy().into_owned(),
                    xml_path: dir
                        .join(format!("nacos/nacos-{version}.xml"))
                        .to_string_lossy()
                        .into_owned(),
                    ..Default::default()
                })
                .expect("seed");
        }
        // winsw.exe 不存在且 SCM 中无此服务：逐行返回未安装，并回写数据库快照。
        let list = service.list_instances(&test_config(&dir));
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|i| i.status == ServiceStatus::NotInstalled));
        let persisted = service.store.list();
        assert!(persisted.iter().all(|i| i.status == ServiceStatus::NotInstalled));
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

    #[test]
    fn parse_status_reads_winsw_v3_text_regardless_of_exit_code() {
        let make = |exit_code: i32, stdout: &str| CommandOutput {
            command: vec!["WinSW.exe".into(), "status".into()],
            exit_code: Some(exit_code),
            stdout: stdout.into(),
            stderr: String::new(),
            timed_out: false,
        };
        // WinSW v3：Active 状态退出码为 1，Inactive (stopped) 为 0，NonExistent 为 1060（未安装）。
        assert_eq!(parse_status(&make(1, "Active (running)")).0, ServiceStatus::Running);
        assert_eq!(parse_status(&make(1, "Active (starting)")).0, ServiceStatus::Starting);
        assert_eq!(parse_status(&make(1, "Active (stopping)")).0, ServiceStatus::Stopping);
        assert_eq!(parse_status(&make(0, "Inactive (stopped)")).0, ServiceStatus::Stopped);
        assert_eq!(parse_status(&make(1060, "NonExistent")).0, ServiceStatus::NotInstalled);
        assert_eq!(
            parse_status(&CommandOutput {
                command: vec!["WinSW.exe".into(), "status".into()],
                exit_code: Some(-1),
                stdout: String::new(),
                stderr: "Command timed out after 15000ms".into(),
                timed_out: true,
            })
            .0,
            ServiceStatus::Unknown
        );
    }
}
