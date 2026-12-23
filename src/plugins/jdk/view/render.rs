//! JDK 视图渲染：页头、安装卡片、在线目录、已安装列表与状态栏。

use gpui_kit::component::{Sizable, StyledExt as _, button::ButtonCustomVariant};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_LG,
    TEXT_SM, TEXT_XS,
};
use crate::components::{SectionCard, icons};

use super::*;

impl JdkPanel {
    fn render_view(&self, cx: &mut Context<Self>) -> AnyElement {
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
                    .child(self.render_install_card(cx))
                    .child(self.render_catalog(cx))
                    .child(self.render_installed(cx)),
            )
            .child(self.render_status_bar(cx))
            .into_any_element()
    }

    /// 页头：模块标题、说明与刷新入口。
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(TEXT_LG))
                            .font_medium()
                            .child("JDK 管理"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child("多版本归档安装 · JAVA_HOME 切换 · 不写注册表"),
                    ),
            )
            .child(
                Button::new("jdk-refresh")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_installs();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_install_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        SectionCard::new("jdk-install")
            .title("安装与本地归档")
            .trailing(
                Button::new("jdk-import-local")
                    .outline()
                    .xsmall()
                    .label("导入本机 JDK")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.import_local(cx))),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .items_center()
                    .child(
                        div()
                            .w(px(72.))
                            .text_size(px(TEXT_SM))
                            .child("安装目录"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(self.service.install_root().to_string_lossy().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child("跟随「设置 → 通用配置 → 存储目录」的 apps\\jdks，每个版本独立子目录"),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .items_center()
                    .child(
                        div()
                            .w(px(72.))
                            .text_size(px(TEXT_SM))
                            .child("本地归档"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                self.picked_zip
                                    .as_ref()
                                    .and_then(|p| p.file_name().and_then(|n| n.to_str()))
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        "选择任意厂商的 JDK zip 离线包（Oracle / Temurin / Corretto 等）"
                                            .to_string()
                                    }),
                            ),
                    )
                    .child(div().w(px(260.)).child(Input::new(&self.sha_input).small()))
                    .child(
                        Button::new("jdk-pick-zip")
                            .outline()
                            .small()
                            .label("选择 zip")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
                    )
                    .child(
                        Button::new("jdk-install-local")
                            .primary()
                            .small()
                            .label("安装本地 zip")
                            .disabled(busy || self.picked_zip.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_local_zip(cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let visible: Vec<u32> = if self.majors_expanded {
            self.majors.clone()
        } else {
            self.majors
                .iter()
                .copied()
                .filter(|&m| m >= MIN_MAJOR)
                .collect()
        };
        let old_count = self.majors.iter().filter(|&&m| m < MIN_MAJOR).count();

        let mut chips: Vec<AnyElement> = visible
            .iter()
            .map(|&major| {
                let active = major == self.selected_major;
                Button::new(format!("jdk-major-{major}"))
                    .ghost()
                    .xsmall()
                    .label(format!("{major}"))
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_major(major, cx)))
                    .into_any_element()
            })
            .collect();
        if old_count > 0 {
            let label = if self.majors_expanded {
                "收起".to_string()
            } else {
                format!("更多… ({old_count})")
            };
            chips.push(
                Button::new("jdk-majors-toggle")
                    .ghost()
                    .xsmall()
                    .label(label)
                    .disabled(self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_majors_expanded(cx)))
                    .into_any_element(),
            );
        }

        SectionCard::new("jdk-catalog")
            .h(px(220.))
            .title(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(div().child("在线版本（Temurin）"))
                    .child(h_flex().gap(px(SPACE_1)).children(chips)),
            )
            .trailing(
                Button::new("jdk-refresh-catalog")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .label("刷新目录")
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_releases(cx))),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .text_size(px(TEXT_XS))
                    .text_color(cx.theme().muted_foreground)
                    .child(div().w(px(210.)).child("版本"))
                    .child(div().w(px(80.)).child("大小"))
                    .child(div().flex_1().child("SHA-256"))
                    .child(div().w(px(80.)).child("操作")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("jdk-catalog-list")
                    .overflow_y_scrollbar()
                    .children(self.render_catalog_rows(cx)),
            )
            .into_any_element()
    }

    fn render_catalog_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.catalog_loading {
            return vec![div().py(px(SPACE_2)).child(ListSkeleton::new(4)).into_any_element()];
        }
        if let Some(err) = &self.catalog_error {
            return vec![div()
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
                .into_any_element()];
        }
        if self.releases.is_empty() {
            return vec![EmptyState::new("暂无可安装版本")
                .description("切换上方主版本或点击「刷新目录」重试")
                .compact()
                .into_any_element()];
        }
        self.releases
            .iter()
            .enumerate()
            .map(|(idx, release)| {
                let installing = self.pending.as_deref() == Some(release.id.as_str());
                let busy = self.pending.is_some();
                let label = release.display_name();
                let size = size_label(release.size);
                let sha = if release.sha256.len() >= 12 {
                    format!("{}…", &release.sha256[..12])
                } else {
                    release.sha256.clone()
                };
                let release_for_click = release.clone();
                h_flex()
                    .gap(px(SPACE_2))
                    .px(px(SPACE_2))
                    .py(px(SPACE_1))
                    .rounded(px(RADIUS_SM))
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.6))
                    .hover(|style| style.bg(cx.theme().list_hover))
                    .child(
                        div()
                            .w(px(210.))
                            .text_size(px(TEXT_SM))
                            .font_medium()
                            .child(label),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .text_size(px(TEXT_SM))
                            .child(size),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(sha),
                    )
                    .child(
                        div().w(px(80.)).child(
                            Button::new(("jdk-install", idx))
                                .outline()
                                .xsmall()
                                .label(if installing { "安装中" } else { "安装" })
                                .disabled(busy)
                                .when(installing, |b| b.child(Spinner::new().xsmall()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.install_release(release_for_click.clone(), cx)
                                })),
                        ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_installed(&self, cx: &mut Context<Self>) -> AnyElement {
        SectionCard::new("jdk-installed")
            .flex_1()
            .min_h_0()
            .title("已安装 / 已导入的 JDK")
            .trailing(
                Button::new("jdk-apply-nacos")
                    .outline()
                    .small()
                    .label("默认JDK应用到系统")
                    .disabled(self.installs.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.apply_to_nacos(cx))),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .text_size(px(TEXT_XS))
                    .text_color(cx.theme().muted_foreground)
                    .child(div().w(px(210.)).child("版本"))
                    .child(div().w(px(90.)).child("来源"))
                    .child(div().flex_1().child("JAVA_HOME"))
                    .child(div().w(px(160.)).child("操作")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("jdk-installed-list")
                    .overflow_y_scrollbar()
                    .children(self.render_installed_rows(cx)),
            )
            .into_any_element()
    }

    fn render_installed_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.installs.is_empty() {
            return vec![EmptyState::new("尚未安装 JDK")
                .description("从上方在线版本安装、选择本地 zip，或导入本机已有 JDK")
                .compact()
                .into_any_element()];
        }
        self.installs
            .iter()
            .enumerate()
            .map(|(idx, install)| {
                let selected = self.selected == Some(idx);
                let busy = self.pending.is_some();
                let id = install.id.clone();
                let id_default = id.clone();
                let id_uninstall = id.clone();
                h_flex()
                    .id(("jdk-installed", idx))
                    .gap(px(SPACE_2))
                    .px(px(SPACE_2))
                    .py(px(SPACE_1))
                    .items_center()
                    .rounded(px(RADIUS_SM))
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.6))
                    .hover(|style| style.bg(cx.theme().list_hover))
                    .when(selected, |this| this.bg(cx.theme().accent.opacity(0.12)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(idx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(210.))
                            .text_size(px(TEXT_BASE))
                            .font_medium()
                            .child(install.display_name()),
                    )
                    .child(div().w(px(90.)).child(if install.managed {
                        Tag::custom(
                            cx.theme().accent.opacity(0.12),
                            cx.theme().accent,
                            cx.theme().accent,
                        )
                        .child(div().child(install.vendor.clone()))
                    } else {
                        Tag::secondary().child(div().child(install.vendor.clone()))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child(install.java_home.clone()),
                    )
                    .child(
                        div()
                            .w(px(160.))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .when(install.is_default, |this| {
                                this.child(
                                    Tag::custom(
                                        cx.theme().success.opacity(0.12),
                                        cx.theme().success,
                                        cx.theme().success,
                                    )
                                    .child(div().child("默认")),
                                )
                            })
                            .when(!install.is_default, |this| {
                                this.child(
                                    Button::new(("jdk-set-default", idx))
                                        .ghost()
                                        .xsmall()
                                        .label("设为默认")
                                        .disabled(busy || install.is_default)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_default(&id_default, cx)
                                        })),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new(("jdk-uninstall", idx))
                                    .xsmall()
                                    .custom(
                                        ButtonCustomVariant::new(cx)
                                            .foreground(cx.theme().danger)
                                            .hover_foreground(cx.theme().danger)
                                            .hover(cx.theme().danger.opacity(0.12))
                                            .active(cx.theme().danger.opacity(0.18)),
                                    )
                                    .label("卸载")
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.uninstall(&id_uninstall, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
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
                            .child(
                                div()
                                    .w(px(6.))
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(status_color),
                            )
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

impl Render for JdkPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_view(cx)
    }
}
