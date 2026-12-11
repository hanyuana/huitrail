use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

/// 4 字节紧凑符号句柄，替代每条消息重复持有的 `String` (`wxid` / `room_id` / 昵称)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SymbolId(pub u32);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternerStats {
    pub unique_symbols: usize,
    pub arena_bytes: usize,
    pub total_lookups: u64,
    pub deduplicated_hits: u64,
    pub estimated_saved_bytes: u64,
}

#[derive(Default)]
struct InternerInner {
    to_id: HashMap<Arc<str>, SymbolId>,
    from_id: Vec<Arc<str>>,
    arena_bytes: usize,
    total_lookups: u64,
    deduplicated_hits: u64,
    estimated_saved_bytes: u64,
}

pub struct SymbolInterner {
    inner: RwLock<InternerInner>,
}

impl Default for SymbolInterner {
    fn default() -> Self {
        Self::new()
    }
}

impl SymbolInterner {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(InternerInner::default()),
        }
    }

    pub fn intern(&self, value: &str) -> SymbolId {
        {
            let mut read_hit = None;
            if let Some(&id) = self.inner.read().to_id.get(value) {
                read_hit = Some(id);
            }
            if let Some(id) = read_hit {
                let mut w = self.inner.write();
                w.total_lookups += 1;
                w.deduplicated_hits += 1;
                // 相比每次分配独立 String (24 bytes header + heap bytes)，仅占 4 bytes SymbolId
                w.estimated_saved_bytes += (value.len() + 20) as u64;
                return id;
            }
        }

        let mut w = self.inner.write();
        w.total_lookups += 1;
        if let Some(&id) = w.to_id.get(value) {
            w.deduplicated_hits += 1;
            w.estimated_saved_bytes += (value.len() + 20) as u64;
            return id;
        }

        let arc: Arc<str> = Arc::from(value);
        let id = SymbolId(w.from_id.len() as u32);
        w.arena_bytes += value.len() + std::mem::size_of::<Arc<str>>() * 2;
        w.from_id.push(Arc::clone(&arc));
        w.to_id.insert(arc, id);
        id
    }

    pub fn resolve(&self, id: SymbolId) -> Arc<str> {
        self.inner
            .read()
            .from_id
            .get(id.0 as usize)
            .cloned()
            .unwrap_or_else(|| Arc::from(""))
    }

    pub fn clear(&self) {
        let mut w = self.inner.write();
        *w = InternerInner::default();
    }

    pub fn stats(&self) -> InternerStats {
        let r = self.inner.read();
        InternerStats {
            unique_symbols: r.from_id.len(),
            arena_bytes: r.arena_bytes,
            total_lookups: r.total_lookups,
            deduplicated_hits: r.deduplicated_hits,
            estimated_saved_bytes: r.estimated_saved_bytes,
        }
    }
}
