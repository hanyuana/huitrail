use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Margin, Pos2, RichText, Shadow, Stroke, Ui, Vec2, Visuals,
};

use crate::icons::{draw_icon, Icon};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub bg_canvas: Color32,
    pub bg_sidebar: Color32,
    pub bg_nav_active: Color32,
    pub bg_list: Color32,
    pub bg_card: Color32,
    pub bg_subtle: Color32,
    pub hairline: Color32,
    pub shadow_soft: Shadow,
    pub shadow_pill: Shadow,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub ai_indigo: Color32,
    pub ai_soft: Color32,
    pub bubble_self: Color32,
    pub bubble_self_text: Color32,
    pub bubble_peer: Color32,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                is_dark: false,
                bg_canvas: Color32::from_rgb(245, 245, 247),
                bg_sidebar: Color32::from_rgb(235, 237, 242),
                bg_nav_active: Color32::from_rgb(255, 255, 255),
                bg_list: Color32::from_rgb(250, 250, 252),
                bg_card: Color32::from_rgb(255, 255, 255),
                bg_subtle: Color32::from_rgb(242, 244, 248),
                hairline: Color32::from_rgba_unmultiplied(15, 23, 42, 16),
                shadow_soft: Shadow {
                    offset: [0, 4],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(15, 23, 42, 10),
                },
                shadow_pill: Shadow {
                    offset: [0, 2],
                    blur: 8,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(15, 23, 42, 14),
                },
                text_primary: Color32::from_rgb(20, 24, 33),
                text_secondary: Color32::from_rgb(82, 92, 112),
                text_muted: Color32::from_rgb(140, 150, 168),
                accent: Color32::from_rgb(7, 193, 96),
                accent_soft: Color32::from_rgba_unmultiplied(7, 193, 96, 26),
                ai_indigo: Color32::from_rgb(88, 80, 236),
                ai_soft: Color32::from_rgba_unmultiplied(88, 80, 236, 22),
                bubble_self: Color32::from_rgb(7, 193, 96),
                bubble_self_text: Color32::WHITE,
                bubble_peer: Color32::WHITE,
            },
            ThemeMode::Dark => Self {
                is_dark: true,
                bg_canvas: Color32::from_rgb(13, 16, 23),
                bg_sidebar: Color32::from_rgb(18, 22, 32),
                bg_nav_active: Color32::from_rgb(30, 38, 54),
                bg_list: Color32::from_rgb(16, 20, 29),
                bg_card: Color32::from_rgb(22, 28, 41),
                bg_subtle: Color32::from_rgb(29, 36, 52),
                hairline: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                shadow_soft: Shadow {
                    offset: [0, 6],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 70),
                },
                shadow_pill: Shadow {
                    offset: [0, 2],
                    blur: 8,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 60),
                },
                text_primary: Color32::from_rgb(241, 245, 249),
                text_secondary: Color32::from_rgb(160, 174, 196),
                text_muted: Color32::from_rgb(104, 118, 142),
                accent: Color32::from_rgb(16, 185, 129),
                accent_soft: Color32::from_rgba_unmultiplied(16, 185, 129, 36),
                ai_indigo: Color32::from_rgb(129, 140, 248),
                ai_soft: Color32::from_rgba_unmultiplied(129, 140, 248, 34),
                bubble_self: Color32::from_rgb(16, 158, 106),
                bubble_self_text: Color32::WHITE,
                bubble_peer: Color32::from_rgb(26, 33, 48),
            },
        }
    }
}

pub fn install_chinese_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\Deng.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
    ];
    let Some(bytes) = candidates.into_iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("msyh".to_owned(), Arc::new(FontData::from_owned(bytes)));
    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        prop.insert(0, "msyh".to_owned());
    }
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push("msyh".to_owned());
    }
    if let Ok(emoji_bytes) = std::fs::read(r"C:\Windows\Fonts\seguiemj.ttf") {
        fonts
            .font_data
            .insert("seguiemj".to_owned(), Arc::new(FontData::from_owned(emoji_bytes)));
        if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
            prop.insert(1, "seguiemj".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) -> Palette {
    let pal = Palette::for_mode(mode);
    let mut visuals = if pal.is_dark { Visuals::dark() } else { Visuals::light() };
    visuals.panel_fill = pal.bg_canvas;
    visuals.window_fill = pal.bg_card;
    visuals.window_stroke = Stroke::new(1.0_f32, pal.hairline);
    visuals.extreme_bg_color = pal.bg_subtle;
    visuals.faint_bg_color = pal.bg_subtle;
    visuals.resize_corner_size = 0.0;
    visuals.selection.bg_fill = pal.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent);

    // 彻底消除 egui 浅色模式默认的 Color32::BLACK 焦点框与拖动黑条
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.hairline);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.inactive.bg_fill = pal.bg_subtle;
    visuals.widgets.inactive.weak_bg_fill = pal.bg_subtle;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.expansion = 0.0;

    visuals.widgets.hovered.bg_fill = pal.accent_soft;
    visuals.widgets.hovered.weak_bg_fill = pal.accent_soft;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.hairline);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = pal.accent_soft;
    visuals.widgets.active.weak_bg_fill = pal.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = pal.bg_card;
    visuals.widgets.open.weak_bg_fill = pal.bg_subtle;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.hairline);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(10);
    visuals.widgets.open.expansion = 0.0;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 9.0);
    style.spacing.button_padding = Vec2::new(14.0, 7.5);
    style.interaction.selectable_labels = false;
    ctx.set_style(style);
    pal
}

pub fn card_frame(pal: &Palette) -> Frame {
    Frame::NONE
        .fill(pal.bg_card)
        .stroke(Stroke::new(1.0_f32, pal.hairline))
        .shadow(pal.shadow_soft)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(20))
}

pub fn draw_avatar(ui: &mut Ui, label: &str, size: f32, is_group: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let palette = [
        Color32::from_rgb(16, 185, 129),
        Color32::from_rgb(59, 130, 246),
        Color32::from_rgb(99, 102, 241),
        Color32::from_rgb(245, 158, 11),
        Color32::from_rgb(236, 72, 153),
        Color32::from_rgb(14, 165, 233),
    ];
    let hash: usize = label.bytes().fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    let fill = if is_group {
        Color32::from_rgb(79, 70, 229)
    } else {
        palette[hash % palette.len()]
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same((size * 0.30).round() as u8), fill);

    let ch = label
        .chars()
        .find(|c| !c.is_whitespace() && *c != '#')
        .unwrap_or('微')
        .to_string();
    ui.painter().text(
        Pos2::new(rect.center().x, rect.center().y),
        Align2::CENTER_CENTER,
        ch,
        FontId::proportional(size * 0.43),
        Color32::WHITE,
    );
}

pub fn pill_tag(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(fg).strong());
        });
}

pub fn primary_btn(ui: &mut Ui, pal: &Palette, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong().size(13.5))
            .fill(pal.accent)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(0.0, 36.0)),
    )
}

pub fn subtle_btn(ui: &mut Ui, pal: &Palette, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(pal.text_primary).size(13.0))
            .fill(pal.bg_subtle)
            .stroke(Stroke::new(1.0_f32, pal.hairline))
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(0.0, 34.0)),
    )
}

pub fn search_input_bar(ui: &mut Ui, pal: &Palette, value: &mut String, hint: &str, width: f32) -> bool {
    let mut submitted = false;
    Frame::NONE
        .fill(pal.bg_subtle)
        .stroke(Stroke::new(1.0_f32, pal.hairline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                draw_icon(ui, Icon::Search, 15.0, pal.text_muted);
                let resp = ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .frame(false)
                        .desired_width((width - 36.0).max(60.0)),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submitted = true;
                }
            });
        });
    submitted
}
