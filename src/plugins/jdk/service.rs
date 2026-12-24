//! JDK 服务层：归档包下载 / 校验 / 解压安装、本机 JDK 导入、默认 JAVA_HOME 切换与安全卸载。
//!
//! 安装流程仿 JetBrains `JdkInstaller`：不运行 `.exe` / `.msi` 安装器，而是下载 zip 归档，
//! 校验大小与 SHA-256，剥离顶层目录解压到暂存目录，验证 `bin/java` 与 `bin/javac` 后
//! 原子改名到应用指定的安装根目录。任何步骤失败都会清理暂存目录与临时下载文件。
//! 本模块所有方法均为阻塞操作，调用方必须在后台执行器里执行。

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::core::archive::{common_top_dir, extract_zip, remove_dir_tree};
use crate::core::command::run_command_with_timeout;
use crate::core::gh_proxy::download_candidates;
use crate::core::service_config::ServiceConfig;
use crate::core::user_env::{self, UserEnvOutcome};
use crate::plugins::jdk::config_service::JdkConfig;
use crate::plugins::jdk::feed::is_sha256_hex;
use crate::plugins::jdk::models::{
    JdkInstall, JdkRelease, install_id, is_java_home, java_executable, parse_java_version,
    parse_major, resolve_java_home,
};
use crate::plugins::jdk::store::{JdkStore, now_epoch_secs};

const JAVA_VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
pub struct JdkService {
    store: JdkStore,
    /// 仅用于单测注入临时安装根；正常运行时始终动态读取「存储目录」下的 `apps/jdks`。
    config_override: Option<JdkConfig>,
}

impl Default for JdkService {
    fn default() -> Self {
        Self::new(JdkStore::default())
    }
}

impl JdkService {
    pub fn new(store: JdkStore) -> Self {
        Self {
            store,
            config_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_config(config: JdkConfig, store: JdkStore) -> Self {
        Self {
            store,
            config_override: Some(config),
        }
    }

    /// 当前有效 JDK 安装根目录（`<存储目录>/apps/jdks`）。
    pub fn install_root(&self) -> PathBuf {
        self.config_override
            .clone()
            .unwrap_or_else(JdkConfig::load)
            .install_root
    }

    pub fn list_installs(&self) -> Vec<JdkInstall> {
        self.store.list()
    }

    pub fn default_java_home(&self) -> Option<String> {
        self.store.default_install().map(|i| i.java_home)
    }

    pub fn set_default(&self, id: &str) -> Result<(), String> {
        self.store.set_default(id)
    }

    /// 把当前默认 JAVA_HOME 写入通用服务运行环境配置（供 Nacos WinSW XML 使用）。
    pub fn apply_default_to_service_config(&self) -> Result<String, String> {
        let home = self
            .default_java_home()
            .ok_or_else(|| "请先安装或选择默认 JDK".to_string())?;
        let mut cfg = ServiceConfig::load();
        cfg.java_home = home.clone();
        cfg.save();
        Ok(home)
    }

    /// 把当前默认 JDK 写进用户级 `JAVA_HOME`，并确保用户级 PATH 含 `%JAVA_HOME%\bin`。
    ///
    /// 只改当前用户，不需要管理员权限；系统级变量与其他软件的服务不受影响。
    pub fn apply_default_to_user_env(&self) -> Result<UserEnvOutcome, String> {
        let home = self
            .default_java_home()
            .ok_or_else(|| "请先安装或选择默认 JDK".to_string())?;
        user_env::apply_java_home(Path::new(&home))
    }

    /// 安装一条 JDK 归档（在线下载或本地 zip）。成功后写入 SQLite，若尚无默认 JDK 则自动设为默认。
    pub fn install(&self, release: &JdkRelease) -> Result<JdkInstall, String> {
        let prep = self.prepare_archive(release)?;
        self.install_from_archive(release, prep)
    }

    /// 第一阶段：校验条目、准备安装目录并下载（或读取本地）归档，完成大小 / SHA-256 校验。
    /// 返回的 [`PreparedArchive`] 交给 [`Self::install_from_archive`] 完成解压落盘。
    pub fn prepare_archive(&self, release: &JdkRelease) -> Result<PreparedArchive, String> {
        tracing::info!(
            version = %release.version,
            archive = %release.archive_name,
            "jdk install: prepare start"
        );
        let local_archive = validate_release(release)?;
        let root = self.install_root();
        tracing::info!(root = %root.display(), "jdk install: resolved install root");
        fs::create_dir_all(&root).map_err(|e| {
            tracing::error!(root = %root.display(), error = %e, "jdk install: create root dir failed");
            format!("创建 JDK 安装根目录失败: {e}")
        })?;

        let name = unique_dir_name(&root, &self.store, &release.id);
        let install_dir = root.join(&name);
        let nanos = now_nanos();
        let staging = root.join(format!(".{name}-staging-{nanos}"));
        let temp_zip = env::temp_dir().join(format!("envtoys-jdk-{name}-{nanos}.zip"));
        tracing::debug!(install_dir = %install_dir.display(), staging = %staging.display(), "jdk install: staging planned");

        let mut cleanup = Cleanup::new();
        cleanup.push(staging.clone());

        let (archive_path, size, hash, downloaded) = if let Some(path) = local_archive {
            tracing::info!(path = %path.display(), "jdk install: has local archive");
            let (size, hash) = hash_file(&path)?;
            (path, size, hash, false)
        } else {
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(DOWNLOAD_CONNECT_TIMEOUT)
                .timeout_read(DOWNLOAD_READ_TIMEOUT)
                .timeout_write(DOWNLOAD_READ_TIMEOUT)
                .build();
            let proxy_enabled = ServiceConfig::load().gh_proxy_enabled;
            let candidates = download_candidates(release.url.as_str(), proxy_enabled);
            tracing::info!(
                url = %release.url,
                proxy_enabled,
                candidates = candidates.len(),
                "jdk install: starting download"
            );
            let (size, hash) = download_to_temp(&agent, &candidates, &temp_zip)?;
            cleanup.push(temp_zip.clone());
            (temp_zip, size, hash, true)
        };

        tracing::info!(size, hash = %hash, "jdk install: archive staged; checksum step");
        if release.size > 0 && size != release.size {
            tracing::error!(expected = release.size, actual = size, "jdk install: size mismatch");
            return Err(format!(
                "归档大小校验失败：期望 {} 字节，实际 {} 字节",
                release.size, size
            ));
        }
        if !release.sha256.is_empty() && hash != release.sha256 {
            tracing::error!(expected = %release.sha256, actual = %hash, "jdk install: sha256 mismatch");
            return Err("SHA-256 校验失败：归档可能损坏或被篡改".to_string());
        }

        Ok(PreparedArchive {
            archive_path,
            hash,
            downloaded,
            staging,
            install_dir,
            cleanup,
        })
    }

    /// 第二阶段：从已校验归档解压、探测版本并原子落盘，写入 SQLite。
    pub fn install_from_archive(
        &self,
        release: &JdkRelease,
        mut prep: PreparedArchive,
    ) -> Result<JdkInstall, String> {
        let archive_file = File::open(&prep.archive_path).map_err(|e| {
            tracing::error!(path = %prep.archive_path.display(), error = %e, "jdk install: open archive failed");
            format!("打开归档失败: {e}")
        })?;
        let mut archive = ZipArchive::new(archive_file).map_err(|e| {
            tracing::error!(error = %e, "jdk install: read zip archive failed");
            format!("读取 zip 归档失败: {e}")
        })?;
        let top = common_top_dir(&archive);
        tracing::info!(top = ?top, staging = %prep.staging.display(), "jdk install: extracting archive");
        extract_zip(&mut archive, &prep.staging, top.as_deref())?;

        let extracted_home = resolve_java_home(&prep.staging).ok_or_else(|| {
            tracing::error!(staging = %prep.staging.display(), "jdk install: java home not found after extract");
            "归档中未找到 bin/java 与 bin/javac，不是可用的 JDK zip".to_string()
        })?;
        let home_rel = extracted_home.strip_prefix(&prep.staging).unwrap_or(Path::new(""));
        let java_home_final = prep.install_dir.join(home_rel);
        tracing::info!(extracted_home = %extracted_home.display(), "jdk install: java home resolved in staging");

        let (version, major) = probe_java_version(&extracted_home, &release.version);
        tracing::info!(version = %version, major, "jdk install: probed java version");
        tracing::info!(from = %prep.staging.display(), to = %prep.install_dir.display(), "jdk install: renaming staging to install dir");
        fs::rename(&prep.staging, &prep.install_dir)
            .map_err(|e| {
                tracing::error!(error = %e, from = %prep.staging.display(), to = %prep.install_dir.display(), "jdk install: rename/relocate failed");
                format!("安装目录落盘失败: {e}")
            })?;
        if prep.downloaded {
            let _ = fs::remove_file(&prep.archive_path);
        }
        prep.cleanup.disarm();

        let id = prep.install_dir.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("jdk")
            .to_ascii_lowercase();
        let mut install = JdkInstall {
            id,
            vendor: release.vendor.clone(),
            version,
            major,
            install_dir: prep.install_dir.to_string_lossy().to_string(),
            java_home: java_home_final.to_string_lossy().to_string(),
            source_url: release.url.clone(),
            sha256: prep.hash,
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&install)?;
        if self.store.default_install().is_none() {
            let _ = self.store.set_default(&install.id);
            install.is_default = true;
        }
        tracing::info!(id = %install.id, java_home = %install.java_home, "jdk install: completed");
        Ok(install)
    }

    /// 导入本机已安装的 JDK（只登记记录，不移动或删除用户目录）。
    pub fn import_local(&self, java_home: &Path) -> Result<JdkInstall, String> {
        let java_home = if java_home.is_absolute() {
            java_home.to_path_buf()
        } else {
            env::current_dir().unwrap_or_default().join(java_home)
        };
        if !is_java_home(&java_home) {
            return Err("所选目录不是有效的 JAVA_HOME（缺少 bin/java 与 bin/javac）".to_string());
        }
        let (version, major) = probe_java_version(&java_home, "unknown");
        let mut id = install_id("本机", &version);
        let mut suffix = 1;
        while self.store.exists(&id) {
            id = format!("{}-{suffix}", install_id("本机", &version));
            suffix += 1;
        }
        let path_text = java_home.to_string_lossy().to_string();
        let mut install = JdkInstall {
            id,
            vendor: "本机".to_string(),
            version,
            major,
            install_dir: path_text.clone(),
            java_home: path_text,
            source_url: String::new(),
            sha256: String::new(),
            is_default: false,
            managed: false,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&install)?;
        if self.store.default_install().is_none() {
            let _ = self.store.set_default(&install.id);
            install.is_default = true;
        }
        Ok(install)
    }

    /// 卸载：仅对 EnvToys 自己管理的目录做删除，且必须位于配置的安装根目录下；
    /// 导入的本机 JDK 只移除记录。若卸载的是默认 JDK，自动把第一个剩余项设为默认。
    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        let install = self
            .store
            .find(id)
            .ok_or_else(|| "未找到对应的 JDK 记录".to_string())?;
        if install.managed {
            let dir = Path::new(&install.install_dir);
            if !is_managed_dir_under_root(dir, &self.install_root()) {
                return Err("安装目录不在 EnvToys 管理目录内，拒绝自动删除；请手动删除后移除记录".to_string());
            }
            if dir.exists() {
                remove_dir_tree(dir).map_err(|e| format!("删除 JDK 目录失败: {e}"))?;
            }
        }
        self.store.remove(id)?;
        if install.is_default {
            if let Some(next) = self.store.list().first() {
                let _ = self.store.set_default(&next.id);
            }
        }
        Ok(())
    }
}

/// 校验发行条目：本地 zip 必须存在，在线地址必须为 https，SHA-256 格式合法。
fn validate_release(release: &JdkRelease) -> Result<Option<PathBuf>, String> {
    if !release.sha256.is_empty() && !is_sha256_hex(&release.sha256) {
        return Err("SHA-256 校验值格式不正确（需 64 位十六进制）".to_string());
    }
    if let Some(path) = release.local_path.as_ref() {
        if !path.is_file() {
            return Err("本地 zip 文件不存在".to_string());
        }
        return Ok(Some(path.clone()));
    }
    if !release.url.to_ascii_lowercase().starts_with("https://") {
        return Err("下载源必须使用 https:// 地址".to_string());
    }
    Ok(None)
}

/// 计算唯一目录名，避免与已有目录或数据库记录重名。
pub fn unique_dir_name(root: &Path, store: &JdkStore, base: &str) -> String {
    let base = if base.is_empty() { "jdk" } else { base };
    let mut candidate = base.to_string();
    let mut suffix = 1;
    while root.join(&candidate).exists() || store.exists(&candidate.to_ascii_lowercase()) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

/// 安全管理边界：待删除的安装目录必须是根目录的直接或深层子目录，且路径中不含 `..`。
/// Windows 盘符前缀由 `starts_with` 负责比对，不应一概拒绝。
pub fn is_managed_dir_under_root(dir: &Path, root: &Path) -> bool {
    if dir == root || !dir.starts_with(root) {
        return false;
    }
    dir.components().count() > root.components().count()
        && dir.components().all(|c| !matches!(c, Component::ParentDir))
        && root.components().all(|c| !matches!(c, Component::ParentDir))
}

/// 候选开始持续下载后，若在该窗口内没有读到任何新数据则判定为“卡住”，切到下一个候选。
const STALL_WINDOW: Duration = Duration::from_secs(20);

/// 低速判定窗口：在 `SLOW_WINDOW` 内累计下载量低于 `MIN_BYTES_PER_WINDOW` 即视为龟速，切下一候选。
const SLOW_WINDOW: Duration = Duration::from_secs(10);
/// 低速窗口内最少应下载的字节数（约 250 KB/s；代理快时可达 1 MB/s，200 KB/s 也判为偏低）。
const MIN_BYTES_PER_WINDOW: u64 = 250 * 1024 * 10;

/// 按候选地址顺序下载归档到临时文件，任一候选成功即返回；全部失败才报错。
/// 单个候选在 `STALL_WINDOW` 内读不到新数据视为卡死；在 `SLOW_WINDOW` 内流量过低视为龟速，
/// 均中断并回退下一候选。
fn download_to_temp(
    agent: &ureq::Agent,
    candidates: &[String],
    dest: &Path,
) -> Result<(u64, String), String> {
    let mut errors: Vec<String> = Vec::new();
    for (idx, url) in candidates.iter().enumerate() {
        tracing::info!(attempt = idx + 1, url, "jdk download: trying candidate");
        match agent.get(url).call() {
            Ok(response) => {
                let mut reader = response.into_reader();
                match stream_to_file_and_hash(&mut reader, dest, STALL_WINDOW, SLOW_WINDOW, MIN_BYTES_PER_WINDOW) {
                    Ok(pair) => {
                        tracing::info!(attempt = idx + 1, size = pair.0, "jdk download: candidate succeeded");
                        return Ok(pair);
                    }
                    Err(err) => {
                        tracing::warn!(url, error = %err, "jdk download: candidate write/stall/slow failed");
                        errors.push(format!("{url}: {err}"));
                    }
                }
            }
            Err(err) => {
                tracing::warn!(url, error = %err, "jdk download: candidate request failed");
                errors.push(format!("{url}: {err}"));
            }
        }
    }
    tracing::error!(errors = %errors.join("；"), "jdk download: all candidates failed");
    Err(format!("所有下载源均失败：{}", errors.join("；")))
}

/// 流式写入文件并计算 size / SHA-256，避免整包读入内存。
/// - 相邻两次成功读取间隔超过 `stall_window` 视为卡死；
/// - 一个 `slow_window` 内累计字节低于 `min_bytes_per_window` 视为龟速；
/// 二者都返回错误以便切换候选。
fn stream_to_file_and_hash<R: Read>(
    reader: &mut R,
    dest: &Path,
    stall_window: Duration,
    slow_window: Duration,
    min_bytes_per_window: u64,
) -> Result<(u64, String), String> {
    let mut file = File::create(dest).map_err(|e| format!("创建临时归档失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    let mut last_progress = SystemTime::now();
    let mut window_start = SystemTime::now();
    let mut window_bytes = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("读取归档数据失败: {e}"))?;
        if n == 0 {
            break;
        }
        if SystemTime::now().duration_since(last_progress).unwrap_or_default() > stall_window {
            return Err(format!(
                "下载在 {} 秒内无新数据，判定卡死，切换下一镜像",
                stall_window.as_secs()
            ));
        }
        last_progress = SystemTime::now();
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| format!("写入临时归档失败: {e}"))?;
        total += n as u64;
        window_bytes += n as u64;

        let elapsed = SystemTime::now().duration_since(window_start).unwrap_or_default();
        if elapsed >= slow_window {
            if window_bytes < min_bytes_per_window {
                let kb_s = (window_bytes as f64 / 1024.0) / elapsed.as_secs_f64().max(1.0);
                return Err(format!(
                    "下载速度过低（约 {kb_s:.1} KB/s），判定龟速，切换下一镜像"
                ));
            }
            window_start = SystemTime::now();
            window_bytes = 0;
        }
    }
    file.flush().map_err(|e| format!("刷新临时归档失败: {e}"))?;
    Ok((total, hex::encode(hasher.finalize())))
}

pub fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path).map_err(|e| format!("打开归档失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("读取归档失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((total, hex::encode(hasher.finalize())))
}

/// 读取 `java -version` 并解析版本；拿不到时回退到发布条目的版本字符串。
fn probe_java_version(java_home: &Path, fallback: &str) -> (String, u32) {
    let exe = java_executable(java_home);
    tracing::info!(exe = %exe.display(), "jdk version probe: running java -version");
    let output = run_command_with_timeout(&exe, &["-version"], &[], JAVA_VERSION_TIMEOUT);
    let text = format!("{}{}", output.stdout, output.stderr);
    let version = parse_java_version(&text).unwrap_or_else(|| fallback.to_string());
    let major = parse_major(&version).unwrap_or(0);
    tracing::info!(version = %version, major, exit_code = ?output.exit_code, "jdk version probe: result");
    (version, major)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 第一阶段产物：已下载 / 读取并校验通过的归档，及其暂存、落盘路径与清理句柄。
/// 未进入第二阶段时析构会清理暂存目录与临时归档。
pub struct PreparedArchive {
    archive_path: PathBuf,
    hash: String,
    downloaded: bool,
    staging: PathBuf,
    install_dir: PathBuf,
    cleanup: Cleanup,
}

/// 出错时清理临时下载与暂存目录；正常落盘后 `disarm`。
struct Cleanup {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl Cleanup {
    fn new() -> Self {
        Self { paths: Vec::new(), armed: true }
    }

    fn push(&mut self, path: impl Into<PathBuf>) {
        self.paths.push(path.into());
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for path in &self.paths {
            if path.is_dir() {
                let _ = remove_dir_tree(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::jdk::models::java_exe_name;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "envtoys-jdk-svc-{tag}-{}-{nanos}",
            std::process::id(),
            nanos = now_nanos()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_jdk_zip(path: &Path) {
        let file = File::create(path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for name in [
            "jdk-21/bin/java.exe",
            "jdk-21/bin/javac.exe",
            "jdk-21/release",
        ] {
            writer.start_file(name, opts).expect("start file");
            writer.write_all(b"JAVA_HOME=\"\"\n").expect("write");
        }
        writer.finish().expect("finish zip");
    }

    #[test]
    fn managed_dir_boundary_check() {
        let root = Path::new("C:\\envtoys\\jdks");
        assert!(is_managed_dir_under_root(
            Path::new("C:\\envtoys\\jdks\\temurin-21"),
            root
        ));
        assert!(!is_managed_dir_under_root(root, root));
        assert!(!is_managed_dir_under_root(Path::new("C:\\Program Files\\Java\\jdk-21"), root));
        assert!(!is_managed_dir_under_root(Path::new("C:\\envtoys\\jdks\\..\\other"), root));
    }

    #[test]
    fn install_and_uninstall_local_archive_roundtrip() {
        let dir = temp_dir("roundtrip");
        let zip_path = dir.join("jdk-21.zip");
        make_jdk_zip(&zip_path);
        let (size, sha256) = hash_file(&zip_path).expect("hash zip");

        let root = dir.join("jdks");
        let config = JdkConfig { install_root: root.clone() };
        let store = JdkStore::new(dir.join("envtoys.db"));
        let service = JdkService::with_config(config, store.clone());

        let release = JdkRelease {
            id: "temurin-jdk-21.0.1+1".into(),
            vendor: "Temurin".into(),
            version: "jdk-21.0.1+1".into(),
            major: 21,
            url: String::new(),
            sha256,
            size,
            archive_name: "jdk-21.zip".into(),
            local_path: Some(zip_path.clone()),
        };
        let install = service.install(&release).expect("install");
        assert_eq!(install.major, 21);
        assert!(install.managed);
        assert!(install.is_default);
        assert_eq!(install.install_dir, root.join("temurin-jdk-21.0.1+1").to_string_lossy());
        assert!(Path::new(&install.java_home).join("bin").join(java_exe_name()).is_file());
        assert_eq!(service.default_java_home().as_deref(), Some(install.java_home.as_str()));
        assert!(!install.install_dir.contains("staging"));

        // 重复安装同一条目时目录与记录都不覆盖。
        let second = service.install(&release).expect("install second");
        assert_ne!(second.id, install.id);
        assert_eq!(store.list().len(), 2);

        service.uninstall(&install.id).expect("uninstall");
        assert!(!Path::new(&install.install_dir).exists());
        assert_eq!(store.find(&install.id), None);
        // 默认 JDK 自动切换到剩余项。
        assert_eq!(service.default_java_home().as_deref(), Some(second.java_home.as_str()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_rejects_bad_checksum_and_cleans_up() {
        let dir = temp_dir("checksum");
        let zip_path = dir.join("jdk-21.zip");
        make_jdk_zip(&zip_path);
        let (size, _) = hash_file(&zip_path).expect("hash zip");

        let root = dir.join("jdks");
        let service = JdkService::with_config(
            JdkConfig { install_root: root.clone() },
            JdkStore::new(dir.join("envtoys.db")),
        );
        let release = JdkRelease {
            id: "temurin-jdk-21.0.1+1".into(),
            vendor: "Temurin".into(),
            version: "jdk-21.0.1+1".into(),
            major: 21,
            url: String::new(),
            sha256: "0".repeat(64),
            size,
            archive_name: "jdk-21.zip".into(),
            local_path: Some(zip_path),
        };
        assert!(service.install(&release).is_err());
        assert_eq!(service.list_installs().len(), 0);
        // 暂存目录必须已清理。
        let leftovers: Vec<_> = fs::read_dir(&root)
            .expect("read root")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
