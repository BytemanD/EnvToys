//! 插件模块元数据契约。
//!
//! `app` 层按注册表组装侧边导航；`plugins` 层只登记自己模块的描述信息。
//! 新增插件的流程：在 `src/plugins/` 下新建模块目录、实现面板视图，并在
//! `plugins::registry()` 中登记一条元数据，业务代码不堆积到现有模块里。

use gpui_kit::assets::IconName;
use simpleicons_rs::{SIOPENJDK, SIPYTHON};

/// 品牌 SVG 字节（Simple Icons，CC0-1.0，取自 simpleicons-rs 常量；不写死 fill）。
pub const BRAND_PYTHON: &[u8] = SIPYTHON.svg.as_bytes();
pub const BRAND_OPENJDK: &[u8] = SIOPENJDK.svg.as_bytes();

/// 分组：运行时（语言/VM 工具链）。
pub const GROUP_RUNTIME: &str = "运行时";
/// 分组：中间件（服务注册/配置/消息等）。
pub const GROUP_MIDDLEWARE: &str = "中间件";
/// 分组：数据存储（数据库/缓存等）。
pub const GROUP_STORAGE: &str = "数据存储";

/// 侧边导航图标来源：Kit 内置 Lucide，或打包进二进制的品牌 SVG 字节。
#[derive(Clone, Copy, Debug)]
pub enum PluginIcon {
    /// Kit 自带 Lucide 图标。
    Kit(IconName),
    /// 品牌单色 SVG 字节，跟随文字色渲染。
    Brand(&'static [u8]),
}

/// 一个内置/可选模块的静态描述信息。
#[derive(Clone, Copy, Debug)]
pub struct PluginMeta {
    /// 稳定标识，用于导航选中与持久化偏好；`pip` 为现有模块。
    pub id: &'static str,
    /// 侧边导航与内容区显示名。
    pub name: &'static str,
    /// 一句话说明，展示在导航与占位卡片中。
    pub description: &'static str,
    /// 导航图标。
    pub icon: PluginIcon,
    /// 侧边栏分组（运行时 / 中间件 / 数据存储）。
    pub group: &'static str,
    /// 排序权重，小的靠前。
    pub order: i32,
    /// `true` = 已接通可运行；`false` = 占位入口，界面预留、业务功能后置。
    pub built: bool,
}
