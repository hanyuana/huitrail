use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::types::{ChatMessage, GroupMemberProfile, ParsedMessageBody, SessionSummary};
use crate::wcdb_ffi::WcdbConnection;
use crate::winsqlite::{exec_sqlite_rw, query_sqlite_rows, SqlVal};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageFilterRules {
    pub ignore_images_stickers: bool,
    pub ignore_system_recall: bool,
    pub ignore_links_cards: bool,
    pub ignore_voice_video: bool,
    pub min_text_chars: usize,
    pub blocked_keywords_raw: String,
    pub blocked_senders_raw: String,
}

impl Default for MessageFilterRules {
    fn default() -> Self {
        Self {
            ignore_images_stickers: false,
            ignore_system_recall: true,
            ignore_links_cards: false,
            ignore_voice_video: false,
            min_text_chars: 0,
            blocked_keywords_raw: String::new(),
            blocked_senders_raw: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorConfig {
    pub auto_sync_enabled: bool,
    pub interval_secs: u64,
    pub sync_limit_per_session: usize,
    pub watched_sessions: HashSet<String>,
    pub filters: MessageFilterRules,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            auto_sync_enabled: true,
            interval_secs: 10,
            sync_limit_per_session: 500,
            watched_sessions: HashSet::new(),
            filters: MessageFilterRules::default(),
        }
    }
}

impl MessageFilterRules {
    /// 返回 `true` 表示保留监控；返回 `false` 表示命中过滤规则、放弃监控不入库
    pub fn should_keep(&self, msg: &ChatMessage) -> bool {
        match &msg.parsed {
            ParsedMessageBody::Image { .. } | ParsedMessageBody::Sticker { .. } => {
                if self.ignore_images_stickers {
                    return false;
                }
            }
            ParsedMessageBody::System { .. } => {
                if self.ignore_system_recall {
                    return false;
                }
            }
            ParsedMessageBody::Share { .. } => {
                if self.ignore_links_cards {
                    return false;
                }
            }
            ParsedMessageBody::Voice { .. } | ParsedMessageBody::Video { .. } => {
                if self.ignore_voice_video {
                    return false;
                }
            }
            ParsedMessageBody::Text { text } => {
                if self.min_text_chars > 0 && text.trim().chars().count() < self.min_text_chars {
                    return false;
                }
            }
            _ => {}
        }

        let sender_tokens = split_rule_tokens(&self.blocked_senders_raw);
        if !sender_tokens.is_empty() {
            let sid = msg.sender_id.to_lowercase();
            let sname = msg.sender_name.to_lowercase();
            if sender_tokens.iter().any(|t| sid.contains(t) || sname.contains(t)) {
                return false;
            }
        }

        let kw_tokens = split_rule_tokens(&self.blocked_keywords_raw);
        if !kw_tokens.is_empty() {
            let body = msg.parsed.searchable_text().to_lowercase();
            if kw_tokens.iter().any(|kw| body.contains(kw)) {
                return false;
            }
        }
        true
    }
}

fn split_rule_tokens(raw: &str) -> Vec<String> {
    raw.split([',', '，', ';', '；', '\n', '|'])
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

impl MonitorConfig {
    pub fn load(app_data_dir: &Path) -> Self {
        let p = app_data_dir.join("monitor_config.json");
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, app_data_dir: &Path) -> Result<()> {
        fs::create_dir_all(app_data_dir)?;
        let p = app_data_dir.join("monitor_config.json");
        fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMemberEvent {
    pub chatroom_id: String,
    pub chatroom_name: String,
    pub event_kind: String, // "left" (退群) | "joined" (进群)
    pub wxid: String,
    pub wechat_id: String,
    pub nickname: String,
    pub remark: String,
    pub detected_time: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArchiveWarehouseStats {
    pub db_path: String,
    pub db_size_bytes: u64,
    pub total_messages: i64,
    pub total_members: i64,
    pub total_with_wechat_id: i64,
    pub total_exit_events: i64,
    pub last_synced_messages: usize,
    pub last_skipped_messages: usize,
    pub last_sync_time: String,
}

pub struct ArchiveWarehouse {
    pub db_path: PathBuf,
}

impl ArchiveWarehouse {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(app_data_dir)?;
        let db_path = app_data_dir.join("wechat_archive.sqlite");
        exec_sqlite_rw(
            &db_path,
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS archived_messages (
                 session_id TEXT NOT NULL,
                 session_name TEXT NOT NULL,
                 local_id INTEGER NOT NULL,
                 server_id TEXT,
                 create_time INTEGER NOT NULL,
                 time_str TEXT NOT NULL,
                 sender_wxid TEXT NOT NULL,
                 sender_wechat_id TEXT NOT NULL,
                 sender_name TEXT NOT NULL,
                 is_self INTEGER NOT NULL,
                 message_type INTEGER NOT NULL,
                 content_text TEXT NOT NULL,
                 PRIMARY KEY (session_id, local_id, create_time)
             );
             CREATE INDEX IF NOT EXISTS idx_arch_msg_time ON archived_messages(create_time DESC);
             CREATE TABLE IF NOT EXISTS studio_messages (
                 account TEXT NOT NULL, session TEXT NOT NULL, stamp INTEGER NOT NULL,
                 local_id INTEGER NOT NULL, payload TEXT NOT NULL,
                 PRIMARY KEY(account, session, stamp, local_id)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS studio_imports (
                 account TEXT NOT NULL, session TEXT NOT NULL, imported_at INTEGER NOT NULL,
                 PRIMARY KEY(account, session)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS studio_vehicle_feeds (
                 account TEXT NOT NULL, session TEXT NOT NULL, published_at INTEGER NOT NULL,
                 payload TEXT NOT NULL, PRIMARY KEY(account, session)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS archived_group_members (
                 chatroom_id TEXT NOT NULL,
                 chatroom_name TEXT NOT NULL,
                 wxid TEXT NOT NULL,
                 wechat_id TEXT NOT NULL,
                 nickname TEXT NOT NULL,
                 remark TEXT NOT NULL,
                 is_owner INTEGER NOT NULL,
                 description TEXT NOT NULL,
                 avatar_url TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (chatroom_id, wxid)
             );
             CREATE TABLE IF NOT EXISTS group_member_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 chatroom_id TEXT NOT NULL,
                 chatroom_name TEXT NOT NULL,
                 event_kind TEXT NOT NULL,
                 wxid TEXT NOT NULL,
                 wechat_id TEXT NOT NULL,
                 nickname TEXT NOT NULL,
                 remark TEXT NOT NULL,
                 detected_at INTEGER NOT NULL
             );",
        )?;
        Ok(Self { db_path })
    }

    pub fn import_studio_history(
        &self, conn: &WcdbConnection, session: &str,
        mut progress: impl FnMut(usize),
    ) -> Result<usize> {
        let account = crate::discovery::account_id_hash(&conn.account_root);
        let session_sql = esc_sql(session);
        let mut count = 0;
        conn.visit_message_history(session, |batch| {
            use std::fmt::Write as _;
            let mut sql = String::from("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE;");
            for msg in batch {
                let payload = esc_sql(&serde_json::to_string(msg)?);
                write!(sql, "INSERT OR REPLACE INTO studio_messages VALUES ('{account}','{session_sql}',{},{},'{payload}');",
                    msg.create_time, msg.local_id)?;
            }
            sql.push_str("COMMIT;");
            exec_sqlite_rw(&self.db_path, &sql)?;
            count += batch.len();
            progress(count);
            Ok(())
        })?;
        exec_sqlite_rw(&self.db_path, &format!(
            "PRAGMA busy_timeout=5000; INSERT OR REPLACE INTO studio_imports VALUES ('{account}','{session_sql}',{});",
            Local::now().timestamp()
        ))?;
        let rows = query_sqlite_rows(&self.db_path, &format!(
            "SELECT COUNT(*) AS total FROM studio_messages WHERE account='{account}' AND session='{session_sql}'"
        ))?;
        rows.first().and_then(|row| row.get("total")).and_then(SqlVal::as_i64)
            .map(|n| n as usize).ok_or_else(|| anyhow::anyhow!("无法统计已归档消息"))
    }

    pub fn studio_history(
        &self, conn: &WcdbConnection, session: &str, limit: usize,
    ) -> Result<Option<Vec<ChatMessage>>> {
        let account = crate::discovery::account_id_hash(&conn.account_root);
        let session = esc_sql(session);
        let complete = query_sqlite_rows(&self.db_path, &format!(
            "SELECT imported_at FROM studio_imports WHERE account='{account}' AND session='{session}'"))?;
        if complete.is_empty() { return Ok(None); }
        let rows = query_sqlite_rows(&self.db_path, &format!(
            "SELECT payload FROM studio_messages WHERE account='{account}' AND session='{session}' ORDER BY stamp DESC, local_id DESC LIMIT {limit}"))?;
        rows.iter().rev().map(|row| {
            let payload = row.get("payload").and_then(SqlVal::as_str)
                .ok_or_else(|| anyhow::anyhow!("归档消息缺少正文"))?;
            Ok(serde_json::from_str(payload)?)
        }).collect::<Result<Vec<_>>>().map(Some)
    }

    pub fn publish_vehicle_feed(&self, conn: &WcdbConnection, session: &str, payload: &str) -> Result<()> {
        anyhow::ensure!(session.ends_with("@chatroom"), "仅群聊车源可以发布到车集");
        let account = crate::discovery::account_id_hash(&conn.account_root);
        let session = esc_sql(session);
        let payload = esc_sql(payload);
        exec_sqlite_rw(&self.db_path, &format!(
            "PRAGMA busy_timeout=5000; INSERT OR REPLACE INTO studio_vehicle_feeds VALUES ('{account}','{session}',{},'{payload}');",
            Local::now().timestamp()
        ))
    }

    pub fn sync_watched(
        &self,
        conn: &WcdbConnection,
        cfg: &MonitorConfig,
        sessions: &[SessionSummary],
    ) -> Result<(ArchiveWarehouseStats, Vec<(String, String, Vec<ChatMessage>)>)> {
        let mut kept_total = 0usize;
        let mut skipped_total = 0usize;
        let mut kept_batches = Vec::new();
        let now_ts = Local::now().timestamp();

        let mut sql = String::from("BEGIN TRANSACTION;\n");
        for sid in &cfg.watched_sessions {
            let sname = sessions
                .iter()
                .find(|s| &s.username == sid)
                .map(|s| s.display_name.as_str())
                .unwrap_or(sid.as_str());
            let msgs = conn
                .fetch_messages_bounded(sid, cfg.sync_limit_per_session.max(100))
                .unwrap_or_default();
            let mut session_kept = Vec::new();
            for m in msgs {
                if !cfg.filters.should_keep(&m) {
                    skipped_total += 1;
                    continue;
                }
                let wechat_id = conn.lookup_wechat_id(&m.sender_id);
                let tstr = Local
                    .timestamp_opt(m.create_time, 0)
                    .single()
                    .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_default();
                sql.push_str(&format!(
                    "INSERT OR REPLACE INTO archived_messages VALUES ('{}','{}',{},{},{},'{}','{}','{}','{}',{},{},'{}');\n",
                    esc_sql(&m.session_id),
                    esc_sql(sname),
                    m.local_id,
                    m.server_id.as_deref().map(|s| format!("'{}'", esc_sql(s))).unwrap_or_else(|| "NULL".into()),
                    m.create_time,
                    esc_sql(&tstr),
                    esc_sql(&m.sender_id),
                    esc_sql(&wechat_id),
                    esc_sql(&m.sender_name),
                    i32::from(m.is_self),
                    m.message_type,
                    esc_sql(&m.parsed.searchable_text()),
                ));
                kept_total += 1;
                session_kept.push(m);
            }
            if sid.ends_with("@chatroom") {
                if let Ok(members) = conn.fetch_group_members(sid) {
                    self.append_member_diff_and_upsert(&mut sql, sid, sname, &members, now_ts);
                }
            }
            if !session_kept.is_empty() {
                kept_batches.push((sid.clone(), sname.to_string(), session_kept));
            }
        }
        sql.push_str("COMMIT;");
        exec_sqlite_rw(&self.db_path, &sql)?;

        let mut st = self.stats();
        st.last_synced_messages = kept_total;
        st.last_skipped_messages = skipped_total;
        st.last_sync_time = Local::now().format("%H:%M:%S").to_string();
        Ok((st, kept_batches))
    }

    pub fn archive_group_members(
        &self,
        chatroom_id: &str,
        chatroom_name: &str,
        members: &[GroupMemberProfile],
    ) -> Result<ArchiveWarehouseStats> {
        let mut sql = String::from("BEGIN TRANSACTION;\n");
        append_members_sql(&mut sql, chatroom_id, chatroom_name, members, Local::now().timestamp());
        sql.push_str("COMMIT;");
        exec_sqlite_rw(&self.db_path, &sql)?;
        Ok(self.stats())
    }

    pub fn stats(&self) -> ArchiveWarehouseStats {
        let size = fs::metadata(&self.db_path).map(|m| m.len()).unwrap_or(0);
        let q_int = |q: &str| -> i64 {
            query_sqlite_rows(&self.db_path, q)
                .ok()
                .and_then(|r| r.first().and_then(|m| m.get("c")).and_then(SqlVal::as_i64))
                .unwrap_or(0)
        };
        ArchiveWarehouseStats {
            db_path: self.db_path.to_string_lossy().to_string(),
            db_size_bytes: size,
            total_messages: q_int("SELECT COUNT(*) AS c FROM archived_messages"),
            total_members: q_int("SELECT COUNT(*) AS c FROM archived_group_members"),
            total_with_wechat_id: q_int("SELECT COUNT(*) AS c FROM archived_group_members WHERE wechat_id != ''"),
            total_exit_events: q_int("SELECT COUNT(*) AS c FROM group_member_events WHERE event_kind = 'left'"),
            last_synced_messages: 0,
            last_skipped_messages: 0,
            last_sync_time: String::new(),
        }
    }

    pub fn list_member_events(&self, limit: usize) -> Vec<GroupMemberEvent> {
        let sql = format!("SELECT * FROM group_member_events ORDER BY id DESC LIMIT {}", limit.clamp(1, 200));
        let rows = query_sqlite_rows(&self.db_path, &sql).unwrap_or_default();
        rows.into_iter()
            .map(|r| {
                let ts = r.get("detected_at").and_then(SqlVal::as_i64).unwrap_or(0);
                let detected_time = Local
                    .timestamp_opt(ts, 0)
                    .single()
                    .map(|dt| dt.format("%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                let gs = |k: &str| r.get(k).and_then(SqlVal::as_str).unwrap_or("").to_string();
                GroupMemberEvent {
                    chatroom_id: gs("chatroom_id"),
                    chatroom_name: gs("chatroom_name"),
                    event_kind: gs("event_kind"),
                    wxid: gs("wxid"),
                    wechat_id: gs("wechat_id"),
                    nickname: gs("nickname"),
                    remark: gs("remark"),
                    detected_time,
                }
            })
            .collect()
    }

    fn append_member_diff_and_upsert(
        &self,
        sql: &mut String,
        cid: &str,
        cname: &str,
        current: &[GroupMemberProfile],
        ts: i64,
    ) {
        let prev_rows = query_sqlite_rows(
            &self.db_path,
            &format!("SELECT wxid, wechat_id, nickname, remark FROM archived_group_members WHERE chatroom_id = '{}'", esc_sql(cid)),
        )
        .unwrap_or_default();

        if !prev_rows.is_empty() {
            let cur_set: HashSet<&str> = current.iter().map(|m| m.wxid.as_str()).collect();
            let mut prev_set = HashSet::with_capacity(prev_rows.len());
            for r in &prev_rows {
                let wxid = r.get("wxid").and_then(SqlVal::as_str).unwrap_or("");
                if wxid.is_empty() {
                    continue;
                }
                prev_set.insert(wxid.to_string());
                if !cur_set.contains(wxid) {
                    let wid = r.get("wechat_id").and_then(SqlVal::as_str).unwrap_or("");
                    let nick = r.get("nickname").and_then(SqlVal::as_str).unwrap_or("");
                    let rem = r.get("remark").and_then(SqlVal::as_str).unwrap_or("");
                    sql.push_str(&format!(
                        "INSERT INTO group_member_events (chatroom_id,chatroom_name,event_kind,wxid,wechat_id,nickname,remark,detected_at) VALUES ('{}','{}','left','{}','{}','{}','{}',{ts});\n",
                        esc_sql(cid), esc_sql(cname), esc_sql(wxid), esc_sql(wid), esc_sql(nick), esc_sql(rem)
                    ));
                    sql.push_str(&format!(
                        "DELETE FROM archived_group_members WHERE chatroom_id='{}' AND wxid='{}';\n",
                        esc_sql(cid), esc_sql(wxid)
                    ));
                }
            }
            for gm in current {
                if !prev_set.contains(&gm.wxid) {
                    sql.push_str(&format!(
                        "INSERT INTO group_member_events (chatroom_id,chatroom_name,event_kind,wxid,wechat_id,nickname,remark,detected_at) VALUES ('{}','{}','joined','{}','{}','{}','{}',{ts});\n",
                        esc_sql(cid), esc_sql(cname), esc_sql(&gm.wxid), esc_sql(&gm.wechat_id), esc_sql(&gm.nickname), esc_sql(&gm.remark)
                    ));
                }
            }
        }
        append_members_sql(sql, cid, cname, current, ts);
    }
}

fn append_members_sql(sql: &mut String, cid: &str, cname: &str, members: &[GroupMemberProfile], ts: i64) {
    for gm in members {
        sql.push_str(&format!(
            "INSERT OR REPLACE INTO archived_group_members VALUES ('{}','{}','{}','{}','{}','{}',{},'{}','{}',{});\n",
            esc_sql(cid),
            esc_sql(cname),
            esc_sql(&gm.wxid),
            esc_sql(&gm.wechat_id),
            esc_sql(&gm.nickname),
            esc_sql(&gm.remark),
            i32::from(gm.is_owner),
            esc_sql(&gm.description),
            esc_sql(&gm.avatar_url),
            ts,
        ));
    }
}

pub fn export_members_csv(path: &Path, chatroom_name: &str, members: &[GroupMemberProfile]) -> Result<()> {
    let mut csv = String::from("\u{FEFF}群名称,身份,自定义微信号(alias),原始wxid,微信昵称,我的备注,个性签名\n");
    for m in members {
        let role = if m.is_owner { "群主" } else { "群成员" };
        csv.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            esc_csv(chatroom_name),
            role,
            esc_csv(&m.wechat_id),
            esc_csv(&m.wxid),
            esc_csv(&m.nickname),
            esc_csv(&m.remark),
            esc_csv(&m.description),
        ));
    }
    fs::write(path, csv)?;
    Ok(())
}

fn esc_sql(s: &str) -> String {
    s.replace('\'', "''").replace('\0', "")
}

fn esc_csv(s: &str) -> String {
    let clean = s.replace(['\r', '\n'], " ");
    format!("\"{}\"", clean.replace('"', "\"\""))
}
