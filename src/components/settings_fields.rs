use std::{cell::Cell, rc::Rc};

use gpui_kit::component::{
    Disableable, Icon, Sizable,
    button::{Button, DropdownButton},
    menu::PopupMenuItem,
    setting::{RenderOptions, SettingFieldElement},
};
use gpui_kit::{App, ClickEvent, SharedString, Window};

/// 设置项中的按钮字段：自动跟随设置项尺寸，并在 click 时进入 loading 防止重复触发。
///
/// 内部状态放在 `Rc` 中，克隆后仍共享同一份 loading 标记；宿主视图应缓存该字段实例
/// （而不是每次 `render` 现场 `new`），否则状态会随实例一起被重建。
///
/// 点击时自动置 loading=true；耗时回调需在任务完成后调用 `set_busy(false)` 并通知宿主重绘。
#[derive(Clone)]
pub struct ButtonSettingField(Rc<Inner>);

#[derive(Clone)]
struct Inner {
    id: SharedString,
    label: SharedString,
    on_click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    configure: Rc<dyn Fn(Button) -> Button>,
    /// click 处理中或外部任务进行中时为 true，按钮显示 loading。
    loading: Rc<Cell<bool>>,
}

impl ButtonSettingField {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self(Rc::new(Inner {
            id: id.into(),
            label: label.into(),
            on_click: Rc::new(on_click),
            configure: Rc::new(|btn| btn),
            loading: Rc::new(Cell::new(false)),
        }))
    }

    /// 追加按钮自身样式，如 `.warning()`、`.disabled(...)`。
    pub fn with(mut self, configure: impl Fn(Button) -> Button + 'static) -> Self {
        Rc::make_mut(&mut self.0).configure = Rc::new(configure);
        self
    }

    /// 设置处理中状态；调用方随后通过 `window.refresh()` 或宿主实体 `cx.notify()` 触发重绘。
    pub fn set_busy(&self, busy: bool) {
        self.0.loading.set(busy);
    }

    pub fn is_busy(&self) -> bool {
        self.0.loading.get()
    }
}

impl SettingFieldElement for ButtonSettingField {
    type Element = Button;

    fn render_field(&self, options: &RenderOptions, _: &mut Window, _: &mut App) -> Self::Element {
        let on_click = self.0.on_click.clone();
        let loading = self.0.loading.clone();
        tracing::debug!("loading: ${:?}", loading);
        let btn = Button::new(self.0.id.clone())
        .outline()
            .label(self.0.label.clone())
            .with_size(options.size()) // 跟随设置项尺寸
            .disabled(options.is_disabled())
            .loading(loading.get())
            .on_click(move |event, window, cx| {
                if loading.get() {
                    cx.stop_propagation();
                    return;
                }
                loading.set(true);
                window.refresh(); // 以 loading 状态重绘
                on_click(event, window, cx);
            });
        (self.0.configure)(btn)
    }
}

/// 下拉菜单项：标签、可选图标与独立点击回调。
#[derive(Clone)]
struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    on_click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
}

/// 设置项中的下拉按钮字段：左侧主操作 + 右侧箭头展开的多个菜单操作。
///
/// 复用 [`ButtonSettingField`] 的 loading 机制（主按钮 click 期间自动置 loading，
/// 菜单项不自动置 loading，耗时操作可自行调用 `set_busy`）；宿主视图应缓存该字段实例。
#[derive(Clone)]
pub struct DropdownButtonSettingField(Rc<DropdownInner>);

#[derive(Clone)]
struct DropdownInner {
    id: SharedString,
    label: SharedString,
    icon: Option<Icon>,
    on_click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>,
    menu: Vec<MenuItem>,
    configure: Rc<dyn Fn(DropdownButton) -> DropdownButton>,
    loading: Rc<Cell<bool>>,
}

impl DropdownButtonSettingField {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self(Rc::new(DropdownInner {
            id: id.into(),
            label: label.into(),
            icon: None,
            on_click: Rc::new(on_click),
            menu: Vec::new(),
            configure: Rc::new(|btn| btn),
            loading: Rc::new(Cell::new(false)),
        }))
    }

    /// 设置主按钮图标。
    pub fn with_icon(mut self, icon: Icon) -> Self {
        Rc::make_mut(&mut self.0).icon = Some(icon);
        self
    }

    /// 追加下拉菜单项，可带图标与独立点击回调。
    pub fn with_menu_item(
        mut self,
        label: impl Into<SharedString>,
        icon: Option<Icon>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Rc::make_mut(&mut self.0).menu.push(MenuItem {
            label: label.into(),
            icon,
            on_click: Rc::new(on_click),
        });
        self
    }

    /// 追加整个下拉按钮控件的样式，如 `.outline()`、`.disabled(...)`。
    pub fn with(mut self, configure: impl Fn(DropdownButton) -> DropdownButton + 'static) -> Self {
        Rc::make_mut(&mut self.0).configure = Rc::new(configure);
        self
    }

    /// 设置处理中状态；调用方随后通过 `window.refresh()` 或宿主实体 `cx.notify()` 触发重绘。
    pub fn set_busy(&self, busy: bool) {
        self.0.loading.set(busy);
    }

    pub fn is_busy(&self) -> bool {
        self.0.loading.get()
    }
}

impl SettingFieldElement for DropdownButtonSettingField {
    type Element = DropdownButton;

    fn render_field(&self, options: &RenderOptions, _: &mut Window, _: &mut App) -> Self::Element {
        let inner = &self.0;
        let loading = inner.loading.clone();
        let on_click = inner.on_click.clone();
        let mut main = Button::new(format!("{}-main", inner.id))
            .outline()
            .label(inner.label.clone())
            .with_size(options.size())
            .disabled(options.is_disabled())
            .loading(loading.get())
            .on_click(move |event, window, cx| {
                if loading.get() {
                    cx.stop_propagation();
                    return;
                }
                loading.set(true);
                window.refresh(); // 以 loading 状态重绘
                on_click(event, window, cx);
            });
        if let Some(icon) = &inner.icon {
            main = main.icon(icon.clone());
        }

        let items = inner.menu.clone();
        let menu_loading = inner.loading.clone();
        let field = DropdownButton::new(inner.id.clone())
            .outline()
            .button(main)
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                for item in &items {
                    let mut entry = PopupMenuItem::new(item.label.clone());
                    if let Some(icon) = &item.icon {
                        entry = entry.icon(icon.clone());
                    }
                    let on_click = item.on_click.clone();
                    let loading = menu_loading.clone();
                    menu = menu.item(entry.on_click(move |event, window, cx| {
                        if loading.get() {
                            cx.stop_propagation();
                            return;
                        }
                        on_click(event, window, cx);
                    }));
                }
                menu
            })
            .with_size(options.size())
            .disabled(options.is_disabled());
        (inner.configure)(field)
    }
}
