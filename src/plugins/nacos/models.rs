//! Nacos 模块数据模型。
//!
//! 状态以 WinSW 实际输出为准；解析不出时保留原始文本，不编造运行结论。

/// 单个已部署 Nacos 实例（一个版本对应一个独立服务）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NacosInstance {
    /// WinSW 服务 id，形如 `nacos-3.3.1`。
    pub service_id: String,
    /// 版本号（来自 zip 名 / 解压目录名；解析不出时兜底为目录名）。
    pub version: String,
    /// 服务展示名（WinSW xml `<name>`）。
    pub service_name: String,
    /// 部署目录绝对路径。
    pub install_dir: String,
    /// WinSW 服务配置 xml 路径（部署目录旁）。
    pub xml_path: String,
    /// 离线包文件名 / 源 zip 路径。
    pub source_zip: String,
    /// 服务运行状态（由 `WinSW.exe status` 输出解析；列表展示前会实时刷新）。
    pub status: ServiceStatus,
    /// status 命令的原始 stdout / stderr，供界面排障。
    pub status_detail: String,
    /// 记录创建时间（epoch 秒）。
    pub created_at: i64,
}

/// WinSW 服务运行状态。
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
}

impl ServiceStatus {
    /// 持久化用的稳定标识。
    pub fn code(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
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
            Self::Unknown => "未知",
        }
    }
}

/// 实例生命周期操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InstanceAction {
    #[default]
    Start,
    Stop,
    Uninstall,
    Delete,
}

impl InstanceAction {
    /// 按钮展示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "启动",
            Self::Stop => "关闭",
            Self::Uninstall => "卸载",
            Self::Delete => "删除",
        }
    }

    /// 启停动作期间界面应展示的过渡态。
    pub fn transitional_status(self) -> ServiceStatus {
        match self {
            Self::Start => ServiceStatus::Starting,
            Self::Stop => ServiceStatus::Stopping,
            Self::Uninstall | Self::Delete => ServiceStatus::Unknown,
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
    Blocked(crate::core::command::CommandOutput),
}
