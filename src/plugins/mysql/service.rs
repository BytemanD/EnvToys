//! MySQL 服务层：WinSW 命令封装、zip 解压、`my.ini` 生成、data 初始化与 xml 生成。
//!
//! 命令一律经 `core::command::run_command_with_timeout` 直传子进程（无 shell），
//! 失败时把 stderr/stdout 如实带回；状态解析复用 `core::winsw`，只做保守匹配，
//! 识别不出标 `Unknown`。离线包采用 MySQL 官方 Windows zip（`bin/mysqld.exe`），
//! 首次部署执行 `mysqld --initialize-insecure` 初始化 data 目录（root 空密码）。

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use zip::ZipArchive;

pub(crate) use crate::core::archive::{common_top_dir, extract_zip};
use crate::core::command::{CommandOutput, run_command_with_timeout, spawn_detached};
use crate::core::winsw::{
    ACTION_TIMEOUT, INSTALL_TIMEOUT, STATUS_TIMEOUT, action_args, escape_xml, first_line,
    is_not_installed, now_epoch_secs, parse_status, run_winsw, xml_path_for,
};
use crate::plugins::mysql::config_service::MysqlConfig;
use crate::plugins::mysql::feed::{self, download_candidates};
use crate::plugins::mysql::models::{MysqlInstance, ServiceStatus};
use crate::plugins::mysql::store::MysqlStore;

/// `mysqld --initialize-insecure` 超时：首次建库常需 30~60 秒。
const INIT_TIMEOUT: Duration = Duration::from_secs(180);
/// 在线下载连接 / 读超时；MySQL zip 通常 200~370 MB，读超时按单个 socket 读计。
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// 小于该体积视为错误页 / 不完整响应（最小 MySQL zip 也远超 10 MB）。
const MIN_ARCHIVE_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct MysqlService {
    store: MysqlStore,
}

impl MysqlService {
    pub fn new(store: MysqlStore) -> Self {
        Self { store }
    }

    /// 从数据库读取全部实例，并对每条记录实时查询 WinSW 状态刷新展示。
    pub fn list_instances(&self, cfg: &MysqlConfig) -> Vec<MysqlInstance> {
        let mut instances = self.store.list();
        for inst in instances.iter_mut() {
            let output = run_winsw(cfg.winsw_exe(), "status", &inst.xml_path, STATUS_TIMEOUT);
            let (status, detail) = parse_status(&output);
            inst.status = status;
            inst.status_detail = detail;
        }
        instances.sort_by(|a, b| a.version.cmp(&b.version));
        instances
    }

    /// 部署一个离线 MySQL Windows zip：解压 → 写 `my.ini` → 初始化 data → 生成 WinSW xml → install。
    ///
    /// 版本重复或端口被其他已部署实例占用时直接拒绝，不解压 / 不初始化。
    /// 成功返回新实例；失败时命令输出透传，不编造成功。
    pub fn deploy(
        &self,
        cfg: &MysqlConfig,
        zip_path: &Path,
        port: u16,
    ) -> Result<MysqlInstance, String> {
        if let Some(missing) = cfg.missing_required() {
            return Err(missing.to_string());
        }
        if port == 0 {
            return Err("端口必须在 1~65535 之间".to_string());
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

        // 部署前校验：同版本 / 同端口已存在则禁止重复部署，不解压 / 不初始化。
        if self.store.exists(&service_id) {
            return Err(format!("该版本 {version} 已部署，请勿重复部署"));
        }
        if let Some(conflict) = self.store.list().into_iter().find(|i| i.port == port) {
            return Err(format!(
                "端口 {port} 已被 {} 占用，请为多版本 MySQL 分配不同端口",
                conflict.service_id
            ));
        }

        let target_dir = target_dir_for(&cfg.deploy_root_path(), &version);
        let strip_top = top_dir.as_deref();
        extract_zip(&mut archive, &target_dir, strip_top)?;

        // 校验包内容：必须是包含 bin/mysqld.exe 的 MySQL Windows 离线包。
        let mysqld = target_dir.join("bin").join("mysqld.exe");
        if !mysqld.is_file() {
            let _ = fs::remove_dir_all(&target_dir);
            return Err("压缩包中未找到 bin/mysqld.exe，请选择 MySQL 官方 Windows zip 离线包".into());
        }

        write_my_ini(&target_dir, port)?;
        initialize_data(&target_dir)?;
        tracing::info!(
            version = %version,
            service_id = %service_id,
            port,
            dir = %target_dir.display(),
            "mysql package extracted and initialized"
        );

        let xml = generate_xml(&version, &target_dir, port);
        let xml_path = xml_path_for(&target_dir);
        fs::write(&xml_path, xml).map_err(|e| format!("写入服务配置 xml 失败: {e}"))?;

        let install = run_winsw(
            cfg.winsw_exe(),
            "install",
            &xml_path.to_string_lossy(),
            INSTALL_TIMEOUT,
        );
        if !install.success() {
            return Err(format!("WinSW 安装失败：{}", first_line(&install.summary())));
        }

        let status_out = run_winsw(
            cfg.winsw_exe(),
            "status",
            &xml_path.to_string_lossy(),
            STATUS_TIMEOUT,
        );
        let (status, detail) = parse_status(&status_out);

        let instance = MysqlInstance {
            service_id,
            version,
            service_name: "MysqlService".to_string(),
            port,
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
    pub fn start(&self, cfg: &MysqlConfig, xml_path: &str) -> bool {
        spawn_detached(cfg.winsw_exe(), &action_args("start", xml_path), &[])
    }

    /// 停止服务：`<WinSW.exe> stop <xml路径> --no-wait`。
    pub fn stop(&self, cfg: &MysqlConfig, xml_path: &str) -> bool {
        spawn_detached(cfg.winsw_exe(), &action_args("stop", xml_path), &[])
    }

    /// 重新安装服务：`<WinSW.exe> install <xml路径>`（复用现有目录 / my.ini / data，不重新初始化）。
    pub fn install(&self, cfg: &MysqlConfig, xml_path: &str) -> CommandOutput {
        run_winsw(cfg.winsw_exe(), "install", xml_path, INSTALL_TIMEOUT)
    }

    /// 卸载服务：`<WinSW.exe> uninstall <xml路径>`（移除 WinSW 注册表项，本地文件保留）。
    pub fn uninstall(&self, cfg: &MysqlConfig, xml_path: &str) -> CommandOutput {
        run_winsw(cfg.winsw_exe(), "uninstall", xml_path, ACTION_TIMEOUT)
    }

    /// 删除实例：先尽力走 WinSW 卸载，再移除本地部署目录（含 data）与 xml。
    ///
    /// 本地文件全部清理后才删除 DB 记录；若目录 / xml 仍残留，保留 DB 记录并返回错误，
    /// 便于重试，不编造删除成功。
    pub fn delete_local(&self, cfg: &MysqlConfig, instance: &MysqlInstance) -> Result<(), String> {
        if instance.xml_path.trim().is_empty() {
            return Err("缺少 WinSW 配置文件路径".to_string());
        }
        let uninstall = self.uninstall(cfg, &instance.xml_path);
        let mut errs: Vec<String> = Vec::new();
        // 已卸载（服务未注册）的实例直接删本地文件，不把 uninstall 的 1060 当作失败。
        if !uninstall.success() && !is_not_installed(&uninstall) {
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

    /// 查询单个实例当前状态；status 命令经统一封装，输出与退出码由命令层记录。
    pub fn check_status(&self, cfg: &MysqlConfig, xml_path: &str) -> (ServiceStatus, String) {
        let output = run_winsw(cfg.winsw_exe(), "status", xml_path, STATUS_TIMEOUT);
        parse_status(&output)
    }

    /// 在线压缩包缓存目录：`<存储目录>/apps/mysql/downloads`。
    pub fn download_dir(&self, cfg: &MysqlConfig) -> PathBuf {
        cfg.deploy_root_path().join("mysql").join("downloads")
    }

    /// 在线下载指定版本的 Windows zip，返回可直接交给 `deploy` 的本地路径。
    ///
    /// 已缓存且校验值匹配的包直接复用；否则按官方 CDN / 国内镜像 / 官方归档顺序尝试，
    /// 校验最小体积与可选 SHA-256 后原子落盘，避免半截包污染缓存。
    pub fn prepare_online_archive(
        &self,
        cfg: &MysqlConfig,
        version: &str,
        sha256: Option<&str>,
    ) -> Result<PathBuf, String> {
        let candidates = download_candidates(version);
        if candidates.is_empty() {
            return Err(format!("无法为版本 {version} 生成下载地址"));
        }
        let dir = self.download_dir(cfg);
        fs::create_dir_all(&dir).map_err(|e| format!("创建下载缓存目录失败: {e}"))?;
        let target = dir.join(feed::archive_name(version));
        let temp = dir.join(format!("{}.part", feed::archive_name(version)));

        if target.is_file() {
            let cached = hash_file(&target)?;
            if cached.0 >= MIN_ARCHIVE_BYTES
                && sha256.is_none_or(|expected| cached.1 == expected.to_ascii_lowercase())
            {
                return Ok(target);
            }
            let _ = fs::remove_file(&target);
        }

        let mut errors = Vec::new();
        for (idx, url) in candidates.iter().enumerate() {
            match download_candidate(url, &temp, sha256) {
                Ok(()) => {
                    if let Err(err) = fs::rename(&temp, &target) {
                        let _ = fs::remove_file(&temp);
                        return Err(format!("保存下载归档失败: {err}"));
                    }
                    return Ok(target);
                }
                Err(err) => {
                    let _ = fs::remove_file(&temp);
                    errors.push(format!("{url}: {err}"));
                }
            }
            tracing::warn!(attempt = idx + 1, url, "mysql download: candidate failed");
        }
        Err(format!("所有下载源均失败：{}", errors.join("；")))
    }
}

/// 从单个候选地址流式下载并校验体积 / SHA-256。
fn download_candidate(url: &str, dest: &Path, expected_sha256: Option<&str>) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(DOWNLOAD_CONNECT_TIMEOUT)
        .timeout_read(DOWNLOAD_READ_TIMEOUT)
        .timeout_write(DOWNLOAD_READ_TIMEOUT)
        .build();
    let response = agent
        .get(url)
        .call()
        .map_err(|err| format!("请求失败: {err}"))?;
    let mut reader = response.into_reader();
    let mut file = File::create(dest).map_err(|e| format!("创建临时文件失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|e| format!("读取响应失败: {e}"))?;
        if read == 0 {
            break;
        }
        file.write_all(&buf[..read])
            .map_err(|e| format!("写入临时文件失败: {e}"))?;
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    drop(file);
    if total < MIN_ARCHIVE_BYTES {
        return Err(format!("响应体积过小（{total} 字节），可能为错误页"));
    }
    let actual = hex::encode(hasher.finalize());
    if let Some(expected) = expected_sha256
        && actual != expected.to_ascii_lowercase()
    {
        return Err("SHA-256 校验失败：归档可能损坏或被篡改".into());
    }
    Ok(())
}

/// 计算文件体积与 SHA-256（流式）。
fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path).map_err(|e| format!("读取归档失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|e| format!("读取归档失败: {e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    Ok((total, hex::encode(hasher.finalize())))
}

/// 从文件名 / 目录名中解析 MySQL 版本号；识别不出返回 `None`。
///
/// 主命名 `mysql-8.0.40-winx64.zip`，先去压缩后缀与 `mysql-` 前缀，
/// 再从首个数字开始截取 `主版本.次版本.补丁` 形式，自动忽略 `-winx64` 等平台后缀。
pub(crate) fn parse_version(name: &str) -> Option<String> {
    let mut trimmed = name.trim();
    for suffix in [".zip", ".tar.gz", ".tar"] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            trimmed = stripped;
        }
    }
    if let Some(rest) = trimmed.strip_prefix("mysql-") {
        trimmed = rest;
    }

    let chunk = trimmed.split([' ', '/', '\\']).next()?;
    let start = chunk.find(|c: char| c.is_ascii_digit())?;
    let rest = &chunk[start..];
    let core: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let core = core.trim_end_matches('.');
    let mut parts = core.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    if major.is_empty() || minor.is_empty() {
        return None;
    }
    Some(core.to_string())
}

/// 由版本号生成 WinSW 服务 id：`mysql-<版本>`；非法字符收敛为 `-`。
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
    format!("mysql-{cleaned}")
}

/// 版本部署目录：`<存储目录>/apps/mysql/mysql-<版本>`。
pub(crate) fn target_dir_for(root: &Path, version: &str) -> PathBuf {
    root.join("mysql").join(service_id_for(version))
}

/// 实例配置文件路径：`<安装目录>/my.ini`。
pub(crate) fn my_ini_path(install_dir: &Path) -> PathBuf {
    install_dir.join("my.ini")
}

/// 把 Windows 路径规整为 MySQL 配置文件可接受的正斜杠形式。
fn mysql_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// 写入 `my.ini`：basedir / datadir / port 与 utf8mb4 默认字符集。
pub(crate) fn write_my_ini(install_dir: &Path, port: u16) -> Result<(), String> {
    let basedir = mysql_path(install_dir);
    let datadir = mysql_path(&install_dir.join("data"));
    let content = format!(
        concat!(
            "[mysqld]\n",
            "basedir={basedir}\n",
            "datadir={datadir}\n",
            "port={port}\n",
            "character-set-server=utf8mb4\n",
            "default-storage-engine=INNODB\n",
            "\n",
            "[client]\n",
            "port={port}\n",
            "default-character-set=utf8mb4\n",
        ),
        basedir = basedir,
        datadir = datadir,
        port = port,
    );
    fs::write(my_ini_path(install_dir), content)
        .map_err(|e| format!("写入 my.ini 失败: {e}"))
}

/// 首次部署初始化 data 目录（`mysqld --initialize-insecure`，root 初始空密码）。
///
/// 以 `data/mysql` 系统库目录作为已初始化标记；重复部署或上次 install 失败重试时跳过，
/// 避免二次初始化破坏已有数据。
fn initialize_data(install_dir: &Path) -> Result<(), String> {
    let data_dir = install_dir.join("data");
    if data_dir.join("mysql").is_dir() {
        return Ok(());
    }
    fs::create_dir_all(&data_dir).map_err(|e| format!("创建 data 目录失败: {e}"))?;
    let mysqld = install_dir.join("bin").join("mysqld.exe");
    let ini = my_ini_path(install_dir);
    let defaults_arg = format!("--defaults-file={}", ini.to_string_lossy());
    let output = run_command_with_timeout(
        &mysqld,
        &[&defaults_arg, "--initialize-insecure"],
        &[],
        INIT_TIMEOUT,
    );
    if !output.success() {
        return Err(format!(
            "初始化 MySQL data 目录失败：{}",
            first_line(&output.summary())
        ));
    }
    Ok(())
}

/// 生成 WinSW 服务配置 xml；文本值做 XML 转义，路径含空格 / 特殊字符安全写入。
pub(crate) fn generate_xml(version: &str, install_dir: &Path, port: u16) -> String {
    let service_id = service_id_for(version);
    let workdir = install_dir.to_string_lossy();
    let log_dir = install_dir.join("logs");
    let logpath = log_dir.to_string_lossy();
    let ini = my_ini_path(install_dir);

    format!(
        concat!(
            "<service>\n",
            "  <id>{id}</id>\n",
            "  <name>MysqlService</name>\n",
            "  <description>MySQL 服务（端口 {port}）</description>\n",
            "  <executable>bin\\mysqld.exe</executable>\n",
            "  <arguments>--defaults-file=&quot;{ini}&quot;</arguments>\n",
            "  <workingdirectory>{workdir}</workingdirectory>\n",
            "  <logpath>{logpath}</logpath>\n",
            "  <logmode>roll</logmode>\n",
            "  <startmode>Manual</startmode>\n",
            "</service>"
        ),
        id = escape_xml(&service_id),
        port = port,
        ini = escape_xml(&ini.to_string_lossy()),
        workdir = escape_xml(&workdir),
        logpath = escape_xml(&logpath),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::service_config::ServiceConfig;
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
            "envtoys-mysql-svc-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn test_config(root: &Path) -> MysqlConfig {
        MysqlConfig {
            service: ServiceConfig {
                storage_dir: root.to_string_lossy().into_owned(),
                winsw_exe: "winsw.exe".into(),
                ..Default::default()
            },
            default_port: 3306,
        }
    }

    fn make_minimal_zip(dir: &Path, name: &str, top: &str) -> PathBuf {
        let zip_path = dir.join(name);
        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        writer
            .start_file(format!("{top}/bin/mysqld.exe"), options)
            .expect("start file");
        writer.write_all(b"fake-mysqld").expect("write");
        writer.finish().expect("finish zip");
        zip_path
    }

    #[test]
    fn parse_version_extracts_mysql_semver_without_platform_suffix() {
        assert_eq!(parse_version("mysql-8.0.40-winx64.zip").as_deref(), Some("8.0.40"));
        assert_eq!(parse_version("mysql-8.4.3-winx64.zip").as_deref(), Some("8.4.3"));
        assert_eq!(parse_version("mysql-5.7.44-winx64.zip").as_deref(), Some("5.7.44"));
        assert_eq!(parse_version("mysql-8.0.40.zip").as_deref(), Some("8.0.40"));
        assert_eq!(parse_version("mysql-8.0.40-winx64").as_deref(), Some("8.0.40"));
        assert_eq!(parse_version("mysql-winx64.zip"), None);
        assert_eq!(parse_version("unknown.zip"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn service_id_and_target_dir_follow_mysql_layout() {
        assert_eq!(service_id_for("8.0.40"), "mysql-8.0.40");
        assert_eq!(service_id_for("JDK 21"), "mysql-jdk-21");
        let root = PathBuf::from("D:/EnvToys/apps");
        assert_eq!(
            target_dir_for(&root, "8.0.40"),
            PathBuf::from("D:/EnvToys/apps/mysql/mysql-8.0.40")
        );
    }

    #[test]
    fn write_my_ini_uses_forward_slashes_and_port() {
        let dir = temp_dir("myini");
        let install = dir.join("mysql-8.0.40");
        fs::create_dir_all(&install).expect("create install dir");
        write_my_ini(&install, 3307).expect("write my.ini");
        let text = fs::read_to_string(my_ini_path(&install)).expect("read");
        assert!(text.contains("[mysqld]"));
        assert!(text.contains("[client]"));
        assert!(text.contains("port=3307"));
        assert!(text.contains("character-set-server=utf8mb4"));
        assert!(!text.contains('\\'), "MySQL 配置文件路径应使用正斜杠");
        assert!(text.contains("data"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_xml_escapes_ini_path_and_keeps_mysqld_executable() {
        let install_dir = PathBuf::from("D:/Apps/mysql/mysql-8.0.40");
        let xml = generate_xml("8.0.40", &install_dir, 3307);

        assert!(xml.contains("<id>mysql-8.0.40</id>"));
        assert!(xml.contains("<name>MysqlService</name>"));
        assert!(xml.contains("<executable>bin\\mysqld.exe</executable>"));
        assert!(xml.contains("--defaults-file=&quot;"));
        assert!(xml.contains("my.ini&quot;"));
        assert!(xml.contains("<startmode>Manual</startmode>"));
        assert!(xml.contains("端口 3307"));

        let special_dir = PathBuf::from("C:/MySQL/path & \"quoted\" <tag>");
        let xml = generate_xml("8.0.40", &special_dir, 3306);
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;tag&gt;"));
        assert!(!xml.contains("\"quoted\" <tag>"));
    }

    #[test]
    fn deploy_rejects_non_mysql_zip_and_cleans_extracted_dir() {
        let dir = temp_dir("bad-zip");
        let store = MysqlStore::new(dir.join("mysql.db"));
        let service = MysqlService::new(store);
        let zip_path = dir.join("mysql-8.0.40-winx64.zip");
        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("mysql-8.0.40-winx64/readme.txt", SimpleFileOptions::default())
            .expect("start file");
        writer.write_all(b"not mysql").expect("write");
        writer.finish().expect("finish zip");

        let err = service
            .deploy(&test_config(&dir), &zip_path, 3306)
            .expect_err("非 MySQL 包应报错");
        assert!(err.contains("bin/mysqld.exe"), "message: {err}");
        assert!(!target_dir_for(&dir, "8.0.40").exists(), "校验失败应清理解压目录");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deploy_blocked_on_duplicate_version_or_port() {
        let dir = temp_dir("dup");
        let store = MysqlStore::new(dir.join("mysql.db"));
        let service = MysqlService::new(store);
        service
            .store
            .upsert(&MysqlInstance {
                service_id: "mysql-8.0.40".into(),
                version: "8.0.40".into(),
                service_name: "MysqlService".into(),
                port: 3306,
                install_dir: dir.join("mysql/mysql-8.0.40").to_string_lossy().into_owned(),
                xml_path: dir.join("mysql/mysql-8.0.40.xml").to_string_lossy().into_owned(),
                source_zip: "mysql-8.0.40-winx64.zip".into(),
                created_at: 0,
                ..Default::default()
            })
            .expect("seed");

        let zip_dup = make_minimal_zip(&dir, "mysql-8.0.40-winx64.zip", "mysql-8.0.40-winx64");
        let err = service
            .deploy(&test_config(&dir), &zip_dup, 3307)
            .expect_err("同版本应被拦截");
        assert!(err.contains("已部署"), "message: {err}");

        let zip_other = make_minimal_zip(&dir, "mysql-8.0.39-winx64.zip", "mysql-8.0.39-winx64");
        let err = service
            .deploy(&test_config(&dir), &zip_other, 3306)
            .expect_err("同端口应被拦截");
        assert!(err.contains("3306"), "message: {err}");
        assert_eq!(service.store.list().len(), 1, "拦截后不得落第二条记录");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deploy_gate_passes_for_fresh_version_and_port() {
        let dir = temp_dir("fresh");
        let store = MysqlStore::new(dir.join("mysql.db"));
        let service = MysqlService::new(store);
        let zip_path = make_minimal_zip(&dir, "mysql-8.0.40-winx64.zip", "mysql-8.0.40-winx64");
        let cfg = test_config(&dir);

        // 门禁放行后进入初始化阶段，fake mysqld 不可用导致失败，但不得报重复 / 端口冲突。
        let err = service
            .deploy(&cfg, &zip_path, 3306)
            .expect_err("初始化应失败");
        assert!(!err.contains("已部署"), "message: {err}");
        assert!(!err.contains("占用"), "message: {err}");
        assert!(err.contains("初始化"), "message: {err}");
        // my.ini 已写入，便于排查；data 目录已创建。
        assert!(my_ini_path(&target_dir_for(&cfg.deploy_root_path(), "8.0.40")).is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_file_reports_size_and_sha256() {
        let dir = temp_dir("hash");
        let path = dir.join("sample.zip");
        fs::write(&path, b"mysql-archive-bytes").expect("write");
        let (size, hash) = hash_file(&path).expect("hash");
        assert_eq!(size, 19);
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_online_archive_reuses_verified_cache_without_network() {
        let dir = temp_dir("cache");
        let cfg = test_config(&dir);
        let service = MysqlService::new(MysqlStore::new(dir.join("mysql.db")));
        let name = feed::archive_name("8.0.46");
        let cached = service.download_dir(&cfg).join(&name);
        fs::create_dir_all(cached.parent().unwrap()).expect("create cache dir");
        let content = vec![b'z'; MIN_ARCHIVE_BYTES as usize + 1];
        fs::write(&cached, &content).expect("write cache");
        let (_, sha) = hash_file(&cached).expect("hash cache");

        let result = service
            .prepare_online_archive(&cfg, "8.0.46", Some(&sha))
            .expect("cached archive should be reused");
        assert_eq!(result, cached);
        assert!(result.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_local_rejects_missing_xml_path() {
        let dir = temp_dir("delete-no-xml");
        let service = MysqlService::new(MysqlStore::new(dir.join("mysql.db")));
        let instance = MysqlInstance {
            service_id: "mysql-8.0.40".into(),
            install_dir: dir.join("mysql/mysql-8.0.40").to_string_lossy().into_owned(),
            ..Default::default()
        };
        let err = service
            .delete_local(&test_config(&dir), &instance)
            .expect_err("缺少 xml 路径应报错");
        assert!(err.contains("WinSW 配置文件路径"), "message: {err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
