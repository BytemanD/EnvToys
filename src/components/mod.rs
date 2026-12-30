//! 跨模块复用的展示型组件。
//!
//! 这里只放与业务无关的通用容器与布局拼装；状态、业务逻辑仍归各插件模块。
//! 各模块统一使用这里的组件搭分区，保证圆角、底色、边框、阴影与间距口径一致。

pub mod design;
pub mod panel;
pub mod section_card;
pub mod icons;
pub mod statistic;
pub mod theme_toggle;
pub mod typography;
pub mod view_switch;
pub mod settings_fields;
pub mod module_status;

pub use design::{EmptyState, ListSkeleton, StatusBadge};
pub use panel::Panel;
pub use view_switch::{ListViewMode, list_view_switch};
pub use section_card::SectionCard;
pub use statistic::StatisticCard;
pub use theme_toggle::theme_toggle;
pub use module_status::ModuleStatus;
pub use typography::{
    TextRole, Typography, body, caption, h1, h2, h3, h4, label, muted, section_title, subtitle,
    text, title,
};
pub use settings_fields::{ButtonSettingField, DropdownButtonSettingField};