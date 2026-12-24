//! MySQL 视图渲染：页头、命令栏、在线版本目录、实例表与状态栏。

use super::*;

impl Render for MysqlPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("mysql-panel")
            .size_full()
            .flex_col()
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_3))
                    .child(self.render_header(cx))
                    .child(self.render_command_bar(cx))
                    .child(self.render_config_group(cx))
                    .child(self.render_catalog(cx))
                    .child(self.render_instance_pane(cx)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl MysqlPanel {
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
                            .child("MySQL 服务"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(cx.theme().muted_foreground)
                            .child("离线 / 在线部署 · WinSW 服务管理 · 多版本共存"),
                    ),
            )
            .child(
                Button::new("refresh-mysql")
                    .ghost()
                    .icon(icons::icon_refresh())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// 命令栏：选择离线包 + 部署。
    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked_label = self
            .picked_zip
            .as_ref()
            .and_then(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "选择 mysql zip 离线包".to_string());

        h_flex()
            .gap(px(SPACE_2))
            .items_center()
            .child(
                Button::new("pick-zip")
                    .outline()
                    .icon(icons::icon_folder())
                    .label(picked_label)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_zip(cx))),
            )
            .child(
                Button::new("deploy-mysql")
                    .primary()
                    .label("部署")
                    .disabled(self.pending.is_some() || self.picked_zip.is_none())
                    .when(self.pending.as_deref() == Some("__deploy__"), |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.deploy(cx))),
            )
            .into_any_element()
    }

    /// 部署配置区块：端口（多版本共存须互不相同）与初始化说明。
    fn render_config_group(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_shrink_0()
            .gap(px(SPACE_1))
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .items_center()
                    .child(
                        div()
                            .w(px(110.))
                            .text_size(px(TEXT_SM))
                            .child("部署端口"),
                    )
                    .child(div().w(px(120.)).child(Input::new(&self.port_input)))
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child("多版本共存须分配不同端口"),
                    ),
            )
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(cx.theme().muted_foreground)
                    .child("首次部署自动初始化 data 目录（root 初始空密码），并写入 WinSW 服务"),
            )
            .into_any_element()
    }

    /// 在线版本目录：系列筛选 + 版本号过滤 + 一键下载并部署。
    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        let families = [
            VersionFamily::V80,
            VersionFamily::V84,
            VersionFamily::V9x,
            VersionFamily::All,
        ];
        let chips: Vec<AnyElement> = families
            .into_iter()
            .map(|family| {
                let active = family == self.catalog_family;
                Button::new(format!("mysql-family-{:?}", family))
                    .ghost()
                    .xsmall()
                    .label(family.label())
                    .when(active, |b| b.primary())
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_family(family, cx)))
                    .into_any_element()
            })
            .collect();

        let query = self.version_query.read(cx).value().trim().to_string();
        let visible = feed::filter_versions(&self.versions, self.catalog_family, &query);

        SectionCard::new("mysql-catalog")
            .h(px(220.))
            .title(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(div().child("在线版本"))
                    .child(h_flex().gap(px(SPACE_1)).children(chips)),
            )
            .trailing(
                Button::new("mysql-refresh-catalog")
                    .ghost()
                    .small()
                    .icon(icons::icon_refresh())
                    .label("刷新目录")
                    .disabled(busy || self.catalog_loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
            )
            .child(
                h_flex()
                    .gap(px(SPACE_2))
                    .items_center()
                    .child(div().w(px(220.)).child(Input::new(&self.version_query)))
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "匹配 {} 个版本 · Windows x64 zip · 在线下载带 SHA-256 校验（可用时）",
                                visible.len()
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .size_full()
                            .id("mysql-catalog-list")
                            .overflow_y_scrollbar()
                            .children(self.render_catalog_rows(cx, &visible)),
                    )
                    // 已有旧数据时不清空列表，只在顶部扫一条细进度条。
                    .when(self.catalog_loading && !self.versions.is_empty(), |this| {
                        this.child(TopProgress)
                    }),
            )
            .into_any_element()
    }

    fn render_catalog_rows(&self, cx: &mut Context<Self>, visible: &[String]) -> Vec<AnyElement> {
        if self.catalog_loading && self.versions.is_empty() {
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
                .child(format!("{err}（仍可选择本地 zip 部署）"))
                .into_any_element()];
        }
        if visible.is_empty() {
            return vec![EmptyState::new("没有匹配的 MySQL 版本")
                .description("调整筛选条件或版本号关键字后重试")
                .compact()
                .into_any_element()];
        }

        let busy = self.pending.is_some();
        visible
            .iter()
            .enumerate()
            .map(|(idx, version)| {
                let deploying = self.pending.as_deref() == Some(format!("online:{version}").as_str());
                let checksum = self.checksums.contains_key(&feed::archive_name(version));
                let version_for_click = version.clone();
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
                            .w(px(140.))
                            .text_size(px(TEXT_SM))
                            .font_medium()
                            .child(version.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(TEXT_XS))
                            .text_color(cx.theme().muted_foreground)
                            .child(feed::archive_name(version)),
                    )
                    .when(checksum, |this| {
                        this.child(
                            Tag::custom(
                                cx.theme().success.opacity(0.12),
                                cx.theme().success,
                                cx.theme().success,
                            )
                            .child("SHA-256"),
                        )
                    })
                    .child(
                        div().w(px(112.)).child(
                            Button::new(("mysql-online-deploy", idx))
                                .outline()
                                .xsmall()
                                .label(if deploying { "下载中" } else { "下载并部署" })
                                .disabled(busy)
                                .when(deploying, |b| b.child(Spinner::new().xsmall()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_online_deploy_dialog(
                                        version_for_click.clone(),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// 实例列表：版本、服务 id、端口、状态、目录与生命周期操作（DataTable）。
    fn render_instance_pane(&self, _cx: &mut Context<Self>) -> AnyElement {
        // 首次加载尚无数据时用骨架屏；已有数据时保留旧行，只在顶部扫一条细进度条。
        if self.busy && self.instances.is_empty() {
            return v_flex()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_3))
                .child(ListSkeleton::new(5))
                .into_any_element();
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .gap_0()
            .child(DataTable::new(&self.table_state).stripe(true).bordered(true))
            .when(self.instances.is_empty(), |this| {
                this.child(
                    EmptyState::new("尚未部署 MySQL 实例")
                        .description("选择本地 zip 后点击「部署」，或从上方在线版本目录下载并部署")
                        .compact(),
                )
            })
            .when(self.busy, |this| this.child(TopProgress))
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
                            .when(
                                self.busy || self.pending.is_some() || self.row_action.is_some(),
                                |this| this.child(Spinner::new().xsmall()),
                            )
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
                            .child(div().child(format!("实例 {}", self.instances.len()))),
                    ),
            )
            .into_any_element()
    }
}
