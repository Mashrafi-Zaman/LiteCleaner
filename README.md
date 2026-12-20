# LiteCleaner

A lightweight, native, English-only Windows system utility written in pure Rust (`egui` / `eframe` + `windows-sys`) with a Material Design 3 Expressive UI. Built strictly around the three essential cleanup tools—**Custom Clean**, **Uninstall**, and **Registry Cleaner**—with all bloat, extra languages, and background services removed.

> **Disclaimer:** Independent, clean-room open-source Rust utility using documented Windows APIs and standard registry locations. Provided as-is with no warranty—always review registry changes and keep `.reg` backups before applying fixes.

## Features

- **Native Rust Performance:** Single ~5.4 MB standalone executable with no Electron/Chromium runtime overhead and no background tray process.
- **English-Only Material 3 Expressive UI:** Light, Dark, and System theme modes with a vertical sliding theme switcher, Cobalt Blue accents, embedded Roboto typography, crisp multi-size app icon, high-DPI (`PerMonitorV2`) scaling, lightweight animations, and floating pill toast notifications.
- **Administrator Elevation (UAC):** Release builds embed a `requireAdministrator` manifest so HKLM/HKCR registry cleanup, Windows temp cleanup, and system-wide uninstallers work properly out of the box.
- **Persistent Settings:** Automatically saves rule selections, theme preference, exclusions, custom folders, cookies allowlist, and toggles to `%APPDATA%\LiteCleaner\config.json`.

### 1. Custom Clean
- **Windows & Applications tabs** organized in canonical order with auto-detection for installed third-party apps (automatically hides apps that are uninstalled and adds newly installed supported apps on refresh).
- **Safe analysis first:** Preview removable items and total size before deleting, with expandable per-rule sample paths.
- **Supported categories:**
  - *Windows:* Microsoft Edge, Internet Explorer, Windows Explorer, System (Recycle Bin, Temp, Clipboard, Memory Dumps, Chkdsk Fragments, Windows Logs, Event Trace Logs, WER, DNS Cache, Shortcuts, Driver Logs, Delivery Optimization, Notifications, Network Data Usage, Web Cache, Windows Update Cache), Advanced (Event Logs, Old Prefetch Data, Menu Order Cache, Tray Notifications Cache, Window Size/Location Cache, Environment Path cleanup preserving `REG_EXPAND_SZ`, User Assist History, Custom Files and Folders, Wipe Free Space with 512 MB safety buffer, WebDAV Cache), and opt-in Windows Downloads categories.
  - *Applications:* Google Chrome, Mozilla Firefox, Brave Browser, Opera / Opera GX, Vivaldi, Windows Store, Discord, Steam, Visual Studio Code, qBittorrent, Zoom, VLC Media Player, Windows Media Player, 7-Zip, AnyDesk, NVIDIA Install Files, Apple Install Files, OneDrive, Telegram, MS Office Picture Manager, DirectX Shader Cache, and built-in Windows apps.
- **Extras:** `Custom` files/folders manager, `Exclude` paths list, `Cookies to Keep` allowlist, optional 1-pass `Secure delete`, right-click single-rule **Analyze / Clean**, and SQLite database compaction via Windows' built-in `winsqlite3.dll`.

### 2. Uninstall
- Lists 64-bit, 32-bit, and per-user Win32 programs asynchronously without freezing the UI.
- Optional toggles for **Show system components / updates** and **Microsoft Store apps** (AppX packages via `Get-AppxPackage` with cleaned publisher names and auto-refresh on removal).
- **Actions:** Uninstall (normalizes MSI `/I{GUID}` to `/X{GUID}`), Repair (respects `NoModify` / `NoRepair` / `NoRemove`), Rename entry, Delete orphaned registry entry, Open Install Location, Copy metadata via context menu, live search, natural numeric version sorting, and **Save to text file...** (TXT/CSV export).

### 3. Registry Cleaner
- **15 integrity categories:** Missing Shared DLLs, Unused File Extensions (WOW64-aware), ActiveX and Class Issues, Type Libraries (strips trailing `\1`/`\2` resource indices), Applications, Fonts (`HKLM` & per-user `HKCU`), Application Paths, Help Files, Installer (`DisplayIcon`), Obsolete Software, Run at Startup (`Run` & `RunOnce`), Start Menu Ordering, MUI Cache, Sound Events (supports bare `.wav` files in `%SystemRoot%\Media`), and Windows Services (handles `\SystemRoot\`, `\??\`, and `system32\` paths; user-mode services only).
- **Safe defaults & backups:** Protects core Windows / `TrustedInstaller` / `WindowsApps` paths, skips unplugged/non-fixed drives, opens registry keys with minimal required access rights, exports standard UTF-16LE **`.reg` v5.00** backups (with `WOW6432Node` mapping for 32-bit keys) before fixing, supports per-item exclusions, **Open in RegEdit**, right-click single-issue fix, and TXT/CSV export.

## Installation

Download the latest release from the [Releases](https://github.com/Mashrafi-Zaman/LiteCleaner/releases) page:

- **`setup.exe`** — Windows x64 Inno Setup 6 installer (`WizardStyle=modern`, UAC install-mode prompt for All Users or Current User, Start Menu and optional Desktop shortcuts, and automatic shutdown of running `LiteCleaner.exe` instances during upgrades/uninstall).

## Building from Source (Windows x64)

### Prerequisites

- Rust (`stable-x86_64-pc-windows-gnu` or `msvc`)
- MinGW-w64 (`windres` & `gcc` when targeting `x86_64-pc-windows-gnu`)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php) (optional, for building `dist/setup.exe`)

### Build & Test

Debug/test builds omit the `requireAdministrator` manifest so unit tests run unelevated:

```powershell
cargo test --offline
cargo build --release --offline
Copy-Item target\release\LiteCleaner.exe dist\LiteCleaner.exe -Force
```

To package the Windows installer (`dist\setup.exe`):

```powershell
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer.iss
```

## Diagnostic Check

Run `LiteCleaner-Check.bat` (which invokes `LiteCleaner-Check.ps1`) to verify binaries, config JSON, uninstall/Store app detection, installed app probes, registry read access, and a live GUI smoke test. Results are written to `LiteCleaner-Check-Results.txt`.

## Project Structure

```text
├── build.rs              # Windows icon, VERSIONINFO, and release-only UAC manifest
├── installer.iss         # Inno Setup 6 script producing dist/setup.exe
├── LiteCleaner-Check.bat # Automated diagnostic runner
├── LiteCleaner-Check.ps1 # Diagnostic checks & GUI smoke test
├── assets/
│   ├── fonts/            # Embedded Roboto Regular, Medium, and Bold fonts
│   ├── icons/apps/       # 96x96 color PNG icon library for apps & categories
│   ├── litecleaner.ico   # App & installer icon
│   ├── litecleaner.manifest # requireAdministrator + PerMonitorV2 + Win10/11 compat
│   └── app.rc            # Win32 resource script
└── src/
    ├── main.rs           # Entry point, window icon, and viewport setup
    ├── app.rs            # Navigation rail, top header, theme switcher, toast wiring
    ├── config.rs         # %APPDATA%\LiteCleaner\config.json persistence
    ├── format.rs         # Byte, count, and install-date formatting + tests
    ├── win_util.rs       # Win32 registry, path parsing, WOW64, SQLite, recycle bin + tests
    ├── cleaner.rs        # Custom Clean rules, auto-detection, analyze/clean engine + tests
    ├── uninstaller.rs    # Win32 & Microsoft Store app enumeration, actions, export + tests
    ├── registry.rs       # 15 registry integrity scanners, .reg backup, safe fixer
    └── ui/
        ├── mod.rs        # Material 3 Expressive theme, fonts, palette, custom widgets
        ├── icons.rs      # Embedded icon cache & crisp vector UI icons
        ├── toast.rs      # Animated floating pill toast overlay
        ├── clean_view.rs # Custom Clean view & Custom/Exclude/Cookies modals
        ├── uninstall_view.rs # Uninstall table, context menu, Rename/Delete modals
        └── registry_view.rs  # Registry Cleaner table, backup modal, exclusions modal
```

## License

Provided as-is for personal and educational use.
