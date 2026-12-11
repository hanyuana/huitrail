use eframe::egui::{
    self, Align, CornerRadius, Frame, Layout, Margin, Rect, RichText, ScrollArea, Stroke,
    TextureHandle, Ui, Vec2,
};
use tracememo_core::{SessionSummary, WechatAccountCandidate};
use tracememo_magpie::{AskWechatResponse, MagpieStatus};
use tracememo_memory::{CognitiveMemoryStats, RamTelemetry, SemanticFact};

use crate::group_intel::{GroupIntelDossier, SummaryTimeScope};
use crate::icons::{draw_icon, Icon};
use crate::poster::{PosterPreset, PosterSummaryConfig};
use crate::theme::{card_frame, pill_tag, primary_btn, search_input_bar, subtle_btn, Palette};

pub enum StudioAction {
    None,
    SendAsk,
    JumpToSession(String),
    GenerateAiPosterSummary,
    SavePosterConfig,
    RenderPosterNow,
    ExportPosterPng,
    JumpToVideoStudio,
    ApplyRamBudget(u64),
    TrimRamCache,
    ClearWorkingMemory,
    TogglePinFact(i64),
    DeleteFact(i64),
    ConnectAccount {
        acc: WechatAccountCandidate,
        restart_wechat: bool,
        manual_key: Option<String>,
    },
    RescanAccounts(String),
}

pub fn render_ask_magpie_view(
    ui: &mut Ui,
    pal: &Palette,
    magpie: Option<&MagpieStatus>,
    selected_model: &mut String,
    question: &mut String,
    auto_extract: &mut bool,
    asking: bool,
    result: Option<&AskWechatResponse>,
) -> StudioAction {
    let mut act = StudioAction::None;

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.set_max_width(820.0);
            ui.add_space(10.0);

            card_frame(pal).show(ui, |ui| {
                ui.horizontal(|ui| {
                    draw_icon(ui, Icon::Sparkle, 20.0, pal.accent);
                    ui.label(RichText::new("问问会迹").size(19.0).color(pal.text_primary).strong());
                    let online = magpie.map(|m| m.running).unwrap_or(false);
                    pill_tag(
                        ui,
                        if online { "Magpie 已就绪" } else { "Magpie 按需自动唤醒" },
                        if online { pal.accent_soft } else { pal.ai_soft },
                        if online { pal.accent } else { pal.ai_indigo },
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(mp) = magpie {
                            egui::ComboBox::from_id_salt("magpie_model_combo")
                                .width(220.0)
                                .selected_text(if selected_model.is_empty() { "自动优选模型" } else { selected_model.as_str() })
                                .show_ui(ui, |ui| {
                                    for m in &mp.models {
                                        ui.selectable_value(selected_model, m.id.clone(), format!("{} · {}", m.provider, m.display_name));
                                    }
                                });
                        }
                    });
                });

                ui.add_space(14.0);
                Frame::NONE
                    .fill(pal.bg_subtle)
                    .stroke(Stroke::new(1.0_f32, pal.hairline))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::multiline(question)
                                .desired_rows(2)
                                .frame(false)
                                .desired_width(f32::INFINITY)
                                .hint_text("用自然语言询问微信里聊过的事，例如：上周谁发过报价单？某次会议定在几点？"),
                        );
                        if resp.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) && !asking {
                            act = StudioAction::SendAsk;
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.checkbox(auto_extract, RichText::new("自动提炼长期记忆").size(12.5).color(pal.text_secondary));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_enabled_ui(!asking, |ui| {
                                    if primary_btn(ui, pal, if asking { "正在检索思考..." } else { "开始提问" }).clicked() {
                                        act = StudioAction::SendAsk;
                                    }
                                });
                            });
                        });
                    });
            });

            if let Some(res) = result {
                ui.add_space(16.0);
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        pill_tag(ui, &res.model_used, pal.ai_soft, pal.ai_indigo);
                        if res.auto_started_gateway {
                            pill_tag(ui, "已自动唤醒 Magpie", pal.accent_soft, pal.accent);
                        }
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new(&res.answer).size(14.5).color(pal.text_primary));
                });

                if !res.evidences.is_empty() {
                    ui.add_space(14.0);
                    card_frame(pal).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("原话出处核对").size(14.5).color(pal.text_primary).strong());
                        ui.add_space(8.0);
                        for ev in &res.evidences {
                            Frame::NONE.fill(pal.bg_subtle).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    pill_tag(ui, &ev.session_name, pal.accent_soft, pal.accent);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if subtle_btn(ui, pal, "定位会话").clicked() {
                                            act = StudioAction::JumpToSession(ev.session_id.clone());
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                ui.label(RichText::new(&ev.transcript).size(12.5).color(pal.text_secondary));
                            });
                            ui.add_space(6.0);
                        }
                    });
                }
            }
        });
    });

    act
}

pub fn render_poster_studio_view(
    ui: &mut Ui,
    pal: &Palette,
    sessions: &[SessionSummary],
    selected_idx: &mut usize,
    poster_session_search: &mut String,
    magpie: Option<&MagpieStatus>,
    selected_model: &mut String,
    poster_cfg: &mut PosterSummaryConfig,
    dossier: &GroupIntelDossier,
    summary_draft: &mut String,
    generating_ai: bool,
    poster_tex: Option<&TextureHandle>,
    poster_size: (usize, usize),
    saved_path_hint: Option<&str>,
) -> StudioAction {
    let mut act = StudioAction::None;

    ui.columns(2, |cols| {
        card_frame(pal).show(&mut cols[0], |ui| {
            ScrollArea::vertical()
                .id_salt("poster_left_ctrl_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Poster, 20.0, pal.accent);
                        ui.label(RichText::new("群聊总结与日报工作台").size(18.0).color(pal.text_primary).strong());
                    });
                    ui.add_space(10.0);

                    // 1) 选择会话（带过滤搜索 + 虚拟滚动，997 个群零卡顿）
                    if !sessions.is_empty() {
                        if *selected_idx >= sessions.len() {
                            *selected_idx = 0;
                        }
                        ui.label(RichText::new("1. 目标群聊 / 会话").size(12.5).color(pal.text_secondary).strong());
                        ui.add_space(3.0);
                        egui::ComboBox::from_id_salt("poster_session_combo")
                            .width(ui.available_width())
                            .selected_text(&sessions[*selected_idx].display_name)
                            .show_ui(ui, |ui| {
                                let _ = search_input_bar(ui, pal, poster_session_search, "输入群名筛选...", 240.0);
                                let kw = poster_session_search.trim().to_lowercase();
                                let filtered: Vec<usize> = sessions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, s)| kw.is_empty() || s.display_name.to_lowercase().contains(&kw))
                                    .map(|(i, _)| i)
                                    .collect();
                                ScrollArea::vertical().max_height(240.0).show_rows(
                                    ui,
                                    24.0,
                                    filtered.len(),
                                    |ui, range| {
                                        for &idx in &filtered[range] {
                                            if ui.selectable_label(*selected_idx == idx, &sessions[idx].display_name).clicked() {
                                                *selected_idx = idx;
                                                act = StudioAction::RenderPosterNow;
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                            });
                    }

                    ui.add_space(10.0);
                    // 2) 选择总结所用的 AI 模型 + 统计时间窗口 + 最大扫描条数（最高 5000 条）
                    ui.label(RichText::new("2. 选择总结模型、时间窗口与扫描深度").size(12.5).color(pal.text_secondary).strong());
                    ui.add_space(3.0);
                    egui::ComboBox::from_id_salt("poster_model_combo")
                        .width(ui.available_width())
                        .selected_text(if selected_model.is_empty() { "自动优选主力模型（避开 Lite）" } else { selected_model.as_str() })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(selected_model, String::new(), "自动优选主力模型");
                            if let Some(mp) = magpie {
                                for m in &mp.models {
                                    ui.selectable_value(
                                        selected_model,
                                        m.id.clone(),
                                        format!("{} · {}", m.provider, m.display_name),
                                    );
                                }
                            }
                        });
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("poster_scope_combo")
                            .width(160.0)
                            .selected_text(poster_cfg.time_scope.label())
                            .show_ui(ui, |ui| {
                                for sc in [
                                    SummaryTimeScope::Today,
                                    SummaryTimeScope::Last24Hours,
                                    SummaryTimeScope::Last3Days,
                                    SummaryTimeScope::RecentCount,
                                ] {
                                    if ui.selectable_value(&mut poster_cfg.time_scope, sc, sc.label()).changed() {
                                        act = StudioAction::SavePosterConfig;
                                    }
                                }
                            });
                        egui::ComboBox::from_id_salt("poster_sample_cnt")
                            .width(135.0)
                            .selected_text(format!("最多读 {} 条", poster_cfg.sample_msg_count))
                            .show_ui(ui, |ui| {
                                for n in [300usize, 800, 1500, 3000, 5000] {
                                    if ui.selectable_value(&mut poster_cfg.sample_msg_count, n, format!("最多读 {n} 条")).changed() {
                                        act = StudioAction::SavePosterConfig;
                                    }
                                }
                            });
                    });
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.label(RichText::new(dossier.headline_badge()).size(11.5).color(pal.accent).strong());
                        });

                    ui.add_space(10.0);
                    // 3) 总结结构模板切换 + 自定义章节与提示词设置
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("3. 灵魂主编预设与结构（可自定义）").size(12.5).color(pal.text_secondary).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.checkbox(&mut poster_cfg.show_speaker_rank, "显示发车/发言榜").changed() {
                                act = StudioAction::RenderPosterNow;
                            }
                        });
                    });
                    ui.add_space(3.0);
                    egui::ComboBox::from_id_salt("poster_preset_combo")
                        .width(ui.available_width())
                        .selected_text(poster_cfg.preset.label())
                        .show_ui(ui, |ui| {
                            for p in [
                                PosterPreset::CarAndDealSoul,
                                PosterPreset::SoulfulDaily,
                                PosterPreset::ProjectReview,
                                PosterPreset::MarketIntel,
                                PosterPreset::QuickThree,
                                PosterPreset::Custom,
                            ] {
                                if ui.selectable_label(poster_cfg.preset == p, p.label()).clicked() {
                                    poster_cfg.apply_preset(p);
                                    act = StudioAction::SavePosterConfig;
                                }
                            }
                        });

                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(RichText::new("编辑总结章节结构与 AI 提示词指令").size(12.0).color(pal.accent))
                        .default_open(poster_cfg.preset == PosterPreset::Custom)
                        .show(ui, |ui| {
                            let mut cfg_changed = false;
                            ui.label(RichText::new("章节标题列表（每行一个模块名，海报将自动分卡片排版）：").size(11.5).color(pal.text_muted));
                            Frame::NONE.fill(pal.bg_subtle).stroke(Stroke::new(1.0_f32, pal.hairline)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                                if ui.add(egui::TextEdit::multiline(&mut poster_cfg.sections_raw).desired_rows(3).frame(false).desired_width(f32::INFINITY)).changed() {
                                    poster_cfg.preset = PosterPreset::Custom;
                                    cfg_changed = true;
                                }
                            });
                            ui.add_space(4.0);
                            ui.label(RichText::new("补充总结指令（侧重提取什么、行文风格）：").size(11.5).color(pal.text_muted));
                            Frame::NONE.fill(pal.bg_subtle).stroke(Stroke::new(1.0_f32, pal.hairline)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                                if ui.add(egui::TextEdit::multiline(&mut poster_cfg.custom_instruction).desired_rows(2).frame(false).desired_width(f32::INFINITY)).changed() {
                                    poster_cfg.preset = PosterPreset::Custom;
                                    cfg_changed = true;
                                }
                            });
                            if cfg_changed {
                                act = StudioAction::SavePosterConfig;
                            }
                        });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("4. 结构化纪要内容（支持 ### 章节标题）").size(12.5).color(pal.text_secondary).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(!generating_ai, |ui| {
                                if primary_btn(ui, pal, if generating_ai { "模型正在总结..." } else { "用所选模型生成总结" }).clicked() {
                                    act = StudioAction::GenerateAiPosterSummary;
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(summary_draft)
                                    .desired_rows(7)
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("支持用 ### 章节名 分段编辑，或点击上方「用所选模型生成总结」自动按您设定的结构生成"),
                            );
                        });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if subtle_btn(ui, pal, "刷新右侧海报排版").clicked() {
                            act = StudioAction::RenderPosterNow;
                        }
                        if poster_tex.is_some() && primary_btn(ui, pal, "导出高清 PNG").clicked() {
                            act = StudioAction::ExportPosterPng;
                        }
                        if subtle_btn(ui, pal, "🎬 转成短视频").clicked() {
                            act = StudioAction::JumpToVideoStudio;
                        }
                    });

                    if let Some(p) = saved_path_hint {
                        ui.add_space(8.0);
                        pill_tag(ui, &format!("已保存至 {p}"), pal.accent_soft, pal.accent);
                    }
                });
        });

        card_frame(pal).show(&mut cols[1], |ui| {
            ui.set_min_height(ui.available_height() - 12.0);
            ScrollArea::vertical()
                .id_salt("poster_preview_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        if let Some(tex) = poster_tex {
                            let avail_w = ui.available_width().min(440.0);
                            let aspect = poster_size.1 as f32 / (poster_size.0.max(1) as f32);
                            ui.image((tex.id(), Vec2::new(avail_w, avail_w * aspect)));
                        } else {
                            ui.add_space(120.0);
                            ui.label(RichText::new("选择会话后点击「刷新海报预览」").size(14.0).color(pal.text_muted));
                        }
                    });
                });
        });
    });

    act
}

pub fn render_memory_bento_view(
    ui: &mut Ui,
    pal: &Palette,
    ram: &RamTelemetry,
    cog: &CognitiveMemoryStats,
    facts: &[SemanticFact],
    budget_slider_mb: &mut u64,
) -> StudioAction {
    let mut act = StudioAction::None;

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let ws_mb = ram.process_working_set_bytes as f64 / 1048576.0;
        let saved_kb = ram.interner.estimated_saved_bytes as f64 / 1024.0;

        // 顶部 Apple Bento 四宫格核心数字卡
        ui.columns(4, |cols| {
            bento_stat_card(&mut cols[0], pal, "应用总物理内存", &format!("{ws_mb:.1} MB"), "无任何浏览器子进程");
            bento_stat_card(
                &mut cols[1],
                pal,
                "TinyLFU 缓存命中",
                &format!("{:.0}%", ram.hit_rate_percent),
                &format!("已驻留 {} 个消息页", ram.cached_page_count),
            );
            bento_stat_card(
                &mut cols[2],
                pal,
                "符号驻留节省",
                &format!("{saved_kb:.1} KB"),
                &format!("{} 个唯一 wxid/昵称", ram.interner.unique_symbols),
            );
            bento_stat_card(
                &mut cols[3],
                pal,
                "AI 索引覆盖",
                &format!("{} 条", cog.indexed_messages),
                &format!("{} 个对话块 · {} 条长期记忆", cog.episodic_chunks, cog.semantic_facts),
            );
        });

        ui.add_space(14.0);
        card_frame(pal).show(ui, |ui| {
            ui.horizontal(|ui| {
                draw_icon(ui, Icon::Memory, 18.0, pal.accent);
                ui.label(RichText::new("有界字节缓存配额").size(15.5).color(pal.text_primary).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if subtle_btn(ui, pal, "清空对话窗口记忆").clicked() {
                        act = StudioAction::ClearWorkingMemory;
                    }
                    if subtle_btn(ui, pal, "释放冷缓存").clicked() {
                        act = StudioAction::TrimRamCache;
                    }
                    if primary_btn(ui, pal, "保存配额").clicked() {
                        act = StudioAction::ApplyRamBudget(*budget_slider_mb);
                    }
                    ui.add(egui::Slider::new(budget_slider_mb, 16..=256).suffix(" MB"));
                });
            });

            ui.add_space(10.0);
            let ratio = (ram.cache_used_bytes as f32 / (ram.cache_budget_bytes.max(1) as f32)).clamp(0.015, 1.0);
            let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), egui::Sense::hover());
            ui.painter().rect_filled(bar_rect, CornerRadius::same(5), pal.bg_subtle);
            let fill_rect = Rect::from_min_size(bar_rect.min, Vec2::new(bar_rect.width() * ratio, bar_rect.height()));
            ui.painter().rect_filled(fill_rect, CornerRadius::same(5), pal.accent);
        });

        ui.add_space(14.0);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("长期语义记忆库").size(16.0).color(pal.text_primary).strong());
            ui.label(
                RichText::new("在「问问会迹」提问时自动从微信聊天中提炼人物偏好、承诺与关键信息")
                    .size(12.5)
                    .color(pal.text_muted),
            );
            ui.add_space(12.0);
            if facts.is_empty() {
                ui.label(RichText::new("暂无已沉淀的长期记忆卡片").size(13.5).color(pal.text_muted));
            } else {
                for f in facts {
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                pill_tag(ui, f.kind.as_str(), pal.ai_soft, pal.ai_indigo);
                                ui.label(RichText::new(&f.subject).size(14.0).color(pal.text_primary).strong());
                                ui.label(RichText::new(&f.fact).size(13.5).color(pal.text_secondary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if subtle_btn(ui, pal, "移除").clicked() {
                                        act = StudioAction::DeleteFact(f.id);
                                    }
                                    if subtle_btn(ui, pal, if f.pinned { "已置顶" } else { "置顶" }).clicked() {
                                        act = StudioAction::TogglePinFact(f.id);
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }
            }
        });
    });

    act
}

fn bento_stat_card(ui: &mut Ui, pal: &Palette, title: &str, big_value: &str, sub: &str) {
    card_frame(pal).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).size(12.0).color(pal.text_muted));
        ui.add_space(4.0);
        ui.label(RichText::new(big_value).size(24.0).color(pal.text_primary).strong());
        ui.add_space(2.0);
        ui.label(RichText::new(sub).size(11.5).color(pal.text_secondary));
    });
}
