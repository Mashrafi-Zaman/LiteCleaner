//! Custom Clean view with Material 3 Expressive styling (exact same layout).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Receiver;
use egui::{Align, Layout, Rounding, ScrollArea, Stroke, Ui, Vec2};

use crate::cleaner::{
    grouped_rules, running_apps_for_rules, spawn_clean_job, CleanOptions, CleanProgress, CleanRule,
    CleanSummary, CleanTab, RunningAppConflict,
};
use crate::config::AppConfig;
use crate::format::{format_bytes, format_count};
use crate::ui::icons::IconCache;
use crate::ui::{
    body_text, display_text, m3_badge, m3_danger_button, m3_filled_button, m3_outlined_button,
    m3_secondary_button, m3_segmented_pill, m3_success_button, medium_text, modal_backdrop,
    Palette,
};

pub struct CleanViewState {
    pub rules: Vec<CleanRule>,
    pub active_tab: CleanTab,
    pub running: bool,
    pub running_is_clean: bool,
    pub progress: f32,
    pub current_label: String,
    pub summary: Option<CleanSummary>,
    pub rx: Option<Receiver<CleanProgress>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub show_confirm_clean: bool,
    pub pending_single_clean: Option<String>,
    pub show_close_prompt: bool,
    pub pending_close_apps: Vec<RunningAppConflict>,
    pub approved_close_exes: Vec<String>,
    pub pending_clean_ids: Option<std::collections::BTreeSet<String>>,
    pub show_custom_paths: bool,
    pub show_excludes: bool,
    pub show_cookies: bool,
    pub cookie_input: String,
    pub expanded_result_id: Option<String>,
}

impl CleanViewState {
    pub fn new(rules: Vec<CleanRule>) -> Self {
        Self {
            rules,
            active_tab: CleanTab::Windows,
            running: false,
            running_is_clean: false,
            progress: 0.0,
            current_label: String::new(),
            summary: None,
            rx: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            show_confirm_clean: false,
            pending_single_clean: None,
            show_close_prompt: false,
            pending_close_apps: Vec::new(),
            approved_close_exes: Vec::new(),
            pending_clean_ids: None,
            show_custom_paths: false,
            show_excludes: false,
            show_cookies: false,
            cookie_input: String::new(),
            expanded_result_id: None,
        }
    }

    pub fn refresh_rules(&mut self) {
        self.rules = crate::cleaner::build_rules();
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.as_ref() else {
            return;
        };
        let mut finished = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                CleanProgress::Step {
                    fraction,
                    current_label,
                } => {
                    self.progress = fraction;
                    self.current_label = current_label;
                }
                CleanProgress::Done(sum) => {
                    self.summary = Some(sum);
                    self.progress = 1.0;
                    self.running = false;
                    self.current_label.clear();
                    finished = true;
                }
            }
        }
        if finished {
            self.rx = None;
        } else if self.running {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn begin_clean_flow(
        &mut self,
        config: &AppConfig,
        selected: std::collections::BTreeSet<String>,
    ) {
        if !config.skip_close_prompt {
            let conflicts = running_apps_for_rules(&self.rules, &selected);
            if !conflicts.is_empty() {
                self.pending_close_apps = conflicts;
                self.approved_close_exes.clear();
                self.pending_clean_ids = Some(selected);
                self.show_close_prompt = true;
                return;
            }
        }
        self.start_job_with_ids(config, selected, true, Vec::new());
    }

    fn start_job_with_ids(
        &mut self,
        config: &AppConfig,
        selected: std::collections::BTreeSet<String>,
        delete: bool,
        close_exes: Vec<String>,
    ) {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        self.running = true;
        self.running_is_clean = delete;
        self.progress = 0.0;
        self.current_label = if delete && !close_exes.is_empty() {
            format!("Closing {} running application(s)...", close_exes.len())
        } else if delete {
            "Preparing cleanup...".to_string()
        } else {
            "Analyzing selected items...".to_string()
        };
        self.rx = Some(rx);
        self.expanded_result_id = None;
        let opts = CleanOptions {
            custom_paths: config.custom_paths.clone(),
            exclude_paths: config.exclude_paths.clone(),
            cookies_to_keep: config.cookies_to_keep.clone(),
            secure_delete: config.secure_delete,
            close_exes,
        };
        spawn_clean_job(
            self.rules.clone(),
            selected,
            opts,
            delete,
            self.cancel_flag.clone(),
            tx,
        );
    }

    pub fn show_bottom_bar(&mut self, ctx: &egui::Context, config: &mut AppConfig, p: Palette) {
        egui::TopBottomPanel::bottom("clean_bottom_bar")
            .min_height(56.0)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let selected_count = self
                        .rules
                        .iter()
                        .filter(|r| config.clean_selected.contains(r.id))
                        .count();
                    ui.label(body_text(
                        &format!("{selected_count} item(s) selected"),
                        12.5,
                        p.on_surface_variant,
                    ));
                    ui.add_space(10.0);
                    let mut secure = config.secure_delete;
                    if ui
                        .checkbox(&mut secure, body_text("Secure delete", 12.0, p.on_surface_variant))
                        .on_hover_text("Overwrite deleted files with zeros before removal (1-pass; slower, not recommended for SSDs).")
                        .changed()
                    {
                        config.secure_delete = secure;
                        config.save();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.running {
                            if ui
                                .add(m3_danger_button("Cancel", Vec2::new(104.0, 36.0), true))
                                .clicked()
                            {
                                self.cancel_flag.store(true, Ordering::Relaxed);
                            }
                        } else {
                            let can_run = selected_count > 0;
                            if ui
                                .add_enabled(
                                    can_run,
                                    m3_success_button(
                                        "Run Cleaner",
                                        Vec2::new(124.0, 36.0),
                                        can_run,
                                    ),
                                )
                                .clicked()
                            {
                                if config.skip_clean_confirm {
                                    self.begin_clean_flow(config, config.clean_selected.clone());
                                } else {
                                    self.show_confirm_clean = true;
                                }
                            }
                            ui.add_space(6.0);
                            if ui
                                .add_enabled(
                                    can_run,
                                    m3_filled_button("Analyze", Vec2::new(106.0, 36.0), can_run),
                                )
                                .clicked()
                            {
                                self.start_job_with_ids(
                                    config,
                                    config.clean_selected.clone(),
                                    false,
                                    Vec::new(),
                                );
                            }
                        }
                    });
                });
            });
    }

    pub fn show_left_panel(
        &mut self,
        ctx: &egui::Context,
        config: &mut AppConfig,
        icons: &mut IconCache,
        p: Palette,
    ) {
        egui::SidePanel::left("clean_rules_panel")
            .default_width(282.0)
            .min_width(226.0)
            .max_width(390.0)
            .resizable(true)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                // Animated M3 Expressive segmented pill tabs
                ui.horizontal(|ui| {
                    if m3_segmented_pill(ui, self.active_tab == CleanTab::Windows, "Windows", 110.0)
                    {
                        self.active_tab = CleanTab::Windows;
                    }
                    if m3_segmented_pill(
                        ui,
                        self.active_tab == CleanTab::Applications,
                        "Applications",
                        120.0,
                    ) {
                        self.active_tab = CleanTab::Applications;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.link(body_text("Select all", 12.0, p.primary)).clicked() {
                        for r in self.rules.iter().filter(|r| r.tab == self.active_tab) {
                            config.clean_selected.insert(r.id.to_string());
                        }
                        config.save();
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui.link(body_text("Clear all", 12.0, p.primary)).clicked() {
                        for r in self.rules.iter().filter(|r| r.tab == self.active_tab) {
                            config.clean_selected.remove(r.id);
                        }
                        config.save();
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui
                        .link(body_text(
                            &format!("Custom ({})", config.custom_paths.len()),
                            12.0,
                            p.primary,
                        ))
                        .on_hover_text("Add custom files or folders to clean")
                        .clicked()
                    {
                        self.show_custom_paths = true;
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui
                        .link(body_text(
                            &format!("Exclude ({})", config.exclude_paths.len()),
                            12.0,
                            p.primary,
                        ))
                        .on_hover_text("Exclude files or folders from cleaning")
                        .clicked()
                    {
                        self.show_excludes = true;
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui
                        .link(body_text(
                            &format!("Cookies ({})", config.cookies_to_keep.len()),
                            12.0,
                            p.primary,
                        ))
                        .on_hover_text("Cookies to Keep allowlist")
                        .clicked()
                    {
                        self.show_cookies = true;
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui
                        .link(body_text("Refresh", 12.0, p.primary))
                        .on_hover_text("Re-detect installed and uninstalled apps")
                        .clicked()
                    {
                        self.refresh_rules();
                    }
                });
                ui.add_space(4.0);
                ui.separator();

                let groups = grouped_rules(&self.rules, self.active_tab);
                let mut single_action: Option<(String, bool)> = None;
                ScrollArea::vertical()
                    .id_salt("clean_rules_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for (group_name, group_rules) in groups {
                            let id = ui.make_persistent_id(format!("clean_grp_{group_name}"));
                            let mut state =
                                egui::collapsing_header::CollapsingState::load_with_default_open(
                                    ui.ctx(),
                                    id,
                                    true,
                                );

                            let header_resp = ui.horizontal(|ui| {
                                let btn = crate::ui::icons::draw_chevron(
                                    ui,
                                    16.0,
                                    state.is_open(),
                                    p.on_surface_variant,
                                );
                                icons.draw_group_icon(ui, group_name);
                                let lbl = ui.add(
                                    egui::Label::new(medium_text(group_name, 13.0, p.primary))
                                        .sense(egui::Sense::click()),
                                );
                                if btn.clicked() || lbl.clicked() {
                                    state.toggle(ui);
                                }
                                if btn.hovered() || lbl.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                            });

                            state.show_body_indented(&header_resp.response, ui, |ui| {
                                for rule in group_rules {
                                    let mut checked = config.clean_selected.contains(rule.id);
                                    let txt_col = if checked {
                                        p.on_surface
                                    } else {
                                        p.on_surface_variant
                                    };
                                    let resp = ui.checkbox(
                                        &mut checked,
                                        body_text(rule.label, 12.8, txt_col),
                                    );
                                    if resp.changed() {
                                        if checked {
                                            config.clean_selected.insert(rule.id.to_string());
                                        } else {
                                            config.clean_selected.remove(rule.id);
                                        }
                                        config.save();
                                    }
                                    let rule_id = rule.id.to_string();
                                    let rule_label = rule.label;
                                    resp.context_menu(|ui| {
                                        if ui.button(format!("Analyze {rule_label}")).clicked() {
                                            single_action = Some((rule_id.clone(), false));
                                            ui.close_menu();
                                        }
                                        if ui.button(format!("Clean {rule_label}")).clicked() {
                                            single_action = Some((rule_id.clone(), true));
                                            ui.close_menu();
                                        }
                                    });
                                    let mut tip = rule.description.to_string();
                                    if let Some(caution) = rule.caution {
                                        tip.push_str(&format!("\n\nNote: {caution}"));
                                    }
                                    resp.on_hover_text(tip);
                                }
                                ui.add_space(4.0);
                            });
                        }
                    });
                if let Some((rule_id, delete)) = single_action {
                    let has_caution = self
                        .rules
                        .iter()
                        .find(|r| r.id == rule_id)
                        .and_then(|r| r.caution)
                        .is_some();
                    if delete && (has_caution || !config.skip_clean_confirm) {
                        self.pending_single_clean = Some(rule_id);
                        self.show_confirm_clean = true;
                    } else if delete {
                        let mut set = std::collections::BTreeSet::new();
                        set.insert(rule_id);
                        self.begin_clean_flow(config, set);
                    } else {
                        let mut set = std::collections::BTreeSet::new();
                        set.insert(rule_id);
                        self.start_job_with_ids(config, set, false, Vec::new());
                    }
                }
            });
    }

    pub fn show_main_panel(
        &mut self,
        ui: &mut Ui,
        config: &mut AppConfig,
        icons: &mut IconCache,
        p: Palette,
    ) {
        if self.running {
            self.show_progress_panel(ui, p);
        } else if let Some(summary) = self.summary.clone() {
            self.show_summary_panel(ui, &summary, icons, p);
        } else {
            egui::Frame::none()
                .fill(p.surface_container)
                .stroke(Stroke::new(1.0_f32, p.outline_variant))
                .rounding(Rounding::same(20.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        m3_badge(ui, "READY", p.primary);
                        ui.add_space(6.0);
                        ui.label(body_text(
                            "Select items on the left, then run Analyze or Run Cleaner.",
                            13.0,
                            p.on_surface_variant,
                        ));
                    });
                    ui.add_space(36.0);
                    ui.vertical_centered(|ui| {
                        ui.label(display_text("LiteCleaner is ready", 22.0, p.on_surface));
                        ui.add_space(6.0);
                        ui.label(body_text(
                            "Click Analyze to preview removable files safely,\nor Run Cleaner to clean the selected items.",
                            13.5,
                            p.on_surface_variant,
                        ));
                    });
                    ui.add_space(28.0);
                });
        }

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_confirm_clean = false;
            self.pending_single_clean = None;
            self.show_close_prompt = false;
            self.pending_close_apps.clear();
            self.approved_close_exes.clear();
            self.pending_clean_ids = None;
            self.show_custom_paths = false;
            self.show_excludes = false;
            self.show_cookies = false;
        }
        if self.show_confirm_clean {
            modal_backdrop(ui.ctx(), "clean_confirm_backdrop");
            egui::Window::new("Confirm Cleanup")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    ui.label(medium_text(
                        "The selected files will be permanently deleted from your PC.",
                        13.5,
                        p.on_surface,
                    ));
                    ui.add_space(8.0);
                    let mut skip = config.skip_clean_confirm;
                    if ui
                        .checkbox(&mut skip, body_text("Do not show me this message again", 12.5, p.on_surface_variant))
                        .changed()
                    {
                        config.skip_clean_confirm = skip;
                        config.save();
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_success_button("Continue", Vec2::new(108.0, 36.0), true))
                            .clicked()
                        {
                            self.show_confirm_clean = false;
                            let ids = if let Some(id) = self.pending_single_clean.take() {
                                let mut set = std::collections::BTreeSet::new();
                                set.insert(id);
                                set
                            } else {
                                config.clean_selected.clone()
                            };
                            self.begin_clean_flow(config, ids);
                        }
                        if ui
                            .add(m3_outlined_button("Cancel", Vec2::new(92.0, 36.0), true))
                            .clicked()
                        {
                            self.show_confirm_clean = false;
                            self.pending_single_clean = None;
                        }
                    });
                });
        }

        if self.show_close_prompt {
            let Some(current) = self.pending_close_apps.first().cloned() else {
                self.show_close_prompt = false;
                let exes = std::mem::take(&mut self.approved_close_exes);
                let ids = self
                    .pending_clean_ids
                    .take()
                    .unwrap_or_else(|| config.clean_selected.clone());
                self.start_job_with_ids(config, ids, true, exes);
                return;
            };
            let mut decision: Option<&'static str> = None;
            modal_backdrop(ui.ctx(), "clean_close_apps_backdrop");
            egui::Window::new("clean_close_app_dialog")
                .order(egui::Order::Foreground)
                .title_bar(false)
                .collapsible(false)
                .resizable(false)
                .fixed_size([470.0, 178.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .rounding(Rounding::same(14.0))
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(ui.ctx(), |ui| {
                    // Header bar with top-right close 'X' button (matches reference layout).
                    let bar_h = 34.0;
                    let (bar_rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), bar_h),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(
                        bar_rect,
                        Rounding {
                            nw: 14.0,
                            ne: 14.0,
                            sw: 0.0,
                            se: 0.0,
                        },
                        p.surface_container_highest,
                    );
                    let close_w = 44.0;
                    let close_rect = egui::Rect::from_min_size(
                        egui::pos2(bar_rect.right() - close_w, bar_rect.top()),
                        Vec2::new(close_w, bar_h),
                    );
                    let close_resp = ui.interact(
                        close_rect,
                        ui.id().with("close_app_dlg_x"),
                        egui::Sense::click(),
                    );
                    let close_fill = if close_resp.hovered() {
                        p.danger
                    } else {
                        egui::Color32::from_rgb(199, 64, 64)
                    };
                    ui.painter().rect_filled(
                        close_rect,
                        Rounding {
                            nw: 0.0,
                            ne: 14.0,
                            sw: 0.0,
                            se: 0.0,
                        },
                        close_fill,
                    );
                    let c = close_rect.center();
                    let arm = 4.5;
                    let x_stroke = Stroke::new(2.0_f32, egui::Color32::WHITE);
                    ui.painter()
                        .line_segment([c + Vec2::new(-arm, -arm), c + Vec2::new(arm, arm)], x_stroke);
                    ui.painter()
                        .line_segment([c + Vec2::new(arm, -arm), c + Vec2::new(-arm, arm)], x_stroke);
                    if close_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if close_resp.clicked() {
                        decision = Some("cancel");
                    }

                    // Body: two-line message on left, centered stacked Yes / No buttons on right.
                    egui::Frame::none()
                        .inner_margin(egui::Margin::symmetric(18.0, 14.0))
                        .show(ui, |ui| {
                            let row_w = ui.available_width();
                            let btn_w = 96.0;
                            let btn_h = 32.0;
                            let btn_gap = 8.0;
                            let col_gap = 16.0;
                            let text_w = (row_w - btn_w - col_gap).max(160.0);
                            let row_h = btn_h * 2.0 + btn_gap;

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(text_w, row_h),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(body_text(
                                                &format!(
                                                    "{} needs to be closed to clean the {}.",
                                                    current.display_name, current.rule_label
                                                ),
                                                13.0,
                                                p.on_surface,
                                            ))
                                            .wrap(),
                                        );
                                        ui.add_space(10.0);
                                        ui.add(
                                            egui::Label::new(body_text(
                                                &format!(
                                                    "Do you want LiteCleaner to close {}?",
                                                    current.display_name
                                                ),
                                                13.0,
                                                p.on_surface,
                                            ))
                                            .wrap(),
                                        );
                                    },
                                );
                                ui.add_space(col_gap);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(btn_w, row_h),
                                    Layout::top_down(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        if centered_dialog_button(
                                            ui,
                                            "Yes",
                                            Vec2::new(btn_w, btn_h),
                                            p.primary,
                                            p.on_primary,
                                        ) {
                                            decision = Some("yes");
                                        }
                                        ui.add_space(btn_gap);
                                        if centered_dialog_button(
                                            ui,
                                            "No",
                                            Vec2::new(btn_w, btn_h),
                                            p.secondary_container,
                                            p.on_secondary_container,
                                        ) {
                                            decision = Some("no");
                                        }
                                    },
                                );
                            });
                            ui.add_space(16.0);
                            let mut skip_close = config.skip_close_prompt;
                            if ui
                                .checkbox(
                                    &mut skip_close,
                                    body_text(
                                        "Do not show me this message again",
                                        12.3,
                                        p.on_surface_variant,
                                    ),
                                )
                                .changed()
                            {
                                config.skip_close_prompt = skip_close;
                                config.save();
                            }
                        });
                });

            if let Some(act) = decision {
                match act {
                    "cancel" => {
                        self.pending_close_apps.clear();
                        self.approved_close_exes.clear();
                        self.pending_clean_ids = None;
                        self.show_close_prompt = false;
                    }
                    "yes" | "no" => {
                        if act == "yes" {
                            self.approved_close_exes.push(current.exe_name);
                        }
                        self.pending_close_apps.remove(0);
                        if config.skip_close_prompt || self.pending_close_apps.is_empty() {
                            self.pending_close_apps.clear();
                            let exes = std::mem::take(&mut self.approved_close_exes);
                            let ids = self
                                .pending_clean_ids
                                .take()
                                .unwrap_or_else(|| config.clean_selected.clone());
                            self.show_close_prompt = false;
                            self.start_job_with_ids(config, ids, true, exes);
                        }
                    }
                    _ => {}
                }
            }
        }

        if self.show_custom_paths {
            modal_backdrop(ui.ctx(), "clean_custom_backdrop");
            egui::Window::new("Custom Files and Folders")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .default_size([520.0, 320.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    ui.label(body_text(
                        "Cleaned when 'Advanced → Custom Files and Folders' is checked.",
                        12.5,
                        p.on_surface_variant,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_secondary_button("Add Folder...", Vec2::new(112.0, 34.0), true))
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let s = dir.to_string_lossy().to_string();
                                if !config.custom_paths.contains(&s) {
                                    config.custom_paths.push(s);
                                    config
                                        .clean_selected
                                        .insert("win.adv.custom_paths".to_string());
                                    config.save();
                                }
                            }
                        }
                        if ui
                            .add(m3_secondary_button("Add File...", Vec2::new(96.0, 34.0), true))
                            .clicked()
                        {
                            if let Some(file) = rfd::FileDialog::new().pick_file() {
                                let s = file.to_string_lossy().to_string();
                                if !config.custom_paths.contains(&s) {
                                    config.custom_paths.push(s);
                                    config
                                        .clean_selected
                                        .insert("win.adv.custom_paths".to_string());
                                    config.save();
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    if config.custom_paths.is_empty() {
                        ui.label(body_text(
                            "No custom files or folders added.",
                            12.5,
                            p.on_surface_variant,
                        ));
                    } else {
                        let mut remove_idx = None;
                        ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                            for (idx, path) in config.custom_paths.iter().enumerate() {
                                egui::Frame::none()
                                    .fill(p.surface_container_high)
                                    .rounding(Rounding::same(12.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 7.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(path)
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(p.on_surface),
                                                )
                                                .truncate(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.small_button("Remove").clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(3.0);
                            }
                        });
                        if let Some(i) = remove_idx {
                            config.custom_paths.remove(i);
                            config.save();
                        }
                    }
                    ui.add_space(12.0);
                    if ui
                        .add(m3_outlined_button("Close", Vec2::new(88.0, 34.0), true))
                        .clicked()
                    {
                        self.show_custom_paths = false;
                    }
                });
        }

        if self.show_excludes {
            modal_backdrop(ui.ctx(), "clean_exclude_backdrop");
            egui::Window::new("Excluded Files and Folders")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .default_size([520.0, 320.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    ui.label(body_text(
                        "Files and folders listed here are skipped during Analyze and Run Cleaner.",
                        12.5,
                        p.on_surface_variant,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_secondary_button("Add Folder...", Vec2::new(112.0, 34.0), true))
                            .clicked()
                        {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let s = dir.to_string_lossy().to_string();
                                if !config.exclude_paths.contains(&s) {
                                    config.exclude_paths.push(s);
                                    config.save();
                                }
                            }
                        }
                        if ui
                            .add(m3_secondary_button("Add File...", Vec2::new(96.0, 34.0), true))
                            .clicked()
                        {
                            if let Some(file) = rfd::FileDialog::new().pick_file() {
                                let s = file.to_string_lossy().to_string();
                                if !config.exclude_paths.contains(&s) {
                                    config.exclude_paths.push(s);
                                    config.save();
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    if config.exclude_paths.is_empty() {
                        ui.label(body_text("No excluded paths.", 12.5, p.on_surface_variant));
                    } else {
                        let mut remove_idx = None;
                        ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                            for (idx, path) in config.exclude_paths.iter().enumerate() {
                                egui::Frame::none()
                                    .fill(p.surface_container_high)
                                    .rounding(Rounding::same(12.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 7.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(path)
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(p.on_surface),
                                                )
                                                .truncate(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.small_button("Remove").clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(3.0);
                            }
                        });
                        if let Some(i) = remove_idx {
                            config.exclude_paths.remove(i);
                            config.save();
                        }
                    }
                    ui.add_space(12.0);
                    if ui
                        .add(m3_outlined_button("Close", Vec2::new(88.0, 34.0), true))
                        .clicked()
                    {
                        self.show_excludes = false;
                    }
                });
        }

        if self.show_cookies {
            modal_backdrop(ui.ctx(), "clean_cookies_backdrop");
            egui::Window::new("Cookies to Keep")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .default_size([480.0, 320.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    ui.label(body_text(
                        "When any domain is listed here, browser cookie databases are safely preserved so your saved logins aren't wiped.",
                        12.0,
                        p.on_surface_variant,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.cookie_input)
                                .hint_text("e.g. google.com")
                                .desired_width(260.0),
                        );
                        let enter_pressed =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui
                            .add(m3_secondary_button("Add", Vec2::new(72.0, 32.0), true))
                            .clicked()
                            || enter_pressed
                        {
                            let d = self.cookie_input.trim().to_ascii_lowercase();
                            if !d.is_empty() && !config.cookies_to_keep.contains(&d) {
                                config.cookies_to_keep.push(d);
                                config.save();
                                self.cookie_input.clear();
                            }
                        }
                    });
                    ui.add_space(8.0);
                    if config.cookies_to_keep.is_empty() {
                        ui.label(body_text("No protected domains.", 12.5, p.on_surface_variant));
                    } else {
                        let mut remove_idx = None;
                        ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for (idx, dom) in config.cookies_to_keep.iter().enumerate() {
                                egui::Frame::none()
                                    .fill(p.surface_container_high)
                                    .rounding(Rounding::same(12.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(body_text(dom, 12.5, p.on_surface));
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui.small_button("Remove").clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(3.0);
                            }
                        });
                        if let Some(i) = remove_idx {
                            config.cookies_to_keep.remove(i);
                            config.save();
                        }
                    }
                    ui.add_space(12.0);
                    if ui
                        .add(m3_outlined_button("Close", Vec2::new(88.0, 34.0), true))
                        .clicked()
                    {
                        self.show_cookies = false;
                    }
                });
        }
    }

    fn show_progress_panel(&self, ui: &mut Ui, p: Palette) {
        let (title, fill) = if self.running_is_clean {
            ("CLEANING IN PROGRESS", p.success)
        } else {
            ("ANALYZING SYSTEM", p.primary)
        };
        let anim_prog = ui.ctx().animate_value_with_time(
            ui.make_persistent_id("clean_prog_anim"),
            self.progress,
            0.18,
        );
        egui::Frame::none()
            .fill(p.surface_container)
            .stroke(Stroke::new(1.0_f32, p.outline_variant))
            .rounding(Rounding::same(20.0))
            .inner_margin(egui::Margin::same(22.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(display_text(title, 16.0, p.on_surface));
                ui.add_space(12.0);
                // Chunky M3 Expressive rounded progress track
                let w = ui.available_width();
                let (track_r, _) = ui.allocate_exact_size(Vec2::new(w, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    track_r,
                    Rounding::same(7.0),
                    p.surface_container_highest,
                );
                let fill_w = (w * anim_prog.clamp(0.0, 1.0)).max(if anim_prog > 0.01 { 14.0 } else { 0.0 });
                if fill_w > 0.0 {
                    let fr = egui::Rect::from_min_size(track_r.min, Vec2::new(fill_w, 14.0));
                    ui.painter().rect_filled(fr, Rounding::same(7.0), fill);
                }
                ui.add_space(8.0);
                let pct = (self.progress * 100.0).round() as u32;
                ui.label(body_text(
                    &format!("{pct}%  —  {}", self.current_label),
                    12.5,
                    p.on_surface_variant,
                ));
            });
    }

    fn show_summary_panel(
        &mut self,
        ui: &mut Ui,
        summary: &CleanSummary,
        icons: &mut IconCache,
        p: Palette,
    ) {
        let (heading, color) = if summary.cancelled {
            ("CANCELLED", p.warning)
        } else if summary.is_clean_run {
            ("CLEANING COMPLETE", p.success)
        } else {
            ("ANALYSIS COMPLETE", p.primary)
        };

        egui::Frame::none()
            .fill(p.surface_container)
            .stroke(Stroke::new(1.0_f32, p.outline_variant))
            .rounding(Rounding::same(20.0))
            .inner_margin(egui::Margin::same(18.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    m3_badge(ui, heading, color);
                    ui.add_space(6.0);
                    ui.label(body_text(
                        &format!("{:.2} secs", summary.elapsed_ms as f64 / 1000.0),
                        12.0,
                        p.on_surface_variant,
                    ));
                });
                ui.add_space(6.0);
                let verb = if summary.is_clean_run {
                    "removed"
                } else {
                    "to be removed"
                };
                ui.label(display_text(
                    &format!(
                        "{} {verb} ({} items)",
                        format_bytes(summary.total_bytes),
                        format_count(summary.total_items)
                    ),
                    20.0,
                    p.on_surface,
                ));
                if summary.total_skipped > 0 {
                    ui.label(body_text(
                        &format!(
                            "{} locked or protected item(s) skipped.",
                            format_count(summary.total_skipped)
                        ),
                        12.0,
                        p.warning,
                    ));
                }
            });

        ui.add_space(10.0);

        if summary.results.is_empty() {
            ui.label(body_text(
                "No temporary files found for the selected items.",
                13.0,
                p.on_surface_variant,
            ));
            return;
        }

        ScrollArea::vertical()
            .id_salt("clean_results_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for res in &summary.results {
                    let is_expanded = self.expanded_result_id.as_deref() == Some(&res.id);
                    egui::Frame::none()
                        .fill(p.surface_container)
                        .stroke(Stroke::new(1.0_f32, p.outline_variant))
                        .rounding(Rounding::same(14.0))
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                if crate::ui::icons::draw_chevron(
                                    ui,
                                    18.0,
                                    is_expanded,
                                    p.on_surface_variant,
                                )
                                .clicked()
                                {
                                    self.expanded_result_id = if is_expanded {
                                        None
                                    } else {
                                        Some(res.id.clone())
                                    };
                                }
                                icons.draw_app_rule_icon(ui, &res.group, &res.label);
                                ui.label(medium_text(
                                    &format!("{} - {}", res.group, res.label),
                                    13.0,
                                    p.on_surface,
                                ));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(body_text(
                                        &format!(
                                            "{}   ({} items)",
                                            format_bytes(res.bytes),
                                            format_count(res.items_count)
                                        ),
                                        12.0,
                                        p.on_surface_variant,
                                    ));
                                });
                            });
                            if let Some(warn) = &res.warning {
                                ui.label(body_text(warn, 11.5, p.warning));
                            }
                            if is_expanded && !res.sample_paths.is_empty() {
                                ui.separator();
                                for path in &res.sample_paths {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(path)
                                                .monospace()
                                                .size(11.0)
                                                .color(p.on_surface_variant),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(path);
                                }
                            }
                        });
                    ui.add_space(5.0);
                }
            });
    }
}

fn centered_dialog_button(
    ui: &mut Ui,
    label: &str,
    size: Vec2,
    fill: egui::Color32,
    fg: egui::Color32,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    crate::ui::hand_on_hover(&resp);
    let bg = if resp.is_pointer_button_down_on() {
        fill.linear_multiply(0.88)
    } else if resp.hovered() {
        crate::ui::color_lerp(fill, egui::Color32::WHITE, 0.08)
    } else {
        fill
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(size.y * 0.5), bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        crate::ui::font_medium(13.0),
        fg,
    );
    resp.clicked()
}
