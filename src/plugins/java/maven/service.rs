//! Maven 服务层：归档包下载 / SHA-512 校验 / 解压安装、本机导入、默认 MAVEN_HOME
//! 切换与基础 `settings.xml` 管理。
//!
//! 安装机制与 JDK 一致：下载 `apache-maven-*-bin.zip` → 校验 Apache 官方 `.sha512` →
//! 剥离顶层目录解压到暂存目录 → 验证 `bin/mvn.cmd` 与 `conf/settings.xml` → 原子改名落盘。
//! 任何步骤失败都会清理暂存目录与临时下载文件。本模块所有方法为阻塞操作，须在后台执行器调用。

use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha512};
use zip::ZipArchive;

use crate::core::archive::{common_top_dir, extract_zip, remove_dir_tree};
use crate::core::command::run_command_with_timeout;
use crate::core::download::{DownloadPolicy, download_to_file};
use crate::core::download_store::{self, ArchiveCheck};
use crate::core::user_env::{self, HomeEnvOutcome};
use crate::plugins::java::jdk::service::is_managed_dir_under_root;
use crate::plugins::java::maven::config_service::MavenConfig;
use crate::plugins::java::maven::feed::{self, download_candidates};
use crate::plugins::java::maven::models::{
    MavenInstall, MavenRelease, install_id, is_maven_home, is_sha512_hex, mvn_executable,
    parse_maven_version, resolve_maven_home, version_family,
};
use crate::plugins::java::maven::store::{MavenStore, now_epoch_secs};

const MVN_VERSION_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(300);
const STALL_WINDOW: Duration = Duration::from_secs(20);
const SLOW_WINDOW: Duration = Duration::from_secs(10);
const MIN_BYTES_PER_WINDOW: u64 = 250 * 1024 * 10;
const MIN_ZIP_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone)]
pub struct MavenService {
    store: MavenStore,
    /// 仅用于单测注入临时安装根；正常运行时始终动态读取「存储目录」下的 `apps/maven`。
    config_override: Option<MavenConfig>,
    /// 仅用于单测注入临时 `settings.xml`；正常运行时为 `~/.m2/settings.xml`。
    settings_override: Option<PathBuf>,
}

impl Default for MavenService {
    fn default() -> Self {
        Self {
            store: MavenStore::default(),
            config_override: None,
            settings_override: None,
        }
    }
}

impl MavenService {
    pub fn new(store: MavenStore) -> Self {
        Self {
            store,
            config_override: None,
            settings_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_config(config: MavenConfig, store: MavenStore, settings: Option<PathBuf>) -> Self {
        Self {
            store,
            config_override: Some(config),
            settings_override: settings,
        }
    }

    /// 当前有效 Maven 安装根目录（`<存储目录>/apps/maven`）。
    pub fn install_root(&self) -> PathBuf {
        self.config_override
            .clone()
            .unwrap_or_else(MavenConfig::load)
            .install_root
    }

    pub fn list_installs(&self) -> Vec<MavenInstall> {
        self.store.list()
    }

    pub fn default_maven_home(&self) -> Option<String> {
        self.store.default_install().map(|i| i.maven_home)
    }

    pub fn set_default(&self, id: &str) -> Result<(), String> {
        self.store.set_default(id)
    }

    /// 把当前默认 Maven 写入用户级 `MAVEN_HOME`，并确保 PATH 含 `%MAVEN_HOME%\bin`。
    pub fn apply_default_to_user_env(&self) -> Result<HomeEnvOutcome, String> {
        let home = self
            .default_maven_home()
            .ok_or_else(|| "请先安装或选择默认 Maven".to_string())?;
        user_env::apply_maven_home(Path::new(&home))
    }

    /// 安装一条 Maven 归档（在线下载或本地 zip）。
    pub fn install(&self, release: &MavenRelease) -> Result<MavenInstall, String> {
        let prep = self.prepare_archive(release)?;
        self.install_from_archive(release, prep)
    }

    /// 第一阶段：校验条目、准备安装目录并下载（或读取本地）归档，完成 SHA-512 校验。
    pub fn prepare_archive(&self, release: &MavenRelease) -> Result<PreparedArchive, String> {
        tracing::info!(
            version = %release.version,
            archive = %release.archive_name,
            "maven install: prepare start"
        );
        let local_archive = validate_release(release)?;
        let root = self.install_root();
        fs::create_dir_all(&root).map_err(|e| {
            tracing::error!(root = %root.display(), error = %e, "maven install: create root dir failed");
            format!("创建 Maven 安装根目录失败: {e}")
        })?;

        let name = unique_dir_name(&root, &self.store, &release.id);
        let install_dir = root.join(&name);
        let nanos = now_nanos();
        let staging = root.join(format!(".{name}-staging-{nanos}"));
        let final_zip = download_store::archive_path("maven", &release.archive_name);
        let mut cleanup = Cleanup::new();
        cleanup.push(staging.clone());

        // Apache 官方 `.sha512` 仅在真正下载时按需拉取；复用已下载归档不走网络。
        let mut expected_sha512 = release.sha512.to_ascii_lowercase();
        let (archive_path, hash512, downloaded, source_url) = if let Some(path) = local_archive {
            let (_, hash) = hash_file(&path)?;
            (path, hash, false, String::new())
        } else {
            let check = ArchiveCheck {
                min_bytes: MIN_ZIP_BYTES,
                expected_sha512: (!expected_sha512.is_empty()).then_some(expected_sha512.as_str()),
                ..Default::default()
            };
            if let Some(cached) = download_store::cached_archive(&final_zip, &check) {
                let (_, hash) = hash_file(&cached)?;
                (cached, hash, true, release.url.clone())
            } else {
                if expected_sha512.is_empty() && !release.url.is_empty() {
                    match feed::fetch_checksum(&feed::checksum_url(&release.version, release.family)) {
                        Ok(hash) => expected_sha512 = hash,
                        Err(err) => tracing::warn!(version = %release.version, error = %err, "maven install: checksum unavailable"),
                    }
                }
                let mut candidates = download_candidates(&release.version, release.family);
                if !release.url.is_empty() && !candidates.contains(&release.url) {
                    candidates.push(release.url.clone());
                }
                let downloading = download_store::downloading_path(&final_zip);
                let outcome = download_to_temp(&candidates, &downloading)?;
                download_store::finalize_download(&downloading, &final_zip)?;
                (final_zip, outcome.sha512, true, outcome.url)
            }
        };

        if !expected_sha512.is_empty() && hash512 != expected_sha512 {
            if downloaded {
                download_store::discard_archive(&archive_path);
            }
            return Err("SHA-512 校验失败：归档可能损坏或被镜像篡改".to_string());
        }

        Ok(PreparedArchive {
            archive_path,
            hash512,
            downloaded,
            source_url,
            staging,
            install_dir,
            cleanup,
        })
    }

    /// 第二阶段：解压、探测版本并原子落盘，写入 SQLite。
    pub fn install_from_archive(
        &self,
        release: &MavenRelease,
        mut prep: PreparedArchive,
    ) -> Result<MavenInstall, String> {
        let archive_file = File::open(&prep.archive_path)
            .map_err(|e| format!("打开归档失败: {e}"))?;
        let mut archive = ZipArchive::new(archive_file)
            .map_err(|e| format!("读取 zip 归档失败: {e}"))?;
        let top = common_top_dir(&archive);
        extract_zip(&mut archive, &prep.staging, top.as_deref())?;

        let extracted_home = resolve_maven_home(&prep.staging).ok_or_else(|| {
            "归档中未找到 bin/mvn.cmd 与 conf/settings.xml，不是可用的 Maven zip".to_string()
        })?;
        let home_rel = extracted_home.strip_prefix(&prep.staging).unwrap_or(Path::new(""));
        let maven_home_final = prep.install_dir.join(home_rel);

        let version = probe_maven_version(&extracted_home, &release.version);
        let family = version_family(&version).or(Some(release.family)).unwrap_or(3);
        fs::rename(&prep.staging, &prep.install_dir)
            .map_err(|e| format!("安装目录落盘失败: {e}"))?;
        if prep.downloaded {
            download_store::delete_after_install(&prep.archive_path);
        }
        prep.cleanup.disarm();

        let id = prep
            .install_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("maven")
            .to_ascii_lowercase();
        let mut install = MavenInstall {
            id,
            version,
            family,
            install_dir: prep.install_dir.to_string_lossy().to_string(),
            maven_home: maven_home_final.to_string_lossy().to_string(),
            source_url: prep.source_url,
            sha512: prep.hash512,
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&install)?;
        if self.store.default_install().is_none() {
            let _ = self.store.set_default(&install.id);
            install.is_default = true;
        }
        tracing::info!(id = %install.id, maven_home = %install.maven_home, "maven install: completed");
        Ok(install)
    }

    /// 导入本机已安装的 Maven（只登记记录，不移动或删除用户目录）。
    pub fn import_local(&self, maven_home: &Path) -> Result<MavenInstall, String> {
        let maven_home = if maven_home.is_absolute() {
            maven_home.to_path_buf()
        } else {
            env::current_dir().unwrap_or_default().join(maven_home)
        };
        if !is_maven_home(&maven_home) {
            return Err("所选目录不是有效的 Maven 主目录（缺少 bin/mvn.cmd 或 conf/settings.xml）".to_string());
        }
        let fallback = maven_home
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");
        let version = probe_maven_version(&maven_home, fallback);
        let family = version_family(&version).unwrap_or(3);
        let mut id = install_id(&version);
        let mut suffix = 1;
        while self.store.exists(&id) {
            id = format!("{}-{suffix}", install_id(&version));
            suffix += 1;
        }
        let path_text = maven_home.to_string_lossy().to_string();
        let mut install = MavenInstall {
            id,
            version,
            family,
            install_dir: path_text.clone(),
            maven_home: path_text,
            source_url: String::new(),
            sha512: String::new(),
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

    /// 卸载：仅删除 EnvToys 管理且位于安装根目录下的版本目录；导入项只删记录。
    /// 若卸载的是默认 Maven，自动把剩余项设为默认并更新用户环境变量；无剩余项时清除 `MAVEN_HOME`。
    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        let install = self
            .store
            .find(id)
            .ok_or_else(|| "未找到对应的 Maven 记录".to_string())?;
        if install.managed {
            let dir = Path::new(&install.install_dir);
            if !is_managed_dir_under_root(dir, &self.install_root()) {
                return Err("安装目录不在 EnvToys 管理目录内，拒绝自动删除；请手动删除后移除记录".to_string());
            }
            if dir.exists() {
                remove_dir_tree(dir).map_err(|e| format!("删除 Maven 目录失败: {e}"))?;
            }
        }
        self.store.remove(id)?;
        if install.is_default {
            match self.store.list().first() {
                Some(next) => {
                    let _ = self.store.set_default(&next.id);
                    let _ = user_env::apply_maven_home(Path::new(&next.maven_home));
                }
                None => {
                    let _ = user_env::clear_maven_home();
                }
            }
        }
        Ok(())
    }

    /// 用户级 `~/.m2/settings.xml` 路径。
    pub fn settings_file(&self) -> PathBuf {
        if let Some(path) = &self.settings_override {
            return path.clone();
        }
        let home = env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join(".m2").join("settings.xml")
    }

    pub fn settings_backup_file(&self) -> PathBuf {
        self.settings_file().with_extension("xml.bak")
    }

    pub fn read_settings(&self) -> Result<String, String> {
        let path = self.settings_file();
        if !path.is_file() {
            return Ok(String::new());
        }
        fs::read_to_string(&path).map_err(|e| format!("读取 settings.xml 失败: {e}"))
    }

    /// 写入 settings.xml；覆盖前先保留一份 `.bak` 备份。
    pub fn write_settings(&self, xml: &str) -> Result<(), String> {
        if xml.trim().is_empty() {
            return Err("settings.xml 内容不能为空".to_string());
        }
        let path = self.settings_file();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建 .m2 目录失败: {e}"))?;
        }
        if path.is_file() {
            let _ = fs::copy(&path, self.settings_backup_file());
        }
        fs::write(&path, xml).map_err(|e| format!("写入 settings.xml 失败: {e}"))
    }
}

fn validate_release(release: &MavenRelease) -> Result<Option<PathBuf>, String> {
    if !release.sha512.is_empty() && !is_sha512_hex(&release.sha512) {
        return Err("SHA-512 校验值格式不正确（需 128 位十六进制）".to_string());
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

fn download_to_temp(candidates: &[String], dest: &Path) -> Result<crate::core::download::DownloadOutcome, String> {
    let policy = DownloadPolicy {
        stall_window: Some(STALL_WINDOW),
        slow_floor: Some((SLOW_WINDOW, MIN_BYTES_PER_WINDOW)),
        min_bytes: MIN_ZIP_BYTES,
        ..DownloadPolicy::timeouts(DOWNLOAD_CONNECT_TIMEOUT, DOWNLOAD_READ_TIMEOUT)
    };
    download_to_file(candidates, dest, &policy)
}

pub fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path).map_err(|e| format!("打开归档失败: {e}"))?;
    let mut hasher = Sha512::new();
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

fn probe_maven_version(maven_home: &Path, fallback: &str) -> String {
    let exe = mvn_executable(maven_home);
    let output = if cfg!(windows) {
        let cmd = format!("\"{}\" -version", exe.display());
        run_command_with_timeout("cmd.exe", &["/C", &cmd], &[], MVN_VERSION_TIMEOUT)
    } else {
        run_command_with_timeout(&exe, &["-version"], &[], MVN_VERSION_TIMEOUT)
    };
    let text = format!("{}{}", output.stdout, output.stderr);
    parse_maven_version(&text).unwrap_or_else(|| fallback.to_string())
}

/// 计算唯一目录名，避免与已有目录或数据库记录重名。
fn unique_dir_name(root: &Path, store: &MavenStore, base: &str) -> String {
    let base = if base.is_empty() { "maven" } else { base };
    let mut candidate = base.to_string();
    let mut suffix = 1;
    while root.join(&candidate).exists() || store.exists(&candidate.to_ascii_lowercase()) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 第一阶段产物：已下载并校验通过的归档及其暂存、落盘路径与清理句柄。
pub struct PreparedArchive {
    archive_path: PathBuf,
    hash512: String,
    downloaded: bool,
    /// 实际下载成功的镜像地址；本地 zip 为空。
    source_url: String,
    staging: PathBuf,
    install_dir: PathBuf,
    cleanup: Cleanup,
}

impl PreparedArchive {
    pub fn source_url(&self) -> &str {
        &self.source_url
    }
}

struct Cleanup {
    paths: Vec<PathBuf>,
    armed: bool,
}

impl Cleanup {
    fn new() -> Self {
        Self {
            paths: Vec::new(),
            armed: true,
        }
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
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "envtoys-maven-svc-{tag}-{}-{nanos}",
            std::process::id(),
            nanos = now_nanos()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_maven_zip(path: &Path) {
        let file = File::create(path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for name in [
            "apache-maven-3.9.16/bin/mvn.cmd",
            "apache-maven-3.9.16/conf/settings.xml",
            "apache-maven-3.9.16/README.txt",
        ] {
            writer.start_file(name, opts).expect("start file");
            writer.write_all(b"maven-archive\n").expect("write");
        }
        writer.finish().expect("finish zip");
    }

    #[test]
    fn managed_dir_boundary_check() {
        let root = Path::new("C:\\envtoys\\maven");
        assert!(is_managed_dir_under_root(
            Path::new("C:\\envtoys\\maven\\apache-maven-3.9.16"),
            root
        ));
        assert!(!is_managed_dir_under_root(root, root));
        assert!(!is_managed_dir_under_root(
            Path::new("C:\\Program Files\\Maven"),
            root
        ));
        assert!(!is_managed_dir_under_root(
            Path::new("C:\\envtoys\\maven\\..\\other"),
            root
        ));
    }

    #[test]
    fn install_and_uninstall_local_archive_roundtrip() {
        let dir = temp_dir("roundtrip");
        let zip_path = dir.join("apache-maven-3.9.16-bin.zip");
        make_maven_zip(&zip_path);
        let (_, sha512) = hash_file(&zip_path).expect("hash zip");

        let root = dir.join("maven");
        let service = MavenService::with_config(
            MavenConfig {
                install_root: root.clone(),
            },
            MavenStore::new(dir.join("envtoys.db")),
            Some(dir.join(".m2").join("settings.xml")),
        );

        let release = MavenRelease {
            id: "apache-maven-3.9.16".into(),
            version: "3.9.16".into(),
            family: 3,
            sha512,
            size: 0,
            archive_name: "apache-maven-3.9.16-bin.zip".into(),
            url: String::new(),
            local_path: Some(zip_path.clone()),
        };
        let install = service.install(&release).expect("install");
        assert_eq!(install.version, "3.9.16");
        assert_eq!(install.family, 3);
        assert!(install.managed);
        assert!(install.is_default);
        assert!(Path::new(&install.maven_home).join("bin").join("mvn.cmd").is_file());

        service.write_settings("<settings/>\n").expect("write settings");
        assert!(service.settings_file().is_file());
        service.write_settings("<settings><mirrors/></settings>\n").expect("overwrite settings");
        assert!(service.settings_backup_file().is_file());

        service.uninstall(&install.id).expect("uninstall");
        assert!(!Path::new(&install.install_dir).exists());
        assert_eq!(service.list_installs().len(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_rejects_bad_checksum_and_cleans_up() {
        let dir = temp_dir("checksum");
        let zip_path = dir.join("apache-maven-3.9.16-bin.zip");
        make_maven_zip(&zip_path);
        let root = dir.join("maven");
        let service = MavenService::with_config(
            MavenConfig {
                install_root: root.clone(),
            },
            MavenStore::new(dir.join("envtoys.db")),
            None,
        );
        let release = MavenRelease {
            id: "apache-maven-3.9.16".into(),
            version: "3.9.16".into(),
            family: 3,
            sha512: "0".repeat(128),
            size: 0,
            archive_name: "apache-maven-3.9.16-bin.zip".into(),
            url: String::new(),
            local_path: Some(zip_path),
        };
        assert!(service.install(&release).is_err());
        assert_eq!(service.list_installs().len(), 0);
        let leftovers: Vec<_> = fs::read_dir(&root)
            .expect("read root")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
