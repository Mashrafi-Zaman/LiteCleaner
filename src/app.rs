//! Main LiteCleaner shell styled with Material 3 Expressive (matching nacodex-rust's
//! Roboto typography, accent colors, animated pills, and floating toasts) while keeping
//! LiteCleaner's exact layout.

use egui::{Color32, ColorImage, Layout, Rounding, Stroke, TextureHandle, Vec2};

use crate::cleaner::{build_rules, default_selected_ids};
use crate::config::AppConfig;
use crate::registry::default_category_ids;
use crate::ui::clean_view::CleanViewState;
use crate::ui::icons::{
    draw_broom_icon, draw_monitor_icon, draw_moon_icon, draw_registry_icon, draw_sun_icon,
    draw_uninstall_icon, IconCache, APP_ICON_RGBA, APP_ICON_SIZE,
};
use crate::ui::registry_view::RegistryViewState;
use crate::ui::toast::ToastManager;
use crate::ui::uninstall_view::UninstallViewState;
use crate::ui::{
    body_text, color_lerp, display_text, font_medium, hand_on_hover, install_fonts,
    m3_vertical_theme_selector, palette, sync_theme, Palette,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTool {
    CustomClean,
    Uninstall,
    Registry,
}

pub struct LiteCleanerApp {
    active_tool: ActiveTool,
    config: AppConfig,
    logo_tex: TextureHandle,
    icons: IconCache,
    clean_view: CleanViewState,
    uninstall_view: UninstallViewState,
    registry_view: RegistryViewState,
    toasts: ToastManager,
    toast_buf: Option<(String, bool)>,
}

impl LiteCleanerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fonts(&cc.egui_ctx);

        let rules = build_rules();
        let mut config = AppConfig::load();
        if !config.initialized {
            config.clean_selected = default_selected_ids(&rules);
            config.registry_categories = default_category_ids();
            config.config_version = 2;
            config.initialized = true;
            config.save();
        } else if config.config_version < 2 {
            for id in default_selected_ids(&rules) {
                config.clean_selected.insert(id);
            }
            for id in default_category_ids() {
                config.registry_categories.insert(id);
            }
            config.config_version = 2;
            config.save();
        }

        sync_theme(&cc.egui_ctx, config.theme_mode);

        let img = ColorImage::from_rgba_unmultiplied(
            [APP_ICON_SIZE as usize, APP_ICON_SIZE as usize],
            APP_ICON_RGBA,
        );
        let logo_tex = cc
            .egui_ctx
            .load_texture("litecleaner_logo", img, egui::TextureOptions::LINEAR);

        Self {
            active_tool: ActiveTool::CustomClean,
            config,
            logo_tex,
            icons: IconCache::new(),
            clean_view: CleanViewState::new(rules),
            uninstall_view: UninstallViewState::new(),
            registry_view: RegistryViewState::new(),
            toasts: ToastManager::default(),
            toast_buf: None,
        }
    }
}

impl eframe::App for LiteCleanerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.icons.reset_frame_budget();
        self.clean_view.poll(ctx);
        self.uninstall_view.poll(ctx, &mut self.toast_buf);
        if self.uninstall_view.rules_dirty {
            self.uninstall_view.rules_dirty = false;
            self.clean_view.refresh_rules();
        }
        self.registry_view.poll(ctx);

        let p = sync_theme(ctx, self.config.theme_mode);

        let prev_active = self.active_tool;
        // 1. M3 Expressive Navigation Rail (exact same left layout)
        egui::SidePanel::left("nav_rail")
            .exact_width(116.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::symmetric(0.0, 14.0)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Image::new(&self.logo_tex).fit_to_exact_size(Vec2::new(40.0, 40.0)),
                    );
                    ui.add_space(6.0);
                    ui.label(display_text("LiteCleaner", 13.5, p.on_surface));
                });
                ui.add_space(18.0);

                rail_button(
                    ui,
                    &mut self.active_tool,
                    ActiveTool::CustomClean,
                    "Custom Clean",
                    p,
                    |ui, color| draw_broom_icon(ui, 23.0, color),
                );
                if prev_active != ActiveTool::CustomClean
                    && self.active_tool == ActiveTool::CustomClean
                {
                    self.clean_view.refresh_rules();
                }
                ui.add_space(4.0);
                rail_button(
                    ui,
                    &mut self.active_tool,
                    ActiveTool::Uninstall,
                    "Uninstall",
                    p,
                    |ui, color| draw_uninstall_icon(ui, 23.0, color),
                );
                ui.add_space(4.0);
                rail_button(
                    ui,
                    &mut self.active_tool,
                    ActiveTool::Registry,
                    "Registry",
                    p,
                    |ui, color| draw_registry_icon(ui, 23.0, color),
                );

                // Push vertical animated theme switcher + v1.0.0 to bottom
                let footer_h = 120.0;
                let remaining = ui.available_height();
                if remaining > footer_h + 12.0 {
                    ui.add_space(remaining - footer_h);
                } else {
                    ui.add_space(12.0);
                }

                ui.horizontal(|ui| {
                    ui.add_space(11.0);
                    if m3_vertical_theme_selector(
                        ui,
                        &mut self.config.theme_mode,
                        |ui, c| draw_sun_icon(ui, 13.0, c),
                        |ui, c, cut| draw_moon_icon(ui, 13.0, c, cut),
                        |ui, c| draw_monitor_icon(ui, 13.0, c),
                    ) {
                        self.config.save();
                        sync_theme(ctx, self.config.theme_mode);
                    }
                });

                ui.add_space(8.0);
                ui.vertical_centered(|ui| {
                    ui.label(body_text("v1.0.0", 11.0, p.on_surface_variant));
                });
            });

        // 2. M3 Expressive Top Header Band (exact same layout)
        egui::TopBottomPanel::top("header_bar")
            .min_height(60.0)
            .frame(
                egui::Frame::none()
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::symmetric(18.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (title, subtitle, icon_bg, icon_fg) = match self.active_tool {
                        ActiveTool::CustomClean => (
                            "Custom Clean",
                            "Remove temporary files, caches, and selected history",
                            p.primary_container,
                            p.on_primary_container,
                        ),
                        ActiveTool::Uninstall => (
                            "Uninstall",
                            "Uninstall, repair, rename, or remove installed program entries",
                            p.primary_container,
                            p.on_primary_container,
                        ),
                        ActiveTool::Registry => (
                            "Registry Cleaner",
                            "Scan and safely fix invalid registry references with .reg backup",
                            p.primary_container,
                            p.on_primary_container,
                        ),
                    };

                    // Rounded M3 Expressive icon chip in header
                    let (chip_r, _) = ui.allocate_exact_size(Vec2::new(36.0, 36.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(chip_r, Rounding::same(12.0), icon_bg);
                    let mut chip_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(chip_r)
                            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                    );
                    match self.active_tool {
                        ActiveTool::CustomClean => draw_broom_icon(&mut chip_ui, 20.0, icon_fg),
                        ActiveTool::Uninstall => draw_uninstall_icon(&mut chip_ui, 20.0, icon_fg),
                        ActiveTool::Registry => draw_registry_icon(&mut chip_ui, 20.0, icon_fg),
                    }

                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(display_text(title, 17.5, p.on_surface));
                        ui.label(body_text(subtitle, 12.0, p.on_surface_variant));
                    });
                });
            });

        // 3. Active tool panels (layout untouched!)
        match self.active_tool {
            ActiveTool::CustomClean => {
                self.clean_view
                    .show_bottom_bar(ctx, &mut self.config, p);
                self.clean_view
                    .show_left_panel(ctx, &mut self.config, &mut self.icons, p);
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(p.surface)
                            .inner_margin(egui::Margin::same(14.0)),
                    )
                    .show(ctx, |ui| {
                        self.clean_view
                            .show_main_panel(ui, &mut self.config, &mut self.icons, p);
                    });
            }
            ActiveTool::Uninstall => {
                self.uninstall_view
                    .show_bottom_bar(ctx, &mut self.toast_buf, p);
                self.uninstall_view
                    .show_right_actions(ctx, &mut self.toast_buf, p);
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(p.surface)
                            .inner_margin(egui::Margin::same(12.0)),
                    )
                    .show(ctx, |ui| {
                        self.uninstall_view.show_main_panel(
                            ui,
                            &mut self.config,
                            &mut self.toast_buf,
                            &mut self.icons,
                            p,
                        );
                    });
            }
            ActiveTool::Registry => {
                self.registry_view
                    .show_bottom_bar(ctx, &self.config, &mut self.toast_buf, p);
                self.registry_view
                    .show_left_panel(ctx, &mut self.config, &mut self.icons, p);
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::none()
                            .fill(p.surface)
                            .inner_margin(egui::Margin::same(12.0)),
                    )
                    .show(ctx, |ui| {
                        self.registry_view.show_main_panel(
                            ui,
                            &mut self.config,
                            &mut self.toast_buf,
                            p,
                        );
                    });
            }
        }

        // Convert any toast emitted during this frame into animated floating M3 pill toast
        if let Some((msg, is_err)) = self.toast_buf.take() {
            self.toasts.push_result(msg, is_err);
        }
        self.toasts.render(ctx);
        let _ = palette;
    }
}

/// Animated Material 3 Expressive Navigation Rail destination item.
fn rail_button(
    ui: &mut egui::Ui,
    active: &mut ActiveTool,
    target: ActiveTool,
    label: &str,
    p: Palette,
    draw_icon: impl FnOnce(&mut egui::Ui, Color32),
) {
    let selected = *active == target;
    let width = ui.available_width();
    let height = 64.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click());
    hand_on_hover(&resp);

    let sel_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("rail_sel"), selected, 0.16);
    let hov_t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("rail_hov"), resp.hovered(), 0.10);

    // M3 Expressive pill indicator morphing horizontally around the icon
    let pill_w = 52.0 + 14.0 * sel_t + 6.0 * hov_t * (1.0 - sel_t);
    let pill_h = 32.0;
    let pill_r = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 22.0),
        Vec2::new(pill_w, pill_h),
    );
    let pill_hover = color_lerp(Color32::TRANSPARENT, p.surface_container_highest, hov_t * 0.7);
    let pill_fill = color_lerp(pill_hover, p.primary_container, sel_t);
    ui.painter()
        .rect_filled(pill_r, Rounding::same(pill_h * 0.5), pill_fill);

    let icon_col = color_lerp(p.on_surface_variant, p.on_primary_container, sel_t);
    let label_col = color_lerp(p.on_surface_variant, p.on_surface, sel_t);

    let mut icon_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(pill_r)
            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    draw_icon(&mut icon_ui, icon_col);

    ui.painter().text(
        egui::pos2(rect.center().x, rect.top() + 48.0),
        egui::Align2::CENTER_CENTER,
        label,
        font_medium(11.5),
        label_col,
    );

    if resp.clicked() {
        *active = target;
    }
}
