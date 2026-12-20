# LiteCleaner

A fast, lightweight, English-only Windows system utility built in pure Rust (`egui` / `eframe` + `windows-sys`) with a Material Design 3 Expressive interface. Focused on three essential maintenance tools—**Custom Clean**, **Uninstall**, and **Registry Cleaner**.

## Highlights

- **Native Rust Speed & Low Footprint:** Single ~5.4 MB executable with instant startup, no browser runtime overhead, and no background tray process.
- **Material 3 Expressive UI:** Clean English-only interface with Light, Dark, and System theme modes (sliding vertical theme switcher), Cobalt Blue accents, embedded Roboto typography, crisp multi-size icons, high-DPI (`PerMonitorV2`) scaling, and smooth animations.
- **Built-in Administrator Access:** Embeds a `requireAdministrator` manifest so system-wide cleanup, program uninstallers, and HKLM/HKCR registry checks work seamlessly.
- **Persistent Preferences:** Saves your selected rules, theme, custom folders, exclusions, cookie allowlist, and toggles automatically in `%APPDATA%\LiteCleaner\config.json`.

## Features

### 1. Custom Clean
Preview and clean temporary files, caches, and selected history across Windows and installed applications.

- **Windows & Applications Tabs:** Cleanly organized groups with automatic detection of installed desktop apps, Microsoft Store packages (including Store Telegram cache), and application registry entries.
- **Analyze Before Cleaning:** Inspect item counts, total reclaimable size, and expandable per-rule file paths before deleting anything.
- **Close Running Applications Prompt:** Automatically detects open apps (and open File Explorer windows) that conflict with selected rules, offering a quick one-by-one `Yes` / `No` prompt with a *Do not show me this message again* option. Closing Windows Explorer cleanly closes folder windows while leaving the desktop and taskbar running.
- **Windows Cleanup:** Microsoft Edge, Internet Explorer, Windows Explorer, System (Recycle Bin, Temp Files, Clipboard, Memory Dumps, Chkdsk Fragments, Windows Log Files, Event Trace Logs, Error Reporting, DNS Cache, Broken Shortcuts, Driver Logs, Delivery Optimization, Notifications, Network Data Usage, Web Cache, Windows Update Cache), Advanced (Event Logs, Old Prefetch Data, Menu Order Cache, Tray Notifications Cache, Window Size/Location Cache, Environment Path cleanup preserving `REG_EXPAND_SZ`, User Assist History, Custom Files and Folders, Wipe Free Space with a 512 MB safety buffer, WebDAV Cache), and optional Windows Downloads categories.
- **Applications Cleanup:** Google Chrome, Mozilla Firefox, Brave Browser, Opera / Opera GX, Vivaldi, Windows Store (Photos, Snip & Sketch), Discord, Steam, Visual Studio Code, qBittorrent, Zoom, VLC Media Player, Windows Media Player, 7-Zip, AnyDesk, NVIDIA Install Files, Apple Install Files, Microsoft OneDrive, MS Office Picture Manager, Telegram (Desktop & Store cache), DirectX Shader Cache, and built-in Windows tools.
- **Advanced Controls:** `Custom` files/folders list, `Exclude` paths list, `Cookies to Keep` allowlist, optional 1-pass `Secure delete`, right-click single-rule **Analyze / Clean**, and SQLite database compaction via Windows' built-in `winsqlite3.dll`.

### 2. Uninstall
A responsive program manager for removing, repairing, and organizing installed software.

- **Win32 & Microsoft Store Apps:** Lists 64-bit, 32-bit, and per-user programs asynchronously, with optional toggles for **Show system components / updates** and **Microsoft Store apps** (AppX packages with clean publisher names).
- **Automatic Refresh:** Detects when a launched uninstaller finishes (including multi-stage installer stubs) and automatically refreshes both the program list and Custom Clean app detection.
- **Management Actions:** Uninstall (normalizes MSI `/I{GUID}` commands to `/X{GUID}`), Repair (respects `NoModify`, `NoRepair`, and `NoRemove`), Rename entry, Delete orphaned registry entry, Open Install Location, live search, natural numeric version sorting, right-click metadata copy, and **Save to text file...** (TXT/CSV export).

### 3. Registry Cleaner
Scans Windows registry locations for broken references and provides safe, reversible cleanup.

- **15 Integrity Categories:** Missing Shared DLLs, Unused File Extensions, ActiveX and Class Issues, Type Libraries, Applications, Fonts (`HKLM` and per-user `HKCU`), Application Paths, Help Files, Installer (`DisplayIcon`), Obsolete Software, Run at Startup (`Run` and `RunOnce`), Start Menu Ordering, MUI Cache, Sound Events, and user-mode Windows Services.
- **Built-in Safety Guards:** WOW64-aware path and ProgID checks, TypeLib resource index handling, service path normalization, protection for core Windows / `TrustedInstaller` / `WindowsApps` paths, and skips unplugged or non-fixed drives.
- **Backup & Recovery:** Exports standard UTF-16LE **`.reg` v5.00** backups (with `WOW6432Node` mapping for 32-bit keys) before applying changes, alongside per-item exclusions, **Open in RegEdit**, right-click single-issue fix, and TXT/CSV export.

## Installation

Download **`setup.exe`** from the [Releases](https://github.com/Mashrafi-Zaman/LiteCleaner/releases) page.

- Modern Windows x64 installer built with Inno Setup 6
- Choice of installing for All Users or Current User
- Optional Desktop shortcut and Start Menu entries
- Automatically closes any running `LiteCleaner.exe` instance during upgrades or uninstall

## Building from Source (Windows x64)

### Prerequisites

- Rust (`stable-x86_64-pc-windows-gnu` or `msvc`)
- MinGW-w64 (`windres` & `gcc` when targeting `x86_64-pc-windows-gnu`)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php) (optional, for packaging `dist/setup.exe`)

### Build & Test

Debug and test builds omit the `requireAdministrator` manifest so tests run unelevated:

```powershell
cargo test --offline
cargo build --release --offline
Copy-Item target\release\LiteCleaner.exe dist\LiteCleaner.exe -Force
```

Package the installer (`dist\setup.exe`):

```powershell
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer.iss
```

## Diagnostic Utility

Run `LiteCleaner-Check.bat` (powered by `LiteCleaner-Check.ps1`) to run local checks on the binaries, configuration file, program/Store app lists, detected application paths, registry read access, and a live GUI smoke test. Results are written to `LiteCleaner-Check-Results.txt`.

## Project Structure

```text
├── build.rs                # Windows icon, VERSIONINFO, and release-only UAC manifest
├── installer.iss           # Inno Setup 6 script producing dist/setup.exe
├── LiteCleaner-Check.bat   # Automated diagnostic runner
├── LiteCleaner-Check.ps1   # Diagnostic checks & GUI smoke test
├── assets/
│   ├── fonts/              # Embedded Roboto Regular, Medium, and Bold fonts
│   ├── icons/apps/         # 96x96 color PNG icon library for apps & categories
│   ├── litecleaner.ico     # App & installer icon
│   ├── litecleaner.manifest # requireAdministrator + PerMonitorV2 + Win10/11 compat
│   └── app.rc              # Win32 resource script
└── src/
    ├── main.rs             # Entry point, window icon, and viewport setup
    ├── app.rs              # Navigation rail, top header, theme switcher, toast wiring
    ├── config.rs           # %APPDATA%\LiteCleaner\config.json persistence
    ├── format.rs           # Byte, count, and install-date formatting + tests
    ├── win_util.rs         # Win32 registry, path, WOW64, SQLite, process & shell helpers + tests
    ├── cleaner.rs          # Custom Clean rules, app detection, analyze/clean engine + tests
    ├── uninstaller.rs      # Win32 & Microsoft Store enumeration, watcher, actions & export + tests
    ├── registry.rs         # 15 registry integrity scanners, .reg backup & fixer
    └── ui/
        ├── mod.rs          # Material 3 Expressive theme, fonts, palette & custom widgets
        ├── icons.rs        # Embedded icon cache & crisp vector UI icons
        ├── toast.rs        # Animated floating pill toast overlay
        ├── clean_view.rs   # Custom Clean view, close-app prompt & option modals
        ├── uninstall_view.rs # Uninstall table, context menu & Rename/Delete modals
        └── registry_view.rs  # Registry Cleaner table, backup modal & exclusions modal
```

## License

Open-source utility provided as-is with no warranty. Always review registry selections and keep `.reg` backups before applying changes.
