//! JDK 版本详情弹窗：合并行的完整信息用 DescriptionList 只读展示。
//!
//! 一个版本可能对应在线条目与若干本机副本（历史遗留的多目录安装），
//! 长路径 / SHA / URL 折行显示；副本的卸载 / 设默认操作在表格行尾菜单。

use gpui_kit::component::button::Button;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, px};

use crate::components::design::SPACE_3;
use crate::components::typography::caption;
use crate::plugins::java::jdk::models::{JdkInstall, size_label};
use crate::plugins::java::jdk::table::JdkVersionRow;
use crate::plugins::java::jdk::view::JdkPanel;

/// 可跨弹窗闭包克隆的详情行（DescriptionItem 本身不保证 Clone）。
#[derive(Clone)]
enum DetailLine {
    Field(&'static str, String),
    Separator,
}

/// 长字段值：占满剩余宽度并按字符边界折行，避免路径 / 哈希 / URL 横向溢出。
fn long_value(text: impl Into<String>) -> AnyElement {
    caption(text.into())
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .into_any_element()
}

fn field(label: &'static str, value: String) -> Option<DetailLine> {
    let value = value.trim().to_string();
    (!value.is_empty()).then(|| DetailLine::Field(label, value))
}

fn install_lines(install: &JdkInstall, index: usize, total: usize) -> Vec<DetailLine> {
    let mut lines = Vec::new();
    if total > 1 {
        lines.push(DetailLine::Separator);
        lines.push(DetailLine::Field("副本", format!("第 {} 份", index + 1)));
    }
    lines.extend(
        [
            ("JAVA_HOME", install.java_home.clone()),
            ("安装目录", install.install_dir.clone()),
            ("来源 URL", install.source_url.clone()),
            ("SHA-256", install.sha256.clone()),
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
        ]
        .into_iter()
        .filter_map(|(label, value)| field(label, value)),
    );
    lines
}

fn build_lines(row: &JdkVersionRow) -> Vec<DetailLine> {
    let mut lines = Vec::new();
    if let Some(release) = &row.release {
        lines.extend(
            [
                ("完整版本", release.display_name()),
                ("归档大小", size_label(release.size)),
                ("SHA-256", release.sha256.clone()),
                ("下载地址", release.url.clone()),
                ("归档文件名", release.archive_name.clone()),
            ]
            .into_iter()
            .filter_map(|(label, value)| field(label, value)),
        );
    }
    let total = row.installs.len();
    for (index, install) in row.installs.iter().enumerate() {
        lines.extend(install_lines(install, index, total));
    }
    lines
}

fn detail_dialog(
    window: &mut Window,
    cx: &mut Context<JdkPanel>,
    title: &'static str,
    lines: Vec<DetailLine>,
) {
    window.open_dialog(cx, move |dialog, _window, _cx| {
        // content 是可多次执行的 Fn 闭包，每次从可克隆的行数据重建 DescriptionList。
        let lines = lines.clone();
        dialog
            .title(title)
            .width(px(580.))
            .content(move |body, _window, _cx| {
                let items = lines.iter().map(|line| match line {
                    DetailLine::Field(label, value) => {
                        DescriptionItem::new(*label).value(long_value(value.clone()))
                    }
                    DetailLine::Separator => DescriptionItem::Separator,
                });
                let list = DescriptionList::horizontal()
                    .columns(1)
                    .label_width(px(96.))
                    .small()
                    .children(items);
                body.gap(px(SPACE_3))
                    .child(
                        v_flex()
                            .max_h(px(420.))
                            .overflow_y_scrollbar()
                            .child(list),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("jdk-detail-close")
                                .outline()
                                .small()
                                .label("关闭")
                                .on_click(|_event, window, cx| window.close_dialog(cx)),
                        ),
                    )
            })
    });
}

impl JdkPanel {
    /// 合并版本行详情：在线归档信息 + 一个或多个本机副本信息。
    pub(crate) fn open_version_detail(
        &mut self,
        row: JdkVersionRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if row.release.is_some() && !row.installs.is_empty() {
            "版本与安装详情"
        } else if row.release.is_some() {
            "在线版本详情"
        } else {
            "JDK 详情"
        };
        detail_dialog(window, cx, title, build_lines(&row));
    }
}
