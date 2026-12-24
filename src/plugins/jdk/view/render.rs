//! JDK 视图渲染：页头、安装卡片、在线目录、已安装列表与状态栏。

use gpui_kit::component::{
    Sizable, StyledExt as _,
    menu::{DropdownMenu, PopupMenuItem},
};

use crate::components::design::{
    EmptyState, ListSkeleton, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, StatusBadge, TEXT_BASE,
    TEXT_LG, TEXT_SM, TEXT_XS, TopProgress, tabular_nums,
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
                    .child(self.render_sources(cx))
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
                            .child("多版本归档安装 · 默认 JDK 写入用户环境变量 · 不写系统级注册表"),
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

    /// 两条纳管路径并列：托管安装（复制归档目录）与引用本机（只登记路径）。
    fn render_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let installing_zip = self
            .pending
            .as_deref()
            .is_some_and(|key| key.starts_with("local-"));
        let importing = self.pending.as_deref() == Some("__import__");
        let picked_name = self
            .picked_zip
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .map(str::to_string);
        let muted = cx.theme().muted_foreground;

        h_flex()
            .gap(px(SPACE_3))
            .items_stretch()
            .child(
                SectionCard::new("jdk-install-zip")
                    .flex_1()
                    .min_w_0()
                    .title("从 zip 安装")
                    .child(
                        h_flex()
                            .gap(px(SPACE_2))
                            .items_center()
                            .child(
                                Button::new("jdk-pick-zip")
                                    .outline()
                                    .small()
                                    .icon(icons::icon_archive())
                                    .label("选择 zip")
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
                            )
                            .child(match picked_name {
                                Some(name) => div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_SM))
                                    .text_ellipsis()
                                    .child(name)
                                    .into_any_element(),
                                None => div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_XS))
                                    .text_color(muted)
                                    .text_ellipsis()
                                    .child("任意厂商 JDK zip（Oracle / Temurin / Corretto）")
                                    .into_any_element(),
                            }),
                    )
                    .child(Input::new(&self.sha_input).small())
                    .child(div().flex_1())
                    .child(h_flex().justify_end().child(
                        Button::new("jdk-install-local")
                            .primary()
                            .small()
                            .label(if installing_zip { "安装中" } else { "安装本地 zip" })
                            .disabled(busy || self.picked_zip.is_none())
                            .when(installing_zip, |button| {
                                button.child(Spinner::new().xsmall())
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.install_local_zip(cx))),
                    )),
            )
            .child(
                SectionCard::new("jdk-import-local")
                    .flex_1()
                    .min_w_0()
                    .title("引用本机 JDK")
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(muted)
                            .child("适用于安装器安装或手动解压的 JDK：读取目录下的 bin\\java.exe，登记 JAVA_HOME。"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(muted)
                            .child("不复制、不移动文件；移除记录不会影响本机 JDK。"),
                    )
                    .child(div().flex_1())
                    .child(h_flex().justify_end().child(
                        Button::new("jdk-import-local-btn")
                            .primary()
                            .small()
                            .label(if importing { "识别中" } else { "导入本机 JDK" })
                            .disabled(busy)
                            .when(importing, |button| button.child(Spinner::new().xsmall()))
                            .on_click(cx.listener(|this, _, _, cx| this.import_local(cx))),
                    )),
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
                    .relative()
                    .child(
                        div()
                            .size_full()
                            .id("jdk-catalog-list")
                            .overflow_y_scrollbar()
                            .children(self.render_catalog_rows(cx)),
                    )
                    // 已有旧数据时不清空列表，只在顶部扫一条细进度条。
                    .when(self.catalog_loading && !self.releases.is_empty(), |this| {
                        this.child(TopProgress)
                    }),
            )
            .into_any_element()
    }

    fn render_catalog_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.catalog_loading && self.releases.is_empty() {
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
                            .font_features(tabular_nums())
                            .child(size),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .font_features(tabular_nums())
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
                    .child(div().w(px(140.)).child("操作")),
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
                        StatusBadge::new(install.vendor.clone(), cx.theme().accent)
                    } else {
                        StatusBadge::new(install.vendor.clone(), cx.theme().muted_foreground)
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child(install.java_home.clone()),
                    )
                    .child({
                        let weak_uninstall = cx.weak_entity();
                        h_flex()
                            .w(px(140.))
                            .items_center()
                            .gap(px(SPACE_1))
                            .when(install.is_default, |this| {
                                this.child(StatusBadge::new("默认", cx.theme().success))
                            })
                            .when(!install.is_default, |this| {
                                this.child(
                                    Button::new(("jdk-set-default", idx))
                                        .outline()
                                        .xsmall()
                                        .label("设为默认")
                                        .disabled(busy || install.is_default)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_default(&id_default, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new(("jdk-more", idx))
                                    .ghost()
                                    .xsmall()
                                    .label("⋯")
                                    .dropdown_menu(move |menu, _window, _cx| {
                                        let weak_uninstall = weak_uninstall.clone();
                                        let id_uninstall = id_uninstall.clone();
                                        menu.min_w(px(120.)).item(
                                            PopupMenuItem::new("卸载")
                                                .danger()
                                                .disabled(busy)
                                                .on_click(move |_event, _window, cx| {
                                                    if let Some(panel) = weak_uninstall.upgrade() {
                                                        let _ = panel.update(cx, |panel, cx| {
                                                            panel.uninstall(&id_uninstall, cx);
                                                        });
                                                    }
                                                }),
                                        )
                                    }),
                            )
                    })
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
