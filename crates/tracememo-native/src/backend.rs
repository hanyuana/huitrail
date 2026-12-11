use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use tokio::runtime::Runtime;
use tracememo_core::discovery::{discover_accounts_in_root, discover_xwechat_roots};
use tracememo_core::key_store::DpapiKeyVault;
use tracememo_core::wcdb_ffi::WcdbConnection;
use tracememo_core::{
    compute_group_analytics, ArchiveWarehouse, ArchiveWarehouseStats, ChatMessage,
    GroupAnalyticsSummary, GroupMemberProfile, MessageFilterRules, MonitorConfig, SessionSummary,
    WechatAccountCandidate,
};
use tracememo_magpie::{AskWechatResponse, MagpieGatewayClient, MagpieStatus};
use tracememo_memory::{CognitiveMemoryStore, RamGovernor};

pub enum SourceMode {
    Disconnected,
    Live(Arc<WcdbConnection>),
}

pub struct DecodedMediaThumb {
    pub color_image: eframe::egui::ColorImage,
    pub display_size: [f32; 2],
    pub full_file_path: PathBuf,
    pub is_sticker: bool,
}

pub enum BgEvent {
    AccountsScanned(Vec<WechatAccountCandidate>),
    Connected {
        title: String,
        sessions: Vec<SessionSummary>,
    },
    SessionDataLoaded {
        req_id: u64,
        session_id: String,
        messages: Vec<ChatMessage>,
        members: Vec<GroupMemberProfile>,
        analytics: GroupAnalyticsSummary,
    },
    ConnectFailed(String),
    MagpieUpdated(MagpieStatus),
    AskFinished(Result<AskWechatResponse, String>),
    PosterSummaryReady(Result<String, String>),
    StudioRefreshed {
        dossier: crate::group_intel::GroupIntelDossier,
        rendered: Option<crate::poster::RenderedPoster>,
    },
    MediaReady {
        key: String,
        media: Option<DecodedMediaThumb>,
    },
    OcrFinished {
        key: String,
        result: Result<String, String>,
    },
    ComfyProbed(crate::video_studio::ComfyProbeStatus),
    VideoScriptReady(Result<(String, String), String>),
    VideoProgress(String),
    VideoFinished(Result<PathBuf, String>),
    HistoryProgress(String),
    HistoryFinished(Result<String, String>),
    WarehouseSynced(Result<ArchiveWarehouseStats, String>),
    Toast(String),
}

pub struct SharedCore {
    pub resource_root: PathBuf,
    pub app_data_dir: PathBuf,
    pub vault: DpapiKeyVault,
    pub warehouse: ArchiveWarehouse,
    pub ram: RamGovernor,
    pub memory: CognitiveMemoryStore,
    pub magpie: MagpieGatewayClient,
    pub mode: RwLock<SourceMode>,
    pub ingested_watermarks: RwLock<std::collections::HashMap<String, i64>>,
}

pub struct BackendBridge {
    pub core: Arc<SharedCore>,
    pub rt: Runtime,
    pub tx: Sender<BgEvent>,
    pub rx: Receiver<BgEvent>,
}

impl BackendBridge {
    pub fn initialize() -> anyhow::Result<Self> {
        let app_data_dir = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("HuiTrail");
        std::fs::create_dir_all(&app_data_dir)?;
        let resource_root = locate_resources();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;

        let vault = DpapiKeyVault::new(&app_data_dir)?;
        let warehouse = ArchiveWarehouse::open(&app_data_dir)?;
        let ram = RamGovernor::new(64);
        let primary_redb = app_data_dir.join("cognitive_memory.redb");
        let memory = match CognitiveMemoryStore::open(&primary_redb) {
            Ok(m) => {
                // 顺手清理历史残留的临时副本
                if let Ok(rd) = std::fs::read_dir(&app_data_dir) {
                    for ent in rd.flatten() {
                        let name = ent.file_name().to_string_lossy().to_string();
                        if name.starts_with("cognitive_memory_") && name.ends_with(".redb") {
                            let _ = std::fs::remove_file(ent.path());
                        }
                    }
                }
                m
            }
            Err(_) => {
                // 若主 redb 被后台残留进程或并发双击锁住，自动复制并降级到独立进程库，杜绝闪退！
                let fallback_redb = app_data_dir.join(format!("cognitive_memory_{}.redb", std::process::id()));
                let _ = std::fs::copy(&primary_redb, &fallback_redb);
                CognitiveMemoryStore::open(&fallback_redb)?
            }
        };
        purge_legacy_demo_entries(&memory);
        let magpie = MagpieGatewayClient::new();

        let core = Arc::new(SharedCore {
            resource_root,
            app_data_dir,
            vault,
            warehouse,
            ram,
            memory,
            magpie,
            mode: RwLock::new(SourceMode::Disconnected),
            ingested_watermarks: RwLock::new(std::collections::HashMap::new()),
        });

        let (tx, rx) = mpsc::channel();
        Ok(Self { core, rt, tx, rx })
    }

    pub fn load_messages(&self, session_id: &str, session_name: &str) -> Vec<ChatMessage> {
        self.load_messages_with_limit(session_id, session_name, 1000, None)
    }

    pub fn load_messages_with_limit(
        &self,
        session_id: &str,
        session_name: &str,
        limit: usize,
        filters: Option<&MessageFilterRules>,
    ) -> Vec<ChatMessage> {
        let key = format!("msg:{session_id}:{limit}");
        let raw_msgs = if let Some(cached) = self.core.ram.get_message_page(&key) {
            cached
        } else {
            let fetched = match &*self.core.mode.read() {
                SourceMode::Disconnected => return Vec::new(),
                SourceMode::Live(conn) => conn.fetch_messages_bounded(session_id, limit).unwrap_or_default(),
            };
            if !fetched.is_empty() {
                let last_id = fetched.last().map(|m| m.local_id).unwrap_or(0);
                self.core.ram.put_message_page(key, &fetched);
                let already = self.core.ingested_watermarks.read().get(session_id).copied().unwrap_or(-1);
                if last_id != already {
                    self.core.ingested_watermarks.write().insert(session_id.to_string(), last_id);
                    let _ = self.core.memory.ingest_session_messages(session_id, session_name, &fetched);
                }
            }
            fetched
        };
        match filters {
            Some(f) => raw_msgs.into_iter().filter(|m| f.should_keep(m)).collect(),
            None => raw_msgs,
        }
    }

    pub fn spawn_load_session(
        &self,
        req_id: u64,
        session_id: String,
        session_name: String,
        limit: usize,
        filters: Option<MessageFilterRules>,
        need_members: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let sid_cl = session_id.clone();
            let (messages, members, analytics) = tokio::task::spawn_blocking(move || {
                let key = format!("msg:{sid_cl}:{limit}");
                let raw_msgs = if let Some(cached) = core.ram.get_message_page(&key) {
                    cached
                } else {
                    let fetched = match &*core.mode.read() {
                        SourceMode::Disconnected => Vec::new(),
                        SourceMode::Live(conn) => conn.fetch_messages_bounded(&sid_cl, limit).unwrap_or_default(),
                    };
                    if !fetched.is_empty() {
                        let last_id = fetched.last().map(|m| m.local_id).unwrap_or(0);
                        core.ram.put_message_page(key, &fetched);
                        let already = core.ingested_watermarks.read().get(&sid_cl).copied().unwrap_or(-1);
                        if last_id != already {
                            core.ingested_watermarks.write().insert(sid_cl.clone(), last_id);
                            let _ = core.memory.ingest_session_messages(&sid_cl, &session_name, &fetched);
                        }
                    }
                    fetched
                };
                let msgs: Vec<ChatMessage> = match filters {
                    Some(ref f) => raw_msgs.into_iter().filter(|m| f.should_keep(m)).collect(),
                    None => raw_msgs,
                };
                let members = if need_members && sid_cl.ends_with("@chatroom") {
                    match &*core.mode.read() {
                        SourceMode::Live(conn) => conn.fetch_group_members(&sid_cl).unwrap_or_default(),
                        SourceMode::Disconnected => Vec::new(),
                    }
                } else {
                    Vec::new()
                };
                let analytics = if !members.is_empty() {
                    compute_group_analytics(&msgs, &members)
                } else {
                    GroupAnalyticsSummary::default()
                };
                (msgs, members, analytics)
            })
            .await
            .unwrap_or_default();

            let _ = tx.send(BgEvent::SessionDataLoaded {
                req_id,
                session_id,
                messages,
                members,
                analytics,
            });
            ctx.request_repaint();
        });
    }

    pub fn load_group_members(&self, chatroom_id: &str) -> Vec<GroupMemberProfile> {
        match &*self.core.mode.read() {
            SourceMode::Disconnected => Vec::new(),
            SourceMode::Live(conn) => conn.fetch_group_members(chatroom_id).unwrap_or_default(),
        }
    }

    pub fn spawn_import_history(&self, session: Option<SessionSummary>, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let result = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(conn) => Arc::clone(conn),
                    SourceMode::Disconnected => anyhow::bail!("请先连接微信数据库"),
                };
                conn.refresh_history_catalog()?;
                let sessions = match session { Some(s) => vec![s], None => conn.fetch_sessions()? };
                let mut total = 0;
                for (index, session) in sessions.iter().enumerate() {
                    let report = |count| {
                        let _ = progress_tx.send(BgEvent::HistoryProgress(format!(
                            "归档 {}/{} · {} · 已读 {} 条", index + 1, sessions.len(), session.display_name, count
                        )));
                        progress_ctx.request_repaint();
                    };
                    report(0);
                    total += core.warehouse.import_studio_history(&conn, &session.username, report)
                        .map_err(|error| anyhow::anyhow!("{}：{error:#}", session.display_name))?;
                }
                Ok(format!("归档完成 · {} 个会话 · {} 条消息", sessions.len(), total))
            }).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(BgEvent::HistoryFinished(result));
            ctx.request_repaint();
        });
    }

    pub fn spawn_index_vehicle_photos(
        &self, session: SessionSummary, cfg: crate::poster::PosterSummaryConfig,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(conn) => Arc::clone(conn),
                    SourceMode::Disconnected => anyhow::bail!("请先连接微信数据库"),
                };
                anyhow::ensure!(session.is_group, "请选择群聊车源");
                let (_, mut dossier) = load_scoped_dossier_blocking(&core, &session, &cfg);
                let work = crate::explainer_video::WorkDir::create(&core.app_data_dir)?;
                let stats = select_blackboard_photos(
                    &conn, &mut dossier.featured_listings, &work.0,
                    &core.app_data_dir.join("studio-vehicle-photos-v1"), true,
                )?;
                let count = publish_cheji_feed(&core.warehouse, &conn, &session, &dossier)?;
                Ok(format!("{} · {} · {stats} · 已保存快照 {} 条", session.display_name, dossier.scope_label, count))
            }).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
            let _ = tx.send(BgEvent::HistoryFinished(result));
            ctx.request_repaint();
        });
    }

    pub fn spawn_sync_warehouse(
        &self,
        cfg: MonitorConfig,
        sessions: Vec<SessionSummary>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                let conn = match &*core.mode.read() {
                    SourceMode::Live(c) => Arc::clone(c),
                    SourceMode::Disconnected => anyhow::bail!("数据库尚未连接"),
                };
                let (st, batches) = core.warehouse.sync_watched(&conn, &cfg, &sessions)?;
                for (sid, sname, msgs) in batches {
                    let _ = core.memory.ingest_session_messages(&sid, &sname, &msgs);
                }
                Ok(st)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("后台同步异常: {e}")))
            .map_err(|e| e.to_string());

            let _ = tx.send(BgEvent::WarehouseSynced(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_offline_ocr(
        &self,
        key: String,
        session_id: String,
        session_name: String,
        local_id: i64,
        create_time: i64,
        sender_name: String,
        img_path: PathBuf,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || crate::services_ext::run_windows_offline_ocr(&img_path))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("OCR 线程异常: {e}")))
                .map_err(|e| e.to_string());

            if let Ok(ref text) = res {
                if !text.trim().is_empty() {
                    // 将识别出的图片文字写入本地情景记忆索引，使跨群搜索和 AI 问答可直接搜到图中文字
                    let synthetic = ChatMessage {
                        local_id,
                        server_id: None,
                        session_id: session_id.clone(),
                        create_time,
                        is_self: false,
                        message_type: 1,
                        sender_id: sender_name.clone(),
                        sender_name,
                        raw_content: format!("[图片OCR文字] {text}"),
                        parsed: tracememo_core::ParsedMessageBody::Text {
                            text: format!("[图片文字] {}", text.replace('\n', " ")),
                        },
                    };
                    let _ = core.memory.ingest_session_messages(
                        &format!("{session_id}#ocr_{local_id}"),
                        &format!("{session_name} (图片识字)"),
                        &[synthetic],
                    );
                }
            }
            let _ = tx.send(BgEvent::OcrFinished { key, result: res });
            ctx.request_repaint();
        });
    }

    pub fn export_session_file(
        &self,
        fmt: &str,
        session_name: &str,
        messages: &[ChatMessage],
    ) -> anyhow::Result<PathBuf> {
        let out_dir = dirs::desktop_dir().unwrap_or_else(|| self.core.app_data_dir.clone());
        let safe: String = session_name
            .chars()
            .filter(|c| !r#"\/:*?"<>|"#.contains(*c))
            .take(24)
            .collect();
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let path = out_dir.join(format!("聊天记录_{safe}_{stamp}.{fmt}"));
        let guard = self.core.mode.read();
        let conn = match &*guard {
            SourceMode::Live(c) => Some(c.as_ref()),
            SourceMode::Disconnected => None,
        };
        match fmt {
            "html" => tracememo_core::export_messages_html(&path, session_name, messages)?,
            "jsonl" => tracememo_core::export_messages_jsonl(&path, session_name, messages, conn)?,
            _ => tracememo_core::export_messages_csv(&path, session_name, messages, conn)?,
        }
        Ok(path)
    }

    pub fn spawn_rescan(&self, custom_root: Option<String>, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let roots = match custom_root.filter(|s| !s.trim().is_empty()) {
                Some(s) => vec![PathBuf::from(s.trim())],
                None => discover_xwechat_roots(),
            };
            let mut accounts = Vec::new();
            for r in &roots {
                accounts.extend(discover_accounts_in_root(r, &core.vault));
            }
            let _ = tx.send(BgEvent::AccountsScanned(accounts));
            ctx.request_repaint();
        });
    }

    pub fn spawn_startup_probe(&self, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let _ = tokio::task::spawn_blocking(crate::poster::shared_svg_fontdb);
            let mp = core.magpie.inspect_status().await;
            let _ = tx.send(BgEvent::MagpieUpdated(mp));

            let roots = discover_xwechat_roots();
            let mut accounts = Vec::new();
            for r in &roots {
                accounts.extend(discover_accounts_in_root(r, &core.vault));
            }
            let all_keys = core.vault.all_saved_keys();
            for acc in &mut accounts {
                if !acc.has_session_db {
                    continue;
                }
                let root_path = PathBuf::from(&acc.account_root);
                let mut candidate_keys = Vec::new();
                if let Ok(Some(k)) = core.vault.load_key(&root_path) {
                    candidate_keys.push(k);
                }
                for k in &all_keys {
                    if !candidate_keys.contains(k) {
                        candidate_keys.push(k.clone());
                    }
                }
                for key in candidate_keys {
                    if let Ok(conn) = WcdbConnection::open(&core.resource_root, &root_path, &key) {
                        let _ = core.vault.save_key(&root_path, &key);
                        acc.has_saved_db_key = true;
                        if let Ok(sessions) = conn.fetch_sessions() {
                            let title = acc
                                .nickname
                                .clone()
                                .or_else(|| acc.wxid.clone())
                                .unwrap_or_else(|| acc.directory_name.clone());
                            core.ram.trim_all();
                            core.ram.cache_sessions(sessions.clone());
                            *core.mode.write() = SourceMode::Live(Arc::new(conn));
                            let _ = tx.send(BgEvent::Connected { title, sessions });
                            let _ = tx.send(BgEvent::AccountsScanned(accounts));
                            ctx.request_repaint();
                            return;
                        }
                    }
                }
            }
            let _ = tx.send(BgEvent::AccountsScanned(accounts));
            ctx.request_repaint();
        });
    }

    pub fn spawn_connect_account(
        &self,
        acc: WechatAccountCandidate,
        _restart_wechat: bool,
        manual_key: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let root = PathBuf::from(&acc.account_root);
            if let Some(mk) = manual_key.filter(|s| !s.trim().is_empty()) {
                if let Err(e) = core.vault.save_key(&root, &mk) {
                    let _ = tx.send(BgEvent::ConnectFailed(format!("手动密钥校验失败: {e}")));
                    ctx.request_repaint();
                    return;
                }
            } else if !core.vault.has_key(&root) {
                let _ = tx.send(BgEvent::ConnectFailed("请填入已获授权的数据库密钥。".into()));
                ctx.request_repaint();
                return;
            }

            match core.vault.load_key(&root).and_then(|k| {
                let key = k.ok_or_else(|| anyhow::anyhow!("尚未保存数据库密钥"))?;
                let conn = WcdbConnection::open(&core.resource_root, &root, &key)?;
                let sessions = conn.fetch_sessions()?;
                Ok((conn, sessions))
            }) {
                Ok((conn, sessions)) => {
                    let title = acc.nickname.or(acc.wxid).unwrap_or(acc.directory_name);
                    core.ram.trim_all();
                    core.ram.cache_sessions(sessions.clone());
                    *core.mode.write() = SourceMode::Live(Arc::new(conn));
                    let _ = tx.send(BgEvent::Connected { title, sessions });
                }
                Err(e) => {
                    let _ = tx.send(BgEvent::ConnectFailed(format!("打开数据库失败: {e}")));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn spawn_ask(&self, q: String, model: Option<String>, extract: bool, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = core.magpie.ask_with_memory(&core.memory, &q, model.as_deref(), extract).await.map_err(|e| e.to_string());
            if res.is_ok() {
                let _ = tx.send(BgEvent::MagpieUpdated(core.magpie.inspect_status().await));
            }
            let _ = tx.send(BgEvent::AskFinished(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_refresh_studio(
        &self,
        sess: SessionSummary,
        cfg: crate::poster::PosterSummaryConfig,
        summary_draft: String,
        need_poster_render: bool,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let out = tokio::task::spawn_blocking(move || {
                let (scoped_msgs, dossier) = load_scoped_dossier_blocking(&core, &sess, &cfg);
                let rendered = if need_poster_render {
                    crate::poster::render_poster_on_demand(
                        &sess.display_name,
                        &scoped_msgs,
                        &dossier,
                        &summary_draft,
                        &cfg,
                    )
                    .ok()
                } else {
                    None
                };
                (dossier, rendered)
            })
            .await;
            if let Ok((dossier, rendered)) = out {
                let _ = tx.send(BgEvent::StudioRefreshed { dossier, rendered });
                ctx.request_repaint();
            }
        });
    }

    pub fn spawn_ai_poster_summary(
        &self,
        sess: SessionSummary,
        cfg: crate::poster::PosterSummaryConfig,
        model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let core_cl = Arc::clone(&core);
            let sess_cl = sess.clone();
            let cfg_cl = cfg.clone();
            let prep = tokio::task::spawn_blocking(move || {
                let (scoped_msgs, dossier) = load_scoped_dossier_blocking(&core_cl, &sess_cl, &cfg_cl);
                let transcript = crate::group_intel::build_compressed_transcript(&scoped_msgs, 46_000);
                let prompt = cfg_cl.build_ai_prompt(&sess_cl.display_name, &dossier, &transcript);
                let sys = cfg_cl.system_persona().to_string();
                (dossier, sys, prompt)
            })
            .await;
            let Ok((dossier, sys, prompt)) = prep else { return };
            let _ = tx.send(BgEvent::StudioRefreshed { dossier, rendered: None });
            let res = core
                .magpie
                .complete_direct(&sys, &prompt, model.as_deref(), 0.35)
                .await
                .map(|(ans, _)| ans)
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::PosterSummaryReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_probe_comfy(&self, comfy_url: String, ctx: eframe::egui::Context) {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let st = crate::video_studio::probe_comfy_status(&comfy_url).await;
            let _ = tx.send(BgEvent::ComfyProbed(st));
            ctx.request_repaint();
        });
    }

    pub fn spawn_draft_video_script(
        &self,
        sess: SessionSummary,
        poster_cfg: crate::poster::PosterSummaryConfig,
        summary_hint: String,
        model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let core_cl = Arc::clone(&core);
            let sess_cl = sess.clone();
            let Ok((_, dossier)) = tokio::task::spawn_blocking(move || {
                load_scoped_dossier_blocking(&core_cl, &sess_cl, &poster_cfg)
            }).await else { return };
            let dossier_text = dossier.format_for_llm();
            let _ = tx.send(BgEvent::StudioRefreshed { dossier, rendered: None });
            let sys = "你是懂车帝/抖音百万粉短视频主编。请只输出纯 JSON：{\"narration\":\"分点口播稿预览（片头盘点总台数与发车王 + 逐台亮点解说）\",\"wan_prompt\":\"50词英文抽象流光暗金展厅光影背景提示词，严禁画具体汽车或文字\"}";
            let usr = format!("群聊：《{}》\n\n{dossier_text}\n\n纪要参考：\n{summary_hint}\n\n请直接输出 JSON：", sess.display_name);
            let res = core
                .magpie
                .complete_direct(sys, &usr, model.as_deref(), 0.4)
                .await
                .map(|(raw, _)| parse_script_json(&raw))
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::VideoScriptReady(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_load_media(&self, key: String, msg: ChatMessage, ctx: eframe::egui::Context) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let is_sticker = matches!(msg.parsed, tracememo_core::ParsedMessageBody::Sticker { .. });
            let conn_opt = match &*core.mode.read() {
                SourceMode::Live(c) => Some(Arc::clone(c)),
                SourceMode::Disconnected => None,
            };
            let Some(conn) = conn_opt else {
                let _ = tx.send(BgEvent::MediaReady { key, media: None });
                return;
            };

            let cache_dir = core.app_data_dir.join("media-preview");
            let _ = std::fs::create_dir_all(&cache_dir);
            let safe_stem: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();

            // 1) 优先从本地解密原图、缩略图或定位群聊原片视频（后台阻塞线程池）
            let conn_cl = Arc::clone(&conn);
            let msg_cl = msg.clone();
            let (mut thumb_bytes, full_bytes, video_mp4_path, sticker_url) = tokio::task::spawn_blocking(move || {
                if matches!(msg_cl.parsed, tracememo_core::ParsedMessageBody::Video { .. }) {
                    let (mp4, th) = conn_cl.resolve_message_video_files(&msg_cl);
                    let tb = th.and_then(|p| std::fs::read(p).ok());
                    return (tb, None, mp4, None);
                }
                let thumb = conn_cl.load_message_media_bytes(&msg_cl, true);
                let full = if !is_sticker {
                    conn_cl.load_message_media_bytes(&msg_cl, false)
                } else {
                    None
                };
                let url = match &msg_cl.parsed {
                    tracememo_core::ParsedMessageBody::Sticker { md5, url } => url
                        .clone()
                        .filter(|u| u.starts_with("http"))
                        .or_else(|| md5.as_deref().and_then(|m| conn_cl.lookup_emoticon_url(m))),
                    _ => None,
                };
                (thumb, full, None, url)
            })
            .await
            .unwrap_or((None, None, None, None));

            // 2) 若本地无缓存且为公开 CDN 表情包，按需拉取静态预览
            if thumb_bytes.is_none() {
                if let Some(url) = sticker_url {
                    if let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(8)).build() {
                        if let Ok(resp) = client
                            .get(&url)
                            .header("User-Agent", "Mozilla/5.0 MicroMessenger")
                            .header("Referer", "https://weixin.qq.com/")
                            .send()
                            .await
                        {
                            if resp.status().is_success() {
                                if let Ok(b) = resp.bytes().await {
                                    thumb_bytes = Some(b.to_vec());
                                }
                            }
                        }
                    }
                }
            }

            let media = thumb_bytes.and_then(|bytes| {
                let full_path = if let Some(mp4) = video_mp4_path {
                    mp4
                } else {
                    let save_bytes = full_bytes.as_deref().unwrap_or(&bytes);
                    let ext = detect_img_ext(save_bytes);
                    let fp = cache_dir.join(format!("{safe_stem}.{ext}"));
                    if !fp.is_file() {
                        let _ = std::fs::write(&fp, save_bytes);
                    }
                    fp
                };
                decode_to_egui_thumb(&bytes, is_sticker, full_path)
            });

            let _ = tx.send(BgEvent::MediaReady { key, media });
            ctx.request_repaint();
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_render_group_video(
        &self,
        sess: SessionSummary,
        poster_cfg: crate::poster::PosterSummaryConfig,
        cfg: crate::video_studio::VideoStudioConfig,
        narration_draft: String,
        wan_prompt_draft: String,
        pinned_photo: Option<PathBuf>,
        model: Option<String>,
        ctx: eframe::egui::Context,
    ) {
        let core = Arc::clone(&self.core);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let core_cl = Arc::clone(&core);
            let sess_cl = sess.clone();
            let Ok((_, dossier)) = tokio::task::spawn_blocking(move || {
                load_scoped_dossier_blocking(&core_cl, &sess_cl, &poster_cfg)
            }).await else { return };
            let _ = tx.send(BgEvent::StudioRefreshed { dossier: dossier.clone(), rendered: None });
            let res = run_full_video_pipeline(
                core,
                tx.clone(),
                ctx.clone(),
                sess.display_name,
                dossier,
                cfg,
                narration_draft,
                wan_prompt_draft,
                pinned_photo,
                model,
            )
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::VideoFinished(res));
            ctx.request_repaint();
        });
    }
}

fn detect_img_ext(b: &[u8]) -> &'static str {
    if b.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "png"
    } else if b.starts_with(b"GIF8") {
        "gif"
    } else if b.starts_with(b"RIFF") {
        "webp"
    } else {
        "jpg"
    }
}

fn decode_to_egui_thumb(bytes: &[u8], is_sticker: bool, full_file_path: PathBuf) -> Option<DecodedMediaThumb> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let orig_w = dyn_img.width().max(1);
    let orig_h = dyn_img.height().max(1);
    let max_px = if is_sticker { 128u32 } else { 240u32 };
    let scaled = if orig_w > max_px || orig_h > max_px {
        dyn_img.thumbnail(max_px, max_px)
    } else {
        dyn_img
    };
    let rgba = scaled.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let color_image = eframe::egui::ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());

    let max_ui_w = if is_sticker { 108.0_f32 } else { 216.0_f32 };
    let max_ui_h = if is_sticker { 108.0_f32 } else { 220.0_f32 };
    let scale = (max_ui_w / orig_w as f32).min(max_ui_h / orig_h as f32).min(1.0);
    let disp_w = (orig_w as f32 * scale).clamp(52.0, max_ui_w);
    let disp_h = (orig_h as f32 * scale).clamp(52.0, max_ui_h);

    Some(DecodedMediaThumb {
        color_image,
        display_size: [disp_w, disp_h],
        full_file_path,
        is_sticker,
    })
}

fn purge_legacy_demo_entries(memory: &CognitiveMemoryStore) {
    for demo_sid in ["48291038471@chatroom", "wxid_linwei_pm", "59102837465@chatroom"] {
        let _ = memory.ingest_session_messages(demo_sid, "", &[]);
    }
    if let Ok(facts) = memory.list_facts() {
        for f in facts {
            if matches!(f.source_session_id.as_str(), "48291038471@chatroom" | "wxid_linwei_pm" | "59102837465@chatroom") {
                let _ = memory.delete_fact(f.id);
            }
        }
    }
}

fn locate_resources() -> PathBuf {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.join("resources"));
            if let Some(gp) = p.parent().and_then(|x| x.parent()) {
                dirs.push(gp.join("resources"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("resources"));
    }
    dirs.into_iter()
        .find(|p| p.join("wcdb").is_dir() || p.join("key").is_dir())
        .unwrap_or_else(|| PathBuf::from("resources"))
}

fn parse_script_json(raw: &str) -> (String, String) {
    let default_bg = "Abstract dark luxury studio architecture with flowing golden and emerald volumetric light beams, sleek dark glass floor reflections, smooth slow camera motion, minimalist, 4k";
    let start = raw.find('{').unwrap_or(0);
    let end = raw.rfind('}').map(|i| i + 1).unwrap_or(raw.len());
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw[start..end]) {
        let nar = v.get("narration").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        let wp = v.get("wan_prompt").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        if !nar.is_empty() {
            return (nar, if wp.is_empty() { default_bg.into() } else { wp });
        }
    }
    (raw.trim().to_string(), default_bg.into())
}

fn load_blackboard_photo(
    conn: &WcdbConnection,
    message: &ChatMessage,
    preview: bool,
) -> Option<image::DynamicImage> {
    let bytes = conn.load_message_media_bytes(message, preview)?;
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format().ok()?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut photo = image::DynamicImage::from_decoder(decoder).ok()?;
    photo.apply_orientation(orientation);
    let real = (0.45..=1.86).contains(&(photo.height() as f32 / photo.width() as f32));
    (real && photo.width().min(photo.height()) >= 260).then_some(photo)
}

fn publish_cheji_feed(
    warehouse: &ArchiveWarehouse, conn: &WcdbConnection, session: &SessionSummary,
    dossier: &crate::group_intel::GroupIntelDossier,
) -> anyhow::Result<usize> {
    use crate::explainer_video::{listing_price, listing_title, model_without_amount};
    let mut vehicles = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mileage = regex::Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s*(万)?(?:\s*([0-9])千)?\s*(?:公里|KM|km)")?;
    let trailing_amount = regex::Regex::new(r"(?:\s*[0-9]{4,}(?:\.[0-9]+)?)$")?;
    for listing in dossier.featured_listings.iter().rev() {
        let (Some(text), Some(message), Some(_)) =
            (listing.vehicle_text.as_deref(), listing.photo_msgs.first(), listing.photo_paths.first())
        else { continue };
        let (brand, _) = crate::group_intel::vehicle_identity(text, &listing.brand_or_tag);
        let source_title = model_without_amount(&listing_title(text, &listing.brand_or_tag));
        let name = if brand != listing.brand_or_tag && source_title.starts_with(&listing.brand_or_tag) {
            format!("{brand} {}", listing.brand_or_tag)
        } else {
            trailing_amount.replace(&source_title, "").trim().to_owned()
        };
        if name.is_empty() { continue; }
        let id = studio_photo_cache_key(&conn.wxid, message, &name);
        if !seen.insert(id.clone()) { continue; }
        let price = listing_price(text).and_then(|quote| {
            let quote = quote.trim_start_matches("批发");
            if let Some(wan) = quote.strip_suffix('万') { wan.parse::<f64>().ok() }
            else { quote.strip_suffix('元')?.parse::<f64>().ok().map(|n| n / 10000.0) }
        });
        let km = mileage.captures(text).and_then(|cap| {
            let number = cap.get(1)?.as_str().parse::<f64>().ok()?;
            Some(if cap.get(2).is_some() { number + cap.get(3).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or_default()/10.0 }
                else { number / 10000.0 })
        });
        let timestamp = chrono::DateTime::from_timestamp(message.create_time, 0)
            .map(|d| d.to_rfc3339()).unwrap_or_default();
        vehicles.push(serde_json::json!({
            "id": format!("wx-{id}"), "name": name, "brand": brand,
            "trim": "", "price": price, "km": km, "city": "", "kind": "",
            "reference": true, "source": "微信车源归档", "capturedOn": timestamp,
            "status": "在售状态待核实", "photoFiles": listing.photo_paths,
        }));
    }
    warehouse.publish_vehicle_feed(conn, &session.username, &serde_json::to_string(&vehicles)?)?;
    Ok(vehicles.len())
}

fn studio_photo_cache_key(
    account: &str, message: &ChatMessage, expected: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let key = (&account, &message.session_id, message.create_time, message.local_id, &message.server_id, expected);
    let bytes = serde_json::to_vec(&key).expect("车图索引键为可序列化字段");
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn select_blackboard_photos(
    conn: &WcdbConnection,
    listings: &mut [crate::group_intel::DetectedListing],
    work: &std::path::Path,
    cache: &std::path::Path,
    all_matches: bool,
) -> anyhow::Result<String> {
    use crate::{blackboard_photos::{is_blank_canvas, ExteriorPhotoClassifier}, explainer_video::listing_price, group_intel::vehicle_identity};
    use std::collections::HashSet;

    let runtime = tokio::runtime::Handle::current();
    let mut classifier = None;
    let account = tracememo_core::discovery::account_id_hash(&conn.account_root);
    std::fs::create_dir_all(cache)?;
    let mut cache_hits = 0;
    let (mut photographed, mut preview_only, mut recovered, mut excluded, mut exterior) = (0, 0, 0, 0, 0);
    let (mut quoted_with_photos, mut quoted_with_exterior) = (0, 0);
    let mut candidates = Vec::new();
    for (index, listing) in listings.iter_mut().enumerate() {
        listing.photo_paths.clear();
        let Some(text) = listing.vehicle_text.as_deref() else { continue };
        let has_quote = listing_price(text).is_some();
        let unsafe_vehicle = ["过不了检测", "火烧", "泡水", "大事故", "报废", "拆车件"]
            .iter().any(|word| text.contains(word));
        let (brand, series) = vehicle_identity(text, &listing.brand_or_tag);
        let mut photos = Vec::new();
        let mut any_original = false;
        let mut any_preview = false;
        let mut any_cached = false;
        for message in &listing.photo_msgs {
            let key = studio_photo_cache_key(&account, message, &series);
            let cached = (2..=3).rev().find_map(|score| {
                image::open(cache.join(format!("{key}.{score}.jpg"))).ok().filter(|photo| !is_blank_canvas(photo)).map(|photo| (score, photo))
            });
            let (score, photo) = if let Some(cached) = cached.filter(|_| !unsafe_vehicle) {
                cache_hits += 1;
                any_cached = true;
                cached
            } else {
                if cache.join(format!("{key}.rejected")).is_file() { continue; }
                let original = load_blackboard_photo(conn, message, false);
                let has_original = original.is_some();
                any_original |= has_original;
                let photo = original.or_else(|| load_blackboard_photo(conn, message, true).inspect(|_| any_preview = true));
                let Some(photo) = photo.filter(|image| !unsafe_vehicle && !is_blank_canvas(image)) else { continue };
                if classifier.is_none() {
                    classifier = Some(runtime.block_on(ExteriorPhotoClassifier::connect())?);
                }
                let score = runtime.block_on(classifier.as_ref().unwrap().score(&photo, &series))?;
                if score >= 2 {
                    let staged = work.join(format!("{key}.jpg"));
                    photo.thumbnail(1600, 1600).to_rgb8().save(&staged)?;
                    std::fs::rename(staged, cache.join(format!("{key}.{score}.jpg")))?;
                } else if has_original {
                    // An unreadable or thumbnail-only candidate can be retried later.
                    std::fs::write(cache.join(format!("{key}.rejected")), [])?;
                }
                (score, photo)
            };
            #[cfg(test)]
            println!("整车评分 | 车源序号 {index} | 消息 {} | {score}", message.local_id);
            if score >= 2 {
                photos.push((score, message, photo));
                photos.sort_by_key(|(score, _, _)| std::cmp::Reverse(*score));
                if !all_matches { photos.truncate(2); }
            }
        }
        if !any_original && !any_preview && !any_cached { continue; }
        photographed += 1;
        quoted_with_photos += usize::from(has_quote);
        recovered += usize::from(any_preview);
        preview_only += usize::from(!any_original && any_preview);
        if unsafe_vehicle {
            excluded += 1;
            continue;
        }
        if photos.is_empty() || matches!(listing.brand_or_tag.as_str(), "" | "车源") { continue; }
        exterior += 1;
        quoted_with_exterior += usize::from(has_quote);
        let mut paths = Vec::new();
        let mut seen_photos = HashSet::new();
        for (number, (_score, _message, photo)) in photos.into_iter().enumerate() {
            let scale = (480.0 / photo.width().min(photo.height()) as f32).max(1.0);
            let photo = if scale > 1.0 {
                photo.resize(
                    (photo.width() as f32 * scale).round() as u32,
                    (photo.height() as f32 * scale).round() as u32,
                    image::imageops::FilterType::Lanczos3,
                ).unsharpen(0.6, 3)
            } else { photo };
            let path = if all_matches {
                let key = studio_photo_cache_key(&account, _message, &series);
                cache.join(format!("{key}.{_score}.jpg"))
            } else { work.join(format!("car_{index}_{number}.jpg")) };
            if all_matches {
                use sha2::{Digest, Sha256};
                let preview = photo.thumbnail(160, 160).to_rgb8();
                if seen_photos.insert(Sha256::digest(preview.as_raw())) {
                    paths.push(path.to_string_lossy().into_owned());
                }
                continue;
            }
            photo.to_rgb8().save(&path)?;
            #[cfg(test)]
            println!("实拍来源 | 车源序号 {index} | 图 {} | 消息 {} | 时间 {}",
                number + 1, _message.local_id, _message.create_time);
            paths.push(path.to_string_lossy().into_owned());
        }
        candidates.push((index, has_quote, brand, series, paths));
    }
    if all_matches {
        for (index, _, _, _, paths) in candidates {
            listings[index].photo_paths = paths;
        }
        return Ok(format!("关联 {exterior} 台车源 · 复用 {cache_hits} 张图片"));
    }
    let (mut brands, mut series_seen, mut selected) = (HashSet::new(), HashSet::new(), 0);
    for (quoted, allow_same_brand) in [(true, false), (true, true), (false, false), (false, true)] {
        for (index, has_quote, brand, series, paths) in &mut candidates {
            if selected == 4 { break; }
            if quoted != *has_quote || paths.is_empty() || (!allow_same_brand && brands.contains(brand))
                || !series_seen.insert(series.clone()) { continue; }
            brands.insert(brand.clone());
            listings[*index].photo_paths = std::mem::take(paths);
            selected += 1;
        }
    }
    listings.sort_by_cached_key(|listing| std::cmp::Reverse(
        listing.vehicle_text.as_deref().and_then(listing_price).is_some()
    ));
    Ok(format!("实拍扫描 | {photographed} 台带图（{quoted_with_photos} 台有报价） | {recovered} 台用到回退 | {preview_only} 台仅回退可读 | {excluded} 台命中排除词 | {exterior} 台有合格整车图（{quoted_with_exterior} 台有报价） | 缓存命中 {cache_hits} 张 | 精选 {selected} 台"))
}

async fn run_blackboard_daily(
    core: Arc<SharedCore>,
    session_name: String,
    mut dossier: crate::group_intel::GroupIntelDossier,
    cfg: crate::video_studio::VideoStudioConfig,
    narration: String,
    model: Option<String>,
    notify: impl Fn(&str) + Send + Sync + Clone + 'static,
) -> anyhow::Result<PathBuf> {
    use crate::explainer_video::{build_script_from_dossier, render_explainer_video_with_config, WorkDir};
    use crate::video_studio::clean_display_text;
    notify("正在核对车源与群内实拍原图、预览图…");
    let (dossier, work) = tokio::task::spawn_blocking({
        let core = Arc::clone(&core);
        let notify = notify.clone();
        move || -> anyhow::Result<_> {
            std::fs::create_dir_all(&core.app_data_dir)?;
            let work = WorkDir::create(&core.app_data_dir)?;
            let conn = match &*core.mode.read() {
                SourceMode::Live(conn) => Some(Arc::clone(conn)),
                SourceMode::Disconnected => None,
            };
            if let Some(conn) = conn {
                let stats = select_blackboard_photos(&conn, &mut dossier.featured_listings, &work.0,
                    &core.app_data_dir.join("studio-vehicle-photos-v1"), false)?;
                notify(&stats);
            }
            Ok((dossier, work))
        }
    }).await??;

    let group = clean_display_text(&session_name);
    let (indices, cars): (Vec<_>, Vec<_>) = dossier.featured_listings.iter().enumerate()
        .filter(|(_, listing)| !listing.photo_paths.is_empty())
        .take(4)
        .map(|(index, listing)| (index, PreparedCarItem {
            seller_clean: listing.sender_name.clone(),
            raw_summary: listing.vehicle_text.clone().unwrap_or_else(|| listing.summary_line.clone()),
            brand_tag: listing.brand_or_tag.clone(),
            raw_video_mp4: None,
            photos: Vec::new(),
        })).unzip();
    #[cfg(test)]
    for car in &cars {
        println!("原车源价格核对 | {}", car.raw_summary);
    }
    let storyboard = if cars.is_empty() {
        None
    } else {
        notify("正在调用 Magpie 编排实拍车源分镜…");
        let market = crate::explainer_video::market_snapshot(&dossier);
        let (mut plan, source) = draft_lockstep_storyboard(
            &core, &group, &dossier, &cars, &narration, model.as_deref(), Some(&market),
        ).await;
        if let Some(model) = source {
            notify(&format!("Magpie 分镜已完成（{model}）"));
            plan.scenes.retain_mut(|scene| {
                let Some(&index) = indices.get(scene.listing_idx) else { return false };
                scene.listing_idx = index;
                true
            });
            Some(plan)
        } else {
            notify("Magpie 分镜不可用，正在使用本地车评");
            None
        }
    };
    let script = build_script_from_dossier(&dossier, &session_name, storyboard.as_ref());
    #[cfg(test)]
    for scene in &script.scenes {
        if scene.photo_paths.is_empty() {
            println!("黑板分镜 | {} | {} | {} | {}", scene.heading,
                scene.big_stat.as_deref().unwrap_or(""), scene.highlights.join("、"), scene.sentences.join(""));
        } else {
            println!("实拍分镜 | {} | {} | {} | {} 张", scene.heading,
                scene.price_badge.as_deref().unwrap_or("无报价"), scene.sentences.join(""), scene.photo_paths.len());
        }
    }
    let safe_name: String = group.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).take(16).collect();
    let safe_name = safe_name.trim_matches([' ', '.']);
    let safe_name = if safe_name.is_empty() { "群聊" } else { safe_name };
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S_%3f");
    let out = dirs::desktop_dir().unwrap_or_else(|| core.app_data_dir.clone())
        .join(format!("TraceMemo_黑板日报_{safe_name}_{stamp}.mp4"));
    tokio::task::spawn_blocking(move || {
        let _photos = work;
        render_explainer_video_with_config(&script, &cfg, &out, |fraction, stage| {
            notify(&format!("{:.0}% · {stage}", fraction * 100.0));
        })
    }).await?
}

struct PreparedCarItem {
    seller_clean: String,
    raw_summary: String,
    brand_tag: String,
    raw_video_mp4: Option<PathBuf>,
    photos: Vec<image::DynamicImage>,
}

#[allow(clippy::too_many_arguments)]
async fn run_full_video_pipeline(
    core: Arc<SharedCore>,
    tx: Sender<BgEvent>,
    ctx: eframe::egui::Context,
    session_name: String,
    dossier: crate::group_intel::GroupIntelDossier,
    cfg: crate::video_studio::VideoStudioConfig,
    narration_override: String,
    wan_prompt: String,
    pinned_photo: Option<PathBuf>,
    model: Option<String>,
) -> anyhow::Result<PathBuf> {
    use crate::video_studio::{
        build_wan21_fun_i2v_workflow, build_wan21_t2v_workflow, clean_display_text,
        clean_seller_name, concat_all_scene_mp4s, decode_and_classify_photo,
        render_car_lockstep_segment_mp4, render_intro_cover_png, render_intro_segment_mp4,
        render_photo_base_png, render_stationary_hud_png, render_video_clip_lockstep_segment_mp4,
        split_spoken_into_clauses, submit_and_wait_comfy_video, synthesize_batch_tts,
        upload_image_to_comfy, StoryboardCarScene, VideoGenMode, VideoStoryboardPlan,
    };

    let tx_notify = tx.clone();
    let ctx_notify = ctx.clone();
    let notify = move |msg: &str| {
        let _ = tx_notify.send(BgEvent::VideoProgress(msg.to_string()));
        ctx_notify.request_repaint();
    };

    if cfg.mode == VideoGenMode::BlackboardDaily {
        return run_blackboard_daily(core, session_name, dossier, cfg, narration_override, model, notify).await;
    }

    let work_dir = core.app_data_dir.join("video-work");
    let _ = std::fs::remove_dir_all(&work_dir);
    std::fs::create_dir_all(&work_dir)?;

    let target_cars = cfg.max_photos.clamp(2, 6);

    // 1) 优先提取群友已缓存的未加密原片 MP4 视频，其次挑选干净相机实拍原图
    notify("1/4 正在检索群聊本地原片 MP4 视频与高清实拍图...");
    let mut prepared_cars: Vec<PreparedCarItem> = tokio::task::spawn_blocking({
        let core = Arc::clone(&core);
        let dossier_cl = dossier.clone();
        let pinned_cl = pinned_photo.clone();
        move || {
            let conn_opt = match &*core.mode.read() {
                SourceMode::Live(c) => Some(Arc::clone(c)),
                SourceMode::Disconnected => None,
            };
            let mut items = Vec::new();
            if let Some(ref p) = pinned_cl {
                let is_mp4 = p.extension().and_then(|s| s.to_str()).map(|e| e.eq_ignore_ascii_case("mp4")).unwrap_or(false);
                if is_mp4 && p.is_file() {
                    items.push(PreparedCarItem {
                        seller_clean: "群聊原片".into(),
                        raw_summary: "群内精选实拍原片视频".into(),
                        brand_tag: "原片直出".into(),
                        raw_video_mp4: Some(p.clone()),
                        photos: Vec::new(),
                    });
                } else if let Ok(b) = std::fs::read(p) {
                    if let Some((img, _)) = decode_and_classify_photo(&b) {
                        items.push(PreparedCarItem {
                            seller_clean: "群内精选".into(),
                            raw_summary: "重点关注标的实拍".into(),
                            brand_tag: "精选首图".into(),
                            raw_video_mp4: None,
                            photos: vec![img],
                        });
                    }
                }
            }
            if let Some(ref conn) = conn_opt {
                // 第一优先：带本地已缓存原片 MP4 的车源条目！
                for fl in &dossier_cl.featured_listings {
                    if items.len() >= target_cars { break; }
                    let found_mp4 = fl.video_msgs.iter().find_map(|vm| conn.resolve_message_video_files(vm).0);
                    if let Some(mp4) = found_mp4 {
                        items.push(PreparedCarItem {
                            seller_clean: clean_display_text(&fl.sender_name),
                            raw_summary: clean_display_text(&fl.summary_line),
                            brand_tag: clean_display_text(&fl.brand_or_tag),
                            raw_video_mp4: Some(mp4),
                            photos: Vec::new(),
                        });
                    }
                }
                // 第二优先：群内单独发出的本地已缓存原片 MP4 视频
                for vm in dossier_cl.all_video_msgs.iter().rev() {
                    if items.len() >= target_cars { break; }
                    if let Some(mp4) = conn.resolve_message_video_files(vm).0 {
                        if items.iter().any(|x| x.raw_video_mp4.as_ref() == Some(&mp4)) { continue; }
                        items.push(PreparedCarItem {
                            seller_clean: clean_display_text(&vm.sender_name),
                            raw_summary: format!("{}在群内发布的现场实拍视频", clean_display_text(&vm.sender_name)),
                            brand_tag: "群原片直出".into(),
                            raw_video_mp4: Some(mp4),
                            photos: Vec::new(),
                        });
                    }
                }
                // 第三优先：带干净相机实拍照片的车源条目（将通过 ComfyUI I2V 转成动态视频或快切）
                for pass_allow_screenshot in [false, true] {
                    if items.len() >= target_cars { break; }
                    for fl in &dossier_cl.featured_listings {
                        if items.len() >= target_cars { break; }
                        let clean_sum = clean_display_text(&fl.summary_line);
                        if items.iter().any(|x| x.raw_summary == clean_sum) { continue; }
                        let mut cam_imgs = Vec::new();
                        let mut shot_imgs = Vec::new();
                        for pm in &fl.photo_msgs {
                            if let Some(b) = conn.load_message_media_bytes(pm, false).or_else(|| conn.load_message_media_bytes(pm, true)) {
                                if let Some((im, is_cam)) = decode_and_classify_photo(&b) {
                                    if is_cam { cam_imgs.push(im); } else { shot_imgs.push(im); }
                                }
                            }
                            if cam_imgs.len() >= 3 { break; }
                        }
                        let chosen = if !cam_imgs.is_empty() {
                            cam_imgs.into_iter().take(3).collect::<Vec<_>>()
                        } else if pass_allow_screenshot && !shot_imgs.is_empty() {
                            shot_imgs.into_iter().take(2).collect::<Vec<_>>()
                        } else {
                            continue;
                        };
                        items.push(PreparedCarItem {
                            seller_clean: clean_display_text(&fl.sender_name),
                            raw_summary: clean_sum,
                            brand_tag: clean_display_text(&fl.brand_or_tag),
                            raw_video_mp4: None,
                            photos: chosen,
                        });
                    }
                }
            }
            items
        }
    })
    .await?;

    // 2) 调用 Magpie 为挑选出的具体几台车逐台定制「标题 + 参数胶囊 + 专属解说口播词」JSON
    notify("2/4 正在调用 Magpie 编排逐台车声画同步分镜剧本...");
    let noun = if dossier.is_vehicle_scene { "台车源" } else { "条情报" };
    let clean_group = clean_display_text(&session_name);
    let (mut plan, _) = draft_lockstep_storyboard(
        &core,
        &clean_group,
        &dossier,
        &prepared_cars,
        &narration_override,
        model.as_deref(),
        None,
    )
    .await;
    if !wan_prompt.trim().is_empty() {
        plan.wan_bg_prompt = wan_prompt;
    } else if plan.wan_bg_prompt.trim().is_empty() {
        plan.wan_bg_prompt = "Abstract dark luxury studio architecture with flowing golden and emerald volumetric light beams, sleek dark glass reflections, smooth slow camera glide, minimalist, no cars, no text, 4k".into();
    }

    // 3) 若开启『原片直出 + 图生视频 I2V』：对没有原片 MP4、仅有静态照片的条目，调用本机 ComfyUI Wan2.1 Fun-Inpaint 1.3B 生成真车动态视频！
    let mut comfy_clip: Option<PathBuf> = None;
    if cfg.mode == VideoGenMode::GroupVideoAndI2V {
        let i2v_motion_prompt = "Smooth steady handheld automotive walkaround camera pan around the real vehicle, natural daylight reflections moving gently across the glossy car paint, realistic physics, 4k high detail";
        for (idx, item) in prepared_cars.iter_mut().enumerate() {
            if item.raw_video_mp4.is_some() || item.photos.is_empty() {
                continue;
            }
            let first_img = &item.photos[0];
            let is_land = first_img.width() >= first_img.height();
            let tmp_jpg = work_dir.join(format!("i2v_src_{idx:02}.jpg"));
            if first_img.save(&tmp_jpg).is_ok() {
                if let Ok(uploaded_name) = upload_image_to_comfy(&cfg.comfy_url, &tmp_jpg).await {
                    let wf = build_wan21_fun_i2v_workflow(
                        &uploaded_name,
                        i2v_motion_prompt,
                        is_land,
                        cfg.wan_frames,
                        cfg.wan_steps,
                    );
                    let tx_p = tx.clone();
                    let ctx_p = ctx.clone();
                    let car_no = idx + 1;
                    if let Ok(gen_vid) = submit_and_wait_comfy_video(&cfg.comfy_url, wf, &work_dir, move |p| {
                        let _ = tx_p.send(BgEvent::VideoProgress(format!("3/4 [第{car_no}台 图转视频] {p}")));
                        ctx_p.request_repaint();
                    })
                    .await
                    {
                        item.raw_video_mp4 = Some(gen_vid);
                    }
                }
            }
        }
    } else if cfg.mode == VideoGenMode::ComfyWanHybrid {
        let wf = build_wan21_t2v_workflow(&plan.wan_bg_prompt, cfg.portrait_9_16, cfg.wan_frames, cfg.wan_steps);
        let tx_p = tx.clone();
        let ctx_p = ctx.clone();
        comfy_clip = Some(
            submit_and_wait_comfy_video(&cfg.comfy_url, wf, &work_dir, move |p| {
                let _ = tx_p.send(BgEvent::VideoProgress(format!("3/4 {p}")));
                ctx_p.request_repaint();
            })
            .await?,
        );
    } else if cfg.mode == VideoGenMode::CustomWorkflow {
        let wf_path = PathBuf::from(cfg.custom_workflow_path.trim());
        let mut raw_wf = std::fs::read_to_string(&wf_path)?;
        raw_wf = raw_wf.replace("{{PROMPT}}", &plan.wan_bg_prompt.replace('"', "\\\""));
        if let Some(ref pin) = pinned_photo {
            let uploaded = upload_image_to_comfy(&cfg.comfy_url, pin).await?;
            raw_wf = raw_wf.replace("{{IMAGE}}", &uploaded);
        }
        let wf_val: serde_json::Value = serde_json::from_str(&raw_wf)?;
        let tx_p = tx.clone();
        let ctx_p = ctx.clone();
        comfy_clip = Some(
            submit_and_wait_comfy_video(&cfg.comfy_url, wf_val, &work_dir, move |p| {
                let _ = tx_p.send(BgEvent::VideoProgress(format!("3/4 {p}")));
                ctx_p.request_repaint();
            })
            .await?,
        );
    }

    // 4) 一次性批量合成所有分镜独立 WAV 配音，并逐场景严格音画字幕对齐压制 MP4
    notify("4/4 正在合成逐场景神经语音并执行 30fps 动静分离锁死压制...");
    let mut spoken_list = vec![plan.intro_spoken.clone()];
    for sc in &plan.scenes {
        spoken_list.push(sc.spoken.clone());
    }

    let wav_files: Vec<PathBuf> = if cfg.enable_voiceover {
        let sl = spoken_list.clone();
        let vid = cfg.voice_id.clone();
        let wd = work_dir.clone();
        tokio::task::spawn_blocking(move || synthesize_batch_tts(&sl, &vid, &wd))
            .await?
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let out_dir = dirs::desktop_dir().unwrap_or_else(|| core.app_data_dir.clone());
    let safe_name: String = clean_group
        .chars()
        .filter(|c| !r#"\/:*?"<>|"#.contains(*c))
        .take(16)
        .collect();
    let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let final_mp4 = out_dir.join(format!("TraceMemo_视频速报_{safe_name}_{stamp}.mp4"));

    let portrait = cfg.portrait_9_16;
    let top_pubs: Vec<(String, usize)> = dossier
        .top_publishers
        .iter()
        .take(3)
        .map(|p| (clean_seller_name(&p.sender_name), p.listings.len().max(1)))
        .collect();
    let total_listings = dossier.total_listings;
    let total_images = dossier.total_images;
    let out_cl = final_mp4.clone();

    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut all_segs = Vec::new();

        // 片头总览段
        let intro_png = work_dir.join("intro_cover.png");
        let intro_clauses = split_spoken_into_clauses(&plan.intro_spoken, 1);
        render_intro_cover_png(
            &clean_group,
            noun,
            total_listings,
            total_images,
            &top_pubs,
            intro_clauses.first().map(String::as_str).unwrap_or(&plan.intro_spoken),
            comfy_clip.is_some(),
            portrait,
            &intro_png,
        )?;
        let seg_intro = work_dir.join("scene_00_intro.mp4");
        render_intro_segment_mp4(
            &intro_png,
            comfy_clip.as_deref(),
            wav_files.first().map(PathBuf::as_path),
            portrait,
            &seg_intro,
        )?;
        all_segs.push(seg_intro);

        // 逐台精选车源/话题锁死段（若有群原片 MP4 或 ComfyUI I2V 生成片段则直接出真动态视频；否则走多角度实拍快切）
        let total_sc = plan.scenes.len().max(1);
        for (idx, sc) in plan.scenes.iter().enumerate() {
            let car = prepared_cars.get(sc.listing_idx).or_else(|| prepared_cars.get(idx));
            let Some(car_item) = car else { continue };
            let seg_mp4 = work_dir.join(format!("scene_{:02}_car.mp4", idx + 1));

            if let Some(ref vpath) = car_item.raw_video_mp4 {
                let clauses = split_spoken_into_clauses(&sc.spoken, 2);
                let mut extra_bases = Vec::new();
                for (pi, ph) in car_item.photos.iter().skip(1).take(2).enumerate() {
                    let bp = work_dir.join(format!("car_{idx:02}_extbase_{pi:02}.png"));
                    if render_photo_base_png(ph, portrait, &bp).is_ok() {
                        extra_bases.push(bp);
                    }
                }
                let mut hud_weights = Vec::new();
                for (j, clause) in clauses.iter().enumerate() {
                    let hud_png = work_dir.join(format!("car_{idx:02}_vhud_{j:02}.png"));
                    render_stationary_hud_png(
                        idx + 1,
                        total_sc,
                        &clean_group,
                        &sc.seller_clean,
                        &sc.model_title,
                        &sc.price_tag,
                        &sc.spec_tags,
                        clause,
                        portrait,
                        &hud_png,
                    )?;
                    hud_weights.push((hud_png, (clause.chars().count() as f64).max(6.0)));
                }
                render_video_clip_lockstep_segment_mp4(
                    idx,
                    vpath,
                    &extra_bases,
                    &hud_weights,
                    wav_files.get(idx + 1).map(PathBuf::as_path),
                    portrait,
                    &work_dir,
                    &seg_mp4,
                )?;
                all_segs.push(seg_mp4);
                continue;
            }

            if car_item.photos.is_empty() {
                continue;
            }
            let n_angles = car_item.photos.len().clamp(1, 3);
            let clauses = split_spoken_into_clauses(&sc.spoken, n_angles);
            let sub_count = clauses.len().max(1);

            let mut pairs = Vec::new();
            for j in 0..sub_count {
                let photo = &car_item.photos[j % car_item.photos.len()];
                let base_png = work_dir.join(format!("car_{idx:02}_base_{j:02}.png"));
                render_photo_base_png(photo, portrait, &base_png)?;

                let hud_png = work_dir.join(format!("car_{idx:02}_hud_{j:02}.png"));
                let clause = &clauses[j];
                render_stationary_hud_png(
                    idx + 1,
                    total_sc,
                    &clean_group,
                    &sc.seller_clean,
                    &sc.model_title,
                    &sc.price_tag,
                    &sc.spec_tags,
                    clause,
                    portrait,
                    &hud_png,
                )?;
                let weight = (clause.chars().count() as f64).max(6.0);
                pairs.push((base_png, hud_png, weight));
            }

            render_car_lockstep_segment_mp4(
                idx,
                &pairs,
                wav_files.get(idx + 1).map(PathBuf::as_path),
                portrait,
                &work_dir,
                &seg_mp4,
            )?;
            all_segs.push(seg_mp4);
        }

        let _ = StoryboardCarScene::default();
        let _ = VideoStoryboardPlan::default();
        concat_all_scene_mp4s(&all_segs, &work_dir, &out_cl)
    })
    .await??;

    Ok(final_mp4)
}

async fn draft_lockstep_storyboard(
    core: &SharedCore,
    clean_group: &str,
    dossier: &crate::group_intel::GroupIntelDossier,
    cars: &[PreparedCarItem],
    narration_override: &str,
    model: Option<&str>,
    market: Option<&crate::explainer_video::MarketSnapshot>,
) -> (crate::video_studio::VideoStoryboardPlan, Option<String>) {
    use crate::video_studio::{clean_seller_name, StoryboardCarScene, VideoStoryboardPlan};

    let noun = if dossier.is_vehicle_scene { "台好车" } else { "条精选情报" };
    let king_name = dossier
        .top_publishers
        .first()
        .map(|p| clean_seller_name(&p.sender_name))
        .unwrap_or_default();

    let car_lines: String = cars
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let quote = crate::explainer_video::listing_price(&c.raw_summary);
            format!("[{i}] 车商：{} | 提取到的报价：{} | 原始车况：{}",
                clean_seller_name(&c.seller_clean), quote.as_deref().unwrap_or("无明确报价"), c.raw_summary)
        })
        .collect::<Vec<_>>()
        .join("\n");

    let sys = "你是懂车帝/抖音百万粉金牌二手车短视频编导！必须只输出纯 JSON 对象（严禁 Markdown 代码块）：\
               {\"intro_spoken\":\"不超过30字的开场，只报群简称、车源总数和实拍精选数\",\
               \"wan_bg_prompt\":\"40词英文抽象流光暗金建筑光影动态背景，禁止出现具体汽车和文字\",\
               \"scenes\":[{\"listing_idx\":0,\"model_title\":\"具体品牌加车系，关键信息放在前13字，如21款 奥迪A4L 豪华动感；禁止只写车源或奔驰\",\"price_tag\":\"批发8.6万或11.1万，最多7字，无明确价格留空\",\"spec_tags\":[\"年份上牌\",\"实表里程\",\"车况亮点（每项最多8字，不写价格）\"],\"seller_clean\":\"精简2~7字车商名，去掉广告和联系方式\",\"spoken\":\"35~50字真人风格车评，年份用阿拉伯数字，去掉寒暄和广告\"}]}\n\
               每个输入 listing_idx 恰好输出一幕，仅使用该车原文证据，车型、报价、车况、里程均不可猜测。\
               每场口播使用不同句式：第1台从价格切入，第2台从成色里程切入，第3台从配置性价比切入，第4台从家用或代步场景切入。\
               缺少指定角度的事实时改用该车已有亮点。禁止套话复读，禁止使用‘来看这台’或‘看车时逐项核对’。所有里程单位写‘公里’，禁止写 km。\n\
               里程、理赔金额、指导价和客户预期均不是卖家报价，禁止写入 price_tag 或当作报价口播。开场提到的数量以输入统计为准。";
    let publisher = if market.is_none() { format!("，头号主力：{king_name}") } else { String::new() };
    let mut usr = format!(
        "群名：《{clean_group}》\n本轮共上新 {} {}{publisher}。\n用户补充参考：{}\n\n精选车源列表：\n{}",
        dossier.total_listings, noun, narration_override, car_lines
    );
    let sys = if let Some(market) = market {
        use std::fmt::Write;
        write!(usr, "\n\n全群盘面统计（与四台精选独立）：{}\n盘面胶囊：{:?}", market.evidence, market.highlights).unwrap();
        format!("{sys}\n黑板日报正片第一帧直接上第一台车，所以不要把开场写进车评。车评像熟人在给朋友介绍，1到2个短句，24至33字。第一台先报车型和明确的挂牌价，没有价就先讲最有用的原帖事实。每台说一两条具体车况，轻重有别。价格只用单独列出的提取结果。没有明确报价时屏幕会显示待询价，口播省掉这句。别写实表认证、适合家用、性价比高等主观评价，车况可用『卖家说』或『原帖写』归因。遇到损伤或换件描述断句有歧义，只用无歧义事实。禁止念车商昵称。market_summary_spoken 使用参考口播，market_highlights 使用盘面胶囊。")
    } else { sys.to_owned() };

    if !cars.is_empty() {
        let completion = core.magpie.complete_direct(&sys, &usr, model, 0.35).await;
        #[cfg(test)]
        if let Err(err) = &completion {
            eprintln!("Magpie 分镜调用失败：{err:#}");
        }
        if let Ok((raw, model)) = completion {
            if let Some(s) = raw.find('{') {
                if let Some(e) = raw.rfind('}') {
                    if let Ok(mut parsed) = serde_json::from_str::<VideoStoryboardPlan>(&raw[s..=e]) {
                        if !parsed.scenes.is_empty() {
                            for (idx, sc) in parsed.scenes.iter_mut().enumerate() {
                                let fallback_seller = cars
                                    .get(sc.listing_idx)
                                    .or_else(|| cars.get(idx))
                                    .map(|c| c.seller_clean.as_str())
                                    .unwrap_or("群内车商");
                                sc.seller_clean = clean_seller_name(if sc.seller_clean.trim().is_empty() {
                                    fallback_seller
                                } else {
                                    &sc.seller_clean
                                });
                            }
                            return (parsed, Some(model));
                        }
                    }
                }
            }
        }
    }

    // 离线智能提取兜底（去寒暄、按标点完整切标题、抽真实里程/年份胶囊，绝不硬腰斩数字！）
    let intro_spoken = format!(
        "{clean_group}今日快报！本轮上新{}{}，精选{}台硬货速看！",
        dossier.total_listings.max(cars.len()),
        noun,
        cars.len()
    );
    let scenes = cars
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let seller = clean_seller_name(&c.seller_clean);
            let (title, price_tag, tags, clean_body) = smart_parse_fallback_car(&c.raw_summary, &c.brand_tag);
            StoryboardCarScene {
                listing_idx: i,
                model_title: title,
                price_tag,
                spec_tags: tags,
                spoken: format!("来看{seller}带来的这台，{clean_body}"),
                seller_clean: seller,
            }
        })
        .collect();

    (VideoStoryboardPlan {
        intro_headline: clean_group.to_string(),
        intro_sub: String::new(),
        intro_spoken,
        scenes,
        ..Default::default()
    }, None)
}

fn smart_parse_fallback_car(raw: &str, brand: &str) -> (String, String, Vec<String>, String) {
    let mut s = raw.to_string();
    for greet in ["大哥们，", "大哥们,", "各位老板，", "兄弟们，", "家人们，", "新到，", "刚收，"] {
        s = s.trim_start_matches(greet).trim().to_string();
    }
    let parts: Vec<&str> = s
        .split(['，', ',', '。', '/', '；', ';'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect();
    let title = parts.first().copied().unwrap_or(&s).chars().take(20).collect::<String>();
    let mut tags = Vec::new();
    let mut price_tag = String::new();
    if !brand.is_empty() {
        tags.push(brand.to_string());
    }
    for p in parts.iter().skip(1) {
        if price_tag.is_empty()
            && (p.contains("报") || p.contains("价") || p.contains("批发") || (p.contains("万") && !p.contains("公里") && !p.contains("km")))
            && p.chars().count() <= 10
        {
            price_tag = (*p).to_string();
        } else if p.chars().count() <= 9 && tags.len() < 3 {
            tags.push((*p).to_string());
        }
    }
    if tags.len() < 2 {
        tags.push("实拍车源".into());
    }
    (title, price_tag, tags, parts.into_iter().take(4).collect::<Vec<_>>().join("，"))
}


fn load_scoped_dossier_blocking(
    core: &SharedCore,
    sess: &SessionSummary,
    cfg: &crate::poster::PosterSummaryConfig,
) -> (Vec<ChatMessage>, crate::group_intel::GroupIntelDossier) {
    let limit = cfg.sample_msg_count.max(500);
    let raw_msgs = match &*core.mode.read() {
        SourceMode::Disconnected => Vec::new(),
        SourceMode::Live(conn) => {
            let archived = match core.warehouse.studio_history(conn, &sess.username, limit) {
                Ok(rows) => rows.unwrap_or_default(),
                Err(error) => {
                    eprintln!("无法读取工作室归档：{error:#}");
                    Vec::new()
                }
            };
            let mut live = conn.fetch_messages_bounded(&sess.username, limit).unwrap_or_default();
            live.extend(archived);
            live.sort_by_key(|m| (m.create_time, m.local_id));
            live.dedup_by_key(|m| (m.create_time, m.local_id));
            live
        }
    };
    let (scoped_msgs, scope_lbl, used_fb) = crate::group_intel::filter_messages_by_scope(
        &raw_msgs,
        cfg.time_scope,
        cfg.sample_msg_count,
    );
    let dossier = crate::group_intel::analyze_group_intel(&sess.display_name, &scoped_msgs, scope_lbl, used_fb);
    (scoped_msgs, dossier)
}
