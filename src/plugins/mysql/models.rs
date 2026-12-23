//! MySQL 模块数据模型。
//!
//! 状态与生命周期动作复用 `core::winsw` 的共享契约；
//! 状态以 WinSW 实际输出为准，解析不出时保留原始文本，不编造运行结论。

pub use crate::core::winsw::{ActionOutcome, ServiceAction as InstanceAction, ServiceStatus};

/// 单个已部署 MySQL 实例（一个版本对应一个独立服务与端口）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MysqlInstance {
    /// WinSW 服务 id，形如 `mysql-8.0.40`。
    pub service_id: String,
    /// 版本号（来自 zip 名 / 解压目录名；解析不出时兜底为目录名）。
    pub version: String,
    /// 服务展示名（WinSW xml `<name>`）。
    pub service_name: String,
    /// MySQL 监听端口（写入 `my.ini`，多版本共存须互不相同）。
    pub port: u16,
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
