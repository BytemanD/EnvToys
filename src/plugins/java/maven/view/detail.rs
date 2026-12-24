//! Maven 行详情弹窗：主表只保留核心列，
//! MAVEN_HOME、安装目录、SHA-512、下载地址等长字段用 DescriptionList 折行展示。

use gpui_kit::component::button::Button;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, px};

use crate::components::design::SPACE_3;
use crate::components::typography::caption;
use crate::plugins::java::jdk::models::size_label;
use crate::plugins::java::maven::models::{MavenInstall, MavenRelease};
use crate::plugins::java::maven::view::MavenPanel;

/// 长字段值：占满剩余宽度并折行，避免路径 / 哈希 / URL 横向溢出。
fn long_value(text: impl Into<String>) -> AnyElement {
    caption(text.into())
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .into_any_element()
}

/// 单列横向 DescriptionList：标签固定窄宽，值区可折行。
fn detail_list(rows: Vec<(&'static str, String)>) -> DescriptionList {
    let items = rows
        .into_iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(label, value)| DescriptionItem::new(label).value(long_value(value)));
    DescriptionList::horizontal()
        .columns(1)
        .label_width(px(96.))
        .small()
        .children(items)
}

fn detail_dialog(
    window: &mut Window,
    cx: &mut Context<MavenPanel>,
    title: &'static str,
    rows: Vec<(&'static str, String)>,
) {
    window.open_dialog(cx, move |dialog, _window, _cx| {
        // content 是可多次执行的 Fn 闭包，DescriptionList 不能 Copy，每次从行数据重建。
        let rows = rows.clone();
        dialog
            .title(title)
            .width(px(580.))
            .content(move |body, _window, _cx| {
                let list = detail_list(rows.clone());
                body.gap(px(SPACE_3))
                    .child(
                        v_flex()
                            .max_h(px(420.))
                            .overflow_y_scrollbar()
                            .child(list),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("maven-detail-close")
                                .outline()
                                .small()
                                .label("关闭")
                                .on_click(|_event, window, cx| window.close_dialog(cx)),
                        ),
                    )
            })
    });
}

impl MavenPanel {
    /// 已安装 / 已导入 Maven 的 MAVEN_HOME、来源与校验信息。
    pub(crate) fn open_install_detail(
        &mut self,
        install: MavenInstall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = vec![
            ("MAVEN_HOME", install.maven_home),
            ("安装目录", install.install_dir),
            ("来源 URL", install.source_url),
            ("SHA-512", install.sha512),
            (
                "是否默认",
                if install.is_default { "是".into() } else { "否".into() },
            ),
            (
                "管理方式",
                if install.managed {
                    "EnvToys 安装（卸载时删除安装目录）".into()
                } else {
                    "本机导入（卸载仅删除 EnvToys 记录）".into()
                },
            ),
        ];
        detail_dialog(window, cx, "Maven 详情", rows);
    }

    /// 在线归档的文件名、大小、校验值与下载地址。
    pub(crate) fn open_release_detail(
        &mut self,
        release: MavenRelease,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = vec![
            ("完整版本", release.display_name()),
            ("系列", format!("{}.x", release.family)),
            ("归档大小", size_label(release.size)),
            ("SHA-512", release.sha512),
            ("下载地址", release.url),
            ("归档文件名", release.archive_name),
        ];
        detail_dialog(window, cx, "在线版本详情", rows);
    }
}
