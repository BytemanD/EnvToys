//! Maven 视图渲染：页头、在线归档目录、已安装列表（DataTable）与状态栏。

use gpui_kit::component::{Sizable, StyledExt as _, table::DataTable};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_LG, TEXT_SM,
    TEXT_XS, TopProgress,
};
use crate::components::{SectionCard, icons};

use super::*;

impl MavenPanel {
    pub(super) fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_3))
                    .child(self.render_header(cx))
                    .child(self.render_catalog(cx))
                    .child(self.render_installed(cx)),
            )
            .child(self.render_status_bar(cx))
            .into_any_element()
    }

    /// 页头：模块说明与低频离线入口。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let installing_zip = self
            .pending
            .as_deref()
            .is_some_and(|key| key.starts_with("local-"));
        let importing = self.pending.as_deref() == Some("__import__");
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        h_flex().gap(px(SPACE_2))
                        .text_size(px(TEXT_LG)).font_medium()
                        .child(icons::img_maven().size(px(28.)))
                        .child("Maven 管理"))
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child("国内镜像优先 · Apache 官方 .sha512 校验 · 默认 MAVEN_HOME 与 settings.xml 管理"),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new("maven-open-settings-dialog")
                            .outline()
                            .icon(icons::icon_settings())
                            .label("settings.xml")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("maven-open-zip-dialog")
                            .outline()
                            .icon(icons::icon_archive())
                            .label(if installing_zip { "安装中" } else { "离线安装" })
                            .disabled(busy)
                            .when(installing_zip, |button| {
                                button.child(Spinner::new().xsmall())
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_install_zip_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("maven-import-local-btn")
                            .outline()
                            .icon(icons::icon_folder())
                            .label(if importing { "识别中" } else { "引用本机 Maven" })
                            .disabled(busy)
                            .when(importing, |button| button.child(Spinner::new().xsmall()))
                            .on_click(cx.listener(|this, _, _, cx| this.import_local(cx))),
                    ),
            )
            .into_any_element()
    }

    /// 在线版本目录（DataTable）：系列筛选、镜像回退顺序与一键安装。
    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let mut chips: Vec<AnyElement> = [(None, "全部"), (Some(3), "3.x"), (Some(4), "4.x")]
            .into_iter()
            .map(|(family, label)| {
                let active = self.selected_family == family;
                Button::new(format!("maven-family-{label}"))
                    .ghost()
                    .label(label)
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_family(family, cx)))
                    .into_any_element()
            })
            .collect();
        chips.push(
            Button::new("maven-refresh-catalog")
                .ghost()
                .icon(icons::icon_refresh())
                .disabled(busy || self.catalog_loading)
                .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx)))
                .into_any_element(),
        );

        let visible_count = self.visible_releases().len();
        let body = if self.catalog_loading && self.releases.is_empty() {
            div()
                .py(px(SPACE_2))
                .child(ListSkeleton::new(4))
                .into_any_element()
        } else if let Some(err) = &self.catalog_error {
            div()
                .mt(px(SPACE_1))
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .rounded(px(RADIUS_SM))
                .bg(cx.theme().warning.opacity(0.10))
                .border_1()
                .border_color(cx.theme().warning.opacity(0.25))
                .text_size(px(TEXT_SM))
                .text_color(cx.theme().warning)
                .child(format!("{err}（仍可从本地 zip 安装）"))
                .into_any_element()
        } else if visible_count == 0 {
            EmptyState::new("暂无可安装版本")
                .description("切换系列或点击「刷新目录」重试")
                .compact()
                .into_any_element()
        } else {
            DataTable::new(&self.catalog_state)
                .stripe(true)
                .bordered(true)
                .into_any_element()
        };

        SectionCard::new("maven-catalog")
            .h(px(220.))
            .title(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(div().child("在线版本（Apache 归档）"))
                    .child(h_flex().gap(px(SPACE_1)).children(chips))
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{visible_count} 个版本 · 部署时读取官方 .sha512")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(body)
                    .when(self.catalog_loading && !self.releases.is_empty(), |this| {
                        this.child(TopProgress)
                    }),
            )
            .into_any_element()
    }

    /// 已安装 / 已导入列表（DataTable）：来源为实际下载镜像名。
    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        SectionCard::new("maven-installed")
            .flex_1()
            .min_h_0()
            .title("已安装 / 已导入的 Maven")
            .trailing(
                Button::new("maven-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_installs(cx);
                        cx.notify();
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .gap_0()
                    .child(
                        DataTable::new(&self.installed_state)
                            .stripe(true)
                            .bordered(true),
                    )
                    .when(self.installs.is_empty(), |this| {
                        this.child(
                            EmptyState::new("尚未安装 Maven")
                                .description(
                                    "从上方在线归档安装、选择本地 zip，或导入本机已有 Maven",
                                )
                                .compact(),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let status_color = match self.status_tone {
            StatusTone::Error => cx.theme().danger,
            StatusTone::Success => cx.theme().success,
            StatusTone::Working => cx.theme().accent,
            StatusTone::Warning => cx.theme().warning,
            StatusTone::Info => cx.theme().muted_foreground,
        };
        div()
            .h(px(30.))
            .flex_shrink_0()
            .child(
                StatusBar::new()
                    .size_full()
                    .left(
                        h_flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when(self.pending.is_some() || self.catalog_loading, |this| {
                                this.child(Spinner::new().xsmall())
                            })
                            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(status_color))
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(status_color)
                                    .child(self.status.clone()),
                            ),
                    )
                    .right(
                        h_flex()
                            .gap(px(SPACE_2))
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(div().child(format!("已安装 {}", self.installs.len()))),
                    ),
            )
            .into_any_element()
    }
}
