use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, Ui, Vec2};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Chat,
    Sparkle,
    Poster,
    Memory,
    Search,
    Lock,
    Sun,
    Moon,
    Refresh,
}

pub fn draw_icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), eframe::egui::Sense::hover());
    paint_icon(ui.painter(), rect, icon, color);
}

pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.42;
    let s = Stroke::new(1.65_f32, color);

    match icon {
        Icon::Chat => {
            let box_r = Rect::from_center_size(Pos2::new(c.x, c.y - r * 0.08), Vec2::new(r * 1.9, r * 1.45));
            p.rect_stroke(box_r, CornerRadius::same(4), s, eframe::egui::StrokeKind::Middle);
            p.line_segment([Pos2::new(c.x - r * 0.45, c.y - r * 0.2), Pos2::new(c.x + r * 0.45, c.y - r * 0.2)], s);
            p.line_segment([Pos2::new(c.x - r * 0.45, c.y + r * 0.15), Pos2::new(c.x + r * 0.15, c.y + r * 0.15)], s);
        }
        Icon::Sparkle => {
            let pts = [
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r * 0.28, c.y - r * 0.28),
                Pos2::new(c.x + r, c.y),
                Pos2::new(c.x + r * 0.28, c.y + r * 0.28),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r * 0.28, c.y + r * 0.28),
                Pos2::new(c.x - r, c.y),
                Pos2::new(c.x - r * 0.28, c.y - r * 0.28),
                Pos2::new(c.x, c.y - r),
            ];
            for w in pts.windows(2) {
                p.line_segment([w[0], w[1]], s);
            }
        }
        Icon::Poster => {
            let box_r = Rect::from_center_size(c, Vec2::new(r * 1.7, r * 1.95));
            p.rect_stroke(box_r, CornerRadius::same(3), s, eframe::egui::StrokeKind::Middle);
            p.circle_filled(Pos2::new(c.x - r * 0.35, c.y - r * 0.35), r * 0.18, color);
            p.line_segment([Pos2::new(c.x - r * 0.6, c.y + r * 0.5), Pos2::new(c.x - r * 0.05, c.y)], s);
            p.line_segment([Pos2::new(c.x - r * 0.05, c.y), Pos2::new(c.x + r * 0.6, c.y + r * 0.55)], s);
        }
        Icon::Memory => {
            let inner = Rect::from_center_size(c, Vec2::splat(r * 1.25));
            p.rect_stroke(inner, CornerRadius::same(3), s, eframe::egui::StrokeKind::Middle);
            for off in [-0.32_f32, 0.32_f32] {
                let d = r * off;
                p.line_segment([Pos2::new(c.x + d, inner.min.y - r * 0.32), Pos2::new(c.x + d, inner.min.y)], s);
                p.line_segment([Pos2::new(c.x + d, inner.max.y), Pos2::new(c.x + d, inner.max.y + r * 0.32)], s);
                p.line_segment([Pos2::new(inner.min.x - r * 0.32, c.y + d), Pos2::new(inner.min.x, c.y + d)], s);
                p.line_segment([Pos2::new(inner.max.x, c.y + d), Pos2::new(inner.max.x + r * 0.32, c.y + d)], s);
            }
        }
        Icon::Search => {
            let sc = Pos2::new(c.x - r * 0.14, c.y - r * 0.14);
            p.circle_stroke(sc, r * 0.66, s);
            p.line_segment([Pos2::new(sc.x + r * 0.46, sc.y + r * 0.46), Pos2::new(c.x + r * 0.85, c.y + r * 0.85)], s);
        }
        Icon::Lock => {
            let body = Rect::from_center_size(Pos2::new(c.x, c.y + r * 0.25), Vec2::new(r * 1.55, r * 1.15));
            p.rect_stroke(body, CornerRadius::same(3), s, eframe::egui::StrokeKind::Middle);
            let top = Rect::from_center_size(Pos2::new(c.x, c.y - r * 0.42), Vec2::new(r * 0.9, r * 0.85));
            p.rect_stroke(top, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, s, eframe::egui::StrokeKind::Middle);
        }
        Icon::Sun => {
            p.circle_stroke(c, r * 0.45, s);
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let p1 = Pos2::new(c.x + ang.cos() * r * 0.68, c.y + ang.sin() * r * 0.68);
                let p2 = Pos2::new(c.x + ang.cos() * r * 0.96, c.y + ang.sin() * r * 0.96);
                p.line_segment([p1, p2], s);
            }
        }
        Icon::Moon => {
            p.circle_stroke(c, r * 0.72, s);
            p.circle_filled(Pos2::new(c.x + r * 0.32, c.y - r * 0.26), r * 0.56, Color32::from_rgb(245, 245, 247));
        }
        Icon::Refresh => {
            p.circle_stroke(c, r * 0.75, s);
            p.circle_filled(Pos2::new(c.x + r * 0.54, c.y - r * 0.52), 2.5, color);
        }
    }
}

pub fn draw_brand_mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), eframe::egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same((size * 0.28) as u8), Color32::from_rgb(16, 185, 129));
    let c = rect.center();
    let r = size * 0.24;
    p.circle_filled(Pos2::new(c.x - r * 0.35, c.y - r * 0.15), r * 0.88, Color32::WHITE);
    p.circle_filled(Pos2::new(c.x + r * 0.48, c.y + r * 0.28), r * 0.64, Color32::from_rgba_unmultiplied(255, 255, 255, 210));
}
