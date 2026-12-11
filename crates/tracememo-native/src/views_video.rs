use std::path::PathBuf;

use eframe::egui::{
    self, Align, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui,
};
use tracememo_core::SessionSummary;
use tracememo_magpie::MagpieStatus;

use crate::group_intel::{GroupIntelDossier, SummaryTimeScope};
use crate::icons::{draw_icon, Icon};
use crate::theme::{card_frame, pill_tag, primary_btn, search_input_bar, subtle_btn, Palette};
use crate::video_studio::{ComfyProbeStatus, VideoGenMode, VideoStudioConfig, KOKORO_VOICES};

pub enum VideoViewAction {
    None,
    RefreshComfyStatus,
    SelectSessionChanged,
    SaveVideoConfig,
    ImportHistory(bool),
    IndexVehiclePhotos,
    DraftScriptWithMagpie,
    StartRenderVideo,
    ClearPinnedPhoto,
    OpenVideoFile(PathBuf),
}

#[allow(clippy::too_many_arguments)]
pub fn render_video_studio_view(
    ui: &mut Ui,
    pal: &Palette,
    sessions: &[SessionSummary],
    selected_idx: &mut usize,
    session_search: &mut String,
    time_scope: &mut SummaryTimeScope,
    sample_limit: &mut usize,
    dossier: &GroupIntelDossier,
    magpie: Option<&MagpieStatus>,
    selected_model: &mut String,
    comfy: &ComfyProbeStatus,
    cfg: &mut VideoStudioConfig,
    narration_draft: &mut String,
    wan_prompt_draft: &mut String,
    pinned_photo: Option<&PathBuf>,
    drafting_script: bool,
    rendering_video: bool,
    progress_text: &str,
    importing_history: bool,
    history_progress: &str,
    last_video_path: Option<&PathBuf>,
) -> VideoViewAction {
    let mut act = VideoViewAction::None;
    let mut blackboard = cfg.mode == VideoGenMode::BlackboardDaily;

    ui.columns(2, |cols| {
        // 左栏：群聊数据源、模式选择、ComfyUI 与配音参数
        card_frame(pal).show(&mut cols[0], |ui| {
            ScrollArea::vertical()
                .id_salt("video_studio_left_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        draw_icon(ui, Icon::Poster, 20.0, pal.accent);
                        ui.label(
                            RichText::new("AI 视频工作室")
                                .size(18.0)
                                .color(pal.text_primary)
                                .strong(),
                        );
                        if !blackboard {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if subtle_btn(ui, pal, "重检环境").clicked() {
                                    act = VideoViewAction::RefreshComfyStatus;
                                }
                            });
                        }
                    });
                    ui.add_space(6.0);

                    // ComfyUI 模式的环境状态
                    if !blackboard {
                        ui.horizontal_wrapped(|ui| {
                        let comfy_lbl = if comfy.online {
                            format!("ComfyUI 在线 ({:.1}G 空闲)", comfy.vram_free_gb)
                        } else {
                            "ComfyUI 未启动 (:8188)".to_string()
                        };
                        pill_tag(
                            ui,
                            &comfy_lbl,
                            if comfy.online { pal.accent_soft } else { pal.bg_subtle },
                            if comfy.online { pal.accent } else { pal.text_muted },
                        );
                        pill_tag(
                            ui,
                            if comfy.has_wan21_i2v_ready {
                                "图生视频 I2V (1.3B) 已就绪"
                            } else if comfy.has_wan21_ready {
                                "Wan2.1 文生视频就绪"
                            } else {
                                "未检出视频模型"
                            },
                            if comfy.has_wan21_i2v_ready { pal.accent_soft } else { pal.ai_soft },
                            if comfy.has_wan21_i2v_ready { pal.accent } else { pal.ai_indigo },
                        );
                        pill_tag(
                            ui,
                            if blackboard { "中文配音" } else if comfy.kokoro_tts_ready { "Kokoro 神经配音就绪" } else { "系统语音兜底" },
                            pal.accent_soft,
                            pal.accent,
                        );
                        });
                    }

                    ui.add_space(10.0);
                    if !sessions.is_empty() {
                        if *selected_idx >= sessions.len() {
                            *selected_idx = 0;
                        }
                        ui.label(RichText::new("1. 选择群聊与统计范围").size(12.5).color(pal.text_secondary).strong());
                        ui.add_space(3.0);
                        egui::ComboBox::from_id_salt("video_session_combo")
                            .width(ui.available_width())
                            .selected_text(&sessions[*selected_idx].display_name)
                            .show_ui(ui, |ui| {
                                let _ = search_input_bar(ui, pal, session_search, "输入群名筛选...", 240.0);
                                let kw = session_search.trim().to_lowercase();
                                let filtered: Vec<usize> = sessions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, s)| kw.is_empty() || s.display_name.to_lowercase().contains(&kw))
                                    .map(|(i, _)| i)
                                    .collect();
                                ScrollArea::vertical().max_height(220.0).show_rows(
                                    ui,
                                    24.0,
                                    filtered.len(),
                                    |ui, range| {
                                        for &idx in &filtered[range] {
                                            if ui.selectable_label(*selected_idx == idx, &sessions[idx].display_name).clicked() {
                                                *selected_idx = idx;
                                                act = VideoViewAction::SelectSessionChanged;
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                            });

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(!importing_history, |ui| {
                                if ui.button("导入当前群全部历史").clicked() {
                                    act = VideoViewAction::ImportHistory(false);
                                }
                                if ui.button("导入所有会话历史（含私聊）").on_hover_text("分批保存到本机，包括私聊。日报仍使用所选会话。").clicked() {
                                    act = VideoViewAction::ImportHistory(true);
                                }
                            });
                            if ui.add_enabled(!importing_history && !rendering_video, egui::Button::new("核验车图并保存快照")).clicked() {
                                act = VideoViewAction::IndexVehiclePhotos;
                            }
                        });
                        if !history_progress.is_empty() {
                            ui.label(history_progress);
                        }
                        ui.label("按下方范围从归档和最新消息提取车源，快照保存通过核验的群聊车源。");

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("video_scope_combo")
                                .width(155.0)
                                .selected_text(time_scope.label())
                                .show_ui(ui, |ui| {
                                    for sc in [
                                        SummaryTimeScope::Today,
                                        SummaryTimeScope::Last24Hours,
                                        SummaryTimeScope::Last3Days,
                                        SummaryTimeScope::RecentCount,
                                    ] {
                                        if ui.selectable_value(time_scope, sc, sc.label()).changed() {
                                            act = VideoViewAction::SelectSessionChanged;
                                        }
                                    }
                                });
                            egui::ComboBox::from_id_salt("video_limit_combo")
                                .width(120.0)
                                .selected_text(format!("上限 {} 条", *sample_limit))
                                .show_ui(ui, |ui| {
                                    for n in [300usize, 800, 1500, 3000, 5000] {
                                        if ui.selectable_value(sample_limit, n, format!("上限 {n} 条")).changed() {
                                            act = VideoViewAction::SelectSessionChanged;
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
                    }

                    ui.add_space(10.0);
                    ui.label(RichText::new("2. 视频生成管线模式").size(12.5).color(pal.text_secondary).strong());
                    ui.add_space(3.0);
                    egui::ComboBox::from_id_salt("video_mode_combo")
                        .width(ui.available_width())
                        .selected_text(cfg.mode.label())
                        .show_ui(ui, |ui| {
                            for m in [
                                VideoGenMode::BlackboardDaily,
                                VideoGenMode::GroupVideoAndI2V,
                                VideoGenMode::RealPhotoMix,
                                VideoGenMode::ComfyWanHybrid,
                                VideoGenMode::CustomWorkflow,
                            ] {
                                if ui.selectable_value(&mut cfg.mode, m, m.label()).changed() {
                                    act = VideoViewAction::SaveVideoConfig;
                                }
                            }
                        });

                    blackboard = cfg.mode == VideoGenMode::BlackboardDaily;
                    ui.add_space(8.0);
                    if blackboard {
                        ui.label(RichText::new("日报配音 · 中文（1.08×）").size(11.5).color(pal.text_muted));
                    } else {
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut cfg.portrait_9_16, "9:16 竖屏（视频号/抖音）").changed() {
                                act = VideoViewAction::SaveVideoConfig;
                            }
                            if ui.checkbox(&mut cfg.enable_voiceover, "合成中文配音").changed() {
                                act = VideoViewAction::SaveVideoConfig;
                            }
                        });
                    }

                    if !blackboard && cfg.enable_voiceover {
                        ui.add_space(4.0);
                        let cur_v_label = KOKORO_VOICES
                            .iter()
                            .find(|(id, _)| *id == cfg.voice_id)
                            .map(|(_, l)| *l)
                            .unwrap_or("云健 · 男声解说");
                        egui::ComboBox::from_id_salt("kokoro_voice_combo")
                            .width(ui.available_width())
                            .selected_text(cur_v_label)
                            .show_ui(ui, |ui| {
                                for &(vid, vlabel) in KOKORO_VOICES {
                                    if ui.selectable_value(&mut cfg.voice_id, vid.to_string(), vlabel).changed() {
                                        act = VideoViewAction::SaveVideoConfig;
                                    }
                                }
                            });
                    }

                    if !blackboard {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("精选展示车源/话题数：").size(12.0).color(pal.text_secondary));
                            if ui.add(egui::Slider::new(&mut cfg.max_photos, 2..=6).suffix(" 台/组")).changed() {
                                act = VideoViewAction::SaveVideoConfig;
                            }
                        });
                    }

                    if !blackboard && cfg.mode != VideoGenMode::RealPhotoMix {
                        ui.add_space(6.0);
                        Frame::NONE
                            .fill(pal.bg_subtle)
                            .stroke(Stroke::new(1.0_f32, pal.hairline))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("ComfyUI 地址:").size(11.5).color(pal.text_muted));
                                    if ui.text_edit_singleline(&mut cfg.comfy_url).changed() {
                                        act = VideoViewAction::SaveVideoConfig;
                                    }
                                });
                                if cfg.mode == VideoGenMode::ComfyWanHybrid || cfg.mode == VideoGenMode::GroupVideoAndI2V {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("I2V/Wan 帧数:").size(11.5).color(pal.text_muted));
                                        ui.add(egui::Slider::new(&mut cfg.wan_frames, 25..=81));
                                        ui.label(RichText::new("采样步数:").size(11.5).color(pal.text_muted));
                                        ui.add(egui::Slider::new(&mut cfg.wan_steps, 12..=28));
                                    });
                                } else {
                                    ui.label(RichText::new("API 格式工作流 JSON 路径（支持 {{PROMPT}} 与 {{IMAGE}} 占位符）：").size(11.5).color(pal.text_muted));
                                    if ui.text_edit_singleline(&mut cfg.custom_workflow_path).changed() {
                                        act = VideoViewAction::SaveVideoConfig;
                                    }
                                }
                            });
                    }

                    if let Some(pin) = pinned_photo.filter(|_| !blackboard) {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            pill_tag(
                                ui,
                                &format!("已从聊天选中首图: {}", pin.file_name().unwrap_or_default().to_string_lossy()),
                                pal.ai_soft,
                                pal.ai_indigo,
                            );
                            if subtle_btn(ui, pal, "移除").clicked() {
                                act = VideoViewAction::ClearPinnedPhoto;
                            }
                        });
                    }
                });
        });

        // 右栏：Magpie 口播文案 & ComfyUI 视觉提示词编排 + 一键出片
        card_frame(pal).show(&mut cols[1], |ui| {
            ScrollArea::vertical()
                .id_salt("video_studio_right_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("3. 解说口播词与分镜剧本").size(15.0).color(pal.text_primary).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_enabled_ui(!drafting_script && !rendering_video, |ui| {
                                let label = if drafting_script { "正在撰稿..." } else if blackboard { "用 Magpie 撰写口播参考" } else { "用 Magpie 自动生成口播与视觉词" };
                                if subtle_btn(ui, pal, label).clicked() {
                                    act = VideoViewAction::DraftScriptWithMagpie;
                                }
                            });
                        });
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("撰稿模型:").size(12.0).color(pal.text_muted));
                        egui::ComboBox::from_id_salt("video_magpie_model")
                            .width(240.0)
                            .selected_text(if selected_model.is_empty() { "自动优选主力模型" } else { selected_model.as_str() })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(selected_model, String::new(), "自动优选主力模型");
                                if let Some(mp) = magpie {
                                    for m in &mp.models {
                                        ui.selectable_value(selected_model, m.id.clone(), format!("{} · {}", m.provider, m.display_name));
                                    }
                                }
                            });
                    });

                    ui.add_space(8.0);
                    ui.label(RichText::new("中文口播解说词（留空则在出片时自动根据发车统计撰写）：").size(12.0).color(pal.text_secondary));
                    Frame::NONE
                        .fill(pal.bg_subtle)
                        .stroke(Stroke::new(1.0_f32, pal.hairline))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(narration_draft)
                                    .desired_rows(6)
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("例如：各位车友来看今天群里的硬核盘点！今天群里共发布15台精品二手车，发车最多的是示例车友..."),
                            );
                        });

                    if cfg.mode != VideoGenMode::RealPhotoMix {
                        ui.add_space(8.0);
                        ui.label(RichText::new("ComfyUI 英文视觉提示词（Wan 2.1 动态片头/画面）：").size(12.0).color(pal.text_secondary));
                        Frame::NONE
                            .fill(pal.bg_subtle)
                            .stroke(Stroke::new(1.0_f32, pal.hairline))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(wan_prompt_draft)
                                        .desired_rows(3)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("Cinematic smooth tracking shot of a sleek modern luxury car in a neon-lit showroom, 4k photorealistic..."),
                                );
                            });
                    }

                    ui.add_space(14.0);
                    ui.add_enabled_ui(!rendering_video, |ui| {
                        let btn_txt = if rendering_video {
                            "正在渲染合成 MP4 视频..."
                        } else {
                            "🎬 一键生成短视频 MP4 到桌面"
                        };
                        if primary_btn(ui, pal, btn_txt).clicked() {
                            act = VideoViewAction::StartRenderVideo;
                        }
                    });

                    if !progress_text.is_empty() {
                        ui.add_space(10.0);
                        Frame::NONE
                            .fill(pal.ai_soft)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.label(RichText::new(progress_text).size(12.5).color(pal.ai_indigo).strong());
                            });
                    }

                    if let Some(vp) = last_video_path {
                        ui.add_space(10.0);
                        Frame::NONE
                            .fill(pal.accent_soft)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "成片已就绪: {}",
                                            vp.file_name().unwrap_or_default().to_string_lossy()
                                        ))
                                        .size(13.0)
                                        .color(pal.accent)
                                        .strong(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if primary_btn(ui, pal, "立即播放视频").clicked() {
                                            act = VideoViewAction::OpenVideoFile(vp.clone());
                                        }
                                    });
                                });
                            });
                    }
                });
        });
    });

    act
}
