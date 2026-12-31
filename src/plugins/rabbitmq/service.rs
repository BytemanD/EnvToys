//! RabbitMQ 服务层：Erlang/OTP zip 前置、RabbitMQ zip 便携部署、配置生成与 WinSW 托管。
//!
//! 不使用官方 Windows 安装器：Erlang/OTP zip 解到共享运行时目录 `<存储目录>/apps/rabbitmq/runtime/otp-<版本>`，
//! 每个 RabbitMQ 实例解到 `<存储目录>/apps/rabbitmq/<service_id>`，由 WinSW 直接托管 `erl.exe`
//! （参数对齐 `sbin\rabbitmq-server.bat`），避免 `.bat` 包装进程在停止服务时残留子进程。
//!
//! 每实例独立的 `RABBITMQ_BASE` / 端口 / 节点名 / cookie / 环境变量写在 WinSW xml 中，
//! 不修改系统 PATH、不注册 Erlang 原生服务、不依赖 `%APPDATA%\RabbitMQ`。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zip::ZipArchive;

pub(crate) use crate::core::archive::{common_top_dir, extract_zip, remove_dir_tree};
use crate::core::command::{CommandOutput, spawn_detached};
use crate::core::download::{DownloadPolicy, download_to_file};
use crate::core::download_store::{self, ArchiveCheck};
use crate::core::winsw::{
    ACTION_TIMEOUT, INSTALL_TIMEOUT, STATUS_TIMEOUT, action_args, escape_xml, failed_output,
    first_line, is_not_installed, now_epoch_secs, parse_status, probe_service_status, run_winsw,
    uninstall_service, xml_path_for,
};
use crate::plugins::rabbitmq::config_service::RabbitConfig;
use crate::plugins::rabbitmq::feed::{self, ArchiveKind};
use crate::plugins::rabbitmq::models::{
    EPMD_PORT, DerivedPorts, RabbitInstance, ServiceStatus, derived_ports,
};
use crate::plugins::rabbitmq::store::RabbitStore;

const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Default)]
pub struct RabbitService {
    store: RabbitStore,
}

impl RabbitService {
    pub fn new(store: RabbitStore) -> Self {
        Self { store }
    }

    /// 并发对账全部实例的真实服务状态并回写数据库。
    pub fn list_instances(&self, cfg: &RabbitConfig) -> Vec<RabbitInstance> {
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
                let _ = self.store.update_status(&inst.service_id, status, &detail);
            }
            inst.status = status;
            inst.status_detail = detail;
        }
        instances.sort_by(|a, b| a.amqp_port.cmp(&b.amqp_port));
        instances
    }

    /// 下载目录：`<存储目录>/downloads/rabbitmq`，Erlang 与 RabbitMQ 归档共享此目录。
    pub fn download_dir(&self, cfg: &RabbitConfig) -> PathBuf {
        cfg.service.downloads_dir_path().join("rabbitmq")
    }

    /// 在线下载指定归档并校验；已有通过校验的本地缓存时直接复用，不联网。
    pub fn prepare_online_archive(
        &self,
        cfg: &RabbitConfig,
        kind: ArchiveKind,
    ) -> Result<PathBuf, String> {
        let target = self.download_dir(cfg).join(kind.archive_name());
        let sha256 = kind.expected_sha256();
        let check = ArchiveCheck {
            min_bytes: kind.min_bytes(),
            expected_sha256: Some(sha256),
            ..Default::default()
        };
        if let Some(cached) = download_store::cached_archive(&target, &check) {
            return Ok(cached);
        }

        let candidates = feed::download_candidates(kind, cfg.service.gh_proxy_enabled);
        let downloading = download_store::downloading_path(&target);
        let policy = DownloadPolicy {
            min_bytes: kind.min_bytes(),
            ..DownloadPolicy::timeouts(DOWNLOAD_CONNECT_TIMEOUT, DOWNLOAD_READ_TIMEOUT)
        };
        let mut errors = Vec::new();
        for (idx, url) in candidates.iter().enumerate() {
            match download_to_file(std::slice::from_ref(url), &downloading, &policy) {
                Ok(outcome) => {
                    if outcome.sha256 != sha256.to_ascii_lowercase() {
                        download_store::discard_archive(&downloading);
                        errors.push(format!("{url}: SHA-256 校验失败"));
                        continue;
                    }
                    download_store::finalize_download(&downloading, &target)?;
                    return Ok(target);
                }
                Err(err) => {
                    download_store::discard_archive(&downloading);
                    errors.push(format!("{url}: {err}"));
                }
            }
            tracing::warn!(attempt = idx + 1, url, "rabbitmq download: candidate failed");
        }
        Err(format!("{} 所有下载源均失败：{}", kind.label(), errors.join("；")))
    }

    /// 共享 Erlang/OTP 运行时是否已就绪；就绪时后续部署完全不需要 Erlang 归档。
    pub fn has_erlang_runtime(&self, cfg: &RabbitConfig) -> bool {
        cfg.erlang_ready()
    }

    /// 确保共享 Erlang/OTP 运行时可用；已有 `bin/erl.exe` 时直接复用，不重新解包。
    pub fn ensure_erlang_runtime(
        &self,
        cfg: &RabbitConfig,
        erlang_archive: Option<&Path>,
    ) -> Result<PathBuf, String> {
        let version = feed::ERLANG_VERSION;
        let runtime_dir = cfg.erlang_dir(version);
        if runtime_dir.join("bin").join("erl.exe").is_file() {
            return Ok(runtime_dir);
        }
        let erlang_archive = erlang_archive
            .ok_or_else(|| "共享 Erlang/OTP 运行时尚未就绪，请提供 Erlang/OTP zip".to_string())?;
        verify_sha256(erlang_archive, feed::ERLANG_SHA256)?;
        let file =
            fs::File::open(erlang_archive).map_err(|e| format!("打开 Erlang 压缩包失败: {e}"))?;
        let mut archive =
            ZipArchive::new(file).map_err(|e| format!("读取 Erlang 压缩包失败: {e}"))?;
        let top_dir = common_top_dir(&archive);
        let staging = runtime_dir
            .parent()
            .unwrap_or(&runtime_dir)
            .join(".otp-extract-staging");
        let _ = remove_dir_tree(&staging);
        if let Err(err) = extract_zip(&mut archive, &staging, top_dir.as_deref()) {
            let _ = remove_dir_tree(&staging);
            return Err(format!("解压 Erlang/OTP 失败: {err}"));
        }
        drop(archive);
        if !staging.join("bin").join("erl.exe").is_file() || !has_epmd(&staging) {
            let _ = remove_dir_tree(&staging);
            return Err("Erlang 压缩包中未找到 bin/erl.exe 或 epmd.exe".to_string());
        }
        let _ = remove_dir_tree(&runtime_dir);
        if let Err(err) = fs::rename(&staging, &runtime_dir) {
            let _ = remove_dir_tree(&staging);
            return Err(format!("落盘 Erlang/OTP 运行时失败: {err}"));
        }
        Ok(runtime_dir)
    }

    /// 部署一个本地 RabbitMQ zip（需同时提供 Erlang/OTP zip 以准备共享运行时）。
    ///
    /// 部署前校验版本、SHA-256、zip 内容与多实例端口互斥；任一步失败清理残留目录与 xml。
    pub fn deploy(
        &self,
        cfg: &RabbitConfig,
        rabbitmq_archive: &Path,
        erlang_archive: Option<&Path>,
        amqp_port: u16,
    ) -> Result<RabbitInstance, String> {
        if let Err(err) = cfg.ensure_winsw() {
            return Err(err);
        }
        let derived = derived_ports(amqp_port)
            .ok_or_else(|| "端口超出可用范围，无法派生管理 UI / 分发 / CLI 端口".to_string())?;
        if amqp_port == EPMD_PORT {
            return Err(format!("{EPMD_PORT} 为 epmd 共享端口，不能用作 AMQP 端口"));
        }
        if !rabbitmq_archive.is_file() {
            return Err("RabbitMQ 离线包不存在".to_string());
        }
        if let Some(path) = erlang_archive
            && !path.is_file()
        {
            return Err("Erlang/OTP 离线包不存在".to_string());
        }
        let archive_name = rabbitmq_archive
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let file =
            fs::File::open(rabbitmq_archive).map_err(|e| format!("打开 RabbitMQ 压缩包失败: {e}"))?;
        let mut archive =
            ZipArchive::new(file).map_err(|e| format!("读取 RabbitMQ 压缩包失败: {e}"))?;
        let top_dir = common_top_dir(&archive);

        let version = feed::parse_rabbitmq_version(archive_name)
            .or_else(|| top_dir.as_deref().and_then(feed::parse_rabbitmq_version))
            .ok_or_else(|| {
                "无法从离线包名识别 RabbitMQ 版本（需形如 rabbitmq-server-windows-4.4.2.zip）"
                    .to_string()
            })?;
        let service_id = service_id_for(&version, amqp_port);
        if self.store.exists(&service_id) {
            return Err(format!("RabbitMQ {version}（端口 {amqp_port}）已部署，请勿重复部署"));
        }
        self.check_port_conflict(amqp_port, derived)?;
        if let Some(expected) = feed::expected_sha256(ArchiveKind::RabbitMq, &version) {
            verify_sha256(rabbitmq_archive, expected)?;
        }

        let _erlang_dir = self.ensure_erlang_runtime(cfg, erlang_archive)?;
        let target_dir = target_dir_for(&cfg.deploy_root_path(), &version, amqp_port);
        let staging = target_dir.with_extension("extract-staging");
        let _ = remove_dir_tree(&staging);
        if let Err(err) = extract_zip(&mut archive, &staging, top_dir.as_deref()) {
            let _ = remove_dir_tree(&staging);
            return Err(format!("解压 RabbitMQ 压缩包失败: {err}"));
        }
        drop(archive);
        if !staging.join("sbin").join("rabbitmq-server.bat").is_file()
            || !staging.join("plugins").is_dir()
        {
            let _ = remove_dir_tree(&staging);
            return Err("解压结果中未找到 sbin/rabbitmq-server.bat 或 plugins 目录，请选择官方便携 zip".to_string());
        }
        let _ = remove_dir_tree(&target_dir);
        if let Err(err) = fs::rename(&staging, &target_dir) {
            let _ = remove_dir_tree(&staging);
            return Err(format!("落盘 RabbitMQ 部署目录失败: {err}"));
        }

        let result = self.finish_deploy(cfg, &version, &target_dir, archive_name, amqp_port);
        if result.is_err() {
            self.cleanup_failed_deploy(&target_dir);
        }
        result
    }

    fn check_port_conflict(&self, amqp_port: u16, derived: DerivedPorts) -> Result<(), String> {
        let mut used: Vec<(u16, u16)> = vec![(EPMD_PORT, EPMD_PORT)];
        for inst in self.store.list() {
            if let Some(d) = derived_ports(inst.amqp_port) {
                used.extend(d.ranges(inst.amqp_port));
            }
        }
        let candidate_ranges = derived.ranges(amqp_port);
        for (new_start, new_end) in candidate_ranges {
            for (start, end) in &used {
                if new_start <= *end && *start <= new_end {
                    return Err(format!(
                        "端口区间 {new_start}-{new_end} 与已占用端口 {start}-{end} 冲突，请换一个 AMQP 端口"
                    ));
                }
            }
        }
        Ok(())
    }

    /// 部署收尾：写配置 → 生成 WinSW xml → install → 查询状态 → 落库。
    fn finish_deploy(
        &self,
        cfg: &RabbitConfig,
        version: &str,
        target_dir: &Path,
        archive_name: &str,
        amqp_port: u16,
    ) -> Result<RabbitInstance, String> {
        let service_id = service_id_for(version, amqp_port);
        let derived = derived_ports(amqp_port)
            .ok_or_else(|| "端口超出可用范围".to_string())?;
        let cookie = cookie_for(&service_id);
        write_config(target_dir, amqp_port, derived, &cookie)?;

        let xml = generate_xml(cfg, version, target_dir, amqp_port)?;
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

        let instance = RabbitInstance {
            service_id: service_id.clone(),
            version: version.to_string(),
            amqp_port,
            mgmt_port: derived.mgmt_port,
            dist_port: derived.dist_port,
            cookie,
            erlang_version: feed::ERLANG_VERSION.to_string(),
            service_name: "RabbitMQService".to_string(),
            install_dir: target_dir.to_string_lossy().into_owned(),
            xml_path: xml_path.to_string_lossy().into_owned(),
            source_archive: archive_name.to_string(),
            status,
            status_detail: detail,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&instance).map_err(|e| {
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

    fn cleanup_failed_deploy(&self, target_dir: &Path) {
        let xml_path = xml_path_for(target_dir);
        if xml_path.is_file() {
            let _ = fs::remove_file(&xml_path);
        }
        let _ = remove_dir_tree(target_dir);
    }

    pub fn start(&self, cfg: &RabbitConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("start", xml_path), &[])
    }

    pub fn stop(&self, cfg: &RabbitConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("stop", xml_path), &[])
    }

    /// 重新安装服务：xml 丢失时按实例记录重建配置，不重新解包 / 不删除数据。
    pub fn install(&self, cfg: &RabbitConfig, instance: &RabbitInstance) -> CommandOutput {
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
            let xml = match generate_xml(cfg, &instance.version, &install_dir, instance.amqp_port) {
                Ok(xml) => xml,
                Err(err) => {
                    return failed_output(
                        &cfg.winsw_exe(),
                        "install",
                        &xml_path.to_string_lossy(),
                        err,
                    );
                }
            };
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

    pub fn uninstall(&self, cfg: &RabbitConfig, instance: &RabbitInstance) -> CommandOutput {
        uninstall_service(&cfg.winsw_exe(), &instance.service_id, &instance.xml_path)
    }

    /// 删除实例：幂等卸载服务后删除部署目录（含 base 数据）与 xml，最后删除 DB 记录。
    pub fn delete_local(&self, cfg: &RabbitConfig, instance: &RabbitInstance) -> Result<(), String> {
        let uninstall = self.uninstall(cfg, instance);
        let mut errs: Vec<String> = Vec::new();
        if !uninstall.success() && !is_not_installed(&uninstall) {
            errs.push(format!("卸载服务: {}", first_line(&uninstall.summary())));
        }

        let dir = PathBuf::from(&instance.install_dir);
        if dir.exists() {
            let _ = remove_dir_tree(&dir);
        }
        let xml = (!instance.xml_path.trim().is_empty())
            .then(|| PathBuf::from(instance.xml_path.trim()));
        if let Some(path) = &xml
            && path.exists()
        {
            let _ = fs::remove_file(path);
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

    pub fn check_status(&self, cfg: &RabbitConfig, xml_path: &str) -> (ServiceStatus, String) {
        let output = run_winsw(&cfg.winsw_exe(), "status", xml_path, STATUS_TIMEOUT);
        parse_status(&output)
    }
}

/// 校验本地归档 SHA-256（小写十六进制对比）。
fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let (hash, _) = download_store::hash_archive(path, true, false)
        .map_err(|e| format!("计算离线包 SHA-256 失败: {e}"))?;
    match hash {
        Some(actual) if actual.eq_ignore_ascii_case(expected) => Ok(()),
        _ => Err("离线包 SHA-256 校验失败，文件可能损坏或被篡改".to_string()),
    }
}

/// Erlang zip 内 `erts-*/bin/epmd.exe` 是否存在。
fn has_epmd(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("erts-"))
            && path.join("bin").join("epmd.exe").is_file()
    })
}

/// 由版本与 AMQP 端口生成 WinSW 服务 id：`rabbitmq-4.4.2-5672`。
pub(crate) fn service_id_for(version: &str, amqp_port: u16) -> String {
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
    format!("rabbitmq-{cleaned}-{amqp_port}")
}

/// 版本部署目录：`<存储目录>/apps/rabbitmq/<service_id>`。
pub(crate) fn target_dir_for(root: &Path, version: &str, amqp_port: u16) -> PathBuf {
    root.join("rabbitmq").join(service_id_for(version, amqp_port))
}

/// 本实例固定的 Erlang cookie（合法 Erlang atom，避免 LocalSystem 与当前用户 cookie 不一致）。
pub(crate) fn cookie_for(service_id: &str) -> String {
    let cleaned: String = service_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("envtoys_{cleaned}")
}

/// 写每实例独立的 RabbitMQ 配置、启用管理插件与 cookie 文件。
pub(crate) fn write_config(
    install_dir: &Path,
    amqp_port: u16,
    derived: DerivedPorts,
    cookie: &str,
) -> Result<(), String> {
    let base = install_dir.join("base");
    fs::create_dir_all(base.join("log")).map_err(|e| format!("创建日志目录失败: {e}"))?;
    fs::create_dir_all(base.join("db")).map_err(|e| format!("创建数据目录失败: {e}"))?;
    fs::create_dir_all(install_dir.join("logs")).map_err(|e| format!("创建服务日志目录失败: {e}"))?;

    let conf = format!(
        concat!(
            "listeners.tcp.default = 127.0.0.1:{amqp}\n",
            "management.tcp.ip = 127.0.0.1\n",
            "management.tcp.port = {mgmt}\n",
        ),
        amqp = amqp_port,
        mgmt = derived.mgmt_port,
    );
    fs::write(base.join("rabbitmq.conf"), conf)
        .map_err(|e| format!("写入 rabbitmq.conf 失败: {e}"))?;
    fs::write(base.join("enabled_plugins"), "[rabbitmq_management].\n")
        .map_err(|e| format!("写入 enabled_plugins 失败: {e}"))?;
    fs::write(base.join(".erlang.cookie"), cookie)
        .map_err(|e| format!("写入 .erlang.cookie 失败: {e}"))?;
    Ok(())
}

fn env_line(name: &str, value: &str) -> String {
    format!(
        "    <env name=\"{}\" value=\"{}\"/>\n",
        escape_xml(name),
        escape_xml(value)
    )
}

/// 生成 WinSW 服务配置 xml：直接托管 `erl.exe`，环境变量与 `rabbitmq-server.bat` 等价。
pub(crate) fn generate_xml(
    cfg: &RabbitConfig,
    version: &str,
    install_dir: &Path,
    amqp_port: u16,
) -> Result<String, String> {
    let derived = derived_ports(amqp_port)
        .ok_or_else(|| "端口超出可用范围，无法派生管理 UI / 分发 / CLI 端口".to_string())?;
    let service_id = service_id_for(version, amqp_port);
    let erlang_dir = cfg.erlang_dir(feed::ERLANG_VERSION);
    let erl_exe = erlang_dir.join("bin").join("erl.exe");
    let base = install_dir.join("base");
    let plugins = install_dir.join("plugins");
    let log_dir = install_dir.join("logs");
    let cookie = cookie_for(&service_id);

    let mut envs = String::new();
    envs.push_str(&env_line("ERLANG_HOME", &erlang_dir.to_string_lossy()));
    envs.push_str(&env_line("ERL_LIBS", &plugins.to_string_lossy()));
    envs.push_str(&env_line("RABBITMQ_HOME", &install_dir.to_string_lossy()));
    envs.push_str(&env_line("RABBITMQ_PLUGINS_DIR", &plugins.to_string_lossy()));
    envs.push_str(&env_line("RABBITMQ_BASE", &base.to_string_lossy()));
    envs.push_str(&env_line(
        "RABBITMQ_CONFIG_FILE",
        &base.join("rabbitmq.conf").to_string_lossy(),
    ));
    envs.push_str(&env_line(
        "RABBITMQ_ENABLED_PLUGINS_FILE",
        &base.join("enabled_plugins").to_string_lossy(),
    ));
    envs.push_str(&env_line(
        "RABBITMQ_LOG_BASE",
        &base.join("log").to_string_lossy(),
    ));
    envs.push_str(&env_line(
        "RABBITMQ_MNESIA_BASE",
        &base.join("db").to_string_lossy(),
    ));
    envs.push_str(&env_line("RABBITMQ_NODENAME", &format!("rabbit_{amqp_port}")));
    envs.push_str(&env_line("RABBITMQ_NODE_IP_ADDRESS", "127.0.0.1"));
    envs.push_str(&env_line("RABBITMQ_NODE_PORT", &amqp_port.to_string()));
    envs.push_str(&env_line("RABBITMQ_DIST_PORT", &derived.dist_port.to_string()));
    envs.push_str(&env_line(
        "RABBITMQ_CTL_DIST_PORT_MIN",
        &derived.ctl_min.to_string(),
    ));
    envs.push_str(&env_line(
        "RABBITMQ_CTL_DIST_PORT_MAX",
        &derived.ctl_max.to_string(),
    ));
    envs.push_str(&env_line("ERL_COOKIE", &cookie));
    envs.push_str(&env_line("ERL_MAX_ETS_TABLES", "50000"));
    envs.push_str(&env_line("ERL_MAX_PORTS", "65536"));

    let arguments = concat!(
        "-noinput -s rabbit boot -boot start_sasl +W w ",
        "+MBas ageffcbf +MHas ageffcbf +MBlmbcs 512 +MHlmbcs 512 +MMmcs 30 ",
        "+pc unicode +P 1048576 +t 5000000 +stbt db +zdbbl 128000 ",
        "+sbwt none +sbwtdcpu none +sbwtdio none ",
        "-syslog logger [] -syslog syslog_error_logger false ",
        "-kernel prevent_overlapping_partitions false"
    );

    Ok(format!(
        concat!(
            "<service>\n",
            "{envs}",
            "  <id>{id}</id>\n",
            "  <name>RabbitMQService</name>\n",
            "  <description>RabbitMQ {version}（AMQP {amqp}，管理 {mgmt}）</description>\n",
            "  <executable>{erl}</executable>\n",
            "  <arguments>{arguments}</arguments>\n",
            "  <workingdirectory>{workdir}</workingdirectory>\n",
            "  <logpath>{logpath}</logpath>\n",
            "  <logmode>roll</logmode>\n",
            "  <startmode>Manual</startmode>\n",
            "</service>\n",
        ),
        envs = envs,
        id = escape_xml(&service_id),
        version = escape_xml(version),
        amqp = amqp_port,
        mgmt = derived.mgmt_port,
        erl = escape_xml(&erl_exe.to_string_lossy()),
        arguments = arguments,
        workdir = escape_xml(&install_dir.to_string_lossy()),
        logpath = escape_xml(&log_dir.to_string_lossy()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::service_config::ServiceConfig;
    use std::env;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn config_for_test(storage_dir: &str) -> RabbitConfig {
        RabbitConfig {
            service: ServiceConfig {
                storage_dir: storage_dir.to_string(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "envtoys-rabbitmq-svc-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn service_id_target_dir_and_cookie_are_stable() {
        assert_eq!(service_id_for("4.4.2", 5672), "rabbitmq-4.4.2-5672");
        assert_eq!(cookie_for("rabbitmq-4.4.2-5672"), "envtoys_rabbitmq_4_4_2_5672");
        let root = PathBuf::from("D:/EnvToys/apps");
        assert_eq!(
            target_dir_for(&root, "4.4.2", 5673),
            PathBuf::from("D:/EnvToys/apps/rabbitmq/rabbitmq-4.4.2-5673")
        );
    }

    #[test]
    fn write_config_and_generate_xml_include_isolated_paths_and_ports() {
        let dir = temp_dir("conf");
        let install = dir.join("apps/rabbitmq/rabbitmq-4.4.2-5673");
        let cfg = config_for_test(&dir.join("apps").to_string_lossy());
        let derived = derived_ports(5673).expect("ports");
        write_config(&install, 5673, derived, "envtoys_cookie").expect("config");
        let conf = fs::read_to_string(install.join("base/rabbitmq.conf")).expect("read conf");
        assert!(conf.contains("listeners.tcp.default = 127.0.0.1:5673"));
        assert!(conf.contains("management.tcp.port = 15673"));
        assert_eq!(
            fs::read_to_string(install.join("base/enabled_plugins")).expect("plugins"),
            "[rabbitmq_management].\n"
        );

        let xml = generate_xml(&cfg, "4.4.2", &install, 5673).expect("xml");
        assert!(xml.contains("<id>rabbitmq-4.4.2-5673</id>"));
        assert!(xml.contains("<env name=\"RABBITMQ_NODE_PORT\" value=\"5673\"/>"));
        assert!(xml.contains("<env name=\"RABBITMQ_DIST_PORT\" value=\"25673\"/>"));
        assert!(xml.contains("<env name=\"ERL_COOKIE\" value=\"envtoys_rabbitmq_4_4_2_5673\"/>"));
        assert!(xml.contains("-s rabbit boot -boot start_sasl"));
        assert!(xml.contains("<executable>"));
        assert!(xml.contains("bin\\erl.exe</executable>") || xml.contains("bin/erl.exe</executable>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_xml_escapes_special_paths() {
        let cfg = config_for_test("C:/Apps/rabbit & \"quoted\" <tag>");
        let dir = PathBuf::from("C:/Apps/rabbit & \"quoted\" <tag>/rabbitmq-4.4.2-5672");
        let xml = generate_xml(&cfg, "4.4.2", &dir, 5672).expect("xml");
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;tag&gt;"));
    }

    #[test]
    fn check_port_conflict_detects_derived_port_overlap() {
        let dir = temp_dir("conflicts");
        let service = RabbitService::new(RabbitStore::new(dir.join("rabbitmq.db")));
        let d = derived_ports(5672).expect("ports");
        service
            .store
            .upsert(&RabbitInstance {
                service_id: "rabbitmq-4.4.2-5672".into(),
                version: feed::RABBITMQ_VERSION.into(),
                amqp_port: 5672,
                mgmt_port: d.mgmt_port,
                dist_port: d.dist_port,
                cookie: "envtoys_test".into(),
                erlang_version: feed::ERLANG_VERSION.into(),
                service_name: "RabbitMQService".into(),
                install_dir: dir.join("apps/rabbitmq/rabbitmq-4.4.2-5672").to_string_lossy().into_owned(),
                xml_path: dir.join("apps/rabbitmq/rabbitmq-4.4.2-5672.xml").to_string_lossy().into_owned(),
                source_archive: feed::RABBITMQ_ARCHIVE.into(),
                ..Default::default()
            })
            .expect("seed");

        // 5673 的 AMQP / 管理 / 分发 / CLI 端口与 5672 均不冲突。
        assert!(service.check_port_conflict(5673, derived_ports(5673).unwrap()).is_ok());
        // 1572 的派生管理 UI 端口 = 15672，与已有实例冲突。
        let err = service
            .check_port_conflict(1572, derived_ports(1572).unwrap())
            .expect_err("derived port conflict should fail");
        assert!(err.contains("冲突"), "message: {err}");
        // epmd 端口固定保留。
        let err = service
            .check_port_conflict(EPMD_PORT, derived_ports(EPMD_PORT).unwrap())
            .expect_err("epmd port should fail");
        assert!(err.contains("4369"), "message: {err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
