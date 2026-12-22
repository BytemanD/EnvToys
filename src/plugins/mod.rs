pub mod jdk;
pub mod nacos;
pub mod pip;

use crate::core::plugin::{
    GROUP_MIDDLEWARE, GROUP_RUNTIME, GROUP_STORAGE, PluginIcon, PluginMeta, BRAND_OPENJDK,
    BRAND_PYTHON,
};
use gpui_kit::assets::IconName;

/// 内置模块注册表。
///
/// 新插件在此登记；`built = false` 的模块只渲染占位卡片，按钮不得冒充可用。
pub fn registry() -> Vec<PluginMeta> {
    vec![
        PluginMeta {
            id: "pip",
            name: "Python环境",
            description: "uv 优先 · 环境与已安装包",
            icon: PluginIcon::Brand(BRAND_PYTHON),
            group: GROUP_RUNTIME,
            order: 10,
            built: true,
        },
        PluginMeta {
            id: "jdk",
            name: "JDK 管理",
            description: "多版本归档安装 · JAVA_HOME 切换",
            icon: PluginIcon::Brand(BRAND_OPENJDK),
            group: GROUP_RUNTIME,
            order: 30,
            built: true,
        },
        PluginMeta {
            id: "nacos",
            name: "Nacos",
            description: "Nacos 服务部署与状态管理（多版本共存）",
            icon: PluginIcon::Kit(IconName::Server),
            group: GROUP_MIDDLEWARE,
            order: 20,
            built: true,
        },
        PluginMeta {
            id: "db",
            name: "数据库服务",
            description: "本地数据库服务状态（占位）",
            icon: PluginIcon::Kit(IconName::Database),
            group: GROUP_STORAGE,
            order: 40,
            built: false,
        },
    ]
}
