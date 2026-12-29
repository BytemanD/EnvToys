//! Agent Skill 详情弹窗与卸载确认弹窗。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme as _, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Window, div, px};

use crate::components::design::{RADIUS_SM, SPACE_3};
use crate::components::typography::{caption, muted};
use crate::plugins::agent_skill::models::InstalledSkill;
use crate::plugins::agent_skill::table::source_label;
use crate::plugins::agent_skill::view::AgentSkillPanel;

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

fn field(label: &'static str, value: impl Into<String>) -> Option<DetailLine> {
    let value = value.into();
    (!value.trim().is_empty()).then_some(DetailLine::Field(label, value))
}

fn build_lines(skill: &InstalledSkill) -> Vec<DetailLine> {
    let mut lines: Vec<DetailLine> = Vec::new();
    lines.extend(field("名称", skill.name.clone()));
    lines.extend(field("目录名", skill.folder.clone()));
    lines.extend(field("来源", source_label(skill)));
    if let Some(at) = &skill.installed_at {
        lines.extend(field("安装时间", at.clone()));
    }
    lines.extend(field("描述", skill.description.clone()));
    lines.extend(field("本地目录", skill.path.display().to_string()));
    lines.push(DetailLine::Separator);
    lines.extend(field(
        "安全说明",
        "仅从 GitHub 仓库拉取文件内容，不执行任何脚本或包管理器命令。",
    ));
    lines
}

impl AgentSkillPanel {
    pub(crate) fn open_detail(
        &mut self,
        skill: InstalledSkill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = build_lines(&skill);
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let lines = lines.clone();
            dialog
                .title("Skill 详情")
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
                                Button::new("skill-detail-close")
                                    .outline()
                                    .small()
                                    .label("关闭")
                                    .on_click(|_event, window, cx| window.close_dialog(cx)),
                            ),
                        )
                })
        });
    }

    pub(crate) fn open_uninstall_dialog(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let installed = self
            .installed
            .iter()
            .find(|item| item.folder.eq_ignore_ascii_case(folder));
        let Some(installed) = installed else {
            self.set_status(
                format!("本地未找到 {folder}"),
                crate::components::design::StatusTone::Info,
            );
            cx.notify();
            return;
        };
        let display = installed.name.clone();
        let folder = installed.folder.clone();
        let path_text = format!("目录：{}", installed.path.display());

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_confirm = weak.clone();
            let folder_confirm = folder.clone();
            let folder_content = folder.clone();
            let display_content = display.clone();
            let path_content = path_text.clone();
            dialog
                .title("确认卸载 Skill")
                .width(px(460.))
                .content(move |content, _window, cx| {
                    content
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .px(px(SPACE_3))
                                .py(px(8.))
                                .rounded(px(RADIUS_SM))
                                .bg(cx.theme().danger.opacity(0.10))
                                .border_1()
                                .border_color(cx.theme().danger.opacity(0.25))
                                .child(
                                    muted(format!(
                                        "将删除 {display_content}（{folder_content}）的本地目录与锁文件记录，此操作不可恢复。"
                                    ))
                                    .color(cx.theme().danger),
                                ),
                        )
                        .child(muted(path_content.clone()))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().small().label("取消")))
                        .child(
                            DialogAction::new().child(
                                Button::new("skill-uninstall-confirm")
                                    .danger()
                                    .small()
                                    .label("卸载")
                                    .on_click(move |_event, window, cx| {
                                        if let Some(panel) = weak_confirm.upgrade() {
                                            let folder = folder_confirm.clone();
                                            let _ = panel.update(cx, |panel, cx| {
                                                panel.uninstall_confirm(&folder, window, cx);
                                            });
                                        }
                                        window.close_dialog(cx);
                                    }),
                            ),
                        ),
                )
        });
    }
}
