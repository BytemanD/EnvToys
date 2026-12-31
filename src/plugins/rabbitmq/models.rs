//! RabbitMQ 模块数据模型。
//!
//! 状态与生命周期动作复用 `core::winsw` 的共享契约；每个实例由 WinSW 直接托管
//! Erlang `erl.exe`，以实际 `status` 输出为准，解析不出时保留原始文本。

pub use crate::core::winsw::{ActionOutcome, ServiceAction as InstanceAction, ServiceStatus};

/// 单个已部署 RabbitMQ 实例（一个版本 + 一个 AMQP 端口对应一套独立目录与 WinSW 服务）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RabbitInstance {
    /// WinSW 服务 id，形如 `rabbitmq-4.4.2-5672`。
    pub service_id: String,
    /// RabbitMQ 版本号（来自离线包名或在线目录）。
    pub version: String,
    /// AMQP 监听端口（默认 5672）。
    pub amqp_port: u16,
    /// 管理插件 HTTP 端口（由 AMQP 端口派生，默认 15672）。
    pub mgmt_port: u16,
    /// Erlang 节点分发端口（由 AMQP 端口派生，默认 25672）。
    pub dist_port: u16,
    /// Erlang 节点 cookie（写入 WinSW 环境变量与 `base/.erlang.cookie`）。
    pub cookie: String,
    /// 随附 Erlang/OTP 版本。
    pub erlang_version: String,
    /// WinSW xml `<name>`。
    pub service_name: String,
    /// 部署目录绝对路径。
    pub install_dir: String,
    /// WinSW 服务配置 xml 路径（部署目录旁）。
    pub xml_path: String,
    /// RabbitMQ 离线包文件名。
    pub source_archive: String,
    /// 服务运行状态（列表展示前会实时对账）。
    pub status: ServiceStatus,
    /// status 命令的原始 stdout / stderr，供界面排障。
    pub status_detail: String,
    /// 记录创建时间（epoch 秒）。
    pub created_at: i64,
}

/// epmd 端口：同一台机器上所有 Erlang 节点共用，无法做成每实例独立端口。
pub const EPMD_PORT: u16 = 4369;

/// 由 AMQP 端口派生管理 UI / 分发 / CLI 端口区间。
///
/// 以 5672 → 15672 / 25672 / 35672-35682 为基准做等量偏移，保证多实例互不冲突；
/// 超出 65535 的端口返回 `None`，由部署流程拒绝。
pub fn derived_ports(amqp_port: u16) -> Option<DerivedPorts> {
    let offset = i32::from(amqp_port) - 5672;
    let mgmt_port = u16::try_from(15672 + offset).ok()?;
    let dist_port = u16::try_from(25672 + offset).ok()?;
    let ctl_min = u16::try_from(35672 + offset).ok()?;
    let ctl_max = u16::try_from(35682 + offset).ok()?;
    if [mgmt_port, dist_port, ctl_min, ctl_max]
        .iter()
        .any(|p| *p == 0 || *p > u16::MAX)
    {
        return None;
    }
    Some(DerivedPorts {
        mgmt_port,
        dist_port,
        ctl_min,
        ctl_max,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivedPorts {
    pub mgmt_port: u16,
    pub dist_port: u16,
    pub ctl_min: u16,
    pub ctl_max: u16,
}

impl DerivedPorts {
    /// 该实例占用的所有端口区间，用于多实例互斥。
    pub fn ranges(self, amqp_port: u16) -> Vec<(u16, u16)> {
        vec![
            (amqp_port, amqp_port),
            (self.mgmt_port, self.mgmt_port),
            (self.dist_port, self.dist_port),
            (self.ctl_min, self.ctl_max),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_ports_follow_default_baseline() {
        let d = derived_ports(5672).expect("default port");
        assert_eq!(d.mgmt_port, 15672);
        assert_eq!(d.dist_port, 25672);
        assert_eq!(d.ctl_min, 35672);
        assert_eq!(d.ctl_max, 35682);
    }

    #[test]
    fn derived_ports_shift_with_amqp_port_and_reject_overflow() {
        let d = derived_ports(5675).expect("shifted port");
        assert_eq!(d.mgmt_port, 15675);
        assert_eq!(d.dist_port, 25675);
        assert_eq!(d.ctl_min, 35675);
        assert_eq!(d.ctl_max, 35685);
        assert!(derived_ports(35526).is_none());
    }
}
