#![allow(dead_code)] // 保留独立的 Magpie 脚本接口和样片入口

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::{bail, ensure, Context, Result};
use image::ImageDecoder as _;
use resvg::{tiny_skia as sk, usvg};
use serde::{Deserialize, Serialize};

use crate::poster::shared_svg_fontdb;
use crate::video_studio::{
    esc_svg, ffmpeg_command, locate_ffmpeg, synthesize_daily_voice, VideoStudioConfig,
};

const WIDTH: u32 = 720;
const HEIGHT: u32 = 1280;
const FPS: usize = 25;
const SAMPLE_RATE: usize = 24_000;
const SAMPLES_PER_FRAME: usize = SAMPLE_RATE / FPS;
const TITLE_FADE_SECONDS: f32 = 0.18;
const INTRO_SAMPLES: usize = SAMPLE_RATE / 12;
const GAP_SAMPLES: usize = SAMPLE_RATE * 15 / 100;
const OUTRO_SAMPLES: usize = SAMPLE_RATE / 2;
const BOARD_Y: i32 = 253;
const BOARD_HEIGHT: u32 = 600;
const SUBTITLE_Y: i32 = 883;
const CHAPTER_Y: i32 = 1012;
const DRAW_SECONDS: f32 = 0.6;
const LABEL_FADE_SECONDS: f32 = 0.24;
const SUBTITLE_COLUMNS: usize = 14;
const CHALK: &str = "#F2E2A0";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainerScript {
    pub brand: String,
    pub title_line1: String,
    pub title_line2: String,
    pub date_label: String,
    pub scenes: Vec<ExplainerScene>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainerScene {
    pub heading: String,
    pub icons: Vec<String>,
    pub labels: Vec<String>,
    pub risk: bool,
    pub sentences: Vec<String>,
    #[serde(default)]
    pub photo_paths: Vec<String>,
    #[serde(default)]
    pub price_badge: Option<String>,
    #[serde(default)]
    pub highlights: Vec<String>,
    #[serde(default)]
    pub big_stat: Option<String>,
    #[serde(default)]
    pub subtitle_terms: Vec<String>,
}

// 每项按下笔顺序列出路径，坐标统一使用 0 0 100 100。
const ICONS: &[(&str, &[&str])] = &[
    ("car", &[
        "M11 65V52Q11 47 17 45L25 44 34 28Q36 24 42 24H64Q70 24 73 30L82 44 89 48V65H80 M65 65H35 M20 65H11",
        "M25 44H82 M42 24L38 44 M60 24L64 44 M15 53H24 M77 53H86",
        "M35 66A8 8 0 1 1 19 66A8 8 0 1 1 35 66 M81 66A8 8 0 1 1 65 66A8 8 0 1 1 81 66",
    ]),
    ("price_tag", &["M12 57L57 12H86V41L41 86Z", "M77 28A5 5 0 1 1 67 28A5 5 0 1 1 77 28", "M34 50L53 69 M53 43L53 61 71 61 M47 56L57 46 M52 62L62 52"]),
    ("chart_up", &["M14 15V85H88", "M23 70L42 49 58 56 85 23", "M68 24L85 23 86 40"]),
    ("chart_down", &["M14 15V85H88", "M23 28L44 49 61 42 85 72", "M69 72H85V56"]),
    ("coin_bag", &["M40 29L31 13Q39 9 48 14Q56 18 69 12L60 29Z", "M40 30Q19 49 19 68Q19 87 50 87Q81 87 81 68Q81 49 60 30", "M38 47L50 61 62 47 M50 61V75 M40 62H60 M40 68H60"]),
    ("handshake", &["M10 31L24 21 40 39 25 60Z M90 31L76 21 60 39 75 60Z", "M36 34L47 31 63 39 M72 58L57 47 46 54Q40 57 36 51L51 37", "M27 57L44 73Q48 77 53 73L72 60 M40 65L48 60 M47 71L55 66 M54 73L61 68"]),
    ("warning", &["M46 15Q50 8 54 15L90 79Q94 86 86 86H14Q6 86 10 79Z", "M50 37V58", "M50 71V72"]),
    ("calendar", &["M16 22H84V85H16Z", "M16 39H84 M33 14V29 M67 14V29", "M30 54H37 M47 54H54 M64 54H71 M30 69H37 M47 69H54 M64 69H71"]),
    ("location_pin", &["M50 89Q22 57 22 39A28 28 0 1 1 78 39Q78 57 50 89Z", "M61 39A11 11 0 1 1 39 39A11 11 0 1 1 61 39"]),
    ("key", &["M54 64A24 24 0 1 1 67 50L89 72V84H76L69 76V68H60Z", "M43 44A7 7 0 1 1 29 44A7 7 0 1 1 43 44"]),
    ("people", &["M46 34A13 13 0 1 1 20 34A13 13 0 1 1 46 34", "M9 77V72Q9 54 33 54Q57 54 57 72V77Z", "M58 23A13 13 0 1 1 58 46 M62 55Q88 52 91 72V77H68"]),
    ("fire", &["M49 10Q70 26 64 50Q72 45 76 35Q91 58 77 76Q68 89 50 89Q24 89 20 70Q15 50 33 35Q31 50 38 53Q53 39 49 10Z", "M50 58Q64 70 61 80Q58 89 50 89Q38 88 38 79Q38 69 50 58Z"]),
    ("scale", &["M50 12V82 M26 84H74 M17 26H83", "M24 28L12 55H36Z M12 55Q24 71 36 55", "M76 28L64 55H88Z M64 55Q76 71 88 55"]),
    ("magnifier", &["M66 41A25 25 0 1 1 16 41A25 25 0 1 1 66 41", "M59 59L86 86 M26 41Q26 26 41 26"]),
    ("arrow_right", &["M13 50H86", "M61 25L86 50 61 75"]),
    ("check", &["M17 53L39 74 84 27"]),
    ("tiger", &[
        "M19 36C6 25 17 10 29 17L36 24Q50 19 64 24L71 17C83 10 94 25 81 36Q91 51 84 69Q78 86 50 88Q22 86 16 69Q9 51 19 36Z",
        "M39 32H61 M42 41H58 M37 49H63 M50 30V49 M20 49L29 54 M18 60L26 64 M80 49L71 54 M82 60L74 64",
        "M32 59Q36 54 40 59 M60 59Q64 54 68 59 M44 66H56L50 72Z M50 72Q45 80 39 74 M50 72Q55 80 61 74",
    ]),
];

struct TrendEndpoint<'a> {
    x: f64,
    y: f64,
    value: &'a str,
}

struct IconDrawing<'a> {
    paths: Vec<String>,
    endpoints: Option<[TrendEndpoint<'a>; 2]>,
}

fn icon_drawing(key: &str) -> Result<IconDrawing<'_>> {
    if let Some((_, paths)) = ICONS.iter().find(|(name, _)| *name == key) {
        return Ok(IconDrawing {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            endpoints: None,
        });
    }
    let data = key
        .strip_prefix("trend:")
        .with_context(|| format!("未知图标 {key}"))?;
    let labels: Vec<_> = data.split(',').map(str::trim).collect();
    let values = labels
        .iter()
        .map(|value| value.parse::<f64>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("趋势图需要逗号分隔的数字")?;
    ensure!(
        values.len() >= 2 && values.iter().all(|value| value.is_finite()),
        "趋势图至少需要两个有限数字"
    );
    // 先缩放再求差，避免跨度很大的合法数值在归一化时溢出。
    let magnitude = values
        .iter()
        .fold(0.0_f64, |max, value| max.max(value.abs()))
        .max(f64::MIN_POSITIVE);
    let values: Vec<_> = values.into_iter().map(|value| value / magnitude).collect();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let x = 15.0 + 72.0 * i as f64 / (values.len() - 1) as f64;
            let y = if max == min {
                48.0
            } else {
                72.0 - 44.0 * (value - min) / (max - min)
            };
            (x, y)
        })
        .collect();
    let mut line = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        let cmd = if i == 0 { 'M' } else { 'L' };
        write!(line, "{cmd}{x:.4} {y:.4}").unwrap();
    }
    let (end_x, end_y) = points[points.len() - 1];
    let (prev_x, prev_y) = points[points.len() - 2];
    let angle = (end_y - prev_y).atan2(end_x - prev_x);
    let wing = |a: f64| (end_x - 11.0 * a.cos(), end_y - 11.0 * a.sin());
    let (ax, ay) = wing(angle - 0.55);
    let (bx, by) = wing(angle + 0.55);
    let arrow = format!("M{ax:.4} {ay:.4}L{end_x:.4} {end_y:.4} {bx:.4} {by:.4}");
    let mut paths = vec!["M5 14V88H97 M5 68H8 M5 48H8 M5 28H8".to_owned(), line, arrow];
    let endpoints = [0, points.len() - 1].map(|i| {
        let (x, y) = points[i];
        paths.push(format!("M{} {y}H{}", x - 0.6, x + 0.6));
        TrendEndpoint { x, y, value: labels[i] }
    });
    Ok(IconDrawing { paths, endpoints: Some(endpoints) })
}

fn validate_script(script: &ExplainerScript) -> Result<()> {
    ensure!(!script.scenes.is_empty(), "脚本至少需要一个场景");
    for field in [
        &script.brand,
        &script.title_line1,
        &script.title_line2,
        &script.date_label,
    ] {
        ensure!(!field.trim().is_empty(), "品牌、两行标题和日期都不能为空");
    }
    for (i, scene) in script.scenes.iter().enumerate() {
        let number = i + 1;
        let heading = scene.heading.trim();
        let heading_units = if scene.photo_paths.is_empty() && scene.price_badge.is_none() {
            heading.chars().count()
        } else {
            let words = heading
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|word| !word.is_empty())
                .count();
            let other_chars = heading
                .chars()
                .filter(|c| !c.is_ascii_alphanumeric() && !c.is_whitespace())
                .count();
            words + other_chars
        };
        let heading_limit = if scene.photo_paths.is_empty() { 8 } else { 32 };
        ensure!(
            (1..=heading_limit).contains(&heading_units),
            "第 {number} 幕标题须为 1 至 {heading_limit} 个字，实拍标题中的英文和数字按词计"
        );
        ensure!(
            scene.icons.len() <= 3 && scene.labels.len() == scene.icons.len()
                && (!scene.icons.is_empty() || !scene.photo_paths.is_empty()),
            "第 {number} 幕须有 1 至 3 个图标且标签数量须一致，实拍场景可省略图标"
        );
        ensure!(scene.photo_paths.len() <= 2, "第 {number} 幕最多支持两张照片");
        ensure!(
            scene.highlights.len() <= 3 && scene.highlights.iter()
                .all(|text| (1..=10).contains(&text.trim().chars().count())),
            "第 {number} 幕最多三条卖点，每条须为 1 至 10 个字"
        );
        ensure!(
            scene.labels.iter().all(|label| !label.trim().is_empty()),
            "第 {number} 幕有空白标签"
        );
        ensure!(
            !scene.sentences.is_empty()
                && scene.sentences.iter().all(|text| !text.trim().is_empty()),
            "第 {number} 幕缺少有效旁白"
        );
    }
    Ok(())
}

pub fn script_from_magpie_json(json: &str) -> Result<ExplainerScript> {
    let json = json.trim().trim_start_matches('\u{feff}').trim();
    let body = if let Some(("```json" | "```", rest)) = json
        .split_once('\n')
        .map(|(head, rest)| (head.trim_end(), rest))
    {
        rest.trim_end()
            .strip_suffix("```")
            .context("Magpie JSON 代码围栏未闭合")?
    } else {
        json
    };
    let script: ExplainerScript = serde_json::from_str(body).context("无法解析 Magpie 解读脚本")?;
    validate_script(&script)?;
    ensure!(
        (5..=8).contains(&script.scenes.len()),
        "Magpie 脚本需要 5 至 8 个场景"
    );
    for (i, scene) in script.scenes.iter().enumerate() {
        ensure!(
            (1..=4).contains(&scene.sentences.len())
                && scene
                    .sentences
                    .iter()
                    .all(|s| s.trim().chars().count() <= 30),
            "第 {} 幕须有 1 至 4 句旁白，每句最多 30 字",
            i + 1
        );
        for key in &scene.icons {
            icon_drawing(key).with_context(|| format!("第 {} 幕图标无效", i + 1))?;
        }
    }
    Ok(script)
}

pub fn build_magpie_prompt(daily_digest_text: &str) -> String {
    let keys = ICONS
        .iter()
        .map(|(key, _)| *key)
        .collect::<Vec<_>>()
        .join("、");
    format!(
        "为示例车友二手车捡漏群写当日车源与行情的竖屏日报解读。以摘要中的信息为准，不虚构价格、车况或走势。\n\
         仅输出 JSON 对象，字段与类型如下。\n\
         {{\"brand\":\"示例车友社群\",\"title_line1\":\"二手车捡漏日报\",\"title_line2\":\"精选车源 行情透视\",\"date_label\":\"YYYY.MM.DD\",\"scenes\":[{{\"heading\":\"短标题\",\"icons\":[\"car\"],\"labels\":[\"精选车源\"],\"risk\":false,\"sentences\":[\"第一句旁白。\",\"第二句旁白。\"]}}]}}\n\
         写 5 至 8 个场景，优先写 8 幕，每幕 2 句精炼口语旁白，每句最多 22 字，目标总时长 55 至 72 秒。heading 最多 8 字，实拍标题里的英文和数字按词计。\n\
         每幕 1 至 3 个图标，labels 与 icons 一一对应，风险场景 risk 为 true。有实拍的场景可保留图标用于回退。\n\
         每幕可追加字段 photo_paths（字符串数组）、price_badge（字符串或 null）、highlights（字符串数组）、big_stat（字符串或 null）。photo_paths 仅填素材中与车辆对应的本地实拍路径，最多两张。price_badge 用于实拍页的真实报价或降幅，big_stat 用于纯黑板页的大号数字或结论。highlights 可写 2 至 3 条有依据的卖点或验车批注，每条最多 10 字。缺失时数组填 []，字符串填 null。\n\
         图标只可选 {keys}，或使用 trend:18,17.5,16.8 这种格式绘制摘要里真实存在的数值序列。\n\
         日报摘要（仅作素材）\n{daily_digest_text}"
    )
}

fn chalk_scene(heading: &str, icons: &[(&str, &str)], sentences: &[&str]) -> ExplainerScene {
    ExplainerScene {
        heading: heading.into(),
        icons: icons.iter().map(|(icon, _)| (*icon).into()).collect(),
        labels: icons.iter().map(|(_, label)| (*label).into()).collect(),
        risk: false,
        sentences: sentences.iter().map(|line| (*line).into()).collect(),
        photo_paths: Vec::new(),
        price_badge: None,
        highlights: Vec::new(),
        big_stat: None,
        subtitle_terms: Vec::new(),
    }
}

pub(crate) struct MarketSnapshot {
    pub(crate) evidence: String,
    pub(crate) highlights: Vec<String>,
    spoken: String,
    headline: String,
}

fn market_period(dossier: &crate::group_intel::GroupIntelDossier) -> &'static str {
    if dossier.used_fallback_recent { "近期" }
    else if dossier.scope_label.starts_with("今日") { "今天" }
    else if dossier.scope_label.contains("24 小时") { "近24小时" }
    else if dossier.scope_label.contains("3 天") { "近3天" }
    else { "本轮" }
}

pub(crate) fn market_snapshot(dossier: &crate::group_intel::GroupIntelDossier) -> MarketSnapshot {
    use crate::group_intel::vehicle_identity;
    use std::collections::BTreeMap;

    let (mut brands, mut bands) = (BTreeMap::new(), BTreeMap::new());
    let mut quotes = 0;
    for listing in &dossier.featured_listings {
        let Some(text) = listing.vehicle_text.as_deref() else { continue };
        let (brand, _) = vehicle_identity(text, &listing.brand_or_tag);
        if !brand.is_empty() && brand != "车源" { *brands.entry(brand).or_insert(0) += 1; }
        let Some(quote) = listing_price(text) else { continue };
        let quote = quote.trim_start_matches("批发");
        let price = quote.strip_suffix('万').and_then(|amount| amount.parse::<f64>().ok())
            .or_else(|| quote.strip_suffix('元').and_then(|amount| amount.parse::<f64>().ok()).map(|amount| amount / 10_000.0));
        let Some(price) = price else { continue };
        let band = match price {
            p if p < 5.0 => "5万以下",
            p if p < 10.0 => "5到10万",
            p if p < 20.0 => "10到20万",
            p if p < 30.0 => "20到30万",
            p if p < 50.0 => "30到50万",
            _ => "50万以上",
        };
        *bands.entry(band).or_insert(0) += 1;
        quotes += 1;
    }
    let mut brands: Vec<_> = brands.into_iter().collect();
    brands.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let top_brand = brands.first().map(|(name, count)| (name.as_str(), *count));
    let top_band = bands.iter().max_by_key(|(_, count)| *count)
        .filter(|(_, max)| bands.values().filter(|count| *count == *max).count() == 1);
    let total = dossier.total_listings;
    let period = market_period(dossier);
    let brand_label = top_brand.map(|(name, count)| format!("{name}{count}台"));
    let price_label = top_band.map(|(band, count)| format!("{band}有{count}台"));
    let quote_label = (quotes > 0).then(|| format!("明确报价{quotes}台"));
    let headline = format!("{total}台车源");
    let highlights = [brand_label, quote_label, price_label].into_iter().flatten().collect();
    let mut spoken = format!("{period}群内共{total}台车源");
    if let Some((name, count)) = top_brand {
        write!(spoken, "，{name}占{count}台").unwrap();
    }
    if let Some((band, _)) = top_band {
        write!(spoken, "。有报价的车里，{band}最多").unwrap();
    } else if quotes > 0 {
        spoken.push_str("。报价最多的价位有并列");
    } else if total > 0 {
        spoken.push_str("，暂无明确报价");
    }
    spoken.push('。');
    let evidence = format!("范围：{}，口播时间用{period}；总车源{total}；品牌统计（前五）{:?}；盘面胶囊{headline}；明确报价样本{quotes}，分档计数{bands:?}。参考口播：{spoken}",
        dossier.scope_label, &brands[..brands.len().min(5)]);
    MarketSnapshot { evidence, highlights, spoken, headline }
}

pub fn build_script_from_dossier(
    dossier: &crate::group_intel::GroupIntelDossier,
    group_name: &str,
    storyboard: Option<&crate::video_studio::VideoStoryboard>,
) -> ExplainerScript {
    use crate::video_studio::clean_display_text;
    let brand: String = if group_name.contains("示例车友") {
        "示例车友社群".into()
    } else {
        let name: String = clean_display_text(group_name).chars().take(8).collect();
        if name.trim().is_empty() { "车友社群".into() } else { name.trim().into() }
    };
    let mut scenes = Vec::new();
    for (listing_idx, listing) in dossier.featured_listings.iter().enumerate() {
        if listing.photo_paths.is_empty() {
            continue;
        }
        let number = ["一", "二", "三", "四"][scenes.len()];
        let car_scene = storyboard.and_then(|plan| {
            let mut matches = plan.scenes.iter().filter(|scene| scene.listing_idx == listing_idx);
            let scene = matches.next()?;
            matches.next().is_none().then_some(scene)
        });
        scenes.push(listing_scene(listing, number, car_scene));
        if scenes.len() == 4 {
            break;
        }
    }
    let photographed_count = scenes.len();

    let market = market_snapshot(dossier);
    let closing = if group_name.contains("示例车友") {
        "关注示例车友，明天继续看车。"
    } else {
        "关注群内车源，明天继续蹲实车捡漏！"
    };
    let mut recap = chalk_scene("群内挂牌行情", &[("chart_up", "车源分布"), ("scale", "挂牌报价")], &[]);
    let market_spoken = storyboard.map(|plan| clean_narration(&plan.market_summary_spoken))
        .filter(|line| line.trim_end_matches(['。', '.', '！', '!', '？', '?'])
            .split(['，', ',']).map(str::trim)
            .eq(market.spoken.trim_end_matches('。').split('，')))
        .unwrap_or(market.spoken);
    recap.sentences = market_spoken.split_inclusive('。').map(str::to_owned).collect();
    recap.sentences.push(closing.into());
    recap.big_stat = Some(market.headline);
    recap.highlights = market.highlights.clone();
    if let Some(plan) = storyboard {
        let mut highlights = Vec::new();
        for tag in &plan.market_highlights {
            if market.highlights.contains(tag) && !highlights.contains(tag) {
                highlights.push(tag.clone());
            }
        }
        if highlights.len() == market.highlights.len() { recap.highlights = highlights; }
    }
    scenes.push(recap);
    ExplainerScript {
        brand,
        title_line1: "二手车捡漏日报".into(),
        title_line2: if photographed_count > 0 {
            format!("{} · {}台实拍", market_period(dossier), photographed_count)
        } else { market_period(dossier).into() },
        date_label: chrono::Local::now().format("%Y.%m.%d").to_string(),
        scenes,
    }
}

fn listing_scene(
    listing: &crate::group_intel::DetectedListing,
    number: &str,
    storyboard: Option<&crate::video_studio::StoryboardCarScene>,
) -> ExplainerScene {
    use crate::video_studio::clean_display_text;
    let raw_text = listing.vehicle_text.as_deref().unwrap_or(&listing.summary_line);
    let text = clean_narration(raw_text);
    let source_model = model_without_amount(&listing_title(&text, &listing.brand_or_tag));
    let model = storyboard.map(|scene| model_without_amount(&clean_display_text(&scene.model_title)))
        .filter(|title| !crate::group_intel::is_generic_vehicle_title(title))
        .unwrap_or_else(|| source_model.clone());
    static MODEL_YEAR: OnceLock<regex::Regex> = OnceLock::new();
    let model_year = MODEL_YEAR.get_or_init(|| regex::Regex::new(r"^(?:20)?[0-9]{2}\s*(?:年|款)\s*").unwrap());
    let subtitle_terms = vec![model.clone(), model_year.replace(&model, "").into_owned(), source_model.clone(),
        crate::group_intel::listing_model(&text, &listing.brand_or_tag)];
    let model = if model.chars().count() <= 24 { model.trim() } else { &source_model };
    let source_price = listing_price(raw_text);
    let price = source_price.clone().or_else(|| {
        ["面议", "电议", "议价"].into_iter().find(|tag| text.contains(tag)).map(str::to_owned)
    });
    static KM: OnceLock<regex::Regex> = OnceLock::new();
    let km = KM.get_or_init(|| regex::Regex::new(r"(?i)km").unwrap());
    let mut highlights = Vec::new();
    for tag in storyboard.into_iter().flat_map(|scene| &scene.spec_tags).map(|tag| {
        km.replace_all(&clean_narration(tag), "公里").replace(['|', '｜'], " ").trim().to_owned()
    }).chain(listing_specs(&text)) {
        if highlights.len() == 3 { break; }
        let duplicates_price = price.as_ref().is_some_and(|price| {
            tag.contains(price) || listing_price(&tag).zip(listing_price(price))
                .is_some_and(|(tag, price)| tag.trim_start_matches("批发") == price.trim_start_matches("批发"))
        });
        if (1..=10).contains(&tag.chars().count()) && !duplicates_price && !highlights.contains(&tag) {
            highlights.push(tag);
        }
    }
    let mut scene = chalk_scene(&format!("精选{number}号 · {model}"), &[("car", "群内实拍")], &[]);
    scene.subtitle_terms = subtitle_terms;
    scene.photo_paths = listing.photo_paths.iter().take(2).cloned().collect();
    let spoken = storyboard.map(|scene| clean_narration(&scene.spoken))
        .filter(|line| {
            !line.starts_with("来看这台") && !line.contains("发布信息标注") && !line.contains("逐项核对")
                && listing_price(line).is_none_or(|said| source_price.as_ref().is_some_and(|source| {
                    said.trim_start_matches("批发") == source.trim_start_matches("批发")
                }))
        })
        .unwrap_or_default();
    scene.sentences = spoken.split_inclusive(['。', '！', '？', '!', '?'])
        .map(str::trim).filter(|part| part.chars().any(char::is_alphanumeric))
        .map(str::to_owned).collect();
    if scene.sentences.is_empty() {
        scene.sentences = fallback_car_review(model, price.as_deref(), &highlights);
    }
    static BARE_MILEAGE: OnceLock<regex::Regex> = OnceLock::new();
    let mileage = BARE_MILEAGE.get_or_init(|| regex::Regex::new(r"([，,。]\s*)([0-9]+(?:\.[0-9]+)?万?公里)").unwrap());
    for sentence in &mut scene.sentences {
        *sentence = mileage.replace_all(sentence, "${1}里程${2}").into_owned();
    }
    scene.price_badge = price;
    scene.highlights = highlights;
    scene
}

fn clean_narration(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::video_studio::clean_display_text(&normalize_mileage(&text))
}

fn normalize_mileage(text: &str) -> String {
    static MILEAGE: OnceLock<regex::Regex> = OnceLock::new();
    let pattern = MILEAGE.get_or_init(|| regex::Regex::new(
        r"(?i)(?-u:\b)([0-9]+(?:\.[0-9]+)?\s*万?)\s*km(?-u:\b)"
    ).unwrap());
    pattern.replace_all(text, |caps: &regex::Captures<'_>| {
        format!("{}公里", caps[1].split_whitespace().collect::<String>())
    }).into_owned()
}

pub(crate) fn listing_price(text: &str) -> Option<String> {
    use regex::Regex;
    static COMMA_DECIMAL: OnceLock<Regex> = OnceLock::new();
    static GROUPED_YUAN: OnceLock<Regex> = OnceLock::new();
    static PRICE_RANGE: OnceLock<Regex> = OnceLock::new();
    static EXPLICIT: OnceLock<Regex> = OnceLock::new();
    static AMOUNT: OnceLock<Regex> = OnceLock::new();
    static BARE_QUOTE: OnceLock<Regex> = OnceLock::new();
    static NON_PRICE_PREFIX: OnceLock<Regex> = OnceLock::new();
    let comma_decimal = COMMA_DECIMAL.get_or_init(|| Regex::new(
        r"([0-9]{1,3})[,，]([0-9]{1,2})(\s*(?:万元?|[wW]|元|交车|拿走|带走|包过户)|\s*$)"
    ).unwrap());
    let grouped_yuan = GROUPED_YUAN.get_or_init(|| Regex::new(r"(?-u:\b)[0-9]{1,3}(?:[,，][0-9]{3}){1,2}\s*元").unwrap());
    let grouped = grouped_yuan.replace_all(text, |span: &regex::Captures<'_>| span[0].replace([',', '，'], ""));
    let normalized = comma_decimal.replace_all(&grouped, "${1}.${2}${3}");
    let text = normalized.as_ref();
    let range = PRICE_RANGE.get_or_init(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?\s*(?:万|元|[wW])?\s*(?:到|至|[-–~～])\s*[0-9]+(?:\.[0-9]+)?\s*(?:万|元|[wW])").unwrap());
    let ranges: Vec<_> = range.find_iter(text).collect();
    let inside_range = |start| ranges.iter().any(|span| span.start() <= start && start < span.end());
    let non_price_prefix = NON_PRICE_PREFIX.get_or_init(|| Regex::new(concat!(
        r"(?:理赔|出险|保险|维修费|指导价?|购置税|优惠|降价|里程(?:数)?|表显|实表|公里数|预期|预算|收购价|首付|定金|月供|贷款|选装包|选装|原厂配置|新车价)",
        r"(?:金额|记录|价格|价值|大约|大概|大概是|是|有|约|高达|共|累计)*[\s:：￥¥]*$"
    )).unwrap());
    let explicit = EXPLICIT.get_or_init(|| Regex::new(concat!(
        r"(报价|标价|一口价|售价|卖价|特价|批发价?|全款|明盘|价格|现价|现在|车主要|客户要|车主报|只要|仅需|[¥￥])",
        r"\s*[:：]?\s*[¥￥]?\s*([0-9]+(?:\.[0-9]+)?)(?:\s*(万元?|[wW]|元))?"
    )).unwrap());
    let amount = AMOUNT.get_or_init(|| Regex::new(
        r"([0-9]{1,6}(?:\.[0-9]{1,2})?)\s*(万元?|[wW]|元?\s*(?:交车|拿走|带走|包过户))"
    ).unwrap());
    let bare_quote = BARE_QUOTE.get_or_init(|| Regex::new(
        r"(?:^|[，,。；;\r\n])\s*(?:现在\s*[:：]?\s*)?([0-9]{1,3}\.[0-9]{1,2})\s*[。！!.]?\s*$"
    ).unwrap());
    static MILEAGE_TAIL: OnceLock<Regex> = OnceLock::new();
    let mileage_tail = MILEAGE_TAIL.get_or_init(|| Regex::new(
        r"(?i)^(?:[0-9]+\s*[千百十]?\s*)*[多余来]?\s*(?:公里|千米|km|英里)"
    ).unwrap());
    let is_mileage = |end: usize| {
        mileage_tail.is_match(text[end..].trim_start())
    };
    let is_approximate = |end: usize| {
        let tail = text[end..].trim_start();
        ["多", "余", "左右", "附近", "上下", "以内", "起"].iter().any(|word| tail.starts_with(word))
    };
    explicit.captures_iter(text).filter_map(|caps| {
        let found = caps.get(0)?;
        let amount = caps.get(2)?;
        let whole = caps[2].split('.').next()?;
        let raw_unit = caps.get(3).map(|u| u.as_str());
        if inside_range(amount.start()) || is_mileage(found.end()) || is_approximate(found.end())
            || text[found.end()..].strip_prefix([',', '，'])
                .is_some_and(|suffix| suffix.starts_with(|ch: char| ch.is_ascii_digit()))
            || non_price_prefix.is_match(&text[..found.start()])
            || caps[2].split('.').nth(1).is_some_and(|decimal| decimal.len() > 2)
        {
            return None;
        }
        if &caps[1] == "现在"
            && !text[found.end()..].trim_matches(|ch: char| ch.is_whitespace() || "。！!".contains(ch)).is_empty() {
            return None;
        }
        let rank = (matches!(&caps[1], "现在" | "现价"), std::cmp::Reverse(found.start()));
        let prefix = if caps[1].starts_with("批发") { "批发" } else { "" };
        let has_currency = found.as_str().contains(['¥', '￥']);
        let unit = raw_unit.or(has_currency.then_some("元"));
        if (4..=6).contains(&whole.len()) && matches!(unit, None | Some("元")) {
            return Some((rank, format!("{prefix}{}", yuan_quote(&caps[2])?)));
        }
        if whole.len() > 3 || (whole.len() == 3 && unit.is_none() && !caps[2].contains('.')) {
            return None;
        }
        let unit = if unit == Some("元") { "元" } else { "万" };
        Some((rank, format!("{prefix}{}{unit}", &caps[2])))
    }).max_by_key(|(rank, _)| *rank).map(|(_, quote)| quote).or_else(|| amount.captures_iter(text).find_map(|caps| {
        let found = caps.get(0)?;
        let prefix = &text[..found.start()];
        let before = prefix.chars().next_back();
        let tail = text[found.end()..].trim_start();
        if inside_range(found.start()) || before.is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
            || is_mileage(found.end()) || is_approximate(found.end())
            || non_price_prefix.is_match(prefix)
            || ["理赔", "出头公里", "实表", "表显", "里程"].iter().any(|word| tail.starts_with(word))
        {
            return None;
        }
        let value = &caps[1];
        let unit = caps[2].trim();
        let digits = value.split('.').next()?.len();
        let explicit_unit = matches!(unit, "万" | "万元" | "w" | "W") || unit.starts_with('元');
        if digits == 3 && !explicit_unit && !value.contains('.') {
            // 群内“138交车”之类缺小数点又没写单位，不能按 138 万挂牌。
            return None;
        }
        if digits <= 3 {
            let unit = if unit.starts_with('元') { "元" } else { "万" };
            Some(format!("{value}{unit}"))
        } else if !matches!(unit, "万" | "万元" | "w" | "W") {
            yuan_quote(value)
        } else { None }
    })).or_else(|| bare_quote.captures(text.trim()).map(|caps| format!("{}万", &caps[1])))
}

fn yuan_quote(value: &str) -> Option<String> {
    let yuan: f64 = value.parse().ok()?;
    let wan = format!("{:.6}", yuan / 10_000.0);
    Some(format!("{}万", wan.trim_end_matches('0').trim_end_matches('.')))
}

pub(crate) fn listing_specs(text: &str) -> impl Iterator<Item = String> + '_ {
    use regex::Regex;
    static YEAR: OnceLock<Regex> = OnceLock::new();
    static MILEAGE: OnceLock<Regex> = OnceLock::new();
    let year = YEAR.get_or_init(|| Regex::new(r"(?-u:\b)(?:20)?[0-9]{2}\s*(?:年(?:上牌)?|款)").unwrap());
    let mileage = MILEAGE.get_or_init(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?\s*万?\s*公里").unwrap());
    [year, mileage].into_iter().filter_map(move |pattern| {
        pattern.find(text).map(|found| found.as_str().replace(' ', ""))
    })
}

pub(crate) fn model_without_amount(title: &str) -> String {
    static AMOUNT: OnceLock<regex::Regex> = OnceLock::new();
    let amount = AMOUNT.get_or_init(|| regex::Regex::new(r"[0-9]+(?:\.[0-9]+)?\s*万").unwrap());
    amount.find(title).map_or(title, |m| &title[..m.start()]).trim_end_matches(
        |c: char| c.is_whitespace() || "，,·".contains(c)
    ).to_owned()
}

pub(crate) fn listing_title(text: &str, brand: &str) -> String {
    let model = crate::group_intel::listing_model(text, brand);
    if model != brand {
        if text.contains(brand) && !model.contains(brand) {
            return format!("{brand}{model}");
        }
        return model;
    }
    if !brand.is_empty() {
        if let Some((_, suffix)) = text.split_once(brand) {
            let details = suffix.trim_start().split(['，', ',', '。', '/', '；', ';', '|', '！', '、', '：'])
                .next().unwrap_or_default();
            let cut = ["上牌", "公里", "实表", "原版", "车况", "报价", "批发", "全款"]
                .into_iter().filter_map(|word| details.find(word)).min().unwrap_or(details.len());
            let series: String = model_without_amount(&details[..cut]).chars().take(20).collect();
            if !series.is_empty() {
                return format!("{brand}{series}");
            }
        }
    }
    if brand.is_empty() || brand == "车源" {
        "群内实拍".into()
    } else {
        format!("{brand}实拍")
    }
}

fn fallback_car_review(model: &str, price: Option<&str>, specs: &[String]) -> Vec<String> {
    let mut details = vec![model.to_owned()];
    if let Some(price) = price {
        details.push(format!("群里挂{price}"));
    }
    if !specs.is_empty() {
        details.push(format!("卖家说{}", specs.join("，")));
    }
    vec![format!("{}。", details.join("，"))]
}

pub(crate) struct WorkDir(pub(crate) PathBuf);

impl WorkDir {
    pub(crate) fn create(parent: &Path) -> Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".explainer-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err).context("创建黑板解读临时目录失败"),
            }
        }
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct SceneTiming {
    start: usize,
    speech_end: usize,
    subtitles: Vec<TimedSubtitle>,
}

struct Audio {
    scenes: Vec<SceneTiming>,
    outro_start: usize,
    samples: usize,
}

fn make_audio(
    script: &ExplainerScript,
    ffmpeg: &Path,
    work: &Path,
) -> Result<Audio> {
    let lines: Vec<_> = script
        .scenes
        .iter()
        .flat_map(|scene| scene.sentences.iter().map(|sentence| normalize_mileage(sentence)))
        .collect();
    let subtitle_terms: Vec<_> = script.scenes.iter().flat_map(|scene| {
        std::iter::repeat_n(scene.subtitle_terms.as_slice(), scene.sentences.len())
    }).collect();
    let mut pages = prepare_subtitles(&lines, &subtitle_terms, work)?.into_iter();
    let wavs = synthesize_daily_voice(&lines, work)?;
    let mut wavs = wavs.iter();
    let mut pcm = vec![0; 2 * INTRO_SAMPLES];
    let mut scenes = Vec::new();
    for (index, scene) in script.scenes.iter().enumerate() {
        let start = if index == 0 { 0 } else { pcm.len() / 2 };
        let mut subtitles = Vec::new();
        let mut speech_end = start;
        for _ in &scene.sentences {
            let wav = wavs.next().context("示例车友配音返回的音频数量不足")?;
            let decoded = ffmpeg_command(ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
                .arg(wav)
                .args(["-vn", "-ac", "1", "-ar", "24000", "-f", "s16le", "pipe:1"])
                .output()
                .context("调用 FFmpeg 解码旁白失败")?;
            ensure!(
                decoded.status.success(),
                "旁白解码失败 {}: {}",
                wav.display(),
                String::from_utf8_lossy(&decoded.stderr)
            );
            ensure!(
                !decoded.stdout.is_empty() && decoded.stdout.len() % 2 == 0,
                "旁白没有有效的 PCM 样本: {}",
                wav.display()
            );
            let sentence_start = pcm.len() / 2;
            let duration = decoded.stdout.len() / 2;
            let pages = pages.next().context("旁白缺少对应字幕")?;
            let total: usize = pages.iter().map(SubtitlePage::weight).sum();
            let mut offset = 0;
            for page in pages {
                let start = sentence_start + duration * offset / total;
                offset += page.weight();
                let end = sentence_start + duration * offset / total;
                subtitles.push(TimedSubtitle { start, end, page });
            }
            pcm.extend_from_slice(&decoded.stdout);
            speech_end = pcm.len() / 2;
            // 场景最后一句后的停顿同时用于黑板淡出。
            pcm.resize(pcm.len() + 2 * GAP_SAMPLES, 0);
        }
        scenes.push(SceneTiming {
            start,
            speech_end,
            subtitles,
        });
    }
    let outro_start = pcm.len() / 2;
    let samples = (outro_start + OUTRO_SAMPLES).next_multiple_of(SAMPLES_PER_FRAME);
    pcm.resize(2 * samples, 0);
    write_wav(&work.join("audio.wav"), &pcm)?;
    Ok(Audio {
        scenes,
        outro_start,
        samples,
    })
}

fn write_wav(path: &Path, pcm: &[u8]) -> Result<()> {
    let riff_len: u32 = (pcm.len() + 36).try_into().context("旁白超过 WAV 容量")?;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&riff_len.to_le_bytes());
    header.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    header.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    header.extend_from_slice(&(2 * SAMPLE_RATE as u32).to_le_bytes());
    header.extend_from_slice(b"\x02\0\x10\0data");
    header.extend_from_slice(&(riff_len - 36).to_le_bytes());
    let mut file = fs::File::create(path)?;
    file.write_all(&header)?;
    file.write_all(pcm)?;
    Ok(())
}

fn render_svg(width: u32, height: u32, body: &str) -> Result<sk::Pixmap> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" font-family="Microsoft YaHei, SimHei, sans-serif">{body}</svg>"#
    );
    static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fontdb = FONT_DB.get_or_init(|| {
        let mut db = shared_svg_fontdb();
        let bold = Path::new(r"C:\Windows\Fonts\msyhbd.ttc");
        if bold.is_file() {
            let _ = Arc::make_mut(&mut db).load_font_file(bold);
        }
        db
    });
    let options = usvg::Options {
        fontdb: Arc::clone(fontdb),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &options).context("解析黑板解读图层失败")?;
    let mut pixmap = sk::Pixmap::new(width, height).context("分配黑板解读图层失败")?;
    resvg::render(&tree, sk::Transform::identity(), &mut pixmap.as_mut());
    Ok(pixmap)
}

fn text_width_units(text: &str) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { 0.68 } else { 1.0 })
        .sum::<f32>()
        .max(1.0)
}

fn text_svg(text: &str, x: f32, y: i32, size: f32, color: &str, outline: f32) -> String {
    let stroke = if outline > 0.0 {
        format!(
            r##" stroke="#071226" stroke-width="{outline}" stroke-linejoin="round" paint-order="stroke fill""##
        )
    } else {
        String::new()
    };
    format!(
        r#"<text x="{x}" y="{y}" text-anchor="middle" font-size="{size}" font-weight="bold" fill="{color}"{stroke}>{}</text>"#,
        esc_svg(text)
    )
}

fn draw_layer(
    target: &mut sk::Pixmap,
    layer: &sk::Pixmap,
    x: i32,
    y: i32,
    opacity: f32,
    transform: sk::Transform,
) {
    let paint = sk::PixmapPaint {
        opacity,
        quality: sk::FilterQuality::Bilinear,
        ..Default::default()
    };
    target.draw_pixmap(x, y, layer.as_ref(), &paint, transform, None);
}

const BACKGROUND: &str = r##"
  <defs>
    <linearGradient id="navy" x2="0%" y2="100%"><stop stop-color="#0B1F3F"/><stop offset="100%" stop-color="#0A1730"/></linearGradient>
    <radialGradient id="glow" cx="50%" cy="45%" r="57%"><stop stop-color="#294E82" stop-opacity="0.49"/><stop offset="100%" stop-color="#294E82" stop-opacity="0"/></radialGradient>
    <linearGradient id="board" x2="0%" y2="100%"><stop stop-color="#1E3B30"/><stop offset="100%" stop-color="#16302A"/></linearGradient>
  </defs>
  <rect width="720" height="1280" fill="url(#navy)"/><rect width="720" height="1280" fill="url(#glow)"/>
"##;

fn background_layer() -> Result<sk::Pixmap> {
    let mut background = render_svg(
        WIDTH,
        HEIGHT,
        &format!(
            r##"{BACKGROUND}
            <rect y="{BOARD_Y}" width="{WIDTH}" height="{BOARD_HEIGHT}" fill="url(#board)"/>
            <path d="M0 {BOARD_Y}H{WIDTH}v8H0Z M0 {bottom}H{WIDTH}v8H0Z" fill="#3A2A20"/>
            <g fill="none" stroke="#fff" stroke-opacity="0.04" stroke-linecap="round">
              <path d="M-26 525Q58 423 183 447" stroke-width="26"/>
              <path d="M-21 555Q68 455 214 468" stroke-width="19"/>
              <path d="M6 556Q72 493 162 489" stroke-width="15"/>
            </g>"##,
            bottom = BOARD_Y + BOARD_HEIGHT as i32 - 8,
        ),
    )?;
    // 固定种子生成一次粉笔灰纹理，所有帧共用同一块黑板。
    let row_bytes = WIDTH as usize * 4;
    let start = (BOARD_Y as usize + 8) * row_bytes;
    let end = (BOARD_Y as usize + BOARD_HEIGHT as usize - 8) * row_bytes;
    let mut seed = 0x294e82_u32;
    for pixel in background.data_mut()[start..end].chunks_exact_mut(4) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let alpha = (seed & 15) as u16 + 15; // 约 6% 至 10%，稀疏叠加。
        let shade = match (seed >> 8) & 15 {
            0 => 235,
            1..=3 => 0,
            _ => continue,
        };
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(*channel) * (255 - alpha) + shade * alpha) / 255) as u8;
        }
    }
    Ok(background)
}

fn title_layers(script: &ExplainerScript) -> Result<Vec<sk::Pixmap>> {
    let mut body = text_svg(
        &script.brand,
        360.0,
        66,
        29.0_f32.min(630.0 / text_width_units(&script.brand)),
        "#FFD23F",
        5.0,
    );
    let title_size = 57.0_f32.min(632.0 / text_width_units(&script.title_line1));
    body.push_str(&text_svg(&script.title_line1, 360.0, 140, title_size, "#FFC928", 4.0));
    let info = format!("{}   ·   {}", script.title_line2, script.date_label);
    let info_size = 26.0_f32.min(598.0 / text_width_units(&info));
    body.push_str(&text_svg(&info, 360.0, 196, info_size, "#CCD8E7", 0.0));
    // 片头用缓存的模糊级别，标题稳定后直接使用清晰的静态底板。
    [0.0, 1.3, 2.6, 3.9, 5.2, 6.5].into_iter().map(|blur| {
        if blur == 0.0 {
            render_svg(WIDTH, BOARD_Y as u32, &body)
        } else {
            render_svg(WIDTH, BOARD_Y as u32, &format!(r##"<defs><filter id="blur" x="-10%" y="-10%" width="120%" height="120%"><feGaussianBlur stdDeviation="{blur}"/></filter></defs><g filter="url(#blur)">{body}</g>"##))
        }
    }).collect()
}

struct SubtitlePage {
    lines: Vec<String>,
}

impl SubtitlePage {
    fn weight(&self) -> usize {
        self.lines
            .iter()
            .flat_map(|line| line.chars())
            .filter(|ch| ch.is_alphanumeric())
            .count()
            .max(1)
    }
}

struct TimedSubtitle {
    start: usize,
    end: usize,
    page: SubtitlePage,
}

fn phrase_end(ch: char) -> bool {
    "，。；！？,;!?".contains(ch)
}

fn cannot_start_line(ch: char) -> bool {
    phrase_end(ch) || "、:：.．…）》〉】〕」』”’］｝)]}".contains(ch)
}

fn cannot_end_line(ch: char) -> bool {
    "（《〈【〔「『“‘［｛([{".contains(ch)
}

fn prepare_subtitles(sentences: &[String], terms: &[&[String]], work: &Path) -> Result<Vec<Vec<SubtitlePage>>> {
    let display: Vec<_> = sentences
        .iter()
        .map(|sentence| {
            sentence.split_whitespace().collect::<Vec<_>>().join(" ")
                .trim_start_matches(|ch: char| ch.is_whitespace() || cannot_start_line(ch))
                .trim_end_matches(|ch: char| ch.is_whitespace() || ch == '。')
                .to_owned()
        })
        .collect();
    let input = work.join("subtitle_text.json");
    fs::write(&input, serde_json::to_vec(&(display, terms))?)?;
    // Kokoro 的中文前端已安装 Jieba，批量复用词典，Rust 负责排版和计时。
    let python_path = std::env::var_os("HUITRAIL_PYTHON").unwrap_or_else(|| "python.exe".into());
    let python = Path::new(&python_path);
    let output = ffmpeg_command(python)
        .args(["-c", r#"import json, re, sys, jieba
from pathlib import Path
def segment(sentence, names):
    names = sorted(set(name.strip() for name in names if len(name.strip()) >= 2), key=lambda name: (-len(name), name))
    boundaries = r'\s+|(?<=[\u3400-\u9fff])(?=[A-Za-z0-9])|(?<=[A-Za-z0-9])(?=[\u3400-\u9fff])'
    patterns = [r'\s*'.join(map(re.escape, re.split(boundaries, name))) for name in names]
    patterns.extend([r'[0-9]+(?:\.[0-9]+)?\s*万?\s*(?:公里|千米)', r'[A-Z0-9]+(?:[-‐][A-Z0-9]+)+', r'(?:近|过去)[0-9]+\s*(?:小时|天)'])
    words, offset = [], 0
    for match in re.finditer('|'.join(patterns), sentence, re.IGNORECASE):
        words.extend(jieba.lcut(sentence[offset:match.start()]))
        words.append(match.group())
        offset = match.end()
    words.extend(jieba.lcut(sentence[offset:]))
    return words
sentences, terms = json.loads(Path(sys.argv[1]).read_text(encoding='utf-8'))
print(json.dumps([segment(sentence, names) for sentence, names in zip(sentences, terms)]))"#])
        .arg(&input)
        .output()
        .context("启动 Python 字幕分词失败，请配置 HUITRAIL_PYTHON")?;
    ensure!(output.status.success(), "字幕分词失败：{}", String::from_utf8_lossy(&output.stderr));
    let segmented: Vec<Vec<String>> = serde_json::from_slice(&output.stdout)
        .context("读取字幕分词结果失败")?;
    ensure!(segmented.len() == sentences.len(), "字幕分词结果数量不符");
    segmented.iter().map(|tokens| subtitle_pages(tokens)).collect()
}

fn subtitle_line_choices(tokens: &[String], start: usize) -> Vec<(usize, String)> {
    let mut choices = Vec::new();
    let mut text = String::new();
    for (index, token) in tokens.iter().enumerate().skip(start) {
        text.push_str(token);
        let line = text.trim();
        if line.trim_end_matches(['，', ',', '、']).chars().count() > SUBTITLE_COLUMNS {
            break;
        }
        let end = index + 1;
        let next = tokens[end..].iter().find_map(|token| token.trim().chars().next());
        if !line.is_empty()
            && !line.starts_with(cannot_start_line)
            && !line.ends_with(cannot_end_line)
            && !next.is_some_and(|ch| cannot_start_line(ch) || "的了".contains(ch))
            && !(next.is_some() && line.ends_with(['幅', '副', '处'])
                && line.chars().rev().nth(1).is_some_and(|ch| "一二两三四五六七八九十0123456789".contains(ch)))
        {
            choices.push((end, line.to_owned()));
        }
    }
    choices
}

fn subtitle_emphasis() -> &'static regex::Regex {
    static EMPHASIS: OnceLock<regex::Regex> = OnceLock::new();
    EMPHASIS.get_or_init(|| regex::Regex::new(concat!(
        r"(?:(?:两驱|四驱|[24]驱)\s*)?[0-9一二两三四五六七八九]+\s*座",
        r"|[0-9]+(?:\.[0-9]+)?\s*(?:万\s*(?:公里|元)?|台|公里|元|年|折|[%％])",
        r"|[零〇一二两三四五六七八九十百千万几]+(?:台|公里|元|年|折)",
        r"|[零〇一二两三四五六七八九十百千几]+万[零〇一二两三四五六七八九十百千]*",
    )).unwrap())
}

fn subtitle_pages(tokens: &[String]) -> Result<Vec<SubtitlePage>> {
    // Jieba 可能分开数字和单位，挂牌价、里程和座位数按整组排版。
    let text = tokens.concat();
    let mut highlights = subtitle_emphasis().find_iter(&text).peekable();
    let mut words = Vec::new();
    let (mut start, mut end) = (0, 0);
    for token in tokens {
        end += token.len();
        while highlights.peek().is_some_and(|span| span.end() <= end) {
            highlights.next();
        }
        if !highlights.peek().is_some_and(|span| span.start() < end) {
            words.push(text[start..end].to_owned());
            start = end;
        }
    }
    let clean = |line: &str| line.trim().trim_end_matches('、').trim_end().to_owned();
    let mut clauses = words.split(|word| {
        let word = word.trim();
        !word.is_empty() && word.chars().all(phrase_end)
    }).filter_map(|tokens| {
        let text = clean(&tokens.concat());
        text.chars().any(char::is_alphanumeric).then_some((tokens, text))
    }).peekable();
    let mut pages = Vec::new();
    while let Some((tokens, text)) = clauses.next() {
        let len = text.chars().count();
        if len <= SUBTITLE_COLUMNS {
            let mut lines = vec![text];
            if clauses.peek().is_some_and(|(_, next)| len + next.chars().count() <= SUBTITLE_COLUMNS) {
                lines.push(clauses.next().unwrap().1);
            }
            pages.push(SubtitlePage { lines });
            continue;
        }
        let mut start = 0;
        while start < tokens.len() {
            let rest = clean(&tokens[start..].concat());
            if rest.chars().count() <= SUBTITLE_COLUMNS {
                if !rest.is_empty() { pages.push(SubtitlePage { lines: vec![rest] }); }
                break;
            }
            let choices = subtitle_line_choices(tokens, start);
            let mut best = None;
            for (middle, first) in &choices {
                let first = clean(first);
                for (end, second) in subtitle_line_choices(tokens, *middle) {
                    let second = clean(&second);
                    let left = first.chars().count();
                    let right = second.chars().count();
                    let rank = (end == tokens.len(), left + right >= 18,
                        left.min(right) >= 5, first.ends_with(['的', '了', '和', '与', '但', '再']),
                        std::cmp::Reverse(left.abs_diff(right)), end);
                    if best.as_ref().is_none_or(|(current, _)| rank > *current) {
                        best = Some((rank, vec![first.clone(), second]));
                    }
                }
            }
            let (end, lines) = if let Some(((.., end), lines)) = best {
                (end, lines)
            } else if let Some((end, line)) = choices.last() {
                (*end, vec![clean(line)])
            } else {
                // 过长的专名完整显示，由字幕层压缩字号。
                let end = (start + 1..=tokens.len()).find(|&end| {
                    !tokens[end..].iter().find_map(|word| word.trim().chars().next())
                        .is_some_and(|ch| cannot_start_line(ch) || "的了".contains(ch))
                }).unwrap_or(tokens.len());
                (end, vec![clean(&tokens[start..end].concat())])
            };
            pages.push(SubtitlePage { lines });
            start = end;
        }
    }
    if pages.is_empty() {
        pages.push(SubtitlePage { lines: Vec::new() });
    }
    Ok(pages)
}

fn subtitle_layer(page: &SubtitlePage) -> Result<sk::Pixmap> {
    let mut body = String::new();
    for (i, line) in page.lines.iter().enumerate() {
        let y = 40 + i as i32 * 50;
        let size = 40.0_f32.min(648.0 / text_width_units(line));
        body.push_str(&text_svg(line, 360.0, y + 3, size, "#071226", 5.0));
        write!(body, r##"<text x="360" y="{y}" text-anchor="middle" font-size="{size}" font-weight="bold" fill="#FFFFFF" stroke="#071226" stroke-width="4" stroke-linejoin="round" paint-order="stroke fill">"##).unwrap();
        let mut offset = 0;
        for span in subtitle_emphasis().find_iter(line) {
            body.push_str(&esc_svg(&line[offset..span.start()]));
            write!(body, r##"<tspan fill="#FFD23F">{}</tspan>"##, esc_svg(span.as_str())).unwrap();
            offset = span.end();
        }
        body.push_str(&esc_svg(&line[offset..]));
        body.push_str("</text>");
    }
    render_svg(WIDTH, 108, &body)
}

fn short_brand(brand: &str) -> &str {
    let brand = brand.trim();
    ["二手车捡漏群", "社群", "群"].into_iter()
        .find_map(|suffix| brand.strip_suffix(suffix).map(str::trim).filter(|name| !name.is_empty()))
        .unwrap_or(brand)
}

fn sticker_layer(brand: &str) -> Result<sk::Pixmap> {
    let mut body = String::from(r##"<rect x="2" y="2" width="421" height="68" rx="22" fill="#081322" fill-opacity="0.78" stroke="#070F1E" stroke-width="3"/>"##);
    let follow = format!("关注{}", short_brand(brand));
    let size = 36.0_f32.min(174.0 / text_width_units(&follow));
    body.push_str(&text_svg(&follow, 145.0, (36.0 + 0.36 * size) as i32, size, "#FFD23F", 6.0));
    body.push_str(r##"<path d="M260 48L247 35C238 24 254 16 260 27C266 16 282 24 273 35Z" fill="#FF8BAA" stroke="#071226" stroke-width="4" stroke-linejoin="round"/>"##);
    body.push_str(&text_svg("每日捡漏", 342.0, 49, 36.0, "#FFD23F", 6.0));
    let mut sticker = render_svg(425, 72, &body)?;
    let transform = sk::Transform::from_scale(0.55, 0.55).post_translate(12.0, 8.0);
    let tiger = icon_drawing("tiger")?;
    draw_strokes(&mut sticker, &make_strokes(&tiger.paths, transform)?, f32::INFINITY);
    Ok(sticker)
}

struct Stroke {
    path: sk::Path,
    length: f32,
    transform: sk::Transform,
}

fn stroke_length(path: &sk::Path) -> f32 {
    use sk::PathSegment::*;
    let mut point = sk::Point::from_xy(0.0, 0.0);
    let mut start = point;
    let mut length = 0.0;
    let distance = |a: sk::Point, b: sk::Point| (b.x - a.x).hypot(b.y - a.y);
    let lerp = |a: sk::Point, b: sk::Point, t: f32| {
        sk::Point::from_xy(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
    };
    for segment in path.segments() {
        match segment {
            MoveTo(p) => {
                start = p;
                point = p;
            }
            LineTo(p) => {
                length += distance(point, p);
                point = p;
            }
            QuadTo(..) | CubicTo(..) => {
                let mut prev = point;
                for i in 1..=24 {
                    let t = i as f32 / 24.0;
                    let next = match segment {
                        QuadTo(a, b) => lerp(lerp(point, a, t), lerp(a, b, t), t),
                        CubicTo(a, b, c) => {
                            let middle = lerp(a, b, t);
                            lerp(
                                lerp(lerp(point, a, t), middle, t),
                                lerp(middle, lerp(b, c, t), t),
                                t,
                            )
                        }
                        _ => unreachable!(),
                    };
                    length += distance(prev, next);
                    prev = next;
                }
                point = prev;
            }
            Close => {
                length += distance(point, start);
                point = start;
            }
        }
    }
    length
}

fn make_strokes(paths: &[String], transform: sk::Transform) -> Result<Vec<Stroke>> {
    let mut body = String::new();
    for path in paths {
        // 每个 MoveTo 开启一笔，防止 dash 在同一 path 的多个子路径同时起笔。
        for part in path.split('M').filter(|part| !part.is_empty()) {
            write!(body, r##"<path d="M{part}" fill="none" stroke="{CHALK}" stroke-width="4" stroke-linecap="round"/>"##).unwrap();
        }
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">{body}</svg>"#
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).context("解析粉笔图标失败")?;
    tree.root()
        .children()
        .iter()
        .map(|node| {
            let usvg::Node::Path(path) = node else {
                bail!("粉笔图标应由 SVG path 组成")
            };
            let path = path.data().clone();
            let length = stroke_length(&path);
            ensure!(length > 0.0, "粉笔路径长度为零");
            Ok(Stroke {
                path,
                length,
                transform,
            })
        })
        .collect()
}

fn draw_strokes(board: &mut sk::Pixmap, strokes: &[Stroke], mut visible_length: f32) {
    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(242, 226, 160, 255);
    let mut style = sk::Stroke {
        width: 4.0,
        line_cap: sk::LineCap::Round,
        line_join: sk::LineJoin::Round,
        ..Default::default()
    };
    for stroke in strokes {
        if visible_length <= 0.0 {
            break;
        }
        style.dash = if visible_length < stroke.length {
            // dash 偏移递减，dash 后的空段覆盖整条余下的路径。
            let dash = stroke.length + 1.0;
            sk::StrokeDash::new(vec![dash, dash], dash - visible_length)
        } else {
            None
        };
        board.stroke_path(&stroke.path, &paint, &style, stroke.transform, None);
        visible_length -= stroke.length;
    }
}

struct IconLayer {
    strokes: Vec<Stroke>,
    stroke_length: f32,
    labels: sk::Pixmap,
}

impl IconLayer {
    fn new(key: &str, label: &str, x: f32, step: f32, risk: bool) -> Result<Self> {
        let drawing = icon_drawing(key)?;
        let (x, size, y) = if drawing.endpoints.is_some() {
            (x.clamp(130.0, 590.0), 260.0, 106.0)
        } else {
            (x, 166.0, 151.0)
        };
        let scale = size / 100.0;
        let left = x - size / 2.0;
        let transform = sk::Transform::from_scale(scale, scale).post_translate(left, y);
        let strokes = make_strokes(&drawing.paths, transform)?;
        let stroke_length = strokes.iter().map(|stroke| stroke.length).sum();
        let mut labels = text_svg(
            label,
            x,
            372,
            28.0_f32.min((step - 24.0) / text_width_units(label)),
            if risk { "#F87171" } else { CHALK },
            0.0,
        );
        if let Some(endpoints) = drawing.endpoints {
            for (index, endpoint) in endpoints.into_iter().enumerate() {
                let value = format!("{}万", endpoint.value);
                let size = 26.0_f32.min(106.0 / text_width_units(&value));
                let width = size * text_width_units(&value) + 16.0;
                let point_x = left + endpoint.x as f32 * scale;
                let offset_x = if index == 0 { 18.0 + width / 2.0 } else { 0.0 };
                let x = (point_x + offset_x).clamp(width / 2.0, WIDTH as f32 - width / 2.0);
                let baseline = (y + endpoint.y as f32 * scale).round() as i32 - 22;
                if index == 1 {
                    write!(labels, r##"<rect x="{}" y="{}" width="{width}" height="{}" rx="6" fill="#16302A" fill-opacity="0.86"/>"##,
                        x - width / 2.0, baseline as f32 - size, size + 6.0).unwrap();
                }
                labels.push_str(&text_svg(&value, x, baseline, size, CHALK, 0.0));
            }
        }
        Ok(Self { strokes, stroke_length, labels: render_svg(WIDTH, BOARD_HEIGHT, &labels)? })
    }

    fn draw(&self, board: &mut sk::Pixmap, age: f32) {
        let drawn = (age / DRAW_SECONDS).clamp(0.0, 1.0);
        draw_strokes(board, &self.strokes, self.stroke_length * drawn);
        let opacity = ((age - DRAW_SECONDS) / LABEL_FADE_SECONDS).clamp(0.0, 1.0);
        if opacity > 0.0 {
            draw_layer(board, &self.labels, 0, 0, opacity, sk::Transform::identity());
        }
    }
}

fn chapter_layer(index: usize, count: usize) -> Result<sk::Pixmap> {
    let step = 32.0_f32.min(600.0 / count as f32);
    let mut body = String::new();
    for chapter in 0..count {
        let x = 360.0 + (chapter as f32 - (count - 1) as f32 / 2.0) * step;
        let active = chapter == index;
        let width = step * if active { 0.7 } else { 0.26 };
        let fill = if active { "#FFC928" } else { "#7890AD" };
        write!(body, r#"<rect x="{}" y="6" width="{width}" height="8" rx="4" fill="{fill}"/>"#, x - width / 2.0).unwrap();
    }
    render_svg(WIDTH, 20, &body)
}

const PHOTO_WIDTH: u32 = 592;
const PHOTO_HEIGHT: u32 = 416;
const PHOTO_X: i32 = (WIDTH - PHOTO_WIDTH) as i32 / 2;
const PHOTO_Y: i32 = 77;
const PHOTO_MAX_ZOOM: f32 = 1.07;

fn load_photo(path: &str) -> Result<sk::Pixmap> {
    let mut decoder = image::ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut photo = image::DynamicImage::from_decoder(decoder)?;
    photo.apply_orientation(orientation);
    // 给推近动画留出空间，避免相框把已通过审核的车头或车尾裁掉。
    let photo = photo.resize(
        (PHOTO_WIDTH as f32 / PHOTO_MAX_ZOOM) as u32,
        (PHOTO_HEIGHT as f32 / PHOTO_MAX_ZOOM) as u32,
        image::imageops::FilterType::Triangle,
    );
    let (width, height) = (photo.width(), photo.height());
    let mut rgba = photo.into_rgba8().into_raw();
    let mean_luma = rgba.chunks_exact(4)
        .map(|pixel| 0.2126 * f64::from(pixel[0]) + 0.7152 * f64::from(pixel[1]) + 0.0722 * f64::from(pixel[2]))
        .sum::<f64>() / f64::from(width * height);
    let gamma = if mean_luma < 92.0 { (mean_luma / 118.0).clamp(0.68, 0.92) } else { 1.0 };
    let gamma_lut: [u8; 256] = std::array::from_fn(|value| {
        ((value as f64 / 255.0).powf(gamma) * 255.0).round() as u8
    });
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u16::from(gamma_lut[usize::from(*channel)]) * alpha + 127) / 255) as u8;
        }
    }
    let size = sk::IntSize::from_wh(width, height).context("相片尺寸无效")?;
    sk::Pixmap::from_vec(rgba, size).context("构建相片像素缓存失败")
}

struct PhotoCard {
    photos: Vec<sk::Pixmap>,
    photo_labels: Vec<sk::Pixmap>,
    viewport: sk::Pixmap,
    badge: sk::Pixmap,
}

impl PhotoCard {
    fn new(scene: &ExplainerScene) -> Result<Option<Self>> {
        let photos: Vec<_> = scene
            .photo_paths
            .iter()
            .filter_map(|path| load_photo(path).ok())
            .collect();
        if photos.is_empty() {
            return Ok(None);
        }
        let quote = scene.price_badge.as_deref().map(str::trim).filter(|text| !text.is_empty());
        let text = quote.unwrap_or("待询价");
        let (fill, ink) = if quote.is_some() { ("#F7B538", "#241806") } else { ("#22354A", "#F5F8FF") };
        let size = 32.0_f32.min(236.0 / text_width_units(text));
        let width = (size * text_width_units(text) + 32.0).ceil() as u32;
        let mut body = format!(r#"<rect width="{width}" height="48" rx="15" fill="{fill}"/>"#);
        body.push_str(&text_svg(text, width as f32 / 2.0, 35, size, ink, 0.0));
        let badge = render_svg(width, 48, &body)?;
        let viewport = sk::Pixmap::new(PHOTO_WIDTH, PHOTO_HEIGHT).context("分配相片绘制区域失败")?;
        let labels: &[_] = if photos.len() == 1 { &["群内实拍"] } else { &["实拍 1/2", "实拍 2/2"] };
        let photo_labels = labels.iter().map(|label| {
            let mut body = String::from(r##"<rect width="112" height="34" rx="10" fill="#0A1730" fill-opacity="0.72"/>"##);
            body.push_str(&text_svg(label, 56.0, 24, 20.0, "#F5F8FF", 0.0));
            render_svg(112, 34, &body)
        }).collect::<Result<Vec<_>>>()?;
        Ok(Some(Self { photos, photo_labels, viewport, badge }))
    }

    fn draw(&mut self, target: &mut sk::Pixmap, _age: f32, progress: f32, opacity: f32) {
        let shot = progress * self.photos.len() as f32;
        let index = (shot as usize).min(self.photos.len() - 1);
        let t = shot - index as f32;
        let zoom = 1.0 + (PHOTO_MAX_ZOOM - 1.0) * t * t * (3.0 - 2.0 * t);
        let photo = &self.photos[index];
        let transform = sk::Transform::from_scale(zoom, zoom).post_translate(
            (PHOTO_WIDTH as f32 - photo.width() as f32 * zoom) / 2.0,
            (PHOTO_HEIGHT as f32 - photo.height() as f32 * zoom) / 2.0,
        );
        self.viewport.fill(sk::Color::from_rgba8(17, 32, 54, 255));
        draw_layer(&mut self.viewport, photo, 0, 0, 1.0, transform);
        let label = &self.photo_labels[index];
        let identity = sk::Transform::identity();
        draw_layer(&mut self.viewport, label, 12, (PHOTO_HEIGHT - label.height() - 12) as i32, 1.0, identity);
        draw_layer(target, &self.viewport, PHOTO_X, BOARD_Y + PHOTO_Y, opacity, identity);

        draw_layer(target, &self.badge, PHOTO_X + PHOTO_WIDTH as i32 - 12 - self.badge.width() as i32,
            BOARD_Y + PHOTO_Y + 12, opacity, identity);
    }
}

fn scene_heading(scene: &ExplainerScene, has_photo: bool) -> Result<sk::Pixmap> {
    let stat = scene.big_stat.as_deref().map(str::trim)
        .filter(|text| !has_photo && !text.is_empty());
    let (x, y, max_width) = if has_photo {
        (360.0, 42, 632.0)
    } else if stat.is_some() {
        (211.0, 75, 348.0)
    } else {
        (360.0, 75, 632.0)
    };
    let size = 40.0_f32.min(max_width / text_width_units(&scene.heading));
    let mut body = text_svg(&scene.heading, x, y, size, "#FFFFFF", 0.0);
    if let Some(stat) = stat {
        let size = 48.0_f32.min(224.0 / text_width_units(stat));
        let width = size * text_width_units(stat) + 36.0;
        write!(body, r##"<rect x="{}" y="22" width="{width}" height="70" rx="29" fill="#273F26" stroke="#E8F96D" stroke-width="2" stroke-opacity="0.75"/>"##, 522.0 - width / 2.0).unwrap();
        body.push_str(&text_svg(stat, 522.0, (58.0 + size * 0.36) as i32, size, "#E8F96D", 0.0));
    }
    if has_photo {
        write!(body, r##"<rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="#FFF9E5"/>
            <rect x="347" y="68" width="26" height="10" rx="3" fill="#D1A664" transform="rotate(-8 360 73)"/>"##,
            PHOTO_X - 5, PHOTO_Y - 5, PHOTO_WIDTH + 10, PHOTO_HEIGHT + 10).unwrap();
    }
    render_svg(WIDTH, BOARD_HEIGHT, &body)
}

fn highlight_layers(scene: &ExplainerScene) -> Result<Vec<(sk::Pixmap, i32, i32)>> {
    const GAP: u32 = 22;
    let color = if scene.risk { "#F87171" } else { CHALK };
    let mut chips = Vec::new();
    for text in &scene.highlights {
        let text = text.trim();
        let text_width = (26.0 * text_width_units(text)).ceil() as u32;
        let mut body = format!(r#"<path d="M4 20l5 5 10-12" fill="none" stroke="{color}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>"#);
        body.push_str(&text_svg(text, 25.0 + text_width as f32 / 2.0, 28, 26.0, color, 0.0));
        chips.push(render_svg(text_width + 30, 35, &body)?);
    }
    let row_width = |row: &[sk::Pixmap]| -> u32 {
        row.iter().map(sk::Pixmap::width).sum::<u32>() + GAP * row.len().saturating_sub(1) as u32
    };
    let first_row_len = if row_width(&chips) > WIDTH - 64 { 2 } else { chips.len() };
    let second_row = chips.split_off(first_row_len);
    let first_y = if scene.photo_paths.is_empty() { 440 } else { 514 };
    let mut layers = Vec::new();
    for (row, y) in [(chips, first_y), (second_row, first_y + 37)] {
        let mut x = ((WIDTH - row_width(&row)) / 2) as i32;
        for chip in row {
            let next_x = x + (chip.width() + GAP) as i32;
            layers.push((chip, x, BOARD_Y + y));
            x = next_x;
        }
    }
    Ok(layers)
}

struct SceneLayers {
    heading: sk::Pixmap,
    icons: Vec<IconLayer>,
    finished: sk::Pixmap,
    photo_card: Option<PhotoCard>,
    highlights: Vec<(sk::Pixmap, i32, i32)>,
    chapter: sk::Pixmap,
    subtitles: Vec<sk::Pixmap>,
}

impl SceneLayers {
    fn new(scene: &ExplainerScene, timing: &SceneTiming, index: usize, count: usize) -> Result<Self> {
        let photo_card = PhotoCard::new(scene)?;
        let heading = scene_heading(scene, photo_card.is_some())?;
        let icons = if photo_card.is_some() {
            Vec::new()
        } else if scene.icons.is_empty() {
            vec![IconLayer::new("car", "", 360.0, WIDTH as f32, scene.risk)?]
        } else {
            let step = WIDTH as f32 / scene.icons.len() as f32;
            scene.icons.iter().zip(&scene.labels).enumerate()
                .map(|(i, (icon, label))| {
                    let x = if scene.icons.len() == 2 {
                        WIDTH as f32 * (i + 1) as f32 / 3.0
                    } else {
                        step * (i as f32 + 0.5)
                    };
                    IconLayer::new(icon, label, x, step, scene.risk)
                })
                .collect::<Result<Vec<_>>>()?
        };
        let mut finished = heading.clone();
        for icon in &icons {
            icon.draw(&mut finished, f32::INFINITY);
        }
        let subtitles = timing.subtitles.iter()
            .map(|subtitle| subtitle_layer(&subtitle.page))
            .collect::<Result<_>>()?;
        Ok(Self {
            heading,
            icons,
            finished,
            photo_card,
            highlights: highlight_layers(scene)?,
            chapter: chapter_layer(index, count)?,
            subtitles,
        })
    }

    fn draw(&mut self, target: &mut sk::Pixmap, age: f32, progress: f32, opacity: f32) {
        let identity = sk::Transform::identity();
        if let Some(photo_card) = &mut self.photo_card {
            draw_layer(target, &self.heading, 0, BOARD_Y, opacity, identity);
            photo_card.draw(target, age, progress, opacity);
        } else if age >= self.icons.len() as f32 * DRAW_SECONDS + LABEL_FADE_SECONDS {
            draw_layer(target, &self.finished, 0, BOARD_Y, opacity, identity);
        } else {
            let mut board = self.heading.clone();
            for (index, icon) in self.icons.iter().enumerate() {
                let icon_age = age - index as f32 * DRAW_SECONDS;
                if icon_age <= 0.0 {
                    break;
                }
                icon.draw(&mut board, icon_age);
            }
            draw_layer(target, &board, 0, BOARD_Y, opacity, identity);
        }
        for (index, (highlight, x, y)) in self.highlights.iter().enumerate() {
            let fade = ((age - 1.0 - index as f32) / 0.32).clamp(0.0, 1.0);
            if fade > 0.0 {
                draw_layer(target, highlight, *x, *y, opacity * fade, identity);
            }
        }
    }
}

struct Layers {
    background: sk::Pixmap,
    steady: sk::Pixmap,
    titles: Vec<sk::Pixmap>,
    sticker: sk::Pixmap,
    outro: sk::Pixmap,
    scenes: Vec<SceneLayers>,
}

impl Layers {
    fn new(script: &ExplainerScript, audio: &Audio) -> Result<Self> {
        let background = background_layer()?;
        let titles = title_layers(script)?;
        let mut steady = background.clone();
        draw_layer(
            &mut steady,
            &titles[0],
            0,
            0,
            1.0,
            sk::Transform::identity(),
        );
        let outro = render_svg(
            WIDTH,
            BOARD_HEIGHT,
            &format!(
                "{}{}",
                text_svg("明天见", 360.0, 230, 66.0, CHALK, 0.0),
                text_svg("个人观点，仅供参考", 360.0, 293, 24.0, "#FFFFFF", 0.0)
            ),
        )?;
        let scenes = script
            .scenes
            .iter()
            .zip(&audio.scenes)
            .enumerate()
            .map(|(index, (scene, timing))| SceneLayers::new(scene, timing, index, script.scenes.len()))
            .collect::<Result<_>>()?;
        Ok(Self {
            background,
            steady,
            titles,
            sticker: sticker_layer(&script.brand)?,
            outro,
            scenes,
        })
    }

    fn draw_frame(&mut self, frame: &mut sk::Pixmap, index: usize, audio: &Audio) {
        let time = index as f32 / FPS as f32;
        let sample = index * SAMPLES_PER_FRAME;
        let identity = sk::Transform::identity();
        if time < TITLE_FADE_SECONDS {
            frame.data_mut().copy_from_slice(self.background.data());
            let opacity = time / TITLE_FADE_SECONDS;
            let scale = 0.9 + 0.1 * opacity;
            let blur = ((1.0 - opacity) * (self.titles.len() - 1) as f32).round() as usize;
            let transform = sk::Transform::from_scale(scale, scale)
                .post_translate(360.0 * (1.0 - scale), 220.0 * (1.0 - scale));
            draw_layer(frame, &self.titles[blur], 0, 0, opacity, transform);
        } else {
            frame.data_mut().copy_from_slice(self.steady.data());
        }
        if sample >= audio.outro_start {
            draw_layer(frame, &self.outro, 0, BOARD_Y, 1.0, identity);
        } else {
            let index = audio.scenes.partition_point(|scene| scene.start <= sample) - 1;
            let timing = &audio.scenes[index];
            let scene = &mut self.scenes[index];
            let age = (sample - timing.start) as f32 / SAMPLE_RATE as f32;
            let duration = timing.speech_end + GAP_SAMPLES - timing.start;
            let progress = (sample - timing.start) as f32 / duration as f32;
            let opacity =
                1.0 - sample.saturating_sub(timing.speech_end) as f32 / GAP_SAMPLES as f32;
            scene.draw(frame, age, progress, opacity);
            let subtitle_count = timing.subtitles.partition_point(|subtitle| subtitle.start <= sample);
            if subtitle_count > 0 && sample < timing.subtitles[subtitle_count - 1].end {
                draw_layer(frame, &scene.subtitles[subtitle_count - 1], 0, SUBTITLE_Y, 1.0, identity);
            }
            draw_layer(frame, &scene.chapter, 0, CHAPTER_Y, 1.0, identity);
        }
        let bob = 4.0 * (time * std::f32::consts::TAU / 2.4).sin();
        draw_layer(
            frame,
            &self.sticker,
            (WIDTH as i32 - self.sticker.width() as i32) / 2,
            1085,
            1.0,
            sk::Transform::from_translate(0.0, bob),
        );
    }
}

pub fn render_explainer_video(
    script: &ExplainerScript,
    out_path: &Path,
    progress: impl Fn(f32, &str),
) -> Result<PathBuf> {
    render_explainer_video_with_config(script, &VideoStudioConfig::default(), out_path, progress)
}

pub fn render_explainer_video_with_config(
    script: &ExplainerScript,
    _cfg: &VideoStudioConfig,
    out_path: &Path,
    progress: impl Fn(f32, &str),
) -> Result<PathBuf> {
    validate_script(script)?;
    for (i, scene) in script.scenes.iter().enumerate() {
        for key in &scene.icons {
            icon_drawing(key).with_context(|| format!("第 {} 幕图标无效", i + 1))?;
        }
    }
    let ffmpeg = locate_ffmpeg().context("未找到 ffmpeg.exe")?;
    let parent = out_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).context("创建视频输出目录失败")?;
    let work = WorkDir::create(parent)?;
    progress(0.0, "正在合成中文日报旁白");
    let audio = make_audio(script, &ffmpeg, &work.0)?;
    #[cfg(test)]
    for (scene, timing) in script.scenes.iter().zip(&audio.scenes) {
        let start = timing.start.div_ceil(SAMPLES_PER_FRAME);
        let end = timing.speech_end.div_ceil(SAMPLES_PER_FRAME);
        let review = start + (end - start) / 3;
        let kind = if scene.photo_paths.is_empty() { "黑板时间" } else { "实拍时间" };
        println!("{kind} | {} | 开始 {:.2} | 旁白结束 {:.2} | 审查 {:.2}", scene.heading,
            start as f64 / FPS as f64, end as f64 / FPS as f64, review as f64 / FPS as f64);
        for item in &timing.subtitles {
            println!("字幕采样 | {}..{} | {}", item.start, item.end, item.page.lines.join(" / "));
        }
    }
    progress(
        0.15,
        &format!(
            "正在准备黑板图层，音轨 {:.2} 秒",
            audio.samples as f64 / SAMPLE_RATE as f64
        ),
    );
    let mut layers = Layers::new(script, &audio)?;
    let count = audio.samples / SAMPLES_PER_FRAME;
    let stage = work.0.join("explainer.mp4");
    let log_path = work.0.join("ffmpeg.log");
    let log = fs::File::create(&log_path)?;
    let mut frame = sk::Pixmap::new(WIDTH, HEIGHT).context("分配视频帧失败")?;
    let music = work.0.join("daily_bgm.flac");
    fs::write(&music, include_bytes!("daily_bgm.flac"))?;
    let fade_start = (audio.samples as f64 / SAMPLE_RATE as f64 - 0.5).max(0.0);
    let mix = format!("[1:a]loudnorm=I=-16:TP=-1.5:LRA=7,aresample=48000[v];[2:a]volume=-24dB,afade=t=in:d=0.18,afade=t=out:st={fade_start:.3}:d=0.5,aresample=48000[m];[v][m]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.94:level=0:latency=1[a]");
    let mut child = ffmpeg_command(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            "720x1280",
            "-r",
            "25",
            "-i",
            "-",
            "-i",
        ])
        .arg(work.0.join("audio.wav"))
        .args(["-stream_loop", "-1", "-i"]).arg(music)
        .args(["-filter_complex", &mix, "-map", "0:v", "-map", "[a]"])
        .args([
            "-vf",
            "scale=1080:1920:flags=lanczos",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-b:a",
            "160k",
            "-shortest",
            "-movflags",
            "+faststart",
        ])
        .arg(&stage)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .context("启动 FFmpeg 视频编码失败")?;
    let mut stdin = child.stdin.take().expect("已配置 FFmpeg stdin 管道");
    let write_result = (|| -> Result<()> {
        for index in 0..count {
            layers.draw_frame(&mut frame, index, &audio);
            stdin
                .write_all(frame.data())
                .with_context(|| format!("写入第 {} 帧失败", index + 1))?;
            if index % (10 * FPS) == 0 {
                progress(
                    0.2 + 0.77 * index as f32 / count as f32,
                    &format!("正在渲染黑板视频 {}/{} 帧", index + 1, count),
                );
            }
        }
        Ok(())
    })();
    drop(stdin);
    let status = child.wait().context("等待 FFmpeg 视频编码失败")?;
    if !status.success() {
        bail!(
            "FFmpeg 编码失败 ({status})：{}",
            fs::read_to_string(&log_path).unwrap_or_default().trim()
        );
    }
    write_result?;
    fs::rename(&stage, out_path)
        .with_context(|| format!("写入成品 {} 失败", out_path.display()))?;
    progress(1.0, "黑板解读视频已生成");
    Ok(out_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_explainer_script() -> ExplainerScript {
        fn scene(
            heading: &str,
            icons: [&str; 2],
            labels: [&str; 2],
            highlights: &[&str],
            sentences: [&str; 2],
        ) -> ExplainerScene {
            ExplainerScene {
                heading: heading.into(),
                icons: icons.map(str::to_owned).into(),
                labels: labels.map(str::to_owned).into(),
                risk: heading == "避坑提醒",
                sentences: sentences.map(str::to_owned).into(),
                photo_paths: Vec::new(),
                price_badge: None,
                highlights: highlights.iter().map(|text| (*text).to_owned()).collect(),
                big_stat: None,
                subtitle_terms: Vec::new(),
            }
        }
        fn car(photo: &str, heading: &str, price: &str, highlights: &[&str], sentences: [&str; 2]) -> ExplainerScene {
            let mut scene = scene(heading, ["car", "check"], ["精选车源", "验车要点"], highlights, sentences);
            scene.photo_paths.push(photo.into());
            scene.price_badge = Some(price.into());
            scene
        }
        let mut script = ExplainerScript {
            brand: "示例车友社群".into(),
            title_line1: "二手车捡漏日报".into(),
            title_line2: "精选车源 行情透视".into(),
            date_label: "2026.11.28".into(),
            scenes: vec![
                ExplainerScene {
                    heading: "今日捡漏速报".into(),
                    icons: vec!["people".into(), "chart_up".into()],
                    labels: vec!["新增车源".into(), "价格松动".into()],
                    risk: false,
                    photo_paths: Vec::new(),
                    price_badge: None,
                    highlights: vec!["三台直降".into(), "马上看实车".into()],
                    big_stat: Some("18台·降1.8万".into()),
                    subtitle_terms: Vec::new(),
                    sentences: vec!["示例车友今日精选三台车，马上看实拍！".into()],
                },
                car(
                    "52929538677_chatroom_4977.jpg",
                    "捡漏一号·奔驰GLE",
                    "36.8万",
                    &["21年四驱", "3.8万公里", "原版原漆"],
                    ["报价36.8万，来看这台奔驰GLE。", "21年四驱，表显3.8万公里，原版原漆。"],
                ),
                car(
                    "52929538677_chatroom_3482.jpg",
                    "捡漏二号·大众途昂",
                    "16.8万",
                    &["20年四驱", "七座大空间", "冷车试驾"],
                    ["大众途昂报价16.8万，20年四驱。", "七座空间够用，建议约个冷车试驾。"],
                ),
                car(
                    "52929538677_chatroom_340369.jpg",
                    "捡漏三号·凯迪拉克XT5",
                    "15.6万",
                    &["22年轻混", "四万公里", "一手车源"],
                    ["凯迪拉克XT5报价15.6万，22年轻混。", "一手车源，表显四万公里。"],
                ),
                scene(
                    "价格走势透视",
                    ["price_tag", "trend:18,17.5,16.8,16.2"],
                    ["报价松动", "四次挂牌报价"],
                    &["累计降一万八", "成交价仍可谈"],
                    ["这批样本四次挂牌，从十八万降到十六万二。", "累计降了一万八，实车看妥还能再谈。"],
                ),
                scene(
                    "避坑提醒",
                    ["warning", "magnifier"],
                    ["警惕异常低价", "核验原始记录"],
                    &["查原始维保记录", "拒绝催款定金"],
                    ["查原始维保记录，核对车架号和保养里程。", "遇到催付定金，先做第三方检测再谈合同。"],
                ),
                ExplainerScene {
                    heading: "明日关注".into(),
                    icons: vec!["calendar".into(), "arrow_right".into()],
                    labels: vec!["明日跟踪".into(), "观察成交".into()],
                    risk: false,
                    photo_paths: Vec::new(),
                    price_badge: None,
                    highlights: vec!["跟踪实车成交".into(), "每日群内更新".into()],
                    big_stat: None,
                    subtitle_terms: Vec::new(),
                    sentences: vec!["明天继续跟踪这三台实车成交价，关注示例车友群里每日更新。".into()],
                },
            ],
        };
        script.scenes[4].big_stat = Some("降1.8万".into());
        script.scenes[5].risk = true;
        script
    }

    #[test]
    fn test_explainer_magpie_script() {
        let script = sample_explainer_script();
        let json = serde_json::to_string(&script).unwrap();
        assert!(!json.contains("黑心虎"), "不应残留旧品牌错字");
        let parsed = script_from_magpie_json(&format!("```json\n{json}\n```\n")).unwrap();
        assert_eq!(parsed.scenes[4].icons[1], "trend:18,17.5,16.8,16.2");
        assert_eq!(parsed.scenes[0].big_stat.as_deref(), Some("18台·降1.8万"));
        for (scene, (heading, price, photo)) in parsed.scenes[1..4].iter().zip([
            ("捡漏一号·奔驰GLE", "36.8万", "52929538677_chatroom_4977.jpg"),
            ("捡漏二号·大众途昂", "16.8万", "52929538677_chatroom_3482.jpg"),
            ("捡漏三号·凯迪拉克XT5", "15.6万", "52929538677_chatroom_340369.jpg"),
        ]) {
            assert_eq!(scene.heading, heading);
            assert_eq!(scene.price_badge.as_deref(), Some(price));
            assert_eq!(scene.photo_paths, [photo]);
            assert_eq!(scene.highlights.len(), 3);
        }

        let mut legacy: serde_json::Value = serde_json::from_str(&json).unwrap();
        let scenes = legacy["scenes"].as_array_mut().unwrap();
        scenes.truncate(5);
        for scene in scenes.iter_mut() {
            let fields = scene.as_object_mut().unwrap();
            for name in ["photo_paths", "price_badge", "highlights", "big_stat"] {
                fields.remove(name);
            }
            fields.insert("heading".into(), "旧版标题".into());
        }
        let legacy = script_from_magpie_json(&legacy.to_string()).unwrap();
        assert!(legacy.scenes.iter().all(|scene| scene.photo_paths.is_empty()
            && scene.price_badge.is_none() && scene.highlights.is_empty() && scene.big_stat.is_none()));
        assert!(script_from_magpie_json(&json.replace("price_tag", "unknown")).is_err());
        assert!(
            script_from_magpie_json(&json.replace("trend:18,17.5,16.8,16.2", "trend:NaN,1"))
                .is_err()
        );
        let prompt = build_magpie_prompt("今天的原始日报");
        assert!(prompt.contains("今天的原始日报"));
        assert!(ICONS.iter().all(|(key, _)| prompt.contains(key)));
    }

    #[test]
    fn test_explainer_dossier_opens_on_first_featured_car() {
        use crate::group_intel::{DetectedListing, GroupIntelDossier};
        let mut dossier = GroupIntelDossier { total_listings: 18, scope_label: "今日".into(), ..Default::default() };
        let intro = build_script_from_dossier(&dossier, "示例车友二手车捡漏群", None);
        assert_eq!(intro.scenes.len(), 1);
        assert_eq!(intro.scenes[0].heading, "群内挂牌行情");

        dossier.featured_listings.push(DetectedListing::default());
        dossier.featured_listings.extend((0..5).map(|_| DetectedListing {
            summary_line: "奔驰GLE".into(),
            photo_paths: vec!["fixture.jpg".into()],
            ..Default::default()
        }));
        for group in ["示例车友二手车捡漏群", "周末车友群"] {
            let script = build_script_from_dossier(&dossier, group, None);
            assert_eq!(script.title_line2, "今天 · 4台实拍");
            assert_eq!(script.scenes[0].photo_paths, ["fixture.jpg"]);
            assert_eq!(script.scenes.iter().filter(|scene| !scene.photo_paths.is_empty()).count(), 4);
        }
    }

    #[test]
    fn test_explainer_m5_mileage_is_never_a_quote() {
        use crate::group_intel::DetectedListing;
        use crate::video_studio::StoryboardCarScene;
        let mut listing = DetectedListing {
            brand_or_tag: "问界".into(),
            vehicle_text: Some("22年问界M5 7万公里过户一次 查博士双S  8.4".into()),
            ..Default::default()
        };
        let story = StoryboardCarScene {
            model_title: "22年 问界M5 7万".into(), price_tag: "7万".into(),
            spoken: "22年问界M5，7万公里，过户一次。".into(), ..Default::default()
        };
        let car = listing_scene(&listing, "三", Some(&story));
        assert!(car.heading.ends_with("问界M5"));
        assert!(car.sentences.join("").contains("里程7万公里"));
        assert!(car.price_badge.is_none());
        listing.vehicle_text = Some("22年问界M5 7万公里，车主报价8.4万".into());
        let car = listing_scene(&listing, "三", Some(&story));
        assert_eq!(car.price_badge.as_deref(), Some("8.4万"));
    }

    #[test]
    fn test_explainer_storyboard_fields_and_price_fallback() {
        use crate::group_intel::{DetectedListing, GroupIntelDossier};
        use crate::video_studio::{StoryboardCarScene, VideoStoryboardPlan};
        let dossier = GroupIntelDossier {
            total_listings: 1,
            featured_listings: vec![DetectedListing {
                brand_or_tag: "奥迪".into(),
                vehicle_text: Some("21款奥迪A4L，表显4.6万 km，批发价：8.6W 可过户".into()),
                photo_paths: vec!["fixture.jpg".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut plan = VideoStoryboardPlan {
            intro_spoken: "示例车友实拍，表显4.6万KM！".into(),
            scenes: vec![StoryboardCarScene {
                model_title: "21款 奥迪A4L 豪华动感".into(),
                price_tag: "8.6万".into(),
                spec_tags: vec!["报价8.6万".into(), "表显4.6万km".into(), "豪华动感".into()],
                spoken: "表显4.6万km，群里标价8.6万。".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let script = build_script_from_dossier(&dossier, "示例车友", Some(&plan));
        let car = &script.scenes[0];
        assert!(car.heading.starts_with("精选一号 · 21款 奥迪A4L"));
        assert_eq!(car.price_badge.as_deref(), Some("批发8.6万"));
        assert_eq!(car.highlights, ["表显4.6万公里", "豪华动感", "21款"]);
        assert_eq!(car.sentences, ["表显4.6万公里，群里标价8.6万。"]);

        plan.scenes[0].model_title = "奥迪".into();
        plan.scenes[0].price_tag.clear();
        let script = build_script_from_dossier(&dossier, "示例车友", Some(&plan));
        assert_eq!(script.scenes[0].heading, "精选一号 · 奥迪A4L");
        assert_eq!(script.scenes[0].price_badge.as_deref(), Some("批发8.6万"));
        assert_eq!(listing_price("原车4.6万km，11.1w可谈"), Some("11.1万".into()));
        assert_eq!(listing_price("表显4.6万 公里"), None);
        assert_eq!(listing_price("坦克300 一手车，5万7千公里，原版原漆，车主10万"), Some("10万".into()));
        assert_eq!(listing_price("5万7千公里，原版原漆"), None);
        assert_eq!(listing_price("跑6万多公里，理赔金额3万，客户预期15万附近，打钱价多少"), None);
        assert_eq!(listing_price("仅需11.1，当天可过户"), Some("11.1万".into()));
        assert_eq!(listing_price("2011奔驰E200 13万实表 年检保险全年"), None);
        assert_eq!(listing_price("24年奥迪A4L，2.7万公里，现在11.1"), Some("11.1万".into()));
        assert_eq!(listing_price("21年奥迪A4L时尚，9.3"), Some("9.3万".into()));
        assert_eq!(listing_price("大众揽巡 6万公里 车主15.2交车"), Some("15.2万".into()));
        assert_eq!(listing_price("比亚迪宋Plus，原版原漆。车主要85000"), Some("8.5万".into()));
        assert_eq!(listing_price("价格85500元"), Some("8.55万".into()));
        assert_eq!(listing_price("85500元交车"), Some("8.55万".into()));
        assert_eq!(listing_price("理赔金额￥85000，车主预期价格15万"), None);
        assert_eq!(listing_price("迈腾大迈包，138交车"), None);
        assert_eq!(listing_price("一手车 公里数9万多 要10万多"), None);
        assert_eq!(listing_price("奔驰S级138万交车"), Some("138万".into()));
        assert_eq!(listing_price("8000公里，原车漆，批发14,9"), Some("批发14.9万".into()));
        assert_eq!(listing_price("报价14,30天质保"), None);
        assert_eq!(listing_price("本田飞度，首付2万，月供1500"), None);
        assert_eq!(listing_price("指导价格18.8万，卖家未报价"), None);
        assert_eq!(listing_price("报价8到10万"), None);
        assert_eq!(listing_price("车主要85,000元"), Some("8.5万".into()));
        assert_eq!(listing_price("原先报价12万，现在11.1万"), Some("11.1万".into()));
        assert_eq!(listing_price("原厂选装包价值2万，整车询价"), None);
        let recap = script.scenes.last().unwrap();
        assert_eq!(recap.big_stat.as_deref(), Some("1台车源"));
        assert!(recap.highlights.contains(&"明确报价1台".to_owned()));
        assert!(recap.sentences[1].ends_with("5到10万最多。"));
        plan.scenes[0].price_tag = "4.6万".into();
        let script = build_script_from_dossier(&dossier, "示例车友", Some(&plan));
        assert_eq!(script.scenes[0].price_badge.as_deref(), Some("批发8.6万"));
    }

    #[test]
    fn test_explainer_subtitle_balance_and_highlight() {
        let tokens = ["我们", "明天", "继续", "看", "车源", "，", "再来", "跟踪", "成交价", "、"];
        let pages = subtitle_pages(&tokens.map(str::to_owned)).unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].lines, ["我们明天继续看车源"]);
        assert_eq!(pages[1].lines, ["再来跟踪成交价"]);
        let tokens = ["想", "入手", "的", "，", "左边", "三幅", "油漆"];
        let pages = subtitle_pages(&tokens.map(str::to_owned)).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].lines, ["想入手的", "左边三幅油漆"]);

        let text = "留意明日报价和这些热门实车的成交价";
        let tokens = ["留意", "明日", "报价", "和", "这些", "热门", "实车", "的", "成交价"].map(str::to_owned);
        let pages = subtitle_pages(&tokens).unwrap();
        let lines = &pages[0].lines;
        assert_eq!(lines.concat(), text);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines, &["留意明日报价和", "这些热门实车的成交价"]);

        let tokens = ["来看", "这台", "车", "报价", "36.8", "万", "表显", "四万", "公里"];
        let pages = subtitle_pages(&tokens.map(str::to_owned)).unwrap();
        assert_eq!(pages.len(), 1);
        let layer = subtitle_layer(&pages[0]).unwrap();
        assert!(layer.pixels().iter().any(|pixel| (pixel.red(), pixel.green(), pixel.blue()) == (255, 210, 63)));
        assert!(layer.pixels().iter().any(|pixel| (pixel.red(), pixel.green(), pixel.blue()) == (255, 255, 255)));
        let matches: Vec<_> = pages[0].lines.iter().flat_map(|line| subtitle_emphasis().find_iter(line))
            .map(|span| span.as_str()).collect();
        assert_eq!(matches, ["36.8万", "四万公里"]);
    }

    #[test]
    fn test_explainer_subtitle_keeps_vehicle_names() {
        let work = WorkDir::create(&std::env::temp_dir()).unwrap();
        let sentences = ["24年上户大众揽巡380四驱巡游版".into(), "这台原漆的比亚迪宋 Plus可以看实拍".into(),
            "23年7月上牌途观330TSI R-Line越享版".into(), "24款揽境四驱6座批发14.9万".into()];
        let touron = ["大众揽巡".into()];
        let song = ["比亚迪宋Plus".into()];
        let tiguan = ["途观330TSI".into()];
        let talagon = ["揽境".into()];
        let pages = prepare_subtitles(&sentences, &[&touron, &song, &tiguan, &talagon], &work.0).unwrap();
        assert!(pages[2].iter().flat_map(|page| &page.lines).any(|line| line.contains("R-Line")));
        assert!(pages[3].iter().flat_map(|page| &page.lines).any(|line| line.contains("四驱6座")));
        for (pages, name) in pages.iter().zip(["大众揽巡", "比亚迪宋 Plus", "途观330TSI"]) {
            assert!(pages.iter().flat_map(|page| &page.lines).any(|line| line.contains(name)));
        }
    }

    #[test]
    fn test_explainer_chalk_paths() {
        let identity = sk::Transform::identity();
        for key in ICONS
            .iter()
            .map(|(key, _)| *key)
            .chain(["trend:4,4", "trend:-1e308,1e308"])
        {
            let paths = icon_drawing(key).unwrap();
            let strokes = make_strokes(&paths.paths, identity).unwrap();
            assert!(!strokes.is_empty(), "{key}");
        }
        let strokes = make_strokes(&["M10 50H90".to_owned()], identity).unwrap();
        let mut pixmap = sk::Pixmap::new(100, 100).unwrap();
        draw_strokes(&mut pixmap, &strokes, 40.0);
        assert_eq!(pixmap.pixel(15, 50).unwrap().alpha(), 255);
        assert_eq!(pixmap.pixel(75, 50).unwrap().alpha(), 0);
    }

    #[test]
    fn test_explainer_photo_card_switch_and_fallback() {
        let work = WorkDir::create(&std::env::temp_dir()).unwrap();
        let first = work.0.join("first.png");
        let second = work.0.join("second.png");
        for (path, color) in [(&first, [210, 32, 9, 255]), (&second, [17, 40, 230, 255])] {
            image::RgbaImage::from_pixel(32, 32, image::Rgba(color)).save(path).unwrap();
        }
        let mut scene = sample_explainer_script().scenes.remove(1);
        scene.photo_paths = vec![first.to_str().unwrap().into(), second.to_str().unwrap().into()];
        let mut card = PhotoCard::new(&scene).unwrap().unwrap();
        let mut target = sk::Pixmap::new(WIDTH, HEIGHT).unwrap();
        let label_px = (PHOTO_X as u32 + 20, (BOARD_Y + PHOTO_Y) as u32 + PHOTO_HEIGHT - 30);
        assert_eq!(card.photo_labels.len(), 2);
        assert_ne!(card.photo_labels[0], card.photo_labels[1]);
        card.draw(&mut target, 2.0, 0.49, 1.0);
        assert_eq!(target.pixel(360, 600).unwrap().red(), card.photos[0].pixel(0, 0).unwrap().red());
        assert!(target.pixel(360, 600).unwrap().red() > 210);
        assert!(target.pixel(label_px.0, label_px.1).unwrap().red() < 100);
        card.draw(&mut target, 2.0, 0.50, 1.0);
        assert_eq!(target.pixel(360, 600).unwrap().blue(), card.photos[1].pixel(0, 0).unwrap().blue());
        assert!(target.pixel(360, 600).unwrap().blue() > 230);
        assert!(target.pixel(label_px.0, label_px.1).unwrap().blue() < 130);
        fs::remove_file(first).unwrap();
        let single = PhotoCard::new(&scene).unwrap().unwrap();
        assert_eq!(single.photos.len(), 1);
        assert_eq!(single.photo_labels.len(), 1);
        assert_ne!(single.photo_labels[0], card.photo_labels[0]);
        fs::remove_file(second).unwrap();
        let timing = SceneTiming { start: 0, speech_end: SAMPLE_RATE, subtitles: Vec::new() };
        let fallback = SceneLayers::new(&scene, &timing, 0, 1).unwrap();
        assert!(fallback.photo_card.is_none());
        assert_eq!(fallback.icons.len(), 2);
    }

    #[test]
    #[ignore]
    fn test_explainer_sample_render() {
        let out = Path::new(r"target\explainer_sample.mp4");
        let media = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
            .join("HuiTrail").join("media-preview");
        let mut script = sample_explainer_script();
        for scene in &mut script.scenes {
            for photo in &mut scene.photo_paths {
                let path = media.join(&*photo);
                *photo = path.into_os_string().into_string().expect("样片素材路径须为 UTF-8");
                load_photo(photo).unwrap_or_else(|err| panic!("无法读取样片素材 {photo}: {err:#}"));
                println!("{} 实拍素材 {}", scene.heading, photo);
            }
        }
        let start = std::time::Instant::now();
        let result = render_explainer_video(&script, out, |progress, note| {
            println!(
                "[{:.1}s | {:.0}%] {note}",
                start.elapsed().as_secs_f64(),
                progress * 100.0
            );
        })
        .unwrap();
        assert_eq!(result, out);
        assert!(fs::metadata(&result).unwrap().len() > 0);
        println!(
            "渲染耗时 {:.2} 秒，成品 {}",
            start.elapsed().as_secs_f64(),
            result.display()
        );
    }
}
