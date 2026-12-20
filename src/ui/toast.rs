//! Animated floating Material 3 Expressive pill toast overlay (adapted from nacodex-rust).

use std::time::{Duration, Instant};

use egui::{Align2, Color32, Pos2, Rounding, Sense, Stroke, Vec2};

use crate::ui::{font_bold, font_medium, font_regular, palette};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct ToastItem {
    pub title: String,
    pub description: Option<String>,
    pub kind: ToastKind,
    pub created_at: Instant,
    pub expires_at: Instant,
}

#[derive(Default)]
pub struct ToastManager {
    pub items: Vec<ToastItem>,
}

impl ToastManager {
    pub fn push(&mut self, title: impl Into<String>, description: Option<String>, kind: ToastKind) {
        let now = Instant::now();
        self.items.push(ToastItem {
            title: title.into(),
            description,
            kind,
            created_at: now,
            expires_at: now + Duration::from_secs(3),
        });
    }

    pub fn push_result(&mut self, msg: impl Into<String>, is_err: bool) {
        self.push(
            msg,
            None,
            if is_err {
                ToastKind::Error
            } else {
                ToastKind::Success
            },
        );
    }

    pub fn render(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.items.retain(|t| t.expires_at > now);
        if self.items.is_empty() {
            return;
        }

        let mut animating = false;
        for t in &self.items {
            let age = now.duration_since(t.created_at).as_secs_f32();
            let rem = t.expires_at.saturating_duration_since(now).as_secs_f32();
            if age < 0.22 || rem < 0.25 {
                animating = true;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(if animating { 16 } else { 100 }));

        let p = palette();
        egui::Area::new(egui::Id::new("toast_overlay"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 10.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                let max_pill_w = (ctx.screen_rect().width() - 48.0).max(260.0);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for toast in &self.items {
                        let age = now.duration_since(toast.created_at).as_secs_f32();
                        let rem = toast.expires_at.saturating_duration_since(now).as_secs_f32();
                        let enter_t = (age / 0.18).clamp(0.0, 1.0);
                        let exit_t = (rem / 0.22).clamp(0.0, 1.0);
                        let alpha = enter_t.min(exit_t);
                        let ease = 1.0 - (1.0 - enter_t).powi(3);
                        let with_a = |c: Color32| {
                            Color32::from_rgba_unmultiplied(
                                c.r(),
                                c.g(),
                                c.b(),
                                (c.a() as f32 * alpha) as u8,
                            )
                        };

                        let (fill, border, badge_bg, badge_fg, badge_txt) = match toast.kind {
                            ToastKind::Success => (
                                p.surface_container_high,
                                p.outline_variant,
                                p.success,
                                if p.is_dark {
                                    Color32::from_rgb(10, 24, 18)
                                } else {
                                    Color32::WHITE
                                },
                                "OK",
                            ),
                            ToastKind::Error => (
                                p.error_container,
                                p.danger,
                                p.danger,
                                Color32::WHITE,
                                "!",
                            ),
                            ToastKind::Info => (
                                p.surface_container_high,
                                p.outline_variant,
                                p.primary_container,
                                p.on_primary_container,
                                "i",
                            ),
                        };

                        let pad_x = 14.0;
                        let badge_sz = 22.0;
                        let gap_x = 10.0;
                        let pill_h = 38.0;
                        let max_text_w = (max_pill_w - pad_x * 2.0 - badge_sz - gap_x - 4.0).max(120.0);
                        let title_galley = ui.painter().layout(
                            toast.title.clone(),
                            font_medium(12.5),
                            with_a(p.on_surface),
                            max_text_w,
                        );
                        let desc_part = toast.description.as_deref().filter(|d| !d.is_empty());
                        let desc_galley = desc_part.map(|d| {
                            ui.painter().layout_no_wrap(
                                format!("  —  {d}"),
                                font_regular(12.0),
                                with_a(p.on_surface_variant),
                            )
                        });
                        let text_w = title_galley.size().x
                            + desc_galley.as_ref().map_or(0.0, |g| g.size().x);

                        let actual_pill_h = (title_galley.size().y + 18.0).max(pill_h);
                        let pill_w = (pad_x + badge_sz + gap_x + text_w + pad_x + 4.0).min(max_pill_w);

                        let (alloc_r, _) =
                            ui.allocate_exact_size(Vec2::new(pill_w, actual_pill_h), Sense::hover());
                        let pill_r = alloc_r.translate(Vec2::new(0.0, (1.0 - ease) * -8.0));

                        ui.painter().rect(
                            pill_r,
                            Rounding::same((actual_pill_h * 0.5).min(20.0)),
                            with_a(fill),
                            Stroke::new(1.0_f32, with_a(border)),
                        );

                        let badge_center =
                            Pos2::new(pill_r.left() + pad_x + badge_sz * 0.5, pill_r.center().y);
                        ui.painter()
                            .circle_filled(badge_center, badge_sz * 0.5, with_a(badge_bg));
                        ui.painter().text(
                            badge_center,
                            Align2::CENTER_CENTER,
                            badge_txt,
                            font_bold(10.5),
                            with_a(badge_fg),
                        );

                        let text_x = pill_r.left() + pad_x + badge_sz + gap_x;
                        let cy = pill_r.center().y;
                        let title_pos = Pos2::new(text_x, cy - title_galley.size().y * 0.5);
                        ui.painter()
                            .galley(title_pos, title_galley, with_a(p.on_surface));
                        if let Some(dg) = desc_galley {
                            let desc_x = text_x + text_w - dg.size().x;
                            let desc_pos = Pos2::new(desc_x, cy - dg.size().y * 0.5);
                            ui.painter()
                                .galley(desc_pos, dg, with_a(p.on_surface_variant));
                        }
                    }
                });
            });
    }
}
