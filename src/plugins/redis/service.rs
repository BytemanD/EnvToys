//! Redis 服务层：离线 zip / MSI 解包、配置生成、WinSW 托管与在线归档复用。
//!
//! 社区版 `tporadowski/redis` zip 直接解压出 `redis-server.exe`；
//! Memurai Developer MSI 通过 `msiexec /a` 做管理安装（仅解出文件，不注册 MSI 自带服务），
//! 再与社区版一样由 WinSW 托管为独立服务。两种来源都落在 `<存储目录>/apps/redis/<service_id>`。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zip::ZipArchive;

pub(crate) use crate::core::archive::{common_top_dir, copy_dir_tree, extract_zip, remove_dir_tree};
use crate::core::command::{CommandOutput, run_command_with_timeout, spawn_detached};
use crate::core::download::{DownloadPolicy, download_to_file};
use crate::core::download_store::{self, ArchiveCheck};
use crate::core::winsw::{
    ACTION_TIMEOUT, INSTALL_TIMEOUT, STATUS_TIMEOUT, action_args, escape_xml, failed_output,
    first_line, is_not_installed, now_epoch_secs, parse_status, probe_service_status, run_winsw,
    uninstall_service, xml_path_for,
};
use crate::plugins::redis::config_service::RedisConfig;
use crate::plugins::redis::feed;
use crate::plugins::redis::models::{RedisInstance, RedisSource, ServiceStatus};
use crate::plugins::redis::store::RedisStore;

/// MSI 管理安装解包超时：仅复制文件，不执行服务安装。
const MSI_EXTRACT_TIMEOUT: Duration = Duration::from_secs(180);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct RedisService {
    store: RedisStore,
}

impl RedisService {
    pub fn new(store: RedisStore) -> Self {
        Self { store }
    }

    /// 并发对账全部实例的真实服务状态并回写数据库。
    pub fn list_instances(&self, cfg: &RedisConfig) -> Vec<RedisInstance> {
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
        instances.sort_by(|a, b| a.version.cmp(&b.version));
        instances
    }

    /// 部署一个本地 Redis 离线包（社区 zip / Memurai MSI）。
    ///
    /// 部署前校验来源与包内容、同来源同版本及全局端口互斥；任一步失败清理残留目录与 xml。
    pub fn deploy(
        &self,
        cfg: &RedisConfig,
        archive_path: &Path,
        source: RedisSource,
        port: u16,
    ) -> Result<RedisInstance, String> {
        if let Err(err) = cfg.ensure_winsw() {
            return Err(err);
        }
        if port == 0 {
            return Err("端口必须在 1~65535 之间".to_string());
        }
        if !archive_path.is_file() {
            return Err("选择的离线包不存在".to_string());
        }
        let archive_name = archive_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();

        let top_dir = match source {
            RedisSource::Community => {
                let file = fs::File::open(archive_path)
                    .map_err(|e| format!("打开压缩包失败: {e}"))?;
                let archive =
                    ZipArchive::new(file).map_err(|e| format!("读取压缩包失败: {e}"))?;
                common_top_dir(&archive)
            }
            RedisSource::Memurai => None,
        };
        let version = feed::parse_version(archive_name, source)
            .or_else(|| {
                top_dir
                    .as_deref()
                    .and_then(|top| feed::parse_version(top, source))
            })
            .unwrap_or_else(|| "unknown".into());
        let service_id = service_id_for(source, &version);

        if let Some(expected) = feed::expected_sha256(source, &version)
            && let Err(err) = verify_sha256(archive_path, expected)
        {
            return Err(err);
        }
        if self.store.exists(&service_id) {
            return Err(format!("该版本 {version}（{}）已部署，请勿重复部署", source.short_label()));
        }
        if let Some(conflict) = self.store.list().into_iter().find(|i| i.port == port) {
            return Err(format!(
                "端口 {port} 已被 {} 占用，请为多个 Redis 实例分配不同端口",
                conflict.service_id
            ));
        }

        let target_dir = target_dir_for(&cfg.deploy_root_path(), source, &version);
        match self.extract_source(archive_path, source, top_dir.as_deref(), &target_dir) {
            Ok(()) => {}
            Err(err) => {
                let _ = remove_dir_tree(&target_dir);
                return Err(err);
            }
        }
        // 校验解包结果确实是可执行的 Redis / Memurai 服务程序。
        let exe_name = server_exe(source);
        if !target_dir.join(exe_name).is_file() {
            let _ = remove_dir_tree(&target_dir);
            return Err(format!(
                "解压结果中未找到 {exe_name}，请选择 {} 离线包",
                source.label()
            ));
        }

        let result = self.finish_deploy(cfg, source, &version, &target_dir, archive_name, port);
        if result.is_err() {
            self.cleanup_failed_deploy(&target_dir);
        }
        result
    }

    /// 按来源解包：社区 zip 走安全解压；Memurai MSI 走 `msiexec /a` 管理安装（仅解包，不装服务）。
    fn extract_source(
        &self,
        archive_path: &Path,
        source: RedisSource,
        top_dir: Option<&str>,
        target_dir: &Path,
    ) -> Result<(), String> {
        match source {
            RedisSource::Community => {
                let file = fs::File::open(archive_path)
                    .map_err(|e| format!("打开压缩包失败: {e}"))?;
                let mut archive =
                    ZipArchive::new(file).map_err(|e| format!("读取压缩包失败: {e}"))?;
                extract_zip(&mut archive, target_dir, top_dir)
            }
            RedisSource::Memurai => extract_memurai_msi(archive_path, target_dir),
        }
    }

    /// 部署收尾：写配置 → 生成 WinSW xml → install → 查询状态 → 落库。
    fn finish_deploy(
        &self,
        cfg: &RedisConfig,
        source: RedisSource,
        version: &str,
        target_dir: &Path,
        archive_name: &str,
        port: u16,
    ) -> Result<RedisInstance, String> {
        let service_id = service_id_for(source, version);
        fs::create_dir_all(target_dir.join("data"))
            .map_err(|e| format!("创建 data 目录失败: {e}"))?;
        fs::create_dir_all(target_dir.join("logs"))
            .map_err(|e| format!("创建 logs 目录失败: {e}"))?;
        write_server_conf(source, target_dir, port)?;

        let xml = generate_xml(source, version, target_dir, port);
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

        let instance = RedisInstance {
            service_id: service_id.clone(),
            version: version.to_string(),
            source,
            service_name: source.service_name().to_string(),
            port,
            install_dir: target_dir.to_string_lossy().into_owned(),
            xml_path: xml_path.to_string_lossy().into_owned(),
            source_archive: archive_name.to_string(),
            status,
            status_detail: detail,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&instance).map_err(|e| {
            // 服务已注册但落库失败：回滚刚注册的服务，避免留下无记录的孤儿服务。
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

    pub fn start(&self, cfg: &RedisConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("start", xml_path), &[])
    }

    pub fn stop(&self, cfg: &RedisConfig, xml_path: &str) -> bool {
        spawn_detached(&cfg.winsw_exe(), &action_args("stop", xml_path), &[])
    }

    /// 重新安装服务：xml 丢失时按实例记录重建配置，不重新解包 / 不删除 data。
    pub fn install(&self, cfg: &RedisConfig, instance: &RedisInstance) -> CommandOutput {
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
            let xml = generate_xml(instance.source, &instance.version, &install_dir, instance.port);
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

    pub fn uninstall(&self, cfg: &RedisConfig, instance: &RedisInstance) -> CommandOutput {
        uninstall_service(&cfg.winsw_exe(), &instance.service_id, &instance.xml_path)
    }

    /// 删除实例：幂等卸载服务后删除部署目录（含 data）与 xml，最后删除 DB 记录。
    pub fn delete_local(&self, cfg: &RedisConfig, instance: &RedisInstance) -> Result<(), String> {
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

    pub fn check_status(&self, cfg: &RedisConfig, xml_path: &str) -> (ServiceStatus, String) {
        let output = run_winsw(&cfg.winsw_exe(), "status", xml_path, STATUS_TIMEOUT);
        parse_status(&output)
    }

    /// 下载目录：`<存储目录>/downloads/redis`。
    pub fn download_dir(&self, cfg: &RedisConfig) -> PathBuf {
        cfg.service.downloads_dir_path().join("redis")
    }

    /// 在线下载归档并校验；已有通过校验的本地缓存时直接复用，不联网。
    pub fn prepare_online_archive(
        &self,
        cfg: &RedisConfig,
        source: RedisSource,
        version: &str,
    ) -> Result<PathBuf, String> {
        let target = self.download_dir(cfg).join(feed::archive_name(source, version));
        let sha256 = feed::expected_sha256(source, version);
        let check = ArchiveCheck {
            min_bytes: feed::MIN_ARCHIVE_BYTES,
            expected_sha256: sha256,
            ..Default::default()
        };
        if let Some(cached) = download_store::cached_archive(&target, &check) {
            return Ok(cached);
        }

        let candidates = feed::download_candidates(source, version, cfg.service.gh_proxy_enabled);
        if candidates.is_empty() {
            return Err(format!("无法为 {} {version} 生成下载地址", source.short_label()));
        }
        let downloading = download_store::downloading_path(&target);
        let policy = DownloadPolicy {
            min_bytes: feed::MIN_ARCHIVE_BYTES,
            ..DownloadPolicy::timeouts(DOWNLOAD_CONNECT_TIMEOUT, DOWNLOAD_READ_TIMEOUT)
        };
        let mut errors = Vec::new();
        for (idx, url) in candidates.iter().enumerate() {
            match download_to_file(std::slice::from_ref(url), &downloading, &policy) {
                Ok(outcome) => {
                    if let Some(expected) = sha256
                        && outcome.sha256 != expected.to_ascii_lowercase()
                    {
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
            tracing::warn!(attempt = idx + 1, url, "redis download: candidate failed");
        }
        Err(format!("所有下载源均失败：{}", errors.join("；")))
    }
}

/// 校验文件 SHA-256（小写十六进制对比）。
fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let (hash, _) = download_store::hash_archive(path, true, false)
        .map_err(|e| format!("计算离线包 SHA-256 失败: {e}"))?;
    match hash {
        Some(actual) if actual.eq_ignore_ascii_case(expected) => Ok(()),
        _ => Err("离线包 SHA-256 校验失败，文件可能损坏或被篡改".to_string()),
    }
}

/// 解出 Memurai MSI 中的文件载荷，不注册 MSI 原生服务。
///
/// 首选 `msiexec /a`（管理安装，仅解包、无需管理员、不写卸载注册表）；
/// 若 MSI 自定义动作导致 `/a` 失败，则兜底用 `msiexec /i` 配合
/// `INSTALLFOLDER=<staging> INSTALL_SERVICE=0 ADD_INSTALLFOLDER_TO_PATH=0 ADD_FIREWALL_RULE=0`
/// 安装到临时目录后立即取出文件并 `msiexec /x` 清除安装登记（需管理员）。
fn extract_memurai_msi(msi_path: &Path, target_dir: &Path) -> Result<(), String> {
    let staging = target_dir.with_extension("msi-staging");
    let _ = remove_dir_tree(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("创建 MSI 解包目录失败: {e}"))?;
    let msi = msi_path.to_string_lossy();

    let admin_output = run_command_with_timeout(
        "msiexec.exe",
        &["/a", &msi, "/qn", &format!("TARGETDIR={}", staging.display())],
        &[],
        MSI_EXTRACT_TIMEOUT,
    );
    let mut admin_err = if admin_output.success() {
        match find_file_dir(&staging, "memurai.exe", 0) {
            Some(_) => None,
            None => Some("MSI 管理安装结果中未找到 memurai.exe".to_string()),
        }
    } else {
        Some(format!(
            "msiexec /a 失败：{}",
            first_line(&admin_output.summary())
        ))
    };

    // `/a` 未拿到可执行文件时，尝试不安装服务的受控 `/i` 兜底。
    if let Some(err) = &admin_err {
        tracing::warn!(error = %err, "memurai: administrative install unavailable, trying /i fallback");
        if !crate::core::elevation::is_elevated() {
            let _ = remove_dir_tree(&staging);
            return Err(format!(
                "{err}；请右键「以管理员身份运行」本应用，使用不注册原生服务的兜底解包方式"
            ));
        }
        let _ = remove_dir_tree(&staging);
        fs::create_dir_all(&staging).map_err(|e| format!("创建 MSI 解包目录失败: {e}"))?;
        let install_output = run_command_with_timeout(
            "msiexec.exe",
            &[
                "/i",
                &msi,
                "/quiet",
                &format!("INSTALLFOLDER={}", staging.display()),
                "INSTALL_SERVICE=0",
                "ADD_INSTALLFOLDER_TO_PATH=0",
                "ADD_FIREWALL_RULE=0",
            ],
            &[],
            MSI_EXTRACT_TIMEOUT,
        );
        if install_output.success() && find_file_dir(&staging, "memurai.exe", 0).is_some() {
            admin_err = None;
        } else {
            let detail = first_line(&install_output.summary());
            admin_err = Some(format!("{err}；兜底 /i 解包也失败：{detail}"));
        }
        // 清理兜底安装留下的卸载登记（best effort），避免残留 ARP 条目。
        if install_output.success() {
            let _ = run_command_with_timeout(
                "msiexec.exe",
                &["/x", &msi, "/quiet"],
                &[],
                MSI_EXTRACT_TIMEOUT,
            );
        }
    }
    if let Some(err) = admin_err {
        let _ = remove_dir_tree(&staging);
        return Err(err);
    }

    let Some(bin_dir) = find_file_dir(&staging, "memurai.exe", 0) else {
        let _ = remove_dir_tree(&staging);
        return Err("MSI 解包结果中未找到 memurai.exe".to_string());
    };
    fs::create_dir_all(target_dir).map_err(|e| format!("创建部署目录失败: {e}"))?;
    if let Err(err) = copy_dir_tree(&bin_dir, target_dir) {
        let _ = remove_dir_tree(&staging);
        return Err(format!("复制解包文件失败: {err}"));
    }
    let _ = remove_dir_tree(&staging);
    Ok(())
}

/// 在目录树中查找指定文件名，返回其所在目录；`depth` 限制递归层数。
fn find_file_dir(root: &Path, file_name: &str, depth: usize) -> Option<PathBuf> {
    if depth > 4 {
        return None;
    }
    let entries = fs::read_dir(root).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(file_name))
        {
            return Some(root.to_path_buf());
        }
        if path.is_dir() {
            subdirs.push(path);
        }
    }
    for dir in subdirs {
        if let Some(found) = find_file_dir(&dir, file_name, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// 由来源与版本生成 WinSW 服务 id：`redis-community-5.0.14.1` / `redis-memurai-4.1.2`。
pub(crate) fn service_id_for(source: RedisSource, version: &str) -> String {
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
    format!("redis-{}-{}", source.code(), cleaned)
}

/// 版本部署目录：`<存储目录>/apps/redis/<service_id>`。
pub(crate) fn target_dir_for(root: &Path, source: RedisSource, version: &str) -> PathBuf {
    root.join("redis").join(service_id_for(source, version))
}

/// 服务可执行文件名。
pub(crate) fn server_exe(source: RedisSource) -> &'static str {
    match source {
        RedisSource::Community => "redis-server.exe",
        RedisSource::Memurai => "memurai.exe",
    }
}

/// 配置文件名。
pub(crate) fn conf_name(source: RedisSource) -> &'static str {
    match source {
        RedisSource::Community => "redis.windows.conf",
        RedisSource::Memurai => "memurai.conf",
    }
}

/// 路径统一为正斜杠，避免 Redis / Memurai 配置中的反斜杠转义歧义。
fn conf_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// 写服务配置文件：localhost 绑定、独立 data 目录、端口与日志策略。
pub(crate) fn write_server_conf(
    source: RedisSource,
    install_dir: &Path,
    port: u16,
) -> Result<(), String> {
    let data_dir = conf_path(&install_dir.join("data"));
    let log_line = match source {
        // WinSW 捕获 stdout / stderr 到 .out.log / .err.log，无需重复写文件日志。
        RedisSource::Community => r#"logfile """#.to_string(),
        // Memurai 以服务模式运行时控制台日志不可用，需显式写文件日志便于排障。
        RedisSource::Memurai => {
            format!("logfile \"{}\"", conf_path(&install_dir.join("logs").join("memurai.log")))
        }
    };
    let content = format!(
        concat!(
            "bind 127.0.0.1\n",
            "protected-mode yes\n",
            "port {port}\n",
            "dir \"{data_dir}\"\n",
            "dbfilename dump.rdb\n",
            "appendonly no\n",
            "{log_line}\n",
        ),
        port = port,
        data_dir = data_dir,
        log_line = log_line,
    );
    fs::write(install_dir.join(conf_name(source)), content)
        .map_err(|e| format!("写入服务配置失败: {e}"))
}

/// 生成 WinSW 服务配置 xml；文本值做 XML 转义，路径含空格 / 特殊字符安全写入。
pub(crate) fn generate_xml(
    source: RedisSource,
    version: &str,
    install_dir: &Path,
    port: u16,
) -> String {
    let service_id = service_id_for(source, version);
    let workdir = install_dir.to_string_lossy();
    let logs_dir = install_dir.join("logs");
    let logpath = logs_dir.to_string_lossy();
    let conf = install_dir.join(conf_name(source));
    let exe = server_exe(source);

    format!(
        concat!(
            "<service>\n",
            "  <id>{id}</id>\n",
            "  <name>{name}</name>\n",
            "  <description>Redis {version}（{source_label}，端口 {port}）</description>\n",
            "  <executable>{exe}</executable>\n",
            "  <arguments>&quot;{conf}&quot;</arguments>\n",
            "  <workingdirectory>{workdir}</workingdirectory>\n",
            "  <logpath>{logpath}</logpath>\n",
            "  <logmode>roll</logmode>\n",
            "  <startmode>Manual</startmode>\n",
            "</service>"
        ),
        id = escape_xml(&service_id),
        name = escape_xml(source.service_name()),
        version = escape_xml(version),
        source_label = escape_xml(source.label()),
        port = port,
        exe = escape_xml(exe),
        conf = escape_xml(&conf.to_string_lossy()),
        workdir = escape_xml(&workdir),
        logpath = escape_xml(&logpath),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::service_config::ServiceConfig;
    use std::env;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn config_for_test(storage_dir: &str, proxy_enabled: bool) -> RedisConfig {
        RedisConfig {
            service: ServiceConfig {
                storage_dir: storage_dir.to_string(),
                gh_proxy_enabled: proxy_enabled,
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
            "envtoys-redis-svc-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn service_id_and_target_dir_include_source() {
        assert_eq!(
            service_id_for(RedisSource::Community, "5.0.14.1"),
            "redis-community-5.0.14.1"
        );
        assert_eq!(
            service_id_for(RedisSource::Memurai, "4.1.2"),
            "redis-memurai-4.1.2"
        );
        let root = PathBuf::from("D:/EnvToys/apps");
        assert_eq!(
            target_dir_for(&root, RedisSource::Memurai, "4.1.2"),
            PathBuf::from("D:/EnvToys/apps/redis/redis-memurai-4.1.2")
        );
    }

    #[test]
    fn write_server_conf_and_generate_xml_for_both_sources() {
        let dir = temp_dir("conf");
        let install = dir.join("redis-memurai-4.1.2");
        fs::create_dir_all(&install).expect("create install dir");
        write_server_conf(RedisSource::Memurai, &install, 6380).expect("conf");
        let conf = fs::read_to_string(install.join("memurai.conf")).expect("read conf");
        assert!(conf.contains("port 6380"));
        assert!(conf.contains("bind 127.0.0.1"));
        assert!(conf.contains("memurai.log"));
        assert!(!conf.contains('\\'));

        let xml = generate_xml(RedisSource::Memurai, "4.1.2", &install, 6380);
        assert!(xml.contains("<id>redis-memurai-4.1.2</id>"));
        assert!(xml.contains("<executable>memurai.exe</executable>"));
        assert!(xml.contains("memurai.conf&quot;"));
        assert!(xml.contains("端口 6380"));

        let xml_c = generate_xml(RedisSource::Community, "5.0.14.1", &install, 6379);
        assert!(xml_c.contains("<executable>redis-server.exe</executable>"));
        assert!(xml_c.contains("redis.windows.conf&quot;"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_xml_escapes_special_paths() {
        let dir = PathBuf::from("C:/Apps/redis & \"quoted\" <tag>");
        let xml = generate_xml(RedisSource::Community, "5.0.14.1", &dir, 6379);
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;tag&gt;"));
        assert!(!xml.contains("\"quoted\" <tag>"));
    }

    #[test]
    fn deploy_blocks_duplicate_version_or_port() {
        let dir = temp_dir("conflicts");
        let service = RedisService::new(RedisStore::new(dir.join("redis.db")));
        service
            .store
            .upsert(&RedisInstance {
                service_id: "redis-community-5.0.14.1".into(),
                version: "5.0.14.1".into(),
                source: RedisSource::Community,
                service_name: "RedisService".into(),
                port: 6379,
                install_dir: dir.join("apps/redis/redis-community-5.0.14.1").to_string_lossy().into_owned(),
                xml_path: dir.join("apps/redis/redis-community-5.0.14.1.xml").to_string_lossy().into_owned(),
                ..Default::default()
            })
            .expect("seed");

        // 同来源同版本禁止重复部署。
        let err = service
            .deploy(&config_for_test(&dir.to_string_lossy(), false), &dir.join("Redis-x64-5.0.14.1.zip"), RedisSource::Community, 6380)
            .expect_err("duplicate version should fail");
        assert!(err.contains("已部署"), "message: {err}");

        // 跨来源端口全局互斥。
        let err = service
            .deploy(&config_for_test(&dir.to_string_lossy(), false), &dir.join("Memurai-Developer-v4.1.2.msi"), RedisSource::Memurai, 6379)
            .expect_err("port conflict should fail");
        assert!(err.contains("6379"), "message: {err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
