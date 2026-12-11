use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use md5::{Digest as _, Md5};
use parking_lot::RwLock;

use crate::discovery::{account_id_hash, derive_account_wxid};
use crate::media::{
    decrypt_wechat_dat_bytes, find_cached_sticker_bytes, find_session_dat_candidates,
    find_session_video_files, strip_dat_suffix, V4ImageCipher,
};
use crate::parser::{
    decode_binary_payload, decode_wechat_content, format_session_preview,
    parse_message_body_with_subtype, split_chatroom_sender_prefix,
};
use crate::sqlcipher::decrypt_db_with_wal_cached;
use crate::types::{ChatMessage, GroupMemberProfile, SessionSummary};
use crate::winsqlite::{query_sqlite_rows, visit_sqlite_rows, SqlVal};

pub struct WcdbConnection {
    pub account_root: PathBuf,
    pub wxid: String,
    hex_key: String,
    cache_dir: PathBuf,
    contact_names: RwLock<HashMap<String, (String, String, String)>>, // username -> (remark, nick_name, alias/微信号)
    strict_history_catalog: RwLock<Option<HashMap<String, Vec<(PathBuf, String, bool)>>>>,
    shard_catalog: RwLock<Option<HashMap<String, Vec<(PathBuf, String, bool)>>>>,
    image_cipher: RwLock<Option<V4ImageCipher>>,
    hardlink_map: RwLock<Option<HashMap<String, PathBuf>>>,
}

impl WcdbConnection {
    pub fn open(_resource_root: &Path, account_root: &Path, hex_key: &str) -> Result<Self> {
        let session_enc = find_session_db(account_root)
            .ok_or_else(|| anyhow!("未找到微信 4.x session.db: {}", account_root.display()))?;

        let acc_hash = &account_id_hash(account_root)[..16];
        let cache_dir = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("HuiTrail")
            .join("plain-cache")
            .join(acc_hash);
        fs::create_dir_all(&cache_dir)?;

        // 先对 session.db 执行 Page 1 512-bit HMAC 校验与 WAL 合并解密
        let _ = decrypt_db_with_wal_cached(&session_enc, hex_key, &cache_dir)?;

        let dir_name = account_root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let wxid = derive_account_wxid(&dir_name).unwrap_or(dir_name);

        let cipher = V4ImageCipher::auto_derive(account_root, &wxid);
        let conn = Self {
            account_root: account_root.to_path_buf(),
            wxid,
            hex_key: hex_key.trim().to_string(),
            cache_dir,
            contact_names: RwLock::new(HashMap::new()),
            strict_history_catalog: RwLock::new(None),
            shard_catalog: RwLock::new(None),
            image_cipher: RwLock::new(cipher),
            hardlink_map: RwLock::new(None),
        };
        conn.load_contacts_best_effort();
        Ok(conn)
    }

    fn load_contacts_best_effort(&self) {
        let contact_db = self
            .account_root
            .join("db_storage")
            .join("contact")
            .join("contact.db");
        if !contact_db.is_file() {
            return;
        }
        let Ok(plain) = decrypt_db_with_wal_cached(&contact_db, &self.hex_key, &self.cache_dir) else {
            return;
        };
        // 动态探测 contact 表名（兼容 contact / WCContact）
        let Ok(tables) = query_sqlite_rows(
            &plain,
            "SELECT name FROM sqlite_master WHERE type='table'",
        ) else {
            return;
        };
        let mut map = self.contact_names.write();
        for t in tables {
            let Some(tname) = t.get("name").and_then(SqlVal::as_str) else { continue };
            if tname.eq_ignore_ascii_case("contact")
                || tname.eq_ignore_ascii_case("stranger")
                || tname.eq_ignore_ascii_case("chat_room")
            {
                if let Ok(rows) = query_sqlite_rows(&plain, &format!("SELECT * FROM \"{tname}\"")) {
                    for r in rows {
                        let u = pick_text(&r, &["username", "user_name", "usrname"]);
                        if u.is_empty() {
                            continue;
                        }
                        let remark = pick_text(&r, &["remark", "con_remark"]);
                        let nick = pick_text(&r, &["nick_name", "nickname"]);
                        let alias = pick_text(&r, &["alias"]);
                        if !remark.is_empty() || !nick.is_empty() || !alias.is_empty() {
                            let entry = map
                                .entry(u)
                                .or_insert_with(|| (String::new(), String::new(), String::new()));
                            if !remark.is_empty() {
                                entry.0 = remark;
                            }
                            if !nick.is_empty() && entry.1.is_empty() {
                                entry.1 = nick;
                            }
                            if !alias.is_empty() && entry.2.is_empty() {
                                entry.2 = alias;
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn fetch_sessions(&self) -> Result<Vec<SessionSummary>> {
        let session_enc = find_session_db(&self.account_root)
            .ok_or_else(|| anyhow!("未找到 session.db"))?;
        let plain = decrypt_db_with_wal_cached(&session_enc, &self.hex_key, &self.cache_dir)?;

        let tables = query_sqlite_rows(
            &plain,
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let session_table = tables
            .iter()
            .filter_map(|r| r.get("name").and_then(SqlVal::as_str))
            .find(|n| n.to_lowercase().contains("session"))
            .unwrap_or("SessionTable");

        let rows = query_sqlite_rows(&plain, &format!("SELECT * FROM \"{session_table}\""))?;
        let contacts = self.contact_names.read();
        let mut sessions = Vec::new();

        for row in &rows {
            let username = pick_text(row, &["username", "user_name", "usrname", "strusrname", "talker"]);
            if username.is_empty()
                || username.starts_with("fake_")
                || username.starts_with('@')
                || username.ends_with("sessionholder")
            {
                continue;
            }
            let (c_remark, c_nick, _c_alias) = contacts.get(&username).cloned().unwrap_or_default();
            let row_nick = pick_text(row, &["nickname", "nick_name", "display_name"]);
            let wechat_nickname = if !c_nick.is_empty() { c_nick } else { row_nick };
            let display_name = if !c_remark.is_empty() {
                c_remark.clone()
            } else if !wechat_nickname.is_empty() {
                wechat_nickname.clone()
            } else {
                username.clone()
            };
            let is_group = username.ends_with("@chatroom");
            let last_timestamp = pick_timestamp(
                row,
                &["last_timestamp", "sort_timestamp", "last_msg_locald_time", "timestamp", "create_time"],
            );
            let raw_preview = pick_content_field(row, &["summary", "draft", "content", "digest"]);
            let last_preview = format_session_preview(&raw_preview, is_group);

            sessions.push(SessionSummary {
                is_group,
                wxid: username.clone(),
                username,
                display_name,
                remark: c_remark,
                wechat_nickname,
                is_muted: false,
                avatar_url: None,
                last_timestamp,
                last_preview,
            });
        }

        sessions.sort_by(|a, b| b.last_timestamp.cmp(&a.last_timestamp));
        Ok(sessions)
    }

    pub fn fetch_messages_bounded(&self, session_id: &str, limit: usize) -> Result<Vec<ChatMessage>> {
        let capped = limit.clamp(1, 20_000);
        let is_group = session_id.ends_with("@chatroom");
        let mut md5_hasher = Md5::new();
        md5_hasher.update(session_id.as_bytes());
        let target_table = format!("msg_{}", hex::encode(md5_hasher.finalize()));
        let hit_shards = self.resolve_shards_for_table(&target_table)?;
        if hit_shards.is_empty() {
            return Ok(Vec::new());
        }

        let contacts = self.contact_names.read();
        let mut all_msgs: Vec<ChatMessage> = Vec::new();

        for (shard, tbl, has_name2id) in hit_shards {
            let Ok(plain) = decrypt_db_with_wal_cached(&shard, &self.hex_key, &self.cache_dir) else {
                continue;
            };

            let sql = if has_name2id {
                format!(
                    "SELECT m.*, n.user_name AS _joined_sender FROM \"{tbl}\" m LEFT JOIN Name2Id n ON n.rowid = m.real_sender_id ORDER BY m.create_time DESC, m.local_id DESC LIMIT {capped}"
                )
            } else {
                format!(
                    "SELECT * FROM \"{tbl}\" ORDER BY create_time DESC, local_id DESC LIMIT {capped}"
                )
            };

            if let Ok(rows) = query_sqlite_rows(&plain, &sql) {
                for r in &rows {
                    all_msgs.push(parse_sql_message_row(
                        r,
                        session_id,
                        is_group,
                        &self.wxid,
                        &contacts,
                    ));
                }
            }
        }

        all_msgs.sort_by_key(|m| (m.create_time, m.local_id));
        all_msgs.dedup_by(|a, b| {
            (a.server_id.is_some() && a.server_id == b.server_id)
                || (a.local_id == b.local_id && a.create_time == b.create_time)
        });
        if all_msgs.len() > capped {
            all_msgs = all_msgs.split_off(all_msgs.len() - capped);
        }
        Ok(all_msgs)
    }

    pub fn refresh_history_catalog(&self) -> Result<()> {
        self.resolve_shards("", true).map(|_| ())
    }

    /// Streams one shard at a time and holds only one archive batch in memory.
    pub fn visit_message_history(
        &self, session_id: &str, mut visit: impl FnMut(&[ChatMessage]) -> Result<()>,
    ) -> Result<()> {
        const PAGE: usize = 500;
        let mut hash = Md5::new();
        hash.update(session_id.as_bytes());
        let table = format!("msg_{}", hex::encode(hash.finalize()));
        let shards = self.resolve_shards_for_history(&table)?;
        let contacts = self.contact_names.read().clone();
        let mut batch = Vec::with_capacity(PAGE);
        // Write older shards first so overlapping records prefer the newest shard.
        for (shard, table, has_names) in shards.into_iter().rev() {
            let plain = decrypt_db_with_wal_cached(&shard, &self.hex_key, &self.cache_dir)?;
            let (fields, join) = if has_names {
                ("m.*, n.user_name AS _joined_sender", "LEFT JOIN Name2Id n ON n.rowid=m.real_sender_id")
            } else { ("m.*", "") };
            let sql = format!("SELECT {fields} FROM \"{table}\" m {join}");
            visit_sqlite_rows(&plain, &sql, |row| {
                batch.push(parse_sql_message_row(&row, session_id, session_id.ends_with("@chatroom"), &self.wxid, &contacts));
                if batch.len() == PAGE {
                    visit(&batch)?;
                    batch.clear();
                }
                Ok(())
            })?;
        }
        if !batch.is_empty() { visit(&batch)?; }
        Ok(())
    }

    fn resolve_shards_for_history(&self, table: &str) -> Result<Vec<(PathBuf, String, bool)>> {
        if let Some(catalog) = self.strict_history_catalog.read().as_ref() {
            return Ok(catalog.get(table).cloned().unwrap_or_default());
        }
        self.resolve_shards(table, true)
    }

    /// O(1) 缓存各分片表目录，避免每次切换会话重复打开全部 message_*.db 扫描 sqlite_master
    fn resolve_shards_for_table(&self, target_lower: &str) -> Result<Vec<(PathBuf, String, bool)>> {
        self.resolve_shards(target_lower, false)
    }

    fn resolve_shards(&self, target_lower: &str, strict: bool) -> Result<Vec<(PathBuf, String, bool)>> {
        if !strict {
            if let Some(found) = self.shard_catalog.read().as_ref().and_then(|catalog| catalog.get(target_lower)) {
                return Ok(found.clone());
            }
        }
        let msg_dir = self.account_root.join("db_storage").join("message");
        if !msg_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut shard_files: Vec<PathBuf> = fs::read_dir(&msg_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .map(is_canonical_message_shard)
                    .unwrap_or(false)
            })
            .collect();
        shard_files.sort_by(|a, b| {
            let ma = fs::metadata(a).and_then(|m| m.modified()).ok();
            let mb = fs::metadata(b).and_then(|m| m.modified()).ok();
            mb.cmp(&ma)
        });

        let mut map: HashMap<String, Vec<(PathBuf, String, bool)>> = HashMap::new();
        for shard in shard_files {
            let tables = match decrypt_db_with_wal_cached(&shard, &self.hex_key, &self.cache_dir)
                .and_then(|plain| query_sqlite_rows(&plain, "SELECT name FROM sqlite_master WHERE type='table'"))
            {
                Ok(tables) => tables,
                Err(error) if strict => return Err(error.context(format!("归档时无法读取分片 {}", shard.display()))),
                Err(_) => continue,
            };
            let has_name2id = tables.iter().any(|t| {
                t.get("name")
                    .and_then(SqlVal::as_str)
                    .map(|n| n.eq_ignore_ascii_case("Name2Id"))
                    .unwrap_or(false)
            });
            for t in &tables {
                if let Some(n) = t.get("name").and_then(SqlVal::as_str) {
                    let low = n.to_ascii_lowercase();
                    if low.starts_with("msg_") {
                        map.entry(low).or_default().push((shard.clone(), n.to_string(), has_name2id));
                    }
                }
            }
        }
        let res = map.get(target_lower).cloned().unwrap_or_default();
        if strict { *self.strict_history_catalog.write() = Some(map); }
        else { *self.shard_catalog.write() = Some(map); }
        Ok(res)
    }

    /// 按需解密并加载单条聊天图片或缓存表情字节流（纯 Rust 零外部进程）
    pub fn load_message_media_bytes(&self, msg: &ChatMessage, prefer_thumb: bool) -> Option<Vec<u8>> {
        match &msg.parsed {
            crate::types::ParsedMessageBody::Sticker { md5: Some(m), .. } => {
                find_cached_sticker_bytes(&self.account_root, m)
            }
            crate::types::ParsedMessageBody::Image { md5, dat_name } => {
                let cipher = {
                    let mut guard = self.image_cipher.write();
                    if guard.is_none() {
                        *guard = V4ImageCipher::auto_derive(&self.account_root, &self.wxid);
                    }
                    guard.clone()?
                };
                let mut keys = Vec::new();
                if let Some(d) = dat_name.as_ref().filter(|s| !s.is_empty()) {
                    keys.push(d.clone());
                }
                if let Some(m) = md5.as_ref().filter(|s| !s.is_empty()) {
                    if !keys.contains(m) {
                        keys.push(m.clone());
                    }
                }
                let mut candidates = find_session_dat_candidates(
                    &self.account_root,
                    &msg.session_id,
                    msg.create_time,
                    &keys,
                    prefer_thumb,
                );
                if candidates.is_empty() {
                    if let Some(hl_path) = self.lookup_hardlink_path(&keys) {
                        if let Some(dir) = hl_path.parent() {
                            let stem = strip_dat_suffix(&hl_path.to_string_lossy());
                            for sfx in ["_t.dat", "_t_W.dat", ".dat", "_W.dat", "_hd.dat"] {
                                let p = dir.join(format!("{stem}{sfx}"));
                                if p.is_file() {
                                    candidates.push(p);
                                }
                            }
                        }
                        if hl_path.is_file() {
                            candidates.push(hl_path);
                        }
                    }
                }
                for path in candidates {
                    if let Ok(raw) = fs::read(&path) {
                        if let Some(img) = decrypt_wechat_dat_bytes(&raw, &cipher) {
                            return Some(img);
                        }
                    }
                }
                None
            }
            crate::types::ParsedMessageBody::Video { .. } => {
                let (_mp4, thumb) = self.resolve_message_video_files(msg);
                thumb.and_then(|tp| fs::read(tp).ok())
            }
            _ => None,
        }
    }

    /// 解析微信 4.x 视频消息对应的本地未加密 `.mp4` 原片路径与 `_thumb.jpg` 缩略图路径
    pub fn resolve_message_video_files(&self, msg: &ChatMessage) -> (Option<PathBuf>, Option<PathBuf>) {
        let mut keys = Vec::new();
        if let crate::types::ParsedMessageBody::Video { md5, video_stem, .. } = &msg.parsed {
            if let Some(s) = video_stem.as_ref().filter(|x| !x.is_empty()) {
                keys.push(s.clone());
            }
            if let Some(m) = md5.as_ref().filter(|x| !x.is_empty()) {
                if !keys.contains(m) {
                    keys.push(m.clone());
                }
            }
        }
        find_session_video_files(&self.account_root, msg.create_time, &keys)
    }

    fn lookup_hardlink_path(&self, keys: &[String]) -> Option<PathBuf> {
        if self.hardlink_map.read().is_none() {
            let mut built = HashMap::new();
            let hl_db = self.account_root.join("db_storage").join("hardlink").join("hardlink.db");
            if hl_db.is_file() {
                if let Ok(plain) = decrypt_db_with_wal_cached(&hl_db, &self.hex_key, &self.cache_dir) {
                    let mut dirs = HashMap::new();
                    if let Ok(drows) = query_sqlite_rows(&plain, "SELECT rowid AS _rid, * FROM dir2id") {
                        for r in drows {
                            let id = pick_raw_i64(&r, &["_rid", "rowid", "dir_id"]);
                            let name = pick_text(&r, &["username", "dir_name", "name"]);
                            if id > 0 && !name.is_empty() {
                                dirs.insert(id, name);
                            }
                        }
                    }
                    if let Ok(tbls) = query_sqlite_rows(&plain, "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'image_hardlink_info%'") {
                        for t in tbls {
                            let Some(tn) = t.get("name").and_then(SqlVal::as_str) else { continue };
                            if let Ok(rows) = query_sqlite_rows(&plain, &format!("SELECT * FROM \"{tn}\"")) {
                                for r in rows {
                                    let md5 = pick_text(&r, &["md5"]).to_ascii_lowercase();
                                    let fname = pick_text(&r, &["file_name", "filename"]);
                                    let d1 = dirs.get(&pick_raw_i64(&r, &["dir1"])).cloned().unwrap_or_default();
                                    let d2 = dirs.get(&pick_raw_i64(&r, &["dir2"])).cloned().unwrap_or_default();
                                    if !md5.is_empty() && !fname.is_empty() {
                                        let rel = self.account_root.join("msg").join("attach").join(d1).join(d2).join("Img").join(fname);
                                        built.insert(md5, rel);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            *self.hardlink_map.write() = Some(built);
        }
        let guard = self.hardlink_map.read();
        let map = guard.as_ref()?;
        for k in keys {
            if let Some(p) = map.get(&k.to_ascii_lowercase()) {
                return Some(p.clone());
            }
        }
        None
    }

    pub fn lookup_wechat_id(&self, wxid: &str) -> String {
        self.contact_names
            .read()
            .get(wxid)
            .map(|(_, _, alias)| alias.clone())
            .unwrap_or_default()
    }

    /// 读取群聊完整成员名录（含原始 `wxid`、自定义微信号 `alias`、微信昵称、备注与群主身份）
    pub fn fetch_group_members(&self, chatroom_id: &str) -> Result<Vec<GroupMemberProfile>> {
        let contact_db = self
            .account_root
            .join("db_storage")
            .join("contact")
            .join("contact.db");
        if !contact_db.is_file() {
            return Ok(Vec::new());
        }
        let plain = decrypt_db_with_wal_cached(&contact_db, &self.hex_key, &self.cache_dir)?;
        let esc = chatroom_id.replace('\'', "''");
        let sql = format!(
            "SELECT n.username AS wxid, \
                    COALESCE(ct.alias, st.alias, '') AS wechat_id, \
                    COALESCE(ct.nick_name, st.nick_name, '') AS nick_name, \
                    COALESCE(ct.remark, st.remark, '') AS remark, \
                    COALESCE(ct.small_head_url, ct.big_head_url, st.small_head_url, '') AS head_url, \
                    COALESCE(ct.description, st.description, '') AS description, \
                    COALESCE(cr.owner, '') AS owner_wxid \
             FROM chatroom_member cm \
             JOIN name2id r ON r.rowid = cm.room_id \
             JOIN name2id n ON n.rowid = cm.member_id \
             LEFT JOIN contact ct ON ct.username = n.username \
             LEFT JOIN stranger st ON st.username = n.username \
             LEFT JOIN chat_room cr ON cr.username = r.username \
             WHERE r.username = '{esc}'"
        );
        let rows = query_sqlite_rows(&plain, &sql).unwrap_or_default();
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let wxid = pick_text(&r, &["wxid"]);
            if wxid.is_empty() {
                continue;
            }
            let owner = pick_text(&r, &["owner_wxid"]);
            out.push(GroupMemberProfile {
                chatroom_id: chatroom_id.to_string(),
                is_owner: !owner.is_empty() && owner == wxid,
                wechat_id: pick_text(&r, &["wechat_id"]),
                nickname: pick_text(&r, &["nick_name"]),
                remark: pick_text(&r, &["remark"]),
                avatar_url: pick_text(&r, &["head_url"]),
                description: pick_text(&r, &["description"]),
                wxid,
            });
        }
        out.sort_by(|a, b| {
            b.is_owner
                .cmp(&a.is_owner)
                .then_with(|| b.wechat_id.is_empty().cmp(&a.wechat_id.is_empty()).reverse())
                .then_with(|| a.wxid.cmp(&b.wxid))
        });
        Ok(out)
    }

    /// 从 `emoticon.db` 查询表情包的公开 `thumb_url` / `cdn_url`
    pub fn lookup_emoticon_url(&self, target_md5: &str) -> Option<String> {
        let clean = target_md5.trim().to_ascii_lowercase();
        if clean.len() != 32 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        for sub in ["emoticon", "emotion"] {
            let db = self.account_root.join("db_storage").join(sub).join("emoticon.db");
            if !db.is_file() {
                continue;
            }
            let Ok(plain) = decrypt_db_with_wal_cached(&db, &self.hex_key, &self.cache_dir) else {
                continue;
            };
            let Ok(tbls) = query_sqlite_rows(&plain, "SELECT name FROM sqlite_master WHERE type='table'") else {
                continue;
            };
            for t in tbls {
                let Some(tn) = t.get("name").and_then(SqlVal::as_str) else { continue };
                if !tn.to_ascii_lowercase().contains("emoticon") {
                    continue;
                }
                let sql = format!("SELECT * FROM \"{tn}\" WHERE lower(md5)='{clean}' LIMIT 1");
                if let Ok(rows) = query_sqlite_rows(&plain, &sql) {
                    if let Some(r) = rows.first() {
                        let u = pick_text(r, &["thumb_url", "cdn_url", "cdnurl", "thumburl"]);
                        if u.starts_with("http") {
                            return Some(u);
                        }
                    }
                }
            }
        }
        None
    }
}

fn find_session_db(account_root: &Path) -> Option<PathBuf> {
    for rel in [
        PathBuf::from("db_storage").join("session").join("session.db"),
        PathBuf::from("db_storage").join("session.db"),
    ] {
        let p = account_root.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn pick_text(row: &HashMap<String, SqlVal>, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(val) = row.get(k) {
            match val {
                SqlVal::Text(s) if !s.trim().is_empty() => return s.trim().to_string(),
                SqlVal::Int(n) => return n.to_string(),
                SqlVal::Blob(b) if !b.is_empty() => {
                    let s = decode_binary_payload(b);
                    if !s.trim().is_empty() {
                        return s.trim().to_string();
                    }
                }
                _ => {}
            }
        }
    }
    String::new()
}

fn pick_raw_i64(row: &HashMap<String, SqlVal>, keys: &[&str]) -> i64 {
    for &k in keys {
        if let Some(n) = row.get(k).and_then(SqlVal::as_i64) {
            if n != 0 {
                return n;
            }
        }
    }
    0
}

fn pick_timestamp(row: &HashMap<String, SqlVal>, keys: &[&str]) -> i64 {
    let n = pick_raw_i64(row, keys);
    if n > 1_000_000_000_000 {
        n / 1000
    } else {
        n
    }
}

fn pick_content_field(row: &HashMap<String, SqlVal>, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(val) = row.get(k) {
            match val {
                SqlVal::Blob(b) if !b.is_empty() => {
                    let s = decode_binary_payload(b);
                    if !s.is_empty() {
                        return s;
                    }
                }
                SqlVal::Text(s) if !s.trim().is_empty() => {
                    let s2 = decode_wechat_content(Some(s), None);
                    if !s2.is_empty() {
                        return s2;
                    }
                }
                _ => {}
            }
        }
    }
    String::new()
}

fn is_canonical_message_shard(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".db") else {
        return false;
    };
    if stem == "message" || stem == "biz_message" {
        return true;
    }
    if let Some(rest) = stem.strip_prefix("message_").or_else(|| stem.strip_prefix("biz_message_")) {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn parse_sql_message_row(
    row: &HashMap<String, SqlVal>,
    session_id: &str,
    is_group: bool,
    my_wxid: &str,
    contacts: &HashMap<String, (String, String, String)>,
) -> ChatMessage {
    // 注意：绝不能读取 packed_info_data！那是微信 4.x 二进制 Protobuf 同步元数据（会产生 □□□J□ 乱码）
    let decoded = {
        let cmp = pick_content_field(row, &["compress_content", "compressed_content"]);
        if !cmp.is_empty() {
            cmp
        } else {
            pick_content_field(row, &["message_content", "content", "strcontent", "msg_content"])
        }
    };
    let (prefix_sender, clean_body) = split_chatroom_sender_prefix(&decoded, is_group);
    let mut sender_id = pick_text(row, &["_joined_sender", "sender_username", "sender"]);
    if sender_id.is_empty() {
        sender_id = prefix_sender.unwrap_or_else(|| session_id.to_string());
    }
    let is_self = pick_raw_i64(row, &["computed_is_send", "is_send", "issend", "des"]) == 1
        || (!my_wxid.is_empty()
            && (sender_id.eq_ignore_ascii_case(my_wxid)
                || sender_id.starts_with(&format!("{my_wxid}_"))));

    // 微信 4.x local_type 支持 64 位复合打包：(sub_type << 32) | base_type
    let raw_type = pick_raw_i64(row, &["local_type", "type", "message_type"]);
    let base_type = (raw_type & 0xFFFF_FFFF) as i32;
    let sub_type_hint = ((raw_type as u64) >> 32) as i32;
    let message_type = if base_type == 0 { 1 } else { base_type };

    let sender_name = if is_self {
        "我".to_string()
    } else if let Some((rem, nick, _alias)) = contacts.get(&sender_id) {
        if !rem.is_empty() {
            rem.clone()
        } else if !nick.is_empty() {
            nick.clone()
        } else {
            sender_id.clone()
        }
    } else {
        sender_id.clone()
    };

    let mut parsed = parse_message_body_with_subtype(clean_body, message_type, sub_type_hint);
    match &mut parsed {
        crate::types::ParsedMessageBody::Image { dat_name, .. } => {
            *dat_name = extract_packed_hex_token(row);
        }
        crate::types::ParsedMessageBody::Video { video_stem, .. } => {
            *video_stem = extract_packed_hex_token(row);
        }
        crate::types::ParsedMessageBody::Sticker { md5, .. } if md5.is_none() => {
            *md5 = extract_packed_hex_token(row).filter(|s| s.len() == 32);
        }
        _ => {}
    }

    ChatMessage {
        local_id: pick_raw_i64(row, &["local_id", "meslocalid", "id"]),
        server_id: {
            let s = pick_text(row, &["server_id", "svrid"]);
            (!s.is_empty() && s != "0").then_some(s)
        },
        session_id: session_id.to_string(),
        create_time: pick_timestamp(row, &["create_time", "createtime"]),
        is_self,
        message_type,
        sender_id,
        sender_name,
        raw_content: clean_body.to_string(),
        parsed,
    }
}

/// 仅针对图片/表情消息，从二进制 `packed_info_data` 提取本地 `.dat` 文件名哈希（绝不当作文本展示）
fn extract_packed_hex_token(row: &HashMap<String, SqlVal>) -> Option<String> {
    let bytes: Vec<u8> = match row.get("packed_info_data")? {
        SqlVal::Blob(b) => b.clone(),
        SqlVal::Text(s) => hex::decode(s.trim()).unwrap_or_else(|_| s.as_bytes().to_vec()),
        _ => return None,
    };
    let mut current = String::new();
    let mut best: Option<String> = None;
    for &b in &bytes {
        let ch = b as char;
        if ch.is_ascii_hexdigit() {
            current.push(ch.to_ascii_lowercase());
        } else {
            if current.len() >= 16 && current.len() <= 64 {
                if best.as_ref().map(|x| current.len() > x.len()).unwrap_or(true) {
                    best = Some(current.clone());
                }
            }
            current.clear();
        }
    }
    if current.len() >= 16 && current.len() <= 64 {
        if best.as_ref().map(|x| current.len() > x.len()).unwrap_or(true) {
            best = Some(current);
        }
    }
    best
}
