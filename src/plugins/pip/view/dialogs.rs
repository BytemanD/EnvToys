//! Pip 视图弹窗：包详情、缓存、环境信息与 uv 源配置。
//!
//! 方法挂在 [`super::PipPanel`] 上；表单状态与异步任务仍由面板持有。

use super::*;
use super::form::{config_field, mirror_preset_field};

impl PipPanel {
    /// 打开包详情对话框：后台执行 `uv pip show`，面板内展示加载态 / 元数据 / 错误。
    pub(super) fn open_detail_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        env: PythonEnvironment,
        row: PackageRow,
    ) {
        let service = self.package_service.clone();
        let detail = cx.new(|cx| {
            PackageDetailPanel::new(cx, env.python_path, env.manager, row.name.clone(), service)
        });
        let title = format!("包详情 · {}", row.name);
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let detail = detail.clone();
            let title = title.clone();
            dialog
                .title(title)
                .width(px(560.))
                .content(move |body, _window, _cx| body.child(detail.clone().into_any_element()))
        });
    }

    /// 打开 uv 缓存对话框：展示目录 / 大小，提供清空与清理过期两个操作。
    pub(super) fn open_cache_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cache_dir = String::new();
        self.cache_size = String::new();
        self.cache_busy = true;
        self.cache_message = None;
        self.refresh_cache_info(cx);

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let weak_c = weak.clone();
            let weak_f = weak.clone();

            dialog
                .title("uv 缓存")
                .width(px(460.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let dir = snapshot
                        .as_ref()
                        .map(|s| s.cache_dir.clone())
                        .unwrap_or_default();
                    let size = snapshot
                        .as_ref()
                        .map(|s| s.cache_size.clone())
                        .unwrap_or_default();
                    let busy = snapshot.as_ref().map(|s| s.cache_busy).unwrap_or(false);
                    let message = snapshot.as_ref().and_then(|s| s.cache_message.clone());

                    let mut content = body.gap_3();
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(64.))
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("目录"),
                            )
                            .child(div().flex_1().text_xs().child(dir_or_placeholder(&dir))),
                    );
                    content = content.child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(64.))
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("大小"),
                            )
                            .child(div().flex_1().text_xs().child(dir_or_placeholder(&size))),
                    );

                    if busy && dir.is_empty() && size.is_empty() {
                        content = content.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("正在读取缓存信息…"),
                                ),
                        );
                    }

                    if let Some((text, tone)) = message {
                        let color = match tone {
                            StatusTone::Error => cx.theme().danger,
                            StatusTone::Success => cx.theme().success,
                            StatusTone::Working => cx.theme().accent,
                            StatusTone::Info => cx.theme().muted_foreground,
                        };
                        content = content.child(div().text_xs().text_color(color).child(text));
                    }
                    content
                })
                .footer({
                    let snapshot = weak_f.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot.as_ref().map(|s| s.cache_busy).unwrap_or(false);
                    let prune_weak = weak_f.clone();
                    let clean_weak = weak_f.clone();
                    DialogFooter::new()
                        // .child(DialogClose::new().trigger(|b| b.outline().label("关闭")))
                        .child(
                            Button::new("cache-prune")
                                .primary()
                                .label("清理过期")
                                .disabled(busy)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(this) = prune_weak.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.run_cache_action(CacheAction::Prune, cx);
                                        });
                                    }
                                }),
                        )
                        .child(
                            Button::new("cache-clean")
                                .danger()
                                .label("清理全部")
                                .disabled(busy)
                                .on_click(move |_event, _window, cx| {
                                    if let Some(this) = clean_weak.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.run_cache_action(CacheAction::Clean, cx);
                                        });
                                    }
                                }),
                        )
                })
        });
    }

    /// 打开环境信息对话框：后台自省解释器与 uv 版本，结构化展示。
    pub(super) fn open_env_info_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = self.current_env().cloned() else {
            self.set_status("请先选择环境", StatusTone::Info);
            cx.notify();
            return;
        };
        self.info_busy = true;
        self.info = None;
        self.info_uv = String::new();
        self.info_error = None;

        let service = self.package_service.clone();
        let env_path = env.python_path.clone();
        cx.spawn(async move |this, cx| {
            let inspect = service.inspect(&env_path);
            let uv = service.uv_version();
            let _ = this.update(cx, |this, cx| {
                let mut errors: Vec<String> = Vec::new();
                match inspect {
                    Ok(inspect) => this.info = Some(inspect),
                    Err(err) => errors.push(err),
                }
                this.info_uv = non_blank(&uv.stdout)
                    .or_else(|| non_blank(&uv.stderr))
                    .unwrap_or_default()
                    .to_string();
                if !uv.success() && this.info_uv.is_empty() {
                    errors.push("uv 版本不可用".to_string());
                }
                this.info_error = if errors.is_empty() {
                    None
                } else {
                    Some(errors.join("；"))
                };
                this.info_busy = false;
                cx.notify();
            });
        })
        .detach();

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let weak_c = weak.clone();
            dialog
                .title("环境信息")
                .width(px(660.))
                .content(move |body, _window, cx| {
                    let snapshot = weak_c.upgrade().map(|entity| entity.read(cx));
                    let busy = snapshot.as_ref().map(|s| s.info_busy).unwrap_or(true);
                    let info = snapshot.as_ref().and_then(|s| s.info.clone());
                    let uv = snapshot
                        .as_ref()
                        .map(|s| s.info_uv.clone())
                        .unwrap_or_default();
                    let error = snapshot.as_ref().and_then(|s| s.info_error.clone());
                    let env_name = snapshot
                        .as_ref()
                        .and_then(|s| s.current_env().map(|e| e.name.clone()))
                        .unwrap_or_default();

                    let mut content = body.gap_3();
                    if busy && info.is_none() {
                        content = content.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(Spinner::new().xsmall())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("正在读取环境信息…"),
                                ),
                        );
                    }
                    if let Some(err) = error {
                        content =
                            content.child(div().text_xs().text_color(cx.theme().danger).child(err));
                    }
                    if let Some(info) = info {
                        content = content.child(Self::render_info_fields(&info, &env_name, &uv));
                    }
                    content
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("关闭"))),
                )
        });
    }

    /// 环境信息键值行：字段与来源见调研结论；拿不到的值显示占位，不编造。
    fn render_info_fields(info: &EnvInspect, env_name: &str, uv: &str) -> AnyElement {
        // let index = UvConfigService::load()
        //     .map(|cfg| cfg.default_index)
        //     .unwrap_or_default();
        let is_venv = info.is_virtual_env();
        let arch_bits = format!("{} · {} 位", info.architecture, info.pointer_bits);
        let rows = vec![
            DescriptionItem::new("名  称").value(env_name.to_string()),
            DescriptionItem::new("解释器").value(info.executable.clone()),
            DescriptionItem::new("实  现").value(display_impl(&info.implementation)),
            DescriptionItem::new("版  本").value(info.python_version.clone()),
            DescriptionItem::new("架构/位数").value(arch_bits),
            DescriptionItem::new("目  录").value(if is_venv {
                info.prefix.clone()
            } else {
                "—（系统环境）".into()
            }),
            DescriptionItem::new("是否系统环境").value(if is_venv { "否" } else { "是" }),
            DescriptionItem::new("uv 版本").value(if uv.trim().is_empty() {
                "不可用".into()
            } else {
                uv.to_string()
            }),
            // DescriptionItem::new("当前主镜像 index-url").value(
            //     if index.trim().is_empty() { "未配置".into() } else { index }
            // ),
        ];
        DescriptionList::horizontal()
            // .bordered(false)
            .columns(1)
            .children(rows)
            .into_any_element()
    }

    /// 后台读取缓存目录与大小，回写对话框状态。
    fn refresh_cache_info(&mut self, cx: &mut Context<Self>) {
        self.cache_busy = true;
        self.cache_message = None;
        cx.notify();

        let service = UvCacheService::default();
        cx.spawn(async move |this, cx| {
            let dir = service.dir();
            let size = service.size();
            let _ = this.update(cx, |this, cx| {
                let mut errors: Vec<String> = Vec::new();
                match dir {
                    Ok(d) => this.cache_dir = d,
                    Err(e) => {
                        this.cache_dir = String::new();
                        errors.push(e);
                    }
                }
                match size {
                    Ok(s) => this.cache_size = s,
                    Err(e) => {
                        this.cache_size = String::new();
                        errors.push(e);
                    }
                }
                this.cache_message = if errors.is_empty() {
                    None
                } else {
                    Some((errors.join("；"), StatusTone::Error))
                };
                this.cache_busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 后台执行缓存清理（clean / prune），成功后回读大小，失败如实透出错误。
    fn run_cache_action(&mut self, action: CacheAction, cx: &mut Context<Self>) {
        if self.cache_busy {
            return;
        }
        self.cache_busy = true;
        let pending = match action {
            CacheAction::Clean => "正在清空全部缓存…",
            CacheAction::Prune => "正在清理过期缓存…",
        };
        self.cache_message = Some((pending.into(), StatusTone::Working));
        cx.notify();

        let service = UvCacheService::default();
        cx.spawn(async move |this, cx| {
            let res = match action {
                CacheAction::Clean => service.clean(),
                CacheAction::Prune => service.prune(),
            };
            let outcome = if res.success() {
                Ok(match action {
                    CacheAction::Clean => "已清空全部缓存",
                    CacheAction::Prune => "已清理过期缓存条目",
                })
            } else {
                Err(first_line(&res.summary()))
            };
            let size = service.size();
            let _ = this.update(cx, |this, cx| {
                if let Ok(s) = size {
                    this.cache_size = s;
                }
                this.cache_message = Some(match outcome {
                    Ok(msg) => (msg.into(), StatusTone::Success),
                    Err(err) => (err, StatusTone::Error),
                });
                this.cache_busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开 uv 源配置对话框：读写用户级 uv.toml，界面不暴露源文件。
    pub(super) fn open_config_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = UvConfigService::load().unwrap_or_default();
        let config_path =
            UvConfigService::config_path().unwrap_or_else(|_| PathBuf::from("uv.toml"));
        let extra_initial = config.extra_indexes.first().cloned().unwrap_or_default();

        let index_url =
            cx.new(|cx| InputState::new(window, cx).default_value(config.default_index));
        let extra_url = cx.new(|cx| InputState::new(window, cx).default_value(extra_initial));

        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let index_c = index_url.clone();
            let extra_c = extra_url.clone();
            let path_c = config_path.clone();
            let weak_c = weak.clone();
            let index_f = index_c.clone();
            let extra_f = extra_c.clone();

            dialog
                .title("uv 源配置")
                .width(px(560.))
                .content(move |body, _window, _cx| {
                    body.gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(_cx.theme().muted_foreground)
                                .child(format!(
                                    "配置文件：{}\n用户级配置，对 uv / uv pip 命令生效",
                                    path_c.display()
                                )),
                        )
                        .child(config_field("主源（默认索引）".into(), &index_c))
                        .child(mirror_preset_field(&index_c))
                        .child(config_field("附加源（可选）".into(), &extra_c))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().label("取消")))
                        .child(DialogAction::new().child(
                            Button::new("config-save").primary().label("保存").on_click(
                                move |_event, window, cx| {
                                    let read = |state: &Entity<InputState>| {
                                        state.read(cx).value().trim().to_string()
                                    };
                                    let main = read(&index_f);
                                    let extra = read(&extra_f);
                                    let extra_indexes = if extra.is_empty() {
                                        Vec::new()
                                    } else {
                                        vec![extra]
                                    };
                                    let config = UvIndexConfig {
                                        default_index: main,
                                        extra_indexes,
                                    };
                                    if let Some(this) = weak_c.upgrade() {
                                        this.update(cx, |this, cx| {
                                            this.apply_uv_config(config, cx)
                                        });
                                    }
                                    window.close_dialog(cx);
                                },
                            ),
                        )),
                )
        });
    }
}
