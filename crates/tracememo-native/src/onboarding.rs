use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, Vec2,
};
use tracememo_core::WechatAccountCandidate;

use crate::icons::draw_brand_mark;
use crate::theme::{card_frame, draw_avatar, pill_tag, subtle_btn, Palette};
use crate::views_studio::StudioAction;

pub fn render_onboarding_hero(
    ui: &mut Ui,
    pal: &Palette,
    accounts: &[WechatAccountCandidate],
    selected_acc_idx: &mut usize,
    connecting: bool,
    show_advanced: &mut bool,
    custom_root: &mut String,
    manual_key: &mut String,
    status_hint: &str,
) -> StudioAction {
    let mut act = StudioAction::None;
    let avail = ui.available_size();
    let top_pad = ((avail.y - 450.0) * 0.40).max(20.0);

    ui.vertical_centered(|ui| {
        ui.add_space(top_pad);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(490.0);
            ui.vertical_centered(|ui| {
                draw_brand_mark(ui, 52.0);
                ui.add_space(12.0);
                ui.label(RichText::new("欢迎使用 会迹").size(24.0).color(pal.text_primary).strong());
                ui.add_space(2.0);
                ui.label(
                    RichText::new("本地优先 · 直连 Magpie · 纯原生极速微信知识库")
                        .size(13.5)
                        .color(pal.text_muted),
                );
            });

            ui.add_space(18.0);

            if !accounts.is_empty() {
                if *selected_acc_idx >= accounts.len() {
                    *selected_acc_idx = 0;
                }
                if accounts.len() > 1 {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("切换本机微信号：").size(12.5).color(pal.text_secondary));
                        egui::ComboBox::from_id_salt("onboarding_acc_picker")
                            .width(340.0)
                            .selected_text(&accounts[*selected_acc_idx].directory_name)
                            .show_ui(ui, |ui| {
                                for (i, a) in accounts.iter().enumerate() {
                                    let tag = if i == 0 { " (最近活跃)" } else { "" };
                                    ui.selectable_value(selected_acc_idx, i, format!("{}{tag}", a.directory_name));
                                }
                            });
                    });
                    ui.add_space(8.0);
                }

                let acc = &accounts[*selected_acc_idx];
                let display = acc
                    .nickname
                    .as_deref()
                    .or(acc.wxid.as_deref())
                    .unwrap_or(&acc.directory_name);

                Frame::NONE
                    .fill(pal.bg_subtle)
                    .stroke(Stroke::new(1.0_f32, pal.hairline))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            draw_avatar(ui, display, 42.0, false);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(display).size(15.5).color(pal.text_primary).strong());
                                    pill_tag(
                                        ui,
                                        if acc.has_saved_db_key { "密钥已就绪" } else { "已识别本机账号" },
                                        pal.accent_soft,
                                        pal.accent,
                                    );
                                });
                                ui.label(RichText::new(&acc.directory_name).size(12.0).color(pal.text_muted));
                            });
                        });
                    });

                ui.add_space(16.0);
                let mk = (!manual_key.trim().is_empty()).then(|| manual_key.trim().to_string());
                ui.add_enabled_ui(!connecting && (acc.has_saved_db_key || mk.is_some()), |ui| {
                    let main_label = if connecting {
                        "正在读取本地存档…"
                    } else if acc.has_saved_db_key || mk.is_some() {
                        "进入我的微信档案"
                    } else {
                        "请先填写数据库密钥"
                    };
                    let btn = egui::Button::new(RichText::new(main_label).size(14.5).color(Color32::WHITE).strong())
                        .fill(pal.accent)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(12))
                        .min_size(Vec2::new(ui.available_width(), 44.0));
                    if ui.add(btn).clicked() {
                        act = StudioAction::ConnectAccount {
                            acc: acc.clone(),
                            restart_wechat: false,
                            manual_key: mk.clone(),
                        };
                    }


                });
            } else {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("尚未在默认位置找到微信 4.x 数据目录").size(14.0).color(pal.text_secondary));
                    *show_advanced = true;
                });
            }

            if !status_hint.is_empty() {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(status_hint).size(12.5).color(pal.text_secondary));
                });
            }

            ui.add_space(12.0);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                let adv_txt = if *show_advanced { "收起高级选项 ▴" } else { "自定义路径或手动填入密钥 ▾" };
                if ui.add(egui::Button::new(RichText::new(adv_txt).size(12.0).color(pal.text_muted)).frame(false)).clicked() {
                    *show_advanced = !*show_advanced;
                }
            });

            if *show_advanced {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(custom_root).hint_text("xwechat_files 路径").desired_width(330.0));
                    if subtle_btn(ui, pal, "扫描").clicked() {
                        act = StudioAction::RescanAccounts(custom_root.clone());
                    }
                });
                ui.add_space(6.0);
                ui.add(egui::TextEdit::singleline(manual_key).hint_text("可选：已有 64 位十六进制数据库密钥").desired_width(f32::INFINITY));
            }
        });
    });

    act
}
