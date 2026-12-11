#![windows_subsystem = "windows"]

mod backend;
mod blackboard_photos;
mod explainer_video;
mod group_intel;
mod icons;
mod onboarding;
mod poster;
mod services_ext;
mod theme;
mod video_studio;
mod views_chat;
mod views_monitor;
mod views_studio;
mod views_video;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use backend::{BackendBridge, BgEvent};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, TextureHandle,
};
use group_intel::GroupIntelDossier;
use icons::{draw_brand_mark, draw_icon, Icon};
use onboarding::render_onboarding_hero;
use poster::PosterSummaryConfig;
use services_ext::LocalApiServer;
use theme::{apply_theme, install_chinese_fonts, Palette, ThemeMode};
use tracememo_core::{
    export_members_csv, ArchiveWarehouseStats, ChatMessage,
    GroupAnalyticsSummary, GroupMemberEvent, GroupMemberProfile, MonitorConfig, SessionSummary,
    WechatAccountCandidate,
};
use tracememo_magpie::{AskWechatResponse, MagpieStatus};
use tracememo_memory::{CognitiveMemoryStats, EpisodicEvidence, RamTelemetry, SemanticFact};
use video_studio::{ComfyProbeStatus, VideoStudioConfig};
use views_chat::{render_chat_archive_view, ChatViewAction, MediaThumbState, SessionFilterKind};
use views_monitor::{
    render_group_members_drawer, render_monitor_warehouse_view, DrawerSubTab, MonitorAction,
};
use views_studio::{
    render_ask_magpie_view, render_memory_bento_view, render_poster_studio_view, StudioAction,
};
use views_video::{render_video_studio_view, VideoViewAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Archive,
    Monitor,
    Ask,
    Poster,
    Video,
    Memory,
}

struct TraceMemoNativeApp {
    bridge: BackendBridge,
    theme_mode: ThemeMode,
    applied_theme: ThemeMode,
    tab: NavTab,
    connected: bool,
    connecting: bool,
    show_advanced_connect: bool,
    account_title: String,
    toast: String,
    custom_root: String,
    manual_key_input: String,

    accounts: Vec<WechatAccountCandidate>,
    selected_acc_idx: usize,
    sessions: Vec<SessionSummary>,
    active_session: Option<SessionSummary>,
    session_load_seq: u64,
    loading_session: bool,
    messages: Vec<ChatMessage>,
    current_msg_limit: usize,
    apply_filter_in_chat: bool,
    show_members_drawer: bool,
    drawer_sub_tab: DrawerSubTab,
    group_members: Vec<GroupMemberProfile>,
    group_analytics: GroupAnalyticsSummary,
    member_search: String,
    member_export_hint: Option<String>,
    session_filter: String,
    filter_kind: SessionFilterKind,
    search_query: String,
    search_hits: Option<Vec<EpisodicEvidence>>,

    monitor_cfg: MonitorConfig,
    warehouse_stats: ArchiveWarehouseStats,
    member_events: Vec<GroupMemberEvent>,
    http_api: LocalApiServer,
    syncing_warehouse: bool,
    monitor_session_search: String,
    last_auto_sync_at: Instant,

    magpie: Option<MagpieStatus>,
    selected_model: String,
    question: String,
    auto_extract: bool,
    asking: bool,
    ask_result: Option<AskWechatResponse>,

    poster_session_idx: usize,
    poster_session_search: String,
    poster_cfg: PosterSummaryConfig,
    poster_dossier: GroupIntelDossier,
    poster_summary_draft: String,
    generating_poster_ai: bool,
    poster_tex: Option<TextureHandle>,
    poster_png: Vec<u8>,
    poster_size: (usize, usize),
    saved_poster_path: Option<String>,

    comfy_status: ComfyProbeStatus,
    video_cfg: VideoStudioConfig,
    video_narration_draft: String,
    video_wan_prompt: String,
    video_pinned_photo: Option<PathBuf>,
    drafting_video_script: bool,
    rendering_video: bool,
    video_progress: String,
    history_progress: String,
    importing_history: bool,
    last_video_path: Option<PathBuf>,

    media_cache: HashMap<String, MediaThumbState>,
    media_lru: VecDeque<String>,
    ocr_texts: HashMap<String, String>,

    ram_stats: RamTelemetry,
    cog_stats: CognitiveMemoryStats,
    facts: Vec<SemanticFact>,
    budget_slider_mb: u64,
    last_telemetry_at: Instant,
}

impl TraceMemoNativeApp {
    fn new(cc: &eframe::CreationContext<'_>, bridge: BackendBridge) -> Self {
        install_chinese_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, ThemeMode::Light);
        bridge.spawn_startup_probe(cc.egui_ctx.clone());

        let ram_stats = bridge.core.ram.telemetry();
        let cog_stats = bridge.core.memory.stats();
        let facts = bridge.core.memory.list_facts().unwrap_or_default();
        let monitor_cfg = MonitorConfig::load(&bridge.core.app_data_dir);
        let poster_cfg = PosterSummaryConfig::load(&bridge.core.app_data_dir);
        let video_cfg = VideoStudioConfig::load(&bridge.core.app_data_dir);
        bridge.spawn_probe_comfy(video_cfg.comfy_url.clone(), cc.egui_ctx.clone());
        let warehouse_stats = bridge.core.warehouse.stats();
        let member_events = bridge.core.warehouse.list_member_events(60);

        Self {
            bridge,
            theme_mode: ThemeMode::Light,
            applied_theme: ThemeMode::Light,
            tab: NavTab::Archive,
            connected: false,
            connecting: false,
            show_advanced_connect: false,
            account_title: String::new(),
            toast: String::new(),
            custom_root: String::new(),
            manual_key_input: String::new(),
            accounts: Vec::new(),
            selected_acc_idx: 0,
            sessions: Vec::new(),
            active_session: None,
            session_load_seq: 0,
            loading_session: false,
            messages: Vec::new(),
            current_msg_limit: 400,
            apply_filter_in_chat: false,
            show_members_drawer: false,
            drawer_sub_tab: DrawerSubTab::AllMembers,
            group_members: Vec::new(),
            group_analytics: GroupAnalyticsSummary::default(),
            member_search: String::new(),
            member_export_hint: None,
            session_filter: String::new(),
            filter_kind: SessionFilterKind::All,
            search_query: String::new(),
            search_hits: None,
            monitor_cfg,
            warehouse_stats,
            member_events,
            http_api: LocalApiServer::new(3429),
            syncing_warehouse: false,
            monitor_session_search: String::new(),
            last_auto_sync_at: Instant::now(),
            magpie: None,
            selected_model: String::new(),
            question: String::new(),
            auto_extract: true,
            asking: false,
            ask_result: None,
            poster_session_idx: 0,
            poster_session_search: String::new(),
            poster_cfg,
            poster_dossier: GroupIntelDossier::default(),
            poster_summary_draft: String::new(),
            generating_poster_ai: false,
            poster_tex: None,
            poster_png: Vec::new(),
            poster_size: (700, 780),
            saved_poster_path: None,
            comfy_status: ComfyProbeStatus::default(),
            video_cfg,
            video_narration_draft: String::new(),
            video_wan_prompt: String::new(),
            video_pinned_photo: None,
            drafting_video_script: false,
            rendering_video: false,
            video_progress: String::new(),
            history_progress: String::new(),
            importing_history: false,
            last_video_path: None,
            media_cache: HashMap::new(),
            media_lru: VecDeque::new(),
            ocr_texts: HashMap::new(),
            budget_slider_mb: ram_stats.cache_budget_bytes / 1048576,
            ram_stats,
            cog_stats,
            facts,
            last_telemetry_at: Instant::now(),
        }
    }

    fn poll_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bridge.rx.try_recv() {
            match ev {
                BgEvent::AccountsScanned(list) => self.accounts = list,
                BgEvent::Connected { title, sessions } => {
                    self.connected = true;
                    self.connecting = false;
                    self.account_title = title;
                    self.sessions = sessions;
                    self.active_session = self.sessions.first().cloned();
                    self.trigger_async_session_load(ctx);
                    self.toast.clear();
                    self.tab = NavTab::Archive;
                    self.refresh_memory_snapshot();
                }
                BgEvent::SessionDataLoaded {
                    req_id,
                    session_id,
                    messages,
                    members,
                    analytics,
                } => {
                    if req_id == self.session_load_seq
                        && self.active_session.as_ref().map(|s| s.username == session_id).unwrap_or(false)
                    {
                        self.loading_session = false;
                        self.messages = messages;
                        if !members.is_empty() {
                            self.group_members = members;
                            self.group_analytics = analytics;
                        }
                    }
                }
                BgEvent::ConnectFailed(err) => {
                    self.connecting = false;
                    self.toast = err;
                }
                BgEvent::MagpieUpdated(mp) => {
                    if self.selected_model.is_empty() {
                        if let Some(ref rec) = mp.recommended_model {
                            self.selected_model = rec.clone();
                        }
                    }
                    self.magpie = Some(mp);
                }
                BgEvent::AskFinished(res) => {
                    self.asking = false;
                    match res {
                        Ok(ans) => self.ask_result = Some(ans),
                        Err(e) => self.toast = format!("Magpie 提示: {e}"),
                    }
                    self.refresh_memory_snapshot();
                }
                BgEvent::PosterSummaryReady(res) => {
                    self.generating_poster_ai = false;
                    match res {
                        Ok(txt) => {
                            self.poster_summary_draft = txt;
                            self.request_studio_refresh(true, ctx);
                        }
                        Err(e) => self.toast = format!("提炼失败: {e}"),
                    }
                }
                BgEvent::StudioRefreshed { dossier, rendered } => {
                    self.poster_dossier = dossier;
                    if let Some(r) = rendered {
                        self.poster_size = (r.width, r.height);
                        self.poster_png = r.png_bytes;
                        self.poster_tex = Some(ctx.load_texture(
                            "daily_report_poster",
                            r.color_image,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                BgEvent::MediaReady { key, media } => {
                    match media {
                        Some(m) => {
                            let tex = ctx.load_texture(
                                format!("chat_media_{key}"),
                                m.color_image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.media_cache.insert(
                                key.clone(),
                                MediaThumbState::Ready {
                                    tex,
                                    size: m.display_size,
                                    full_path: m.full_file_path,
                                    is_sticker: m.is_sticker,
                                },
                            );
                            self.media_lru.push_back(key);
                            while self.media_lru.len() > 72 {
                                if let Some(evict) = self.media_lru.pop_front() {
                                    self.media_cache.remove(&evict);
                                }
                            }
                        }
                        None => {
                            self.media_cache.insert(key, MediaThumbState::Missing);
                        }
                    }
                }
                BgEvent::OcrFinished { key, result } => match result {
                    Ok(txt) if !txt.is_empty() => {
                        ctx.copy_text(txt.clone());
                        self.ocr_texts.insert(key, txt);
                        self.toast = "已提取图片文字（已自动复制并写入本地搜索索引）".into();
                        self.refresh_memory_snapshot();
                    }
                    Ok(_) => {
                        self.ocr_texts.insert(key, "未检测到清晰文字".into());
                    }
                    Err(e) => {
                        self.toast = format!("图片识字失败: {e}");
                    }
                },
                BgEvent::ComfyProbed(st) => {
                    self.comfy_status = st;
                }
                BgEvent::VideoScriptReady(res) => {
                    self.drafting_video_script = false;
                    match res {
                        Ok((nar, wp)) => {
                            self.video_narration_draft = nar;
                            self.video_wan_prompt = wp;
                        }
                        Err(e) => self.toast = format!("撰稿失败: {e}"),
                    }
                }
                BgEvent::VideoProgress(p) => {
                    self.video_progress = p;
                }
                BgEvent::VideoFinished(res) => {
                    self.rendering_video = false;
                    match res {
                        Ok(p) => {
                            self.video_progress = "短视频渲染完成！已保存至桌面。".into();
                            self.last_video_path = Some(p);
                        }
                        Err(e) => {
                            self.video_progress = format!("视频生成出错: {e}");
                            self.toast = format!("视频出错: {e}");
                        }
                    }
                }
                BgEvent::HistoryProgress(progress) => self.history_progress = progress,
                BgEvent::HistoryFinished(result) => {
                    self.importing_history = false;
                    self.history_progress = match result {
                        Ok(progress) => progress,
                        Err(error) => format!("资料处理失败：{error}"),
                    };
                    self.request_studio_refresh(false, ctx);
                }
                BgEvent::WarehouseSynced(res) => {
                    self.syncing_warehouse = false;
                    match res {
                        Ok(st) => {
                            self.warehouse_stats = st;
                            self.member_events = self.bridge.core.warehouse.list_member_events(60);
                            self.refresh_memory_snapshot();
                        }
                        Err(e) => self.toast = format!("入库失败: {e}"),
                    }
                }
                BgEvent::Toast(msg) => self.toast = msg,
            }
        }
    }

    fn trigger_async_session_load(&mut self, ctx: &egui::Context) {
        let Some(ref s) = self.active_session else {
            self.messages.clear();
            return;
        };
        if !s.is_group {
            self.show_members_drawer = false;
            self.group_members.clear();
            self.group_analytics = GroupAnalyticsSummary::default();
        }
        self.session_load_seq = self.session_load_seq.wrapping_add(1);
        self.loading_session = true;
        let f = self.apply_filter_in_chat.then(|| self.monitor_cfg.filters.clone());
        self.bridge.spawn_load_session(
            self.session_load_seq,
            s.username.clone(),
            s.display_name.clone(),
            self.current_msg_limit,
            f,
            self.show_members_drawer && s.is_group,
            ctx.clone(),
        );
    }

    fn refresh_memory_snapshot(&mut self) {
        self.ram_stats = self.bridge.core.ram.telemetry();
        self.cog_stats = self.bridge.core.memory.stats();
        self.facts = self.bridge.core.memory.list_facts().unwrap_or_default();
        self.last_telemetry_at = Instant::now();
    }

    fn request_studio_refresh(&mut self, need_poster_render: bool, ctx: &egui::Context) {
        let Some(sess) = self.sessions.get(self.poster_session_idx).cloned() else {
            return;
        };
        self.bridge.spawn_refresh_studio(
            sess,
            self.poster_cfg.clone(),
            self.poster_summary_draft.clone(),
            need_poster_render,
            ctx.clone(),
        );
    }

    fn draw_sidebar(&mut self, ctx: &egui::Context, pal: &Palette) {
        egui::SidePanel::left("arc_sidebar")
            .resizable(false)
            .show_separator_line(true)
            .exact_width(198.0)
            .frame(
                Frame::NONE
                    .fill(pal.bg_sidebar)
                    .inner_margin(Margin::symmetric(14, 18)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    draw_brand_mark(ui, 30.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("会迹").size(15.5).color(pal.text_primary).strong());
                        ui.label(RichText::new(&self.account_title).size(11.0).color(pal.text_muted));
                    });
                });
                ui.add_space(20.0);

                for (tab, icon, label) in [
                    (NavTab::Archive, Icon::Chat, "对话档案"),
                    (NavTab::Monitor, Icon::Lock, "监控与入库"),
                    (NavTab::Ask, Icon::Sparkle, "问问会迹"),
                    (NavTab::Poster, Icon::Poster, "灵魂总结与海报"),
                    (NavTab::Video, Icon::Sparkle, "AI 视频工坊"),
                    (NavTab::Memory, Icon::Memory, "记忆与性能"),
                ] {
                    let active = self.tab == tab;
                    let mut item_frame = Frame::NONE
                        .fill(if active { pal.bg_nav_active } else { Color32::TRANSPARENT })
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 9));
                    if active {
                        item_frame = item_frame.shadow(pal.shadow_pill).stroke(Stroke::new(1.0_f32, pal.hairline));
                    }
                    let resp = item_frame
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                draw_icon(ui, icon, 16.0, if active { pal.accent } else { pal.text_secondary });
                                ui.label(
                                    RichText::new(label)
                                        .size(13.5)
                                        .color(if active { pal.text_primary } else { pal.text_secondary })
                                        .strong(),
                                );
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        self.tab = tab;
                        if tab == NavTab::Poster {
                            self.request_studio_refresh(self.poster_tex.is_none(), ctx);
                        }
                        if tab == NavTab::Video {
                            self.request_studio_refresh(false, ctx);
                        }
                        if tab == NavTab::Memory {
                            self.refresh_memory_snapshot();
                        }
                        if tab == NavTab::Monitor {
                            self.warehouse_stats = self.bridge.core.warehouse.stats();
                            self.member_events = self.bridge.core.warehouse.list_member_events(60);
                        }
                    }
                    ui.add_space(3.0);
                }

                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let ws_mb = self.ram_stats.process_working_set_bytes as f32 / 1048576.0;
                    Frame::NONE
                        .fill(pal.bg_nav_active)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("内存 {ws_mb:.1} MB")).size(12.0).color(pal.accent).strong());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let icon = if pal.is_dark { Icon::Sun } else { Icon::Moon };
                                    let (r, resp) = ui.allocate_exact_size(egui::Vec2::splat(20.0), egui::Sense::click());
                                    icons::paint_icon(ui.painter(), r, icon, pal.text_secondary);
                                    if resp.clicked() {
                                        self.theme_mode = match self.theme_mode {
                                            ThemeMode::Light => ThemeMode::Dark,
                                            ThemeMode::Dark => ThemeMode::Light,
                                        };
                                    }
                                });
                            });
                        });
                    if !self.toast.is_empty() {
                        ui.add_space(6.0);
                        let tresp = Frame::NONE
                            .fill(pal.accent_soft)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(&self.toast).size(11.0).color(pal.accent));
                            })
                            .response
                            .interact(egui::Sense::click());
                        if tresp.clicked() {
                            self.toast.clear();
                        }
                    }
                });
            });
    }
}

impl eframe::App for TraceMemoNativeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_bg_events(ctx);
        if !self.rendering_video && self.last_telemetry_at.elapsed() > Duration::from_secs(8) {
            self.ram_stats = self.bridge.core.ram.telemetry();
            self.last_telemetry_at = Instant::now();
        }
        if self.connected
            && self.monitor_cfg.auto_sync_enabled
            && !self.monitor_cfg.watched_sessions.is_empty()
            && !self.syncing_warehouse
            && self.last_auto_sync_at.elapsed() >= Duration::from_secs(self.monitor_cfg.interval_secs.max(5))
        {
            self.syncing_warehouse = true;
            self.last_auto_sync_at = Instant::now();
            self.bridge.spawn_sync_warehouse(self.monitor_cfg.clone(), self.sessions.clone(), ctx.clone());
        }

        if self.applied_theme != self.theme_mode {
            apply_theme(ctx, self.theme_mode);
            self.applied_theme = self.theme_mode;
        }
        let pal = Palette::for_mode(self.theme_mode);

        // 未连接时：全屏居中 Apple 设置助理欢迎卡，零干扰元素
        if !self.connected {
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(pal.bg_canvas))
                .show(ctx, |ui| {
                    let act = render_onboarding_hero(
                        ui,
                        &pal,
                        &self.accounts,
                        &mut self.selected_acc_idx,
                        self.connecting,
                        &mut self.show_advanced_connect,
                        &mut self.custom_root,
                        &mut self.manual_key_input,
                        &self.toast,
                    );
                    self.handle_studio_action(act, ctx);
                });
            return;
        }

        self.draw_sidebar(ctx, &pal);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(pal.bg_canvas))
            .show(ctx, |ui| match self.tab {
                NavTab::Archive => {
                    if self.show_members_drawer {
                        if let Some(s) = self.active_session.clone() {
                            egui::SidePanel::right("group_members_drawer")
                                .resizable(true)
                                .show_separator_line(true)
                                .default_width(310.0)
                                .min_width(260.0)
                                .max_width(400.0)
                                .frame(Frame::NONE.fill(pal.bg_card).inner_margin(Margin::symmetric(14, 16)))
                                .show_inside(ui, |ui| {
                                    let m_act = render_group_members_drawer(
                                        ui,
                                        &pal,
                                        &s.display_name,
                                        &self.group_members,
                                        &self.group_analytics,
                                        &mut self.drawer_sub_tab,
                                        &mut self.member_search,
                                        self.member_export_hint.as_deref(),
                                    );
                                    self.handle_monitor_action(m_act, ctx);
                                });
                        }
                    }

                    let mut media_requests = Vec::new();
                    let act = render_chat_archive_view(
                        ui,
                        &pal,
                        &self.sessions,
                        self.active_session.as_ref(),
                        &self.messages,
                        self.current_msg_limit,
                        &self.monitor_cfg.watched_sessions,
                        &mut self.apply_filter_in_chat,
                        &mut self.session_filter,
                        &mut self.filter_kind,
                        &mut self.search_query,
                        self.search_hits.as_deref(),
                        &self.media_cache,
                        &self.ocr_texts,
                        &mut media_requests,
                    );
                    for (key, msg) in media_requests {
                        self.media_cache.insert(key.clone(), MediaThumbState::Loading);
                        self.bridge.spawn_load_media(key, msg, ctx.clone());
                    }
                    match act {
                        ChatViewAction::SelectSession(s) => {
                            self.current_msg_limit = 400;
                            self.active_session = Some(s);
                            self.member_export_hint = None;
                            self.trigger_async_session_load(ctx);
                            self.search_hits = None;
                        }
                        ChatViewAction::LoadMoreMessages(new_lim) => {
                            self.current_msg_limit = new_lim;
                            self.trigger_async_session_load(ctx);
                        }
                        ChatViewAction::ToggleWatchCurrent => {
                            if let Some(ref cur) = self.active_session {
                                if !self.monitor_cfg.watched_sessions.remove(&cur.username) {
                                    self.monitor_cfg.watched_sessions.insert(cur.username.clone());
                                }
                                let _ = self.monitor_cfg.save(&self.bridge.core.app_data_dir);
                            }
                        }
                        ChatViewAction::ToggleMembersDrawer => {
                            self.show_members_drawer = !self.show_members_drawer;
                            if self.show_members_drawer {
                                self.trigger_async_session_load(ctx);
                            }
                        }
                        ChatViewAction::ExportSession(fmt) => {
                            if let Some(ref cur) = self.active_session {
                                match self.bridge.export_session_file(fmt, &cur.display_name, &self.messages) {
                                    Ok(p) => {
                                        self.toast = format!("已导出至桌面: {}", p.file_name().unwrap_or_default().to_string_lossy());
                                    }
                                    Err(e) => self.toast = format!("导出失败: {e}"),
                                }
                            }
                        }
                        ChatViewAction::RequestImageOcr { key, msg, path } => {
                            let sname = self.active_session.as_ref().map(|s| s.display_name.clone()).unwrap_or_default();
                            self.ocr_texts.insert(key.clone(), "正在调用系统离线 OCR 识字...".into());
                            self.bridge.spawn_offline_ocr(
                                key,
                                msg.session_id,
                                sname,
                                msg.local_id,
                                msg.create_time,
                                msg.sender_name,
                                path,
                                ctx.clone(),
                            );
                        }
                        ChatViewAction::ApplyRuleFilterToggle => {
                            self.trigger_async_session_load(ctx);
                        }
                        ChatViewAction::RunSearch => {
                            if !self.search_query.trim().is_empty() {
                                self.search_hits = self
                                    .bridge
                                    .core
                                    .memory
                                    .search_episodic_evidence(&self.search_query, 35)
                                    .ok();
                            }
                        }
                        ChatViewAction::ClearSearch => self.search_hits = None,
                        ChatViewAction::JumpToPoster => {
                            if let Some(ref cur) = self.active_session {
                                if let Some(idx) = self.sessions.iter().position(|x| x.username == cur.username) {
                                    self.poster_session_idx = idx;
                                }
                            }
                            self.tab = NavTab::Poster;
                            self.request_studio_refresh(true, ctx);
                        }
                        ChatViewAction::JumpToVideo => {
                            if let Some(ref cur) = self.active_session {
                                if let Some(idx) = self.sessions.iter().position(|x| x.username == cur.username) {
                                    self.poster_session_idx = idx;
                                }
                            }
                            self.request_studio_refresh(false, ctx);
                            self.tab = NavTab::Video;
                        }
                        ChatViewAction::SendPhotoToVideo(path) => {
                            if let Some(ref cur) = self.active_session {
                                if let Some(idx) = self.sessions.iter().position(|x| x.username == cur.username) {
                                    self.poster_session_idx = idx;
                                }
                            }
                            self.video_pinned_photo = Some(path);
                            self.request_studio_refresh(false, ctx);
                            self.tab = NavTab::Video;
                        }
                        ChatViewAction::None => {}
                    }
                }
                NavTab::Monitor => {
                    Frame::NONE.inner_margin(Margin::symmetric(24, 22)).show(ui, |ui| {
                        let m_act = render_monitor_warehouse_view(
                            ui,
                            &pal,
                            &self.sessions,
                            &mut self.monitor_cfg,
                            &self.warehouse_stats,
                            &self.member_events,
                            self.http_api.is_running(),
                            &self.http_api.bind_addr,
                            self.syncing_warehouse,
                            &mut self.monitor_session_search,
                        );
                        self.handle_monitor_action(m_act, ctx);
                    });
                }
                NavTab::Ask => {
                    Frame::NONE.inner_margin(Margin::symmetric(28, 22)).show(ui, |ui| {
                        let act = render_ask_magpie_view(
                            ui,
                            &pal,
                            self.magpie.as_ref(),
                            &mut self.selected_model,
                            &mut self.question,
                            &mut self.auto_extract,
                            self.asking,
                            self.ask_result.as_ref(),
                        );
                        self.handle_studio_action(act, ctx);
                    });
                }
                NavTab::Poster => {
                    Frame::NONE.inner_margin(Margin::symmetric(24, 22)).show(ui, |ui| {
                        let act = render_poster_studio_view(
                            ui,
                            &pal,
                            &self.sessions,
                            &mut self.poster_session_idx,
                            &mut self.poster_session_search,
                            self.magpie.as_ref(),
                            &mut self.selected_model,
                            &mut self.poster_cfg,
                            &self.poster_dossier,
                            &mut self.poster_summary_draft,
                            self.generating_poster_ai,
                            self.poster_tex.as_ref(),
                            self.poster_size,
                            self.saved_poster_path.as_deref(),
                        );
                        self.handle_studio_action(act, ctx);
                    });
                }
                NavTab::Video => {
                    Frame::NONE.inner_margin(Margin::symmetric(24, 22)).show(ui, |ui| {
                        let v_act = render_video_studio_view(
                            ui,
                            &pal,
                            &self.sessions,
                            &mut self.poster_session_idx,
                            &mut self.poster_session_search,
                            &mut self.poster_cfg.time_scope,
                            &mut self.poster_cfg.sample_msg_count,
                            &self.poster_dossier,
                            self.magpie.as_ref(),
                            &mut self.selected_model,
                            &self.comfy_status,
                            &mut self.video_cfg,
                            &mut self.video_narration_draft,
                            &mut self.video_wan_prompt,
                            self.video_pinned_photo.as_ref(),
                            self.drafting_video_script,
                            self.rendering_video,
                            &self.video_progress,
                            self.importing_history,
                            &self.history_progress,
                            self.last_video_path.as_ref(),
                        );
                        self.handle_video_action(v_act, ctx);
                    });
                }
                NavTab::Memory => {
                    Frame::NONE.inner_margin(Margin::symmetric(24, 22)).show(ui, |ui| {
                        let act = render_memory_bento_view(
                            ui,
                            &pal,
                            &self.ram_stats,
                            &self.cog_stats,
                            &self.facts,
                            &mut self.budget_slider_mb,
                        );
                        self.handle_studio_action(act, ctx);
                    });
                }
            });
    }
}

impl TraceMemoNativeApp {
    fn handle_studio_action(&mut self, act: StudioAction, ctx: &egui::Context) {
        match act {
            StudioAction::None => {}
            StudioAction::SendAsk => {
                if !self.question.trim().is_empty() && !self.asking {
                    self.asking = true;
                    let m = (!self.selected_model.is_empty()).then(|| self.selected_model.clone());
                    self.bridge.spawn_ask(self.question.trim().to_string(), m, self.auto_extract, ctx.clone());
                }
            }
            StudioAction::JumpToSession(sid) => {
                if let Some(s) = self.sessions.iter().find(|x| x.username == sid).cloned() {
                    self.active_session = Some(s);
                    self.trigger_async_session_load(ctx);
                    self.search_hits = None;
                    self.tab = NavTab::Archive;
                }
            }
            StudioAction::SavePosterConfig => {
                self.poster_cfg.save(&self.bridge.core.app_data_dir);
                self.request_studio_refresh(true, ctx);
            }
            StudioAction::GenerateAiPosterSummary => {
                self.poster_cfg.save(&self.bridge.core.app_data_dir);
                if let Some(sess) = self.sessions.get(self.poster_session_idx).cloned() {
                    self.generating_poster_ai = true;
                    let m = (!self.selected_model.is_empty()).then(|| self.selected_model.clone());
                    self.bridge.spawn_ai_poster_summary(sess, self.poster_cfg.clone(), m, ctx.clone());
                }
            }
            StudioAction::JumpToVideoStudio => {
                self.request_studio_refresh(false, ctx);
                self.tab = NavTab::Video;
            }
            StudioAction::RenderPosterNow => self.request_studio_refresh(true, ctx),
            StudioAction::ExportPosterPng => {
                if !self.poster_png.is_empty() {
                    let out_dir = dirs::desktop_dir().unwrap_or_else(|| self.bridge.core.app_data_dir.clone());
                    let file_path = out_dir.join(format!("TraceMemo_日报_{}.png", chrono::Local::now().format("%Y%m%d_%H%M%S")));
                    if std::fs::write(&file_path, &self.poster_png).is_ok() {
                        self.saved_poster_path = Some(file_path.to_string_lossy().to_string());
                    }
                }
            }
            StudioAction::ApplyRamBudget(mb) => {
                self.bridge.core.ram.set_budget_mb(mb);
                self.refresh_memory_snapshot();
            }
            StudioAction::TrimRamCache => {
                self.bridge.core.ram.trim_all();
                self.media_cache.clear();
                self.media_lru.clear();
                self.poster_tex = None;
                self.poster_png.clear();
                self.refresh_memory_snapshot();
            }
            StudioAction::ClearWorkingMemory => {
                self.bridge.core.memory.working.clear();
                self.refresh_memory_snapshot();
            }
            StudioAction::TogglePinFact(id) => {
                let _ = self.bridge.core.memory.toggle_pin_fact(id);
                self.refresh_memory_snapshot();
            }
            StudioAction::DeleteFact(id) => {
                let _ = self.bridge.core.memory.delete_fact(id);
                self.refresh_memory_snapshot();
            }
            StudioAction::ConnectAccount { acc, restart_wechat, manual_key } => {
                self.connecting = true;
                self.toast = "正在准备挂载微信主进程...".into();
                self.bridge.spawn_connect_account(acc, restart_wechat, manual_key, ctx.clone());
            }
            StudioAction::RescanAccounts(custom) => {
                self.bridge.spawn_rescan(Some(custom), ctx.clone());
            }
        }
    }

    fn handle_monitor_action(&mut self, act: MonitorAction, ctx: &egui::Context) {
        match act {
            MonitorAction::None => {}
            MonitorAction::SaveConfig => {
                let _ = self.monitor_cfg.save(&self.bridge.core.app_data_dir);
                if self.apply_filter_in_chat {
                    self.trigger_async_session_load(ctx);
                }
            }
            MonitorAction::SyncNow => {
                if !self.syncing_warehouse {
                    self.syncing_warehouse = true;
                    self.last_auto_sync_at = Instant::now();
                    self.bridge.spawn_sync_warehouse(self.monitor_cfg.clone(), self.sessions.clone(), ctx.clone());
                }
            }
            MonitorAction::OpenDbFolder => {
                let _ = std::process::Command::new("explorer")
                    .arg("/select,")
                    .arg(&self.bridge.core.warehouse.db_path)
                    .spawn();
            }
            MonitorAction::ToggleHttpApi => {
                if self.http_api.is_running() {
                    self.http_api.stop();
                    self.toast = "已关闭本地 HTTP 数据网关".into();
                } else if let Err(e) = self.http_api.start(&self.bridge.rt, std::sync::Arc::clone(&self.bridge.core)) {
                    self.toast = format!("启动网关失败: {e}");
                } else {
                    self.toast = format!("本地 HTTP 网关已启动: http://{}/api/status", self.http_api.bind_addr);
                }
            }
            MonitorAction::ExportMembersCsv => {
                if let Some(ref cur) = self.active_session {
                    let out_dir = dirs::desktop_dir().unwrap_or_else(|| self.bridge.core.app_data_dir.clone());
                    let safe_name: String = cur.display_name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).take(24).collect();
                    let list_to_export = if self.drawer_sub_tab == DrawerSubTab::SilentList {
                        &self.group_analytics.silent_members
                    } else {
                        &self.group_members
                    };
                    let tag = if self.drawer_sub_tab == DrawerSubTab::SilentList { "潜水成员" } else { "群成员名录" };
                    let path = out_dir.join(format!("{tag}_{safe_name}_{}.csv", chrono::Local::now().format("%Y%m%d_%H%M%S")));
                    if export_members_csv(&path, &cur.display_name, list_to_export).is_ok() {
                        self.member_export_hint = Some(format!("已导出至桌面: {}", path.file_name().unwrap_or_default().to_string_lossy()));
                    }
                }
            }
            MonitorAction::ArchiveCurrentMembers => {
                if let Some(ref cur) = self.active_session {
                    if let Ok(st) = self.bridge.core.warehouse.archive_group_members(&cur.username, &cur.display_name, &self.group_members) {
                        self.warehouse_stats = st;
                        self.member_export_hint = Some(format!("已将 {} 名群成员写入 wechat_archive.sqlite", self.group_members.len()));
                    }
                }
            }
            MonitorAction::CloseMembersDrawer => {
                self.show_members_drawer = false;
            }
        }
    }

    fn handle_video_action(&mut self, act: VideoViewAction, ctx: &egui::Context) {
        match act {
            VideoViewAction::None => {}
            VideoViewAction::RefreshComfyStatus => {
                self.bridge.spawn_probe_comfy(self.video_cfg.comfy_url.clone(), ctx.clone());
            }
            VideoViewAction::SelectSessionChanged => {
                self.poster_cfg.save(&self.bridge.core.app_data_dir);
                self.request_studio_refresh(false, ctx);
            }
            VideoViewAction::ImportHistory(all) => {
                if self.importing_history { return; }
                let session = self.sessions.get(self.poster_session_idx).cloned();
                if !all && session.is_none() { return; }
                self.importing_history = true;
                self.history_progress = "正在读取微信历史分片…".into();
                self.bridge.spawn_import_history(if all { None } else { session }, ctx.clone());
            }
            VideoViewAction::IndexVehiclePhotos => {
                if self.importing_history || self.rendering_video { return; }
                if let Some(session) = self.sessions.get(self.poster_session_idx).cloned() {
                    self.importing_history = true;
                    self.history_progress = "正在核验所选范围内的车源照片…".into();
                    self.bridge.spawn_index_vehicle_photos(session, self.poster_cfg.clone(), ctx.clone());
                }
            }
            VideoViewAction::SaveVideoConfig => {
                self.video_cfg.save(&self.bridge.core.app_data_dir);
            }
            VideoViewAction::ClearPinnedPhoto => {
                self.video_pinned_photo = None;
            }
            VideoViewAction::DraftScriptWithMagpie => {
                if let Some(sess) = self.sessions.get(self.poster_session_idx).cloned() {
                    self.drafting_video_script = true;
                    let m = (!self.selected_model.is_empty()).then(|| self.selected_model.clone());
                    self.bridge.spawn_draft_video_script(
                        sess,
                        self.poster_cfg.clone(),
                        self.poster_summary_draft.clone(),
                        m,
                        ctx.clone(),
                    );
                }
            }
            VideoViewAction::StartRenderVideo => {
                self.video_cfg.save(&self.bridge.core.app_data_dir);
                if let Some(sess) = self.sessions.get(self.poster_session_idx).cloned() {
                    self.rendering_video = true;
                    self.video_progress = "正在初始化视频合成任务...".into();
                    let m = (!self.selected_model.is_empty()).then(|| self.selected_model.clone());
                    self.bridge.spawn_render_group_video(
                        sess,
                        self.poster_cfg.clone(),
                        self.video_cfg.clone(),
                        self.video_narration_draft.clone(),
                        self.video_wan_prompt.clone(),
                        self.video_pinned_photo.clone(),
                        m,
                        ctx.clone(),
                    );
                }
            }
            VideoViewAction::OpenVideoFile(path) => {
                let _ = std::process::Command::new("explorer").arg(&path).spawn();
            }
        }
    }
}

#[cfg(windows)]
mod win_guard {
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(lpClassName: *const u16, lpWindowName: *const u16) -> isize;
        fn IsWindowVisible(hWnd: isize) -> i32;
        fn ShowWindow(hWnd: isize, nCmdShow: i32) -> i32;
        fn SetForegroundWindow(hWnd: isize) -> i32;
        fn MessageBoxW(hWnd: isize, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 若桌面上已有可见的「会迹 HuiTrail」窗口，直接将其恢复并置顶唤醒
    pub fn focus_existing_window() -> bool {
        let title = wide("会迹 HuiTrail");
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
            if hwnd != 0 && IsWindowVisible(hwnd) != 0 {
                ShowWindow(hwnd, 9); // SW_RESTORE
                SetForegroundWindow(hwnd);
                return true;
            }
        }
        false
    }

    pub fn alert_error(msg: &str) {
        let text = wide(msg);
        let cap = wide("会迹 HuiTrail 启动提示");
        unsafe {
            MessageBoxW(0, text.as_ptr(), cap.as_ptr(), 0x10);
        }
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    if win_guard::focus_existing_window() {
        return Ok(());
    }

    let bridge = match BackendBridge::initialize() {
        Ok(b) => b,
        Err(e) => {
            let err_msg = format!("初始化 TraceMemo 核心失败：\n{e:#}");
            if let Some(dir) = dirs::data_local_dir() {
                let _ = std::fs::write(dir.join("HuiTrail").join("startup_error.log"), &err_msg);
            }
            #[cfg(windows)]
            win_guard::alert_error(&err_msg);
            return Ok(());
        }
    };

    let icon_rgba = include_bytes!(concat!(env!("OUT_DIR"), "/window_icon_64.rgba")).to_vec();
    let app_icon = egui::IconData {
        rgba: icon_rgba,
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("会迹 HuiTrail")
            .with_icon(std::sync::Arc::new(app_icon))
            .with_inner_size([1240.0, 810.0])
            .with_min_inner_size([940.0, 640.0]),
        ..Default::default()
    };
    let res = eframe::run_native(
        "TraceMemo",
        options,
        Box::new(move |cc| Ok(Box::new(TraceMemoNativeApp::new(cc, bridge)))),
    );
    if let Err(ref e) = res {
        let err_msg = format!("图形界面启动失败：\n{e}");
        #[cfg(windows)]
        win_guard::alert_error(&err_msg);
    }
    res
}
