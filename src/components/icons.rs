//! 应用图标统一入口：品牌 SVG 字节与内置 Lucide 图标均在此集中定义。
//!
//! 侧边导航、设置页、按钮与状态列统一调用这里的 `icon_*` 函数，不再在业务文件里
//! 直接引用 `IconName` 或 `simpleicons_rs`，方便统一调整图标风格、配色与尺寸。

use std::sync::{Arc, OnceLock};

use gpui_kit::App;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::px;
use gpui_kit::*;

use simpleicons_rs::{SIGITHUB, SIGO, SIMYSQL, SIOPENJDK, SIPYTHON};

const BRAND_GITHUB: &[u8] = SIGITHUB.svg.as_bytes();
const BRAND_PYTHON: &[u8] = SIPYTHON.svg.as_bytes();
const BRAND_OPENJDK: &[u8] = SIOPENJDK.svg.as_bytes();
const BRAND_MYSQL: &[u8] = SIMYSQL.svg.as_bytes();
const BRAND_GO: &[u8] = SIGO.svg.as_bytes();

const APP_LOGO: &[u8] = include_bytes!("../../logo/envtoys-horizontal.svg");

const BRAND_JAVA: &[u8] = include_bytes!("../../assets/icons/java.svg");
const BRAND_NACOS: &[u8] = include_bytes!("../../assets/icons/nacos.svg");
const BRAND_MYSQL_PURE: &[u8] = include_bytes!("../../assets/icons/mysql-pure.svg");
const BRAND_APACHE_MAVEN: &[u8] = include_bytes!("../../assets/icons/apache-maven.svg");

/// 横向品牌组合（图标 + 文字），按宽度等比缩放（原始比例 720×256）。
pub fn app_logo(cx: &App, width: f32) -> impl IntoElement {
    Icon::default()
        .data(APP_LOGO)
        .text_color(cx.theme().primary)
        .w(px(width))
        .h(px(width * 256. / 720.))
}

/// 侧栏与列表用无色版本，跟随主题前景色；品牌色版只给面板头部这类大图标用。
pub fn icon_github() -> Icon {
    Icon::default().data(BRAND_GITHUB)
}

pub fn icon_github_with_color() -> Icon {
    icon_github().text_color(rgb(0x4493f8))
}

pub fn icon_python() -> Icon {
    Icon::default().data(BRAND_PYTHON)
}

pub fn icon_python_with_color() -> Icon {
    icon_python().text_color(rgb(0x3776AB))
}

pub fn icon_openjdk() -> Icon {
    Icon::default().data(BRAND_OPENJDK)
}

pub fn icon_nacos() -> Icon {
    Icon::default().data(BRAND_NACOS)
}

pub fn icon_nacos_with_color() -> Icon {
    icon_nacos().text_color(rgb(0x4190ff))
}

pub fn icon_mysql() -> Icon {
    Icon::default().data(BRAND_MYSQL)
}

pub fn icon_mysql_with_color() -> Icon {
    icon_mysql().text_color(rgb(0x4479A1))
}

/// Redis 模块图标（数据库字形），品牌红只在 `_with_color` 版本出现。
pub fn icon_redis() -> Icon {
    Icon::new(IconName::Database)
}

pub fn icon_redis_with_color() -> Icon {
    icon_redis().text_color(rgb(0xDC382D))
}

/// RabbitMQ 模块图标，品牌橙只在 `_with_color` 版本出现。
pub fn icon_rabbitmq() -> Icon {
    Icon::new(IconName::Rabbit)
}

pub fn icon_rabbitmq_with_color() -> Icon {
    icon_rabbitmq().text_color(rgb(0xFF6600))
}

/// Go 模块图标，品牌蓝只在 `_with_color` 版本出现。
pub fn icon_go() -> Icon {
    Icon::default().data(BRAND_GO)
}

pub fn icon_go_with_color() -> Icon {
    icon_go().text_color(rgb(0x00ADD8))
}

// 设置页分组图标
pub fn icon_appearance() -> Icon {
    Icon::new(IconName::Palette)
}

pub fn icon_modules() -> Icon {
    Icon::new(IconName::Building2)
}

pub fn icon_general() -> Icon {
    Icon::new(IconName::Settings2)
}

pub fn icon_about() -> Icon {
    Icon::new(IconName::Info)
}

// 侧栏与权限标识
pub fn icon_settings() -> Icon {
    Icon::new(IconName::Settings).size(px(15.))
}

/// 操作历史入口图标。
pub fn icon_history() -> Icon {
    Icon::new(IconName::ClockFading).size(px(15.))
}
/// Agent Skill 模块图标。
pub fn icon_agent_skill() -> Icon {
    Icon::new(IconName::Sparkles).size(px(15.))
}
pub fn icon_trash() -> Icon {
    Icon::new(IconName::Trash)
}
pub fn icon_admin() -> Icon {
    Icon::new(IconName::ShieldCheck).size(px(12.))
}

pub fn icon_user() -> Icon {
    Icon::new(IconName::ShieldOff).size(px(12.))
}

// 通用动作
pub fn icon_refresh() -> Icon {
    Icon::new(IconName::RefreshCw)
}

// 主题模式：跟随系统 / 浅色 / 深色
pub fn icon_theme_system() -> Icon {
    Icon::new(IconName::SunMoon).size(px(15.))
}

pub fn icon_theme_light() -> Icon {
    Icon::new(IconName::SunMedium).size(px(15.))
}

pub fn icon_theme_dark() -> Icon {
    Icon::new(IconName::Moon).size(px(15.))
}

pub fn icon_task() -> Icon {
    Icon::new(IconName::ListTodo).size(px(15.))
}

pub fn icon_folder() -> Icon {
    Icon::new(IconName::Folder)
}

/// 搜索动作图标。
pub fn icon_search() -> Icon {
    Icon::new(IconName::Search)
}

/// 新增 / 安装动作图标。
pub fn icon_plus() -> Icon {
    Icon::new(IconName::Plus)
}
pub fn icon_checked() -> Icon {
    Icon::new(IconName::Check).size(px(14.))
}
/// 行内「已安装」打勾，颜色由调用方按主题 success 设置。
pub fn icon_installed_check() -> Icon {
    Icon::new(IconName::Check).size(px(14.))
}

// 服务运行状态
pub fn icon_running() -> Icon {
    Icon::new(IconName::Play)
}

pub fn icon_stopped() -> Icon {
    Icon::new(IconName::Square)
}

pub fn icon_archive() -> Icon {
    Icon::new(IconName::Archive)
}
pub fn icon_filter() -> Icon {
    Icon::new(IconName::Funnel)
}
pub fn icon_mysql_pure() -> Icon {
    Icon::default().data(BRAND_MYSQL_PURE)
}

pub fn icon_java() -> Icon {
    Icon::default().data(BRAND_JAVA)
}

pub fn icon_java_with_color() -> Icon {
    icon_java().text_color(rgb(0x5382A1))
}

pub fn icon_maven() -> Icon {
    Icon::default().data(BRAND_APACHE_MAVEN)
}

// 使用 img 可以完整显示 SVG 原色

static OPENJDK_IMG: OnceLock<Arc<Image>> = OnceLock::new();
static MAVEN_IMG: OnceLock<Arc<Image>> = OnceLock::new();

/// 复用解析后的 SVG 图像，避免每次渲染重新解析同一份静态字节。
fn load_svg_img(bytes: &'static [u8], cache: &'static OnceLock<Arc<Image>>) -> Img {
    let image = cache
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())))
        .clone();
    img(image).object_fit(ObjectFit::Contain)
}

pub fn img_openjdk() -> Img {
    load_svg_img(BRAND_OPENJDK, &OPENJDK_IMG).size(px(20.))
}
pub fn img_maven() -> Img {
    load_svg_img(BRAND_APACHE_MAVEN, &MAVEN_IMG).size(px(20.))
}
