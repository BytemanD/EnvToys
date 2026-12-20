//! 应用偏好面板：主题模式与强调配色，持久化到 SQLite 并即时应用。

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::setting::{
    SettingField, SettingGroup, SettingItem, SettingPage, Settings,
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, SharedString, Window, div, px};

use crate::app::apply_neutral_palette;
use crate::core::paths::AppPaths;
use crate::core::preferences::{
    ACCENT_PALETTES, PreferencesStore, PrefThemeMode, accent_palette, apply_accent,
};

/// 偏好设置面板。
pub struct PreferencesPanel {
    store: PreferencesStore,
    mode: PrefThemeMode,
    accent_id: String,
}

impl PreferencesPanel {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        let store = PreferencesStore::new(AppPaths::discover().db_file());
        let mode = store.theme_mode();
        let accent_id = store.accent_id();
        Self {
            store,
            mode,
            accent_id,
        }
    }

    /// 当前主题模式（下拉值）。
    pub fn mode_str(&self) -> SharedString {
        self.mode.as_str().into()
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
}

impl Render for PreferencesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();

        let mode_options: Vec<(SharedString, SharedString)> = PrefThemeMode::options()
            .into_iter()
            .map(|(value, label)| (value.into(), label.into()))
            .collect();
        let mode_value = {
            let weak = weak.clone();
            move |app: &App| {
                weak.upgrade()
                    .map(|entity| entity.read(app).mode.as_str().into())
                    .unwrap_or_else(|| SharedString::from("system"))
            }
        };
        let mode_set = {
            let weak = weak.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| {
                        this.select_mode(PrefThemeMode::from_str(value.as_ref()), cx);
                    });
                }
            }
        };

        let accent_options: Vec<(SharedString, SharedString)> = ACCENT_PALETTES
            .iter()
            .map(|palette| (palette.id.into(), palette.name.into()))
            .collect();
        let accent_value = {
            let weak = weak.clone();
            move |app: &App| {
                weak.upgrade()
                    .map(|entity| entity.read(app).accent_id.clone().into())
                    .unwrap_or_else(|| SharedString::from("iris"))
            }
        };
        let accent_set = {
            let weak = weak.clone();
            move |value: SharedString, cx: &mut App| {
                if let Some(this) = weak.upgrade() {
                    this.update(cx, |this, cx| this.select_accent(value.as_ref(), cx));
                }
            }
        };

        let settings = Settings::new("envtoys-preferences")
            .searchable(false)
            .sidebar_width(px(220.))
            .page(
                SettingPage::new("外观")
                    .description("主题模式与强调配色；偏好保存到本地数据库。")
                    .group(
                        SettingGroup::new()
                            .title("主题模式")
                            .item(
                                SettingItem::new(
                                    "外观模式",
                                    SettingField::dropdown(mode_options, mode_value, mode_set),
                                )
                                .description("跟随系统时按系统外观自动切换深浅色"),
                            ),
                    )
                    .group(
                        SettingGroup::new()
                            .title("配色")
                            .item(
                                SettingItem::new(
                                    "强调色",
                                    SettingField::dropdown(accent_options, accent_value, accent_set),
                                )
                                .description("覆盖按钮、链接、焦点环等强调色"),
                            ),
                    ),
            );

        div().size_full().child(settings).into_any_element()
    }
}
