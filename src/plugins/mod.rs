pub mod pip;

use crate::core::plugin::PluginMeta;
use gpui_kit::assets::IconName;

/// 内置模块注册表。
///
/// 新插件在此登记；`built = false` 的模块只渲染占位卡片，按钮不得冒充可用。
pub fn registry() -> Vec<PluginMeta> {
    vec![
        PluginMeta {
            id: "pip",
            name: "Python 包管理",
            description: "uv 优先 · 环境与已安装包",
            icon: IconName::Package2,
            order: 10,
            built: true,
        },
        PluginMeta {
            id: "env",
            name: "环境变量",
            description: "项目与系统环境变量管理（占位）",
            icon: IconName::Braces,
            order: 20,
            built: false,
        },
        PluginMeta {
            id: "db",
            name: "数据库服务",
            description: "本地数据库服务状态（占位）",
            icon: IconName::Database,
            order: 30,
            built: false,
        },
    ]
}
