//! WinSW 服务的共享契约：状态模型、动作收敛与命令辅助。
//!
//! Nacos、MySQL 等由 WinSW 托管的服务模块统一复用这里的类型与判定逻辑，
//! 避免各插件重复实现 status 文本解析、XML 转义与启停轮询收敛。

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::core::command::{CommandOutput, run_command_text_status, run_command_with_timeout};
use crate::core::gh_proxy::download_candidates;

/// WinSW 可执行文件名：固定放在存储根目录下，不再由用户手工指定。
pub const WINSW_FILE_NAME: &str = "WinSW-x64.exe";
/// WinSW 下载地址（官方 v3 alpha x64 单文件版本）。
pub const WINSW_DOWNLOAD_URL: &str =
    "https://github.com/winsw/winsw/releases/download/v3.0.0-alpha.11/WinSW-x64.exe";
/// 下载结果最小体积：镜像或代理返回错误页时体积会明显偏小，用它兜底判失败。
const WINSW_MIN_BYTES: u64 = 1024 * 1024;

/// 确保存储根目录下存在 WinSW：缺失时自动下载（开启加速时优先走镜像）。
pub fn ensure_winsw(storage_root: &Path, proxy_enabled: bool) -> Result<PathBuf, String> {
    let target = storage_root.join(WINSW_FILE_NAME);
    if target.is_file() {
        return Ok(target);
    }
    fs::create_dir_all(storage_root)
        .map_err(|err| format!("创建存储根目录失败：{err}"))?;

    let temp = storage_root.join(format!(".{WINSW_FILE_NAME}.download"));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .build();
    let mut errors: Vec<String> = Vec::new();
    for (idx, url) in download_candidates(WINSW_DOWNLOAD_URL, proxy_enabled)
        .into_iter()
        .enumerate()
    {
        tracing::info!(attempt = idx + 1, url, "winsw download: trying candidate");
        let result = agent
            .get(&url)
            .call()
            .map_err(|err| err.to_string())
            .and_then(|response| write_body(response.into_reader(), &temp));
        match result {
            Ok(size) if size >= WINSW_MIN_BYTES => {
                fs::rename(&temp, &target)
                    .map_err(|err| format!("保存 WinSW 失败：{err}"))?;
                tracing::info!(size, path = %target.display(), "winsw download: completed");
                return Ok(target);
            }
            Ok(size) => {
                let _ = fs::remove_file(&temp);
                errors.push(format!("{url}: 返回内容过小（{size} 字节）"));
            }
            Err(err) => {
                let _ = fs::remove_file(&temp);
                errors.push(format!("{url}: {err}"));
            }
        }
    }
    tracing::error!(errors = %errors.join("；"), "winsw download: all candidates failed");
    Err(format!("自动下载 WinSW 失败：{}", errors.join("；")))
}

fn write_body(mut reader: impl io::Read, dest: &Path) -> Result<u64, String> {
    let mut file = File::create(dest).map_err(|err| format!("创建临时文件失败：{err}"))?;
    let size = io::copy(&mut reader, &mut file).map_err(|err| format!("写入 WinSW 失败：{err}"))?;
    file.flush().map_err(|err| format!("落盘 WinSW 失败：{err}"))?;
    Ok(size)
}

/// WinSW 命令超时（部署安装给 90 秒，卸载 60 秒，状态查询 15 秒）。
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(90);
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(60);
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(15);

/// 启停轮询间隔与总时间预算。服务启动 / 停止常需十几到几十秒，
/// 按时间而非固定轮数收敛（每轮 status 查询本身也要耗时）。
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const POLL_TIMEOUT: Duration = Duration::from_secs(90);
/// 动作发起后的宽限期：WinSW `--no-wait` 返回时 SCM 可能仍报旧终态，
/// 这段时间内不判失败/超时，界面维持本动作的过渡态。
pub const GRACE_PERIOD: Duration = Duration::from_secs(10);
/// 动作超时后后台继续校准单行状态的时长（不锁按钮、不改状态栏）。
pub const SETTLE_TIMEOUT: Duration = Duration::from_secs(60);

/// WinSW 服务运行状态（以 `WinSW.exe status` 输出为准，识别不出标 `Unknown`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServiceStatus {
    /// 未取得可识别的状态输出。
    #[default]
    Unknown,
    /// 服务正在运行。
    Running,
    /// 启动过渡态（WinSW `Active (starting)`）。
    Starting,
    /// 关闭过渡态（WinSW `Active (stopping)`）。
    Stopping,
    /// 服务已停止。
    Stopped,
    /// 服务尚未注册到 WinSW / SCM（卸载后的状态，可用「安装」重新注册）。
    NotInstalled,
}

impl ServiceStatus {
    /// 持久化用的稳定标识。
    pub fn code(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::NotInstalled => "not_installed",
            Self::Unknown => "unknown",
        }
    }

    /// 从持久化标识还原；未知值回落 `Unknown`。
    pub fn from_code(code: &str) -> Self {
        match code {
            "running" => Self::Running,
            "starting" => Self::Starting,
            "stopping" => Self::Stopping,
            "stopped" => Self::Stopped,
            "not_installed" => Self::NotInstalled,
            _ => Self::Unknown,
        }
    }

    /// 界面展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Starting => "启动中",
            Self::Stopping => "关闭中",
            Self::Stopped => "已停止",
            Self::NotInstalled => "未安装",
            Self::Unknown => "未知",
        }
    }
}

/// 实例生命周期操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ServiceAction {
    #[default]
    Start,
    Stop,
    /// 用现有 xml 重新注册 WinSW 服务（不重新解压 / 不初始化 data）。
    Install,
    Uninstall,
    Delete,
}

impl ServiceAction {
    /// 按钮展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "启动",
            Self::Stop => "关闭",
            Self::Install => "安装",
            Self::Uninstall => "卸载",
            Self::Delete => "删除",
        }
    }

    /// 启停动作期间界面应展示的过渡态。
    pub fn transitional_status(self) -> ServiceStatus {
        match self {
            Self::Start => ServiceStatus::Starting,
            Self::Stop => ServiceStatus::Stopping,
            Self::Install | Self::Uninstall | Self::Delete => ServiceStatus::Unknown,
        }
    }

    /// 是否属于需要轮询收敛的启停动作。
    pub fn is_transition(self) -> bool {
        matches!(self, Self::Start | Self::Stop)
    }
}

/// 命令执行结果：start/stop 为 fire-and-forget（只记 spawn 成败）；
/// uninstall 仍走阻塞封装，带回命令输出与退出码。
#[derive(Debug)]
pub enum ActionOutcome {
    Detached(bool),
    Blocked(CommandOutput),
}

/// 执行一条 WinSW 命令；`status` 以 stdout 文本为准，非零退出码属正常语义。
pub fn run_winsw(
    winsw_exe: &str,
    cmd: &str,
    target: &str,
    timeout: Duration,
) -> CommandOutput {
    if cmd == "status" {
        run_command_text_status(winsw_exe, &[cmd, target], &[], timeout)
    } else {
        run_command_with_timeout(winsw_exe, &[cmd, target], &[], timeout)
    }
}

/// start/stop 的命令参数：附加 `--no-wait`，不等服务真正到位，终态交给面板轮询。
pub fn action_args<'a>(cmd: &'a str, target: &'a str) -> Vec<&'a str> {
    vec![cmd, target, "--no-wait"]
}

/// 构造失败的命令结果，用于在未真正执行 WinSW 前就拒绝（如停止服务失败取消卸载）。
pub fn failed_output(
    program: &str,
    cmd: &str,
    target: &str,
    message: impl Into<String>,
) -> CommandOutput {
    CommandOutput {
        command: vec![program.to_string(), cmd.to_string(), target.to_string()],
        exit_code: Some(-1),
        stdout: String::new(),
        stderr: message.into(),
        timed_out: false,
    }
}

/// 系统 SCM 中服务的查询结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScmState {
    /// SCM 中不存在该服务（未注册 / 已卸载）。
    NotInstalled,
    Running,
    Stopped,
    /// 服务存在，但处于启停过渡态或其他状态。
    Other,
}

/// 解析 `sc query <id>` 输出（兼容中英文 Windows 的退出码与文本）。
pub fn parse_scm_state(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    timed_out: bool,
) -> Option<ScmState> {
    if timed_out {
        return None;
    }
    let text = format!("{stdout}\n{stderr}");
    let lower = text.to_lowercase();
    if exit_code == Some(1060)
        || lower.contains("1060")
        || lower.contains("does not exist")
        || lower.contains("not installed")
        || text.contains("指定的服务未安装")
        || text.contains("服务未安装")
    {
        return Some(ScmState::NotInstalled);
    }
    if exit_code != Some(0) {
        return None;
    }
    if lower.contains("running") {
        return Some(ScmState::Running);
    }
    if lower.contains("stopped") {
        return Some(ScmState::Stopped);
    }
    Some(ScmState::Other)
}

fn query_scm_state(service_id: &str) -> Option<ScmState> {
    let output = run_command_with_timeout("sc", &["query", service_id], &[], STATUS_TIMEOUT);
    parse_scm_state(output.exit_code, &output.stdout, &output.stderr, output.timed_out)
}

fn join_detail(detail: &str, note: &str) -> String {
    if detail.trim().is_empty() {
        note.to_string()
    } else {
        format!("{detail}；{note}")
    }
}

/// 对账探针：以 WinSW `status` 为主；输出无法识别（含 xml 丢失导致 status 报错）时
/// 回退查询系统 SCM，判定服务是否已卸载以及运行 / 停止状态，避免界面长期停留在「未知」。
pub fn probe_service_status(
    winsw_exe: &str,
    service_id: &str,
    xml_path: &str,
) -> (ServiceStatus, String) {
    let output = run_winsw(winsw_exe, "status", xml_path, STATUS_TIMEOUT);
    let (status, detail) = parse_status(&output);
    if status != ServiceStatus::Unknown {
        return (status, detail);
    }
    match query_scm_state(service_id) {
        Some(ScmState::NotInstalled) => (
            ServiceStatus::NotInstalled,
            join_detail(&detail, "SCM: 服务未安装"),
        ),
        Some(ScmState::Running) => (ServiceStatus::Running, join_detail(&detail, "SCM: RUNNING")),
        Some(ScmState::Stopped) => (ServiceStatus::Stopped, join_detail(&detail, "SCM: STOPPED")),
        Some(ScmState::Other) | None => (ServiceStatus::Unknown, detail),
    }
}

/// 构造成功的命令结果，用于幂等操作无需实际执行命令时直接返回成功。
pub fn success_output(
    program: &str,
    cmd: &str,
    target: &str,
    message: impl Into<String>,
) -> CommandOutput {
    CommandOutput {
        command: vec![program.to_string(), cmd.to_string(), target.to_string()],
        exit_code: Some(0),
        stdout: message.into(),
        stderr: String::new(),
        timed_out: false,
    }
}

fn sc_command(args: &[&str], timeout: Duration) -> CommandOutput {
    run_command_with_timeout("sc", args, &[], timeout)
}

/// `sc delete` 兜底移除系统服务注册：WinSW xml 缺失 / 卸载失败时仍能清理系统侧残留。
fn sc_delete_service(
    winsw_exe: &str,
    service_id: &str,
    xml_path: &str,
    previous: &CommandOutput,
) -> CommandOutput {
    let out = sc_command(&["delete", service_id], ACTION_TIMEOUT);
    let removed = parse_scm_state(out.exit_code, &out.stdout, &out.stderr, out.timed_out)
        == Some(ScmState::NotInstalled);
    if out.success() || removed {
        out
    } else {
        failed_output(
            winsw_exe,
            "uninstall",
            xml_path,
            format!(
                "WinSW 卸载失败（{}）；sc delete 兜底失败：{}",
                first_line(&previous.summary()),
                first_line(&out.summary())
            ),
        )
    }
}

/// 幂等卸载服务：以 SCM 实际状态为准，重复卸载不会报错。
///
/// 1. 服务已不在 SCM（未安装 / 已卸载）→ 直接返回成功（no-op）；
/// 2. 服务运行中 → 先停止并等待（WinSW stop 优先，xml 缺失时回退 `sc stop`）；
/// 3. 优先 `WinSW uninstall <xml>`；xml 缺失或 WinSW 卸载失败时回退 `sc delete`；
/// 4. 最终以 SCM 复核：服务确实不存在才返回成功，否则返回失败输出。
pub fn uninstall_service(winsw_exe: &str, service_id: &str, xml_path: &str) -> CommandOutput {
    if matches!(query_scm_state(service_id), Some(ScmState::NotInstalled)) {
        return success_output(
            winsw_exe,
            "uninstall",
            xml_path,
            "服务未安装（已卸载），无需重复卸载",
        );
    }

    // 运行中先停止：优先 WinSW（阻塞等待到停止），xml 缺失时回退 sc stop。
    let xml_exists = !xml_path.trim().is_empty() && Path::new(xml_path).is_file();
    if matches!(query_scm_state(service_id), Some(ScmState::Running)) {
        if xml_exists {
            let _ = run_winsw(winsw_exe, "stop", xml_path, ACTION_TIMEOUT);
        } else {
            let _ = sc_command(&["stop", service_id], ACTION_TIMEOUT);
        }
        let started = Instant::now();
        while matches!(query_scm_state(service_id), Some(ScmState::Running)) {
            if started.elapsed() >= POLL_TIMEOUT {
                return failed_output(
                    winsw_exe,
                    "uninstall",
                    xml_path,
                    "停止服务超时，已取消卸载",
                );
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    // 主路径 WinSW uninstall；xml 缺失或 WinSW 失败时回退 sc delete。
    let last = if xml_exists {
        let out = run_winsw(winsw_exe, "uninstall", xml_path, ACTION_TIMEOUT);
        if out.success() || is_not_installed(&out) {
            out
        } else {
            sc_delete_service(winsw_exe, service_id, xml_path, &out)
        }
    } else {
        let missing = failed_output(winsw_exe, "uninstall", xml_path, "缺少服务配置 xml");
        sc_delete_service(winsw_exe, service_id, xml_path, &missing)
    };

    // 以 SCM 复核：服务确实已不存在才算卸载成功（幂等终态）。
    if matches!(query_scm_state(service_id), Some(ScmState::NotInstalled)) {
        if last.success() || is_not_installed(&last) {
            last
        } else {
            success_output(winsw_exe, "uninstall", xml_path, "服务已从系统卸载")
        }
    } else {
        failed_output(
            winsw_exe,
            "uninstall",
            xml_path,
            format!("卸载后服务仍存在于系统：{}", first_line(&last.summary())),
        )
    }
}

/// 生成部署目录旁的 xml 路径：`<安装目录>.xml`。
pub fn xml_path_for(install_dir: &Path) -> PathBuf {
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

/// XML 文本转义：`& < > " '`。
pub fn escape_xml(text: &str) -> String {
    text.chars()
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

/// WinSW v3 `status` 在服务未注册时返回退出码 1060（`NonExistent`）；
/// 个别版本会输出 `Service '...' is not installed` 之类的文本。
pub fn is_not_installed(output: &CommandOutput) -> bool {
    if output.exit_code == Some(1060) {
        return true;
    }
    let text = format!("{}\n{}", output.stdout, output.stderr).to_lowercase();
    text.contains("nonexistent")
        || text.contains("not installed")
        || text.contains("does not exist")
}

/// 解析 WinSW status 输出：保守关键词匹配。
///
/// 先判未安装（`NonExistent` / 1060），再判过渡态（`starting` / `stopping`），
/// 最后判运行 / 停止，避免 `Active (starting)` 里的 `active` 被误判成 Running；
/// 其余（含空输出、未识别文本）一律标 `Unknown`，原始文本留 status_detail。
pub fn parse_status(output: &CommandOutput) -> (ServiceStatus, String) {
    let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    let text = text.trim().to_string();
    let lower = text.to_lowercase();
    let status = if is_not_installed(output) {
        ServiceStatus::NotInstalled
    } else if lower.contains("starting") {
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

pub fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().trim().to_string()
}

/// 当前时间 epoch 秒；取不到回落 0。
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 动作的目标终态：启动只认 Running，关闭只认 Stopped。
/// 不能统一按「Running/Stopped 即终态」判断，否则 `--no-wait` 后首轮查询
/// 读到旧状态时会被误判成「启动失败」或「关闭超时」。
pub fn is_success_terminal(action: ServiceAction, status: ServiceStatus) -> bool {
    match action {
        ServiceAction::Start => status == ServiceStatus::Running,
        ServiceAction::Stop | ServiceAction::Install => status == ServiceStatus::Stopped,
        ServiceAction::Uninstall => status == ServiceStatus::NotInstalled,
        ServiceAction::Delete => false,
    }
}

/// 过渡态与未知态：继续轮询，不按终态定性。
/// `NotInstalled` 是确定终态（服务已卸载），启停轮询遇到它应立即结束。
pub fn is_non_terminal(status: ServiceStatus) -> bool {
    matches!(
        status,
        ServiceStatus::Starting | ServiceStatus::Stopping | ServiceStatus::Unknown
    )
}

/// 是否继续轮询：到达目标终态或超过总时间预算即结束；
/// 宽限期内即使仍是旧终态也继续等 SCM 完成迁移。
pub fn should_continue_polling(
    action: ServiceAction,
    status: ServiceStatus,
    elapsed: Duration,
    deadline: Duration,
) -> bool {
    if is_success_terminal(action, status) || elapsed >= deadline {
        return false;
    }
    // 未安装是确定终态：启停遇到它立即结束，不套用宽限期。
    if status == ServiceStatus::NotInstalled {
        return false;
    }
    is_non_terminal(status) || elapsed < GRACE_PERIOD
}

/// 轮询期间展示给用户的行状态：宽限期内旧终态仍显示本动作的过渡态，
/// 避免启动/关闭按钮提前恢复可点；确认失败或超过宽限期后如实展示。
pub fn display_status_during_action(
    action: ServiceAction,
    status: ServiceStatus,
    elapsed: Duration,
) -> ServiceStatus {
    if elapsed < GRACE_PERIOD && !is_success_terminal(action, status) && !is_non_terminal(status) {
        action.transitional_status()
    } else {
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(exit_code: Option<i32>, stdout: &str) -> CommandOutput {
        CommandOutput {
            command: vec!["winsw".into(), "status".into()],
            exit_code,
            stdout: stdout.into(),
            stderr: String::new(),
            timed_out: false,
        }
    }

    #[test]
    fn parse_status_recognizes_not_installed_and_roundtrips_code() {
        let (status, detail) = parse_status(&output(Some(1060), "NonExistent"));
        assert_eq!(status, ServiceStatus::NotInstalled);
        assert_eq!(detail, "NonExistent");
        assert_eq!(status.code(), "not_installed");
        assert_eq!(ServiceStatus::from_code(status.code()), status);

        assert_eq!(
            parse_status(&output(Some(1), "Service 'mysql-8.0.40' is not installed")).0,
            ServiceStatus::NotInstalled
        );
        assert_eq!(parse_status(&output(Some(1), "Active (running)")).0, ServiceStatus::Running);
        assert_eq!(parse_status(&output(Some(0), "Inactive (stopped)")).0, ServiceStatus::Stopped);
        assert_eq!(parse_status(&output(Some(1), "Active (starting)")).0, ServiceStatus::Starting);
        assert_eq!(parse_status(&output(Some(1), "Active (stopping)")).0, ServiceStatus::Stopping);
        assert_eq!(parse_status(&output(None, "")).0, ServiceStatus::Unknown);
    }

    #[test]
    fn parse_scm_state_handles_missing_and_states() {
        assert_eq!(
            parse_scm_state(Some(1060), "", "FAILED 1060: 指定的服务未安装。", false),
            Some(ScmState::NotInstalled)
        );
        assert_eq!(
            parse_scm_state(
                Some(1),
                "",
                "The specified service does not exist as an installed service.",
                false
            ),
            Some(ScmState::NotInstalled)
        );
        assert_eq!(
            parse_scm_state(
                Some(0),
                "SERVICE_NAME: mysql-8.0.40\n        STATE              : 4  RUNNING",
                "",
                false
            ),
            Some(ScmState::Running)
        );
        assert_eq!(
            parse_scm_state(Some(0), "        STATE              : 1  STOPPED", "", false),
            Some(ScmState::Stopped)
        );
        assert_eq!(
            parse_scm_state(Some(0), "        STATE              : 2  START_PENDING", "", false),
            Some(ScmState::Other)
        );
        assert_eq!(parse_scm_state(None, "", "timeout", true), None);
    }

    #[cfg(windows)]
    #[test]
    fn uninstall_service_is_idempotent_for_missing_service() {
        // 不存在的服务：重复卸载应直接返回成功（no-op），不报错。
        let out = uninstall_service("winsw.exe", "envtoys-test-missing-service", "");
        assert!(out.success(), "summary: {}", out.summary());
    }

    #[test]
    fn install_and_uninstall_have_distinct_terminals() {
        assert!(is_success_terminal(ServiceAction::Install, ServiceStatus::Stopped));
        assert!(!is_success_terminal(ServiceAction::Install, ServiceStatus::NotInstalled));
        assert!(is_success_terminal(ServiceAction::Uninstall, ServiceStatus::NotInstalled));
        assert!(!is_non_terminal(ServiceStatus::NotInstalled));
        assert!(!should_continue_polling(
            ServiceAction::Start,
            ServiceStatus::NotInstalled,
            Duration::from_secs(1),
            POLL_TIMEOUT
        ));
    }
}
