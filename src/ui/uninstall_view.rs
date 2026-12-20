//! Uninstall Manager view with Material 3 Expressive styling (exact same layout).

use std::time::Duration;

use crossbeam_channel::Receiver;
use egui::{Align, Layout, Rounding, Stroke, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

use crate::config::AppConfig;
use crate::format::format_bytes;
use crate::ui::icons::IconCache;
use crate::ui::{
    body_text, m3_danger_button, m3_filled_button, m3_outlined_button, m3_secondary_button,
    medium_text, modal_backdrop, Palette,
};
use crate::uninstaller::{
    compare_versions, delete_entry, export_programs, open_install_location, rename_entry,
    run_repair, run_uninstall, scan_installed_programs, scan_store_apps, InstalledProgram,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortCol {
    Name,
    Publisher,
    InstalledOn,
    Size,
    Version,
}

pub struct UninstallViewState {
    pub programs: Vec<InstalledProgram>,
    pub search: String,
    pub selected_id: Option<String>,
    pub loaded: bool,
    pub loading: bool,
    refresh_rx: Option<Receiver<(Vec<InstalledProgram>, Option<String>)>>,
    sort_col: SortCol,
    sort_asc: bool,
    show_rename_modal: bool,
    rename_input: String,
    show_delete_confirm: bool,
    pending_refresh: bool,
    watch_rxs: Vec<Receiver<String>>,
    pub rules_dirty: bool,
}

impl UninstallViewState {
    pub fn new() -> Self {
        Self {
            programs: Vec::new(),
            search: String::new(),
            selected_id: None,
            loaded: false,
            loading: false,
            refresh_rx: None,
            sort_col: SortCol::Name,
            sort_asc: true,
            show_rename_modal: false,
            rename_input: String::new(),
            show_delete_confirm: false,
            pending_refresh: false,
            watch_rxs: Vec::new(),
            rules_dirty: false,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, toast: &mut Option<(String, bool)>) {
        // Poll active uninstall watcher threads so list auto-refreshes when uninstall finishes.
        if !self.watch_rxs.is_empty() {
            let mut should_refresh = false;
            self.watch_rxs.retain(|rx| {
                let mut alive = true;
                loop {
                    match rx.try_recv() {
                        Ok(_name) => should_refresh = true,
                        Err(crossbeam_channel::TryRecvError::Empty) => break,
                        Err(crossbeam_channel::TryRecvError::Disconnected) => {
                            alive = false;
                            break;
                        }
                    }
                }
                alive
            });
            if should_refresh {
                self.pending_refresh = true;
                self.rules_dirty = true;
            }
            if !self.watch_rxs.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        let Some(rx) = self.refresh_rx.as_ref() else {
            return;
        };
        if let Ok((list, err)) = rx.try_recv() {
            self.programs = list;
            self.apply_sort();
            self.loaded = true;
            self.loading = false;
            self.refresh_rx = None;
            if let Some(msg) = err {
                *toast = Some((msg, true));
            }
            if let Some(id) = &self.selected_id {
                if !self.programs.iter().any(|p| &p.unique_id() == id) {
                    self.selected_id = None;
                }
            }
        } else if self.loading {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    pub fn ensure_loaded(&mut self, config: &AppConfig) {
        if !self.loaded && !self.loading {
            self.refresh(config);
        }
    }

    pub fn refresh(&mut self, config: &AppConfig) {
        if self.loading {
            return;
        }
        let include_sys = config.show_system_components;
        let include_store = config.show_store_apps;
        let (tx, rx) = crossbeam_channel::unbounded();
        self.loading = true;
        self.refresh_rx = Some(rx);
        std::thread::spawn(move || {
            let mut list = scan_installed_programs(include_sys);
            let mut err = None;
            if include_store {
                match scan_store_apps() {
                    Ok(apps) => list.extend(apps),
                    Err(e) => err = Some(e),
                }
            }
            let _ = tx.send((list, err));
        });
    }

    fn apply_sort(&mut self) {
        let asc = self.sort_asc;
        let col = self.sort_col;
        self.programs.sort_by(|a, b| {
            let ord = match col {
                SortCol::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
                SortCol::Publisher => a
                    .publisher
                    .to_ascii_lowercase()
                    .cmp(&b.publisher.to_ascii_lowercase()),
                SortCol::InstalledOn => a.install_date_raw.cmp(&b.install_date_raw),
                SortCol::Size => a.size_bytes.cmp(&b.size_bytes),
                SortCol::Version => compare_versions(&a.version, &b.version),
            };
            if asc {
                ord
            } else {
                ord.reverse()
            }
        });
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.search.trim().to_ascii_lowercase();
        self.programs
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.publisher.to_ascii_lowercase().contains(&q)
                    || p.version.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn selected_program(&self) -> Option<InstalledProgram> {
        self.selected_id
            .as_ref()
            .and_then(|id| self.programs.iter().find(|p| &p.unique_id() == id))
            .cloned()
    }

    pub fn show_bottom_bar(
        &mut self,
        ctx: &egui::Context,
        toast: &mut Option<(String, bool)>,
        p: Palette,
    ) {
        let indices = self.filtered_indices();
        let total_size: u64 = indices.iter().map(|&i| self.programs[i].size_bytes).sum();
        let selected_prog = self.selected_program();

        egui::TopBottomPanel::bottom("uninstall_bottom_bar")
            .min_height(54.0)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::symmetric(16.0, 9.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let mut summary = format!(
                        "{} of {} program(s)  •  {}",
                        indices.len(),
                        self.programs.len(),
                        format_bytes(total_size)
                    );
                    if let Some(ref prog) = selected_prog {
                        summary.push_str(&format!("   |   {} ({})", prog.name, prog.scope_label()));
                    }
                    ui.add(
                        egui::Label::new(body_text(&summary, 12.0, p.on_surface_variant)).truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_export = !indices.is_empty();
                        if ui
                            .add_enabled(
                                can_export,
                                m3_outlined_button(
                                    "Save to text file...",
                                    Vec2::new(146.0, 34.0),
                                    can_export,
                                ),
                            )
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name("installed_programs.txt")
                                .add_filter("Text File", &["txt"])
                                .add_filter("CSV File", &["csv"])
                                .save_file()
                            {
                                let export_slice: Vec<InstalledProgram> = indices
                                    .iter()
                                    .map(|&i| self.programs[i].clone())
                                    .collect();
                                match export_programs(&export_slice, &path) {
                                    Ok(()) => {
                                        *toast = Some((
                                            format!("Exported {} program(s).", export_slice.len()),
                                            false,
                                        ))
                                    }
                                    Err(e) => *toast = Some((e, true)),
                                }
                            }
                        }
                    });
                });
            });
    }

    pub fn show_right_actions(
        &mut self,
        ctx: &egui::Context,
        toast: &mut Option<(String, bool)>,
        p: Palette,
    ) {
        let selected_prog = self.selected_program();
        let has_sel = selected_prog.is_some();
        let is_store = selected_prog
            .as_ref()
            .map(|pr| pr.is_store_app)
            .unwrap_or(false);
        let can_uninstall = selected_prog
            .as_ref()
            .map(|pr| {
                pr.is_store_app
                    || !pr.uninstall_string.trim().is_empty()
                    || !pr.quiet_uninstall_string.trim().is_empty()
            })
            .unwrap_or(false);
        let can_modify_entry = has_sel && !is_store;
        let can_repair = selected_prog
            .as_ref()
            .map(|pr| !pr.modify_path.trim().is_empty())
            .unwrap_or(false);
        let can_open = selected_prog
            .as_ref()
            .map(|pr| !pr.install_location.trim().is_empty())
            .unwrap_or(false);

        egui::SidePanel::right("uninstall_actions_panel")
            .exact_width(156.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                    .inner_margin(egui::Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                let btn_size = Vec2::new(ui.available_width(), 36.0);

                if ui
                    .add_enabled(
                        can_uninstall,
                        m3_filled_button("Uninstall", btn_size, can_uninstall),
                    )
                    .on_hover_text("Launch the program's uninstaller")
                    .clicked()
                {
                    if let Some(ref pr) = selected_prog {
                        match run_uninstall(pr) {
                            Ok(Some(rx)) => {
                                self.watch_rxs.push(rx);
                                *toast = Some((
                                    format!(
                                        "Launched uninstaller for '{}'. List will refresh automatically.",
                                        pr.name
                                    ),
                                    false,
                                ));
                            }
                            Ok(None) => {
                                self.pending_refresh = true;
                                self.rules_dirty = true;
                                *toast = Some((
                                    format!("Uninstalled Store app '{}'.", pr.name),
                                    false,
                                ));
                            }
                            Err(e) => *toast = Some((e, true)),
                        }
                    }
                }
                ui.add_space(6.0);
                if ui
                    .add_enabled(can_repair, m3_secondary_button("Repair", btn_size, can_repair))
                    .clicked()
                {
                    if let Some(ref pr) = selected_prog {
                        match run_repair(pr) {
                            Ok(()) => {
                                *toast = Some((
                                    format!("Launched repair/modify for '{}'.", pr.name),
                                    false,
                                ))
                            }
                            Err(e) => *toast = Some((e, true)),
                        }
                    }
                }
                ui.add_space(6.0);
                if ui
                    .add_enabled(
                        can_modify_entry,
                        m3_secondary_button("Rename", btn_size, can_modify_entry),
                    )
                    .clicked()
                {
                    if let Some(ref pr) = selected_prog {
                        self.rename_input = pr.name.clone();
                        self.show_rename_modal = true;
                    }
                }
                ui.add_space(6.0);
                if ui
                    .add_enabled(
                        can_modify_entry,
                        m3_danger_button("Delete", btn_size, can_modify_entry),
                    )
                    .on_hover_text("Removes only the registry entry from this list.")
                    .clicked()
                {
                    self.show_delete_confirm = true;
                }
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                if ui
                    .add_enabled(can_open, m3_outlined_button("Open Location", btn_size, can_open))
                    .clicked()
                {
                    if let Some(ref pr) = selected_prog {
                        if let Err(e) = open_install_location(pr) {
                            *toast = Some((e, true));
                        }
                    }
                }
            });
    }

    pub fn show_main_panel(
        &mut self,
        ui: &mut Ui,
        config: &mut AppConfig,
        toast: &mut Option<(String, bool)>,
        icons: &mut IconCache,
        p: Palette,
    ) {
        self.ensure_loaded(config);
        if self.pending_refresh && !self.loading {
            self.pending_refresh = false;
            self.refresh(config);
        }

        if ui.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(config);
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(medium_text("Search:", 13.0, p.on_surface));
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Filter programs or publisher...")
                    .desired_width(230.0)
                    .margin(egui::Margin::symmetric(10.0, 6.0)),
            );
            if !self.search.is_empty()
                && ui
                    .add(m3_outlined_button("Clear", Vec2::new(58.0, 30.0), true))
                    .clicked()
            {
                self.search.clear();
            }
            let mut show_sys = config.show_system_components;
            if ui
                .checkbox(
                    &mut show_sys,
                    body_text("Show system components / updates", 12.5, p.on_surface_variant),
                )
                .changed()
            {
                config.show_system_components = show_sys;
                config.save();
                self.refresh(config);
            }
            let mut show_store = config.show_store_apps;
            if ui
                .checkbox(
                    &mut show_store,
                    body_text("Microsoft Store apps", 12.5, p.on_surface_variant),
                )
                .changed()
            {
                config.show_store_apps = show_store;
                config.save();
                self.refresh(config);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_refresh = !self.loading;
                let lbl = if self.loading { "Loading..." } else { "Refresh" };
                if ui
                    .add_enabled(
                        can_refresh,
                        m3_secondary_button(lbl, Vec2::new(92.0, 32.0), can_refresh),
                    )
                    .clicked()
                {
                    self.refresh(config);
                }
            });
        });

        ui.add_space(6.0);

        let indices = self.filtered_indices();
        let mut clicked_sort: Option<SortCol> = None;
        let mut ctx_action: Option<(InstalledProgram, &'static str)> = None;

        egui::Frame::none()
            .fill(p.surface_container)
            .stroke(Stroke::new(1.0_f32, p.outline_variant))
            .rounding(Rounding::same(16.0))
            .inner_margin(egui::Margin::same(8.0))
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .column(Column::initial(270.0).at_least(160.0).resizable(true).clip(true))
                    .column(Column::initial(170.0).at_least(90.0).resizable(true).clip(true))
                    .column(Column::initial(92.0).at_least(75.0).resizable(false))
                    .column(Column::initial(84.0).at_least(65.0).resizable(false))
                    .column(Column::remainder().at_least(80.0).clip(true))
                    .header(26.0, |mut header| {
                        let headers = [
                            ("Program", SortCol::Name),
                            ("Publisher", SortCol::Publisher),
                            ("Installed On", SortCol::InstalledOn),
                            ("Size", SortCol::Size),
                            ("Version", SortCol::Version),
                        ];
                        for (label, col) in headers {
                            header.col(|ui| {
                                ui.painter().rect_filled(ui.max_rect(), Rounding::ZERO, p.surface_container);
                                let active = self.sort_col == col;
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
                        body.rows(25.0, indices.len(), |mut row| {
                            let prog = &self.programs[indices[row.index()]];
                            let uid = prog.unique_id();
                            let is_sel = self.selected_id.as_deref() == Some(uid.as_str());
                            row.set_selected(is_sel);

                            let mut clicked_row = false;
                            let mut double_clicked = false;
                            let prog_clone = prog.clone();
                            let row_can_uninstall = prog.is_store_app
                                || !prog.uninstall_string.trim().is_empty()
                                || !prog.quiet_uninstall_string.trim().is_empty();
                            row.col(|ui| {
                                icons.draw_program_icon(
                                    ui,
                                    &prog.name,
                                    &prog.display_icon,
                                    &prog.uninstall_string,
                                );
                                let resp = ui
                                    .add(
                                        egui::Label::new(body_text(&prog.name, 12.8, p.on_surface))
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(&prog.name);
                                if resp.clicked() {
                                    clicked_row = true;
                                }
                                if resp.double_clicked() && row_can_uninstall {
                                    double_clicked = true;
                                }
                                resp.context_menu(|ui| {
                                    if ui
                                        .add_enabled(row_can_uninstall, egui::Button::new("Uninstall"))
                                        .clicked()
                                    {
                                        ctx_action = Some((prog_clone.clone(), "uninstall"));
                                        ui.close_menu();
                                    }
                                    if !prog_clone.modify_path.trim().is_empty()
                                        && ui.button("Repair").clicked()
                                    {
                                        ctx_action = Some((prog_clone.clone(), "repair"));
                                        ui.close_menu();
                                    }
                                    if !prog_clone.is_store_app && ui.button("Rename").clicked() {
                                        ctx_action = Some((prog_clone.clone(), "rename"));
                                        ui.close_menu();
                                    }
                                    if !prog_clone.is_store_app && ui.button("Delete Entry").clicked() {
                                        ctx_action = Some((prog_clone.clone(), "delete"));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if !prog_clone.install_location.trim().is_empty()
                                        && ui.button("Open Location").clicked()
                                    {
                                        ctx_action = Some((prog_clone.clone(), "open"));
                                        ui.close_menu();
                                    }
                                    if ui.button("Copy Name").clicked() {
                                        ui.ctx().copy_text(prog_clone.name.clone());
                                        ui.close_menu();
                                    }
                                    if !prog_clone.install_location.trim().is_empty()
                                        && ui.button("Copy Install Path").clicked()
                                    {
                                        ui.ctx().copy_text(prog_clone.install_location.clone());
                                        ui.close_menu();
                                    }
                                    if !prog_clone.uninstall_string.trim().is_empty()
                                        && ui.button("Copy Uninstall Command").clicked()
                                    {
                                        ui.ctx().copy_text(prog_clone.uninstall_string.clone());
                                        ui.close_menu();
                                    }
                                });
                            });
                            row.col(|ui| {
                                let resp = ui
                                    .add(
                                        egui::Label::new(body_text(
                                            &prog.publisher,
                                            12.3,
                                            p.on_surface_variant,
                                        ))
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(&prog.publisher);
                                if resp.clicked() {
                                    clicked_row = true;
                                }
                            });
                            row.col(|ui| {
                                let resp = ui.add(
                                    egui::Label::new(body_text(
                                        &prog.install_date_display,
                                        12.3,
                                        p.on_surface_variant,
                                    ))
                                    .sense(egui::Sense::click()),
                                );
                                if resp.clicked() {
                                    clicked_row = true;
                                }
                            });
                            row.col(|ui| {
                                let txt = if prog.size_bytes > 0 {
                                    format_bytes(prog.size_bytes)
                                } else {
                                    String::new()
                                };
                                let resp = ui.add(
                                    egui::Label::new(body_text(&txt, 12.3, p.on_surface_variant))
                                        .sense(egui::Sense::click()),
                                );
                                if resp.clicked() {
                                    clicked_row = true;
                                }
                            });
                            row.col(|ui| {
                                let resp = ui
                                    .add(
                                        egui::Label::new(body_text(
                                            &prog.version,
                                            12.3,
                                            p.on_surface_variant,
                                        ))
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(&prog.version);
                                if resp.clicked() {
                                    clicked_row = true;
                                }
                            });
                            if clicked_row {
                                self.selected_id = Some(uid.clone());
                            }
                            if double_clicked {
                                self.selected_id = Some(uid);
                                ctx_action = Some((prog_clone, "uninstall"));
                            }
                        });
                    });
            });

        if let Some((pr, action)) = ctx_action {
            self.selected_id = Some(pr.unique_id());
            match action {
                "uninstall" => match run_uninstall(&pr) {
                    Ok(Some(rx)) => {
                        self.watch_rxs.push(rx);
                        *toast = Some((
                            format!(
                                "Launched uninstaller for '{}'. List will refresh automatically.",
                                pr.name
                            ),
                            false,
                        ));
                    }
                    Ok(None) => {
                        self.refresh(config);
                        self.rules_dirty = true;
                        *toast = Some((
                            format!("Uninstalled Store app '{}'.", pr.name),
                            false,
                        ));
                    }
                    Err(e) => *toast = Some((e, true)),
                },
                "repair" => match run_repair(&pr) {
                    Ok(()) => {
                        *toast = Some((
                            format!("Launched repair/modify for '{}'.", pr.name),
                            false,
                        ))
                    }
                    Err(e) => *toast = Some((e, true)),
                },
                "rename" => {
                    self.rename_input = pr.name.clone();
                    self.show_rename_modal = true;
                }
                "delete" => self.show_delete_confirm = true,
                "open" => {
                    if let Err(e) = open_install_location(&pr) {
                        *toast = Some((e, true));
                    }
                }
                _ => {}
            }
        }

        if let Some(col) = clicked_sort {
            if self.sort_col == col {
                self.sort_asc = !self.sort_asc;
            } else {
                self.sort_col = col;
                self.sort_asc = true;
            }
            self.apply_sort();
        }

        let selected_prog = self.selected_program();

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.show_rename_modal = false;
            self.show_delete_confirm = false;
        }

        if self.show_rename_modal {
            modal_backdrop(ui.ctx(), "uninstall_rename_backdrop");
            egui::Window::new("Rename Program Entry")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    ui.label(body_text("New display name:", 13.0, p.on_surface_variant));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.rename_input)
                            .desired_width(300.0)
                            .margin(egui::Margin::symmetric(10.0, 6.0)),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_filled_button("Save", Vec2::new(88.0, 36.0), true))
                            .clicked()
                            || enter
                        {
                            if let Some(ref pr) = selected_prog {
                                match rename_entry(pr, &self.rename_input) {
                                    Ok(()) => {
                                        *toast = Some(("Entry renamed.".to_string(), false));
                                        self.refresh(config);
                                    }
                                    Err(e) => *toast = Some((e, true)),
                                }
                            }
                            self.show_rename_modal = false;
                        }
                        if ui
                            .add(m3_outlined_button("Cancel", Vec2::new(88.0, 36.0), true))
                            .clicked()
                        {
                            self.show_rename_modal = false;
                        }
                    });
                });
        }

        if self.show_delete_confirm {
            modal_backdrop(ui.ctx(), "uninstall_delete_backdrop");
            egui::Window::new("Delete Registry Entry")
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&ui.ctx().style())
                        .inner_margin(egui::Margin::same(22.0)),
                )
                .show(ui.ctx(), |ui| {
                    if let Some(ref pr) = selected_prog {
                        ui.label(medium_text(
                            "This removes ONLY the entry from the Uninstall list.",
                            13.5,
                            p.warning,
                        ));
                        ui.label(body_text(
                            &format!("It will NOT delete program files for '{}'.", pr.name),
                            13.0,
                            p.on_surface_variant,
                        ));
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(m3_danger_button("Delete Entry", Vec2::new(118.0, 36.0), true))
                            .clicked()
                        {
                            if let Some(ref pr) = selected_prog {
                                match delete_entry(pr) {
                                    Ok(()) => {
                                        *toast = Some((
                                            format!("Removed '{}' from Uninstall list.", pr.name),
                                            false,
                                        ));
                                        self.selected_id = None;
                                        self.rules_dirty = true;
                                        self.refresh(config);
                                    }
                                    Err(e) => *toast = Some((e, true)),
                                }
                            }
                            self.show_delete_confirm = false;
                        }
                        if ui
                            .add(m3_outlined_button("Cancel", Vec2::new(88.0, 36.0), true))
                            .clicked()
                        {
                            self.show_delete_confirm = false;
                        }
                    });
                });
        }
    }
}
