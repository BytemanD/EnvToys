//! 应用偏好面板：主题模式、强调配色与通用服务运行环境配置，持久化到 SQLite 并即时应用。

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{Context, SharedString, Window};

use crate::app::apply_neutral_palette;
use crate::core::paths::AppPaths;
use crate::core::preferences::{
    PreferencesStore, PrefThemeMode, accent_palette, apply_accent,
};
use crate::core::service_config::ServiceConfig;

/// 通用服务配置项字段标识，用于目录选择回调回填。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceField {
    StorageDir,
}

/// 偏好设置面板。
pub struct PreferencesPanel {
    store: PreferencesStore,
    mode: PrefThemeMode,
    accent_id: String,
    service: ServiceConfig,
}

impl PreferencesPanel {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let store = PreferencesStore::new(AppPaths::discover().db_file());
        let mode = store.theme_mode();
        let accent_id = store.accent_id();
        let service = ServiceConfig::load();
        Self {
            store,
            mode,
            accent_id,
            service,
        }
    }

    /// 当前主题模式（下拉值）。
    pub fn mode_str(&self) -> SharedString {
        self.mode.as_str().into()
    }

    /// 当前主题模式。
    pub(crate) fn mode(&self) -> PrefThemeMode {
        self.mode
    }

    /// 快捷入口：按「跟随系统 → 浅色 → 深色」轮转一次。
    pub(crate) fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        self.select_mode(self.mode.next(), cx);
    }

    /// 当前强调色标识（下拉值）。
    pub fn accent_id(&self) -> SharedString {
        self.accent_id.clone().into()
    }

    pub fn select_mode(&mut self, mode: PrefThemeMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.store.set_theme_mode(mode);
        match mode {
            PrefThemeMode::System => Theme::sync_system_appearance(None, cx),
            PrefThemeMode::Light => Theme::change(ThemeMode::Light, None, cx),
            PrefThemeMode::Dark => Theme::change(ThemeMode::Dark, None, cx),
        }
        // 切换模式后 Kit 会重载对应注册主题，需要把自定义中性分层色板与强调色重新写回。
        let palette = accent_palette(&self.accent_id);
        Theme::update(cx, |theme| {
            apply_neutral_palette(theme);
            apply_accent(theme, palette);
        });
        cx.notify();
    }

    pub fn select_accent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.accent_id = id.to_string();
        self.store.set_accent_id(id);
        let palette = accent_palette(id);
        Theme::update(cx, |theme| apply_accent(theme, palette));
        cx.notify();
    }

    /// 存储目录（供偏好页渲染读取）。
    pub fn storage_dir(&self) -> &str {
        &self.service.storage_dir
    }

    /// GitHub 加速镜像开关（供偏好页渲染读取）。
    pub fn gh_proxy_enabled(&self) -> bool {
        self.service.gh_proxy_enabled
    }

    /// 切换 GitHub 加速镜像开关并落库。
    pub fn set_gh_proxy(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.service.gh_proxy_enabled = enabled;
        self.service.save();
        cx.notify();
    }

    /// 安装成功后是否立即删除下载包。
    pub fn download_delete_immediately(&self) -> bool {
        self.service.download_delete_immediately
    }

    /// 切换「安装后立即删除下载包」并落库。
    pub fn set_download_delete_immediately(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.service.download_delete_immediately = enabled;
        self.service.save();
        cx.notify();
    }

    /// 下载包保留天数。
    pub fn download_retain_days(&self) -> u32 {
        self.service.download_retain_days
    }

    /// 修改下载包保留天数并落库。
    pub fn set_download_retain_days(&mut self, days: u32, cx: &mut Context<Self>) {
        self.service.download_retain_days = days.clamp(1, 365);
        self.service.save();
        cx.notify();
    }

    /// 目录选择在后台执行，回填后写回同一 SQLite 键值表。
    pub(crate) fn pick_service(&mut self, field: ServiceField, cx: &mut Context<Self>) {
        let current = match field {
            ServiceField::StorageDir => self.service.storage_dir.clone(),
        };
        cx.spawn(async move |this, cx| {
            let dialog = rfd::FileDialog::new();
            let dialog = if !current.trim().is_empty() {
                dialog.set_directory(current)
            } else {
                dialog
            };
            let picked = match field {
                ServiceField::StorageDir => dialog.pick_folder(),
            };
            let _ = this.update(cx, |this, cx| {
                let Some(path) = picked else {
                    cx.notify();
                    return;
                };
                let value = path.to_string_lossy().into_owned();
                match field {
                    ServiceField::StorageDir => this.service.storage_dir = value,
                }
                this.service.save();
                cx.notify();
            });
        })
        .detach();
    }
}
