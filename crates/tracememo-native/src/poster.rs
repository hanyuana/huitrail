use std::fs;
use std::path::Path;

use anyhow::{anyhow, Result};
use chrono::Local;
use eframe::egui::ColorImage;
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};
use tracememo_core::ChatMessage;

use crate::group_intel::{analyze_group_intel, GroupIntelDossier, SummaryTimeScope};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PosterPreset {
    CarAndDealSoul,
    SoulfulDaily,
    ProjectReview,
    MarketIntel,
    QuickThree,
    Custom,
    // 兼容旧版序列化枚举名
    StandardDaily,
}

impl PosterPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::CarAndDealSoul => "车源/行情王牌情报官（精确盘点发车数与车商）",
            Self::SoulfulDaily | Self::StandardDaily => "群聊灵魂主编日报（点名引金句·拒绝套话）",
            Self::ProjectReview => "项目推进与拍板待办纪要",
            Self::MarketIntel => "羊毛好价与避坑线报清单",
            Self::QuickThree => "极简三点毒辣速览",
            Self::Custom => "自定义章节与主编人设",
        }
    }

    pub fn default_sections(self) -> &'static str {
        match self {
            Self::CarAndDealSoul => {
                "今日盘面硬核战报\n头号发车王与主力车商榜\n高关注度尖货车源点名\n群内求购互动与行情锐评"
            }
            Self::SoulfulDaily | Self::StandardDaily => {
                "今日最炸核心话题\n灵魂人物与名言金句\n关键共识与真干货\n主编毒舌总结"
            }
            Self::ProjectReview => "核心进展与交付物\n拍板决策与报价数字\n卡点风险点名\n明确责任人与下一步",
            Self::MarketIntel => "今日神价/硬货标的汇总\n头号线报王贡献榜\n行情风向与避坑提醒",
            Self::QuickThree => "今日盘面一句话定调\n最值得看的硬核信息\n谁最活跃/说了什么",
            Self::Custom => "核心盘面概览\n重点人物与发布明细\n高价值精选要点",
        }
    }

    pub fn default_instruction(self) -> &'static str {
        match self {
            Self::CarAndDealSoul => {
                "你是深耕二手车与行情圈十年的金牌情报主编！必须结合【硬核统计档案】精确报出：今天共发布了多少台车/标的信息、谁发得最多（发了几台、具体是什么年款车型配置报价）、其他主力车商各自发了什么代表车；挑出车况极品（如原版原漆/实表少/价格狠）的尖货重点点评，语气专业老练、有江湖气，严禁空洞套话！"
            }
            Self::SoulfulDaily | Self::StandardDaily => {
                "你是群里的灵魂观察员兼毒舌主编！严禁写『群友们积极讨论了』之类的公文废话。必须点真名（昵称）、还原真实对话交锋、引用神回复或核心数字，让人一眼看懂今天谁最活跃、聊透了什么事！"
            }
            Self::ProjectReview => "聚焦具体业务推进、金额数字、时间死线与具体责任人昵称，不漏关键承诺。",
            Self::MarketIntel => "精准提炼每条好价/资源的发布人、具体型号价格、入手门槛与群友实测避坑反馈。",
            Self::QuickThree => "字字珠玑、信息密度拉满，带具体人名、车型/事项与核心数字。",
            Self::Custom => "请结合硬核统计数据与原始对话，有血有肉地输出具体人名、标的型号与关键数字。",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PosterSummaryConfig {
    pub preset: PosterPreset,
    pub time_scope: SummaryTimeScope,
    pub sections_raw: String,
    pub custom_instruction: String,
    pub sample_msg_count: usize,
    pub show_speaker_rank: bool,
}

impl Default for PosterSummaryConfig {
    fn default() -> Self {
        let p = PosterPreset::CarAndDealSoul;
        Self {
            preset: p,
            time_scope: SummaryTimeScope::Today,
            sections_raw: p.default_sections().to_string(),
            custom_instruction: p.default_instruction().to_string(),
            sample_msg_count: 1500,
            show_speaker_rank: true,
        }
    }
}

impl PosterSummaryConfig {
    pub fn load(app_data_dir: &Path) -> Self {
        let mut cfg: Self = fs::read_to_string(app_data_dir.join("poster_summary_config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // 自动把旧版过于局促的 80 条上限升级到至少 1000 条
        if cfg.sample_msg_count <= 80 {
            cfg.sample_msg_count = 1500;
        }
        if cfg.preset == PosterPreset::StandardDaily {
            cfg.preset = PosterPreset::CarAndDealSoul;
            cfg.sections_raw = cfg.preset.default_sections().to_string();
            cfg.custom_instruction = cfg.preset.default_instruction().to_string();
        }
        cfg
    }

    pub fn save(&self, app_data_dir: &Path) {
        let _ = fs::create_dir_all(app_data_dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(app_data_dir.join("poster_summary_config.json"), json);
        }
    }

    pub fn apply_preset(&mut self, preset: PosterPreset) {
        self.preset = preset;
        if preset != PosterPreset::Custom {
            self.sections_raw = preset.default_sections().to_string();
            self.custom_instruction = preset.default_instruction().to_string();
        }
    }

    pub fn section_titles(&self) -> Vec<String> {
        let v: Vec<String> = self
            .sections_raw
            .lines()
            .map(|s| s.trim().trim_matches(['#', '[', ']', ' ']).to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if v.is_empty() {
            vec!["今日盘面硬核战报".to_string()]
        } else {
            v
        }
    }

    pub fn system_persona(&self) -> &'static str {
        "你是『会迹 HuiTrail』首席群聊情报分析官与毒辣主编。\
         你的写作信条：1. 绝对忠于【Rust 硬核统计档案】中的精确发车/发布台数、排行榜和人名，绝不瞎编数字；\
         2. 拒绝任何没有信息量的套话，每一条都必须有真名（群友昵称）、真车型/真事项、真年份价格或精彩原话；\
         3. 行文干脆利落、鲜活有灵魂，让人一眼看清今天群里到底发了多少台车/多少条干货、谁是头号主力、发了哪些具体好货！"
    }

    pub fn build_ai_prompt(
        &self,
        session_name: &str,
        dossier: &GroupIntelDossier,
        compressed_transcript: &str,
    ) -> String {
        let secs = self.section_titles();
        let format_guide = secs
            .iter()
            .map(|t| format!("### {t}\n- 具体有灵魂的干货要点（带人名、具体车型/标的、数字或原话细节，每条 35~95 字）"))
            .collect::<Vec<_>>()
            .join("\n\n");
        format!(
            "请为微信群《{session_name}》撰写一份有血有肉、数据精准的深度盘点总结！\n\
             【主编任务指令】：{}\n\n\
             {}\n\n\
             【输出格式要求（严格使用以下 ### 三级标题分段，不要写开场寒暄）】：\n{}\n\n\
             【去噪合并后的群聊真实对话记录】：\n{}",
            self.custom_instruction.trim(),
            dossier.format_for_llm(),
            format_guide,
            compressed_transcript
        )
    }
}

pub struct RenderedPoster {
    pub width: usize,
    pub height: usize,
    pub color_image: ColorImage,
    pub png_bytes: Vec<u8>,
}

pub struct ParsedSection {
    pub title: String,
    pub bullets: Vec<String>,
}

pub fn parse_structured_sections(
    summary_text: &str,
    fallback_titles: &[String],
    dossier: &GroupIntelDossier,
    messages: &[ChatMessage],
) -> Vec<ParsedSection> {
    let mut sections: Vec<ParsedSection> = Vec::new();
    let mut current_title = fallback_titles
        .first()
        .cloned()
        .unwrap_or_else(|| "今日盘面硬核战报".into());
    let mut current_items: Vec<String> = Vec::new();

    for raw in summary_text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let heading = line
            .strip_prefix("###")
            .or_else(|| line.strip_prefix("##"))
            .or_else(|| line.strip_prefix('#'))
            .map(str::trim)
            .or_else(|| {
                (line.starts_with('【') && line.ends_with('】'))
                    .then(|| line.trim_matches(['【', '】', ' ']))
            });
        if let Some(h) = heading {
            if !current_items.is_empty() {
                sections.push(ParsedSection {
                    title: current_title,
                    bullets: std::mem::take(&mut current_items),
                });
            }
            current_title = h.trim_matches(['*', ':', '：', ' ']).to_string();
        } else {
            let clean = line
                .trim_start_matches(['-', '*', '•', '·', ' '])
                .replace("**", "");
            if !clean.is_empty() {
                current_items.push(clean);
            }
        }
    }
    if !current_items.is_empty() {
        sections.push(ParsedSection {
            title: current_title,
            bullets: current_items,
        });
    }
    if sections.is_empty() {
        sections = build_default_dossier_sections(dossier, messages);
    }
    sections
}

fn build_default_dossier_sections(
    dossier: &GroupIntelDossier,
    messages: &[ChatMessage],
) -> Vec<ParsedSection> {
    let mut out = Vec::new();
    if dossier.total_listings > 0 {
        let noun = if dossier.is_vehicle_scene { "台车源" } else { "条标的" };
        let mut pub_lines = Vec::new();
        for p in dossier.top_publishers.iter().filter(|x| !x.listings.is_empty()).take(5) {
            let sample = p.listings.iter().take(2).cloned().collect::<Vec<_>>().join("；");
            pub_lines.push(format!(
                "{}（共发 {} {}）：{}",
                p.sender_name,
                p.listings.len(),
                noun,
                sample
            ));
        }
        out.push(ParsedSection {
            title: format!("自动盘点：共识别 {} {}", dossier.total_listings, noun),
            bullets: pub_lines,
        });
    }
    let mut digest = Vec::new();
    for m in messages.iter().rev().take(6).rev() {
        let txt = trunc(&m.parsed.searchable_text(), 60);
        if !txt.trim().is_empty() {
            digest.push(format!("{}: {}", m.sender_name, txt));
        }
    }
    if !digest.is_empty() {
        out.push(ParsedSection {
            title: "近期代表发言快览（点击左侧 AI 生成完整深度报告）".into(),
            bullets: digest,
        });
    }
    out
}

pub fn build_poster_svg(
    session_title: &str,
    dossier: &GroupIntelDossier,
    sections: &[ParsedSection],
    show_speaker_rank: bool,
) -> (u32, u32, String) {
    let width = 700u32;
    let date_str = Local::now().format("%Y-%m-%d %H:%M").to_string();
    let noun = if dossier.is_vehicle_scene { "台车源" } else { "条标的" };

    // 顶部 4 宫格硬核指标条
    let king_name = dossier
        .top_publishers
        .first()
        .map(|p| trunc(&p.sender_name, 7))
        .unwrap_or_else(|| "-".into());
    let king_sub = dossier
        .top_publishers
        .first()
        .map(|p| {
            if !p.listings.is_empty() {
                format!("发 {} {}", p.listings.len(), noun)
            } else {
                format!("发 {} 条", p.msg_count)
            }
        })
        .unwrap_or_default();

    let mut cursor_y = 304u32;
    let mut blocks_svg = String::new();

    if show_speaker_rank && !dossier.top_publishers.is_empty() {
        let top_n: Vec<_> = dossier.top_publishers.iter().take(4).collect();
        let rank_h = 64 + (top_n.len() as u32) * 42;
        let max_score = top_n
            .iter()
            .map(|p| if !p.listings.is_empty() { p.listings.len() * 10 + p.msg_count } else { p.msg_count })
            .max()
            .unwrap_or(1)
            .max(1);

        let mut bars = String::new();
        for (idx, p) in top_n.iter().enumerate() {
            let by = cursor_y + 56 + (idx as u32) * 42;
            let ty = by + 13;
            let score = if !p.listings.is_empty() { p.listings.len() * 10 + p.msg_count } else { p.msg_count };
            let bar_w = ((score as f32 / max_score as f32) * 290.0).round().max(18.0) as u32;
            let right_txt = if !p.listings.is_empty() {
                format!("{} {} · {} 图", p.listings.len(), noun, p.image_count)
            } else {
                format!("{} 条 · {} 图", p.msg_count, p.image_count)
            };
            bars.push_str(&format!(
                r##"<text x="52" y="{ty}" font-size="14" fill="#334155" font-weight="bold">{}</text>
                <rect x="196" y="{by}" width="290" height="15" rx="7.5" fill="#EEF2F6"/>
                <rect x="196" y="{by}" width="{bar_w}" height="15" rx="7.5" fill="url(#barGrad)"/>
                <text x="500" y="{ty}" font-size="13" fill="#059669" font-weight="bold">{}</text>"##,
                esc_xml(&trunc(&p.sender_name, 9)),
                esc_xml(&right_txt)
            ));
        }
        let rank_title = if dossier.total_listings > 0 { "主力发车 / 情报贡献榜" } else { "活跃发言排行" };
        blocks_svg.push_str(&format!(
            r##"<rect x="24" y="{cursor_y}" width="652" height="{rank_h}" rx="18" fill="#FFFFFF" stroke="#E2E8F0"/>
            <text x="52" y="{}" font-size="16.5" fill="#0F172A" font-weight="bold">{rank_title}</text>{bars}"##,
            cursor_y + 36
        ));
        cursor_y += rank_h + 16;
    }

    for sec in sections {
        let wrapped = wrap_lines(&sec.bullets, 33);
        let card_h = (wrapped.len().max(1) as u32) * 30 + 74;
        let mut rows_svg = String::new();
        for (i, line) in wrapped.iter().enumerate() {
            let ly = cursor_y + 68 + (i as u32) * 30;
            let dot = if line.starts_with("· ") {
                r##"<circle cx="58" cy="-5" r="3.8" fill="#07C160"/>"##
            } else {
                ""
            };
            let clean = esc_xml(line.trim_start_matches("· "));
            rows_svg.push_str(&format!(
                r##"<g transform="translate(0,{ly})">{dot}<text x="72" y="0" font-size="14.5" fill="#1E293B">{clean}</text></g>"##
            ));
        }
        blocks_svg.push_str(&format!(
            r##"<rect x="24" y="{cursor_y}" width="652" height="{card_h}" rx="18" fill="#FFFFFF" stroke="#E2E8F0"/>
            <rect x="46" y="{}" width="4" height="18" rx="2" fill="#07C160"/>
            <text x="58" y="{}" font-size="16.5" fill="#0F172A" font-weight="bold">{}</text>{rows_svg}"##,
            cursor_y + 22,
            cursor_y + 37,
            esc_xml(&sec.title)
        ));
        cursor_y += card_h + 16;
    }

    let total_h = cursor_y + 36;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{total_h}" viewBox="0 0 {width} {total_h}" font-family="Microsoft YaHei, SimHei, sans-serif">
  <defs>
    <linearGradient id="heroGrad" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#064E3B"/><stop offset="55%" stop-color="#047857"/><stop offset="100%" stop-color="#0F172A"/>
    </linearGradient>
    <linearGradient id="barGrad" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#10B981"/><stop offset="100%" stop-color="#3B82F6"/>
    </linearGradient>
  </defs>
  <rect width="{width}" height="{total_h}" fill="#F1F5F9"/>
  <rect x="24" y="24" width="652" height="172" rx="20" fill="url(#heroGrad)"/>
  <rect x="50" y="48" width="152" height="28" rx="14" fill="#FFFFFF" fill-opacity="0.16"/>
  <text x="66" y="67" font-size="13" fill="#ECFDF5" font-weight="bold">TraceMemo 灵魂情报官</text>
  <text x="50" y="116" font-size="25" fill="#FFFFFF" font-weight="bold">{}</text>
  <text x="50" y="150" font-size="13.5" fill="#A7F3D0">统计窗口：{} · 生成于 {date_str}</text>
  <rect x="24" y="210" width="154" height="78" rx="14" fill="#FFFFFF" stroke="#E2E8F0"/>
  <text x="42" y="236" font-size="12" fill="#64748B">有效发言消息</text>
  <text x="42" y="268" font-size="22" fill="#0F172A" font-weight="bold">{} 条</text>
  <rect x="190" y="210" width="154" height="78" rx="14" fill="#FFFFFF" stroke="#E2E8F0"/>
  <text x="208" y="236" font-size="12" fill="#64748B">识别发布{noun}</text>
  <text x="208" y="268" font-size="22" fill="#059669" font-weight="bold">{}</text>
  <rect x="356" y="210" width="154" height="78" rx="14" fill="#FFFFFF" stroke="#E2E8F0"/>
  <text x="374" y="236" font-size="12" fill="#64748B">群内实拍原图</text>
  <text x="374" y="268" font-size="22" fill="#0F172A" font-weight="bold">{} 张</text>
  <rect x="522" y="210" width="154" height="78" rx="14" fill="#FFFFFF" stroke="#E2E8F0"/>
  <text x="538" y="236" font-size="12" fill="#64748B">头号发布主力</text>
  <text x="538" y="261" font-size="15.5" fill="#1D4ED8" font-weight="bold">{}</text>
  <text x="538" y="279" font-size="11.5" fill="#64748B">{}</text>
  {blocks_svg}
  <text x="350" y="{}" text-anchor="middle" font-size="12" fill="#94A3B8">HuiTrail · 硬核数据预统计 + Magpie 深度总结</text>
</svg>"##,
        esc_xml(&trunc(session_title, 20)),
        esc_xml(&dossier.scope_label),
        dossier.total_messages,
        dossier.total_listings,
        dossier.total_images,
        esc_xml(&king_name),
        esc_xml(&king_sub),
        total_h - 14,
    );
    (width, total_h, svg)
}

pub fn shared_svg_fontdb() -> std::sync::Arc<usvg::fontdb::Database> {
    static FONT_DB: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    FONT_DB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            for font_path in [
                r"C:\Windows\Fonts\msyh.ttc",
                r"C:\Windows\Fonts\msyh.ttf",
                r"C:\Windows\Fonts\simhei.ttf",
            ] {
                if Path::new(font_path).is_file() {
                    let _ = db.load_font_file(font_path);
                    break;
                }
            }
            if Path::new(r"C:\Windows\Fonts\seguiemj.ttf").is_file() {
                let _ = db.load_font_file(r"C:\Windows\Fonts\seguiemj.ttf");
            }
            std::sync::Arc::new(db)
        })
        .clone()
}

pub fn render_poster_on_demand(
    session_title: &str,
    messages: &[ChatMessage],
    dossier: &GroupIntelDossier,
    summary_text: &str,
    cfg: &PosterSummaryConfig,
) -> Result<RenderedPoster> {
    let sections = parse_structured_sections(summary_text, &cfg.section_titles(), dossier, messages);
    let (w, h, svg) = build_poster_svg(session_title, dossier, &sections, cfg.show_speaker_rank);

    let mut opt = usvg::Options {
        font_family: "Microsoft YaHei".to_string(),
        fontdb: shared_svg_fontdb(),
        ..Default::default()
    };
    let _ = &mut opt;

    let tree = usvg::Tree::from_str(&svg, &opt).map_err(|e| anyhow!("解析 SVG 失败: {e}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow!("分配画布失败"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());

    let png_bytes = pixmap.encode_png().map_err(|e| anyhow!("编码 PNG 失败: {e}"))?;
    let color_image = ColorImage::from_rgba_premultiplied([w as usize, h as usize], pixmap.data());
    Ok(RenderedPoster {
        width: w as usize,
        height: h as usize,
        color_image,
        png_bytes,
    })
}

fn wrap_lines(items: &[String], max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    for item in items.iter().take(12) {
        let chars: Vec<char> = item.chars().collect();
        for (i, chunk) in chars.chunks(max_chars).enumerate() {
            let s: String = chunk.iter().collect();
            out.push(if i == 0 { format!("· {s}") } else { format!("  {s}") });
        }
    }
    out
}

fn trunc(s: &str, max: usize) -> String {
    let mut c = s.chars();
    let h: String = c.by_ref().take(max).collect();
    if c.next().is_some() {
        format!("{h}…")
    } else {
        h
    }
}

fn esc_xml(s: &str) -> String {
    crate::video_studio::clean_display_text(s)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// 保持未使用的引用警告为零
#[allow(dead_code)]
fn _keep_analyze_import() {
    let _ = analyze_group_intel;
}
