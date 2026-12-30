//! 「部署 Redis 实例」弹窗：先选来源（社区 zip / Memurai MSI），再选版本与端口，
//! 并支持在线下载或选择本地离线包。弹窗自成实体，切换来源时同步刷新版本与说明。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Window, div, px};

use crate::components::design::{RADIUS_SM, SPACE_2, SPACE_3};
use crate::components::typography::{caption, label, muted};
use crate::core::task_center::TaskCenter;
use crate::plugins::redis::config_service::RedisConfig;
use crate::plugins::redis::feed;
use crate::plugins::redis::models::{RedisInstance, RedisSource};
use crate::plugins::redis::view::{RedisPanel, deploy_task_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeployMode {
    Online,
    Local,
}

pub(crate) struct RedisDeployDialog {
    panel: gpui_kit::WeakEntity<RedisPanel>,
    tasks: Entity<TaskCenter>,
    instances: Vec<RedisInstance>,
    source: RedisSource,
    version: String,
    mode: DeployMode,
    port_input: Entity<InputState>,
    local_archive: Option<PathBuf>,
    error: Option<String>,
}

impl RedisDeployDialog {
    pub fn new(
        panel: gpui_kit::WeakEntity<RedisPanel>,
        tasks: Entity<TaskCenter>,
        cfg: RedisConfig,
        instances: Vec<RedisInstance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = cfg.default_source;
        let version = feed::versions_for(source).first().copied().unwrap_or_default().to_string();
        let port = suggest_port(&cfg, &instances);
        let port_input =
            cx.new(|cx| InputState::new(window, cx).default_value(port.to_string()));
        Self {
            panel,
            tasks,
            instances,
            source,
            version,
            mode: DeployMode::Online,
            port_input,
            local_archive: None,
            error: None,
        }
    }

    fn select_source(&mut self, source: RedisSource, cx: &mut Context<Self>) {
        if self.source == source {
            return;
        }
        self.source = source;
        self.version = feed::versions_for(source).first().copied().unwrap_or_default().to_string();
        self.local_archive = None;
        self.error = None;
        cx.notify();
    }

    fn select_mode(&mut self, mode: DeployMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.error = None;
        cx.notify();
    }

    fn pick_local(&mut self, cx: &mut Context<Self>) {
        let source = self.source;
        cx.spawn(async move |this, cx| {
            let mut dialog = rfd::FileDialog::new();
            dialog = match source {
                RedisSource::Community => dialog.add_filter("Redis 社区 zip", &["zip"]),
                RedisSource::Memurai => dialog.add_filter("Memurai MSI", &["msi"]),
            };
            let picked = dialog.pick_file();
            let _ = this.update(cx, |this, cx| match picked {
                Some(path) => {
                    this.local_archive = Some(path);
                    this.error = None;
                    cx.notify();
                }
                None => cx.notify(),
            });
        })
        .detach();
    }

    /// 校验输入并提交部署；返回 `true` 表示可以关闭弹窗。
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.error = None;
        let text = self.port_input.read(cx).value().trim().to_string();
        let port: u16 = match text.parse() {
            Ok(port) if port > 0 => port,
            _ => {
                self.error = Some("请输入 1~65535 之间的端口号".to_string());
                cx.notify();
                return false;
            }
        };
        if let Some(conflict) = self.instances.iter().find(|i| i.port == port) {
            self.error = Some(format!(
                "端口 {port} 已被 {} 占用，请换一个端口",
                conflict.service_id
            ));
            cx.notify();
            return false;
        }
        let archive = match self.mode {
            DeployMode::Online => None,
            DeployMode::Local => match self.local_archive.clone() {
                Some(path) => Some(path),
                None => {
                    self.error = Some("请先选择本地离线包".to_string());
                    cx.notify();
                    return false;
                }
            },
        };
        let source = self.source;
        let version = if archive.is_some() {
            self.local_archive
                .as_ref()
                .and_then(|path| path.file_name().and_then(|n| n.to_str()))
                .and_then(|name| feed::parse_version(name, source))
                .unwrap_or_else(|| self.version.clone())
        } else {
            self.version.clone()
        };
        let key = deploy_task_key(source, &version);
        if self.tasks.read(cx).has_active(&key)
            || self
                .instances
                .iter()
                .any(|i| i.source == source && i.version == version)
        {
            self.error = Some("该来源版本已部署或正在部署中，请勿重复操作".to_string());
            cx.notify();
            return false;
        }
        if let Some(panel) = self.panel.upgrade() {
            panel.update(cx, |panel, cx| {
                panel.deploy(source, version, archive, port, window, cx);
            });
        }
        true
    }
}

fn suggest_port(cfg: &RedisConfig, instances: &[RedisInstance]) -> u16 {
    let used: Vec<u16> = instances.iter().map(|i| i.port).collect();
    for port in cfg.default_port..=u16::MAX {
        if !used.contains(&port) {
            return port;
        }
    }
    cfg.default_port
}

impl Render for RedisDeployDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.source;
        let version = self.version.clone();
        let mode = self.mode;
        let archive_label = feed::archive_name(source, &version);
        let notice = source.notice();
        let error = self.error.clone();
        let local_name = self
            .local_archive
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .unwrap_or("未选择")
            .to_string();
        let weak_source = cx.weak_entity();
        let weak_mode = cx.weak_entity();

        v_flex()
            .gap(px(SPACE_3))
            .child(
                v_flex()
                    .gap(px(SPACE_2))
                    .child(label("安装来源"))
                    .child(
                        ToggleGroup::new("redis-source-group")
                            .segmented()
                            .single()
                            .outline()
                            .small()
                            .on_click(move |states, _, cx| {
                                if let Some(ix) = states.iter().position(|&checked| checked) {
                                    let next = if ix == 0 {
                                        RedisSource::Community
                                    } else {
                                        RedisSource::Memurai
                                    };
                                    if let Some(view) = weak_source.upgrade() {
                                        let _ = view.update(cx, |view, cx| {
                                            view.select_source(next, cx);
                                        });
                                    }
                                }
                            })
                            .child(
                                Toggle::new("redis-source-community")
                                    .label("社区 zip（tporadowski/redis）")
                                    .checked(source == RedisSource::Community),
                            )
                            .child(
                                Toggle::new("redis-source-memurai")
                                    .label("Memurai Developer MSI")
                                    .checked(source == RedisSource::Memurai),
                            ),
                    )
                    .child(
                        div()
                            .px(px(SPACE_3))
                            .py(px(SPACE_2))
                            .rounded(px(RADIUS_SM))
                            .bg(cx.theme().warning.opacity(0.10))
                            .border_1()
                            .border_color(cx.theme().warning.opacity(0.25))
                            .child(muted(notice).color(cx.theme().warning)),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(label("版本").w(px(72.)))
                    .child(caption(format!("{version}（{archive_label}）"))),
            )
            .child(
                v_flex()
                    .gap(px(SPACE_2))
                    .child(label("获取方式"))
                    .child(
                        ToggleGroup::new("redis-mode-group")
                            .segmented()
                            .single()
                            .outline()
                            .small()
                            .on_click(move |states, _, cx| {
                                if let Some(ix) = states.iter().position(|&checked| checked) {
                                    let next = if ix == 0 {
                                        DeployMode::Online
                                    } else {
                                        DeployMode::Local
                                    };
                                    if let Some(view) = weak_mode.upgrade() {
                                        let _ = view.update(cx, |view, cx| {
                                            view.select_mode(next, cx);
                                        });
                                    }
                                }
                            })
                            .child(
                                Toggle::new("redis-mode-online")
                                    .label("在线下载")
                                    .checked(mode == DeployMode::Online),
                            )
                            .child(
                                Toggle::new("redis-mode-local")
                                    .label("本地离线包")
                                    .checked(mode == DeployMode::Local),
                            ),
                    )
                    .when(mode == DeployMode::Local, |this| {
                        this.child(
                            Button::new("redis-pick-local")
                                .outline()
                                .small()
                                .label(format!("选择本地包：{local_name}"))
                                .on_click(cx.listener(|this, _, _, cx| this.pick_local(cx))),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(label("监听端口").w(px(72.)))
                    .child(div().w(px(120.)).child(Input::new(&self.port_input)))
                    .child(caption("仅绑定 127.0.0.1；多个 Redis 实例须使用不同端口")),
            )
            .when_some(error, |this, err| {
                this.child(
                    div()
                        .px(px(SPACE_3))
                        .py(px(SPACE_2))
                        .rounded(px(RADIUS_SM))
                        .bg(cx.theme().danger.opacity(0.10))
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.25))
                        .child(muted(err).color(cx.theme().danger)),
                )
            })
            .child(muted(
                "部署仅解包并生成 WinSW 服务配置；Memurai 不注册 MSI 原生服务，不修改系统 PATH。",
            ))
    }
}

/// 提供给弹窗 footer 的工厂：组合确认与取消按钮，Enter 也可触发确认。
pub(crate) fn build_dialog(
    view: Entity<RedisDeployDialog>,
) -> impl Fn(gpui_kit::component::dialog::Dialog, &mut Window, &mut App) -> gpui_kit::component::dialog::Dialog
       + 'static {
    move |dialog, _window, _cx| {
        let view_ok = view.clone();
        let view_content = view.clone();
        let view_confirm = view.clone();
        dialog
            .title("部署 Redis 实例")
            .width(px(560.))
            .on_ok(move |_event, window, cx| {
                view_ok.update(cx, |view, cx| view.confirm(window, cx))
            })
            .content(move |body, _window, _cx| body.child(view_content.clone()))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|b| b.outline().small().label("取消")))
                    .child(DialogAction::new().child(
                        Button::new("redis-deploy-confirm")
                            .primary()
                            .small()
                            .label("部署")
                            .on_click(move |_event, window, cx| {
                                let ok = view_confirm.update(cx, |view, cx| view.confirm(window, cx));
                                if ok {
                                    window.close_dialog(cx);
                                }
                            }),
                    )),
            )
    }
}
