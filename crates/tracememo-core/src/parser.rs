use std::io::Read;

use base64::Engine;

use crate::types::ParsedMessageBody;

const ZSTD_MAGIC_LE: u32 = 0xFD2F_B528;

/// 解码微信 4.x `message_content` / `compress_content`（支持 hex / base64 编码的 Zstandard 压缩帧）
pub fn decode_wechat_content(message_content: Option<&str>, compress_content: Option<&str>) -> String {
    if let Some(raw) = compress_content {
        let decoded = decode_maybe_compressed(raw);
        if !decoded.is_empty() {
            return decoded;
        }
    }
    if let Some(raw) = message_content {
        return decode_maybe_compressed(raw);
    }
    String::new()
}

fn decode_maybe_compressed(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return trimmed.to_string();
    }

    if trimmed.len() > 16 && trimmed.len() % 2 == 0 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        if let Ok(bytes) = hex::decode(trimmed) {
            let out = decode_binary_payload(&bytes);
            if !out.is_empty() {
                return out;
            }
        }
    }

    if trimmed.len() > 16 && trimmed.len() % 4 == 0 {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
            let out = decode_binary_payload(&bytes);
            if !out.is_empty() {
                return out;
            }
        }
    }

    trimmed.to_string()
}

pub fn decode_binary_payload(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() >= 4 {
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic == ZSTD_MAGIC_LE {
            let mut slice = bytes;
            if let Ok(mut decoder) = ruzstd::StreamingDecoder::new(&mut slice) {
                let mut out = Vec::with_capacity(bytes.len() * 2);
                if decoder.read_to_end(&mut out).is_ok() {
                    let s = String::from_utf8_lossy(&out);
                    return sanitize_readable_text(&s);
                }
            }
            return String::new();
        }
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        let trimmed = utf8.trim_end_matches('\0');
        if is_clean_utf8_text(trimmed) {
            return sanitize_readable_text(trimmed);
        }
    }
    String::new()
}

/// 拒绝混有 Protobuf tag / 控制字节的二进制缓冲区，彻底杜绝 `□□□J□` 豆腐块
fn is_clean_utf8_text(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut total = 0usize;
    let mut bad_ctrl = 0usize;
    for ch in s.chars() {
        total += 1;
        if ch == '\u{FFFD}' || (ch < ' ' && ch != '\n' && ch != '\r' && ch != '\t') {
            bad_ctrl += 1;
        }
    }
    bad_ctrl == 0 && total > 0
}

pub fn sanitize_readable_text(s: &str) -> String {
    s.chars()
        .filter(|&ch| ch != '\u{FFFD}' && (ch >= ' ' || ch == '\n' || ch == '\t'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// 剥离群聊消息首行的 `wxid_xxx:\n` 前缀，返回 `(Option<sender_wxid>, body)`
pub fn split_chatroom_sender_prefix(content: &str, is_group: bool) -> (Option<String>, &str) {
    if !is_group {
        return (None, content);
    }
    if let Some((first, rest)) = content.split_once('\n') {
        let candidate = first.trim().trim_end_matches(':').trim();
        if !candidate.is_empty()
            && candidate.len() <= 96
            && !candidate.contains('<')
            && !candidate.contains(' ')
            && first.trim_end().ends_with(':')
        {
            return (Some(candidate.to_string()), rest);
        }
    }
    (None, content)
}

pub fn parse_message_body(body: &str, message_type: i32) -> ParsedMessageBody {
    parse_message_body_with_subtype(body, message_type, 0)
}

pub fn parse_message_body_with_subtype(
    body: &str,
    message_type: i32,
    sub_type_hint: i32,
) -> ParsedMessageBody {
    let clean = sanitize_readable_text(body);
    let trimmed = clean.trim();
    match message_type {
        1 => ParsedMessageBody::Text {
            text: if trimmed.is_empty() { "[空消息]".to_string() } else { trimmed.to_string() },
        },
        3 => ParsedMessageBody::Image {
            md5: extract_attr(trimmed, "md5").or_else(|| extract_tag(trimmed, "md5")),
            dat_name: None,
        },
        34 => {
            let ms = extract_attr(trimmed, "voicelength")
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|&v| v > 0.0);
            ParsedMessageBody::Voice {
                duration_secs: ms.map(|v| v / 1000.0),
            }
        }
        42 => {
            let nick = extract_attr(trimmed, "nickname")
                .or_else(|| extract_tag(trimmed, "nickname"))
                .unwrap_or_default();
            ParsedMessageBody::Text {
                text: if nick.is_empty() { "[个人名片]".into() } else { format!("[个人名片] {}", decode_xml_entities(&nick)) },
            }
        }
        43 => {
            let secs = extract_attr(trimmed, "playlength").and_then(|v| v.parse::<u32>().ok());
            let md5 = extract_attr(trimmed, "md5")
                .or_else(|| extract_attr(trimmed, "rawmd5"))
                .or_else(|| extract_tag(trimmed, "md5"));
            ParsedMessageBody::Video {
                duration_secs: secs,
                md5,
                video_stem: None,
            }
        }
        47 => ParsedMessageBody::Sticker {
            md5: extract_attr(trimmed, "md5").or_else(|| extract_tag(trimmed, "md5")),
            url: extract_attr(trimmed, "cdnurl")
                .or_else(|| extract_attr(trimmed, "thumburl"))
                .map(|u| decode_xml_entities(&u)),
        },
        48 => {
            let poi = extract_attr(trimmed, "poiname")
                .or_else(|| extract_tag(trimmed, "poiname"))
                .or_else(|| extract_attr(trimmed, "label"))
                .unwrap_or_default();
            ParsedMessageBody::Text {
                text: if poi.is_empty() { "[位置]".into() } else { format!("[位置] {}", decode_xml_entities(&poi)) },
            }
        }
        49 => parse_appmsg(trimmed, sub_type_hint),
        50 => ParsedMessageBody::Text {
            text: "[语音/视频通话]".to_string(),
        },
        10000 | 10002 => parse_system_msg(trimmed),
        _ => {
            let preview: String = strip_xml_tags(trimmed).chars().take(160).collect();
            ParsedMessageBody::Unknown {
                raw_preview: if preview.is_empty() || trimmed.starts_with('<') {
                    format!("[富媒体消息 · 类型 {message_type}]")
                } else {
                    preview
                },
                message_type,
            }
        }
    }
}

fn parse_appmsg(xml: &str, sub_type_hint: i32) -> ParsedMessageBody {
    let xml_sub = extract_tag(xml, "type")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0);
    let sub_type = if xml_sub != 0 { xml_sub } else { sub_type_hint };
    let title = decode_xml_entities(&extract_tag(xml, "title").unwrap_or_default());
    let description = decode_xml_entities(&extract_tag(xml, "des").unwrap_or_default());
    let url = decode_xml_entities(&extract_tag(xml, "url").unwrap_or_default());

    if sub_type == 57 || xml.contains("<refermsg>") {
        let ref_block = extract_tag(xml, "refermsg").unwrap_or_default();
        let quoted_sender = decode_xml_entities(&extract_tag(&ref_block, "displayname").unwrap_or_default());
        let ref_type = extract_tag(&ref_block, "type").and_then(|s| s.parse::<i32>().ok()).unwrap_or(1);
        let raw_ref = decode_xml_entities(&extract_tag(&ref_block, "content").unwrap_or_default());
        let quoted_text = summarize_quoted_content(&raw_ref, ref_type);
        return ParsedMessageBody::Quote {
            text: if title.is_empty() { "[引用回复]".into() } else { title },
            quoted_sender,
            quoted_text,
        };
    }
    match sub_type {
        6 | 74 => return ParsedMessageBody::Text {
            text: if title.is_empty() { "[文件]".into() } else { format!("[文件] {title}") },
        },
        19 => return ParsedMessageBody::Text {
            text: if title.is_empty() { "[聊天记录]".into() } else { format!("[聊天记录] {title}") },
        },
        33 | 36 => {
            let app = decode_xml_entities(&extract_tag(xml, "sourcedisplayname").unwrap_or_default());
            let label = if app.is_empty() { format!("[小程序] {title}") } else { format!("[小程序 · {app}] {title}") };
            return ParsedMessageBody::Text { text: label.trim().to_string() };
        }
        47 => return ParsedMessageBody::Text { text: "[动画表情]".into() },
        51 => {
            let nick = decode_xml_entities(&extract_tag(xml, "nickname").unwrap_or_default());
            let desc = decode_xml_entities(&extract_tag(xml, "desc").unwrap_or(title));
            return ParsedMessageBody::Text { text: format!("[视频号] {nick} {desc}").trim().to_string() };
        }
        2000 => {
            let fee = decode_xml_entities(&extract_tag(xml, "feedesc").unwrap_or_default());
            return ParsedMessageBody::Text { text: format!("[微信转账] {fee} {title}").trim().to_string() };
        }
        2001 => return ParsedMessageBody::Text {
            text: format!("[微信红包] {}", if title.is_empty() { "恭喜发财，大吉大利" } else { &title }),
        },
        _ => {}
    }
    if !title.is_empty() || !url.is_empty() {
        // 微信 4.x 图文混排消息（sub_type=87 或 upgrade 占位链接）：title 为空而正文在 des 中
        if title.trim().is_empty()
            && !description.trim().is_empty()
            && (sub_type == 87 || url.contains("common_page__upgrade"))
        {
            return ParsedMessageBody::Text {
                text: description.trim().to_string(),
            };
        }
        ParsedMessageBody::Share {
            title: if title.trim().is_empty() {
                description.lines().next().unwrap_or("分享卡片").chars().take(48).collect()
            } else {
                title
            },
            description,
            url,
        }
    } else if !description.trim().is_empty() {
        ParsedMessageBody::Text {
            text: description.trim().to_string(),
        }
    } else {
        ParsedMessageBody::Text {
            text: "[应用卡片]".to_string(),
        }
    }
}

fn summarize_quoted_content(raw_ref: &str, ref_type: i32) -> String {
    let base = (ref_type as i64 & 0xFFFF_FFFF) as i32;
    match base {
        3 => "[图片]".into(),
        34 => "[语音]".into(),
        43 => "[视频]".into(),
        47 => "[动画表情]".into(),
        49 => {
            let t = decode_xml_entities(&extract_tag(raw_ref, "title").unwrap_or_default());
            if t.is_empty() { "[链接/卡片]".into() } else { t.chars().take(120).collect() }
        }
        _ => {
            if raw_ref.trim_start().starts_with('<') {
                let t = decode_xml_entities(&extract_tag(raw_ref, "title").unwrap_or_default());
                if !t.is_empty() { t } else { strip_xml_tags(raw_ref).chars().take(120).collect() }
            } else {
                raw_ref.trim().chars().take(160).collect()
            }
        }
    }
}

fn parse_system_msg(xml: &str) -> ParsedMessageBody {
    let is_recall = xml.contains("<revokemsg") || xml.contains("撤回了一条消息");
    if let Some(rep) = extract_tag(xml, "replacemsg") {
        let clean = strip_xml_tags(&rep);
        if !clean.is_empty() {
            return ParsedMessageBody::System { text: clean, is_recall: true };
        }
    }
    if let Some(mut tmpl) = extract_tag(xml, "template") {
        // 替换微信拍一拍/入群模板中的 $username$ 占位符
        let mut cursor = xml;
        while let Some(pos) = cursor.find("<link ") {
            let after = &cursor[pos..];
            let Some(end) = after.find("</link>") else { break };
            let block = &after[..end + 7];
            if let Some(name) = extract_attr(block, "name") {
                let val = extract_tag(block, "title")
                    .or_else(|| extract_tag(block, " nickname"))
                    .or_else(|| extract_tag(block, "nickname"))
                    .unwrap_or_default();
                tmpl = tmpl.replace(&format!("${name}$"), &decode_xml_entities(&val));
            }
            cursor = &after[end + 7..];
        }
        let clean = strip_xml_tags(&tmpl);
        if !clean.is_empty() {
            return ParsedMessageBody::System { text: clean, is_recall };
        }
    }
    let text = extract_tag(xml, "plain").unwrap_or_else(|| strip_xml_tags(xml));
    ParsedMessageBody::System {
        text: if text.is_empty() { "[系统提示]".into() } else { text.chars().take(140).collect() },
        is_recall,
    }
}

pub fn format_session_preview(raw: &str, is_group: bool) -> String {
    let clean = sanitize_readable_text(raw);
    if clean.is_empty() {
        return String::new();
    }
    let (_sender, body) = split_chatroom_sender_prefix(&clean, is_group);
    let trimmed = body.trim();
    if trimmed.starts_with("<msg") || trimmed.starts_with("<?xml") || trimmed.starts_with("<sysmsg") {
        if trimmed.contains("<img ") { return "[图片]".into(); }
        if trimmed.contains("<emoji ") { return "[动画表情]".into(); }
        if trimmed.contains("<videomsg ") { return "[视频]".into(); }
        if trimmed.contains("<voicemsg ") { return "[语音]".into(); }
        if let Some(t) = extract_tag(trimmed, "title") {
            let dt = decode_xml_entities(&t);
            if !dt.is_empty() { return dt.chars().take(60).collect(); }
        }
        return "[富媒体消息]".into();
    }
    trimmed.replace('\n', " ").chars().take(60).collect()
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let inner = xml[start..end].trim();
    let stripped = inner
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
        .unwrap_or(inner);
    Some(stripped.trim().to_string())
}

fn extract_attr(xml: &str, attr: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = xml.find(&needle) {
            let rest = &xml[pos + needle.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].trim().to_string());
            }
        }
    }
    None
}

fn decode_xml_entities(input: &str) -> String {
    let basic = input
        .replace("&#x0A;", "\n")
        .replace("&#x0a;", "\n")
        .replace("&#10;", "\n")
        .replace("&#x0D;", "")
        .replace("&#x0d;", "")
        .replace("&#13;", "")
        .replace("&#x20;", " ")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    decode_numeric_entities(&basic)
}

fn decode_numeric_entities(s: &str) -> String {
    if !s.contains("&#") {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("&#") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(semi) = after.find(';') {
            let token = &after[..semi];
            let code = if let Some(hex_str) = token.strip_prefix('x').or_else(|| token.strip_prefix('X')) {
                u32::from_str_radix(hex_str, 16).ok()
            } else {
                token.parse::<u32>().ok()
            };
            if let Some(ch) = code.and_then(char::from_u32) {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push_str("&#");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn strip_xml_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(256));
    let mut in_tag = false;
    for ch in decode_xml_entities(input).chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
