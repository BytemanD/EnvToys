use gpui_kit::component::button::Button;
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, px};

use crate::components::design::SPACE_3;
use crate::components::typography::caption;
use crate::plugins::mysql::feed;
use crate::plugins::mysql::models::MysqlInstance;
use crate::plugins::mysql::table::MysqlVersionRow;
use crate::plugins::mysql::view::MysqlPanel;

#[derive(Clone)]
enum DetailLine {
    Field(&'static str, String),
    Separator,
}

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

fn install_lines(install: &MysqlInstance, index: usize, total: usize) -> Vec<DetailLine> {
    let mut lines = Vec::new();
    if total > 1 {
        lines.push(DetailLine::Separator);
        lines.push(DetailLine::Field("实例", format!("第 {} 个", index + 1)));
    }
    lines.extend(
        [
            ("服务 ID", install.service_id.clone()),
            ("端口", install.port.to_string()),
            ("状态", install.status.label().to_string()),
            ("安装目录", install.install_dir.clone()),
            ("配置文件", install.xml_path.clone()),
            ("来源压缩包", install.source_zip.clone()),
            ("状态详情", install.status_detail.clone()),
        ]
        .into_iter()
        .filter_map(|(label, value)| field(label, value)),
    );
    lines
}

fn build_lines(row: &MysqlVersionRow, checksum: Option<&str>) -> Vec<DetailLine> {
    let mut lines = Vec::new();
    lines.extend(
        [
            ("完整版本", format!("MySQL {}", row.version)),
            ("归档文件", row.archive_name()),
            ("SHA-256", checksum.unwrap_or_default().to_string()),
            ("下载地址（首选）", feed::download_candidates(&row.version).first().cloned().unwrap_or_default()),
        ]
        .into_iter()
        .filter_map(|(label, value)| field(label, value)),
    );
    let total = row.installs.len();
    for (index, install) in row.installs.iter().enumerate() {
        lines.extend(install_lines(install, index, total));
    }
    lines
}

fn detail_dialog(
    window: &mut Window,
    cx: &mut Context<MysqlPanel>,
    title: &'static str,
    lines: Vec<DetailLine>,
) {
    window.open_dialog(cx, move |dialog, _window, _cx| {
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
                    .child(v_flex().max_h(px(420.)).overflow_y_scrollbar().child(list))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("mysql-detail-close")
                                .outline()
                                .small()
                                .label("关闭")
                                .on_click(|_event, window, cx| window.close_dialog(cx)),
                        ),
                    )
            })
    });
}

impl MysqlPanel {
    pub(crate) fn open_version_detail(
        &mut self,
        row: MysqlVersionRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = if row.release.is_some() && !row.installs.is_empty() {
            "版本与实例详情"
        } else if row.release.is_some() {
            "在线版本详情"
        } else {
            "MySQL 实例详情"
        };
        let checksum = self.checksums.get(&row.archive_name()).map(String::as_str);
        detail_dialog(window, cx, title, build_lines(&row, checksum));
    }
}
