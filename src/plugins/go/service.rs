//! Go 服务层：官方 zip 下载 / 校验 / 解压安装、本机 GOROOT 导入、默认版本切换与安全卸载。
//!
//! 安装流程与 JDK 一致：不运行 `.msi` 安装器，只下载 zip 归档，校验大小与 SHA-256，
//! 剥离顶层目录解压到暂存目录，探测 `bin/go.exe version` 后再原子改名落盘。
//! 任何步骤失败都会清理暂存目录与临时下载文件。本模块所有方法均为阻塞操作，
//! 调用方必须在后台执行器里执行。

use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::core::archive::{common_top_dir, extract_zip, remove_dir_tree};
use crate::core::command::run_command_with_timeout;
use crate::core::download::{DownloadPolicy, download_to_file};
use crate::core::download_store::{self, ArchiveCheck};
use crate::core::service_config::ServiceConfig;
use crate::core::user_env::{self, HomeEnvOutcome};
use crate::plugins::go::config_service::GoConfig;
use crate::plugins::go::feed::{self, is_sha256_hex};
use crate::plugins::go::models::{
    GoInstall, GoRelease, go_executable, is_goroot, is_same_version, parse_go_version,
    resolve_goroot,
};
use crate::plugins::go::store::{GoStore, now_epoch_secs};

const GO_VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(300);
const STALL_WINDOW: Duration = Duration::from_secs(20);
const SLOW_WINDOW: Duration = Duration::from_secs(10);
const MIN_BYTES_PER_WINDOW: u64 = 250 * 1024 * 10;

#[derive(Debug, Clone)]
pub struct GoService {
    store: GoStore,
    /// 仅用于单测注入临时安装根；正常运行时始终动态读取「存储目录」下的 `apps/go`。
    config_override: Option<GoConfig>,
}

impl Default for GoService {
    fn default() -> Self {
        Self::new(GoStore::default())
    }
}

impl GoService {
    pub fn new(store: GoStore) -> Self {
        Self {
            store,
            config_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_config(config: GoConfig, store: GoStore) -> Self {
        Self {
            store,
            config_override: Some(config),
        }
    }

    /// 当前有效 Go 安装根目录（`<存储目录>/apps/go`）。
    pub fn install_root(&self) -> PathBuf {
        self.config_override
            .clone()
            .unwrap_or_else(GoConfig::load)
            .install_root
    }

    /// 下载目录：`<存储目录>/downloads/go`。
    pub fn download_dir(&self) -> PathBuf {
        ServiceConfig::load().downloads_dir_path().join("go")
    }

    pub fn list_installs(&self) -> Vec<GoInstall> {
        self.store.list()
    }

    pub fn find_duplicate(&self, version: &str) -> Option<GoInstall> {
        self.store
            .list()
            .into_iter()
            .find(|install| is_same_version(&install.version, version))
    }

    fn duplicate_error(existing: &GoInstall) -> String {
        format!(
            "已存在相同版本 {}（{}）。如需重新安装，请先卸载现有副本。",
            existing.display_name(),
            existing.goroot
        )
    }

    pub fn default_goroot(&self) -> Option<String> {
        self.store.default_install().map(|i| i.goroot)
    }

    pub fn set_default(&self, id: &str) -> Result<(), String> {
        self.store.set_default(id)
    }

    /// 把当前默认 GOROOT 写进用户级 `GOROOT`，并确保用户级 PATH 含 `%GOROOT%\bin`。
    /// 只改当前用户，无需管理员权限；不碰 `GOPATH` / `GOPROXY`。
    pub fn apply_default_to_user_env(&self) -> Result<HomeEnvOutcome, String> {
        let goroot = self
            .default_goroot()
            .ok_or_else(|| "请先安装或选择默认 Go 版本".to_string())?;
        user_env::apply_goroot(Path::new(&goroot))
    }

    /// 探测本机已有的 Go：优先 `go env GOROOT`，再查 `GOROOT` 环境变量与常见安装目录。
    pub fn detect_local_goroot(&self) -> Option<PathBuf> {
        let output = run_command_with_timeout("go", &["env", "GOROOT"], &[], GO_VERSION_TIMEOUT);
        if output.success() {
            let candidate = PathBuf::from(output.stdout.trim());
            if is_goroot(&candidate) {
                return Some(candidate);
            }
        }
        if let Some(value) = env::var_os("GOROOT") {
            let candidate = PathBuf::from(value);
            if is_goroot(&candidate) {
                return Some(candidate);
            }
        }
        let program_files = env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let candidate = program_files.join("Go");
        is_goroot(&candidate).then_some(candidate)
    }

    /// 安装一条 Go 归档（在线下载或本地 zip）。成功后写入 SQLite，若尚无默认 Go 则自动设为默认。
    pub fn install(&self, release: &GoRelease) -> Result<GoInstall, String> {
        let prep = self.prepare_archive(release)?;
        self.install_from_archive(release, prep)
    }

    /// 第一阶段：校验条目、准备安装目录并下载（或读取本地）归档，完成大小 / SHA-256 校验。
    pub fn prepare_archive(&self, release: &GoRelease) -> Result<PreparedArchive, String> {
        tracing::info!(
            version = %release.version,
            archive = %release.archive_name,
            "go install: prepare start"
        );
        let local_archive = validate_release(release)?;
        if let Some(existing) = self.find_duplicate(&release.version) {
            return Err(Self::duplicate_error(&existing));
        }
        let root = self.install_root();
        fs::create_dir_all(&root)
            .map_err(|e| format!("创建 Go 安装根目录失败: {e}"))?;
        let name = unique_dir_name(&root, &self.store, &release.id);
        let install_dir = root.join(&name);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let staging = root.join(format!(".{name}-staging-{nanos}"));
        let final_zip = download_store::archive_path("go", &release.archive_name);

        let mut cleanup = Cleanup::new();
        cleanup.push(staging.clone());

        let (archive_path, size, hash, downloaded) = if let Some(path) = local_archive {
            let (size, hash) = hash_file(&path)?;
            (path, size, hash, false)
        } else {
            let check = ArchiveCheck {
                min_bytes: feed::MIN_ARCHIVE_BYTES,
                expected_size: (release.size > 0).then_some(release.size),
                expected_sha256: (!release.sha256.is_empty()).then_some(release.sha256.as_str()),
                ..Default::default()
            };
            if let Some(cached) = download_store::cached_archive(&final_zip, &check) {
                let (size, hash) = hash_file(&cached)?;
                (cached, size, hash, true)
            } else {
                let proxy_enabled = ServiceConfig::load().gh_proxy_enabled;
                let candidates = feed::download_candidates(&release.url, proxy_enabled);
                let downloading = download_store::downloading_path(&final_zip);
                let (size, hash) = download_to_temp(&candidates, &downloading)?;
                download_store::finalize_download(&downloading, &final_zip)?;
                (final_zip, size, hash, true)
            }
        };

        if release.size > 0 && size != release.size {
            if downloaded {
                download_store::discard_archive(&archive_path);
            }
            return Err(format!(
                "归档大小校验失败：期望 {} 字节，实际 {} 字节",
                release.size, size
            ));
        }
        if !release.sha256.is_empty() && hash != release.sha256 {
            if downloaded {
                download_store::discard_archive(&archive_path);
            }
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
        release: &GoRelease,
        mut prep: PreparedArchive,
    ) -> Result<GoInstall, String> {
        let archive_file = File::open(&prep.archive_path)
            .map_err(|e| format!("打开归档失败: {e}"))?;
        let mut archive = ZipArchive::new(archive_file)
            .map_err(|e| format!("读取 zip 归档失败: {e}"))?;
        let top = common_top_dir(&archive);
        extract_zip(&mut archive, &prep.staging, top.as_deref())?;

        let extracted_root = resolve_goroot(&prep.staging).ok_or_else(|| {
            "归档中未找到 bin/go 与 src，不是可用的 Go zip".to_string()
        })?;
        let root_rel = extracted_root
            .strip_prefix(&prep.staging)
            .unwrap_or(Path::new(""));
        let goroot_final = prep.install_dir.join(root_rel);

        let version = probe_go_version(&extracted_root, &release.version);
        // 以解压后真实版本为准再拦一次（本地 zip 文件名可能与内容不一致）；
        // 此时尚未 rename，返回后 PreparedArchive 的 Drop 会清理暂存目录与临时下载文件。
        if let Some(existing) = self.find_duplicate(&version) {
            return Err(Self::duplicate_error(&existing));
        }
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
            .unwrap_or("go")
            .to_ascii_lowercase();
        let install = GoInstall {
            id,
            version,
            goroot: goroot_final.to_string_lossy().to_string(),
            install_dir: prep.install_dir.to_string_lossy().to_string(),
            source_url: release.url.clone(),
            sha256: prep.hash,
            is_default: false,
            managed: true,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&install)?;
        // 安装不自动设默认：默认 GOROOT 与用户级 GOROOT / PATH 由「设为默认」一并写入。
        tracing::info!(id = %install.id, goroot = %install.goroot, "go install: completed");
        Ok(install)
    }

    /// 导入本机已安装的 Go（只登记记录，不移动或删除用户目录）。
    pub fn import_local(&self, goroot: &Path) -> Result<GoInstall, String> {
        let goroot = if goroot.is_absolute() {
            goroot.to_path_buf()
        } else {
            env::current_dir().unwrap_or_default().join(goroot)
        };
        if !is_goroot(&goroot) {
            return Err("所选目录不是有效的 GOROOT（缺少 bin/go 或 src）".to_string());
        }
        let version = probe_go_version(&goroot, "unknown");
        if let Some(existing) = self.find_duplicate(&version) {
            return Err(Self::duplicate_error(&existing));
        }
        let base = crate::plugins::go::models::install_id(&version);
        let mut id = format!("local-{base}");
        let mut suffix = 1;
        while self.store.exists(&id) {
            id = format!("local-{base}-{suffix}");
            suffix += 1;
        }
        let path_text = goroot.to_string_lossy().to_string();
        let install = GoInstall {
            id,
            version,
            goroot: path_text.clone(),
            install_dir: path_text,
            source_url: String::new(),
            sha256: String::new(),
            is_default: false,
            managed: false,
            created_at: now_epoch_secs(),
        };
        self.store.upsert(&install)?;
        Ok(install)
    }

    /// 卸载：仅对 EnvToys 自己管理的目录做删除，且必须位于配置的安装根目录下；
    /// 导入的本机 Go 只移除记录。若卸载的是默认版本，自动把第一个剩余项设为默认。
    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        let install = self
            .store
            .find(id)
            .ok_or_else(|| "未找到对应的 Go 记录".to_string())?;
        if install.managed {
            let dir = Path::new(&install.install_dir);
            if !is_managed_dir_under_root(dir, &self.install_root()) {
                return Err("安装目录不在 EnvToys 管理目录内，拒绝自动删除；请手动删除后移除记录".to_string());
            }
            if dir.exists() {
                remove_dir_tree(dir).map_err(|e| format!("删除 Go 目录失败: {e}"))?;
            }
        }
        self.store.remove(id)?;
        if install.is_default
            && let Some(next) = self.store.list().first()
        {
            let _ = self.store.set_default(&next.id);
        }
        Ok(())
    }
}

/// 校验发行条目：本地 zip 必须存在，在线地址必须为 https，SHA-256 格式合法。
fn validate_release(release: &GoRelease) -> Result<Option<PathBuf>, String> {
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
pub fn unique_dir_name(root: &Path, store: &GoStore, base: &str) -> String {
    let base = if base.is_empty() { "go" } else { base };
    let mut candidate = base.to_string();
    let mut suffix = 1;
    while root.join(&candidate).exists() || store.exists(&candidate.to_ascii_lowercase()) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

/// 安全管理边界：待删除的安装目录必须是根目录的直接或深层子目录，且路径中不含 `..`。
pub fn is_managed_dir_under_root(dir: &Path, root: &Path) -> bool {
    if dir == root || !dir.starts_with(root) {
        return false;
    }
    dir.components().count() > root.components().count()
        && dir.components().all(|c| !matches!(c, Component::ParentDir))
        && root.components().all(|c| !matches!(c, Component::ParentDir))
}

fn download_to_temp(candidates: &[String], dest: &Path) -> Result<(u64, String), String> {
    let policy = DownloadPolicy {
        stall_window: Some(STALL_WINDOW),
        slow_floor: Some((SLOW_WINDOW, MIN_BYTES_PER_WINDOW)),
        ..DownloadPolicy::timeouts(DOWNLOAD_CONNECT_TIMEOUT, DOWNLOAD_READ_TIMEOUT)
    };
    let outcome = download_to_file(candidates, dest, &policy)?;
    Ok((outcome.size, outcome.sha256))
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

/// 读取 `go version` 并解析版本；拿不到时回退到发布条目的版本字符串。
fn probe_go_version(goroot: &Path, fallback: &str) -> String {
    let exe = go_executable(goroot);
    let output = run_command_with_timeout(&exe, &["version"], &[], GO_VERSION_TIMEOUT);
    let text = format!("{}{}", output.stdout, output.stderr);
    parse_go_version(&text).unwrap_or_else(|| fallback.to_string())
}

/// 第一阶段产物：已下载 / 读取并校验通过的归档，及其暂存、落盘路径与清理句柄。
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
    use std::io::Write;
    use crate::plugins::go::models::go_exe_name;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!(
            "envtoys-go-svc-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_go_zip(path: &Path) {
        let file = File::create(path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for name in ["go/bin/go.exe", "go/src/runtime/runtime.go", "go/VERSION"] {
            writer.start_file(name, opts).expect("start file");
            writer.write_all(b"go1.27.5\n").expect("write");
        }
        writer.finish().expect("finish zip");
    }

    #[test]
    fn managed_dir_boundary_check() {
        let root = Path::new("C:\\envtoys\\go");
        assert!(is_managed_dir_under_root(
            Path::new("C:\\envtoys\\go\\go-1.27.5"),
            root
        ));
        assert!(!is_managed_dir_under_root(root, root));
        assert!(!is_managed_dir_under_root(Path::new("C:\\Program Files\\Go"), root));
        assert!(!is_managed_dir_under_root(Path::new("C:\\envtoys\\go\\..\\other"), root));
    }

    #[test]
    fn install_and_uninstall_local_archive_roundtrip() {
        let dir = temp_dir("roundtrip");
        let zip_path = dir.join("go1.27.5.windows-amd64.zip");
        make_go_zip(&zip_path);
        let (size, sha256) = hash_file(&zip_path).expect("hash zip");

        let root = dir.join("gos");
        let config = GoConfig { install_root: root.clone() };
        let store = GoStore::new(dir.join("envtoys.db"));
        let service = GoService::with_config(config, store.clone());

        let release = GoRelease {
            id: "go-1.27.5".into(),
            version: "go1.27.5".into(),
            url: String::new(),
            sha256,
            size,
            archive_name: "go1.27.5.windows-amd64.zip".into(),
            local_path: Some(zip_path.clone()),
        };
        let install = service.install(&release).expect("install");
        assert!(install.managed);
        // 安装不自动设默认，默认由「设为默认」显式指定并同步用户级 GOROOT。
        assert!(!install.is_default);
        assert_eq!(install.install_dir, root.join("go-1.27.5").to_string_lossy());
        assert_eq!(
            Path::new(&install.goroot).join("bin").join(go_exe_name()).is_file(),
            true
        );
        assert_eq!(service.default_goroot(), None);
        assert!(!install.install_dir.contains("staging"));

        service.set_default(&install.id).expect("set default");
        assert_eq!(service.default_goroot().as_deref(), Some(install.goroot.as_str()));

        // 重复安装同一版本必须被拦截，且不产生第二份记录 / 目录。
        let second = service.install(&release);
        assert!(second.is_err());
        assert_eq!(store.list().len(), 1);

        service.uninstall(&install.id).expect("uninstall");
        assert!(!Path::new(&install.install_dir).exists());
        assert_eq!(store.find(&install.id), None);
        assert_eq!(service.default_goroot(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_rejects_bad_checksum_and_cleans_up() {
        let dir = temp_dir("checksum");
        let zip_path = dir.join("go1.27.5.windows-amd64.zip");
        make_go_zip(&zip_path);
        let (size, _) = hash_file(&zip_path).expect("hash zip");

        let root = dir.join("gos");
        let service = GoService::with_config(
            GoConfig { install_root: root.clone() },
            GoStore::new(dir.join("envtoys.db")),
        );
        let release = GoRelease {
            id: "go-1.27.5".into(),
            version: "go1.27.5".into(),
            url: String::new(),
            sha256: "0".repeat(64),
            size,
            archive_name: "go1.27.5.windows-amd64.zip".into(),
            local_path: Some(zip_path),
        };
        assert!(service.install(&release).is_err());
        assert_eq!(service.list_installs().len(), 0);
        let leftovers: Vec<_> = fs::read_dir(&root)
            .expect("read root")
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
