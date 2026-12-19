//! 插件模块元数据契约。
//!
//! `app` 层按注册表组装侧边导航；`plugins` 层只登记自己模块的描述信息。
//! 新增插件的流程：在 `src/plugins/` 下新建模块目录、实现面板视图，并在
//! `plugins::registry()` 中登记一条元数据，业务代码不堆积到现有模块里。

use gpui_kit::assets::IconName;

/// 一个内置/可选模块的静态描述信息。
#[derive(Clone, Debug)]
pub struct PluginMeta {
    /// 稳定标识，用于导航选中与持久化偏好；`pip` 为现有模块。
    pub id: &'static str,
    /// 侧边导航与内容区显示名。
    pub name: &'static str,
    /// 一句话说明，展示在导航与占位卡片中。
    pub description: &'static str,
    /// 导航图标。
    pub icon: IconName,
    /// 排序权重，小的靠前。
    pub order: i32,
    /// `true` = 已接通可运行；`false` = 占位入口，界面预留、业务功能后置。
    pub built: bool,
}
