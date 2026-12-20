//! 包详情对话框实体：后台执行 `uv pip show`，按加载 / 成功 / 失败三态渲染。
//!
//! 命令在后台执行器里跑，UI 线程不阻塞；实体自身 `notify` 触发对话框内容重绘。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use crate::plugins::pip::models::PackageDetails;
use crate::plugins::pip::package_service::PipPackageService;

/// 详情面板的加载状态。
enum DetailState {
    Loading,
    Ready(PackageDetails),
    Failed(String),
}

/// 对话框内渲染的包详情面板。
pub struct PackageDetailPanel {
    state: DetailState,
}

impl PackageDetailPanel {
    pub fn new(
        cx: &mut Context<Self>,
        env_path: String,
        manager: String,
        name: String,
        service: PipPackageService,
    ) -> Self {
        let this = Self {
            state: DetailState::Loading,
        };

        cx.spawn(async move |this, cx| {
            let output = cx
                .background_executor()
                .spawn(async move { service.show_details(&env_path, &name, &manager) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.state = match output {
                    Ok(details) => DetailState::Ready(details),
                    Err(err) => DetailState::Failed(err),
                };
                cx.notify();
            });
        })
        .detach();

        this
    }
}

impl Render for PackageDetailPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body: AnyElement = match &self.state {
            DetailState::Loading => h_flex()
                .gap_2()
                .items_center()
                .child(Spinner::new().xsmall())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("正在读取包详情…"),
                )
                .into_any_element(),
            DetailState::Failed(err) => div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(err.clone())
                .into_any_element(),
            DetailState::Ready(details) => self.render_fields(details, cx),
        };

        v_flex().w_full().gap_2().child(body)
    }
}

impl PackageDetailPanel {
    fn render_fields(&self, details: &PackageDetails, cx: &mut Context<Self>) -> AnyElement {
        let fields: [(&str, &str); 8] = [
            ("名称", details.name.as_str()),
            ("版本", details.version.as_str()),
            ("摘要", details.summary.as_str()),
            ("主页", details.home_page.as_str()),
            ("作者", details.author.as_str()),
            ("位置", details.location.as_str()),
            ("依赖", details.requires.as_str()),
            ("被依赖", details.required_by.as_str()),
        ];

        let rows: Vec<AnyElement> = fields
            .iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .map(|(label, value)| {
                let label = (*label).to_string();
                let value = (*value).to_string();
                // 标签独占一行，值在下一行占满可用宽度并按边界折行，避免长路径 / 依赖列表横向溢出。
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .child(value),
                    )
                    .into_any_element()
            })
            .collect();

        if rows.is_empty() {
            return div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("未读取到可用的包元数据")
                .into_any_element();
        }

        v_flex()
            .gap_3()
            .max_h(px(360.))
            .overflow_y_scrollbar()
            .children(rows)
            .into_any_element()
    }
}
