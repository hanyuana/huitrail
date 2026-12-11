use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, RichText, ScrollArea,
    Stroke, TextureHandle, Ui, Vec2,
};
use tracememo_core::{ChatMessage, ParsedMessageBody, SessionSummary};
use tracememo_memory::EpisodicEvidence;

use crate::theme::{
    card_frame, draw_avatar, pill_tag, primary_btn, search_input_bar, subtle_btn, Palette,
};

pub enum MediaThumbState {
    Loading,
    Ready {
        tex: TextureHandle,
        size: [f32; 2],
        full_path: PathBuf,
        is_sticker: bool,
    },
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionFilterKind {
    All,
    Groups,
    Direct,
    Watched,
}

pub enum ChatViewAction {
    None,
    SelectSession(SessionSummary),
    LoadMoreMessages(usize),
    ToggleWatchCurrent,
    ToggleMembersDrawer,
    ApplyRuleFilterToggle,
    ExportSession(&'static str),
    RequestImageOcr {
        key: String,
        msg: ChatMessage,
        path: PathBuf,
    },
    SendPhotoToVideo(PathBuf),
    RunSearch,
    ClearSearch,
    JumpToPoster,
    JumpToVideo,
}

pub fn render_chat_archive_view(
    ui: &mut Ui,
    pal: &Palette,
    sessions: &[SessionSummary],
    active_session: Option<&SessionSummary>,
    messages: &[ChatMessage],
    current_limit: usize,
    watched_set: &std::collections::HashSet<String>,
    apply_filter_in_chat: &mut bool,
    session_filter_text: &mut String,
    filter_kind: &mut SessionFilterKind,
    search_query: &mut String,
    search_hits: Option<&[EpisodicEvidence]>,
    media_cache: &HashMap<String, MediaThumbState>,
    ocr_texts: &HashMap<String, String>,
    media_requests: &mut Vec<(String, ChatMessage)>,
) -> ChatViewAction {
    let mut action = ChatViewAction::None;

    egui::SidePanel::left("wechat_session_list_panel")
        .resizable(true)
        .show_separator_line(true)
        .default_width(284.0)
        .min_width(240.0)
        .max_width(360.0)
        .frame(
            Frame::NONE
                .fill(pal.bg_list)
                .inner_margin(Margin::symmetric(14, 16)),
        )
        .show_inside(ui, |ui| {
            let w = ui.available_width();
            let _ = search_input_bar(ui, pal, session_filter_text, "筛选会话或备注", w);
            ui.add_space(10.0);

            // Apple 风格分段胶囊切换条
            Frame::NONE
                .fill(pal.bg_subtle)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(3))
                .show(ui, |ui| {
                    ui.columns(4, |cols| {
                        for (idx, (kind, label)) in [
                            (SessionFilterKind::All, "全部"),
                            (SessionFilterKind::Groups, "群聊"),
                            (SessionFilterKind::Direct, "私信"),
                            (SessionFilterKind::Watched, "监控"),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let sel = *filter_kind == kind;
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .size(12.5)
                                    .color(if sel { pal.text_primary } else { pal.text_muted })
                                    .strong(),
                            )
                            .fill(if sel { pal.bg_nav_active } else { Color32::TRANSPARENT })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8));
                            if cols[idx].add_sized([cols[idx].available_width(), 26.0], btn).clicked() {
                                *filter_kind = kind;
                            }
                        }
                    });
                });
            ui.add_space(10.0);

            let kw = session_filter_text.trim().to_lowercase();
            let filtered_sessions: Vec<&SessionSummary> = sessions
                .iter()
                .filter(|s| {
                    if *filter_kind == SessionFilterKind::Groups && !s.is_group {
                        return false;
                    }
                    if *filter_kind == SessionFilterKind::Direct && s.is_group {
                        return false;
                    }
                    if *filter_kind == SessionFilterKind::Watched && !watched_set.contains(&s.username) {
                        return false;
                    }
                    if !kw.is_empty() {
                        return s.display_name.to_lowercase().contains(&kw)
                            || s.remark.to_lowercase().contains(&kw)
                            || s.wxid.to_lowercase().contains(&kw);
                    }
                    true
                })
                .collect();

            // 虚拟滚动：千级会话每帧仅绘制视口内 ~13 行，零卡顿
            ScrollArea::vertical()
                .id_salt("session_scroll")
                .auto_shrink([false, false])
                .show_rows(ui, 62.0, filtered_sessions.len(), |ui, row_range| {
                    for &s in &filtered_sessions[row_range] {
                        let is_active = active_session.map(|a| a.username == s.username).unwrap_or(false);
                        let mut row_frame = Frame::NONE
                            .fill(if is_active { pal.bg_nav_active } else { Color32::TRANSPARENT })
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::symmetric(10, 9));
                        if is_active {
                            row_frame = row_frame
                                .shadow(pal.shadow_pill)
                                .stroke(Stroke::new(1.0_f32, pal.hairline));
                        }

                        let resp = row_frame
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    draw_avatar(ui, &s.display_name, 38.0, s.is_group);
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(truncate_chars(&s.display_name, 11))
                                                    .size(14.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                if s.last_timestamp > 0 {
                                                    ui.label(
                                                        RichText::new(fmt_short_ts(s.last_timestamp))
                                                            .size(11.0)
                                                            .color(pal.text_muted),
                                                    );
                                                }
                                            });
                                        });
                                        let sub = if s.last_preview.is_empty() { &s.username } else { &s.last_preview };
                                        ui.label(RichText::new(truncate_chars(sub, 17)).size(12.0).color(pal.text_muted));
                                    });
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.clicked() {
                            action = ChatViewAction::SelectSession(s.clone());
                        }
                        ui.add_space(2.0);
                    }
                });
        });

    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(pal.bg_canvas))
        .show_inside(ui, |ui| {
            // 通栏纯净顶栏
            Frame::NONE
                .fill(pal.bg_card)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .inner_margin(Margin::symmetric(22, 13))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(s) = active_session {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&s.display_name)
                                            .size(16.5)
                                            .color(pal.text_primary)
                                            .strong(),
                                    );
                                    if s.is_group {
                                        pill_tag(ui, "群聊", pal.ai_soft, pal.ai_indigo);
                                    }
                                    if watched_set.contains(&s.username) {
                                        pill_tag(ui, "监控入库中", pal.accent_soft, pal.accent);
                                    }
                                });
                                ui.label(
                                    RichText::new(format!("已载入 {} 条历史对话（上限 {}）", messages.len(), current_limit))
                                        .size(11.5)
                                        .color(pal.text_muted),
                                );
                            });
                        } else {
                            ui.label(RichText::new("选择左侧会话开始浏览").size(15.5).color(pal.text_muted));
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(s) = active_session {
                                if primary_btn(ui, pal, "日报海报").clicked() {
                                    action = ChatViewAction::JumpToPoster;
                                }
                                if subtle_btn(ui, pal, "🎬 生成视频").clicked() {
                                    action = ChatViewAction::JumpToVideo;
                                }
                                ui.menu_button(RichText::new("导出记录").size(12.5).color(pal.text_primary), |ui| {
                                    if ui.button("导出离线精美 HTML 网页").clicked() {
                                        action = ChatViewAction::ExportSession("html");
                                        ui.close_menu();
                                    }
                                    if ui.button("导出 Excel CSV 表格").clicked() {
                                        action = ChatViewAction::ExportSession("csv");
                                        ui.close_menu();
                                    }
                                    if ui.button("导出大模型 JSONL 语料").clicked() {
                                        action = ChatViewAction::ExportSession("jsonl");
                                        ui.close_menu();
                                    }
                                });
                                if s.is_group && subtle_btn(ui, pal, "群成员与活跃").clicked() {
                                    action = ChatViewAction::ToggleMembersDrawer;
                                }
                                let is_w = watched_set.contains(&s.username);
                                if subtle_btn(ui, pal, if is_w { "取消监控" } else { "+ 指定监控" }).clicked() {
                                    action = ChatViewAction::ToggleWatchCurrent;
                                }
                                if ui
                                    .checkbox(apply_filter_in_chat, RichText::new("按规则过滤").size(12.0).color(pal.text_secondary))
                                    .changed()
                                {
                                    action = ChatViewAction::ApplyRuleFilterToggle;
                                }
                            }
                            if search_hits.is_some() && subtle_btn(ui, pal, "清除搜索").clicked() {
                                action = ChatViewAction::ClearSearch;
                            }
                            if search_input_bar(ui, pal, search_query, "跨群搜原话/识图...", 155.0) {
                                action = ChatViewAction::RunSearch;
                            }
                        });
                    });
                });

            Frame::NONE.inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("message_stream_scroll")
                    .auto_shrink([false, false])
                    .show_viewport(ui, |ui, viewport| {
                        if let Some(hits) = search_hits {
                            ui.label(
                                RichText::new(format!("搜索到 {} 段相关对话片段", hits.len()))
                                    .size(13.0)
                                    .color(pal.text_secondary)
                                    .strong(),
                            );
                            ui.add_space(10.0);
                            for h in hits {
                                card_frame(pal).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        pill_tag(ui, &h.session_name, pal.accent_soft, pal.accent);
                                        ui.label(RichText::new(fmt_ts(h.end_time)).size(12.0).color(pal.text_muted));
                                    });
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(&h.transcript).size(13.5).color(pal.text_primary));
                                });
                                ui.add_space(10.0);
                            }
                        } else {
                            let is_group = active_session.map(|s| s.is_group).unwrap_or(false);
                            let max_w = (ui.available_width() * 0.64).max(260.0);
                            if !messages.is_empty() && current_limit < 20_000 {
                                ui.vertical_centered(|ui| {
                                    ui.horizontal(|ui| {
                                        if subtle_btn(ui, pal, &format!("↑ 再加载 1000 条更早记录（当前上限 {current_limit}）")).clicked() {
                                            action = ChatViewAction::LoadMoreMessages((current_limit + 1000).min(20_000));
                                        }
                                        if current_limit < 5000 && subtle_btn(ui, pal, "一次载入 5000 条").clicked() {
                                            action = ChatViewAction::LoadMoreMessages(5000);
                                        }
                                    });
                                });
                                ui.add_space(8.0);
                            }
                            // 视口虚拟化裁剪：5000 条聊天记录每帧仅绘制屏幕可见区域 ~15 条气泡，彻底根治滚动与悬停掉帧！
                            let h_cache_id = egui::Id::new("chat_bubble_heights_v1");
                            let mut heights: HashMap<i64, f32> = ui
                                .ctx()
                                .data_mut(|d| d.get_temp::<HashMap<i64, f32>>(h_cache_id))
                                .unwrap_or_default();
                            let stream_top = ui.cursor().min.y;
                            let mut prev_ts = 0i64;

                            for m in messages {
                                let has_ts_bar = (m.create_time - prev_ts).abs() > 300;
                                if has_ts_bar {
                                    prev_ts = m.create_time;
                                }
                                let h_key = m.local_id ^ (m.create_time << 16);
                                let est_h = heights.get(&h_key).copied().unwrap_or_else(|| {
                                    estimate_row_height(m, has_ts_bar, is_group)
                                });
                                let rel_y = ui.cursor().min.y - stream_top;

                                if rel_y + est_h < viewport.min.y - 420.0 || rel_y > viewport.max.y + 420.0 {
                                    ui.add_space(est_h);
                                    continue;
                                }

                                let row_start_y = ui.cursor().min.y;
                                if has_ts_bar {
                                    ui.add_space(4.0);
                                    ui.vertical_centered(|ui| {
                                        pill_tag(ui, &fmt_ts(m.create_time), pal.bg_subtle, pal.text_muted);
                                    });
                                    ui.add_space(6.0);
                                }
                                render_message_bubble(
                                    ui,
                                    pal,
                                    m,
                                    is_group,
                                    max_w,
                                    media_cache,
                                    ocr_texts,
                                    media_requests,
                                    &mut action,
                                );
                                ui.add_space(8.0);
                                let measured = (ui.cursor().min.y - row_start_y).max(28.0);
                                heights.insert(h_key, measured);
                            }
                            if heights.len() > 12_000 {
                                heights.clear();
                            }
                            ui.ctx().data_mut(|d| d.insert_temp(h_cache_id, heights));
                        }
                    });
            });
        });

    action
}

fn render_message_bubble(
    ui: &mut Ui,
    pal: &Palette,
    m: &ChatMessage,
    is_group: bool,
    max_w: f32,
    media_cache: &HashMap<String, MediaThumbState>,
    ocr_texts: &HashMap<String, String>,
    media_requests: &mut Vec<(String, ChatMessage)>,
    action: &mut ChatViewAction,
) {
    if let ParsedMessageBody::System { text, .. } = &m.parsed {
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(text).size(12.0).color(pal.text_muted));
        });
        return;
    }

    let is_media = matches!(
        m.parsed,
        ParsedMessageBody::Image { .. }
            | ParsedMessageBody::Sticker { .. }
            | ParsedMessageBody::Video { .. }
    );

    if m.is_self {
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            draw_avatar(ui, "我", 34.0, false);
            if is_media {
                render_media_card(ui, pal, m, media_cache, ocr_texts, media_requests, action);
            } else {
                Frame::NONE
                    .fill(pal.bubble_self)
                    .shadow(pal.shadow_pill)
                    .corner_radius(CornerRadius { nw: 16, ne: 4, sw: 16, se: 16 })
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        render_bubble_body(ui, pal, &m.parsed, pal.bubble_self_text, true);
                    });
            }
        });
    } else {
        ui.horizontal_top(|ui| {
            draw_avatar(ui, &m.sender_name, 34.0, false);
            ui.vertical(|ui| {
                if is_group {
                    ui.label(RichText::new(&m.sender_name).size(11.5).color(pal.text_muted));
                }
                if is_media {
                    render_media_card(ui, pal, m, media_cache, ocr_texts, media_requests, action);
                } else {
                    Frame::NONE
                        .fill(pal.bubble_peer)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .shadow(pal.shadow_pill)
                        .corner_radius(CornerRadius { nw: 4, ne: 16, sw: 16, se: 16 })
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            render_bubble_body(ui, pal, &m.parsed, pal.text_primary, false);
                        });
                }
            });
        });
    }
}

fn render_media_card(
    ui: &mut Ui,
    pal: &Palette,
    m: &ChatMessage,
    media_cache: &HashMap<String, MediaThumbState>,
    ocr_texts: &HashMap<String, String>,
    media_requests: &mut Vec<(String, ChatMessage)>,
    action: &mut ChatViewAction,
) {
    let key = format!("{}:{}", m.session_id, m.local_id);
    let is_sticker_msg = matches!(m.parsed, ParsedMessageBody::Sticker { .. });
    match media_cache.get(&key) {
        Some(MediaThumbState::Ready { tex, size, full_path, is_sticker }) => {
            ui.vertical(|ui| {
                let img_widget = egui::Image::from_texture((tex.id(), Vec2::from(*size)))
                    .corner_radius(if *is_sticker { 6 } else { 12 })
                    .sense(egui::Sense::click());
                let resp = if *is_sticker {
                    ui.add(img_widget)
                } else {
                    Frame::NONE
                        .fill(pal.bg_card)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .shadow(pal.shadow_pill)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(2))
                        .show(ui, |ui| ui.add(img_widget))
                        .inner
                };
                let is_mp4 = full_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("mp4"))
                    .unwrap_or(false);
                resp.context_menu(|ui| {
                    if ui.button(if is_mp4 { "🎬 用此群原片直接出视频" } else { "🎬 发送此图到 ComfyUI 图生视频工坊" }).clicked() {
                        *action = ChatViewAction::SendPhotoToVideo(full_path.clone());
                        ui.close_menu();
                    }
                    if !is_mp4 && ui.button("提取图中文字（本机离线 OCR 并入库检索）").clicked() {
                        *action = ChatViewAction::RequestImageOcr {
                            key: key.clone(),
                            msg: m.clone(),
                            path: full_path.clone(),
                        };
                        ui.close_menu();
                    }
                    if ui.button(if is_mp4 { "▶ 播放群聊原片 MP4" } else { "打开高清原图" }).clicked() {
                        let _ = std::process::Command::new("explorer").arg(full_path).spawn();
                        ui.close_menu();
                    }
                    if ui.button("在文件夹中定位文件").clicked() {
                        let _ = std::process::Command::new("explorer").arg("/select,").arg(full_path).spawn();
                        ui.close_menu();
                    }
                });
                if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if is_mp4 { "左键直接播放原片视频 · 右键送入视频工坊" } else { "左键打开原图 · 右键图生视频或离线识字" }).clicked() {
                    let _ = std::process::Command::new("explorer").arg(full_path).spawn();
                }
                if is_mp4 {
                    ui.add_space(3.0);
                    pill_tag(ui, "▶ 群原片 MP4 已缓存（点击播放）", pal.accent_soft, pal.accent);
                }
                if let Some(ocr) = ocr_texts.get(&key) {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_max_width(240.0);
                            ui.label(RichText::new(format!("离线识图: {ocr}")).size(11.5).color(pal.text_secondary));
                        });
                }
            });
        }
        Some(MediaThumbState::Loading) => {
            Frame::NONE
                .fill(pal.bg_subtle)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(if is_sticker_msg { "加载表情中..." } else { "正在解密本地图片..." })
                            .size(12.5)
                            .color(pal.text_muted),
                    );
                });
        }
        Some(MediaThumbState::Missing) => {
            Frame::NONE
                .fill(pal.bg_subtle)
                .stroke(Stroke::new(1.0_f32, pal.hairline))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(if is_sticker_msg { "[动画表情]" } else { "[图片 · 微信本地未缓存]" })
                            .size(12.5)
                            .color(pal.text_muted),
                    );
                });
        }
        None => {
            let probe = ui.allocate_exact_size(Vec2::new(110.0, 56.0), egui::Sense::hover()).0;
            ui.painter().rect_filled(probe, CornerRadius::same(12), pal.bg_subtle);
            if ui.is_rect_visible(probe) && media_requests.len() < 6 {
                media_requests.push((key, m.clone()));
            }
        }
    }
}

fn render_bubble_body(ui: &mut Ui, pal: &Palette, body: &ParsedMessageBody, fg: Color32, is_self: bool) {
    match body {
        ParsedMessageBody::Quote { text, quoted_sender, quoted_text } => {
            ui.vertical(|ui| {
                ui.label(RichText::new(text).size(14.0).color(fg));
                if !quoted_text.is_empty() {
                    ui.add_space(4.0);
                    let q_bg = if is_self { Color32::from_rgba_unmultiplied(0, 0, 0, 18) } else { pal.bg_subtle };
                    Frame::NONE
                        .fill(q_bg)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(9, 6))
                        .show(ui, |ui| {
                            let q_line = if quoted_sender.is_empty() {
                                quoted_text.clone()
                            } else {
                                format!("{quoted_sender}: {quoted_text}")
                            };
                            ui.label(RichText::new(q_line).size(12.0).color(pal.text_secondary));
                        });
                }
            });
        }
        ParsedMessageBody::Share { title, description, .. } => {
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("链接 · {title}")).size(13.5).color(fg).strong());
                if !description.is_empty() {
                    ui.add_space(3.0);
                    ui.label(RichText::new(truncate_chars(description, 72)).size(12.0).color(pal.text_secondary));
                }
            });
        }
        _ => {
            ui.label(RichText::new(body.searchable_text()).size(14.0).color(fg));
        }
    }
}

pub fn fmt_ts(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|dt| dt.format("%m月%d日 %H:%M").to_string()).unwrap_or_default()
}

pub fn fmt_short_ts(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|dt| dt.format("%H:%M").to_string()).unwrap_or_default()
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn estimate_row_height(m: &ChatMessage, has_ts: bool, is_group: bool) -> f32 {
    let ts_h = if has_ts { 30.0 } else { 0.0 };
    let nick_h = if is_group && !m.is_self { 16.0 } else { 0.0 };
    let body_h = match &m.parsed {
        ParsedMessageBody::Image { .. } | ParsedMessageBody::Video { .. } => 168.0,
        ParsedMessageBody::Sticker { .. } => 104.0,
        ParsedMessageBody::System { .. } => 26.0,
        _ => {
            let n = m.parsed.searchable_text().chars().count();
            let lines = (n / 26).max(1) as f32;
            28.0 + lines * 20.0
        }
    };
    ts_h + nick_h + body_h + 8.0
}
