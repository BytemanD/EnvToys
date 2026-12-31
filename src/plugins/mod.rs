pub mod agent_skill;
pub mod go;
pub mod java;
pub mod mysql;
pub mod nacos;
pub mod pip;
pub mod rabbitmq;
pub mod redis;

use crate::{
    components::icons,
    core::plugin::{GROUP_AI, GROUP_MIDDLEWARE, GROUP_RUNTIME, GROUP_STORAGE, PluginMeta},
};

/// 内置模块注册表。
///
/// 新插件在此登记；`built = false` 的模块只渲染占位卡片，按钮不得冒充可用。
pub fn registry() -> Vec<PluginMeta> {
    vec![
        PluginMeta {
            id: "pip",
            name: "Python",
            description: "uv 优先 · 环境与已安装包",
            icon: || icons::icon_python(),
            group: GROUP_RUNTIME,
            order: 10,
            built: true,
        },
        PluginMeta {
            id: "go",
            name: "Go",
            description: "官方 zip 多版本安装 · 用户级 GOROOT / GOPROXY",
            icon: || icons::icon_go(),
            group: GROUP_RUNTIME,
            order: 20,
            built: true,
        },
        PluginMeta {
            id: "jdk",
            name: "Java",
            description: "JDK / Maven 多版本归档安装 · 环境变量切换",
            icon: || icons::icon_java(),
            group: GROUP_RUNTIME,
            order: 30,
            built: true,
        },
        PluginMeta {
            id: "nacos",
            name: "Nacos",
            description: "Nacos 服务部署与状态管理（多版本共存）",
            icon: || icons::icon_nacos(),
            group: GROUP_MIDDLEWARE,
            order: 20,
            built: true,
        },
        PluginMeta {
            id: "mysql",
            name: "MySQL",
            description: "离线 zip 部署 · WinSW 服务管理（多版本共存）",
            icon: || icons::icon_mysql_pure(),
            group: GROUP_STORAGE,
            order: 40,
            built: true,
        },
        PluginMeta {
            id: "redis",
            name: "Redis",
            description: "社区 zip / Memurai 双来源可选 · WinSW 服务管理",
            icon: || icons::icon_redis(),
            group: GROUP_STORAGE,
            order: 50,
            built: true,
        },
        PluginMeta {
            id: "rabbitmq",
            name: "RabbitMQ",
            description: "Erlang/OTP + 便携 zip · WinSW 直接托管 · 多实例隔离",
            icon: || icons::icon_rabbitmq(),
            group: GROUP_STORAGE,
            order: 60,
            built: true,
        },
        PluginMeta {
            id: "agent-skill",
            name: "Agent Skill",
            description: "在线搜索 · 全局 .agents/skills 安装与卸载",
            icon: || icons::icon_agent_skill(),
            group: GROUP_AI,
            order: 10,
            built: true,
        },
    ]
}
