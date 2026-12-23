//! WinSW 服务的共享契约：状态模型、动作收敛与命令辅助。
//!
//! Nacos、MySQL 等由 WinSW 托管的服务模块统一复用这里的类型与判定逻辑，
//! 避免各插件重复实现 status 文本解析、XML 转义与启停轮询收敛。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::command::{CommandOutput, run_command_text_status, run_command_with_timeout};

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
