use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use moka::sync::Cache;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tracememo_core::{ChatMessage, ParsedMessageBody, SessionSummary};

use crate::interner::{InternerStats, SymbolId, SymbolInterner};

/// 内存驻留态紧凑消息结构：剥离冗余 JSON 字典，会话/发送者全部用 4 字节 `SymbolId`
#[derive(Clone)]
pub struct CompactMessage {
    pub local_id: i64,
    pub server_id: Option<Box<str>>,
    pub session_sym: SymbolId,
    pub sender_id_sym: SymbolId,
    pub sender_name_sym: SymbolId,
    pub create_time: i64,
    pub is_self: bool,
    pub message_type: i32,
    pub parsed: ParsedMessageBody,
}

impl CompactMessage {
    pub fn heap_bytes(&self) -> usize {
        let srv = self.server_id.as_ref().map(|s| s.len()).unwrap_or(0);
        let body = match &self.parsed {
            ParsedMessageBody::Text { text } => text.len(),
            ParsedMessageBody::Quote {
                text,
                quoted_sender,
                quoted_text,
            } => text.len() + quoted_sender.len() + quoted_text.len(),
            ParsedMessageBody::Share {
                title,
                description,
                url,
            } => title.len() + description.len() + url.len(),
            ParsedMessageBody::Image { md5, dat_name } => {
                md5.as_ref().map(|m| m.len()).unwrap_or(0)
                    + dat_name.as_ref().map(|d| d.len()).unwrap_or(0)
            }
            ParsedMessageBody::Sticker { md5, url } => {
                md5.as_ref().map(|m| m.len()).unwrap_or(0)
                    + url.as_ref().map(|u| u.len()).unwrap_or(0)
            }
            ParsedMessageBody::Video { md5, video_stem, .. } => {
                md5.as_ref().map(|m| m.len()).unwrap_or(0)
                    + video_stem.as_ref().map(|v| v.len()).unwrap_or(0)
            }
            ParsedMessageBody::System { text, .. } => text.len(),
            ParsedMessageBody::Unknown { raw_preview, .. } => raw_preview.len(),
            _ => 0,
        };
        std::mem::size_of::<Self>() + srv + body
    }
}

#[derive(Clone)]
pub struct CachedMessagePage {
    pub items: Arc<[CompactMessage]>,
    pub total_bytes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RamTelemetry {
    pub process_working_set_bytes: u64,
    pub process_private_bytes: u64,
    pub cache_budget_bytes: u64,
    pub cache_used_bytes: u64,
    pub cached_page_count: u64,
    pub cached_session_count: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub hit_rate_percent: f64,
    pub interner: InternerStats,
}

pub struct RamGovernor {
    pub interner: SymbolInterner,
    budget_bytes: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    page_cache: RwLock<Cache<String, CachedMessagePage>>,
    sessions_cache: RwLock<Option<Arc<[SessionSummary]>>>,
}

fn build_weighted_cache(max_bytes: u64) -> Cache<String, CachedMessagePage> {
    Cache::builder()
        .max_capacity(max_bytes.max(4 * 1024 * 1024))
        .weigher(|key: &String, page: &CachedMessagePage| -> u32 {
            (key.len() as u32).saturating_add(page.total_bytes).max(64)
        })
        .build()
}

impl RamGovernor {
    pub fn new(initial_budget_mb: u64) -> Self {
        let bytes = initial_budget_mb.clamp(8, 1024) * 1024 * 1024;
        Self {
            interner: SymbolInterner::new(),
            budget_bytes: AtomicU64::new(bytes),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            page_cache: RwLock::new(build_weighted_cache(bytes)),
            sessions_cache: RwLock::new(None),
        }
    }

    pub fn set_budget_mb(&self, budget_mb: u64) {
        let bytes = budget_mb.clamp(8, 1024) * 1024 * 1024;
        self.budget_bytes.store(bytes, Ordering::Relaxed);
        *self.page_cache.write() = build_weighted_cache(bytes);
    }

    pub fn cache_sessions(&self, sessions: Vec<SessionSummary>) {
        for s in &sessions {
            self.interner.intern(&s.username);
            self.interner.intern(&s.display_name);
        }
        *self.sessions_cache.write() = Some(Arc::from(sessions));
    }

    pub fn get_cached_sessions(&self) -> Option<Vec<SessionSummary>> {
        self.sessions_cache.read().as_ref().map(|a| a.to_vec())
    }

    pub fn get_message_page(&self, cache_key: &str) -> Option<Vec<ChatMessage>> {
        let cache = self.page_cache.read().clone();
        if let Some(page) = cache.get(cache_key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Some(page.items.iter().map(|m| self.inflate(m)).collect());
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        None
    }

    pub fn put_message_page(&self, cache_key: String, messages: &[ChatMessage]) {
        let mut total_bytes = 64usize;
        let compacted: Vec<CompactMessage> = messages
            .iter()
            .map(|m| {
                let cm = CompactMessage {
                    local_id: m.local_id,
                    server_id: m.server_id.as_deref().map(Box::from),
                    session_sym: self.interner.intern(&m.session_id),
                    sender_id_sym: self.interner.intern(&m.sender_id),
                    sender_name_sym: self.interner.intern(&m.sender_name),
                    create_time: m.create_time,
                    is_self: m.is_self,
                    message_type: m.message_type,
                    parsed: m.parsed.clone(),
                };
                total_bytes += cm.heap_bytes();
                cm
            })
            .collect();

        let page = CachedMessagePage {
            items: Arc::from(compacted),
            total_bytes: total_bytes.min(u32::MAX as usize) as u32,
        };
        let cache = self.page_cache.read().clone();
        cache.insert(cache_key, page);
        cache.run_pending_tasks();
    }

    pub fn trim_all(&self) {
        self.page_cache.read().invalidate_all();
        self.page_cache.read().run_pending_tasks();
        *self.sessions_cache.write() = None;
        self.interner.clear();
    }

    fn inflate(&self, m: &CompactMessage) -> ChatMessage {
        let raw_content = m.parsed.searchable_text();
        ChatMessage {
            local_id: m.local_id,
            server_id: m.server_id.as_deref().map(str::to_string),
            session_id: self.interner.resolve(m.session_sym).to_string(),
            create_time: m.create_time,
            is_self: m.is_self,
            message_type: m.message_type,
            sender_id: self.interner.resolve(m.sender_id_sym).to_string(),
            sender_name: self.interner.resolve(m.sender_name_sym).to_string(),
            raw_content,
            parsed: m.parsed.clone(),
        }
    }

    pub fn telemetry(&self) -> RamTelemetry {
        let cache = self.page_cache.read().clone();
        cache.run_pending_tasks();
        let hits = self.hits.load(Ordering::Relaxed);
        let misses = self.misses.load(Ordering::Relaxed);
        let total = hits + misses;
        let (ws, private) = query_process_memory_bytes();
        RamTelemetry {
            process_working_set_bytes: ws,
            process_private_bytes: private,
            cache_budget_bytes: self.budget_bytes.load(Ordering::Relaxed),
            cache_used_bytes: cache.weighted_size(),
            cached_page_count: cache.entry_count(),
            cached_session_count: self
                .sessions_cache
                .read()
                .as_ref()
                .map(|s| s.len())
                .unwrap_or(0),
            cache_hits: hits,
            cache_misses: misses,
            hit_rate_percent: if total == 0 {
                0.0
            } else {
                (hits as f64 / total as f64) * 100.0
            },
            interner: self.interner.stats(),
        }
    }
}

#[cfg(windows)]
fn query_process_memory_bytes() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut _,
            pmc.cb,
        ) != 0
        {
            return (pmc.WorkingSetSize as u64, pmc.PrivateUsage as u64);
        }
    }
    (0, 0)
}

#[cfg(not(windows))]
fn query_process_memory_bytes() -> (u64, u64) {
    (0, 0)
}
