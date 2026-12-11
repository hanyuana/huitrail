use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use anyhow::Result;
use chrono::{Local, Timelike, TimeZone};
use serde::{Deserialize, Serialize};

use crate::types::{ChatMessage, GroupMemberProfile};
use crate::wcdb_ffi::WcdbConnection;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeakerStat {
    pub wxid: String,
    pub wechat_id: String,
    pub display_name: String,
    pub msg_count: usize,
    pub ratio: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupAnalyticsSummary {
    pub total_messages: usize,
    pub active_speaker_count: usize,
    pub silent_member_count: usize,
    pub top_speakers: Vec<SpeakerStat>,
    pub silent_members: Vec<GroupMemberProfile>,
    pub hourly_counts: [u32; 24],
}

pub fn compute_group_analytics(
    messages: &[ChatMessage],
    members: &[GroupMemberProfile],
) -> GroupAnalyticsSummary {
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    let mut hourly = [0u32; 24];
    for m in messages {
        if m.message_type == 10000 || m.message_type == 10002 {
            continue;
        }
        let e = counts
            .entry(m.sender_id.clone())
            .or_insert_with(|| (m.sender_name.clone(), 0));
        e.1 += 1;
        if let Some(dt) = Local.timestamp_opt(m.create_time, 0).single() {
            hourly[dt.hour() as usize % 24] += 1;
        }
    }

    let member_alias: HashMap<&str, &str> = members
        .iter()
        .map(|gm| (gm.wxid.as_str(), gm.wechat_id.as_str()))
        .collect();
    let spoken_wxids: HashSet<&str> = counts.keys().map(String::as_str).collect();

    let total_valid: usize = counts.values().map(|(_, c)| *c).sum();
    let denom = total_valid.max(1) as f32;
    let mut top: Vec<SpeakerStat> = counts
        .iter()
        .map(|(wxid, (name, cnt))| SpeakerStat {
            wechat_id: member_alias.get(wxid.as_str()).copied().unwrap_or("").to_string(),
            wxid: wxid.clone(),
            display_name: name.clone(),
            msg_count: *cnt,
            ratio: *cnt as f32 / denom,
        })
        .collect();
    top.sort_by(|a, b| b.msg_count.cmp(&a.msg_count));
    let active_speaker_count = top.len();
    top.truncate(20);

    let silent_members: Vec<GroupMemberProfile> = members
        .iter()
        .filter(|gm| !spoken_wxids.contains(gm.wxid.as_str()))
        .cloned()
        .collect();

    GroupAnalyticsSummary {
        total_messages: valid_cnt(total_valid),
        active_speaker_count,
        silent_member_count: silent_members.len(),
        top_speakers: top,
        silent_members,
        hourly_counts: hourly,
    }
}

fn valid_cnt(n: usize) -> usize {
    n
}

pub fn export_messages_csv(
    path: &Path,
    session_name: &str,
    messages: &[ChatMessage],
    conn: Option<&WcdbConnection>,
) -> Result<()> {
    let mut csv = String::from("\u{FEFF}会话名称,消息ID,发送时间,发送人显示名,微信号(alias),原始wxid,消息类型,消息内容\n");
    for m in messages {
        let t = Local
            .timestamp_opt(m.create_time, 0)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        let alias = conn.map(|c| c.lookup_wechat_id(&m.sender_id)).unwrap_or_default();
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{}\n",
            q_csv(session_name),
            m.local_id,
            q_csv(&t),
            q_csv(&m.sender_name),
            q_csv(&alias),
            q_csv(&m.sender_id),
            m.message_type,
            q_csv(&m.parsed.searchable_text()),
        ));
    }
    fs::write(path, csv)?;
    Ok(())
}

pub fn export_messages_jsonl(
    path: &Path,
    session_name: &str,
    messages: &[ChatMessage],
    conn: Option<&WcdbConnection>,
) -> Result<()> {
    let mut out = String::new();
    for m in messages {
        let alias = conn.map(|c| c.lookup_wechat_id(&m.sender_id)).unwrap_or_default();
        let line = serde_json::json!({
            "sessionId": m.session_id,
            "sessionName": session_name,
            "localId": m.local_id,
            "timestamp": m.create_time,
            "senderName": m.sender_name,
            "senderWechatId": alias,
            "senderWxid": m.sender_id,
            "isSelf": m.is_self,
            "type": m.message_type,
            "content": m.parsed.searchable_text(),
        });
        out.push_str(&line.to_string());
        out.push('\n');
    }
    fs::write(path, out)?;
    Ok(())
}

pub fn export_messages_html(path: &Path, session_name: &str, messages: &[ChatMessage]) -> Result<()> {
    let mut items = String::new();
    for m in messages {
        let t = Local
            .timestamp_opt(m.create_time, 0)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let cls = if m.is_self { "row self" } else { "row peer" };
        items.push_str(&format!(
            "<div class=\"{cls}\"><div class=\"meta\">{} · {t}</div><div class=\"bub\">{}</div></div>\n",
            esc_html(&m.sender_name),
            esc_html(&m.parsed.searchable_text()).replace('\n', "<br/>"),
        ));
    }
    let html = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><title>{title}</title>\
<style>body{{margin:0;background:#F5F5F7;font:14px/1.6 -apple-system,'Microsoft YaHei',sans-serif;color:#141821}}\
.wrap{{max-width:780px;margin:28px auto;background:#FFF;border-radius:18px;padding:24px 28px;box-shadow:0 6px 24px rgba(15,23,42,.06)}}\
h1{{margin:0 0 4px;font-size:20px}}.sub{{color:#8C96A8;font-size:12px;margin-bottom:20px;border-bottom:1px solid #EEF0F4;padding-bottom:12px}}\
.row{{margin:12px 0;display:flex;flex-direction:column;align-items:flex-start}}.row.self{{align-items:flex-end}}\
.meta{{font-size:11.5px;color:#8C96A8;margin:0 4px 3px}}.bub{{max-width:72%;padding:10px 14px;border-radius:14px;background:#F2F4F8}}\
.row.self .bub{{background:#07C160;color:#FFF}}</style></head>\
<body><div class=\"wrap\"><h1>{title}</h1><div class=\"sub\">共导出 {cnt} 条记录 · 由 HuiTrail 原生生成</div>{items}</div></body></html>",
        title = esc_html(session_name),
        cnt = messages.len(),
    );
    fs::write(path, html)?;
    Ok(())
}

fn q_csv(s: &str) -> String {
    format!("\"{}\"", s.replace(['\r', '\n'], " ").replace('"', "\"\""))
}

fn esc_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
