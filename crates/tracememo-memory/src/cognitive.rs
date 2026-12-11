use std::collections::{HashMap, VecDeque};
use std::path::Path;

use anyhow::Result;
use chrono::Utc;
use parking_lot::RwLock;
use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use tracememo_core::ChatMessage;

const EPISODIC_TABLE: TableDefinition<u64, &[u8]> = TableDefinition::new("episodic_chunks");
const POSTINGS_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("bm25_postings");
const FACTS_TABLE: TableDefinition<u64, &[u8]> = TableDefinition::new("semantic_facts");
const META_TABLE: TableDefinition<&str, u64> = TableDefinition::new("meta_seq");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkingTurn {
    pub role: String,
    pub content: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodicEvidence {
    pub chunk_id: i64,
    pub session_id: String,
    pub session_name: String,
    pub start_time: i64,
    pub end_time: i64,
    pub first_local_id: i64,
    pub last_local_id: i64,
    pub participants: String,
    pub transcript: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredChunk {
    chunk_id: u64,
    session_id: String,
    session_name: String,
    start_time: i64,
    end_time: i64,
    first_local_id: i64,
    last_local_id: i64,
    msg_count: usize,
    participants: String,
    transcript: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryFactKind {
    PersonProfile,
    Commitment,
    Decision,
    ImportantFact,
}

impl MemoryFactKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PersonProfile => "personProfile",
            Self::Commitment => "commitment",
            Self::Decision => "decision",
            Self::ImportantFact => "importantFact",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "personProfile" | "profile" => Self::PersonProfile,
            "commitment" | "todo" => Self::Commitment,
            "decision" => Self::Decision,
            _ => Self::ImportantFact,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticFact {
    pub id: i64,
    pub kind: MemoryFactKind,
    pub subject: String,
    pub fact: String,
    pub source_session_id: String,
    pub source_session_name: String,
    pub source_local_id: i64,
    pub importance: f64,
    pub access_count: i64,
    pub pinned: bool,
    pub updated_at: i64,
    pub effective_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CognitiveMemoryStats {
    pub working_turns: usize,
    pub working_chars: usize,
    pub working_budget_chars: usize,
    pub episodic_chunks: usize,
    pub indexed_messages: usize,
    pub semantic_facts: usize,
    pub pinned_facts: usize,
}

pub struct WorkingMemory {
    budget_chars: usize,
    turns: RwLock<VecDeque<WorkingTurn>>,
}

impl WorkingMemory {
    pub fn new(budget_chars: usize) -> Self {
        Self {
            budget_chars: budget_chars.max(1024),
            turns: RwLock::new(VecDeque::new()),
        }
    }
    pub fn push(&self, role: &str, content: &str) {
        let mut q = self.turns.write();
        q.push_back(WorkingTurn {
            role: role.to_string(),
            content: content.trim().to_string(),
            timestamp: Utc::now().timestamp(),
        });
        while q.iter().map(|t| t.content.len()).sum::<usize>() > self.budget_chars && q.len() > 2 {
            q.pop_front();
        }
    }
    pub fn recent(&self) -> Vec<WorkingTurn> {
        self.turns.read().iter().cloned().collect()
    }
    pub fn clear(&self) {
        self.turns.write().clear();
    }
}

const CHUNK_MAX_MESSAGES: usize = 20;
const CHUNK_GAP_SECS: i64 = 2 * 3600;

pub struct CognitiveMemoryStore {
    pub working: WorkingMemory,
    db: Database,
}

impl CognitiveMemoryStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        // redb 若遇到旧非 redb 文件则使用 .redb 后缀，保证无损兼容
        let actual_path = db_path.with_extension("redb");
        if let Some(parent) = actual_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = redb::Builder::new()
            .set_cache_size(8 * 1024 * 1024)
            .create(&actual_path)?;

        let write_txn = db.begin_write()?;
        {
            let _ = write_txn.open_table(EPISODIC_TABLE)?;
            let _ = write_txn.open_table(POSTINGS_TABLE)?;
            let _ = write_txn.open_table(FACTS_TABLE)?;
            let _ = write_txn.open_table(META_TABLE)?;
        }
        write_txn.commit()?;

        Ok(Self {
            working: WorkingMemory::new(6_000),
            db,
        })
    }

    pub fn ingest_session_messages(
        &self,
        session_id: &str,
        session_name: &str,
        messages: &[ChatMessage],
    ) -> Result<usize> {
        let meaningful: Vec<&ChatMessage> = messages
            .iter()
            .filter(|m| !m.parsed.searchable_text().trim().is_empty())
            .collect();

        let write_txn = self.db.begin_write()?;
        let mut created = 0usize;
        {
            let mut chunks_tbl = write_txn.open_table(EPISODIC_TABLE)?;
            let mut postings_tbl = write_txn.open_table(POSTINGS_TABLE)?;
            let mut meta_tbl = write_txn.open_table(META_TABLE)?;

            // 删除当前会话旧分块
            let mut old_ids = Vec::new();
            for item in chunks_tbl.iter()? {
                let (k, v) = item?;
                if let Ok(sc) = serde_json::from_slice::<StoredChunk>(v.value()) {
                    if sc.session_id == session_id {
                        old_ids.push(k.value());
                    }
                }
            }
            for id in old_ids {
                let _ = chunks_tbl.remove(id)?;
            }

            let mut next_id = meta_tbl.get("chunk_seq")?.map(|v| v.value()).unwrap_or(1);
            let mut batch: Vec<&ChatMessage> = Vec::new();

            for msg in meaningful {
                let split_here = batch.len() >= CHUNK_MAX_MESSAGES
                    || batch
                        .last()
                        .map(|prev| (msg.create_time - prev.create_time).abs() > CHUNK_GAP_SECS)
                        .unwrap_or(false);
                if split_here {
                    store_chunk(&mut chunks_tbl, &mut postings_tbl, next_id, session_id, session_name, &batch)?;
                    next_id += 1;
                    created += 1;
                    batch.clear();
                }
                batch.push(msg);
            }
            if !batch.is_empty() {
                store_chunk(&mut chunks_tbl, &mut postings_tbl, next_id, session_id, session_name, &batch)?;
                next_id += 1;
                created += 1;
            }
            meta_tbl.insert("chunk_seq", next_id)?;
        }
        write_txn.commit()?;
        Ok(created)
    }

    pub fn search_episodic_evidence(&self, query: &str, limit: usize) -> Result<Vec<EpisodicEvidence>> {
        let terms = extract_query_terms(query);
        let read_txn = self.db.begin_read()?;
        let chunks_tbl = read_txn.open_table(EPISODIC_TABLE)?;
        let postings_tbl = read_txn.open_table(POSTINGS_TABLE)?;

        let mut candidate_scores: HashMap<u64, f64> = HashMap::new();
        for term in &terms {
            if let Some(raw) = postings_tbl.get(term.as_str())? {
                if let Ok(ids) = serde_json::from_slice::<Vec<u64>>(raw.value()) {
                    let idf = (1.0 + 100.0 / (ids.len() as f64 + 1.0)).ln().max(0.5);
                    for cid in ids {
                        *candidate_scores.entry(cid).or_insert(0.0) += idf * (term.chars().count() as f64);
                    }
                }
            }
        }

        let mut results: Vec<EpisodicEvidence> = Vec::new();
        for (cid, inv_score) in &candidate_scores {
            if let Some(raw) = chunks_tbl.get(*cid)? {
                if let Ok(sc) = serde_json::from_slice::<StoredChunk>(raw.value()) {
                    results.push(to_evidence(sc, *inv_score));
                }
            }
        }

        if results.len() < limit {
            for item in chunks_tbl.iter()?.rev().take(300) {
                let (k, v) = item?;
                if candidate_scores.contains_key(&k.value()) {
                    continue;
                }
                if let Ok(sc) = serde_json::from_slice::<StoredChunk>(v.value()) {
                    let hay = format!("{} {} {}", sc.session_name, sc.participants, sc.transcript).to_lowercase();
                    let s: f64 = if terms.is_empty() {
                        0.5
                    } else {
                        terms
                            .iter()
                            .filter(|t| hay.contains(&t.to_lowercase()))
                            .map(|t| t.chars().count() as f64)
                            .sum()
                    };
                    if s > 0.0 || terms.is_empty() {
                        results.push(to_evidence(sc, s));
                    }
                }
            }
        }

        results.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.end_time.cmp(&a.end_time)));
        results.truncate(limit);
        Ok(results)
    }

    pub fn upsert_fact(
        &self,
        kind: MemoryFactKind,
        subject: &str,
        fact: &str,
        source_session_id: &str,
        source_session_name: &str,
        source_local_id: i64,
        importance: f64,
    ) -> Result<i64> {
        let now = Utc::now().timestamp();
        let write_txn = self.db.begin_write()?;
        let out_id: u64;
        {
            let mut facts_tbl = write_txn.open_table(FACTS_TABLE)?;
            let mut meta_tbl = write_txn.open_table(META_TABLE)?;

            let mut existing_match: Option<SemanticFact> = None;
            for item in facts_tbl.iter()? {
                let (_, v) = item?;
                if let Ok(sf) = serde_json::from_slice::<SemanticFact>(v.value()) {
                    if sf.subject == subject.trim() && sf.fact == fact.trim() {
                        existing_match = Some(sf);
                        break;
                    }
                }
            }

            if let Some(mut sf) = existing_match {
                out_id = sf.id as u64;
                sf.importance = sf.importance.max(importance.clamp(0.1, 1.0));
                sf.access_count += 1;
                sf.updated_at = now;
                let bytes = serde_json::to_vec(&sf)?;
                facts_tbl.insert(out_id, bytes.as_slice())?;
            } else {
                let next_id = meta_tbl.get("fact_seq")?.map(|v| v.value()).unwrap_or(1);
                out_id = next_id;
                meta_tbl.insert("fact_seq", next_id + 1)?;
                let sf = SemanticFact {
                    id: out_id as i64,
                    kind,
                    subject: subject.trim().to_string(),
                    fact: fact.trim().to_string(),
                    source_session_id: source_session_id.to_string(),
                    source_session_name: source_session_name.to_string(),
                    source_local_id,
                    importance: importance.clamp(0.1, 1.0),
                    access_count: 0,
                    pinned: false,
                    updated_at: now,
                    effective_score: importance,
                };
                let bytes = serde_json::to_vec(&sf)?;
                facts_tbl.insert(out_id, bytes.as_slice())?;
            }
        }
        write_txn.commit()?;
        Ok(out_id as i64)
    }

    pub fn recall_relevant_facts(&self, query: &str, limit: usize) -> Result<Vec<SemanticFact>> {
        let terms = extract_query_terms(query);
        let mut all = self.list_facts()?;
        for f in &mut all {
            let hay = format!("{} {}", f.subject, f.fact).to_lowercase();
            let bonus: f64 = terms
                .iter()
                .filter(|t| hay.contains(&t.to_lowercase()))
                .map(|t| t.chars().count() as f64 * 0.45)
                .sum();
            f.effective_score += bonus;
        }
        all.sort_by(|a, b| b.effective_score.total_cmp(&a.effective_score));
        all.truncate(limit);
        Ok(all)
    }

    pub fn list_facts(&self) -> Result<Vec<SemanticFact>> {
        let now = Utc::now().timestamp();
        let read_txn = self.db.begin_read()?;
        let facts_tbl = read_txn.open_table(FACTS_TABLE)?;
        let mut out = Vec::new();
        for item in facts_tbl.iter()? {
            let (_, v) = item?;
            if let Ok(mut sf) = serde_json::from_slice::<SemanticFact>(v.value()) {
                let age_days = ((now - sf.updated_at).max(0) as f64) / 86_400.0;
                let decay = (-0.03 * age_days).exp();
                let boost = 1.0 + ((sf.access_count.max(0) as f64) + 1.0).ln() * 0.15;
                sf.effective_score = if sf.pinned {
                    100.0 + sf.importance * boost
                } else {
                    sf.importance * decay * boost
                };
                out.push(sf);
            }
        }
        out.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated_at.cmp(&a.updated_at)));
        Ok(out)
    }

    pub fn toggle_pin_fact(&self, id: i64) -> Result<()> {
        let write_txn = self.db.begin_write()?;
        {
            let mut facts_tbl = write_txn.open_table(FACTS_TABLE)?;
            let existing = facts_tbl
                .get(id as u64)?
                .and_then(|raw| serde_json::from_slice::<SemanticFact>(raw.value()).ok());
            if let Some(mut sf) = existing {
                sf.pinned = !sf.pinned;
                let bytes = serde_json::to_vec(&sf)?;
                facts_tbl.insert(id as u64, bytes.as_slice())?;
            }
        }
        write_txn.commit()?;
        Ok(())
    }

    pub fn delete_fact(&self, id: i64) -> Result<()> {
        let write_txn = self.db.begin_write()?;
        {
            let mut facts_tbl = write_txn.open_table(FACTS_TABLE)?;
            let _ = facts_tbl.remove(id as u64)?;
        }
        write_txn.commit()?;
        Ok(())
    }

    pub fn stats(&self) -> CognitiveMemoryStats {
        let turns = self.working.recent();
        let working_chars = turns.iter().map(|t| t.content.len()).sum();
        let mut episodic_chunks = 0usize;
        let mut indexed_messages = 0usize;
        let mut semantic_facts = 0usize;
        let mut pinned_facts = 0usize;

        if let Ok(read_txn) = self.db.begin_read() {
            if let Ok(tbl) = read_txn.open_table(EPISODIC_TABLE) {
                if let Ok(iter) = tbl.iter() {
                    for item in iter.flatten() {
                        episodic_chunks += 1;
                        if let Ok(sc) = serde_json::from_slice::<StoredChunk>(item.1.value()) {
                            indexed_messages += sc.msg_count;
                        }
                    }
                }
            }
            if let Ok(ftbl) = read_txn.open_table(FACTS_TABLE) {
                if let Ok(iter) = ftbl.iter() {
                    for item in iter.flatten() {
                        semantic_facts += 1;
                        if let Ok(sf) = serde_json::from_slice::<SemanticFact>(item.1.value()) {
                            if sf.pinned {
                                pinned_facts += 1;
                            }
                        }
                    }
                }
            }
        }

        CognitiveMemoryStats {
            working_turns: turns.len(),
            working_chars,
            working_budget_chars: 6_000,
            episodic_chunks,
            indexed_messages,
            semantic_facts,
            pinned_facts,
        }
    }
}

fn store_chunk(
    chunks_tbl: &mut redb::Table<'_, u64, &[u8]>,
    postings_tbl: &mut redb::Table<'_, &str, &[u8]>,
    chunk_id: u64,
    session_id: &str,
    session_name: &str,
    batch: &[&ChatMessage],
) -> Result<()> {
    let mut participants = Vec::new();
    let mut lines = Vec::with_capacity(batch.len());
    for m in batch {
        if !participants.iter().any(|p: &String| p == &m.sender_name) {
            participants.push(m.sender_name.clone());
        }
        lines.push(format!("[#{} {}] {}", m.local_id, m.sender_name, m.parsed.searchable_text()));
    }
    let sc = StoredChunk {
        chunk_id,
        session_id: session_id.to_string(),
        session_name: session_name.to_string(),
        start_time: batch.first().map(|m| m.create_time).unwrap_or(0),
        end_time: batch.last().map(|m| m.create_time).unwrap_or(0),
        first_local_id: batch.first().map(|m| m.local_id).unwrap_or(0),
        last_local_id: batch.last().map(|m| m.local_id).unwrap_or(0),
        msg_count: batch.len(),
        participants: participants.join(", "),
        transcript: lines.join("\n"),
    };
    let encoded = serde_json::to_vec(&sc)?;
    chunks_tbl.insert(chunk_id, encoded.as_slice())?;

    let full_text = format!("{} {} {}", sc.session_name, sc.participants, sc.transcript);
    for term in extract_index_grams(&full_text) {
        let mut list: Vec<u64> = postings_tbl
            .get(term.as_str())?
            .and_then(|v| serde_json::from_slice(v.value()).ok())
            .unwrap_or_default();
        if !list.contains(&chunk_id) {
            list.push(chunk_id);
            let b = serde_json::to_vec(&list)?;
            postings_tbl.insert(term.as_str(), b.as_slice())?;
        }
    }
    Ok(())
}

fn to_evidence(sc: StoredChunk, score: f64) -> EpisodicEvidence {
    EpisodicEvidence {
        chunk_id: sc.chunk_id as i64,
        session_id: sc.session_id,
        session_name: sc.session_name,
        start_time: sc.start_time,
        end_time: sc.end_time,
        first_local_id: sc.first_local_id,
        last_local_id: sc.last_local_id,
        participants: sc.participants,
        transcript: sc.transcript,
        score,
    }
}

fn extract_index_grams(text: &str) -> Vec<String> {
    let mut grams = Vec::new();
    let lower = text.to_lowercase();
    let cleaned: String = lower.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    for tok in cleaned.split_whitespace() {
        let chars: Vec<char> = tok.chars().collect();
        if chars.iter().all(|c| c.is_ascii()) {
            if chars.len() >= 2 && grams.len() < 120 {
                grams.push(tok.to_string());
            }
        } else {
            for win in chars.windows(2).take(60) {
                grams.push(win.iter().collect());
            }
        }
    }
    grams.sort();
    grams.dedup();
    grams
}

fn extract_query_terms(query: &str) -> Vec<String> {
    extract_index_grams(query).into_iter().take(20).collect()
}
