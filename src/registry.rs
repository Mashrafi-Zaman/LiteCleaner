//! Registry Integrity scanner, safe `.reg` v5.00 backup generator, and issue fixer.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::Sender;

use crate::win_util::{
    expand_env_vars, extract_local_file_path, extract_mui_cache_path, format_reg_value_line,
    normalize_service_image_path, path_exists_wow64_aware, reg_delete_tree, reg_delete_value,
    reg_export_subkey, reg_key_exists, strip_typelib_resource_index, write_reg_file_utf16,
    RegHive, RegKey, RegView,
};

/// Returns `true` for core Windows / TrustedInstaller-owned directories or Store package paths
/// that must never be flagged as broken registry entries.
fn is_protected_system_path(path: &str) -> bool {
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    for marker in [
        "\\windows\\system32\\",
        "\\windows\\syswow64\\",
        "\\windows\\sysnative\\",
        "\\windows\\winsxs\\",
        "\\common files\\system\\",
        "\\common files\\microsoft shared\\",
        "\\windows photo viewer\\",
        "\\windows mail\\",
        "\\windows media player\\",
        "\\windows portable devices\\",
        "\\windows defender\\",
        "\\windowspowershell\\",
        "\\windowsapps\\",
        "\\internet explorer\\",
        "\\microsoft.net\\",
        "\\reference assemblies\\",
        "\\microsoft office\\root\\",
    ] {
        if lower.contains(marker) {
            return true;
        }
    }
    lower.ends_with("\\mscoree.dll")
}

#[derive(Debug, Clone)]
pub struct RegCategory {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub default_checked: bool,
}

pub fn all_categories() -> Vec<RegCategory> {
    vec![
        RegCategory {
            id: "shared_dlls",
            label: "Missing Shared DLLs",
            description: "SharedDLLs entries pointing to files that no longer exist.",
            default_checked: true,
        },
        RegCategory {
            id: "file_extensions",
            label: "Unused File Extensions",
            description: "File extensions under HKCR referencing missing ProgIDs.",
            default_checked: true,
        },
        RegCategory {
            id: "activex_com",
            label: "ActiveX and Class Issues",
            description: "COM/CLSID InprocServer32 or LocalServer32 pointing to missing binaries.",
            default_checked: true,
        },
        RegCategory {
            id: "typelibs",
            label: "Type Libraries",
            description: "COM TypeLib references pointing to missing files.",
            default_checked: true,
        },
        RegCategory {
            id: "applications",
            label: "Applications",
            description: "HKCR\\Applications entries pointing to missing executables.",
            default_checked: true,
        },
        RegCategory {
            id: "fonts",
            label: "Fonts",
            description: "Registered fonts pointing to missing font files.",
            default_checked: true,
        },
        RegCategory {
            id: "app_paths",
            label: "Application Paths",
            description: "App Paths entries pointing to missing executables.",
            default_checked: true,
        },
        RegCategory {
            id: "help_files",
            label: "Help Files",
            description: "HTML Help / WinHelp entries pointing to missing help files.",
            default_checked: true,
        },
        RegCategory {
            id: "installer_refs",
            label: "Installer",
            description: "Uninstall entries with missing DisplayIcon files.",
            default_checked: true,
        },
        RegCategory {
            id: "obsolete_software",
            label: "Obsolete Software",
            description: "Empty vendor/app keys left under HKCU\\Software.",
            default_checked: false,
        },
        RegCategory {
            id: "startup_entries",
            label: "Run at Startup",
            description: "Run / RunOnce startup entries referencing missing executables.",
            default_checked: true,
        },
        RegCategory {
            id: "start_menu_order",
            label: "Start Menu Ordering",
            description: "MenuOrder cache entries in HKCU.",
            default_checked: false,
        },
        RegCategory {
            id: "mui_cache",
            label: "MUI Cache",
            description: "Cached shell display names for executables that were deleted.",
            default_checked: true,
        },
        RegCategory {
            id: "sound_events",
            label: "Sound Events",
            description: "System sound scheme entries pointing to missing audio files.",
            default_checked: true,
        },
        RegCategory {
            id: "services",
            label: "Windows Services",
            description: "Third-party services whose ImagePath executable is missing.",
            default_checked: false,
        },
    ]
}

pub fn default_category_ids() -> BTreeSet<String> {
    all_categories()
        .into_iter()
        .filter(|c| c.default_checked)
        .map(|c| c.id.to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegFixAction {
    DeleteValue,
    DeleteKey,
}

#[derive(Debug, Clone)]
pub struct RegistryIssue {
    pub problem: String,
    pub data: String,
    pub hive: RegHive,
    pub view: RegView,
    pub subkey: String,
    /// Empty string for default `(Default)` value when `action == DeleteValue`.
    pub value_name: String,
    pub action: RegFixAction,
    pub selected: bool,
}

impl RegistryIssue {
    pub fn display_key(&self) -> String {
        if self.action == RegFixAction::DeleteValue && !self.value_name.is_empty() {
            format!("{}\\{} -> {}", self.hive.short_name(), self.subkey, self.value_name)
        } else {
            format!("{}\\{}", self.hive.short_name(), self.subkey)
        }
    }

    pub fn exclusion_id(&self) -> String {
        if self.action == RegFixAction::DeleteValue {
            format!("{}\\{}|{}", self.hive.short_name(), self.subkey, self.value_name)
        } else {
            format!("{}\\{}", self.hive.short_name(), self.subkey)
        }
    }
}

#[derive(Debug, Clone)]
pub enum RegistryProgress {
    Status { fraction: f32, text: String },
    IssueFound(RegistryIssue),
    Done {
        total: usize,
        elapsed_ms: u128,
        cancelled: bool,
    },
}

#[derive(Debug, Clone)]
pub struct FixSummary {
    pub fixed: usize,
    pub failed: usize,
    pub first_error: Option<String>,
}

/// Spawn a background registry scan streaming issues as they are discovered.
pub fn spawn_registry_scan(
    categories: BTreeSet<String>,
    exclusions: BTreeSet<String>,
    cancel: Arc<AtomicBool>,
    tx: Sender<RegistryProgress>,
) {
    std::thread::spawn(move || {
        let start = Instant::now();
        let excl_lower: HashSet<String> = exclusions
            .iter()
            .map(|e| e.to_ascii_lowercase())
            .collect();
        let active_cats: Vec<RegCategory> = all_categories()
            .into_iter()
            .filter(|c| categories.contains(c.id))
            .collect();
        let total_cats = active_cats.len().max(1);
        let mut total_found = 0usize;
        let mut cancelled = false;

        let mut emit = |issue: RegistryIssue| {
            if excl_lower.contains(&issue.exclusion_id().to_ascii_lowercase()) {
                return;
            }
            total_found += 1;
            let _ = tx.send(RegistryProgress::IssueFound(issue));
        };

        for (idx, cat) in active_cats.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let _ = tx.send(RegistryProgress::Status {
                fraction: idx as f32 / total_cats as f32,
                text: format!("Scanning: {}...", cat.label),
            });

            match cat.id {
                "shared_dlls" => scan_shared_dlls(&cancel, &mut emit),
                "file_extensions" => scan_file_extensions(&cancel, &mut emit),
                "activex_com" => scan_activex_com(&cancel, &mut emit),
                "typelibs" => scan_typelibs(&cancel, &mut emit),
                "app_paths" => scan_app_paths(&cancel, &mut emit),
                "installer_refs" => scan_installer_refs(&cancel, &mut emit),
                "startup_entries" => scan_startup_entries(&cancel, &mut emit),
                "mui_cache" => scan_mui_cache(&cancel, &mut emit),
                "applications" => scan_hkcr_applications(&cancel, &mut emit),
                "fonts" => scan_fonts(&cancel, &mut emit),
                "obsolete_software" => scan_obsolete_software(&cancel, &mut emit),
                "start_menu_order" => scan_start_menu_order(&cancel, &mut emit),
                "sound_events" => scan_sound_events(&cancel, &mut emit),
                "services" => scan_services(&cancel, &mut emit),
                "help_files" => scan_help_files(&cancel, &mut emit),
                _ => {}
            }
        }

        let _ = tx.send(RegistryProgress::Done {
            total: total_found,
            elapsed_ms: start.elapsed().as_millis(),
            cancelled,
        });
    });
}

fn scan_shared_dlls(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\SharedDLLs";
    for view in [RegView::Key64, RegView::Key32] {
        let Some(key) = RegKey::open_read(RegHive::Hklm, subkey, view) else {
            continue;
        };
        for val_name in key.value_names() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Some(path) = extract_local_file_path(&val_name) else {
                continue;
            };
            if !path_exists_wow64_aware(&path) {
                emit(RegistryIssue {
                    problem: "Missing Shared DLL".to_string(),
                    data: val_name.clone(),
                    hive: RegHive::Hklm,
                    view,
                    subkey: subkey.to_string(),
                    value_name: val_name,
                    action: RegFixAction::DeleteValue,
                    selected: true,
                });
            }
        }
    }
}

fn scan_file_extensions(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let Some(root) = RegKey::open_read(RegHive::Hkcr, "", RegView::Default) else {
        return;
    };
    for name in root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if !name.starts_with('.') || name.len() < 2 {
            continue;
        }
        let Some(ext_key) = RegKey::open_read(RegHive::Hkcr, &name, RegView::Default) else {
            continue;
        };
        let subkeys = ext_key.subkey_names();
        let has_handlers = subkeys.iter().any(|s| {
            let l = s.to_ascii_lowercase();
            matches!(
                l.as_str(),
                "shell"
                    | "openwithprogids"
                    | "openwithlist"
                    | "persistenthandler"
                    | "shellex"
                    | "shellnew"
                    | "userchoice"
                    | "clsid"
                    | "defaulticon"
            )
        });
        if has_handlers {
            continue;
        }
        let values = ext_key.value_names();
        let has_content_type = values.iter().any(|v| {
            let l = v.to_ascii_lowercase();
            l == "content type" || l == "perceivedtype" || l == "noopen"
        });
        if has_content_type {
            continue;
        }
        let default_progid = ext_key.read_string("").unwrap_or_default();
        let trimmed = default_progid.trim();
        if trimmed.is_empty() {
            // Completely empty extension key with no subkeys or metadata.
            if subkeys.is_empty() && values.is_empty() {
                emit(RegistryIssue {
                    problem: "Unused File Extension".to_string(),
                    data: name.clone(),
                    hive: RegHive::Hkcr,
                    view: RegView::Default,
                    subkey: name,
                    value_name: String::new(),
                    action: RegFixAction::DeleteKey,
                    selected: true,
                });
            }
        } else if !reg_key_exists(RegHive::Hkcr, trimmed, RegView::Default)
            && !reg_key_exists(RegHive::Hkcr, trimmed, RegView::Key32)
            && !reg_key_exists(
                RegHive::Hklm,
                &format!("SOFTWARE\\WOW6432Node\\Classes\\{trimmed}"),
                RegView::Key64,
            )
        {
            // Only flag when ProgID does not exist in 64-bit, default, or 32-bit HKCR/Classes.
            emit(RegistryIssue {
                problem: "Unused File Extension".to_string(),
                data: format!("{name} -> {trimmed}"),
                hive: RegHive::Hkcr,
                view: RegView::Default,
                subkey: name,
                value_name: String::new(),
                action: RegFixAction::DeleteKey,
                selected: true,
            });
        }
    }
}

fn scan_activex_com(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let Some(clsid_root) = RegKey::open_read(RegHive::Hkcr, "CLSID", RegView::Default) else {
        return;
    };
    let mut checked = 0usize;
    for clsid in clsid_root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if !clsid.starts_with('{') || !clsid.ends_with('}') {
            continue;
        }
        for server_sub in ["InprocServer32", "LocalServer32"] {
            let full_sub = format!("CLSID\\{clsid}\\{server_sub}");
            let Some(srv_key) = RegKey::open_read(RegHive::Hkcr, &full_sub, RegView::Default)
            else {
                continue;
            };
            let Some(raw) = srv_key.read_string("") else {
                continue;
            };
            let Some(path) = extract_local_file_path(&raw) else {
                continue;
            };
            // Skip core Windows / TrustedInstaller-owned system COM hosts and virtualized Store/Office paths.
            if is_protected_system_path(&path) {
                continue;
            }
            if !path_exists_wow64_aware(&path) {
                emit(RegistryIssue {
                    problem: format!("InProcServer32 / LocalServer32 missing ({server_sub})"),
                    data: raw,
                    hive: RegHive::Hkcr,
                    view: RegView::Default,
                    subkey: format!("CLSID\\{clsid}"),
                    value_name: String::new(),
                    action: RegFixAction::DeleteKey,
                    selected: false, // Conservative default: review before removing CLSIDs
                });
                // Never emit the same CLSID twice when both InprocServer32 and LocalServer32 are broken.
                break;
            }
        }
        checked += 1;
        // Keep scans snappy on machines with tens of thousands of COM classes.
        if checked > 25_000 {
            break;
        }
    }
}

fn scan_typelibs(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let Some(root) = RegKey::open_read(RegHive::Hkcr, "TypeLib", RegView::Default) else {
        return;
    };
    for lib_id in root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let lib_sub = format!("TypeLib\\{lib_id}");
        let Some(lib_key) = RegKey::open_read(RegHive::Hkcr, &lib_sub, RegView::Default) else {
            continue;
        };
        for ver in lib_key.subkey_names() {
            let ver_sub = format!("{lib_sub}\\{ver}");
            let Some(ver_key) = RegKey::open_read(RegHive::Hkcr, &ver_sub, RegView::Default) else {
                continue;
            };
            for lcid in ver_key.subkey_names() {
                if !lcid.bytes().all(|b| b.is_ascii_hexdigit()) {
                    continue;
                }
                for arch in ["win32", "win64"] {
                    let arch_sub = format!("{ver_sub}\\{lcid}\\{arch}");
                    let Some(arch_key) =
                        RegKey::open_read(RegHive::Hkcr, &arch_sub, RegView::Default)
                    else {
                        continue;
                    };
                    let Some(raw) = arch_key.read_string("") else {
                        continue;
                    };
                    let stripped = strip_typelib_resource_index(&raw);
                    let Some(path) = extract_local_file_path(&stripped) else {
                        continue;
                    };
                    if is_protected_system_path(&path) {
                        continue;
                    }
                    if !path_exists_wow64_aware(&path) {
                        emit(RegistryIssue {
                            problem: "Missing TypeLib Reference".to_string(),
                            data: raw,
                            hive: RegHive::Hkcr,
                            view: RegView::Default,
                            subkey: arch_sub,
                            value_name: String::new(),
                            action: RegFixAction::DeleteKey,
                            selected: true,
                        });
                    }
                }
            }
        }
    }
}

fn scan_app_paths(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths";
    for (hive, view) in [
        (RegHive::Hklm, RegView::Key64),
        (RegHive::Hklm, RegView::Key32),
        (RegHive::Hkcu, RegView::Default),
    ] {
        let Some(base) = RegKey::open_read(hive, subkey, view) else {
            continue;
        };
        for app in base.subkey_names() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let app_sub = format!("{subkey}\\{app}");
            let Some(app_key) = RegKey::open_read(hive, &app_sub, view) else {
                continue;
            };
            let Some(raw) = app_key.read_string("") else {
                continue;
            };
            let Some(path) = extract_local_file_path(&raw) else {
                continue;
            };
            if is_protected_system_path(&path) {
                continue;
            }
            if !path_exists_wow64_aware(&path) {
                emit(RegistryIssue {
                    problem: "Invalid Application Path".to_string(),
                    data: raw,
                    hive,
                    view,
                    subkey: app_sub,
                    value_name: String::new(),
                    action: RegFixAction::DeleteKey,
                    selected: true,
                });
            }
        }
    }
}

fn scan_installer_refs(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    for (hive, view) in [
        (RegHive::Hklm, RegView::Key64),
        (RegHive::Hklm, RegView::Key32),
        (RegHive::Hkcu, RegView::Default),
    ] {
        let Some(base) = RegKey::open_read(hive, subkey, view) else {
            continue;
        };
        for entry in base.subkey_names() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let entry_sub = format!("{subkey}\\{entry}");
            let Some(key) = RegKey::open_read(hive, &entry_sub, view) else {
                continue;
            };
            if let Some(icon_raw) = key.read_string("DisplayIcon") {
                if let Some(path) = extract_local_file_path(&icon_raw) {
                    if !is_protected_system_path(&path) && !path_exists_wow64_aware(&path) {
                        emit(RegistryIssue {
                            problem: "Missing DisplayIcon File".to_string(),
                            data: icon_raw,
                            hive,
                            view,
                            subkey: entry_sub,
                            value_name: "DisplayIcon".to_string(),
                            action: RegFixAction::DeleteValue,
                            selected: true,
                        });
                    }
                }
            }
        }
    }
}

fn scan_startup_entries(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let locations: &[(RegHive, &str, RegView)] = &[
        (
            RegHive::Hkcu,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            RegView::Default,
        ),
        (
            RegHive::Hkcu,
            "Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
            RegView::Default,
        ),
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
            RegView::Key64,
        ),
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run",
            RegView::Key32,
        ),
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
            RegView::Key64,
        ),
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\RunOnce",
            RegView::Key32,
        ),
    ];

    for &(hive, subkey, view) in locations {
        let Some(key) = RegKey::open_read(hive, subkey, view) else {
            continue;
        };
        for val_name in key.value_names() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if val_name.is_empty() {
                continue;
            }
            let Some(cmd) = key.read_string(&val_name) else {
                continue;
            };
            let Some(path) = extract_local_file_path(&cmd) else {
                continue;
            };
            if !path_exists_wow64_aware(&path) {
                emit(RegistryIssue {
                    problem: "Invalid Startup Entry".to_string(),
                    data: cmd,
                    hive,
                    view,
                    subkey: subkey.to_string(),
                    value_name: val_name,
                    action: RegFixAction::DeleteValue,
                    selected: true,
                });
            }
        }
    }
}

fn scan_mui_cache(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache";
    let Some(key) = RegKey::open_read(RegHive::Hkcu, subkey, RegView::Default) else {
        return;
    };
    for val_name in key.value_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if val_name.eq_ignore_ascii_case("LangID") || val_name.is_empty() {
            continue;
        }
        let Some(path) = extract_mui_cache_path(&val_name) else {
            continue;
        };
        if is_protected_system_path(&path) {
            continue;
        }
        if !path_exists_wow64_aware(&path) {
            emit(RegistryIssue {
                problem: "Missing MUI Reference".to_string(),
                data: val_name.clone(),
                hive: RegHive::Hkcu,
                view: RegView::Default,
                subkey: subkey.to_string(),
                value_name: val_name,
                action: RegFixAction::DeleteValue,
                selected: true,
            });
        }
    }
}

fn scan_hkcr_applications(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let Some(root) = RegKey::open_read(RegHive::Hkcr, "Applications", RegView::Default) else {
        return;
    };
    for app in root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let cmd_sub = format!("Applications\\{app}\\shell\\open\\command");
        let Some(key) = RegKey::open_read(RegHive::Hkcr, &cmd_sub, RegView::Default) else {
            continue;
        };
        let Some(raw) = key.read_string("") else {
            continue;
        };
        let Some(path) = extract_local_file_path(&raw) else {
            continue;
        };
        if !path_exists_wow64_aware(&path) {
            emit(RegistryIssue {
                problem: "Invalid Application Reference".to_string(),
                data: raw,
                hive: RegHive::Hkcr,
                view: RegView::Default,
                subkey: format!("Applications\\{app}"),
                value_name: String::new(),
                action: RegFixAction::DeleteKey,
                selected: true,
            });
        }
    }
}

fn scan_fonts(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";
    let sys_fonts_dir = expand_env_vars("%SystemRoot%\\Fonts");
    let user_fonts_dir = expand_env_vars("%LOCALAPPDATA%\\Microsoft\\Windows\\Fonts");
    for (hive, view) in [(RegHive::Hklm, RegView::Key64), (RegHive::Hkcu, RegView::Default)] {
        let Some(key) = RegKey::open_read(hive, subkey, view) else {
            continue;
        };
        for val_name in key.value_names() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Some(file_val) = key.read_string(&val_name) else {
                continue;
            };
            let trimmed = file_val.trim();
            if trimmed.is_empty() {
                continue;
            }
            let full = if trimmed.contains('\\') || trimmed.contains(':') {
                expand_env_vars(trimmed)
            } else {
                format!("{sys_fonts_dir}\\{trimmed}")
            };
            let alt_user = if hive == RegHive::Hkcu && !trimmed.contains('\\') && !trimmed.contains(':') {
                Some(format!("{user_fonts_dir}\\{trimmed}"))
            } else {
                None
            };
            let exists = path_exists_wow64_aware(&full)
                || alt_user
                    .as_deref()
                    .map(path_exists_wow64_aware)
                    .unwrap_or(false);
            if !exists {
                emit(RegistryIssue {
                    problem: "Missing Font File".to_string(),
                    data: file_val,
                    hive,
                    view,
                    subkey: subkey.to_string(),
                    value_name: val_name,
                    action: RegFixAction::DeleteValue,
                    selected: true,
                });
            }
        }
    }
}

fn scan_obsolete_software(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let Some(root) = RegKey::open_read(RegHive::Hkcu, "Software", RegView::Default) else {
        return;
    };
    for vendor in root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let vl = vendor.to_ascii_lowercase();
        if matches!(
            vl.as_str(),
            "microsoft" | "classes" | "policies" | "wow6432node" | "clients" | "registeredapplications"
        ) {
            continue;
        }
        let vsub = format!("Software\\{vendor}");
        let Some(vkey) = RegKey::open_read(RegHive::Hkcu, &vsub, RegView::Default) else {
            continue;
        };
        let children = vkey.subkey_names();
        let vals = vkey.value_names();
        if children.is_empty() && vals.is_empty() {
            emit(RegistryIssue {
                problem: "Obsolete Software Key".to_string(),
                data: vendor,
                hive: RegHive::Hkcu,
                view: RegView::Default,
                subkey: vsub,
                value_name: String::new(),
                action: RegFixAction::DeleteKey,
                selected: false,
            });
            continue;
        }
        for app in children {
            let asub = format!("{vsub}\\{app}");
            let Some(akey) = RegKey::open_read(RegHive::Hkcu, &asub, RegView::Default) else {
                continue;
            };
            if akey.subkey_names().is_empty() && akey.value_names().is_empty() {
                emit(RegistryIssue {
                    problem: "Obsolete Software Key".to_string(),
                    data: format!("{vendor}\\{app}"),
                    hive: RegHive::Hkcu,
                    view: RegView::Default,
                    subkey: asub,
                    value_name: String::new(),
                    action: RegFixAction::DeleteKey,
                    selected: false,
                });
            }
        }
    }
}

fn scan_start_menu_order(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkey = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\MenuOrder\\Start Menu";
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    if let Some(key) = RegKey::open_read(RegHive::Hkcu, subkey, RegView::Default) {
        if !key.value_names().is_empty() || !key.subkey_names().is_empty() {
            emit(RegistryIssue {
                problem: "Start Menu Ordering Cache".to_string(),
                data: "MenuOrder\\Start Menu".to_string(),
                hive: RegHive::Hkcu,
                view: RegView::Default,
                subkey: subkey.to_string(),
                value_name: String::new(),
                action: RegFixAction::DeleteKey,
                selected: false,
            });
        }
    }
}

fn scan_sound_events(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let apps_sub = "AppEvents\\Schemes\\Apps";
    let Some(apps_key) = RegKey::open_read(RegHive::Hkcu, apps_sub, RegView::Default) else {
        return;
    };
    for app in apps_key.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let app_path = format!("{apps_sub}\\{app}");
        let Some(ak) = RegKey::open_read(RegHive::Hkcu, &app_path, RegView::Default) else {
            continue;
        };
        for evt in ak.subkey_names() {
            let cur_sub = format!("{app_path}\\{evt}\\.Current");
            let Some(ck) = RegKey::open_read(RegHive::Hkcu, &cur_sub, RegView::Default) else {
                continue;
            };
            let Some(wav) = ck.read_string("") else {
                continue;
            };
            if wav.trim().is_empty() {
                continue;
            }
            let resolved = if !wav.contains('\\') && !wav.contains('/') && !wav.contains(':') {
                format!("%SystemRoot%\\Media\\{}", wav.trim())
            } else {
                wav.clone()
            };
            let Some(path) = extract_local_file_path(&resolved) else {
                continue;
            };
            if !path_exists_wow64_aware(&path) {
                emit(RegistryIssue {
                    problem: "Missing Sound Event File".to_string(),
                    data: wav,
                    hive: RegHive::Hkcu,
                    view: RegView::Default,
                    subkey: cur_sub,
                    value_name: String::new(),
                    action: RegFixAction::DeleteValue,
                    selected: true,
                });
            }
        }
    }
}

fn scan_services(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let base = "SYSTEM\\CurrentControlSet\\Services";
    let Some(root) = RegKey::open_read(RegHive::Hklm, base, RegView::Key64) else {
        return;
    };
    for svc in root.subkey_names() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let svc_sub = format!("{base}\\{svc}");
        let Some(key) = RegKey::open_read(RegHive::Hklm, &svc_sub, RegView::Key64) else {
            continue;
        };
        // Only inspect user-mode services (Type 16 or 32) — never touch kernel drivers.
        let svc_type = key.read_dword("Type").unwrap_or(0);
        if svc_type != 16 && svc_type != 32 {
            continue;
        }
        let Some(img_raw) = key.read_string("ImagePath") else {
            continue;
        };
        let normalized = normalize_service_image_path(&img_raw);
        let Some(path) = extract_local_file_path(&normalized) else {
            continue;
        };
        if is_protected_system_path(&path) {
            continue;
        }
        if !path_exists_wow64_aware(&path) {
            emit(RegistryIssue {
                problem: "Invalid Service ImagePath".to_string(),
                data: img_raw,
                hive: RegHive::Hklm,
                view: RegView::Key64,
                subkey: svc_sub,
                value_name: String::new(),
                action: RegFixAction::DeleteKey,
                selected: false,
            });
        }
    }
}

fn scan_help_files(cancel: &AtomicBool, emit: &mut impl FnMut(RegistryIssue)) {
    let subkeys = [
        "SOFTWARE\\Microsoft\\Windows\\HTML Help",
        "SOFTWARE\\Microsoft\\Windows\\Help",
    ];
    for subkey in subkeys {
        for view in [RegView::Key64, RegView::Key32] {
            let Some(key) = RegKey::open_read(RegHive::Hklm, subkey, view) else {
                continue;
            };
            for val_name in key.value_names() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Some(dir_val) = key.read_string(&val_name) else {
                    continue;
                };
                if dir_val.trim().is_empty() {
                    continue;
                }
                let candidate = if val_name.to_ascii_lowercase().ends_with(".chm")
                    || val_name.to_ascii_lowercase().ends_with(".hlp")
                {
                    format!("{}\\{}", dir_val.trim_end_matches('\\'), val_name)
                } else {
                    dir_val.clone()
                };
                let Some(path) = extract_local_file_path(&candidate) else {
                    continue;
                };
                if !path_exists_wow64_aware(&path) {
                    emit(RegistryIssue {
                        problem: "Missing Help File".to_string(),
                        data: candidate,
                        hive: RegHive::Hklm,
                        view,
                        subkey: subkey.to_string(),
                        value_name: val_name,
                        action: RegFixAction::DeleteValue,
                        selected: true,
                    });
                }
            }
        }
    }
}

/// Generate a standard Windows Registry Editor v5.00 `.reg` backup covering all selected issues.
pub fn backup_issues_to_reg(issues: &[&RegistryIssue], path: &PathBuf) -> Result<(), String> {
    let mut out = String::from("Windows Registry Editor Version 5.00\n\n");
    let mut grouped_values: std::collections::BTreeMap<(String, String), Vec<String>> =
        std::collections::BTreeMap::new();
    let mut exported_key_trees = HashSet::new();

    for issue in issues {
        match issue.action {
            RegFixAction::DeleteValue => {
                let Some(key) = RegKey::open_read(issue.hive, &issue.subkey, issue.view) else {
                    continue;
                };
                if let Some((val_type, data)) = key.read_raw_value(&issue.value_name) {
                    let export_sub = reg_export_subkey(issue.hive, &issue.subkey, issue.view);
                    let group_key = (issue.hive.full_name().to_string(), export_sub);
                    grouped_values
                        .entry(group_key)
                        .or_default()
                        .push(format_reg_value_line(&issue.value_name, val_type, &data));
                }
            }
            RegFixAction::DeleteKey => {
                let tree_id = format!(
                    "{}|{:?}|{}",
                    issue.hive.short_name(),
                    issue.view,
                    issue.subkey.to_ascii_lowercase()
                );
                if exported_key_trees.insert(tree_id) {
                    export_key_recursive(issue.hive, &issue.subkey, issue.view, &mut out, 0);
                }
            }
        }
    }

    for ((hive_name, subkey), lines) in grouped_values {
        out.push_str(&format!("[{hive_name}\\{subkey}]\n"));
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
        out.push('\n');
    }

    write_reg_file_utf16(path, &out)
}

fn export_key_recursive(
    hive: RegHive,
    subkey: &str,
    view: RegView,
    out: &mut String,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    let Some(key) = RegKey::open_read(hive, subkey, view) else {
        return;
    };
    let export_sub = reg_export_subkey(hive, subkey, view);
    out.push_str(&format!("[{}\\{export_sub}]\n", hive.full_name()));
    for val_name in key.value_names() {
        if let Some((val_type, data)) = key.read_raw_value(&val_name) {
            out.push_str(&format_reg_value_line(&val_name, val_type, &data));
            out.push('\n');
        }
    }
    out.push('\n');
    for child in key.subkey_names() {
        export_key_recursive(hive, &format!("{subkey}\\{child}"), view, out, depth + 1);
    }
}

/// Apply fixes for the given selected issues and return a summary.
pub fn fix_issues(issues: &[RegistryIssue]) -> (FixSummary, Vec<usize>) {
    let mut fixed = 0usize;
    let mut failed = 0usize;
    let mut first_error = None;
    let mut fixed_indices = Vec::new();

    for (idx, issue) in issues.iter().enumerate() {
        if !issue.selected {
            continue;
        }
        let result = match issue.action {
            RegFixAction::DeleteValue => {
                reg_delete_value(issue.hive, &issue.subkey, &issue.value_name, issue.view)
            }
            RegFixAction::DeleteKey => reg_delete_tree(issue.hive, &issue.subkey, issue.view),
        };
        match result {
            Ok(()) | Err(2) | Err(3) => {
                // Treat ERROR_FILE_NOT_FOUND (2) / ERROR_PATH_NOT_FOUND (3) as already removed.
                fixed += 1;
                fixed_indices.push(idx);
            }
            Err(code) => {
                failed += 1;
                if first_error.is_none() {
                    let hint = if code == 5 {
                        "Access denied (protected Windows / TrustedInstaller key, or insufficient permissions)."
                    } else {
                        "Registry modification failed."
                    };
                    first_error = Some(format!("Error {code}: {hint}"));
                }
            }
        }
    }

    (
        FixSummary {
            fixed,
            failed,
            first_error,
        },
        fixed_indices,
    )
}
