//! Uninstall Manager: reads installed programs from Windows Uninstall registry keys,
//! supports sorting/filtering, uninstalling, repairing, renaming, deleting orphaned entries,
//! opening install locations, and exporting to TXT/CSV.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::format::{format_bytes, format_install_date};
use crate::win_util::{
    expand_env_vars, launch_uninstall_command, open_with_shell, reg_delete_tree, reg_key_exists,
    spawn_uninstall_command, RegHive, RegKey, RegView,
};

#[derive(Debug, Clone)]
pub struct InstalledProgram {
    pub hive: RegHive,
    pub view: RegView,
    pub subkey: String,
    pub name: String,
    pub publisher: String,
    pub install_date_raw: String,
    pub install_date_display: String,
    pub size_bytes: u64,
    pub version: String,
    pub uninstall_string: String,
    pub quiet_uninstall_string: String,
    pub modify_path: String,
    pub install_location: String,
    pub display_icon: String,
    pub is_store_app: bool,
    pub appx_full_name: String,
}

impl InstalledProgram {
    pub fn scope_label(&self) -> &'static str {
        if self.is_store_app {
            return "Microsoft Store";
        }
        match (self.hive, self.view) {
            (RegHive::Hkcu, _) => "Current User",
            (RegHive::Hklm, RegView::Key32) => "All Users (32-bit)",
            _ => "All Users (64-bit)",
        }
    }

    pub fn unique_id(&self) -> String {
        if self.is_store_app {
            return format!("APPX|{}", self.appx_full_name);
        }
        format!(
            "{}|{:?}|{}",
            self.hive.short_name(),
            self.view,
            self.subkey
        )
    }
}

/// Enumerate all installed programs across HKLM (64/32-bit) and HKCU.
pub fn scan_installed_programs(include_system: bool) -> Vec<InstalledProgram> {
    const SOURCES: &[(RegHive, &str, RegView)] = &[
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            RegView::Key64,
        ),
        (
            RegHive::Hklm,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            RegView::Key32,
        ),
        (
            RegHive::Hkcu,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            RegView::Default,
        ),
    ];

    let mut seen = HashSet::new();
    let mut programs = Vec::new();

    for &(hive, base_path, view) in SOURCES {
        let Some(base_key) = RegKey::open_read(hive, base_path, view) else {
            continue;
        };
        for key_name in base_key.subkey_names() {
            let subkey = format!("{base_path}\\{key_name}");
            let dedup_id = format!("{}|{:?}|{}", hive.short_name(), view, subkey.to_ascii_lowercase());
            if !seen.insert(dedup_id) {
                continue;
            }
            let Some(app_key) = RegKey::open_read(hive, &subkey, view) else {
                continue;
            };
            let Some(name) = app_key.read_string("DisplayName") else {
                continue;
            };
            let name = name.trim().to_string();
            if name.is_empty() {
                continue;
            }

            let uninstall_string = app_key.read_string("UninstallString").unwrap_or_default();
            let quiet_uninstall_string = app_key
                .read_string("QuietUninstallString")
                .unwrap_or_default();
            let raw_modify = app_key.read_string("ModifyPath").unwrap_or_default();
            let no_modify = app_key.read_dword("NoModify").unwrap_or(0) == 1;
            let no_repair = app_key.read_dword("NoRepair").unwrap_or(0) == 1;
            let no_remove = app_key.read_dword("NoRemove").unwrap_or(0) == 1;
            let modify_path = if no_modify && no_repair {
                String::new()
            } else {
                raw_modify
            };
            let sys_comp = app_key.read_dword("SystemComponent").unwrap_or(0) == 1;
            let parent_key = app_key.read_string("ParentKeyName").unwrap_or_default();
            let release_type = app_key
                .read_string("ReleaseType")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let is_update = !parent_key.is_empty()
                || release_type.contains("update")
                || release_type.contains("hotfix")
                || release_type.contains("service pack");

            let is_system_component = sys_comp || is_update || no_remove;
            if is_system_component && !include_system {
                continue;
            }
            // Hide entries without any uninstall string unless system components are shown.
            if uninstall_string.trim().is_empty()
                && quiet_uninstall_string.trim().is_empty()
                && !include_system
            {
                continue;
            }

            let publisher = app_key
                .read_string("Publisher")
                .unwrap_or_default()
                .trim()
                .to_string();
            let version = app_key
                .read_string("DisplayVersion")
                .unwrap_or_default()
                .trim()
                .to_string();
            let install_date_raw = app_key
                .read_string("InstallDate")
                .unwrap_or_default()
                .trim()
                .to_string();
            let install_date_display = format_install_date(&install_date_raw);
            let est_kb = app_key.read_dword("EstimatedSize").unwrap_or(0) as u64;
            let install_location = app_key
                .read_string("InstallLocation")
                .unwrap_or_default()
                .trim()
                .to_string();
            let display_icon = app_key
                .read_string("DisplayIcon")
                .unwrap_or_default()
                .trim()
                .to_string();

            programs.push(InstalledProgram {
                hive,
                view,
                subkey,
                name,
                publisher,
                install_date_raw,
                install_date_display,
                size_bytes: est_kb.saturating_mul(1024),
                version,
                uninstall_string,
                quiet_uninstall_string,
                modify_path,
                install_location,
                display_icon,
                is_store_app: false,
                appx_full_name: String::new(),
            });
        }
    }

    programs.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    programs
}

/// Clean raw AppX `CN=..., O=..., L=...` Publisher strings into readable display names.
pub fn format_store_publisher(raw_pub: &str, pkg_name: &str) -> String {
    let trimmed = raw_pub.trim();
    if let Some(rest) = trimmed.strip_prefix("CN=") {
        let cn = rest.split(',').next().unwrap_or("").trim();
        let looks_like_guid = cn.len() >= 32
            && cn.bytes().filter(|&b| b == b'-').count() >= 4
            && cn.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
        if !cn.is_empty() && !looks_like_guid {
            return cn.to_string();
        }
        // Fallback to O= organization field if present.
        for part in trimmed.split(',') {
            if let Some(org) = part.trim().strip_prefix("O=") {
                let o = org.trim();
                if !o.is_empty() {
                    return o.to_string();
                }
            }
        }
        // Fallback to package vendor prefix (e.g. `NVIDIACorp.NVIDIAControlPanel` -> `NVIDIACorp`).
        if let Some((vendor, _)) = pkg_name.split_once('.') {
            if !vendor.is_empty() {
                return vendor.to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Scan removable Microsoft Store (UWP / AppX) apps via PowerShell `Get-AppxPackage`.
pub fn scan_store_apps() -> Result<Vec<InstalledProgram>, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let script = "Get-AppxPackage | Where-Object { -not $_.IsFramework -and $_.NonRemovable -ne $true -and $_.SignatureKind -ne 'System' } | Select-Object Name, Publisher, Version, PackageFullName, InstallLocation | ConvertTo-Json -Compress";
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to query Microsoft Store apps: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Microsoft Store app query failed.".to_string()
        } else {
            format!("Microsoft Store app query failed: {err}")
        });
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let val = serde_json::from_str::<serde_json::Value>(trimmed)
        .map_err(|e| format!("Could not parse Microsoft Store apps list: {e}"))?;
    let items: Vec<serde_json::Value> = match val {
        serde_json::Value::Array(arr) => arr,
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for item in items {
        let full = item.get("PackageFullName").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let name = item.get("Name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if full.is_empty() || name.is_empty() {
            continue;
        }
        let raw_pub = item.get("Publisher").and_then(|v| v.as_str()).unwrap_or("");
        let publisher = format_store_publisher(raw_pub, &name);
        let version = item.get("Version").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let loc = item.get("InstallLocation").and_then(|v| v.as_str()).unwrap_or("").to_string();
        out.push(InstalledProgram {
            hive: RegHive::Hkcu,
            view: RegView::Default,
            subkey: String::new(),
            name,
            publisher,
            install_date_raw: String::new(),
            install_date_display: String::new(),
            size_bytes: 0,
            version,
            uninstall_string: format!("Remove-AppxPackage -Package '{full}'"),
            quiet_uninstall_string: String::new(),
            modify_path: String::new(),
            install_location: loc,
            display_icon: String::new(),
            is_store_app: true,
            appx_full_name: full,
        });
    }
    Ok(out)
}

/// Normalize MSI uninstall commands (`/I{GUID}` or `/I {GUID}` -> `/X{GUID}`).
pub fn normalize_msi_uninstall(cmd: &str) -> String {
    let lower = cmd.to_ascii_lowercase();
    if lower.contains("msiexec") {
        let bytes = cmd.as_bytes();
        let mut i = 0;
        while i + 2 <= bytes.len() {
            if bytes[i] == b'/' && (bytes[i + 1] == b'I' || bytes[i + 1] == b'i') {
                let next = bytes.get(i + 2).copied();
                if matches!(next, Some(b'{') | Some(b' ') | Some(b'\t') | None) {
                    let mut out = cmd[..i].to_string();
                    out.push_str("/X");
                    out.push_str(&cmd[i + 2..]);
                    return out;
                }
            }
            i += 1;
        }
    }
    cmd.to_string()
}

/// Launch a program's uninstaller and return an optional watcher channel that fires when the
/// uninstaller exits (and again if a stub spawned a child wizard that removes the registry key later).
pub fn run_uninstall(
    program: &InstalledProgram,
) -> Result<Option<crossbeam_channel::Receiver<String>>, String> {
    if program.is_store_app {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let esc = program.appx_full_name.replace('\'', "''");
        let output = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &format!("Remove-AppxPackage -Package '{esc}'"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to remove Store app: {e}"))?;
        if output.status.success() {
            return Ok(None);
        } else {
            return Err(format!(
                "Failed to remove Store app: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    let cmd = if program.uninstall_string.trim().is_empty() {
        &program.quiet_uninstall_string
    } else {
        &program.uninstall_string
    };
    let normalized = normalize_msi_uninstall(cmd);
    let mut child = spawn_uninstall_command(&normalized)?;
    let (tx, rx) = crossbeam_channel::unbounded();
    let hive = program.hive;
    let view = program.view;
    let subkey = program.subkey.clone();
    let name = program.name.clone();

    std::thread::spawn(move || {
        // 1. Wait for the launched uninstaller process to finish and trigger an immediate refresh.
        let _ = child.wait();
        let _ = tx.send(name.clone());

        // 2. If the entry still exists (e.g. NSIS/Inno stub spawned a child GUI wizard),
        //    keep watching lightly for up to 3 minutes and auto-refresh once removed.
        if !subkey.is_empty() && reg_key_exists(hive, &subkey, view) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
            while std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1500));
                if !reg_key_exists(hive, &subkey, view) {
                    let _ = tx.send(name);
                    break;
                }
            }
        }
    });

    Ok(Some(rx))
}

pub fn run_repair(program: &InstalledProgram) -> Result<(), String> {
    if program.modify_path.trim().is_empty() {
        return Err("This program does not provide a Repair/Modify command.".to_string());
    }
    launch_uninstall_command(&program.modify_path)
}

pub fn rename_entry(program: &InstalledProgram, new_name: &str) -> Result<(), String> {
    if program.is_store_app {
        return Err("Microsoft Store apps cannot be renamed.".to_string());
    }
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Program name cannot be empty.".to_string());
    }
    let key = RegKey::open_write(program.hive, &program.subkey, program.view)
        .map_err(|code| format!("Registry write failed (code {code}). Run as Administrator for All Users entries."))?;
    key.write_string("DisplayName", trimmed)
        .map_err(|code| format!("Failed to update DisplayName (code {code})."))
}

pub fn delete_entry(program: &InstalledProgram) -> Result<(), String> {
    if program.is_store_app {
        return Err("Use Uninstall to remove Microsoft Store apps.".to_string());
    }
    reg_delete_tree(program.hive, &program.subkey, program.view).map_err(|code| {
        format!("Failed to delete uninstall entry (code {code}). Run as Administrator for All Users entries.")
    })
}

pub fn open_install_location(program: &InstalledProgram) -> Result<(), String> {
    let loc = expand_env_vars(program.install_location.trim().trim_matches('"'));
    if !loc.is_empty() && Path::new(&loc).exists() {
        open_with_shell(&loc);
        return Ok(());
    }
    Err("Install location folder is not available for this entry.".to_string())
}

/// Compare version strings naturally segment-by-segment (e.g. `"2.0"` < `"10.0"`).
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    fn split_segments(s: &str) -> Vec<&str> {
        s.split(['.', '-', '_']).filter(|p| !p.is_empty()).collect()
    }
    let pa = split_segments(a);
    let pb = split_segments(b);
    for i in 0..pa.len().max(pb.len()) {
        match (pa.get(i), pb.get(i)) {
            (Some(sa), Some(sb)) => {
                let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    _ => sa.to_ascii_lowercase().cmp(&sb.to_ascii_lowercase()),
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (None, None) => break,
        }
    }
    std::cmp::Ordering::Equal
}

fn sanitize_export_field(s: &str) -> String {
    s.replace(['\r', '\n', '\t'], " ")
}

/// Export the installed programs list to a TXT or CSV file.
pub fn export_programs(programs: &[InstalledProgram], path: &PathBuf) -> Result<(), String> {
    let is_csv = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("csv"))
        .unwrap_or(false);

    let mut out = String::new();
    if is_csv {
        out.push_str("Program,Publisher,Installed On,Size,Version,Scope\r\n");
        for p in programs {
            out.push_str(&format!(
                "\"{}\",\"{}\",\"{}\",\"{}\",\"{}\",\"{}\"\r\n",
                sanitize_export_field(&p.name).replace('"', "\"\""),
                sanitize_export_field(&p.publisher).replace('"', "\"\""),
                p.install_date_display,
                if p.size_bytes > 0 {
                    format_bytes(p.size_bytes)
                } else {
                    String::new()
                },
                sanitize_export_field(&p.version).replace('"', "\"\""),
                p.scope_label(),
            ));
        }
    } else {
        out.push_str("Program\tPublisher\tInstalled On\tSize\tVersion\tScope\r\n");
        for p in programs {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\r\n",
                sanitize_export_field(&p.name),
                sanitize_export_field(&p.publisher),
                p.install_date_display,
                if p.size_bytes > 0 {
                    format_bytes(p.size_bytes)
                } else {
                    String::new()
                },
                sanitize_export_field(&p.version),
                p.scope_label(),
            ));
        }
    }
    fs::write(path, out).map_err(|e| format!("Failed to export list: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_msi_uninstall() {
        assert_eq!(
            normalize_msi_uninstall("MsiExec.exe /I{ABCDEF01-2345-6789-0123-456789ABCDEF}"),
            "MsiExec.exe /X{ABCDEF01-2345-6789-0123-456789ABCDEF}"
        );
        assert_eq!(
            normalize_msi_uninstall("MsiExec.exe /I {ABCDEF01}"),
            "MsiExec.exe /X {ABCDEF01}"
        );
        assert_eq!(
            normalize_msi_uninstall("MsiExec.exe /install"),
            "MsiExec.exe /install"
        );
        assert_eq!(
            normalize_msi_uninstall("\"C:\\Program Files\\App\\uninstall.exe\" /S"),
            "\"C:\\Program Files\\App\\uninstall.exe\" /S"
        );
    }

    #[test]
    fn test_format_store_publisher() {
        assert_eq!(
            format_store_publisher(
                "CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US",
                "Microsoft.Windows.DevHome"
            ),
            "Microsoft Corporation"
        );
        assert_eq!(
            format_store_publisher(
                "CN=D6816951-877F-493B-B4EE-41AB9419C326",
                "NVIDIACorp.NVIDIAControlPanel"
            ),
            "NVIDIACorp"
        );
        assert_eq!(
            format_store_publisher("Simple Publisher", "Foo.Bar"),
            "Simple Publisher"
        );
    }

    #[test]
    fn test_compare_versions() {
        assert_eq!(compare_versions("2.0", "10.0"), std::cmp::Ordering::Less);
        assert_eq!(compare_versions("1.2.3", "1.2.3"), std::cmp::Ordering::Equal);
        assert_eq!(compare_versions("1.10.0", "1.2.9"), std::cmp::Ordering::Greater);
        assert_eq!(compare_versions("1.0", "1.0.1"), std::cmp::Ordering::Less);
    }
}
