//! Safe Win32 utilities: registry access, elevation check, recycle bin, clipboard,
//! process enumeration, path extraction, and standard `.reg` backup export.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE,
    MAX_PATH,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ,
    KEY_SET_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY, KEY_WRITE, REG_BINARY, REG_DWORD,
    REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHEmptyRecycleBinW, SHGetFileInfoW, SHQueryRecycleBinW, ShellExecuteW,
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHQUERYRBINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, FindWindowExW, GetIconInfo, IsWindowVisible, PostMessageW, HICON, ICONINFO,
    SW_SHOWNORMAL, WM_CLOSE,
};

/// Encode a Rust string as a null-terminated UTF-16 vector.
pub fn to_wide(s: &str) -> Vec<u16> {
    OsString::from(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Convert a null-terminated or sliced UTF-16 buffer to a Rust `String`.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..end])
        .to_string_lossy()
        .into_owned()
}

/// Expand Windows environment variables like `%SystemRoot%` or `%LOCALAPPDATA%`.
pub fn expand_env_vars(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let wide = to_wide(input);
    unsafe {
        let needed = ExpandEnvironmentStringsW(wide.as_ptr(), ptr::null_mut(), 0);
        if needed == 0 {
            return input.to_string();
        }
        let mut out = vec![0u16; needed as usize];
        let written = ExpandEnvironmentStringsW(wide.as_ptr(), out.as_mut_ptr(), needed);
        if written == 0 {
            return input.to_string();
        }
        from_wide(&out)
    }
}

/// Return a lowercase set of currently running executable filenames (e.g. `chrome.exe`).
pub fn running_process_names() -> HashSet<String> {
    let mut set = HashSet::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == (-1isize as HANDLE) || snap.is_null() {
            return set;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let name = from_wide(&entry.szExeFile).to_ascii_lowercase();
                if !name.is_empty() {
                    set.insert(name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    set
}

/// Returns `true` if any visible Windows File Explorer folder window is currently open.
/// Checks only `CabinetWClass` / `ExploreWClass` (never the desktop or taskbar shell).
pub fn has_explorer_file_windows() -> bool {
    for cls in ["CabinetWClass", "ExploreWClass"] {
        let wide = to_wide(cls);
        let mut prev = ptr::null_mut();
        loop {
            let hwnd = unsafe { FindWindowExW(ptr::null_mut(), prev, wide.as_ptr(), ptr::null()) };
            if hwnd.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(hwnd) } != 0 {
                return true;
            }
            prev = hwnd;
        }
    }
    false
}

/// Gracefully close all open Windows File Explorer folder windows (`WM_CLOSE`).
/// Leaves `explorer.exe`, the desktop, Start Menu, and taskbar untouched.
pub fn close_explorer_file_windows() {
    for cls in ["CabinetWClass", "ExploreWClass"] {
        let wide = to_wide(cls);
        let mut prev = ptr::null_mut();
        let mut hwnds = Vec::new();
        loop {
            let hwnd = unsafe { FindWindowExW(ptr::null_mut(), prev, wide.as_ptr(), ptr::null()) };
            if hwnd.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(hwnd) } != 0 {
                hwnds.push(hwnd);
            }
            prev = hwnd;
        }
        for hwnd in hwnds {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

/// Safely close a list of running application executables (graceful first, then `/F /T` fallback).
/// Handles the sentinel `"explorer_windows"` by closing only open File Explorer folder windows.
/// Refuses to terminate critical Windows processes or LiteCleaner itself.
pub fn close_running_processes(exes: &[String], cancel: &std::sync::atomic::AtomicBool) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    if exes.iter().any(|e| e.eq_ignore_ascii_case("explorer_windows")) {
        close_explorer_file_windows();
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline && has_explorer_file_windows() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PROTECTED: &[&str] = &[
        "explorer.exe",
        "explorer_windows",
        "svchost.exe",
        "dwm.exe",
        "csrss.exe",
        "wininit.exe",
        "winlogon.exe",
        "services.exe",
        "lsass.exe",
        "smss.exe",
        "system",
        "litecleaner.exe",
    ];

    let targets: Vec<String> = exes
        .iter()
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty() && !PROTECTED.contains(&e.as_str()))
        .collect();
    if targets.is_empty() {
        return;
    }

    // 1. Attempt graceful close first.
    for exe in &targets {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let _ = Command::new("taskkill.exe")
            .args(["/IM", exe])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }

    // 2. Wait up to 1.5s for graceful exit.
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let active = running_process_names();
        if targets.iter().all(|t| !active.contains(t)) {
            std::thread::sleep(Duration::from_millis(200));
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    // 3. Force-close any stubborn remaining processes (including helper/renderer children).
    let active = running_process_names();
    for exe in &targets {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if active.contains(exe) {
            let _ = Command::new("taskkill.exe")
                .args(["/F", "/IM", exe, "/T"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
    }
    std::thread::sleep(Duration::from_millis(250));
}

/// Query Recycle Bin item count and total size in bytes across all drives.
pub fn query_recycle_bin() -> (u64, u64) {
    unsafe {
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };
        if SHQueryRecycleBinW(ptr::null(), &mut info) == 0 {
            (info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64)
        } else {
            (0, 0)
        }
    }
}

/// Empty the Windows Recycle Bin silently across all drives.
pub fn empty_recycle_bin() -> bool {
    unsafe {
        let hr = SHEmptyRecycleBinW(
            ptr::null_mut(),
            ptr::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        );
        // S_OK (0) or E_UNEXPECTED (0x8000FFFF) when already empty on some Windows builds.
        hr == 0 || (hr as u32) == 0x8000_FFFF
    }
}

/// Clear the Windows Clipboard.
pub fn clear_clipboard() -> bool {
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return false;
        }
        let ok = EmptyClipboard() != 0;
        CloseClipboard();
        ok
    }
}

/// Open a folder or file in Windows Explorer / default shell handler.
pub fn open_with_shell(path: &str) {
    let op = to_wide("open");
    let target = to_wide(path);
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Spawn an elevated command or shell execute for uninstall strings and return its handle.
pub fn spawn_uninstall_command(cmd: &str) -> Result<std::process::Child, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("Empty uninstall command.".to_string());
    }
    let (exe, args) = split_command_line(trimmed);
    let expanded_exe = expand_env_vars(&exe);

    // Use std::process::Command directly via cmd.exe fallback only if needed,
    // so quoting and arguments behave identically to Windows Add/Remove Programs.
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let mut command = Command::new(&expanded_exe);
    if !args.is_empty() {
        command.raw_arg(args);
    }
    command
        .spawn()
        .or_else(|_| {
            // Fallback through cmd.exe wrapped in outer quotes so paths with spaces work.
            Command::new("cmd.exe")
                .raw_arg(format!("/C \"{trimmed}\""))
                .spawn()
        })
        .map_err(|e| format!("Failed to launch uninstaller: {e}"))
}

/// Run an elevated command or shell execute for uninstall strings.
pub fn launch_uninstall_command(cmd: &str) -> Result<(), String> {
    spawn_uninstall_command(cmd).map(|_| ())
}

/// Split a Windows command line into `(executable, rest_of_args)`.
pub fn split_command_line(cmd: &str) -> (String, String) {
    let s = cmd.trim();
    if let Some(rest) = s.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
        return (rest.to_string(), String::new());
    }
    // Check known executable/library extensions first to preserve unquoted spaces in paths.
    let lower = s.to_ascii_lowercase();
    for ext in [
        ".exe", ".dll", ".ocx", ".tlb", ".olb", ".ax", ".cpl", ".drv", ".sys", ".msi", ".bat",
        ".cmd", ".com", ".chm", ".hlp", ".wav", ".ico", ".scr",
    ] {
        if let Some(idx) = lower.find(ext) {
            let split_at = idx + ext.len();
            if split_at == s.len()
                || matches!(s.as_bytes()[split_at], b' ' | b'\t' | b',' | b'"')
            {
                return (s[..split_at].to_string(), s[split_at..].trim().to_string());
            }
        }
    }
    if let Some(idx) = s.find(|c: char| c.is_ascii_whitespace()) {
        (s[..idx].to_string(), s[idx..].trim().to_string())
    } else {
        (s.to_string(), String::new())
    }
}

/// Extract a local filesystem path from a registry value (command line, DLL path, icon path).
/// Returns `None` for virtual/shell/system pseudo-paths, UNC paths, or commands that cannot
/// safely be checked for existence.
pub fn extract_local_file_path(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // Strip leading '@' (indirect resource strings like `@%SystemRoot%\system32\foo.dll,-100`)
    if let Some(stripped) = s.strip_prefix('@') {
        s = stripped.trim();
    }

    let lower = s.to_ascii_lowercase();
    // Skip virtual, store, URI, or relative pseudo-paths.
    for prefix in [
        "shell:",
        "ms-",
        "http://",
        "https://",
        "file://",
        "@{",
        "\\\\", // UNC network shares (avoid blocking on offline servers)
        "res://",
    ] {
        if lower.starts_with(prefix) {
            return None;
        }
    }

    // Check if the full unquoted, env-expanded path already exists on disk (handles any extension with spaces).
    let raw_no_idx = if let Some(comma) = s.rfind(',') {
        let tail = s[comma + 1..].trim();
        if !tail.is_empty() && tail.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit()) {
            s[..comma].trim()
        } else {
            s
        }
    } else {
        s
    };
    let full_expanded = expand_env_vars(raw_no_idx.trim_matches('"'));
    if full_expanded.len() >= 3
        && full_expanded.as_bytes()[0].is_ascii_alphabetic()
        && full_expanded.as_bytes()[1] == b':'
        && !full_expanded.starts_with("\\\\")
        && Path::new(&full_expanded).exists()
    {
        return Some(full_expanded);
    }

    // Extract the candidate executable/library portion.
    let candidate = if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        rest[..end].to_string()
    } else {
        // Handle icon index suffixes like `C:\path\file.dll,-101`
        let base = if let Some(comma) = s.rfind(',') {
            let tail = s[comma + 1..].trim();
            if !tail.is_empty()
                && tail
                    .trim_start_matches('-')
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            {
                &s[..comma]
            } else {
                s
            }
        } else {
            s
        };
        let (exe, _) = split_command_line(base);
        exe
    };

    let expanded = expand_env_vars(candidate.trim().trim_matches('"'));
    let exp_lower = expanded.to_ascii_lowercase();

    // Skip UNC after env expansion too.
    if expanded.starts_with("\\\\") {
        return None;
    }

    // Skip bare system commands that live on PATH without a full directory.
    if !expanded.contains('\\') && !expanded.contains('/') {
        return None;
    }

    // Must look like a Windows absolute path (e.g. `C:\...`).
    let bytes = expanded.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }

    // Skip generic wrapper hosts whose target is an argument.
    for wrapper in [
        "\\rundll32.exe",
        "\\msiexec.exe",
        "\\regsvr32.exe",
        "\\cmd.exe",
        "\\wscript.exe",
        "\\cscript.exe",
        "\\powershell.exe",
        "\\pwsh.exe",
        "\\mshta.exe",
        "\\javaw.exe",
    ] {
        let bare = &wrapper[1..];
        if exp_lower == bare || exp_lower.ends_with(wrapper) {
            return None;
        }
    }

    // Strip any trailing icon resource index inside quotes.
    let cleaned = if let Some(comma) = expanded.rfind(',') {
        let tail = expanded[comma + 1..].trim();
        if !tail.is_empty()
            && tail
                .trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            expanded[..comma].trim().to_string()
        } else {
            expanded
        }
    } else {
        expanded
    };

    Some(cleaned)
}

/// Strip a trailing COM TypeLib resource index suffix like `\1` or `\2` after a library extension.
/// Example: `C:\Program Files\App\foo.dll\2` -> `C:\Program Files\App\foo.dll`.
pub fn strip_typelib_resource_index(path: &str) -> String {
    let trimmed = path.trim();
    if let Some((head, tail)) = trimmed.rsplit_once('\\') {
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            let head_lower = head.to_ascii_lowercase();
            if [".dll", ".exe", ".ocx", ".tlb", ".olb", ".ax"]
                .iter()
                .any(|ext| head_lower.ends_with(ext))
            {
                return head.to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Normalize Windows service `ImagePath` formats like `\SystemRoot\...`, `\??\C:\...`,
/// and relative `system32\...` before passing to `extract_local_file_path`.
pub fn normalize_service_image_path(raw: &str) -> String {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("\\??\\") {
        return rest.to_string();
    }
    if lower.starts_with("\\systemroot\\") {
        return format!("%SystemRoot%\\{}", &s["\\systemroot\\".len()..]);
    }
    if lower.starts_with("system32\\") || lower.starts_with("syswow64\\") {
        return format!("%SystemRoot%\\{s}");
    }
    s.to_string()
}

/// Extract a local executable path from a Windows Shell `MuiCache` value name.
/// Handles unquoted paths with spaces like `C:\Program Files\App\foo.exe.FriendlyAppName`.
pub fn extract_mui_cache_path(value_name: &str) -> Option<String> {
    let mut trimmed = value_name
        .trim()
        .strip_suffix(".FriendlyAppName")
        .or_else(|| value_name.trim().strip_suffix(".ApplicationCompany"))
        .unwrap_or_else(|| value_name.trim())
        .trim();
    if let Some(stripped) = trimmed.strip_prefix('@') {
        trimmed = stripped.trim();
    }
    // Strip trailing resource index like `foo.dll,-101`
    if let Some(comma) = trimmed.rfind(',') {
        let tail = trimmed[comma + 1..].trim();
        if !tail.is_empty()
            && tail
                .trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_digit())
        {
            trimmed = trimmed[..comma].trim();
        }
    }
    let expanded = expand_env_vars(trimmed.trim_matches('"'));
    let bytes = expanded.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    if expanded.starts_with("\\\\") {
        return None;
    }
    let lower = expanded.to_ascii_lowercase();
    for wrapper in ["\\rundll32.exe", "\\msiexec.exe", "\\regsvr32.exe", "\\cmd.exe"] {
        if lower.ends_with(wrapper) {
            return None;
        }
    }
    Some(expanded)
}

/// Returns `true` only if the drive letter of `path` is a fixed local drive (`DRIVE_FIXED == 3`).
/// Prevents Registry Cleaner from flagging files on unplugged USB/optical/network drives.
pub fn is_on_fixed_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return false;
    }
    let root = format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
    let wide = to_wide(&root);
    const DRIVE_FIXED: u32 = 3;
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
}

/// Check if a path exists, accounting for Windows WOW64 `System32` / `SysWOW64` / `Sysnative`.
/// Only returns `false` (missing) when the drive is a fixed local drive.
pub fn path_exists_wow64_aware(path: &str) -> bool {
    if !is_on_fixed_drive(path) {
        return true; // Skip removable/offline drives conservatively.
    }
    let p = Path::new(path);
    if p.exists() {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    if let Some(idx) = lower.find("\\system32\\") {
        let prefix = &path[..idx];
        let rest = &path[idx + "\\system32\\".len()..];
        let syswow = format!("{prefix}\\SysWOW64\\{rest}");
        if Path::new(&syswow).exists() {
            return true;
        }
        let sysnative = format!("{prefix}\\Sysnative\\{rest}");
        if Path::new(&sysnative).exists() {
            return true;
        }
    }
    if let Some(idx) = lower.find("\\syswow64\\") {
        let prefix = &path[..idx];
        let rest = &path[idx + "\\syswow64\\".len()..];
        let sys32 = format!("{prefix}\\System32\\{rest}");
        if Path::new(&sys32).exists() {
            return true;
        }
    }
    false
}

/// Registry root hive abstraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegHive {
    Hkcr,
    Hkcu,
    Hklm,
}

impl RegHive {
    pub fn raw(self) -> HKEY {
        match self {
            RegHive::Hkcr => HKEY_CLASSES_ROOT,
            RegHive::Hkcu => HKEY_CURRENT_USER,
            RegHive::Hklm => HKEY_LOCAL_MACHINE,
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            RegHive::Hkcr => "HKCR",
            RegHive::Hkcu => "HKCU",
            RegHive::Hklm => "HKLM",
        }
    }

    pub fn full_name(self) -> &'static str {
        match self {
            RegHive::Hkcr => "HKEY_CLASSES_ROOT",
            RegHive::Hkcu => "HKEY_CURRENT_USER",
            RegHive::Hklm => "HKEY_LOCAL_MACHINE",
        }
    }
}

/// Registry WOW64 view selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegView {
    Default,
    Key64,
    Key32,
}

impl RegView {
    fn flags(self) -> u32 {
        match self {
            RegView::Default => 0,
            RegView::Key64 => KEY_WOW64_64KEY,
            RegView::Key32 => KEY_WOW64_32KEY,
        }
    }
}

/// RAII wrapper around a Win32 `HKEY`.
pub struct RegKey {
    handle: HKEY,
}

impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                RegCloseKey(self.handle);
            }
        }
    }
}

impl RegKey {
    pub fn open_read(hive: RegHive, subkey: &str, view: RegView) -> Option<Self> {
        let wide = to_wide(subkey);
        let mut handle: HKEY = ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                hive.raw(),
                wide.as_ptr(),
                0,
                KEY_READ | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | view.flags(),
                &mut handle,
            )
        };
        if status == ERROR_SUCCESS {
            Some(Self { handle })
        } else {
            None
        }
    }

    pub fn open_write(hive: RegHive, subkey: &str, view: RegView) -> Result<Self, u32> {
        let wide = to_wide(subkey);
        let mut handle: HKEY = ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                hive.raw(),
                wide.as_ptr(),
                0,
                KEY_READ | KEY_WRITE | KEY_SET_VALUE | view.flags(),
                &mut handle,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(Self { handle })
        } else {
            Err(status)
        }
    }

    pub fn subkey_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut index: u32 = 0;
        let mut buf = vec![0u16; MAX_PATH as usize + 64];
        loop {
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.handle,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS {
                out.push(from_wide(&buf[..len as usize]));
            }
            index += 1;
        }
        out
    }

    pub fn value_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut index: u32 = 0;
        let mut buf = vec![0u16; 1024];
        loop {
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    self.handle,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_MORE_DATA {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if status == ERROR_SUCCESS {
                out.push(from_wide(&buf[..len as usize]));
            }
            index += 1;
        }
        out
    }

    pub fn read_raw_value(&self, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let wide_name = to_wide(name);
        let name_ptr = if name.is_empty() {
            ptr::null()
        } else {
            wide_name.as_ptr()
        };
        let mut val_type: REG_VALUE_TYPE = 0;
        let mut size: u32 = 0;
        let st = unsafe {
            RegQueryValueExW(
                self.handle,
                name_ptr,
                ptr::null_mut(),
                &mut val_type,
                ptr::null_mut(),
                &mut size,
            )
        };
        if st != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let st = unsafe {
            RegQueryValueExW(
                self.handle,
                name_ptr,
                ptr::null_mut(),
                &mut val_type,
                buf.as_mut_ptr(),
                &mut size,
            )
        };
        if st != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(size as usize);
        Some((val_type, buf))
    }

    pub fn read_string(&self, name: &str) -> Option<String> {
        let (val_type, buf) = self.read_raw_value(name)?;
        if val_type != REG_SZ && val_type != REG_EXPAND_SZ {
            return None;
        }
        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(from_wide(&u16s))
    }

    pub fn read_dword(&self, name: &str) -> Option<u32> {
        let (val_type, buf) = self.read_raw_value(name)?;
        if val_type != REG_DWORD || buf.len() < 4 {
            return None;
        }
        Some(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
    }

    pub fn write_string(&self, name: &str, value: &str) -> Result<(), u32> {
        self.write_string_with_type(name, value, REG_SZ)
    }

    pub fn write_string_with_type(
        &self,
        name: &str,
        value: &str,
        val_type: REG_VALUE_TYPE,
    ) -> Result<(), u32> {
        let wide_name = to_wide(name);
        let wide_val = to_wide(value);
        let byte_len = (wide_val.len() * 2) as u32;
        let effective_type = if val_type == REG_EXPAND_SZ {
            REG_EXPAND_SZ
        } else {
            REG_SZ
        };
        let status = unsafe {
            RegSetValueExW(
                self.handle,
                if name.is_empty() {
                    ptr::null()
                } else {
                    wide_name.as_ptr()
                },
                0,
                effective_type,
                wide_val.as_ptr() as *const u8,
                byte_len,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(status)
        }
    }

    pub fn delete_value(&self, name: &str) -> Result<(), u32> {
        let wide_name = to_wide(name);
        let status = unsafe {
            RegDeleteValueW(
                self.handle,
                if name.is_empty() {
                    ptr::null()
                } else {
                    wide_name.as_ptr()
                },
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(status)
        }
    }
}

pub fn reg_key_exists(hive: RegHive, subkey: &str, view: RegView) -> bool {
    let wide = to_wide(subkey);
    let mut handle: HKEY = ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            hive.raw(),
            wide.as_ptr(),
            0,
            KEY_READ | view.flags(),
            &mut handle,
        )
    };
    if status == ERROR_SUCCESS {
        unsafe {
            RegCloseKey(handle);
        }
        true
    } else {
        // Treat Access Denied as existing so protected system ProgIDs are never flagged missing.
        status == ERROR_ACCESS_DENIED
    }
}

/// Map a registry subkey to its literal `.reg` export path, inserting `WOW6432Node` for
/// 32-bit `HKLM\SOFTWARE\...` views so double-clicking the `.reg` restores the exact key.
pub fn reg_export_subkey(hive: RegHive, subkey: &str, view: RegView) -> String {
    if hive == RegHive::Hklm && view == RegView::Key32 {
        let lower = subkey.to_ascii_lowercase();
        if lower.starts_with("software\\") && !lower.starts_with("software\\wow6432node\\") {
            return format!("SOFTWARE\\WOW6432Node\\{}", &subkey["software\\".len()..]);
        }
    }
    subkey.to_string()
}

pub fn reg_delete_tree(hive: RegHive, subkey: &str, view: RegView) -> Result<(), u32> {
    // Open parent key with minimal access (DELETE + enumerate/query) instead of KEY_WRITE,
    // which Windows denies on protected parents like HKCR\CLSID even when elevated.
    const DELETE_ACCESS: u32 = 0x0001_0000;
    if let Some((parent, leaf)) = subkey.rsplit_once('\\') {
        let wide_parent = to_wide(parent);
        let mut handle: HKEY = ptr::null_mut();
        let open_status = unsafe {
            RegOpenKeyExW(
                hive.raw(),
                wide_parent.as_ptr(),
                0,
                DELETE_ACCESS | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | view.flags(),
                &mut handle,
            )
        };
        if open_status != ERROR_SUCCESS {
            return Err(open_status);
        }
        let parent_key = RegKey { handle };
        let wide_leaf = to_wide(leaf);
        let status = unsafe { RegDeleteTreeW(parent_key.handle, wide_leaf.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(status)
        }
    } else {
        let wide_sub = to_wide(subkey);
        let status = unsafe { RegDeleteTreeW(hive.raw(), wide_sub.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(status)
        }
    }
}

pub fn reg_delete_value(hive: RegHive, subkey: &str, value_name: &str, view: RegView) -> Result<(), u32> {
    // Open with minimal KEY_SET_VALUE access instead of KEY_READ | KEY_WRITE so
    // protected keys that only grant value modification succeed when elevated.
    let wide = to_wide(subkey);
    let mut handle: HKEY = ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            hive.raw(),
            wide.as_ptr(),
            0,
            KEY_SET_VALUE | view.flags(),
            &mut handle,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let key = RegKey { handle };
    key.delete_value(value_name)
}

/// Format a `.reg` string literal escaping backslashes and double quotes.
pub fn escape_reg_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

/// Serialize a single registry value into Windows Registry Editor v5.00 format.
pub fn format_reg_value_line(name: &str, val_type: REG_VALUE_TYPE, data: &[u8]) -> String {
    let prefix = if name.is_empty() {
        "@=".to_string()
    } else {
        format!("\"{}\"=", escape_reg_string(name))
    };

    match val_type {
        REG_SZ => {
            let u16s: Vec<u16> = data
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            format!("{prefix}\"{}\"", escape_reg_string(&from_wide(&u16s)))
        }
        REG_DWORD if data.len() >= 4 => {
            let v = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            format!("{prefix}dword:{v:08x}")
        }
        REG_EXPAND_SZ => {
            format!("{prefix}hex(2):{}", format_hex_bytes(data))
        }
        REG_MULTI_SZ => {
            format!("{prefix}hex(7):{}", format_hex_bytes(data))
        }
        REG_QWORD => {
            format!("{prefix}hex(b):{}", format_hex_bytes(data))
        }
        REG_BINARY => {
            format!("{prefix}hex:{}", format_hex_bytes(data))
        }
        other => {
            format!("{prefix}hex({other:x}):{}", format_hex_bytes(data))
        }
    }
}

fn format_hex_bytes(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Returns `true` if Windows is currently set to Dark mode for apps.
pub fn system_prefers_dark_mode() -> bool {
    let key = RegKey::open_read(
        RegHive::Hkcu,
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        RegView::Default,
    );
    match key.and_then(|k| k.read_dword("AppsUseLightTheme")) {
        Some(0) => true,
        _ => false,
    }
}

/// Extract an official Windows icon from an `.exe`, `.dll`, or `.ico` spec (e.g. `foo.dll,-101`)
/// as straight RGBA pixel data `(rgba, width, height)`.
pub fn extract_icon_rgba(spec: &str) -> Option<(Vec<u8>, u32, u32)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Parse optional ",index" suffix outside quotes
    let (raw_path, icon_index) = parse_icon_spec(trimmed)?;
    let expanded = expand_env_vars(raw_path.trim().trim_matches('"'));
    if expanded.is_empty() || !Path::new(&expanded).exists() {
        return None;
    }

    unsafe {
        let wide = to_wide(&expanded);
        let mut hicon: HICON = ptr::null_mut();

        // Try ExtractIconExW first (supports negative resource IDs & indices)
        let mut large: HICON = ptr::null_mut();
        let count = ExtractIconExW(wide.as_ptr(), icon_index, &mut large, ptr::null_mut(), 1);
        if count > 0 && !large.is_null() {
            hicon = large;
        }

        // Fallback to SHGetFileInfoW (works for .ico, exes with default icon, etc.)
        if hicon.is_null() {
            let mut shfi: SHFILEINFOW = std::mem::zeroed();
            let res = SHGetFileInfoW(
                wide.as_ptr(),
                0,
                &mut shfi,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            );
            if res != 0 && !shfi.hIcon.is_null() {
                hicon = shfi.hIcon;
            }
        }

        if hicon.is_null() {
            return None;
        }

        let rgba = hicon_to_rgba(hicon);
        DestroyIcon(hicon);
        rgba
    }
}

fn parse_icon_spec(s: &str) -> Option<(String, i32)> {
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let path = rest[..end].to_string();
        let after = rest[end + 1..].trim();
        let idx = after
            .strip_prefix(',')
            .and_then(|t| t.trim().parse::<i32>().ok())
            .unwrap_or(0);
        return Some((path, idx));
    }
    if let Some(comma) = s.rfind(',') {
        let tail = s[comma + 1..].trim();
        if let Ok(idx) = tail.parse::<i32>() {
            return Some((s[..comma].trim().to_string(), idx));
        }
    }
    Some((s.to_string(), 0))
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<(Vec<u8>, u32, u32)> {
    let mut info: ICONINFO = std::mem::zeroed();
    if GetIconInfo(hicon, &mut info) == 0 {
        return None;
    }

    let color_bmp = info.hbmColor;
    let mask_bmp = info.hbmMask;
    let result = (|| {
        if color_bmp.is_null() {
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        if GetObjectW(
            color_bmp,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bm as *mut _ as *mut _,
        ) == 0
        {
            return None;
        }
        let w = bm.bmWidth.max(0) as u32;
        let h = bm.bmHeight.max(0) as u32;
        if w == 0 || h == 0 || w > 256 || h > 256 {
            return None;
        }

        let hdc = CreateCompatibleDC(ptr::null_mut());
        if hdc.is_null() {
            return None;
        }

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed()],
        };

        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            hdc,
            color_bmp,
            0,
            h,
            bgra.as_mut_ptr() as *mut _,
            &mut bi,
            DIB_RGB_COLORS,
        );
        if lines == 0 {
            DeleteDC(hdc);
            return None;
        }

        // Convert BGRA -> RGBA and detect whether alpha channel is present.
        let mut has_alpha = false;
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2); // B <-> R
            if px[3] != 0 {
                has_alpha = true;
            }
        }

        // Legacy icons with all-zero alpha use the 1-bit mask bitmap for transparency.
        if !has_alpha && !mask_bmp.is_null() {
            let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
            let mlines = GetDIBits(
                hdc,
                mask_bmp,
                0,
                h,
                mask_bgra.as_mut_ptr() as *mut _,
                &mut bi,
                DIB_RGB_COLORS,
            );
            if mlines != 0 {
                for i in 0..(w * h) as usize {
                    let is_transparent = mask_bgra[i * 4] > 128;
                    bgra[i * 4 + 3] = if is_transparent { 0 } else { 255 };
                }
            } else {
                for px in bgra.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }

        DeleteDC(hdc);
        Some((bgra, w, h))
    })();

    if !color_bmp.is_null() {
        DeleteObject(color_bmp);
    }
    if !mask_bmp.is_null() {
        DeleteObject(mask_bmp);
    }
    result
}

/// Write a `.reg` backup text as UTF-16LE with BOM (standard Windows RegEdit encoding).
pub fn write_reg_file_utf16(path: &PathBuf, content: &str) -> Result<(), String> {
    let normalized = content.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut bytes = Vec::with_capacity(2 + normalized.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]); // UTF-16LE BOM
    for unit in normalized.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(path, bytes).map_err(|e| format!("Failed to write backup file: {e}"))
}

/// Remove a file, optionally overwriting it with zeros first (1-pass secure deletion).
pub fn remove_file_checked(path: &Path, secure: bool) -> std::io::Result<()> {
    if secure {
        if let Ok(meta) = fs::metadata(path) {
            let len = meta.len();
            if len > 0 && len <= 256 * 1024 * 1024 {
                if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
                    use std::io::Write;
                    let chunk = vec![0u8; 64 * 1024];
                    let mut rem = len;
                    while rem > 0 {
                        let n = rem.min(chunk.len() as u64) as usize;
                        if f.write_all(&chunk[..n]).is_err() {
                            break;
                        }
                        rem -= n as u64;
                    }
                    let _ = f.flush();
                }
            }
        }
    }
    fs::remove_file(path)
}

/// Returns `true` if `path` matches any user-configured exclusion file or parent directory.
pub fn is_path_excluded(path: &Path, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }
    let p_lower = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    excludes.iter().any(|e| {
        let ex = expand_env_vars(e.trim())
            .replace('/', "\\")
            .to_ascii_lowercase();
        let ex_trimmed = ex.trim_end_matches('\\');
        if ex_trimmed.is_empty() {
            return false;
        }
        p_lower == ex_trimmed
            || p_lower
                .strip_prefix(ex_trimmed)
                .map(|r| r.starts_with('\\'))
                .unwrap_or(false)
    })
}

/// Jump directly to a registry key inside Windows Registry Editor (`regedit.exe`).
pub fn open_in_regedit(hive: RegHive, subkey: &str, view: RegView) -> Result<(), String> {
    let export_sub = reg_export_subkey(hive, subkey, view);
    let full = format!("{}\\{export_sub}", hive.full_name());
    let key_path = "Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit";
    if let Ok(k) = RegKey::open_write(RegHive::Hkcu, key_path, RegView::Default) {
        let _ = k.write_string("LastKey", &full);
    }
    std::process::Command::new("regedit.exe")
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open Registry Editor: {e}"))
}

/// Compact a SQLite database using Windows' built-in `winsqlite3.dll` (`VACUUM;`).
/// Returns bytes reclaimed (0 if unchanged).
pub fn compact_sqlite_db(path: &Path) -> Result<u64, String> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_void};

    if !path.is_file() {
        return Ok(0);
    }
    let before = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let c_path = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "Invalid SQLite path.".to_string())?;
    const VACUUM_SQL: &[u8] = b"VACUUM;\0";

    type OpenFn = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int;
    type ExecFn = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
        *mut *mut c_char,
    ) -> c_int;
    type CloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;

    unsafe {
        let dll_path = expand_env_vars("%SystemRoot%\\System32\\winsqlite3.dll");
        let lib = libloading::Library::new(&dll_path)
            .map_err(|e| format!("winsqlite3.dll unavailable: {e}"))?;
        let sqlite_open: libloading::Symbol<OpenFn> = lib
            .get(b"sqlite3_open\0")
            .map_err(|e| format!("sqlite3_open missing: {e}"))?;
        let sqlite_exec: libloading::Symbol<ExecFn> = lib
            .get(b"sqlite3_exec\0")
            .map_err(|e| format!("sqlite3_exec missing: {e}"))?;
        let sqlite_close: libloading::Symbol<CloseFn> = lib
            .get(b"sqlite3_close\0")
            .map_err(|e| format!("sqlite3_close missing: {e}"))?;

        let mut db: *mut c_void = ptr::null_mut();
        if sqlite_open(c_path.as_ptr(), &mut db) != 0 || db.is_null() {
            if !db.is_null() {
                sqlite_close(db);
            }
            return Err("Database is locked or cannot be opened.".to_string());
        }
        let rc = sqlite_exec(
            db,
            VACUUM_SQL.as_ptr() as *const c_char,
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        sqlite_close(db);
        if rc != 0 {
            return Err(format!("VACUUM failed (sqlite rc={rc}); close browser and retry."));
        }
    }

    let after = fs::metadata(path).map(|m| m.len()).unwrap_or(before);
    Ok(before.saturating_sub(after))
}

/// Safely overwrite free space on a drive using a temporary zero-filled file,
/// leaving a 512 MB safety buffer and always deleting the temp file on finish or cancel.
pub fn wipe_free_space_drive(
    drive_root: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<u64, String> {
    use std::io::Write;
    use std::sync::atomic::Ordering;

    let wide = to_wide(drive_root);
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        return Err("Could not query free disk space.".to_string());
    }
    const SAFETY_BUFFER: u64 = 512 * 1024 * 1024;
    let to_write = avail.saturating_sub(SAFETY_BUFFER);
    if to_write == 0 {
        return Ok(0);
    }

    struct TempFileGuard(PathBuf);
    impl Drop for TempFileGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    let temp_file = PathBuf::from(drive_root).join("litecleaner_wipe_free_space.tmp");
    let _guard = TempFileGuard(temp_file.clone());
    let mut file = fs::File::create(&temp_file)
        .map_err(|e| format!("Could not create temp wipe file (try Run as Admin): {e}"))?;
    let chunk = vec![0u8; 4 * 1024 * 1024];
    let mut written = 0u64;
    while written < to_write {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let n = (to_write - written).min(chunk.len() as u64) as usize;
        if file.write_all(&chunk[..n]).is_err() {
            break;
        }
        written += n as u64;
    }
    let _ = file.flush();
    drop(file);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_command_line() {
        let (exe, args) = split_command_line("\"C:\\Program Files\\App\\uninstall.exe\" /S");
        assert_eq!(exe, "C:\\Program Files\\App\\uninstall.exe");
        assert_eq!(args, "/S");

        let (exe2, args2) = split_command_line("C:\\Program Files\\App\\unins000.exe -silent");
        assert_eq!(exe2, "C:\\Program Files\\App\\unins000.exe");
        assert_eq!(args2, "-silent");

        let (exe3, args3) = split_command_line("MsiExec.exe /X{1234-5678}");
        assert_eq!(exe3, "MsiExec.exe");
        assert_eq!(args3, "/X{1234-5678}");
    }

    #[test]
    fn test_extract_local_file_path() {
        assert_eq!(
            extract_local_file_path("\"C:\\Tools\\foo.exe\" --bar"),
            Some("C:\\Tools\\foo.exe".to_string())
        );
        assert_eq!(
            extract_local_file_path("C:\\Tools\\icon.dll,-101"),
            Some("C:\\Tools\\icon.dll".to_string())
        );
        assert_eq!(
            extract_local_file_path("C:\\Program Files\\Common Files\\System\\ado\\msado15.dll"),
            Some("C:\\Program Files\\Common Files\\System\\ado\\msado15.dll".to_string())
        );
        assert_eq!(
            extract_local_file_path("C:\\Program Files\\Windows Photo Viewer\\PhotoAcq.dll"),
            Some("C:\\Program Files\\Windows Photo Viewer\\PhotoAcq.dll".to_string())
        );
        assert_eq!(
            extract_local_file_path("C:\\Program Files\\App\\lib.ocx /regserver"),
            Some("C:\\Program Files\\App\\lib.ocx".to_string())
        );
        assert_eq!(extract_local_file_path("\\\\server\\share\\file.dll"), None);
        assert_eq!(extract_local_file_path("shell:AppsFolder\\Test"), None);
        assert_eq!(
            extract_local_file_path("rundll32.exe shell32.dll,Control_RunDLL"),
            None
        );
    }

    #[test]
    fn test_escape_reg_string() {
        assert_eq!(
            escape_reg_string("C:\\Foo\\\"Bar\""),
            "C:\\\\Foo\\\\\\\"Bar\\\""
        );
    }

    #[test]
    fn test_format_reg_value_line() {
        let line = format_reg_value_line("Test", REG_DWORD, &0x0000_002a_u32.to_le_bytes());
        assert_eq!(line, "\"Test\"=dword:0000002a");

        let wide = to_wide("C:\\Test");
        let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
        let sz_line = format_reg_value_line("", REG_SZ, &bytes);
        assert_eq!(sz_line, "@=\"C:\\\\Test\"");
    }

    #[test]
    fn test_extract_mui_cache_path() {
        assert_eq!(
            extract_mui_cache_path("C:\\Program Files\\My App\\app.exe.FriendlyAppName"),
            Some("C:\\Program Files\\My App\\app.exe".to_string())
        );
        assert_eq!(
            extract_mui_cache_path("C:\\Program Files\\My App\\app.exe.ApplicationCompany"),
            Some("C:\\Program Files\\My App\\app.exe".to_string())
        );
        assert_eq!(extract_mui_cache_path("\\\\server\\share\\a.exe"), None);
    }

    #[test]
    fn test_reg_export_subkey() {
        assert_eq!(
            reg_export_subkey(RegHive::Hklm, "SOFTWARE\\Microsoft\\Windows\\Run", RegView::Key32),
            "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\Run"
        );
        assert_eq!(
            reg_export_subkey(RegHive::Hklm, "SOFTWARE\\WOW6432Node\\Foo", RegView::Key32),
            "SOFTWARE\\WOW6432Node\\Foo"
        );
        assert_eq!(
            reg_export_subkey(RegHive::Hklm, "SOFTWARE\\Foo", RegView::Key64),
            "SOFTWARE\\Foo"
        );
    }

    #[test]
    fn test_is_path_excluded() {
        let excludes = vec!["C:\\Keep".to_string(), "D:\\Exact\\file.log".to_string()];
        assert!(is_path_excluded(Path::new("C:\\Keep\\sub\\a.tmp"), &excludes));
        assert!(is_path_excluded(Path::new("c:\\keep"), &excludes));
        assert!(!is_path_excluded(Path::new("C:\\KeepOther\\a.tmp"), &excludes));
        assert!(is_path_excluded(Path::new("D:\\Exact\\file.log"), &excludes));
        assert!(!is_path_excluded(Path::new("D:\\Exact\\other.log"), &excludes));
    }

    #[test]
    fn test_parse_icon_spec() {
        assert_eq!(
            parse_icon_spec("\"C:\\Program Files\\App\\app.exe\",-101"),
            Some(("C:\\Program Files\\App\\app.exe".to_string(), -101))
        );
        assert_eq!(
            parse_icon_spec("C:\\Windows\\System32\\shell32.dll,23"),
            Some(("C:\\Windows\\System32\\shell32.dll".to_string(), 23))
        );
        assert_eq!(
            parse_icon_spec("C:\\App\\app.ico"),
            Some(("C:\\App\\app.ico".to_string(), 0))
        );
    }

    #[test]
    fn test_strip_typelib_resource_index() {
        assert_eq!(
            strip_typelib_resource_index("C:\\Program Files\\App\\lib.dll\\2"),
            "C:\\Program Files\\App\\lib.dll"
        );
        assert_eq!(
            strip_typelib_resource_index("C:\\Tools\\type.tlb\\1"),
            "C:\\Tools\\type.tlb"
        );
        assert_eq!(
            strip_typelib_resource_index("C:\\Tools\\type.tlb"),
            "C:\\Tools\\type.tlb"
        );
        assert_eq!(
            strip_typelib_resource_index("C:\\Folder\\123"),
            "C:\\Folder\\123"
        );
    }

    #[test]
    fn test_normalize_service_image_path() {
        assert_eq!(
            normalize_service_image_path("\\SystemRoot\\System32\\svchost.exe -k netsvcs"),
            "%SystemRoot%\\System32\\svchost.exe -k netsvcs"
        );
        assert_eq!(
            normalize_service_image_path("\\??\\C:\\Program Files\\App\\svc.exe"),
            "C:\\Program Files\\App\\svc.exe"
        );
        assert_eq!(
            normalize_service_image_path("system32\\lsass.exe"),
            "%SystemRoot%\\system32\\lsass.exe"
        );
    }
}
