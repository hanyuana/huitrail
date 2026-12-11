use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAccountIdentity {
    pub wxid: String,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WechatAccountCandidate {
    pub id: String,
    pub account_root: String,
    pub directory_name: String,
    pub wxid: Option<String>,
    pub nickname: Option<String>,
    pub avatar: Option<String>,
    pub has_saved_db_key: bool,
    pub has_session_db: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbConnectionStatus {
    pub connected: bool,
    pub demo_mode: bool,
    pub account_root: Option<String>,
    pub wxid: Option<String>,
    pub nickname: Option<String>,
    pub session_count: usize,
    pub message_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub username: String,
    pub display_name: String,
    pub remark: String,
    pub wechat_nickname: String,
    pub wxid: String,
    pub is_group: bool,
    pub is_muted: bool,
    pub avatar_url: Option<String>,
    pub last_timestamp: i64,
    pub last_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ParsedMessageBody {
    Text { text: String },
    Quote { text: String, quoted_sender: String, quoted_text: String },
    Share { title: String, description: String, url: String },
    Image { md5: Option<String>, dat_name: Option<String> },
    Sticker { md5: Option<String>, url: Option<String> },
    Video { duration_secs: Option<u32>, md5: Option<String>, video_stem: Option<String> },
    Voice { duration_secs: Option<f32> },
    System { text: String, is_recall: bool },
    Unknown { raw_preview: String, message_type: i32 },
}

impl ParsedMessageBody {
    pub fn searchable_text(&self) -> String {
        match self {
            Self::Text { text } => text.clone(),
            Self::Quote {
                text,
                quoted_sender,
                quoted_text,
            } => {
                if quoted_text.is_empty() {
                    text.clone()
                } else {
                    format!("{text} [引用 {quoted_sender}: {quoted_text}]")
                }
            }
            Self::Share {
                title,
                description,
                url,
            } => format!("[链接] {title} {description} {url}").trim().to_string(),
            Self::Image { .. } => "[图片]".to_string(),
            Self::Sticker { .. } => "[动画表情]".to_string(),
            Self::Video { duration_secs, .. } => match duration_secs {
                Some(d) => format!("[视频 {d}s]"),
                None => "[视频]".to_string(),
            },
            Self::Voice { duration_secs } => match duration_secs {
                Some(d) => format!("[语音 {:.1}s]", d),
                None => "[语音]".to_string(),
            },
            Self::System { text, .. } => text.clone(),
            Self::Unknown { raw_preview, .. } => raw_preview.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub local_id: i64,
    pub server_id: Option<String>,
    pub session_id: String,
    pub create_time: i64,
    pub is_self: bool,
    pub message_type: i32,
    pub sender_id: String,
    pub sender_name: String,
    pub raw_content: String,
    pub parsed: ParsedMessageBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberProfile {
    pub chatroom_id: String,
    pub wxid: String,
    pub wechat_id: String, // 自定义微信号 (contact.alias)
    pub nickname: String,
    pub remark: String,
    pub avatar_url: String,
    pub description: String,
    pub is_owner: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyExtractOutcome {
    pub success: bool,
    pub key_saved: bool,
    pub pid: Option<u32>,
    pub message: String,
    pub logs: Vec<String>,
}
