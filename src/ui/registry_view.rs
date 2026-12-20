//! Registry Cleaner view with Material 3 Expressive styling (exact same layout).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Local;
use crossbeam_channel::Receiver;
use egui::{Align, Layout, Rounding, ScrollArea, Stroke, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

use crate::config::AppConfig;
use crate::registry::{
    all_categories, backup_issues_to_reg, fix_issues, spawn_registry_scan, RegCategory,
    RegistryIssue, RegistryProgress,
};
use crate::ui::icons::IconCache;
use crate::ui::{
    body_text, display_text, m3_badge, m3_danger_button, m3_filled_button, m3_outlined_button,
    m3_secondary_button, m3_success_button, medium_text, modal_backdrop, Palette,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegSortCol {
    Problem,
    Data,
    Key,
}

pub struct RegistryViewState {
    pub categories: Vec<RegCategory>,
    pub issues: Vec<RegistryIssue>,
    pub scanning: bool,
    pub progress: f32,
    pub status_text: String,
    pub rx: Option<Receiver<RegistryProgress>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub selected_row: Option<usize>,
    pub show_review_modal: bool,
    pub show_exclusions_modal: bool,
    pub notice: Option<(String, bool)>,
    sort_col: Option<RegSortCol>,
    sort_asc: bool,
}

impl RegistryViewState {
    pub fn new() -> Self {
        Self {
            categories: all_categories(),
            issues: Vec::new(),
            scanning: false,
            progress: 0.0,
            status_text: "Ready to scan.".to_string(),
            rx: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            selected_row: None,
            show_review_modal: false,
            show_exclusions_modal: false,
            notice: None,
            sort_col: None,
            sort_asc: true,
        }
    }

    fn apply_sort(&mut self) {
        let Some(col) = self.sort_col else { return };
        let asc = self.sort_asc;
        self.issues.sort_by(|a, b| {
            let ord = match col {
                RegSortCol::Problem => a.problem.to_ascii_lowercase().cmp(&b.problem.to_ascii_lowercase()),
                RegSortCol::Data => a.data.to_ascii_lowercase().cmp(&b.data.to_ascii_lowercase()),
                RegSortCol::Key => a.display_key().to_ascii_lowercase().cmp(&b.display_key().to_ascii_lowercase()),
            };
            if asc { ord } else { ord.reverse() }
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.as_ref() else {
            return;
        };
        let mut done = false;
        for _ in 0..250 {
            match rx.try_recv() {
                Ok(RegistryProgress::Status { fraction, text }) => {
                    self.progress = fraction;
                    self.status_text = text;
                }
                Ok(RegistryProgress::IssueFound(issue)) => {
                    self.issues.push(issue);
                }
                Ok(RegistryProgress::Done {
                    total,
                    elapsed_ms,
                    cancelled,
                }) => {
                    self.scanning = false;
                    self.progress = 1.0;
                    self.status_text = if cancelled {
                        format!("Scan cancelled. Found {total} issue(s).")
                    } else if total == 0 {
                        format!(
                            "No issues were found ({:.2} secs).",
                            elapsed_ms as f64 / 1000.0
                        )
                    } else {
                        format!(
                            "Found {total} issue(s) ({:.2} secs).",
                            elapsed_ms as f64 / 1000.0
                        )
                    };
                    done = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if done {
            self.apply_sort();
            self.rx = None;
        } else if self.scanning {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn start_scan(&mut self, config: &AppConfig) {
        self.issues.clear();
        self.selected_row = None;
        self.notice = None;
        self.scanning = true;
        self.progress = 0.0;
        self.status_text = "Starting registry scan...".to_string();
        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        self.rx = Some(rx);
        spawn_registry_scan(
            config.registry_categories.clone(),
            config.registry_exclusions.clone(),
            self.cancel_flag.clone(),
            tx,
        );
    }

    pub fn show_bottom_bar(
        &mut self,
        ctx: &egui::Context,
        config: &AppConfig,
        p: Palette,
    ) {
        let selected_count = self.issues.iter().filter(|i| i.selected).count();
        egui::TopBottomPanel::bottom("registry_bottom_bar")
            .min_height(56.0)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.scanning {
                        if ui
                            .add(m3_danger_button("Stop Scan", Vec2::new(112.0, 36.0), true))
                            .clicked()
                        {
                            self.cancel_flag.store(true, Ordering::Relaxed);
                        }
                    } else {
                        let can_scan = !config.registry_categories.is_empty();
                        if ui
                            .add_enabled(
                                can_scan,
                                m3_filled_button(
                                    "Scan for Issues",
                                    Vec2::new(136.0, 36.0),
                                    can_scan,
                                ),
                            )
                            .clicked()
                        {
                            self.start_scan(config);
                        }
                    }
                    ui.add_space(10.0);
                    ui.label(body_text(
                        &format!("{selected_count} issue(s) selected"),
                        12.5,
                        p.on_surface_variant,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_fix = !self.scanning && selected_count > 0;
                        if ui
                            .add_enabled(
                                can_fix,
                                m3_success_button(
                                    "Review selected issues...",
                                    Vec2::new(190.0, 36.0),
                                    can_fix,
                                ),
                            )
                            .clicked()
                        {
                            self.show_review_modal = true;
                        }
                        ui.add_space(6.0);
                        let can_export = !self.issues.is_empty();
                        if ui
                            .add_enabled(
                                can_export,
                                m3_outlined_button(
                                    "Save to text file...",
                                    Vec2::new(146.0, 36.0),
                                    can_export,
                                ),
                            )
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name("registry_issues.txt")
                                .add_filter("Text File", &["txt"])
                                .add_filter("CSV File", &["csv"])
                                .save_file()
                            {
                                let is_csv = path
                                    .extension()
                                    .map(|e| e.eq_ignore_ascii_case("csv"))
                                    .unwrap_or(false);
                                let mut out = String::new();
                                if is_csv {
                                    out.push_str("Problem,Data,Registry Key\r\n");
                                    for it in &self.issues {
                                        let clean = |s: &str| s.replace(['\r', '\n', '\t'], " ").replace('"', "\"\"");
                                        out.push_str(&format!(
                                            "\"{}\",\"{}\",\"{}\"\r\n",
                                            clean(&it.problem),
                                            clean(&it.data),
                                            clean(&it.display_key()),
                                        ));
                                    }
                                } else {
                                    out.push_str("Problem\tData\tRegistry Key\r\n");
                                    for it in &self.issues {
                                        let clean = |s: &str| s.replace(['\r', '\n', '\t'], " ");
                                        out.push_str(&format!(
                                            "{}\t{}\t{}\r\n",
                                            clean(&it.problem),
                                            clean(&it.data),
                                            clean(&it.display_key()),
                                        ));
                                    }
                                }
                                match std::fs::write(&path, out) {
                                    Ok(()) => {
                                        self.notice = Some((
                                            format!("Exported {} registry issue(s).", self.issues.len()),
                                            false,
                                        ))
                                    }
                                    Err(e) => self.notice = Some((format!("Export failed: {e}"), true)),
                                }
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
        egui::SidePanel::left("reg_categories_panel")
            .default_width(256.0)
            .min_width(210.0)
            .max_width(340.0)
            .resizable(true)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                ui.label(medium_text("Registry Integrity", 14.0, p.on_surface));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.link(body_text("All", 12.0, p.primary)).clicked() {
                        for c in &self.categories {
                            config.registry_categories.insert(c.id.to_string());
                        }
                        config.save();
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui.link(body_text("None", 12.0, p.primary)).clicked() {
                        config.registry_categories.clear();
                        config.save();
                    }
                    ui.label(body_text("•", 12.0, p.on_surface_variant));
                    if ui
                        .link(body_text(
                            &format!("Excluded ({})", config.registry_exclusions.len()),
                            12.0,
                            p.primary,
                        ))
                        .clicked()
                    {
                        self.show_exclusions_modal = true;
                    }
                });
                ui.add_space(4.0);
                ui.separator();

                ScrollArea::vertical()
                    .id_salt("reg_cat_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for cat in &self.categories {
                            ui.horizontal(|ui| {
                                let mut checked = config.registry_categories.contains(cat.id);
                                if ui.checkbox(&mut checked, "").changed() {
                                    if checked {
                                        config.registry_categories.insert(cat.id.to_string());
                                    } else {
                                        config.registry_categories.remove(cat.id);
                                    }
                                    config.save();
                                }
                                icons.draw_registry_cat_icon(ui, cat.id);
                                let col = if checked {
                                    p.on_surface
                                } else {
                                    p.on_surface_variant
                                };
                                let lbl = ui
                                    .add(
                                        egui::Label::new(body_text(cat.label, 12.8, col))
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(cat.description);
                                if lbl.clicked() {
                                    if checked {
                                        config.registry_categories.remove(cat.id);
                                    } else {
                                        config.registry_categories.insert(cat.id.to_string());
                                    }
                                    config.save();
                                }
                            });
                        }
                    });
            });
    }

    pub fn show_main_panel(
        &mut self,
        ui: &mut Ui,
        config: &mut AppConfig,
        p: Palette,
    ) {
        ui.horizontal_wrapped(|ui| {
            if self.scanning {
                let anim_prog = ui.ctx().animate_value_with_time(
                    ui.make_persistent_id("reg_prog_anim"),
                    self.progress,
                    0.18,
                );
                let (track_r, _) =
                    ui.allocate_exact_size(Vec2::new(160.0, 12.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    track_r,
                    Rounding::same(6.0),
                    p.surface_container_highest,
                );
                let fw = (160.0 * anim_prog.clamp(0.0, 1.0)).max(12.0);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(track_r.min, Vec2::new(fw, 12.0)),
                    Rounding::same(6.0),
                    p.primary,
                );
            } else if self.issues.is_empty() {
                m3_badge(ui, "READY", p.primary);
            } else {
                m3_badge(ui, &format!("{} ISSUES", self.issues.len()), p.warning);
            }
            ui.label(body_text(&self.status_text, 12.5, p.on_surface_variant));
            if !self.issues.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_excl = self.selected_row.is_some();
                    if ui
                        .add_enabled(
                            can_excl,
                            m3_secondary_button("Exclude", Vec2::new(76.0, 30.0), can_excl),
                        )
                        .clicked()
                    {
                        if let Some(idx) = self.selected_row {
                            if idx < self.issues.len() {
                                let excl = self.issues.remove(idx).exclusion_id();
                                config.add_exclusion(excl);
                                self.selected_row = None;
                                self.notice = Some(("Added item to exclusions.".to_string(), false));
                            }
                        }
                    }
                    if ui.link(body_text("Deselect all", 12.0, p.primary)).clicked() {
                        for i in &mut self.issues {
                            i.selected = false;
                        }
                    }
                    if ui.link(body_text("Select all", 12.0, p.primary)).clicked() {
                        for i in &mut self.issues {
                            i.selected = true;
                        }
                    }
                });
            }
        });

        ui.add_space(6.0);

        let avail_w = ui.available_width();
        let notice_reserve_h = self
            .notice
            .as_ref()
            .map(|(msg, _)| {
                let inner_w = (avail_w - 28.0).max(200.0);
                let badge_w = 56.0;
                let btn_w = 72.0;
                let text_max_w = (inner_w - badge_w - btn_w - 24.0).max(120.0);
                let g = ui.painter().layout(
                    msg.clone(),
                    crate::ui::font_regular(12.8),
                    p.on_surface,
                    text_max_w,
                );
                g.size().y.max(28.0) + 22.0 + 12.0
            })
            .unwrap_or(0.0);

        if self.issues.is_empty() && !self.scanning {
            egui::Frame::none()
                .fill(p.surface_container)
                .stroke(Stroke::new(1.0_f32, p.outline_variant))
                .rounding(Rounding::same(20.0))
                .inner_margin(egui::Margin::same(32.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(display_text("No registry issues listed", 19.0, p.on_surface));
                        ui.add_space(6.0);
                        ui.label(body_text(
                            "Click Scan for Issues to inspect selected categories.\nYou can back up changes to a .reg file before fixing.",
                            13.0,
                            p.on_surface_variant,
                        ));
                    });
                });
        } else {
            let mut clicked_sort: Option<RegSortCol> = None;
            let mut ctx_action: Option<(usize, &'static str)> = None;
            let table_h = (ui.available_height() - notice_reserve_h).max(140.0);
            let max_scroll_h = (table_h - 44.0).max(90.0);
            egui::Frame::none()
                .fill(p.surface_container)
                .stroke(Stroke::new(1.0_f32, p.outline_variant))
                .rounding(Rounding::same(16.0))
                .inner_margin(egui::Margin::same(8.0))
                .show(ui, |ui| {
                    TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .max_scroll_height(max_scroll_h)
                        .cell_layout(Layout::left_to_right(Align::Center))
                        .column(Column::exact(30.0))
                        .column(Column::initial(190.0).at_least(110.0).resizable(true).clip(true))
                        .column(Column::initial(220.0).at_least(110.0).resizable(true).clip(true))
                        .column(Column::remainder().at_least(160.0).clip(true))
                        .header(26.0, |mut header| {
                            header.col(|ui| {
                                ui.painter().rect_filled(ui.max_rect(), Rounding::ZERO, p.surface_container);
                            });
                            for (label, col) in [
                                ("Problem", RegSortCol::Problem),
                                ("Data", RegSortCol::Data),
                                ("Registry Key", RegSortCol::Key),
                            ] {
                                header.col(|ui| {
                                    ui.painter().rect_filled(ui.max_rect(), Rounding::ZERO, p.surface_container);
                                    let active = self.sort_col == Some(col);
                                    let txt_col = if active { p.primary } else { p.on_surface };
                                    let resp = ui
                                        .horizontal(|ui| {
                                            let r = ui.add(
                                                egui::Label::new(medium_text(label, 12.5, txt_col))
                                                    .sense(egui::Sense::click()),
                                            );
                                            if active {
                                                crate::ui::icons::draw_sort_arrow(
                                                    ui,
                                                    12.0,
                                                    self.sort_asc,
                                                    p.primary,
                                                );
                                            }
                                            r
                                        })
                                        .inner;
                                    if active {
                                        let b = ui.max_rect();
                                        ui.painter().line_segment(
                                            [
                                                egui::pos2(b.left() + 2.0, b.bottom() - 1.0),
                                                egui::pos2(b.right() - 2.0, b.bottom() - 1.0),
                                            ],
                                            Stroke::new(2.0_f32, p.primary),
                                        );
                                    }
                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if resp.clicked() {
                                        clicked_sort = Some(col);
                                    }
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, self.issues.len(), |mut row| {
                                let idx = row.index();
                                let is_sel = self.selected_row == Some(idx);
                                row.set_selected(is_sel);
                                let mut clicked = false;

                                row.col(|ui| {
                                    ui.checkbox(&mut self.issues[idx].selected, "");
                                });
                                row.col(|ui| {
                                    let r = ui
                                        .add(
                                            egui::Label::new(body_text(
                                                &self.issues[idx].problem,
                                                12.5,
                                                p.on_surface,
                                            ))
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&self.issues[idx].problem);
                                    if r.clicked() {
                                        clicked = true;
                                    }
                                    let key_copy = self.issues[idx].display_key();
                                    r.context_menu(|ui| {
                                        if ui.button("Fix this issue").clicked() {
                                            ctx_action = Some((idx, "fix"));
                                            ui.close_menu();
                                        }
                                        if ui.button("Exclude").clicked() {
                                            ctx_action = Some((idx, "exclude"));
                                            ui.close_menu();
                                        }
                                        if ui.button("Open in RegEdit").clicked() {
                                            ctx_action = Some((idx, "regedit"));
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy Registry Key").clicked() {
                                            ui.ctx().copy_text(key_copy.clone());
                                            ui.close_menu();
                                        }
                                    });
                                });
                                row.col(|ui| {
                                    let r = ui
                                        .add(
                                            egui::Label::new(body_text(
                                                &self.issues[idx].data,
                                                12.0,
                                                p.on_surface_variant,
                                            ))
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&self.issues[idx].data);
                                    if r.clicked() {
                                        clicked = true;
                                    }
                                });
                                row.col(|ui| {
                                    let key_txt = self.issues[idx].display_key();
                                    let r = ui
                                        .add(
                                            egui::Label::new(body_text(
                                                &key_txt,
                                                12.0,
                                                p.on_surface_variant,
                                            ))
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&key_txt);
                                    if r.clicked() {
                                        clicked = true;
                                    }
                                });

                                if clicked {
                                    self.selected_row = Some(idx);
                                }
                            });
                        });
                });
            if let Some((idx, action)) = ctx_action {
                if idx < self.issues.len() {
                    match action {
                        "fix" => {
                            let mut item = self.issues[idx].clone();
                            item.selected = true;
                            let single = vec![item];
                            let (sum, fixed) = fix_issues(&single);
                            if !fixed.is_empty() {
                                self.issues.remove(idx);
                                self.selected_row = None;
                                self.notice = Some(("Fixed selected issue.".to_string(), false));
                                self.status_text = format!(
                                    "Fixed 1 issue — {} remaining.",
                                    self.issues.len()
                                );
                            } else {
                                self.notice = Some((
                                    sum.first_error
                                        .unwrap_or_else(|| "Failed to fix issue.".to_string()),
                                    true,
                                ));
                            }
                        }
                        "exclude" => {
                            let excl = self.issues.remove(idx).exclusion_id();
                            config.add_exclusion(excl);
                            self.selected_row = None;
                            self.notice = Some(("Added item to exclusions.".to_string(), false));
                        }
                        "regedit" => {
                            if let Err(e) = crate::win_util::open_in_regedit(
                                self.issues[idx].hive,
                                &self.issues[idx].subkey,
                                self.issues[idx].view,
                            ) {
                                self.notice = Some((e, true));
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let Some(col) = clicked_sort {
                if self.sort_col == Some(col) {
                    self.sort_asc = !self.sort_asc;
                } else {
                    self.sort_col = Some(col);
                    self.sort_asc = true;
                }
                self.apply_sort();
            }
        }

        // Inline status/result section displayed below the Registry card/table instead of a top popup.
        if let Some((msg, is_err)) = self.notice.clone() {
            ui.add_space(10.0);
            let (fill, border, badge_txt, badge_col) = if is_err {
                (p.error_container, p.danger, "ERROR", p.danger)
            } else {
                (p.surface_container, p.outline_variant, "DONE", p.success)
            };
            let mut dismiss = false;
            egui::Frame::none()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, border))
                .rounding(Rounding::same(16.0))
                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    let inner_w = ui.available_width();
                    let badge_h = 22.0;
                    let badge_pad_x = 10.0;
                    let badge_galley = ui.painter().layout_no_wrap(
                        badge_txt.to_string(),
                        crate::ui::font_bold(10.5),
                        badge_col,
                    );
                    let badge_w = (badge_galley.size().x + badge_pad_x * 2.0).max(52.0);
                    let btn_w = 72.0;
                    let btn_h = 28.0;
                    let gap = 12.0;
                    let text_max_w = (inner_w - badge_w - btn_w - gap * 2.0).max(120.0);
                    let msg_galley = ui.painter().layout(
                        msg.clone(),
                        crate::ui::font_regular(12.8),
                        p.on_surface,
                        text_max_w,
                    );
                    let row_h = msg_galley.size().y.max(btn_h);
                    let (row_rect, _) =
                        ui.allocate_exact_size(Vec2::new(inner_w, row_h), egui::Sense::hover());
                    let cy = row_rect.center().y;

                    // Vertically centered badge pill
                    let badge_rect = egui::Rect::from_min_size(
                        egui::pos2(row_rect.left(), cy - badge_h * 0.5),
                        Vec2::new(badge_w, badge_h),
                    );
                    ui.painter().rect(
                        badge_rect,
                        Rounding::same(badge_h * 0.5),
                        egui::Color32::from_rgba_unmultiplied(
                            badge_col.r(),
                            badge_col.g(),
                            badge_col.b(),
                            30,
                        ),
                        Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgba_unmultiplied(
                                badge_col.r(),
                                badge_col.g(),
                                badge_col.b(),
                                120,
                            ),
                        ),
                    );
                    ui.painter().galley(
                        egui::pos2(
                            badge_rect.center().x - badge_galley.size().x * 0.5,
                            badge_rect.center().y - badge_galley.size().y * 0.5,
                        ),
                        badge_galley,
                        badge_col,
                    );

                    // Vertically centered wrapped message
                    let msg_pos = egui::pos2(
                        badge_rect.right() + gap,
                        cy - msg_galley.size().y * 0.5,
                    );
                    ui.painter().galley(msg_pos, msg_galley, p.on_surface);

                    // Vertically centered Dismiss button flush right
                    let btn_rect = egui::Rect::from_min_size(
                        egui::pos2(row_rect.right() - btn_w, cy - btn_h * 0.5),
                        Vec2::new(btn_w, btn_h),
                    );
                    let btn_resp = ui.interact(
                        btn_rect,
                        ui.id().with("reg_notice_dismiss"),
                        egui::Sense::click(),
                    );
                    crate::ui::hand_on_hover(&btn_resp);
                    let btn_fill = if btn_resp.is_pointer_button_down_on() {
                        p.surface_container_highest
                    } else if btn_resp.hovered() {
                        p.surface_container_high
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    ui.painter().rect(
                        btn_rect,
                        Rounding::same(btn_h * 0.5),
                        btn_fill,
                        Stroke::new(1.0_f32, p.outline_variant),
                    );
                    ui.painter().text(
                        btn_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Dismiss",
                        crate::ui::font_medium(12.5),
                        p.on_surface,
                    );
                    if btn_resp.clicked() {
                        dismiss = true;
                    }
                });
            if dismiss {
                self.notice = None;
            }
        }

        let selected_count = self.issues.iter().filter(|i| i.selected).count();

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_review_modal = false;
            self.show_exclusions_modal = false;
        }

        if selected_count == 0 {
            self.show_review_modal = false;
        }
        if self.show_review_modal {
            modal_backdrop(ui.ctx(), "reg_review_backdrop");
            egui::Window::new("Backup & Fix Registry Issues")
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
                        &format!(
                            "Back up the registry before fixing {selected_count} selected issue(s)?"
                        ),
                        13.5,
                        p.on_surface,
                    ));
                    ui.add_space(6.0);
                    ui.label(body_text(
                        "Saves a standard .reg file you can double-click anytime to restore.",
                        12.5,
                        p.on_surface_variant,
                    ));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_success_button(
                                "Yes (Backup & Fix)",
                                Vec2::new(150.0, 36.0),
                                true,
                            ))
                            .clicked()
                        {
                            let default_name = format!(
                                "litecleaner_backup_{}.reg",
                                Local::now().format("%Y%m%d_%H%M%S")
                            );
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name(&default_name)
                                .add_filter("Registry File", &["reg"])
                                .save_file()
                            {
                                let selected_refs: Vec<&RegistryIssue> =
                                    self.issues.iter().filter(|i| i.selected).collect();
                                match backup_issues_to_reg(&selected_refs, &path) {
                                    Ok(()) => {
                                        self.run_fix();
                                        self.show_review_modal = false;
                                    }
                                    Err(e) => {
                                        self.notice = Some((e, true));
                                        self.show_review_modal = false;
                                    }
                                }
                            }
                        }
                        if ui
                            .add(m3_secondary_button("No (Fix Only)", Vec2::new(112.0, 36.0), true))
                            .clicked()
                        {
                            self.run_fix();
                            self.show_review_modal = false;
                        }
                        if ui
                            .add(m3_outlined_button("Cancel", Vec2::new(82.0, 36.0), true))
                            .clicked()
                        {
                            self.show_review_modal = false;
                        }
                    });
                });
        }

        if self.show_exclusions_modal {
            modal_backdrop(ui.ctx(), "reg_excl_backdrop");
            egui::Window::new("Registry Exclusions")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .default_size([520.0, 290.0])
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    if config.registry_exclusions.is_empty() {
                        ui.label(body_text("No excluded entries.", 12.5, p.on_surface_variant));
                    } else {
                        let mut to_remove = None;
                        ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                            for entry in &config.registry_exclusions {
                                egui::Frame::none()
                                    .fill(p.surface_container_high)
                                    .rounding(Rounding::same(12.0))
                                    .inner_margin(egui::Margin::symmetric(12.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(entry)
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
                                                        to_remove = Some(entry.clone());
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(3.0);
                            }
                        });
                        if let Some(k) = to_remove {
                            config.remove_exclusion(&k);
                        }
                    }
                    ui.add_space(12.0);
                    if ui
                        .add(m3_outlined_button("Close", Vec2::new(88.0, 34.0), true))
                        .clicked()
                    {
                        self.show_exclusions_modal = false;
                    }
                });
        }
    }

    fn run_fix(&mut self) {
        let (summary, fixed_indices) = fix_issues(&self.issues);
        for idx in fixed_indices.into_iter().rev() {
            self.issues.remove(idx);
        }
        self.selected_row = None;
        if summary.failed > 0 {
            let err = summary.first_error.unwrap_or_default();
            self.notice = Some((
                format!(
                    "Fixed {} issue(s), {} failed. {err}",
                    summary.fixed, summary.failed
                ),
                true,
            ));
        } else {
            self.notice = Some((
                format!("Successfully fixed {} registry issue(s).", summary.fixed),
                false,
            ));
        }
        self.status_text = format!(
            "Fixed {} issue(s){} — {} remaining.",
            summary.fixed,
            if summary.failed > 0 {
                format!(", {} failed", summary.failed)
            } else {
                String::new()
            },
            self.issues.len()
        );
    }
}
