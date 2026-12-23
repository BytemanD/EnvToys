//! Pip 视图表单小组件：镜像预设下拉与标签输入行。

use super::*;

/// 镜像预设下拉：选中后回填主源 URL。
pub(super) fn mirror_preset_field(index: &Entity<InputState>) -> AnyElement {
    let index_c = index.clone();
    let trigger = Button::new("mirror-preset")
        .outline()
        .label("选择镜像预设")
        .dropdown_caret(true);

    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(150.)).child(""))
        .child(trigger.dropdown_menu(move |menu, _window, _cx| {
            let mut menu = menu.min_w(px(220.));
            for mirror in UV_MIRRORS {
                let index_c = index_c.clone();
                let url = mirror.index_url;
                menu = menu.item(
                    PopupMenuItem::new(mirror.name).on_click(move |_, window, cx| {
                        index_c.update(cx, |state, cx| state.set_value(url, window, cx));
                    }),
                );
            }
            menu
        }))
        .into_any_element()
}

pub(super) fn config_field(label: SharedString, state: &Entity<InputState>) -> AnyElement {
    h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(150.)).child(label))
        .child(div().flex_1().child(Input::new(state)))
        .into_any_element()
}
