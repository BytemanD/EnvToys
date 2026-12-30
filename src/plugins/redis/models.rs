//! Redis 模块数据模型。
//!
//! 状态与生命周期动作复用 `core::winsw` 的共享契约；两个来源（社区 zip / Memurai MSI）
//! 都落为 WinSW 托管服务，以实际 `status` 输出为准，解析不出时保留原始文本。

pub use crate::core::winsw::{ActionOutcome, ServiceAction as InstanceAction, ServiceStatus};

/// Redis 安装来源：用户显式选择，二者均为非官方 Redis Windows 发行版。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RedisSource {
    /// `tporadowski/redis` 社区原生移植 zip（BSD）。
    #[default]
    Community,
    /// Memurai Developer Edition MSI（官方 Redis Windows 合作伙伴，仅限开发测试）。
    Memurai,
}

impl RedisSource {
    pub fn code(self) -> &'static str {
        match self {
            Self::Community => "community",
            Self::Memurai => "memurai",
        }
    }

    pub fn from_code(code: &str) -> Self {
        match code {
            "memurai" => Self::Memurai,
            _ => Self::Community,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Community => "社区 zip（tporadowski/redis）",
            Self::Memurai => "Memurai Developer MSI",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Community => "社区版",
            Self::Memurai => "Memurai",
        }
    }

    pub fn service_name(self) -> &'static str {
        match self {
            Self::Community => "RedisService",
            Self::Memurai => "MemuraiService",
        }
    }

    /// 界面如实标注的来源与授权说明。
    pub fn notice(self) -> &'static str {
        match self {
            Self::Community => "社区移植，非 Redis 官方 Windows 版本（BSD 许可）",
            Self::Memurai => "Developer Edition：仅限本地开发测试，累计运行约 10 天需重启，禁止生产",
        }
    }
}

/// 单个已部署 Redis 实例（一个来源 + 版本对应一个独立 WinSW 服务与端口）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RedisInstance {
    /// WinSW 服务 id，形如 `redis-community-5.0.14.1` / `redis-memurai-4.1.2`。
    pub service_id: String,
    /// 版本号（来自离线包名或在线目录）。
    pub version: String,
    pub source: RedisSource,
    /// WinSW xml `<name>`。
    pub service_name: String,
    /// Redis 监听端口（跨所有来源全局互斥）。
    pub port: u16,
    /// 部署目录绝对路径。
    pub install_dir: String,
    /// WinSW 服务配置 xml 路径（部署目录旁）。
    pub xml_path: String,
    /// 离线包文件名（zip / msi）。
    pub source_archive: String,
    /// 服务运行状态（列表展示前会实时对账）。
    pub status: ServiceStatus,
    /// status 命令的原始 stdout / stderr，供界面排障。
    pub status_detail: String,
    /// 记录创建时间（epoch 秒）。
    pub created_at: i64,
}
