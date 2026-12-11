use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};
use tracememo_core::{ChatMessage, ParsedMessageBody};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SummaryTimeScope {
    Today,
    Last24Hours,
    Last3Days,
    RecentCount,
}

impl SummaryTimeScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "今日 (00:00 至今)",
            Self::Last24Hours => "近 24 小时",
            Self::Last3Days => "近 3 天",
            Self::RecentCount => "按采样条数上限",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DetectedListing {
    pub sender_name: String,
    pub source_time: i64,
    pub source_id: i64,
    pub time_str: String,
    pub brand_or_tag: String,
    pub summary_line: String,
    pub photo_msgs: Vec<ChatMessage>,
    pub photo_paths: Vec<String>,
    pub vehicle_text: Option<String>,
    pub video_msgs: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Default)]
pub struct PublisherStat {
    pub sender_name: String,
    pub msg_count: usize,
    pub image_count: usize,
    pub listings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GroupIntelDossier {
    pub scope_label: String,
    pub used_fallback_recent: bool,
    pub total_messages: usize,
    pub active_speakers: usize,
    pub total_images: usize,
    pub total_videos: usize,
    pub is_vehicle_scene: bool,
    pub total_listings: usize,
    pub top_publishers: Vec<PublisherStat>,
    pub top_speakers: Vec<(String, usize, usize)>, // (name, msg_cnt, img_cnt)
    pub featured_listings: Vec<DetectedListing>,
    pub all_photo_msgs: Vec<ChatMessage>,
    pub all_video_msgs: Vec<ChatMessage>,
}

const CAR_BRANDS: &[&str] = &[
    "宝马", "奔驰", "奥迪", "保时捷", "大众", "丰田", "本田", "日产", "别克", "福特",
    "雪佛兰", "特斯拉", "比亚迪", "理想", "蔚来", "小鹏", "问界", "极氪", "小米", "路虎",
    "捷豹", "沃尔沃", "雷克萨斯", "凯迪拉克", "马自达", "领克", "吉利", "长安", "哈弗", "坦克",
    "传祺", "埃安", "五菱", "红旗", "现代", "起亚", "标致", "雪佛兰", "宾利", "迈巴赫",
    "腾势", "捷途", "奇瑞", "零跑", "深蓝", "阿维塔", "方程豹", "长城",
    "帕萨特", "迈腾", "高尔夫", "途观L", "途观", "凯美瑞", "汉兰达", "卡罗拉", "雷凌", "亚洲龙", "普拉多",
    "霸道", "埃尔法", "雅阁", "思域", "奥德赛", "皓影", "天籁", "轩逸", "逍客", "GL8",
    "君威", "君越", "昂科威", "Model 3", "Model Y", "Model3", "ModelY", "SU7", "ET5", "ES6",
    "卡宴", "帕拉梅拉", "Macan", "库里南", "E300", "E260", "C260", "C200", "GLC", "GLE",
    "530", "525", "325", "320", "X3", "X5", "A6L", "A4L", "Q5L", "A7", "Q7",
    "揽巡", "揽境", "途昂", "探岳", "锐界", "野马", "宋Plus", "宋Pro",
    "理想L6", "小鹏X9", "途昂X", "星越L", "传祺M8", "传祺M6",
];

pub(crate) fn is_generic_vehicle_title(title: &str) -> bool {
    let title = title.trim_matches(|ch: char| !ch.is_alphanumeric());
    let model = title.trim_end_matches("车源").trim_end();
    (model.chars().count() < 3 && !model.chars().any(|ch| ch.is_ascii_alphanumeric()))
        || ["车源", "二手车", "精选车型", "群内车源", "群内实拍", "未知车型"].contains(&title)
        || CAR_BRANDS.iter().take_while(|&&name| name != "帕萨特").any(|&brand| brand == model)
}

pub(crate) fn listing_model(text: &str, brand: &str) -> String {
    let text = text.to_ascii_lowercase();
    CAR_BRANDS.iter().skip_while(|&&name| name != "帕萨特")
        .filter_map(|&name| {
            let key = name.to_ascii_lowercase();
            let (offset, _) = text.match_indices(&key).find(|(offset, _)| {
                !key.is_ascii() || {
                    let before = text[..*offset].chars().next_back();
                    let after = text[*offset + key.len()..].chars().next();
                    !before.is_some_and(|ch| ch.is_ascii_alphanumeric())
                        && !after.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '.')
                }
            })?;
            Some((offset, std::cmp::Reverse(name.len()), name))
        })
        .min()
        .map_or_else(|| brand.to_owned(), |(_, _, name)| name.to_owned())
}

/// 车型去重以品牌和车系为准，忽略年款、配置后缀和大小写。
pub(crate) fn explicit_vehicle_brand(text: &str) -> Option<&'static str> {
    CAR_BRANDS.iter().copied().take_while(|name| *name != "帕萨特")
        .filter_map(|brand| text.find(brand).map(|offset| (offset, brand)))
        .min_by_key(|(offset, _)| *offset).map(|(_, brand)| brand)
}

pub(crate) fn vehicle_identity(text: &str, tag: &str) -> (String, String) {
    use std::sync::OnceLock;
    static SERIES_CODE: OnceLock<regex::Regex> = OnceLock::new();
    let known_model = listing_model(text, tag);
    let alias_brand = match known_model.as_str() {
        "A4L" | "A6L" | "A7" | "Q5L" | "Q7" => "奥迪",
        "530" | "525" | "325" | "320" | "X3" | "X5" => "宝马",
        "E300" | "E260" | "C260" | "C200" | "GLC" | "GLE" => "奔驰",
        "帕萨特" | "迈腾" | "高尔夫" | "途观L" | "途观" => "大众",
        "凯美瑞" | "汉兰达" | "卡罗拉" | "雷凌" | "亚洲龙" | "普拉多" | "霸道" | "埃尔法" => "丰田",
        "雅阁" | "思域" | "奥德赛" | "皓影" => "本田",
        "天籁" | "轩逸" | "逍客" => "日产",
        "GL8" | "君威" | "君越" | "昂科威" => "别克",
        "Model 3" | "Model Y" | "Model3" | "ModelY" => "特斯拉",
        "SU7" => "小米",
        "ET5" | "ES6" => "蔚来",
        "卡宴" | "帕拉梅拉" | "Macan" => "保时捷",
        "库里南" => "劳斯莱斯",
        _ => "",
    };
    let brand = if !alias_brand.is_empty() { alias_brand } else { tag };
    let series_code = SERIES_CODE.get_or_init(|| regex::Regex::new(
        r"(?i)^\s*(?:model\s*[3y]|[a-z]{1,5}\s*[0-9]{1,3}[a-z]*|[a-z]{2,5}(?:级|\b)|[0-9]系|[0-9]{3}[a-z]*|[\u4e00-\u9fff]{1,5}(?:PLUS|PRO|MAX|DM[- ]?I|[0-9]{1,2}))"
    ).unwrap());
    let model = text.split_once(brand).filter(|_| !brand.is_empty())
        .and_then(|(_, suffix)| series_code.find(suffix)).map(|found| found.as_str())
        .or_else(|| (known_model != tag || !alias_brand.is_empty()).then_some(known_model.as_str()))
        .unwrap_or("");
    let model = model.split_whitespace().collect::<String>().to_ascii_uppercase();
    let series = match (brand, model.as_str()) {
        ("奥迪", "A4" | "A4L") => "A4",
        ("奥迪", "A6" | "A6L") => "A6",
        ("奥迪", "Q5" | "Q5L") => "Q5",
        ("宝马", "X5" | "X5L") => "X5",
        ("宝马", "X3" | "X3L") => "X3",
        ("大众", "途观" | "途观L") => "途观",
        ("丰田", "霸道" | "普拉多") => "普拉多",
        ("奔驰", model) if model.len() > 1 && model.as_bytes()[1].is_ascii_digit() => &model[..1],
        ("宝马", model) if model.len() >= 3 && model.as_bytes()[..3].iter().all(u8::is_ascii_digit) => &model[..1],
        (_, model) => model,
    };
    (brand.to_owned(), format!("{brand}/{series}"))
}

const CAR_SPEC_WORDS: &[&str] = &[
    "上牌", "万公里", "实表", "原版", "原漆", "全款", "批发", "一口价", "过户", "一手",
    "车况", "铁皮", "补漆", "排量", "四驱", "两驱", "高配", "顶配", "天窗", "曜夜",
    "豪华", "运动", "混动", "纯电", "续航", "茶博士", "查博士", "带锤看车", "新到", "刚收",
];

const DEAL_WORDS: &[&str] = &[
    "出 ", "出一台", "出售", "转让", "报价", "明盘", "到手", "包邮", "好价", "秒杀", "捡漏",
];

pub fn filter_messages_by_scope(
    all_msgs: &[ChatMessage],
    scope: SummaryTimeScope,
    max_count: usize,
) -> (Vec<ChatMessage>, String, bool) {
    if all_msgs.is_empty() {
        return (Vec::new(), scope.label().to_string(), false);
    }
    let now = Local::now();
    let cutoff_ts: Option<i64> = match scope {
        SummaryTimeScope::Today => {
            Local
                .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
                .single()
                .map(|dt| dt.timestamp())
        }
        SummaryTimeScope::Last24Hours => Some(now.timestamp() - 86_400),
        SummaryTimeScope::Last3Days => Some(now.timestamp() - 86_400 * 3),
        SummaryTimeScope::RecentCount => None,
    };

    if let Some(cut) = cutoff_ts {
        let matched: Vec<ChatMessage> = all_msgs
            .iter()
            .filter(|m| m.create_time >= cut)
            .cloned()
            .collect();
        if !matched.is_empty() {
            let len = matched.len();
            let tail = if len > max_count {
                matched[len - max_count..].to_vec()
            } else {
                matched
            };
            return (tail, scope.label().to_string(), false);
        }
        // 若今天 00:00 至今还没有人说话，自动回退到该会话最新一批消息并明确标注
        let fallback_n = max_count.min(300).min(all_msgs.len());
        let tail = all_msgs[all_msgs.len() - fallback_n..].to_vec();
        return (
            tail,
            format!("{}暂无新消息，已自动取最近 {} 条", scope.label(), fallback_n),
            true,
        );
    }

    let take_n = max_count.min(all_msgs.len());
    (
        all_msgs[all_msgs.len() - take_n..].to_vec(),
        format!("最近 {take_n} 条记录"),
        false,
    )
}

struct SenderBurst {
    sender_name: String,
    sender_id: String,
    first_ts: i64,
    last_ts: i64,
    texts: Vec<String>,
    text_source: Option<(i64, i64)>,
    photos: Vec<ChatMessage>,
    videos: Vec<ChatMessage>,
}

pub fn analyze_group_intel(
    session_name: &str,
    messages: &[ChatMessage],
    scope_label: String,
    used_fallback_recent: bool,
) -> GroupIntelDossier {
    analyze_group_intel_inner(session_name, messages, scope_label, used_fallback_recent, true)
}

pub(crate) fn analyze_product_history(
    session_name: &str, messages: &[ChatMessage], date: &str,
) -> GroupIntelDossier {
    analyze_group_intel_inner(session_name, messages, date.into(), false, false)
}

fn analyze_group_intel_inner(
    session_name: &str, messages: &[ChatMessage], scope_label: String,
    used_fallback_recent: bool, dedup_summaries: bool,
) -> GroupIntelDossier {
    let mut spk_msgs: HashMap<String, usize> = HashMap::new();
    let mut spk_imgs: HashMap<String, usize> = HashMap::new();
    let mut all_photo_msgs = Vec::new();
    let mut all_video_msgs = Vec::new();
    let mut total_valid_msgs = 0usize;

    let mut bursts: Vec<SenderBurst> = Vec::new();

    for m in messages {
        if m.message_type == 10000 || m.message_type == 10002 {
            continue;
        }
        total_valid_msgs += 1;
        let sender = if m.sender_name.trim().is_empty() {
            "群成员".to_string()
        } else {
            m.sender_name.clone()
        };
        *spk_msgs.entry(sender.clone()).or_insert(0) += 1;

        let is_photo = matches!(m.parsed, ParsedMessageBody::Image { .. });
        let is_video = matches!(m.parsed, ParsedMessageBody::Video { .. });
        if is_photo {
            *spk_imgs.entry(sender.clone()).or_insert(0) += 1;
            all_photo_msgs.push(m.clone());
        }
        if is_video {
            all_video_msgs.push(m.clone());
        }

        let clean_txt = match &m.parsed {
            ParsedMessageBody::Image { .. }
            | ParsedMessageBody::Sticker { .. }
            | ParsedMessageBody::Video { .. } => String::new(),
            _ => m.parsed.searchable_text().trim().to_string(),
        };

        let clean_txt = if dedup_summaries { clean_txt } else {
            clean_txt.split_once("[引用").map_or(clean_txt.as_str(), |(body, _)| body).trim().to_owned()
        };

        if let Some(last) = bursts.last_mut() {
            let gap = m.create_time.abs_diff(last.last_ts);
            let has_text = !clean_txt.is_empty();
            let has_listing_with_photos = !last.texts.is_empty() && !last.photos.is_empty();
            let starts_new_listing = (has_listing_with_photos
                && (clean_txt.chars().take(8).count() == 8 || (is_photo && gap > 15)))
                || (last.photos.len() >= 6 && has_text);
            if last.sender_name == sender && last.sender_id == m.sender_id
                && gap <= 75 && !starts_new_listing
            {
                last.last_ts = m.create_time;
                if is_photo {
                    last.photos.push(m.clone());
                }
                if is_video {
                    last.videos.push(m.clone());
                }
                if !clean_txt.is_empty() {
                    last.text_source.get_or_insert((m.create_time, m.local_id));
                    last.texts.push(clean_txt);
                }
                continue;
            }
        }
        bursts.push(SenderBurst {
            sender_name: sender,
            sender_id: m.sender_id.clone(),
            first_ts: m.create_time,
            last_ts: m.create_time,
            text_source: (!clean_txt.is_empty()).then_some((m.create_time, m.local_id)),
            texts: if clean_txt.is_empty() { Vec::new() } else { vec![clean_txt] },
            photos: if is_photo { vec![m.clone()] } else { Vec::new() },
            videos: if is_video { vec![m.clone()] } else { Vec::new() },
        });
    }

    let mut seen_dedup: HashSet<String> = HashSet::new();
    let mut pub_listings: HashMap<String, Vec<String>> = HashMap::new();
    let mut featured_listings: Vec<DetectedListing> = Vec::new();
    let mut vehicle_hits = 0usize;

    for b in &bursts {
        let joined = b.texts.join(" / ");
        if joined.chars().count() < 6 {
            continue;
        }
        // 支持单人单条长文列出多台车（按行识别）或整个连发包作为一台车
        let candidate_chunks = split_multi_car_lines(&joined);
        // 同批多段文案可能对应多辆车，整批照片无法安全地逐车分配。
        let single_listing = candidate_chunks.len() == 1 && b.texts.len() == 1
            && !b.sender_id.is_empty();
        for chunk in candidate_chunks {
            if let Some((brand, is_car, summary)) = classify_listing(&chunk, b.photos.len() + b.videos.len()) {
                let norm_key: String = summary
                    .chars()
                    .filter(|c| c.is_alphanumeric())
                    .take(18)
                    .collect();
                let dedup_id = format!("{}:{norm_key}", b.sender_name);
                if dedup_summaries && norm_key.len() >= 4 && !seen_dedup.insert(dedup_id) {
                    continue;
                }
                if is_car {
                    vehicle_hits += 1;
                }
                pub_listings
                    .entry(b.sender_name.clone())
                    .or_default()
                    .push(summary.clone());
                featured_listings.push(DetectedListing {
                    sender_name: b.sender_name.clone(),
                    source_time: b.text_source.map_or(b.first_ts, |src| src.0),
                    source_id: b.text_source.map_or(0, |src| src.1),
                    time_str: fmt_hm(b.first_ts),
                    brand_or_tag: brand,
                    summary_line: summary,
                    photo_msgs: if single_listing { b.photos.clone() } else { Vec::new() },
                    photo_paths: Vec::new(),
                    vehicle_text: is_car.then(|| chunk.clone()),
                    video_msgs: b.videos.clone(),
                });
            }
        }
    }

    let is_vehicle_scene = vehicle_hits >= 1
        || ["车", "汽贸", "二手", "淘车", "捡漏"].iter().any(|k| session_name.contains(k));

    let mut top_speakers: Vec<(String, usize, usize)> = spk_msgs
        .iter()
        .map(|(k, &mc)| (k.clone(), mc, spk_imgs.get(k).copied().unwrap_or(0)))
        .collect();
    top_speakers.sort_by(|a, b| b.1.cmp(&a.1));

    let mut top_publishers: Vec<PublisherStat> = spk_msgs
        .keys()
        .map(|name| PublisherStat {
            sender_name: name.clone(),
            msg_count: spk_msgs.get(name).copied().unwrap_or(0),
            image_count: spk_imgs.get(name).copied().unwrap_or(0),
            listings: pub_listings.remove(name).unwrap_or_default(),
        })
        .filter(|p| !p.listings.is_empty() || p.msg_count >= 2)
        .collect();
    top_publishers.sort_by(|a, b| {
        b.listings
            .len()
            .cmp(&a.listings.len())
            .then_with(|| b.msg_count.cmp(&a.msg_count))
    });

    GroupIntelDossier {
        scope_label,
        used_fallback_recent,
        total_messages: total_valid_msgs,
        active_speakers: spk_msgs.len(),
        total_images: all_photo_msgs.len(),
        total_videos: all_video_msgs.len(),
        is_vehicle_scene,
        total_listings: featured_listings.len(),
        top_publishers,
        top_speakers,
        featured_listings,
        all_photo_msgs,
        all_video_msgs,
    }
}

fn split_multi_car_lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| l.chars().count() >= 8).collect();
    let multi_brand_lines = lines
        .iter()
        .filter(|l| CAR_BRANDS.iter().any(|b| l.contains(b)))
        .count();
    if multi_brand_lines >= 2 {
        lines.into_iter().map(str::to_string).collect()
    } else {
        vec![text.replace('\n', " ")]
    }
}

fn classify_listing(chunk: &str, photo_count: usize) -> Option<(String, bool, String)> {
    let brand_hit = CAR_BRANDS.iter().find(|&&b| chunk.contains(b)).copied();
    let spec_cnt = CAR_SPEC_WORDS.iter().filter(|&&w| chunk.contains(w)).count();
    let deal_hit = DEAL_WORDS.iter().any(|&w| chunk.contains(w));
    let has_year_or_price = chunk.contains("万")
        || chunk.contains("年")
        || chunk.contains("款")
        || chunk.contains("¥")
        || chunk.contains("元");

    let is_car = (brand_hit.is_some() && (spec_cnt >= 1 || has_year_or_price || photo_count >= 1))
        || (spec_cnt >= 2 && has_year_or_price);
    let is_deal = !is_car && deal_hit && has_year_or_price && chunk.chars().count() >= 10;

    if !is_car && !is_deal {
        return None;
    }

    let clean_one_line = chunk
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut snippet: String = clean_one_line.chars().take(68).collect();
    if clean_one_line.chars().count() > 68 {
        snippet.push('…');
    }
    if photo_count > 0 {
        snippet.push_str(&format!(" [配{}张实拍图]", photo_count));
    }
    let tag = brand_hit
        .map(str::to_string)
        .unwrap_or_else(|| if is_car { "车源".into() } else { "情报标的".into() });
    Some((tag, is_car, snippet))
}

impl GroupIntelDossier {
    pub fn headline_badge(&self) -> String {
        let noun = if self.is_vehicle_scene { "台车源" } else { "条有效标的" };
        let king = self
            .top_publishers
            .first()
            .map(|p| {
                if !p.listings.is_empty() {
                    format!("头号发布：{}（{} {}）", p.sender_name, p.listings.len(), noun)
                } else {
                    format!("最活跃：{}（{} 条）", p.sender_name, p.msg_count)
                }
            })
            .unwrap_or_else(|| "暂无活跃发言".into());
        format!(
            "{} · {} 条消息 · {} 张实拍图 · 识别 {} {} · {}",
            self.scope_label, self.total_messages, self.total_images, self.total_listings, noun, king
        )
    }

    pub fn format_for_llm(&self) -> String {
        let noun = if self.is_vehicle_scene { "台车辆信息" } else { "条供需/情报信息" };
        let mut out = format!(
            "【Rust 引擎 100% 精确预统计档案（请以此数字为准，切勿漏报或乱猜数字）】\n\
             - 统计范围：{}\n\
             - 有效消息总数：{} 条 | 活跃发言成员：{} 人 | 群内实拍图片总数：{} 张\n\
             - 识别出的独立发布车源/标的总数：共 {} {}\n",
            self.scope_label,
            self.total_messages,
            self.active_speakers,
            self.total_images,
            self.total_listings,
            noun
        );

        if let Some(first) = self.top_publishers.first() {
            if !first.listings.is_empty() {
                out.push_str(&format!(
                    "- 🏆 发布信息最多的人：【{}】（共发布 {} {}，累计发言 {} 条、发图 {} 张）\n",
                    first.sender_name,
                    first.listings.len(),
                    noun,
                    first.msg_count,
                    first.image_count
                ));
            }
        }

        if !self.top_publishers.is_empty() {
            out.push_str("\n【各成员发布车源/核心信息排行榜与具体明细】：\n");
            for (i, p) in self.top_publishers.iter().take(10).enumerate() {
                if p.listings.is_empty() {
                    out.push_str(&format!(
                        "{}. {}：互动发言 {} 条（发图 {} 张）\n",
                        i + 1,
                        p.sender_name,
                        p.msg_count,
                        p.image_count
                    ));
                } else {
                    let items = p.listings.iter().take(12).cloned().collect::<Vec<_>>().join(" ； ");
                    out.push_str(&format!(
                        "{}. {}（共发布 {} {}，总发言 {} 条 / {} 图）-> 具体发布：{}\n",
                        i + 1,
                        p.sender_name,
                        p.listings.len(),
                        noun,
                        p.msg_count,
                        p.image_count,
                        items
                    ));
                }
            }
        }
        out
    }
}

pub fn build_compressed_transcript(messages: &[ChatMessage], max_chars: usize) -> String {
    let noise: &[&str] = &["1", "收到", "哈哈", "哈哈哈", "[表情]", "[动画表情]"];
    let mut lines: Vec<String> = Vec::new();
    let mut last_sender = String::new();
    let mut img_streak = 0usize;

    for m in messages {
        if m.message_type == 10000 || m.message_type == 10002 {
            continue;
        }
        if matches!(m.parsed, ParsedMessageBody::Image { .. }) {
            if last_sender == m.sender_name {
                img_streak += 1;
            } else {
                if img_streak > 0 {
                    lines.push(format!("  └─ ({last_sender} 连续发出 {img_streak} 张实拍图)"));
                }
                last_sender = m.sender_name.clone();
                img_streak = 1;
            }
            continue;
        }
        if img_streak > 0 {
            lines.push(format!("  └─ ({last_sender} 附带 {img_streak} 张实拍图)"));
            img_streak = 0;
        }
        let txt = m.parsed.searchable_text();
        let trimmed = txt.trim();
        if trimmed.is_empty() || noise.contains(&trimmed) {
            continue;
        }
        let one_line: String = trimmed.replace('\n', " ").chars().take(240).collect();
        lines.push(format!("[{}] {}: {}", fmt_hm(m.create_time), m.sender_name, one_line));
        last_sender = m.sender_name.clone();
    }
    if img_streak > 0 {
        lines.push(format!("  └─ ({last_sender} 附带 {img_streak} 张实拍图)"));
    }

    // 若记录超长，优先保留最新高密度记录直至填满 max_chars（约 46000 字符，可容纳约 1500~3000 条有效发言）
    let mut total = 0usize;
    let mut kept_rev = Vec::new();
    for line in lines.into_iter().rev() {
        total += line.len() + 1;
        if total > max_chars {
            break;
        }
        kept_rev.push(line);
    }
    kept_rev.reverse();
    kept_rev.join("\n")
}

fn fmt_hm(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "--:--".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v6_burst_keeps_new_listing_photos_separate() {
        let message = |id, ts, text: Option<&str>| ChatMessage {
            local_id: id,
            server_id: None,
            session_id: "test@chatroom".into(),
            create_time: ts,
            is_self: false,
            message_type: if text.is_some() { 1 } else { 3 },
            sender_id: "seller".into(),
            sender_name: "车商".into(),
            raw_content: String::new(),
            parsed: text.map_or(ParsedMessageBody::Image { md5: None, dat_name: None }, |text| {
                ParsedMessageBody::Text { text: text.into() }
            }),
        };
        let messages = [
            message(1, 100, Some("21款奥迪A4L全款10万")),
            message(2, 101, None),
            message(3, 105, Some("23款本田雅阁批发11万")),
            message(4, 106, None),
            message(5, 125, None),
            message(6, 126, Some("20款宝马530一口价12万")),
            message(7, 205, None),
        ];
        let dossier = analyze_group_intel("二手车", &messages, String::new(), false);
        let photos: Vec<Vec<i64>> = dossier.featured_listings.iter()
            .map(|listing| listing.photo_msgs.iter().map(|msg| msg.local_id).collect()).collect();
        assert_eq!(photos, [vec![2], vec![4], vec![5]]);
    }
}
