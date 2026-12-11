pub mod cognitive;
pub mod interner;
pub mod ram_governor;

pub use cognitive::*;
pub use interner::*;
pub use ram_governor::*;

#[cfg(test)]
mod tests {
    use super::*;
    use tracememo_core::demo::{demo_messages, demo_sessions};

    #[test]
    fn test_ram_governor_and_interner_dedup() {
        let gov = RamGovernor::new(16);
        let sessions = demo_sessions();
        gov.cache_sessions(sessions.clone());
        let msgs = demo_messages(&sessions[0].username);
        gov.put_message_page("k1".to_string(), &msgs);
        let hit = gov.get_message_page("k1").expect("should hit TinyLFU cache");
        assert_eq!(hit.len(), msgs.len());
        let stats = gov.telemetry();
        assert_eq!(stats.cache_hits, 1);
        assert!(stats.interner.deduplicated_hits > 0);
        assert!(stats.interner.estimated_saved_bytes > 0);
    }

    #[test]
    fn test_three_tier_cognitive_memory_redb() {
        let tmp = std::env::temp_dir().join(format!("tm_mem_test_{}.redb", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let store = CognitiveMemoryStore::open(&tmp).expect("open redb");

        store.working.push("user", "测试问题");
        assert_eq!(store.working.recent().len(), 1);

        let msgs = demo_messages("59102837465@chatroom");
        let n = store
            .ingest_session_messages("59102837465@chatroom", "家庭出游与周末安排", &msgs)
            .expect("ingest");
        assert_eq!(n, 1);

        let ev = store.search_episodic_evidence("海鲜过敏", 5).expect("search");
        assert!(!ev.is_empty());
        assert!(ev[0].transcript.contains("海鲜过敏"));

        let fid = store
            .upsert_fact(
                MemoryFactKind::PersonProfile,
                "父亲饮食",
                "对海鲜过敏",
                "59102837465@chatroom",
                "家庭群",
                302,
                0.95,
            )
            .expect("upsert fact");
        store.toggle_pin_fact(fid).expect("pin");
        let recalled = store.recall_relevant_facts("海鲜", 3).expect("recall");
        assert_eq!(recalled[0].id, fid);
        assert!(recalled[0].pinned);

        drop(store);
        let _ = std::fs::remove_file(&tmp);
    }
}
