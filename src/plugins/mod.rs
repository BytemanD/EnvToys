pub mod jdk;
pub mod mysql;
pub mod nacos;
pub mod pip;

use gpui_kit::component::Sizable;

use crate::{components::icons, core::plugin::{
    GROUP_MIDDLEWARE, GROUP_RUNTIME, GROUP_STORAGE, PluginMeta,
}};

/// 内置模块注册表。
///
/// 新插件在此登记；`built = false` 的模块只渲染占位卡片，按钮不得冒充可用。
pub fn registry() -> Vec<PluginMeta> {
    vec![
        PluginMeta {
            id: "pip",
            name: "Python环境",
            description: "uv 优先 · 环境与已安装包",
            icon: || icons::icon_python(),
            group: GROUP_RUNTIME,
            order: 10,
            built: true,
        },
        PluginMeta {
            id: "jdk",
            name: "JDK 管理",
            description: "多版本归档安装 · JAVA_HOME 切换",
            icon: || icons::icon_openjdk(),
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
            name: "MySQL 服务",
            description: "离线 zip 部署 · WinSW 服务管理（多版本共存）",
            icon: || icons::icon_mysql().large(),
            group: GROUP_STORAGE,
            order: 40,
            built: true,
        },
    ]
}
