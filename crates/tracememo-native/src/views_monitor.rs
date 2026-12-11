use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Stroke,
    Ui, Vec2,
};
use tracememo_core::{
    ArchiveWarehouseStats, GroupAnalyticsSummary, GroupMemberEvent, GroupMemberProfile,
    MonitorConfig, SessionSummary,
};

use crate::icons::{draw_icon, Icon};
use crate::theme::{card_frame, pill_tag, primary_btn, search_input_bar, subtle_btn, Palette};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawerSubTab {
    AllMembers,
    ActiveRank,
    SilentList,
}

pub enum MonitorAction {
    None,
    SaveConfig,
    SyncNow,
    OpenDbFolder,
    ToggleHttpApi,
    ExportMembersCsv,
    ArchiveCurrentMembers,
    CloseMembersDrawer,
}

pub fn render_group_members_drawer(
    ui: &mut Ui,
    pal: &Palette,
    session_name: &str,
    members: &[GroupMemberProfile],
    analytics: &GroupAnalyticsSummary,
    sub_tab: &mut DrawerSubTab,
    member_search: &mut String,
    export_hint: Option<&str>,
) -> MonitorAction {
    let mut act = MonitorAction::None;
    let with_alias = members.iter().filter(|m| !m.wechat_id.is_empty()).count();

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new("群成员与活跃透视").size(15.5).color(pal.text_primary).strong());
            ui.label(
                RichText::new(format!(
                    "{} 人 · 微信号 {} · 潜水 {} 人",
                    members.len(),
                    with_alias,
                    analytics.silent_member_count
                ))
                .size(11.5)
                .color(pal.text_muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if subtle_btn(ui, pal, "收起").clicked() {
                act = MonitorAction::CloseMembersDrawer;
            }
        });
    });
    ui.add_space(8.0);

    Frame::NONE
        .fill(pal.bg_subtle)
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.columns(3, |cols| {
                for (i, (t, lbl)) in [
                    (DrawerSubTab::AllMembers, "全部名录"),
                    (DrawerSubTab::ActiveRank, "发言排行"),
                    (DrawerSubTab::SilentList, "0发言潜水"),
                ]
                .into_iter()
                .enumerate()
                {
                    let sel = *sub_tab == t;
                    let btn = egui::Button::new(
                        RichText::new(lbl)
                            .size(12.0)
                            .color(if sel { pal.text_primary } else { pal.text_muted })
                            .strong(),
                    )
                    .fill(if sel { pal.bg_nav_active } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7));
                    if cols[i].add_sized([cols[i].available_width(), 25.0], btn).clicked() {
                        *sub_tab = t;
                    }
                }
            });
        });
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if primary_btn(ui, pal, "导出名录 CSV").clicked() {
            act = MonitorAction::ExportMembersCsv;
        }
        if subtle_btn(ui, pal, "写入 SQLite").clicked() {
            act = MonitorAction::ArchiveCurrentMembers;
        }
    });
    if let Some(hint) = export_hint {
        ui.add_space(4.0);
        pill_tag(ui, hint, pal.accent_soft, pal.accent);
    }
    ui.add_space(8.0);

    if *sub_tab == DrawerSubTab::ActiveRank {
        render_active_rank_body(ui, pal, session_name, analytics);
        return act;
    }

    let _ = search_input_bar(ui, pal, member_search, "搜昵称、备注、微信号或 wxid", ui.available_width());
    ui.add_space(8.0);

    let list_src: &[GroupMemberProfile] = match sub_tab {
        DrawerSubTab::SilentList => &analytics.silent_members,
        _ => members,
    };
    let kw = member_search.trim().to_lowercase();
    let filtered_members: Vec<&GroupMemberProfile> = list_src
        .iter()
        .filter(|m| {
            kw.is_empty()
                || m.remark.to_lowercase().contains(&kw)
                || m.nickname.to_lowercase().contains(&kw)
                || m.wechat_id.to_lowercase().contains(&kw)
                || m.wxid.to_lowercase().contains(&kw)
        })
        .collect();

    ScrollArea::vertical()
        .id_salt(format!("gm_scroll_{session_name}_{sub_tab:?}"))
        .auto_shrink([false, false])
        .show_rows(ui, 64.0, filtered_members.len(), |ui, range| {
            for &m in &filtered_members[range] {
                let title = if !m.remark.is_empty() {
                    format!("{} ({})", m.remark, m.nickname)
                } else if !m.nickname.is_empty() {
                    m.nickname.clone()
                } else {
                    m.wxid.clone()
                };
                Frame::NONE
                    .fill(pal.bg_subtle)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(title).size(13.0).color(pal.text_primary).strong());
                            if m.is_owner {
                                pill_tag(ui, "群主", pal.ai_soft, pal.ai_indigo);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let copy_target = if !m.wechat_id.is_empty() { &m.wechat_id } else { &m.wxid };
                                if ui.small_button("复制").on_hover_text("复制微信号 / wxid").clicked() {
                                    ui.ctx().copy_text(copy_target.clone());
                                }
                            });
                        });
                        if !m.wechat_id.is_empty() {
                            ui.label(RichText::new(format!("微信号: {}", m.wechat_id)).size(12.0).color(pal.accent).strong());
                        }
                        ui.label(RichText::new(format!("wxid: {}", m.wxid)).size(11.0).color(pal.text_muted));
                    });
                ui.add_space(4.0);
            }
        });

    act
}

fn render_active_rank_body(ui: &mut Ui, pal: &Palette, session_name: &str, an: &GroupAnalyticsSummary) {
    ui.label(RichText::new("24 小时群活跃时段分布").size(12.0).color(pal.text_secondary).strong());
    ui.add_space(4.0);
    let max_h = (*an.hourly_counts.iter().max().unwrap_or(&1)).max(1) as f32;
    let (chart_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), egui::Sense::hover());
    ui.painter().rect_filled(chart_rect, CornerRadius::same(8), pal.bg_subtle);
    let bw = (chart_rect.width() - 16.0) / 24.0;
    for (hr, &cnt) in an.hourly_counts.iter().enumerate() {
        let h = ((cnt as f32 / max_h) * 38.0).max(if cnt > 0 { 3.0 } else { 1.0 });
        let x = chart_rect.left() + 8.0 + (hr as f32) * bw;
        let bar = Rect::from_min_max(
            egui::pos2(x + 1.0, chart_rect.bottom() - 6.0 - h),
            egui::pos2(x + bw - 1.5, chart_rect.bottom() - 6.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), pal.accent);
    }
    ui.add_space(8.0);

    let top_max = an.top_speakers.first().map(|s| s.msg_count.max(1)).unwrap_or(1) as f32;
    ScrollArea::vertical()
        .id_salt(format!("gm_rank_{session_name}"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (idx, sp) in an.top_speakers.iter().enumerate() {
                Frame::NONE
                    .fill(pal.bg_subtle)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("#{} {}", idx + 1, sp.display_name)).size(13.0).color(pal.text_primary).strong());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} 条 ({:.0}%)", sp.msg_count, sp.ratio * 100.0)).size(12.0).color(pal.accent).strong());
                            });
                        });
                        if !sp.wechat_id.is_empty() {
                            ui.label(RichText::new(format!("微信号: {}", sp.wechat_id)).size(11.0).color(pal.text_muted));
                        }
                        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), egui::Sense::hover());
                        ui.painter().rect_filled(r, CornerRadius::same(3), pal.bg_card);
                        let fw = r.width() * (sp.msg_count as f32 / top_max);
                        ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(fw, 6.0)), CornerRadius::same(3), pal.accent);
                    });
                ui.add_space(5.0);
            }
        });
}

pub fn render_monitor_warehouse_view(
    ui: &mut Ui,
    pal: &Palette,
    sessions: &[SessionSummary],
    cfg: &mut MonitorConfig,
    stats: &ArchiveWarehouseStats,
    member_events: &[GroupMemberEvent],
    http_api_running: bool,
    http_api_addr: &str,
    syncing: bool,
    session_search: &mut String,
) -> MonitorAction {
    let mut act = MonitorAction::None;

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let db_mb = stats.db_size_bytes as f64 / 1048576.0;
        ui.columns(4, |cols| {
            stat_card(&mut cols[0], pal, "指定监控会话", &format!("{} 个", cfg.watched_sessions.len()), &format!("累计捕获退群 {} 人次", stats.total_exit_events));
            stat_card(&mut cols[1], pal, "已入库有效消息", &format!("{} 条", stats.total_messages), &format!("上次过滤丢弃 {} 条噪音", stats.last_skipped_messages));
            stat_card(&mut cols[2], pal, "已入库群友档案", &format!("{} 人", stats.total_members), &format!("含微信号(alias) {} 人", stats.total_with_wechat_id));
            stat_card(&mut cols[3], pal, "标准 SQLite 仓库", &format!("{db_mb:.2} MB"), if stats.last_sync_time.is_empty() { "可直接用 Navicat/Python 打开" } else { &stats.last_sync_time });
        });

        ui.add_space(14.0);
        ui.columns(2, |cols| {
            // 左栏：放弃监控消息过滤规则 + 入库控制
            card_frame(pal).show(&mut cols[0], |ui| {
                ui.horizontal(|ui| {
                    draw_icon(ui, Icon::Lock, 18.0, pal.accent);
                    ui.label(RichText::new("消息过滤规则（命中即放弃监控不入库）").size(16.0).color(pal.text_primary).strong());
                });
                ui.add_space(10.0);

                let mut changed = false;
                changed |= ui.checkbox(&mut cfg.auto_sync_enabled, "开启后台自动增量入库（每 10 秒同步一次监控群聊）").changed();
                ui.add_space(6.0);
                changed |= ui.checkbox(&mut cfg.filters.ignore_system_recall, "放弃监控：系统提示、拍一拍与进退群通知").changed();
                changed |= ui.checkbox(&mut cfg.filters.ignore_images_stickers, "放弃监控：纯图片与动画表情包").changed();
                changed |= ui.checkbox(&mut cfg.filters.ignore_links_cards, "放弃监控：外部链接、小程序与分享卡片").changed();
                changed |= ui.checkbox(&mut cfg.filters.ignore_voice_video, "放弃监控：语音条与视频文件").changed();

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("最短文本字数门槛:").size(12.5).color(pal.text_secondary));
                    changed |= ui.add(egui::Slider::new(&mut cfg.filters.min_text_chars, 0..=20).suffix(" 字")).changed();
                });

                ui.add_space(8.0);
                ui.label(RichText::new("放弃监控关键词黑名单（逗号或换行分隔，如：广告, 砍一刀, 免单）").size(12.0).color(pal.text_secondary));
                Frame::NONE.fill(pal.bg_subtle).stroke(Stroke::new(1.0_f32, pal.hairline)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    changed |= ui.add(egui::TextEdit::multiline(&mut cfg.filters.blocked_keywords_raw).desired_rows(2).frame(false).desired_width(f32::INFINITY)).changed();
                });

                ui.add_space(8.0);
                ui.label(RichText::new("放弃监控发送人黑名单（填机器人昵称或 wxid，逗号分隔）").size(12.0).color(pal.text_secondary));
                Frame::NONE.fill(pal.bg_subtle).stroke(Stroke::new(1.0_f32, pal.hairline)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    changed |= ui.add(egui::TextEdit::singleline(&mut cfg.filters.blocked_senders_raw).frame(false).desired_width(f32::INFINITY)).changed();
                });

                if changed {
                    act = MonitorAction::SaveConfig;
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!syncing && !cfg.watched_sessions.is_empty(), |ui| {
                        if primary_btn(ui, pal, if syncing { "正在过滤并入库..." } else { "立即同步监控群入库" }).clicked() {
                            act = MonitorAction::SyncNow;
                        }
                    });
                    if subtle_btn(ui, pal, "定位 SQLite 数据库文件").clicked() {
                        act = MonitorAction::OpenDbFolder;
                    }
                });
                ui.add_space(6.0);
                ui.label(RichText::new(format!("入库路径: {}", stats.db_path)).size(11.0).color(pal.text_muted));
            });

            // 右栏：勾选指定监控群聊与联系人
            card_frame(pal).show(&mut cols[1], |ui| {
                ui.horizontal(|ui| {
                    draw_icon(ui, Icon::Chat, 18.0, pal.accent);
                    ui.label(RichText::new("勾选指定监控的群聊 / 会话").size(16.0).color(pal.text_primary).strong());
                });
                ui.add_space(8.0);
                let _ = search_input_bar(ui, pal, session_search, "搜索群聊名称或 wxid 加入监控...", ui.available_width());
                ui.add_space(8.0);

                let kw = session_search.trim().to_lowercase();
                let filtered: Vec<&SessionSummary> = sessions
                    .iter()
                    .filter(|s| kw.is_empty() || s.display_name.to_lowercase().contains(&kw) || s.username.to_lowercase().contains(&kw))
                    .collect();

                ScrollArea::vertical()
                    .id_salt("monitor_pick_scroll")
                    .max_height(390.0)
                    .auto_shrink([false, false])
                    .show_rows(ui, 34.0, filtered.len(), |ui, range| {
                        for &s in &filtered[range] {
                            let mut checked = cfg.watched_sessions.contains(&s.username);
                            Frame::NONE
                                .fill(if checked { pal.accent_soft } else { Color32::TRANSPARENT })
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut checked, "").changed() {
                                            if checked {
                                                cfg.watched_sessions.insert(s.username.clone());
                                            } else {
                                                cfg.watched_sessions.remove(&s.username);
                                            }
                                            act = MonitorAction::SaveConfig;
                                        }
                                        ui.label(RichText::new(&s.display_name).size(13.5).color(pal.text_primary).strong());
                                        if s.is_group {
                                            pill_tag(ui, "群聊", pal.ai_soft, pal.ai_indigo);
                                        }
                                    });
                                });
                        }
                    });
            });
        });

        ui.add_space(14.0);
        ui.columns(2, |cols| {
            // 左下：退群 / 新进群快照对比监控记录
            card_frame(pal).show(&mut cols[0], |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("退群与新进群变动日志（基于入库成员快照自动对比）").size(15.5).color(pal.text_primary).strong());
                ui.add_space(8.0);
                if member_events.is_empty() {
                    ui.label(RichText::new("暂无变动记录。勾选监控群并同步一次建立基准快照后，后续有人退群或进群会自动留痕。").size(12.5).color(pal.text_muted));
                } else {
                    ScrollArea::vertical().id_salt("exit_ev_scroll").max_height(170.0).show(ui, |ui| {
                        for ev in member_events {
                            let is_left = ev.event_kind == "left";
                            Frame::NONE.fill(pal.bg_subtle).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    pill_tag(
                                        ui,
                                        if is_left { "退群" } else { "新进群" },
                                        if is_left { Color32::from_rgba_unmultiplied(239, 68, 68, 28) } else { pal.accent_soft },
                                        if is_left { Color32::from_rgb(220, 38, 38) } else { pal.accent },
                                    );
                                    let who = if !ev.remark.is_empty() { format!("{} ({})", ev.remark, ev.nickname) } else if !ev.nickname.is_empty() { ev.nickname.clone() } else { ev.wxid.clone() };
                                    ui.label(RichText::new(format!("{} · {}", ev.chatroom_name, who)).size(12.5).color(pal.text_primary).strong());
                                    if !ev.wechat_id.is_empty() {
                                        ui.label(RichText::new(format!("微信号:{}", ev.wechat_id)).size(11.5).color(pal.accent));
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(RichText::new(&ev.detected_time).size(11.0).color(pal.text_muted));
                                    });
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
                }
            });

            // 右下：按需启停的本机只读 HTTP Agent / Python 数据网关
            card_frame(pal).show(&mut cols[1], |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("本地 HTTP 只读数据网关（供 Python / Agent / BI 调用）").size(15.5).color(pal.text_primary).strong());
                    pill_tag(
                        ui,
                        if http_api_running { "运行中" } else { "已关闭 (0 内存)" },
                        if http_api_running { pal.accent_soft } else { pal.bg_subtle },
                        if http_api_running { pal.accent } else { pal.text_muted },
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("仅绑定本机回环 http://{http_api_addr} · 支持 /api/sessions · /api/messages · /api/group-members · /api/search · /api/member-events"))
                        .size(12.0)
                        .color(pal.text_secondary),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_btn(ui, pal, if http_api_running { "停止本地 HTTP 网关" } else { "启动本地 HTTP 网关" }).clicked() {
                        act = MonitorAction::ToggleHttpApi;
                    }
                    if subtle_btn(ui, pal, "复制接口状态 URL").clicked() {
                        ui.ctx().copy_text(format!("http://{http_api_addr}/api/status"));
                    }
                });
            });
        });
    });

    act
}

fn stat_card(ui: &mut Ui, pal: &Palette, title: &str, val: &str, sub: &str) {
    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(12.0).color(pal.text_muted));
        ui.add_space(4.0);
        ui.label(RichText::new(val).size(22.0).color(pal.text_primary).strong());
        ui.add_space(2.0);
        ui.label(RichText::new(sub).size(11.5).color(pal.text_secondary));
    });
}
