//! Bundled high-resolution 96x96 PNG icon library for third-party apps & categories
//! (downloaded into `assets/icons/apps/`), plus live Win32 icon extraction for Uninstall entries.

use std::collections::HashMap;

use egui::{pos2, vec2, Color32, ColorImage, Painter, Pos2, Rect, Rounding, Stroke, TextureHandle, Ui};

use crate::win_util::{extract_icon_rgba, extract_local_file_path};

pub const APP_ICON_RGBA: &[u8] = include_bytes!("../../assets/litecleaner_64.rgba");
pub const APP_ICON_SIZE: u32 = 64;

// Downloaded crisp 96x96 PNG icon library (embedded directly into the app)
const ICO_EDGE: &[u8] = include_bytes!("../../assets/icons/apps/edge.png");
const ICO_IE: &[u8] = include_bytes!("../../assets/icons/apps/ie.png");
const ICO_CHROME: &[u8] = include_bytes!("../../assets/icons/apps/chrome.png");
const ICO_FIREFOX: &[u8] = include_bytes!("../../assets/icons/apps/firefox.png");
const ICO_BRAVE: &[u8] = include_bytes!("../../assets/icons/apps/brave.png");
const ICO_OPERA: &[u8] = include_bytes!("../../assets/icons/apps/opera.png");
const ICO_DISCORD: &[u8] = include_bytes!("../../assets/icons/apps/discord.png");
const ICO_STEAM: &[u8] = include_bytes!("../../assets/icons/apps/steam.png");
const ICO_VSCODE: &[u8] = include_bytes!("../../assets/icons/apps/vscode.png");
const ICO_VLC: &[u8] = include_bytes!("../../assets/icons/apps/vlc.png");
const ICO_WMP: &[u8] = include_bytes!("../../assets/icons/apps/wmp.png");
const ICO_ONEDRIVE: &[u8] = include_bytes!("../../assets/icons/apps/onedrive.png");
const ICO_TELEGRAM: &[u8] = include_bytes!("../../assets/icons/apps/telegram.png");
const ICO_QBITTORRENT: &[u8] = include_bytes!("../../assets/icons/apps/qbittorrent.png");
const ICO_ZOOM: &[u8] = include_bytes!("../../assets/icons/apps/zoom.png");
const ICO_7ZIP: &[u8] = include_bytes!("../../assets/icons/apps/7zip.png");
const ICO_ANYDESK: &[u8] = include_bytes!("../../assets/icons/apps/anydesk.png");
const ICO_NVIDIA: &[u8] = include_bytes!("../../assets/icons/apps/nvidia.png");
const ICO_APPLE: &[u8] = include_bytes!("../../assets/icons/apps/apple.png");

const ICO_SYSTEM: &[u8] = include_bytes!("../../assets/icons/apps/system.png");
const ICO_ADVANCED: &[u8] = include_bytes!("../../assets/icons/apps/advanced.png");
const ICO_DOWNLOADS: &[u8] = include_bytes!("../../assets/icons/apps/downloads.png");
const ICO_EXPLORER: &[u8] = include_bytes!("../../assets/icons/apps/explorer.png");
const ICO_WIN_STORE: &[u8] = include_bytes!("../../assets/icons/apps/win_store.png");
const ICO_APPLICATIONS: &[u8] = include_bytes!("../../assets/icons/apps/applications.png");
const ICO_INTERNET: &[u8] = include_bytes!("../../assets/icons/apps/internet.png");
const ICO_MULTIMEDIA: &[u8] = include_bytes!("../../assets/icons/apps/multimedia.png");
const ICO_UTILITIES: &[u8] = include_bytes!("../../assets/icons/apps/utilities.png");
const ICO_WIN_APPS: &[u8] = include_bytes!("../../assets/icons/apps/win_apps.png");

/// Build an `egui::IconData` from the embedded 64x64 RGBA icon for the OS window titlebar.
pub fn window_icon() -> egui::IconData {
    egui::IconData {
        rgba: APP_ICON_RGBA.to_vec(),
        width: APP_ICON_SIZE,
        height: APP_ICON_SIZE,
    }
}

/// Runtime texture cache for the bundled PNG icon library + Uninstall program icons.
pub struct IconCache {
    textures: HashMap<String, Option<TextureHandle>>,
    reg_specs: HashMap<&'static str, String>,
    pending_uninstall_limit: usize,
}

impl IconCache {
    pub fn new() -> Self {
        let mut reg_specs = HashMap::new();
        reg_specs.insert("shared_dlls", "%SystemRoot%\\System32\\shell32.dll,72".to_string());
        reg_specs.insert("file_extensions", "%SystemRoot%\\System32\\shell32.dll,0".to_string());
        reg_specs.insert("activex_com", "%SystemRoot%\\System32\\shell32.dll,21".to_string());
        reg_specs.insert("typelibs", "%SystemRoot%\\System32\\imageres.dll,-109".to_string());
        reg_specs.insert("app_paths", "%SystemRoot%\\System32\\shell32.dll,2".to_string());
        reg_specs.insert("installer_refs", "%SystemRoot%\\System32\\msiexec.exe,0".to_string());
        reg_specs.insert("startup_entries", "%SystemRoot%\\System32\\shell32.dll,23".to_string());
        reg_specs.insert("mui_cache", "%SystemRoot%\\System32\\imageres.dll,-102".to_string());
        reg_specs.insert("applications", "%SystemRoot%\\System32\\shell32.dll,2".to_string());
        reg_specs.insert("fonts", "%SystemRoot%\\System32\\shell32.dll,74".to_string());
        reg_specs.insert("obsolete_software", "%SystemRoot%\\System32\\shell32.dll,3".to_string());
        reg_specs.insert("start_menu_order", "%SystemRoot%\\System32\\shell32.dll,39".to_string());
        reg_specs.insert("sound_events", "%SystemRoot%\\System32\\shell32.dll,168".to_string());
        reg_specs.insert("services", "%SystemRoot%\\System32\\imageres.dll,-109".to_string());
        reg_specs.insert("help_files", "%SystemRoot%\\System32\\shell32.dll,23".to_string());

        Self {
            textures: HashMap::new(),
            reg_specs,
            pending_uninstall_limit: 8,
        }
    }

    pub fn reset_frame_budget(&mut self) {
        self.pending_uninstall_limit = 8;
    }

    fn get_png_texture(&mut self, ctx: &egui::Context, key: &str, bytes: &[u8]) -> Option<TextureHandle> {
        if let Some(cached) = self.textures.get(key) {
            return cached.clone();
        }
        let tex = image::load_from_memory(bytes).ok().map(|img| {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            ctx.load_texture(key, color_img, egui::TextureOptions::LINEAR)
        });
        self.textures.insert(key.to_string(), tex.clone());
        tex
    }

    pub fn get_system_texture(
        &mut self,
        ctx: &egui::Context,
        spec: &str,
        allow_extract: bool,
    ) -> Option<TextureHandle> {
        if spec.trim().is_empty() {
            return None;
        }
        let key = format!("sys_{}", spec.to_ascii_lowercase());
        if let Some(cached) = self.textures.get(&key) {
            return cached.clone();
        }
        if !allow_extract {
            return None;
        }
        let tex = extract_icon_rgba(spec).map(|(rgba, w, h)| {
            let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            ctx.load_texture(key.clone(), img, egui::TextureOptions::LINEAR)
        });
        self.textures.insert(key, tex.clone());
        tex
    }

    /// Draw the high-resolution bundled PNG icon for any Custom Clean group.
    pub fn draw_group_icon(&mut self, ui: &mut Ui, group_name: &str) {
        let png: Option<(&str, &[u8])> = match group_name {
            "Microsoft Edge" => Some(("png_edge", ICO_EDGE)),
            "Internet Explorer" => Some(("png_ie", ICO_IE)),
            "Windows Explorer" => Some(("png_explorer", ICO_EXPLORER)),
            "System" => Some(("png_system", ICO_SYSTEM)),
            "Advanced" => Some(("png_advanced", ICO_ADVANCED)),
            "Windows Downloads" => Some(("png_downloads", ICO_DOWNLOADS)),
            "Google Chrome" => Some(("png_chrome", ICO_CHROME)),
            "Mozilla Firefox" => Some(("png_firefox", ICO_FIREFOX)),
            "Brave Browser" => Some(("png_brave", ICO_BRAVE)),
            "Opera" => Some(("png_opera", ICO_OPERA)),
            "Discord" => Some(("png_discord", ICO_DISCORD)),
            "Steam" => Some(("png_steam", ICO_STEAM)),
            "Visual Studio Code" => Some(("png_vscode", ICO_VSCODE)),
            "Windows Store" => Some(("png_win_store", ICO_WIN_STORE)),
            "Applications" => Some(("png_applications", ICO_APPLICATIONS)),
            "Internet" => Some(("png_internet", ICO_INTERNET)),
            "Multimedia" => Some(("png_multimedia", ICO_MULTIMEDIA)),
            "Utilities" => Some(("png_utilities", ICO_UTILITIES)),
            "Windows" => Some(("png_win_apps", ICO_WIN_APPS)),
            _ => None,
        };
        if let Some((key, bytes)) = png {
            if let Some(tex) = self.get_png_texture(ui.ctx(), key, bytes) {
                ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(18.0, 18.0)));
                return;
            }
        }
        draw_group_icon_fallback(ui, group_name);
    }

    /// Draw a bundled PNG icon for a specific supported app label (used in results summary too).
    pub fn draw_app_rule_icon(&mut self, ui: &mut Ui, group_name: &str, rule_label: &str) {
        let specific: Option<(&str, &[u8])> = match rule_label {
            "VLC Media Player Cache" => Some(("png_vlc", ICO_VLC)),
            "Windows Media Player Cache" => Some(("png_wmp", ICO_WMP)),
            "Microsoft OneDrive" => Some(("png_onedrive", ICO_ONEDRIVE)),
            "Telegram" => Some(("png_telegram", ICO_TELEGRAM)),
            "qBittorrent" => Some(("png_qbittorrent", ICO_QBITTORRENT)),
            "Zoom" => Some(("png_zoom", ICO_ZOOM)),
            "7-Zip" => Some(("png_7zip", ICO_7ZIP)),
            "AnyDesk" => Some(("png_anydesk", ICO_ANYDESK)),
            "NVIDIA Install Files" => Some(("png_nvidia", ICO_NVIDIA)),
            "Apple Install Files" => Some(("png_apple", ICO_APPLE)),
            _ => None,
        };
        if let Some((key, bytes)) = specific {
            if let Some(tex) = self.get_png_texture(ui.ctx(), key, bytes) {
                ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(18.0, 18.0)));
                return;
            }
        }
        self.draw_group_icon(ui, group_name);
    }

    /// Draw the official icon for a Registry Cleaner category.
    pub fn draw_registry_cat_icon(&mut self, ui: &mut Ui, cat_id: &str) {
        let spec = self.reg_specs.get(cat_id).cloned().unwrap_or_default();
        if let Some(tex) = self.get_system_texture(ui.ctx(), &spec, true) {
            ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(17.0, 17.0)));
        } else {
            draw_registry_icon(ui, 15.0, Color32::from_rgb(79, 140, 255));
        }
    }

    /// Draw the official icon for an installed program in Uninstall Manager.
    /// Uses bundled high-res library icons when matched by name, else extracts from DisplayIcon.
    pub fn draw_program_icon(
        &mut self,
        ui: &mut Ui,
        name: &str,
        display_icon: &str,
        uninstall_cmd: &str,
    ) {
        let lower = name.to_ascii_lowercase();
        let bundled: Option<(&str, &[u8])> = if lower.contains("chrome") {
            Some(("png_chrome", ICO_CHROME))
        } else if lower.contains("microsoft edge") {
            Some(("png_edge", ICO_EDGE))
        } else if lower.contains("firefox") {
            Some(("png_firefox", ICO_FIREFOX))
        } else if lower.contains("brave") {
            Some(("png_brave", ICO_BRAVE))
        } else if lower.contains("opera") {
            Some(("png_opera", ICO_OPERA))
        } else if lower.contains("discord") {
            Some(("png_discord", ICO_DISCORD))
        } else if lower.contains("steam") {
            Some(("png_steam", ICO_STEAM))
        } else if lower.contains("visual studio code") || lower.contains("vs code") {
            Some(("png_vscode", ICO_VSCODE))
        } else if lower.contains("vlc") {
            Some(("png_vlc", ICO_VLC))
        } else if lower.contains("onedrive") {
            Some(("png_onedrive", ICO_ONEDRIVE))
        } else if lower.contains("telegram") {
            Some(("png_telegram", ICO_TELEGRAM))
        } else if lower.contains("qbittorrent") {
            Some(("png_qbittorrent", ICO_QBITTORRENT))
        } else if lower.contains("zoom") {
            Some(("png_zoom", ICO_ZOOM))
        } else if lower.contains("7-zip") {
            Some(("png_7zip", ICO_7ZIP))
        } else if lower.contains("anydesk") {
            Some(("png_anydesk", ICO_ANYDESK))
        } else if lower.contains("nvidia") {
            Some(("png_nvidia", ICO_NVIDIA))
        } else {
            None
        };

        if let Some((key, bytes)) = bundled {
            if let Some(tex) = self.get_png_texture(ui.ctx(), key, bytes) {
                ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(17.0, 17.0)));
                return;
            }
        }

        let candidate = if !display_icon.trim().is_empty() {
            display_icon.to_string()
        } else if let Some(exe) = extract_local_file_path(uninstall_cmd) {
            format!("{exe},0")
        } else {
            String::new()
        };

        let key = format!("sys_{}", candidate.to_ascii_lowercase());
        let cached = self.textures.contains_key(&key);
        let allow = cached || self.pending_uninstall_limit > 0;
        if !cached && allow && !candidate.is_empty() {
            self.pending_uninstall_limit -= 1;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        if let Some(tex) = self.get_system_texture(ui.ctx(), &candidate, allow) {
            ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(17.0, 17.0)));
        } else if let Some(tex) =
            self.get_system_texture(ui.ctx(), "%SystemRoot%\\System32\\imageres.dll,-15", true)
        {
            ui.add(egui::Image::new(&tex).fit_to_exact_size(vec2(17.0, 17.0)));
        } else {
            ui.allocate_exact_size(vec2(17.0, 17.0), egui::Sense::hover());
        }
    }
}

/// Draw a broom/brush icon for Custom Clean.
pub fn draw_broom_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let s = size * 0.44;
    let stroke = Stroke::new((size * 0.085).max(1.4), color);

    p.line_segment(
        [pos2(c.x + s * 0.85, c.y - s * 0.85), pos2(c.x + s * 0.05, c.y - s * 0.05)],
        stroke,
    );
    p.line_segment(
        [pos2(c.x - s * 0.30, c.y - s * 0.30), pos2(c.x + s * 0.35, c.y + s * 0.35)],
        Stroke::new((size * 0.11).max(1.8), color),
    );
    let pts = vec![
        pos2(c.x - s * 0.28, c.y - s * 0.22),
        pos2(c.x + s * 0.22, c.y + s * 0.28),
        pos2(c.x - s * 0.28, c.y + s * 0.88),
        pos2(c.x - s * 0.88, c.y + s * 0.28),
    ];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));

    let sp = pos2(c.x - s * 0.52, c.y - s * 0.56);
    let r = s * 0.17;
    p.line_segment([pos2(sp.x - r, sp.y), pos2(sp.x + r, sp.y)], Stroke::new(1.3_f32, color));
    p.line_segment([pos2(sp.x, sp.y - r), pos2(sp.x, sp.y + r)], Stroke::new(1.3_f32, color));
}

/// Draw an uninstall package icon (box with minus badge).
pub fn draw_uninstall_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let s = size * 0.82;
    let box_rect = Rect::from_center_size(
        rect.center() + vec2(-size * 0.02, size * 0.02),
        vec2(s * 0.78, s * 0.72),
    );
    let stroke = Stroke::new((size * 0.075).max(1.3), color);
    p.rect_stroke(box_rect, Rounding::same(size * 0.10), stroke);
    p.line_segment(
        [
            pos2(box_rect.left(), box_rect.top() + box_rect.height() * 0.30),
            pos2(box_rect.right(), box_rect.top() + box_rect.height() * 0.30),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(box_rect.center().x, box_rect.top()),
            pos2(box_rect.center().x, box_rect.top() + box_rect.height() * 0.30),
        ],
        stroke,
    );
    let my = box_rect.center().y + box_rect.height() * 0.15;
    p.line_segment(
        [
            pos2(box_rect.center().x - box_rect.width() * 0.22, my),
            pos2(box_rect.center().x + box_rect.width() * 0.22, my),
        ],
        Stroke::new((size * 0.09).max(1.6), color),
    );
}

/// Draw a registry blocks icon.
pub fn draw_registry_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let unit = size * 0.27;
    let gap = size * 0.09;
    let x0 = rect.center().x - unit - gap * 0.5;
    let y0 = rect.center().y - unit - gap * 0.5;
    let rnd = Rounding::same(size * 0.06);

    p.rect_filled(Rect::from_min_size(pos2(x0, y0 + unit + gap), vec2(unit, unit)), rnd, color);
    p.rect_filled(Rect::from_min_size(pos2(x0 + unit + gap, y0 + unit + gap), vec2(unit, unit)), rnd, color);
    p.rect_filled(Rect::from_min_size(pos2(x0, y0), vec2(unit, unit)), rnd, color);
    p.rect_stroke(
        Rect::from_min_size(pos2(x0 + unit + gap + size * 0.04, y0 - size * 0.04), vec2(unit, unit)),
        rnd,
        Stroke::new((size * 0.075).max(1.3), color),
    );
}

pub fn draw_sun_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, size * 0.22, color);
    let ray_in = size * 0.31;
    let ray_out = size * 0.44;
    let st = Stroke::new(1.3_f32, color);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        p.line_segment(
            [
                pos2(c.x + a.cos() * ray_in, c.y + a.sin() * ray_in),
                pos2(c.x + a.cos() * ray_out, c.y + a.sin() * ray_out),
            ],
            st,
        );
    }
}

pub fn draw_moon_icon(ui: &mut Ui, size: f32, color: Color32, cutout_bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, size * 0.36, color);
    p.circle_filled(pos2(c.x + size * 0.16, c.y - size * 0.12), size * 0.29, cutout_bg);
}

/// Draw a crisp vector chevron triangle (avoids missing glyph boxes in Roboto).
pub fn draw_chevron(ui: &mut Ui, size: f32, open: bool, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), egui::Sense::click());
    let c = rect.center();
    let r = size * 0.28;
    let pts = if open {
        vec![pos2(c.x - r, c.y - r * 0.55), pos2(c.x + r, c.y - r * 0.55), pos2(c.x, c.y + r * 0.75)]
    } else {
        vec![pos2(c.x - r * 0.55, c.y - r), pos2(c.x + r * 0.75, c.y), pos2(c.x - r * 0.55, c.y + r)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    resp
}

/// Draw a crisp tiny sort arrow triangle (avoids missing glyph boxes/? in Roboto).
pub fn draw_sort_arrow(ui: &mut Ui, size: f32, asc: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let c = rect.center();
    let r = size * 0.30;
    let pts = if asc {
        vec![pos2(c.x, c.y - r), pos2(c.x + r, c.y + r * 0.75), pos2(c.x - r, c.y + r * 0.75)]
    } else {
        vec![pos2(c.x - r, c.y - r * 0.75), pos2(c.x + r, c.y - r * 0.75), pos2(c.x, c.y + r)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_monitor_icon(ui: &mut Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let scr = Rect::from_center_size(
        pos2(rect.center().x, rect.center().y - size * 0.08),
        vec2(size * 0.78, size * 0.56),
    );
    let st = Stroke::new(1.3_f32, color);
    p.rect_stroke(scr, Rounding::same(1.8), st);
    p.line_segment(
        [pos2(rect.center().x, scr.bottom()), pos2(rect.center().x, scr.bottom() + size * 0.16)],
        st,
    );
    p.line_segment(
        [
            pos2(rect.center().x - size * 0.22, scr.bottom() + size * 0.16),
            pos2(rect.center().x + size * 0.22, scr.bottom() + size * 0.16),
        ],
        st,
    );
}

fn draw_group_icon_fallback(ui: &mut Ui, group_name: &str) {
    let size = 18.0;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    if group_name == "Vivaldi" {
        draw_letter_badge(p, c, size, Color32::from_rgb(230, 52, 62), Color32::from_rgb(230, 52, 62), "V");
    } else {
        draw_letter_badge(p, c, size, Color32::from_rgb(79, 140, 255), Color32::from_rgb(79, 140, 255), "A");
    }
}

fn draw_letter_badge(p: &Painter, c: Pos2, size: f32, bg: Color32, ring: Color32, ch: &str) {
    let r = size * 0.43;
    p.circle_filled(c, r, bg);
    p.circle_stroke(c, r, Stroke::new(1.2_f32, ring));
    p.text(c, egui::Align2::CENTER_CENTER, ch, egui::FontId::proportional(10.0), Color32::WHITE);
}
