//! Custom Clean rule definitions, analyzer, and cleaner engine.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use crossbeam_channel::Sender;

use crate::win_util::{
    clear_clipboard, compact_sqlite_db, empty_recycle_bin, expand_env_vars, is_path_excluded,
    query_recycle_bin, remove_file_checked, running_process_names, wipe_free_space_drive, RegHive,
    RegKey, RegView,
};

/// Top-level Custom Clean tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanTab {
    Windows,
    Applications,
}

/// Action performed by a single clean rule.
#[derive(Debug, Clone)]
pub enum CleanTarget {
    /// Recursively clean all files inside a directory (keeping the root dir itself).
    DirContents { path: PathBuf },
    /// Delete specific files matching an exact path.
    File(PathBuf),
    /// Delete files in a directory whose lowercase name matches prefix and/or suffix.
    DirFiltered {
        dir: PathBuf,
        prefix: Option<&'static str>,
        suffix: Option<&'static str>,
        recursive: bool,
    },
    /// Delete files in a directory whose lowercase extension matches any entry in `exts`.
    DirExtensions {
        dir: PathBuf,
        exts: &'static [&'static str],
    },
    /// Clean a named subfolder under every child directory of `parent` (e.g. `Packages\*\TempState`).
    ChildSubdirs {
        parent: PathBuf,
        subdir: &'static str,
    },
    /// Delete any files in `dir` whose lowercase extension is NOT in `exclude_exts` (for "Other" downloads).
    DirExcludeExtensions {
        dir: PathBuf,
        exclude_exts: &'static [&'static str],
    },
    /// Remove specific JSON dot-path keys (e.g. `download.default_directory`) from a Chromium `Preferences` file.
    JsonKeys {
        path: PathBuf,
        keys: &'static [&'static str],
    },
    /// Delete broken `.lnk` shortcuts in a directory whose target no longer exists.
    BrokenShortcuts { dir: PathBuf },
    /// Remove missing directories from a PATH registry value (`REG_SZ`/`REG_EXPAND_SZ`).
    MissingEnvPath {
        hive: RegHive,
        subkey: &'static str,
        value_name: &'static str,
        view: RegView,
    },
    /// Clear a key and all its subkeys' values (e.g. `UserAssist`, `Bags`).
    RegistryTreeValues {
        hive: RegHive,
        subkey: &'static str,
        view: RegView,
    },
    /// Delete contents of user-specified custom folders or files.
    CustomPath(PathBuf),
    /// Compact a SQLite database using Windows' built-in `winsqlite3.dll` (`VACUUM;`).
    CompactSqlite(PathBuf),
    /// Safely overwrite free disk space with zeros (leaves 512 MB safety buffer, cancelable).
    WipeFreeSpace(String),
    /// Clear all values inside a registry key (keeping the key itself).
    RegistryValues {
        hive: RegHive,
        subkey: &'static str,
        view: RegView,
    },
    /// Clear a single named value inside a registry key (without touching other settings).
    RegistrySingleValue {
        hive: RegHive,
        subkey: &'static str,
        value_name: &'static str,
        view: RegView,
    },
    /// Empty the Windows Recycle Bin.
    RecycleBin,
    /// Clear the Windows Clipboard.
    Clipboard,
    /// Flush the Windows DNS resolver cache.
    DnsCache,
}

/// A single checkbox item in Custom Clean.
#[derive(Debug, Clone)]
pub struct CleanRule {
    pub id: &'static str,
    pub tab: CleanTab,
    pub group: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub default_checked: bool,
    /// Optional warning shown before enabling or cleaning (e.g. cookies/passwords/history).
    pub caution: Option<&'static str>,
    /// Process executable names (lowercase) that lock files for this rule.
    pub process_names: &'static [&'static str],
    pub targets: Vec<CleanTarget>,
}

/// Result for a single rule after analysis or cleaning.
#[derive(Debug, Clone, Default)]
pub struct RuleResult {
    pub id: String,
    pub group: String,
    pub label: String,
    pub items_count: u64,
    pub bytes: u64,
    pub skipped_count: u64,
    pub warning: Option<String>,
    pub sample_paths: Vec<String>,
}

/// Full summary returned by Analyze or Run Cleaner.
#[derive(Debug, Clone)]
pub struct CleanSummary {
    pub is_clean_run: bool,
    pub total_items: u64,
    pub total_bytes: u64,
    pub total_skipped: u64,
    pub elapsed_ms: u128,
    pub results: Vec<RuleResult>,
    pub cancelled: bool,
}

/// Progress messages sent from background worker thread to the UI.
#[derive(Debug, Clone)]
pub enum CleanProgress {
    Step {
        fraction: f32,
        current_label: String,
    },
    Done(CleanSummary),
}

const MAX_SAMPLE_PATHS: usize = 200;

/// Build all clean-room Custom Clean rules for Windows and common applications.
pub fn build_rules() -> Vec<CleanRule> {
    let local = dirs::cache_dir()
        .map(|p| p.to_path_buf())
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(expand_env_vars("%LOCALAPPDATA%")));
    let roaming = dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from(expand_env_vars("%APPDATA%")));
    let win_dir = PathBuf::from(expand_env_vars("%SystemRoot%"));
    let user_temp = PathBuf::from(expand_env_vars("%TEMP%"));
    let program_data = PathBuf::from(expand_env_vars("%ProgramData%"));

    let mut rules = Vec::new();

    // -------------------------------------------------------------------------
    // WINDOWS -> Microsoft Edge (Chromium)
    // -------------------------------------------------------------------------
    let edge_user_data = local.join("Microsoft").join("Edge").join("User Data");
    let edge_profiles = chromium_profiles(&edge_user_data);
    let edge_procs: &'static [&'static str] = &["msedge.exe"];

    rules.push(CleanRule {
        id: "win.edge.cache",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Internet Cache",
        description: "Temporary web files, GPU cache, and code cache from Edge.",
        default_checked: true,
        caution: None,
        process_names: edge_procs,
        targets: chromium_cache_targets(&edge_profiles),
    });
    rules.push(CleanRule {
        id: "win.edge.history",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Internet History",
        description: "Browsing history and visited site databases.",
        default_checked: false,
        caution: Some("This will erase your Microsoft Edge browsing history."),
        process_names: edge_procs,
        targets: chromium_file_targets(&edge_profiles, &["History", "History-journal", "Top Sites", "Top Sites-journal", "Visited Links"]),
    });
    rules.push(CleanRule {
        id: "win.edge.cookies",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Cookies",
        description: "Saved website cookies (may sign you out of websites).",
        default_checked: false,
        caution: Some("Deleting cookies will sign you out of most websites in Edge."),
        process_names: edge_procs,
        targets: chromium_file_targets(&edge_profiles, &["Network\\Cookies", "Network\\Cookies-journal", "Cookies", "Cookies-journal"]),
    });
    rules.push(CleanRule {
        id: "win.edge.session",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Session",
        description: "Saved open tabs and session restore files.",
        default_checked: false,
        caution: Some("This will clear your saved Edge tabs and sessions."),
        process_names: edge_procs,
        targets: chromium_dir_targets(&edge_profiles, &["Sessions"]),
    });
    rules.push(CleanRule {
        id: "win.edge.formdata",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Saved Form Information",
        description: "Autofill web data cache (does not remove saved passwords).",
        default_checked: false,
        caution: None,
        process_names: edge_procs,
        targets: chromium_file_targets(&edge_profiles, &["Web Data", "Web Data-journal"]),
    });
    rules.push(CleanRule {
        id: "win.edge.bookmarks_bak",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Bookmarks Backup",
        description: "Removes Edge's Bookmarks.bak backup file.",
        default_checked: false,
        caution: None,
        process_names: edge_procs,
        targets: chromium_file_targets(&edge_profiles, &["Bookmarks.bak"]),
    });
    rules.push(CleanRule {
        id: "win.edge.last_dl",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Last Download Location",
        description: "Resets Edge's remembered last download directory in Preferences.",
        default_checked: true,
        caution: None,
        process_names: edge_procs,
        targets: chromium_json_targets(&edge_profiles, &["download.default_directory", "savefile.default_directory"]),
    });
    rules.push(CleanRule {
        id: "win.edge.metrics",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Metrics Temp Files",
        description: "Temporary Edge metrics and crash reports.",
        default_checked: true,
        caution: None,
        process_names: edge_procs,
        targets: vec![
            CleanTarget::DirContents { path: edge_user_data.join("Crashpad").join("reports") },
            CleanTarget::DirFiltered {
                dir: edge_user_data,
                prefix: Some("browsermetrics"),
                suffix: Some(".pma"),
                recursive: false,
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.edge.passwords",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Saved Passwords",
        description: "Deletes Edge's saved passwords database (Login Data).",
        default_checked: false,
        caution: Some("This will permanently delete all saved passwords in Microsoft Edge!"),
        process_names: edge_procs,
        targets: chromium_file_targets(&edge_profiles, &["Login Data", "Login Data-journal", "Login Data For Account"]),
    });
    rules.push(CleanRule {
        id: "win.edge.compact",
        tab: CleanTab::Windows,
        group: "Microsoft Edge",
        label: "Compact Databases",
        description: "Runs SQLite VACUUM on Edge databases to reclaim unused space (close Edge first).",
        default_checked: false,
        caution: None,
        process_names: edge_procs,
        targets: chromium_sqlite_targets(&edge_profiles, &["History", "Web Data", "Favicons", "Top Sites", "Network\\Cookies"]),
    });

    // -------------------------------------------------------------------------
    // WINDOWS -> Internet Explorer / Legacy Cache
    // -------------------------------------------------------------------------
    let ie_cache = local.join("Microsoft").join("Windows").join("INetCache");
    let ie_history = local.join("Microsoft").join("Windows").join("History");
    let ie_cookies = local.join("Microsoft").join("Windows").join("INetCookies");

    rules.push(CleanRule {
        id: "win.ie.cache",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Temporary Internet Files",
        description: "Legacy WinINet / WebView temporary files.",
        default_checked: true,
        caution: None,
        process_names: &["iexplore.exe"],
        targets: vec![CleanTarget::DirContents { path: ie_cache }],
    });
    rules.push(CleanRule {
        id: "win.ie.history",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "History",
        description: "Legacy Internet Explorer browsing history.",
        default_checked: true,
        caution: None,
        process_names: &["iexplore.exe"],
        targets: vec![CleanTarget::DirContents { path: ie_history }],
    });
    rules.push(CleanRule {
        id: "win.ie.cookies",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Cookies",
        description: "Legacy INetCookies folder.",
        default_checked: false,
        caution: None,
        process_names: &["iexplore.exe"],
        targets: vec![CleanTarget::DirContents { path: ie_cookies }],
    });
    rules.push(CleanRule {
        id: "win.ie.typed_urls",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Recently Typed URLs",
        description: "Address bar typed URL history stored in registry.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Internet Explorer\\TypedURLs",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.ie.last_dl",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Last Download Location",
        description: "Clears the remembered download folder in IE/legacy dialogs.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::RegistrySingleValue {
                hive: RegHive::Hkcu,
                subkey: "Software\\Microsoft\\Internet Explorer\\Main",
                value_name: "Save Directory",
                view: RegView::Default,
            },
            CleanTarget::RegistrySingleValue {
                hive: RegHive::Hkcu,
                subkey: "Software\\Microsoft\\Internet Explorer\\Main",
                value_name: "Default Download Directory",
                view: RegView::Default,
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.ie.autocomplete",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Autocomplete Form History",
        description: "Legacy Internet Explorer form history.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Internet Explorer\\IntelliForms\\SPW",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.ie.index_dat",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Index.dat files",
        description: "Legacy index.dat and WebCache database log files.",
        default_checked: true,
        caution: None,
        process_names: &["iexplore.exe"],
        targets: vec![
            CleanTarget::DirFiltered {
                dir: local.join("Microsoft").join("Windows").join("WebCache"),
                prefix: None,
                suffix: Some(".dat"),
                recursive: false,
            },
            CleanTarget::DirFiltered {
                dir: local.join("Microsoft").join("Windows").join("INetCache"),
                prefix: Some("index"),
                suffix: Some(".dat"),
                recursive: true,
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.ie.passwords",
        tab: CleanTab::Windows,
        group: "Internet Explorer",
        label: "Saved Passwords",
        description: "Legacy Internet Explorer IntelliForms saved credential cache.",
        default_checked: false,
        caution: Some("Clears legacy Internet Explorer saved form passwords."),
        process_names: &["iexplore.exe"],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Internet Explorer\\IntelliForms\\Storage2",
            view: RegView::Default,
        }],
    });

    // -------------------------------------------------------------------------
    // WINDOWS -> Windows Explorer
    // -------------------------------------------------------------------------
    let recent_dir = roaming.join("Microsoft").join("Windows").join("Recent");
    let thumb_dir = local.join("Microsoft").join("Windows").join("Explorer");

    rules.push(CleanRule {
        id: "win.explorer.recent",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Recent Documents",
        description: "Shortcuts to recently opened files and folders.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: recent_dir.clone(),
            prefix: None,
            suffix: Some(".lnk"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.explorer.jumplists",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Taskbar Jump Lists",
        description: "Clears recent pinned/automatic jump list items on the taskbar.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents {
                path: recent_dir.join("AutomaticDestinations"),
            },
            CleanTarget::DirContents {
                path: recent_dir.join("CustomDestinations"),
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.explorer.net_passwords",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Network Passwords",
        description: "Clears remembered mapped network drive history in Explorer.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Map Network Drive MRU",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.explorer.run_mru",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Run (in Start Menu)",
        description: "History of commands typed in the Win+R Run dialog.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\RunMRU",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.explorer.thumbs",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Thumbnail Cache",
        description: "Explorer thumbcache_*.db files (rebuilt automatically as needed).",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: thumb_dir.clone(),
            prefix: Some("thumbcache_"),
            suffix: Some(".db"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.explorer.icon_cache",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Icon Cache",
        description: "Explorer iconcache_*.db files.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: thumb_dir,
            prefix: Some("iconcache_"),
            suffix: Some(".db"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.explorer.other_mru",
        tab: CleanTab::Windows,
        group: "Windows Explorer",
        label: "Other Explorer MRUs",
        description: "Saved Explorer search & address bar history.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::RegistryValues {
                hive: RegHive::Hkcu,
                subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\WordWheelQuery",
                view: RegView::Default,
            },
            CleanTarget::RegistryValues {
                hive: RegHive::Hkcu,
                subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\TypedPaths",
                view: RegView::Default,
            },
        ],
    });

    // -------------------------------------------------------------------------
    // WINDOWS -> System
    // -------------------------------------------------------------------------
    let mut temp_targets = vec![CleanTarget::DirContents {
        path: user_temp,
        
    }];
    let win_temp = win_dir.join("Temp");
    temp_targets.push(CleanTarget::DirContents {
        path: win_temp,
        
    });

    rules.push(CleanRule {
        id: "win.sys.recycle_bin",
        tab: CleanTab::Windows,
        group: "System",
        label: "Empty Recycle Bin",
        description: "Permanently deletes all items currently in the Recycle Bin.",
        default_checked: true,
        caution: Some("Items in the Recycle Bin will be permanently deleted."),
        process_names: &[],
        targets: vec![CleanTarget::RecycleBin],
    });
    rules.push(CleanRule {
        id: "win.sys.temp",
        tab: CleanTab::Windows,
        group: "System",
        label: "Temporary Files",
        description: "User and Windows temporary folders (%TEMP% and C:\\Windows\\Temp).",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: temp_targets,
    });
    rules.push(CleanRule {
        id: "win.sys.clipboard",
        tab: CleanTab::Windows,
        group: "System",
        label: "Clipboard",
        description: "Clears text and images currently copied to the clipboard.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::Clipboard],
    });
    rules.push(CleanRule {
        id: "win.sys.dumps",
        tab: CleanTab::Windows,
        group: "System",
        label: "Memory Dumps",
        description: "Crash dump files (Minidump, MEMORY.DMP, and user CrashDumps).",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents {
                path: win_dir.join("Minidump"),
                
            },
            CleanTarget::File(win_dir.join("MEMORY.DMP")),
            CleanTarget::DirContents {
                path: local.join("CrashDumps"),
                
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.sys.logs",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Log Files",
        description: "Diagnostic log files in Windows\\Logs and Panther.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirFiltered {
                dir: win_dir.join("Logs"),
                prefix: None,
                suffix: Some(".log"),
                recursive: true,
            },
            CleanTarget::DirFiltered {
                dir: win_dir.join("Panther"),
                prefix: None,
                suffix: Some(".log"),
                recursive: false,
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.sys.wer",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Error Reporting",
        description: "Archived crash report queues in ProgramData and LocalAppData.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents {
                path: program_data.join("Microsoft").join("Windows").join("WER").join("ReportArchive"),
                
            },
            CleanTarget::DirContents {
                path: program_data.join("Microsoft").join("Windows").join("WER").join("ReportQueue"),
                
            },
            CleanTarget::DirContents {
                path: local.join("Microsoft").join("Windows").join("WER").join("ReportArchive"),
                
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.sys.dns",
        tab: CleanTab::Windows,
        group: "System",
        label: "DNS Cache",
        description: "Flushes the local Windows DNS resolver cache (ipconfig /flushdns).",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DnsCache],
    });
    rules.push(CleanRule {
        id: "win.sys.prefetch",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Old Prefetch data",
        description: "Windows Prefetch *.pf files (Windows will rebuild them on launch).",
        default_checked: false,
        caution: Some("Clearing Prefetch may slightly slow the next few app launches."),
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: win_dir.join("Prefetch"),
            prefix: None,
            suffix: Some(".pf"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.wu_cache",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Update Download Cache",
        description: "Downloaded installer packages in SoftwareDistribution\\Download.",
        default_checked: false,
        caution: Some("Requires Administrator privileges; removes cached update payloads."),
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: win_dir.join("SoftwareDistribution").join("Download"),
            
        }],
    });
    let sys_drive = PathBuf::from(expand_env_vars("%SystemDrive%\\"));
    rules.push(CleanRule {
        id: "win.sys.chkdsk",
        tab: CleanTab::Windows,
        group: "System",
        label: "Chkdsk File Fragments",
        description: "Orphaned FILE*.CHK fragments at the root of the system drive.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: sys_drive,
            prefix: Some("file"),
            suffix: Some(".chk"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.etl",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Event Trace Logs",
        description: "Transient .etl trace logs under Windows\\System32\\LogFiles.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: win_dir.join("System32").join("LogFiles"),
            prefix: None,
            suffix: Some(".etl"),
            recursive: true,
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.driver_logs",
        tab: CleanTab::Windows,
        group: "System",
        label: "Driver Installation Log Files",
        description: "SetupAPI driver install logs in Windows\\INF.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: win_dir.join("INF"),
            prefix: Some("setupapi"),
            suffix: Some(".log"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.delivery_opt",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Delivery Optimization Files",
        description: "Cached peer-to-peer Windows Update delivery files.",
        default_checked: false,
        caution: Some("May require Administrator privileges."),
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: win_dir.join("ServiceProfiles").join("NetworkService").join("AppData").join("Local").join("Microsoft").join("Windows").join("DeliveryOptimization").join("Cache"),
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.notifications",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Notifications",
        description: "Cached notification database files.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: local.join("Microsoft").join("Windows").join("Notifications"),
            prefix: Some("wpndatabase"),
            suffix: None,
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.sys.web_cache",
        tab: CleanTab::Windows,
        group: "System",
        label: "Windows Web Cache",
        description: "Old WebCache log/temp files.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: local.join("Microsoft").join("Windows").join("WebCache"),
            prefix: None,
            suffix: Some(".log"),
            recursive: false,
        }],
    });
    if let Some(sm_dir) = dirs::config_dir().map(|c| c.join("Microsoft\\Windows\\Start Menu")) {
        rules.push(CleanRule {
            id: "win.sys.start_shortcuts",
            tab: CleanTab::Windows,
            group: "System",
            label: "Start Menu Shortcuts",
            description: "Removes broken Start Menu shortcuts pointing to deleted files.",
            default_checked: false,
            caution: None,
            process_names: &[],
            targets: vec![CleanTarget::BrokenShortcuts { dir: sm_dir }],
        });
    }
    if let Some(desk_dir) = dirs::desktop_dir() {
        rules.push(CleanRule {
            id: "win.sys.desktop_shortcuts",
            tab: CleanTab::Windows,
            group: "System",
            label: "Desktop Shortcuts",
            description: "Removes broken Desktop shortcuts pointing to deleted files.",
            default_checked: false,
            caution: None,
            process_names: &[],
            targets: vec![CleanTarget::BrokenShortcuts { dir: desk_dir }],
        });
    }
    rules.push(CleanRule {
        id: "win.sys.net_usage",
        tab: CleanTab::Windows,
        group: "System",
        label: "Network Data Usage",
        description: "Clears System Resource Usage Monitor (SRU) transient logs.",
        default_checked: false,
        caution: Some("Requires Administrator privileges; Windows recreates SRU data."),
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: win_dir.join("System32").join("sru"),
            prefix: None,
            suffix: Some(".log"),
            recursive: false,
        }],
    });

    // -------------------------------------------------------------------------
    // WINDOWS -> Advanced
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "win.adv.event_logs",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Windows Event Logs",
        description: "Old archived Windows Event Log files (.evtx).",
        default_checked: false,
        caution: Some("Requires Administrator privileges; removes archived event logs."),
        process_names: &[],
        targets: vec![CleanTarget::DirFiltered {
            dir: win_dir.join("System32").join("winevt").join("Logs"),
            prefix: Some("archive-"),
            suffix: Some(".evtx"),
            recursive: false,
        }],
    });
    rules.push(CleanRule {
        id: "win.adv.window_cache",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Window Size/Location Cache",
        description: "Resets remembered Explorer folder window sizes and positions.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::RegistryTreeValues {
                hive: RegHive::Hkcu,
                subkey: "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\Bags",
                view: RegView::Default,
            },
        ],
    });
    rules.push(CleanRule {
        id: "win.adv.env_path",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Environment Path",
        description: "Removes nonexistent directories from your user PATH variable.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::MissingEnvPath {
            hive: RegHive::Hkcu,
            subkey: "Environment",
            value_name: "Path",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.adv.custom_paths",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Custom Files and Folders",
        description: "Cleans extra files and folders you add using 'Custom Folders...'.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: Vec::new(), // Populated dynamically from AppConfig::custom_paths at run time
    });
    let wipe_drive = expand_env_vars("%SystemDrive%\\");
    rules.push(CleanRule {
        id: "win.adv.wipe_free_space",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Wipe Free Space",
        description: "Zero-fills unused space on the system drive (leaves 512 MB free; cancelable).",
        default_checked: false,
        caution: Some("Slow operation and NOT recommended for SSDs/NVMe drives (adds write wear)."),
        process_names: &[],
        targets: vec![CleanTarget::WipeFreeSpace(wipe_drive)],
    });
    rules.push(CleanRule {
        id: "win.adv.menu_order",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Menu Order Cache",
        description: "Resets custom Start Menu / Explorer menu ordering.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryTreeValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\MenuOrder",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.adv.tray_notify",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "Tray Notifications Cache",
        description: "Clears cached notification area icon streams (rebuilt on Explorer restart).",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\TrayNotify",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.adv.user_assist",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "User Assist History",
        description: "Clears Windows program launch frequency history.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::RegistryTreeValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "win.adv.webdav",
        tab: CleanTab::Windows,
        group: "Advanced",
        label: "WebDAV Cache",
        description: "Temporary cached files from WebDAV folders.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: win_dir.join("ServiceProfiles").join("LocalService").join("AppData").join("Local").join("Temp").join("TfsStore"),
        }],
    });

    // -------------------------------------------------------------------------
    // WINDOWS -> Windows Downloads (all opt-in OFF by default for safety!)
    // -------------------------------------------------------------------------
    let downloads_dir = dirs::download_dir().unwrap_or_else(|| {
        PathBuf::from(expand_env_vars("%USERPROFILE%\\Downloads"))
    });
    rules.push(CleanRule {
        id: "win.dl.apps",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Apps/Programs",
        description: "Deletes installer files (.exe, .msi, .msix, .appx) from Downloads.",
        default_checked: false,
        caution: Some("This permanently deletes installers in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExtensions {
            dir: downloads_dir.clone(),
            exts: &[".exe", ".msi", ".msix", ".appx"],
        }],
    });
    rules.push(CleanRule {
        id: "win.dl.archives",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Compressed Files",
        description: "Deletes archive files (.zip, .rar, .7z, .tar, .gz) from Downloads.",
        default_checked: false,
        caution: Some("This permanently deletes archives in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExtensions {
            dir: downloads_dir.clone(),
            exts: &[".zip", ".rar", ".7z", ".tar", ".gz"],
        }],
    });
    rules.push(CleanRule {
        id: "win.dl.images",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Pictures/Images",
        description: "Deletes image files from Downloads.",
        default_checked: false,
        caution: Some("This permanently deletes images in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExtensions {
            dir: downloads_dir.clone(),
            exts: &[".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg"],
        }],
    });
    rules.push(CleanRule {
        id: "win.dl.media",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Audio/Video",
        description: "Deletes audio and video files from Downloads.",
        default_checked: false,
        caution: Some("This permanently deletes media files in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExtensions {
            dir: downloads_dir.clone(),
            exts: &[".mp3", ".mp4", ".mkv", ".avi", ".wav", ".flac", ".mov"],
        }],
    });
    rules.push(CleanRule {
        id: "win.dl.docs",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Documents",
        description: "Deletes document files (.pdf, .docx, .xlsx, .pptx, .txt) from Downloads.",
        default_checked: false,
        caution: Some("This permanently deletes documents in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExtensions {
            dir: downloads_dir.clone(),
            exts: &[".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt"],
        }],
    });
    rules.push(CleanRule {
        id: "win.dl.other",
        tab: CleanTab::Windows,
        group: "Windows Downloads",
        label: "Other",
        description: "Deletes any other files in Downloads not covered by the categories above.",
        default_checked: false,
        caution: Some("This permanently deletes all other files in your Downloads folder."),
        process_names: &[],
        targets: vec![CleanTarget::DirExcludeExtensions {
            dir: downloads_dir,
            exclude_exts: &[
                ".exe", ".msi", ".msix", ".appx",
                ".zip", ".rar", ".7z", ".tar", ".gz",
                ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg",
                ".mp3", ".mp4", ".mkv", ".avi", ".wav", ".flac", ".mov",
                ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt",
            ],
        }],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Google Chrome
    // -------------------------------------------------------------------------
    let chrome_profiles = chromium_profiles(&local.join("Google").join("Chrome").join("User Data"));
    let chrome_procs: &'static [&'static str] = &["chrome.exe"];
    rules.push(CleanRule {
        id: "app.chrome.cache",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Internet Cache",
        description: "Temporary web files, GPU cache, and code cache from Chrome.",
        default_checked: true,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_cache_targets(&chrome_profiles),
    });
    rules.push(CleanRule {
        id: "app.chrome.history",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Internet History",
        description: "Browsing history and visited site databases.",
        default_checked: false,
        caution: Some("This will erase your Google Chrome browsing history."),
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["History", "History-journal", "Top Sites", "Top Sites-journal", "Visited Links"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.cookies",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Cookies",
        description: "Saved website cookies (may sign you out of websites).",
        default_checked: false,
        caution: Some("Deleting cookies will sign you out of most websites in Chrome."),
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["Network\\Cookies", "Network\\Cookies-journal", "Cookies", "Cookies-journal"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.session",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Session",
        description: "Saved open tabs and session restore files.",
        default_checked: false,
        caution: Some("This will clear your saved Chrome tabs and sessions."),
        process_names: chrome_procs,
        targets: chromium_dir_targets(&chrome_profiles, &["Sessions"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.metrics",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Metrics Temp Files",
        description: "Temporary Chrome metrics and crash reports.",
        default_checked: true,
        caution: None,
        process_names: chrome_procs,
        targets: vec![
            CleanTarget::DirContents {
                path: local.join("Google").join("Chrome").join("User Data").join("Crashpad").join("reports"),
            },
            CleanTarget::DirFiltered {
                dir: local.join("Google").join("Chrome").join("User Data"),
                prefix: Some("browsermetrics"),
                suffix: Some(".pma"),
                recursive: false,
            },
        ],
    });
    rules.push(CleanRule {
        id: "app.chrome.formdata",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Saved Form Information",
        description: "Autofill web data cache (does not remove saved passwords).",
        default_checked: false,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["Web Data", "Web Data-journal"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.bookmarks_bak",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Bookmarks Backup",
        description: "Removes Chrome's Bookmarks.bak backup file.",
        default_checked: false,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["Bookmarks.bak"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.last_dl",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Last Download Location",
        description: "Resets Chrome's remembered last download directory in Preferences.",
        default_checked: true,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_json_targets(&chrome_profiles, &["download.default_directory", "savefile.default_directory"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.dl_history",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Download History",
        description: "Removes Chrome DownloadMetadata cache (full list lives inside History).",
        default_checked: true,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["DownloadMetadata"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.passwords",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Saved Passwords",
        description: "Deletes Chrome's saved passwords database (Login Data).",
        default_checked: false,
        caution: Some("This will permanently delete all saved passwords in Google Chrome!"),
        process_names: chrome_procs,
        targets: chromium_file_targets(&chrome_profiles, &["Login Data", "Login Data-journal", "Login Data For Account"]),
    });
    rules.push(CleanRule {
        id: "app.chrome.compact",
        tab: CleanTab::Applications,
        group: "Google Chrome",
        label: "Compact Databases",
        description: "Runs SQLite VACUUM on Chrome databases to reclaim unused space (close Chrome first).",
        default_checked: false,
        caution: None,
        process_names: chrome_procs,
        targets: chromium_sqlite_targets(&chrome_profiles, &["History", "Web Data", "Favicons", "Top Sites", "Network\\Cookies"]),
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Mozilla Firefox
    // -------------------------------------------------------------------------
    let ff_cache_profiles = firefox_profiles(&local.join("Mozilla").join("Firefox").join("Profiles"));
    let ff_roam_profiles = firefox_profiles(&roaming.join("Mozilla").join("Firefox").join("Profiles"));
    let ff_procs: &'static [&'static str] = &["firefox.exe"];
    rules.push(CleanRule {
        id: "app.firefox.cache",
        tab: CleanTab::Applications,
        group: "Mozilla Firefox",
        label: "Internet Cache",
        description: "Firefox cache2, startupCache, and thumbnail cache.",
        default_checked: true,
        caution: None,
        process_names: ff_procs,
        targets: ff_cache_profiles
            .iter()
            .flat_map(|p| {
                vec![
                    CleanTarget::DirContents { path: p.join("cache2") },
                    CleanTarget::DirContents { path: p.join("startupCache") },
                    CleanTarget::DirContents { path: p.join("thumbnails") },
                ]
            })
            .collect(),
    });
    rules.push(CleanRule {
        id: "app.firefox.cookies",
        tab: CleanTab::Applications,
        group: "Mozilla Firefox",
        label: "Cookies",
        description: "Firefox cookie SQLite databases.",
        default_checked: false,
        caution: Some("Deleting cookies will sign you out of most websites in Firefox."),
        process_names: ff_procs,
        targets: ff_roam_profiles
            .iter()
            .flat_map(|p| {
                vec![
                    CleanTarget::File(p.join("cookies.sqlite")),
                    CleanTarget::File(p.join("cookies.sqlite-wal")),
                    CleanTarget::File(p.join("cookies.sqlite-shm")),
                ]
            })
            .collect(),
    });
    rules.push(CleanRule {
        id: "app.firefox.crash",
        tab: CleanTab::Applications,
        group: "Mozilla Firefox",
        label: "Crash Reports",
        description: "Submitted and pending Firefox crash reports.",
        default_checked: true,
        caution: None,
        process_names: ff_procs,
        targets: vec![CleanTarget::DirContents {
            path: roaming.join("Mozilla").join("Firefox").join("Crash Reports"),
        }],
    });
    rules.push(CleanRule {
        id: "app.firefox.compact",
        tab: CleanTab::Applications,
        group: "Mozilla Firefox",
        label: "Compact Databases",
        description: "Runs SQLite VACUUM on Firefox databases (close Firefox first).",
        default_checked: false,
        caution: None,
        process_names: ff_procs,
        targets: chromium_sqlite_targets(&ff_roam_profiles, &["places.sqlite", "cookies.sqlite", "favicons.sqlite"]),
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Brave Browser
    // -------------------------------------------------------------------------
    let brave_profiles = chromium_profiles(
        &local.join("BraveSoftware").join("Brave-Browser").join("User Data"),
    );
    let brave_procs: &'static [&'static str] = &["brave.exe"];
    rules.push(CleanRule {
        id: "app.brave.cache",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Internet Cache",
        description: "Temporary web files, GPU cache, and code cache from Brave.",
        default_checked: true,
        caution: None,
        process_names: brave_procs,
        targets: chromium_cache_targets(&brave_profiles),
    });
    rules.push(CleanRule {
        id: "app.brave.history",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Internet History",
        description: "Browsing history and visited site databases.",
        default_checked: false,
        caution: Some("This will erase your Brave browsing history."),
        process_names: brave_procs,
        targets: chromium_file_targets(&brave_profiles, &["History", "History-journal", "Top Sites", "Top Sites-journal"]),
    });
    rules.push(CleanRule {
        id: "app.brave.cookies",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Cookies",
        description: "Saved website cookies (may sign you out of websites).",
        default_checked: false,
        caution: Some("Deleting cookies will sign you out of most websites in Brave."),
        process_names: brave_procs,
        targets: chromium_file_targets(&brave_profiles, &["Network\\Cookies", "Network\\Cookies-journal"]),
    });
    rules.push(CleanRule {
        id: "app.brave.session",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Session",
        description: "Saved open tabs and session restore files.",
        default_checked: false,
        caution: Some("This will clear your saved Brave tabs and sessions."),
        process_names: brave_procs,
        targets: chromium_dir_targets(&brave_profiles, &["Sessions"]),
    });
    rules.push(CleanRule {
        id: "app.brave.last_dl",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Last Download Location",
        description: "Resets Brave's remembered last download directory.",
        default_checked: true,
        caution: None,
        process_names: brave_procs,
        targets: chromium_json_targets(&brave_profiles, &["download.default_directory", "savefile.default_directory"]),
    });
    rules.push(CleanRule {
        id: "app.brave.bookmarks_bak",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Bookmarks Backup",
        description: "Removes Brave's Bookmarks.bak backup file.",
        default_checked: false,
        caution: None,
        process_names: brave_procs,
        targets: chromium_file_targets(&brave_profiles, &["Bookmarks.bak"]),
    });
    rules.push(CleanRule {
        id: "app.brave.passwords",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Saved Passwords",
        description: "Deletes Brave's saved passwords database (Login Data).",
        default_checked: false,
        caution: Some("This will permanently delete all saved passwords in Brave!"),
        process_names: brave_procs,
        targets: chromium_file_targets(&brave_profiles, &["Login Data", "Login Data-journal"]),
    });
    rules.push(CleanRule {
        id: "app.brave.compact",
        tab: CleanTab::Applications,
        group: "Brave Browser",
        label: "Compact Databases",
        description: "Runs SQLite VACUUM on Brave databases to reclaim unused space (close Brave first).",
        default_checked: false,
        caution: None,
        process_names: brave_procs,
        targets: chromium_sqlite_targets(&brave_profiles, &["History", "Web Data", "Favicons", "Top Sites", "Network\\Cookies"]),
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Opera / Opera GX
    // -------------------------------------------------------------------------
    let mut opera_profiles = vec![roaming.join("Opera Software").join("Opera Stable")];
    opera_profiles.push(roaming.join("Opera Software").join("Opera GX Stable"));
    let opera_cache_profiles = vec![
        local.join("Opera Software").join("Opera Stable"),
        local.join("Opera Software").join("Opera Stable").join("Default"),
        local.join("Opera Software").join("Opera GX Stable"),
        local.join("Opera Software").join("Opera GX Stable").join("Default"),
    ];
    let opera_procs: &'static [&'static str] = &["opera.exe"];
    rules.push(CleanRule {
        id: "app.opera.cache",
        tab: CleanTab::Applications,
        group: "Opera",
        label: "Internet Cache",
        description: "Cache files from Opera and Opera GX.",
        default_checked: true,
        caution: None,
        process_names: opera_procs,
        targets: chromium_cache_targets(&opera_cache_profiles),
    });
    rules.push(CleanRule {
        id: "app.opera.history",
        tab: CleanTab::Applications,
        group: "Opera",
        label: "Internet History",
        description: "Browsing history from Opera and Opera GX.",
        default_checked: false,
        caution: None,
        process_names: opera_procs,
        targets: chromium_file_targets(&opera_profiles, &["History", "History-journal"]),
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Vivaldi
    // -------------------------------------------------------------------------
    let vivaldi_profiles = chromium_profiles(&local.join("Vivaldi").join("User Data"));
    rules.push(CleanRule {
        id: "app.vivaldi.cache",
        tab: CleanTab::Applications,
        group: "Vivaldi",
        label: "Internet Cache",
        description: "Temporary web files, GPU cache, and code cache from Vivaldi.",
        default_checked: true,
        caution: None,
        process_names: &["vivaldi.exe"],
        targets: chromium_cache_targets(&vivaldi_profiles),
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Discord
    // -------------------------------------------------------------------------
    let discord_root = roaming.join("discord");
    rules.push(CleanRule {
        id: "app.discord.cache",
        tab: CleanTab::Applications,
        group: "Discord",
        label: "Cache",
        description: "Discord Cache, Code Cache, and GPUCache.",
        default_checked: true,
        caution: None,
        process_names: &["discord.exe"],
        targets: vec![
            CleanTarget::DirContents { path: discord_root.join("Cache") },
            CleanTarget::DirContents { path: discord_root.join("Code Cache") },
            CleanTarget::DirContents { path: discord_root.join("GPUCache") },
        ],
    });
    rules.push(CleanRule {
        id: "app.discord.logs",
        tab: CleanTab::Applications,
        group: "Discord",
        label: "Logs",
        description: "Discord diagnostic logs.",
        default_checked: true,
        caution: None,
        process_names: &["discord.exe"],
        targets: vec![CleanTarget::DirContents {
            path: discord_root.join("logs"),
            
        }],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Steam
    // -------------------------------------------------------------------------
    let pf86 = PathBuf::from(expand_env_vars("%ProgramFiles(x86)%"));
    let steam_root = pf86.join("Steam");
    rules.push(CleanRule {
        id: "app.steam.cache",
        tab: CleanTab::Applications,
        group: "Steam",
        label: "HTML Cache & Dumps",
        description: "Steam embedded browser cache and crash dumps.",
        default_checked: true,
        caution: None,
        process_names: &["steam.exe"],
        targets: vec![
            CleanTarget::DirContents { path: local.join("Steam").join("htmlcache") },
            CleanTarget::DirContents { path: steam_root.join("dumps") },
            CleanTarget::DirContents { path: steam_root.join("logs") },
        ],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> VS Code
    // -------------------------------------------------------------------------
    let vscode_root = roaming.join("Code");
    rules.push(CleanRule {
        id: "app.vscode.cache",
        tab: CleanTab::Applications,
        group: "Visual Studio Code",
        label: "Cache & Logs",
        description: "VS Code Cache, CachedData, GPUCache, and logs.",
        default_checked: false,
        caution: None,
        process_names: &["code.exe"],
        targets: vec![
            CleanTarget::DirContents { path: vscode_root.join("Cache") },
            CleanTarget::DirContents { path: vscode_root.join("CachedData") },
            CleanTarget::DirContents { path: vscode_root.join("GPUCache") },
            CleanTarget::DirContents { path: vscode_root.join("logs") },
        ],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Windows Media Player & Utilities
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "app.wmp.cache",
        tab: CleanTab::Applications,
        group: "Multimedia",
        label: "Windows Media Player Cache",
        description: "Media player artwork and transient cache.",
        default_checked: true,
        caution: None,
        process_names: &["wmplayer.exe"],
        targets: vec![CleanTarget::DirContents {
            path: local.join("Microsoft").join("Media Player").join("Art Cache"),
            
        }],
    });
    rules.push(CleanRule {
        id: "app.vlc.art",
        tab: CleanTab::Applications,
        group: "Multimedia",
        label: "VLC Media Player Cache",
        description: "VLC album art cache.",
        default_checked: true,
        caution: None,
        process_names: &["vlc.exe"],
        targets: vec![CleanTarget::DirContents {
            path: roaming.join("vlc").join("art"),
            
        }],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Windows Store
    // -------------------------------------------------------------------------
    let packages = local.join("Packages");
    rules.push(CleanRule {
        id: "app.store.photos",
        tab: CleanTab::Applications,
        group: "Windows Store",
        label: "Photos Temp Files",
        description: "Microsoft Photos app temporary cache.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: packages.join("Microsoft.Windows.Photos_8wekyb3d8bbwe").join("TempState"),
        }],
    });
    rules.push(CleanRule {
        id: "app.store.snip",
        tab: CleanTab::Applications,
        group: "Windows Store",
        label: "Snip & Sketch",
        description: "Snipping Tool / ScreenSketch temporary files.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: packages.join("Microsoft.ScreenSketch_8wekyb3d8bbwe").join("TempState"),
        }],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Applications
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "app.misc.onedrive",
        tab: CleanTab::Applications,
        group: "Applications",
        label: "Microsoft OneDrive",
        description: "OneDrive diagnostic logs.",
        default_checked: true,
        caution: None,
        process_names: &["onedrive.exe"],
        targets: vec![CleanTarget::DirContents {
            path: local.join("Microsoft").join("OneDrive").join("logs"),
        }],
    });
    rules.push(CleanRule {
        id: "app.misc.apple_install",
        tab: CleanTab::Applications,
        group: "Applications",
        label: "Apple Install Files",
        description: "Cached Apple / iTunes installer files and logs.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents { path: program_data.join("Apple Computer").join("Installer Cache") },
            CleanTarget::DirContents { path: program_data.join("Apple").join("Installer Cache") },
            CleanTarget::DirContents { path: local.join("Apple Computer").join("Logs") },
        ],
    });
    rules.push(CleanRule {
        id: "app.misc.ois",
        tab: CleanTab::Applications,
        group: "Applications",
        label: "MS Office Picture Manager",
        description: "Clears Microsoft Office Picture Manager cache and temp thumbnails.",
        default_checked: true,
        caution: None,
        process_names: &["ois.exe"],
        targets: vec![CleanTarget::DirContents {
            path: local.join("Microsoft").join("OIS"),
        }],
    });
    let tg_store = packages.join("TelegramMessengerLLP.TelegramDesktop_t4vj0pshhgkwm");
    rules.push(CleanRule {
        id: "app.misc.telegram",
        tab: CleanTab::Applications,
        group: "Applications",
        label: "Telegram",
        description: "Telegram Desktop & Store temporary media cache (keeps login & chats).",
        default_checked: false,
        caution: None,
        process_names: &["telegram.exe"],
        targets: vec![
            CleanTarget::DirContents {
                path: roaming.join("Telegram Desktop").join("tdata").join("user_data").join("cache"),
            },
            CleanTarget::DirContents {
                path: tg_store
                    .join("LocalCache")
                    .join("Roaming")
                    .join("Telegram Desktop UWP")
                    .join("tdata")
                    .join("user_data")
                    .join("cache"),
            },
            CleanTarget::DirContents {
                path: tg_store
                    .join("LocalCache")
                    .join("Roaming")
                    .join("Telegram Desktop UWP")
                    .join("tdata")
                    .join("user_data")
                    .join("media_cache"),
            },
            CleanTarget::DirContents {
                path: tg_store.join("TempState"),
            },
            CleanTarget::DirContents {
                path: tg_store.join("AC").join("Temp"),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Internet
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "app.net.qbittorrent",
        tab: CleanTab::Applications,
        group: "Internet",
        label: "qBittorrent",
        description: "qBittorrent log files (does not touch torrents or downloads).",
        default_checked: true,
        caution: None,
        process_names: &["qbittorrent.exe"],
        targets: vec![CleanTarget::DirContents {
            path: local.join("qBittorrent").join("logs"),
        }],
    });
    rules.push(CleanRule {
        id: "app.net.zoom",
        tab: CleanTab::Applications,
        group: "Internet",
        label: "Zoom",
        description: "Zoom logs and embedded web cache.",
        default_checked: false,
        caution: None,
        process_names: &["zoom.exe"],
        targets: vec![
            CleanTarget::DirContents { path: roaming.join("Zoom").join("logs") },
            CleanTarget::DirContents { path: roaming.join("Zoom").join("data").join("cefcache") },
        ],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Utilities
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "app.util.7zip",
        tab: CleanTab::Applications,
        group: "Utilities",
        label: "7-Zip",
        description: "Clears 7-Zip File Manager folder history.",
        default_checked: true,
        caution: None,
        process_names: &["7zfm.exe"],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\7-Zip\\FM",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "app.util.anydesk",
        tab: CleanTab::Applications,
        group: "Utilities",
        label: "AnyDesk",
        description: "AnyDesk diagnostic trace logs.",
        default_checked: false,
        caution: None,
        process_names: &["anydesk.exe"],
        targets: vec![
            CleanTarget::File(roaming.join("AnyDesk").join("ad.trace")),
            CleanTarget::File(program_data.join("AnyDesk").join("ad_svc.trace")),
        ],
    });
    rules.push(CleanRule {
        id: "app.util.nvidia",
        tab: CleanTab::Applications,
        group: "Utilities",
        label: "NVIDIA Install Files",
        description: "Leftover NVIDIA driver installer packages.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents { path: PathBuf::from(expand_env_vars("%SystemDrive%\\NVIDIA")) },
            CleanTarget::DirContents { path: program_data.join("NVIDIA Corporation").join("Downloader") },
        ],
    });
    rules.push(CleanRule {
        id: "app.util.win_client_temp",
        tab: CleanTab::Applications,
        group: "Utilities",
        label: "Windows Client Temp Files",
        description: "TempState folders across installed Store/UWP apps.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::ChildSubdirs {
            parent: packages,
            subdir: "TempState",
        }],
    });

    // -------------------------------------------------------------------------
    // APPLICATIONS -> Windows
    // -------------------------------------------------------------------------
    rules.push(CleanRule {
        id: "app.win.dx_shader",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "DirectX Shader Cache",
        description: "Compiled DirectX, NVIDIA, and AMD shader caches.",
        default_checked: false,
        caution: None,
        process_names: &[],
        targets: vec![
            CleanTarget::DirContents { path: local.join("D3DSCache") },
            CleanTarget::DirContents { path: local.join("NVIDIA").join("DXCache") },
            CleanTarget::DirContents { path: local.join("AMD").join("DxCache") },
        ],
    });
    rules.push(CleanRule {
        id: "app.win.mmc",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "MS Management Console",
        description: "MMC cached console window settings.",
        default_checked: true,
        caution: None,
        process_names: &["mmc.exe"],
        targets: vec![CleanTarget::DirContents { path: roaming.join("Microsoft").join("MMC") }],
    });
    rules.push(CleanRule {
        id: "app.win.game_explorer",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "Game Explorer",
        description: "Legacy Windows Game Explorer cached metadata.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: local.join("Microsoft").join("Windows").join("GameExplorer"),
        }],
    });
    rules.push(CleanRule {
        id: "app.win.ms_search",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "MS Search",
        description: "Clears Windows Search temporary cache and history.",
        default_checked: true,
        caution: None,
        process_names: &[],
        targets: vec![CleanTarget::DirContents {
            path: program_data.join("Microsoft").join("Search").join("Data").join("Temp"),
        }],
    });
    rules.push(CleanRule {
        id: "app.win.paint",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "MS Paint",
        description: "Recent file list in Microsoft Paint.",
        default_checked: true,
        caution: None,
        process_names: &["mspaint.exe"],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Paint\\Recent File List",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "app.win.wordpad",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "MS Wordpad",
        description: "Recent file list in WordPad.",
        default_checked: true,
        caution: None,
        process_names: &["wordpad.exe"],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Wordpad\\Recent File List",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "app.win.regedit",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "RegEdit",
        description: "Clears only the last visited key in Registry Editor.",
        default_checked: true,
        caution: None,
        process_names: &["regedit.exe"],
        targets: vec![CleanTarget::RegistrySingleValue {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Windows\\CurrentVersion\\Applets\\Regedit",
            value_name: "LastKey",
            view: RegView::Default,
        }],
    });
    rules.push(CleanRule {
        id: "app.win.rdp",
        tab: CleanTab::Applications,
        group: "Windows",
        label: "Remote Desktop",
        description: "Clears saved Remote Desktop connection history.",
        default_checked: true,
        caution: None,
        process_names: &["mstsc.exe"],
        targets: vec![CleanTarget::RegistryValues {
            hive: RegHive::Hkcu,
            subkey: "Software\\Microsoft\\Terminal Server Client\\Default",
            view: RegView::Default,
        }],
    });

    let installed = detect_installed_apps();
    rules.retain(|r| is_rule_installed(r, &installed));
    sort_rules_exact_order(&mut rules);
    rules
}

/// Canonical order matching the original app's exact group and option ordering.
fn sort_rules_exact_order(rules: &mut [CleanRule]) {
    const GROUP_ORDER: &[&str] = &[
        // Windows tab
        "Microsoft Edge",
        "Internet Explorer",
        "Windows Explorer",
        "System",
        "Advanced",
        "Windows Downloads",
        // Applications tab
        "Google Chrome",
        "Mozilla Firefox",
        "Brave Browser",
        "Opera",
        "Vivaldi",
        "Windows Store",
        "Applications",
        "Discord",
        "Steam",
        "Visual Studio Code",
        "Internet",
        "Multimedia",
        "Utilities",
        "Windows",
    ];
    const RULE_ORDER: &[&str] = &[
        // Microsoft Edge
        "win.edge.cache",
        "win.edge.history",
        "win.edge.cookies",
        "win.edge.bookmarks_bak",
        "win.edge.last_dl",
        "win.edge.metrics",
        "win.edge.session",
        "win.edge.formdata",
        "win.edge.passwords",
        "win.edge.compact",
        // Internet Explorer
        "win.ie.cache",
        "win.ie.history",
        "win.ie.cookies",
        "win.ie.typed_urls",
        "win.ie.index_dat",
        "win.ie.last_dl",
        "win.ie.autocomplete",
        "win.ie.passwords",
        // Windows Explorer
        "win.explorer.recent",
        "win.explorer.run_mru",
        "win.explorer.other_mru",
        "win.explorer.thumbs",
        "win.explorer.jumplists",
        "win.explorer.net_passwords",
        "win.explorer.icon_cache",
        // System
        "win.sys.recycle_bin",
        "win.sys.temp",
        "win.sys.clipboard",
        "win.sys.dumps",
        "win.sys.chkdsk",
        "win.sys.logs",
        "win.sys.etl",
        "win.sys.wer",
        "win.sys.dns",
        "win.sys.start_shortcuts",
        "win.sys.desktop_shortcuts",
        "win.sys.driver_logs",
        "win.sys.delivery_opt",
        "win.sys.notifications",
        "win.sys.net_usage",
        "win.sys.web_cache",
        "win.sys.wu_cache",
        // Advanced
        "win.adv.event_logs",
        "win.sys.prefetch",
        "win.adv.menu_order",
        "win.adv.tray_notify",
        "win.adv.window_cache",
        "win.adv.env_path",
        "win.adv.user_assist",
        "win.adv.custom_paths",
        "win.adv.wipe_free_space",
        "win.adv.webdav",
        // Windows Downloads
        "win.dl.apps",
        "win.dl.archives",
        "win.dl.images",
        "win.dl.media",
        "win.dl.docs",
        "win.dl.other",
        // Google Chrome
        "app.chrome.cache",
        "app.chrome.history",
        "app.chrome.cookies",
        "app.chrome.bookmarks_bak",
        "app.chrome.dl_history",
        "app.chrome.last_dl",
        "app.chrome.metrics",
        "app.chrome.session",
        "app.chrome.formdata",
        "app.chrome.passwords",
        "app.chrome.compact",
        // Mozilla Firefox
        "app.firefox.cache",
        "app.firefox.cookies",
        "app.firefox.crash",
        "app.firefox.compact",
        // Brave Browser
        "app.brave.cache",
        "app.brave.history",
        "app.brave.cookies",
        "app.brave.bookmarks_bak",
        "app.brave.last_dl",
        "app.brave.session",
        "app.brave.passwords",
        "app.brave.compact",
        // Opera / Vivaldi
        "app.opera.cache",
        "app.opera.history",
        "app.vivaldi.cache",
        // Windows Store
        "app.store.photos",
        "app.store.snip",
        // Applications
        "app.misc.apple_install",
        "app.misc.onedrive",
        "app.misc.ois",
        "app.misc.telegram",
        // Discord / Steam / VS Code
        "app.discord.cache",
        "app.discord.logs",
        "app.steam.cache",
        "app.vscode.cache",
        // Internet
        "app.net.qbittorrent",
        "app.net.zoom",
        // Multimedia
        "app.vlc.art",
        "app.wmp.cache",
        // Utilities
        "app.util.7zip",
        "app.util.anydesk",
        "app.util.nvidia",
        "app.util.win_client_temp",
        // Windows (Applications tab)
        "app.win.dx_shader",
        "app.win.game_explorer",
        "app.win.mmc",
        "app.win.paint",
        "app.win.ms_search",
        "app.win.wordpad",
        "app.win.regedit",
        "app.win.rdp",
    ];

    let tab_rank = |t: CleanTab| match t {
        CleanTab::Windows => 0usize,
        CleanTab::Applications => 1usize,
    };
    let group_rank = |g: &str| GROUP_ORDER.iter().position(|&x| x == g).unwrap_or(999);
    let rule_rank = |id: &str| RULE_ORDER.iter().position(|&x| x == id).unwrap_or(999);

    rules.sort_by_key(|r| (tab_rank(r.tab), group_rank(r.group), rule_rank(r.id)));
}

/// Snapshot of detected installed third-party apps (lowercased names/keys from disk & registry).
fn detect_installed_apps() -> HashSet<String> {
    let mut found = HashSet::new();
    let local = PathBuf::from(expand_env_vars("%LOCALAPPDATA%"));
    let roaming = PathBuf::from(expand_env_vars("%APPDATA%"));
    let pf = PathBuf::from(expand_env_vars("%ProgramFiles%"));
    let pf86 = PathBuf::from(expand_env_vars("%ProgramFiles(x86)%"));

    // 1. Direct executable / install-folder probes
    let checks: &[(&str, &[PathBuf])] = &[
        ("edge", &[
            pf86.join("Microsoft\\Edge\\Application\\msedge.exe"),
            pf.join("Microsoft\\Edge\\Application\\msedge.exe"),
        ]),
        ("chrome", &[
            pf.join("Google\\Chrome\\Application\\chrome.exe"),
            pf86.join("Google\\Chrome\\Application\\chrome.exe"),
            local.join("Google\\Chrome\\Application\\chrome.exe"),
        ]),
        ("firefox", &[
            pf.join("Mozilla Firefox\\firefox.exe"),
            pf86.join("Mozilla Firefox\\firefox.exe"),
        ]),
        ("brave", &[
            pf.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe"),
            pf86.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe"),
            local.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe"),
        ]),
        ("opera", &[
            local.join("Programs\\Opera\\opera.exe"),
            local.join("Programs\\Opera GX\\opera.exe"),
            pf.join("Opera\\opera.exe"),
            pf86.join("Opera\\opera.exe"),
        ]),
        ("vivaldi", &[
            local.join("Vivaldi\\Application\\vivaldi.exe"),
            pf.join("Vivaldi\\Application\\vivaldi.exe"),
        ]),
        ("discord", &[local.join("Discord\\Update.exe")]),
        ("steam", &[
            pf86.join("Steam\\steam.exe"),
            pf.join("Steam\\steam.exe"),
        ]),
        ("vscode", &[
            local.join("Programs\\Microsoft VS Code\\Code.exe"),
            pf.join("Microsoft VS Code\\Code.exe"),
        ]),
        ("vlc", &[
            pf.join("VideoLAN\\VLC\\vlc.exe"),
            pf86.join("VideoLAN\\VLC\\vlc.exe"),
        ]),
        ("onedrive", &[
            local.join("Microsoft\\OneDrive\\OneDrive.exe"),
            pf.join("Microsoft OneDrive\\OneDrive.exe"),
            pf86.join("Microsoft OneDrive\\OneDrive.exe"),
        ]),
        ("telegram", &[
            roaming.join("Telegram Desktop\\Telegram.exe"),
            local.join("Packages\\TelegramMessengerLLP.TelegramDesktop_t4vj0pshhgkwm"),
        ]),
        ("qbittorrent", &[
            pf.join("qBittorrent\\qbittorrent.exe"),
            pf86.join("qBittorrent\\qbittorrent.exe"),
        ]),
        ("zoom", &[
            roaming.join("Zoom\\bin\\Zoom.exe"),
            pf.join("Zoom\\bin\\Zoom.exe"),
        ]),
        ("7zip", &[
            pf.join("7-Zip\\7zFM.exe"),
            pf86.join("7-Zip\\7zFM.exe"),
        ]),
        ("anydesk", &[
            pf86.join("AnyDesk\\AnyDesk.exe"),
            pf.join("AnyDesk\\AnyDesk.exe"),
        ]),
        ("nvidia", &[
            pf.join("NVIDIA Corporation"),
            PathBuf::from("C:\\NVIDIA"),
        ]),
        ("apple", &[
            pf.join("Common Files\\Apple"),
            pf86.join("Common Files\\Apple"),
            pf.join("iTunes\\iTunes.exe"),
        ]),
        ("ois", &[
            pf.join("Microsoft Office\\Office14\\OIS.EXE"),
            pf86.join("Microsoft Office\\Office14\\OIS.EXE"),
            pf.join("Microsoft Office\\Office12\\OIS.EXE"),
            pf86.join("Microsoft Office\\Office12\\OIS.EXE"),
            local.join("Microsoft\\OIS"),
        ]),
    ];
    for &(tag, paths) in checks {
        if paths.iter().any(|p| p.exists()) {
            found.insert(tag.to_string());
        }
    }

    // 2. Also scan Windows Uninstall DisplayNames so custom-drive installs are detected automatically!
    let uninstall_sources: &[(RegHive, &str, RegView)] = &[
        (RegHive::Hklm, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall", RegView::Key64),
        (RegHive::Hklm, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall", RegView::Key32),
        (RegHive::Hkcu, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall", RegView::Default),
    ];
    for &(hive, base, view) in uninstall_sources {
        let Some(root) = RegKey::open_read(hive, base, view) else {
            continue;
        };
        for sub in root.subkey_names() {
            let Some(k) = RegKey::open_read(hive, &format!("{base}\\{sub}"), view) else {
                continue;
            };
            let Some(name) = k.read_string("DisplayName") else {
                continue;
            };
            let l = name.to_ascii_lowercase();
            if l.contains("google chrome") { found.insert("chrome".into()); }
            if l.contains("microsoft edge") && !l.contains("webview") { found.insert("edge".into()); }
            if l.contains("mozilla firefox") { found.insert("firefox".into()); }
            if l.contains("brave") { found.insert("brave".into()); }
            if l.contains("opera") { found.insert("opera".into()); }
            if l.contains("vivaldi") { found.insert("vivaldi".into()); }
            if l.contains("discord") { found.insert("discord".into()); }
            if l == "steam" || l.starts_with("steam ") { found.insert("steam".into()); }
            if l.contains("visual studio code") { found.insert("vscode".into()); }
            if l.contains("vlc media player") { found.insert("vlc".into()); }
            if l.contains("onedrive") { found.insert("onedrive".into()); }
            if l.contains("telegram") { found.insert("telegram".into()); }
            if l.contains("qbittorrent") { found.insert("qbittorrent".into()); }
            if l == "zoom" || l.starts_with("zoom ") || l.contains("zoom workplace") { found.insert("zoom".into()); }
            if l.contains("7-zip") { found.insert("7zip".into()); }
            if l.contains("anydesk") { found.insert("anydesk".into()); }
            if l.contains("nvidia") { found.insert("nvidia".into()); }
            if l.contains("itunes") || l.contains("apple software") || l.contains("icloud") { found.insert("apple".into()); }
        }
    }

    // 3. CCleaner-style registry key presence detection for Apple, OneDrive, and Office Picture Manager.
    let reg_checks: &[(&str, &[(RegHive, &str, RegView)])] = &[
        ("apple", &[
            (RegHive::Hkcu, "Software\\Apple Inc.", RegView::Default),
            (RegHive::Hklm, "SOFTWARE\\Apple Inc.", RegView::Key64),
            (RegHive::Hklm, "SOFTWARE\\Apple Inc.", RegView::Key32),
            (RegHive::Hkcu, "Software\\Apple Computer, Inc.", RegView::Default),
            (RegHive::Hklm, "SOFTWARE\\Apple Computer, Inc.", RegView::Key64),
        ]),
        ("onedrive", &[
            (RegHive::Hkcu, "Software\\Microsoft\\OneDrive", RegView::Default),
            (RegHive::Hklm, "SOFTWARE\\Microsoft\\OneDrive", RegView::Key64),
        ]),
        ("ois", &[
            (RegHive::Hkcu, "Software\\Microsoft\\Office\\16.0\\OIS", RegView::Default),
            (RegHive::Hkcu, "Software\\Microsoft\\Office\\15.0\\OIS", RegView::Default),
            (RegHive::Hkcu, "Software\\Microsoft\\Office\\14.0\\OIS", RegView::Default),
            (RegHive::Hkcu, "Software\\Microsoft\\Office\\12.0\\OIS", RegView::Default),
        ]),
    ];
    for &(tag, keys) in reg_checks {
        if keys
            .iter()
            .any(|&(h, sub, view)| crate::win_util::reg_key_exists(h, sub, view))
        {
            found.insert(tag.to_string());
        }
    }

    found
}

fn is_rule_installed(rule: &CleanRule, installed: &HashSet<String>) -> bool {
    let required: Option<&str> = match rule.group {
        "Microsoft Edge" => Some("edge"),
        "Google Chrome" => Some("chrome"),
        "Mozilla Firefox" => Some("firefox"),
        "Brave Browser" => Some("brave"),
        "Opera" => Some("opera"),
        "Vivaldi" => Some("vivaldi"),
        "Discord" => Some("discord"),
        "Steam" => Some("steam"),
        "Visual Studio Code" => Some("vscode"),
        _ => match rule.id {
            "app.vlc.art" => Some("vlc"),
            "app.misc.onedrive" => Some("onedrive"),
            "app.misc.telegram" => Some("telegram"),
            "app.misc.apple_install" => Some("apple"),
            "app.misc.ois" => Some("ois"),
            "app.net.qbittorrent" => Some("qbittorrent"),
            "app.net.zoom" => Some("zoom"),
            "app.util.7zip" => Some("7zip"),
            "app.util.anydesk" => Some("anydesk"),
            "app.util.nvidia" => Some("nvidia"),
            _ => None, // Built-in Windows components always shown
        },
    };
    match required {
        Some(tag) => installed.contains(tag),
        None => true,
    }
}

/// Group rules by `(tab, group)` preserving declaration order.
pub fn grouped_rules(rules: &[CleanRule], tab: CleanTab) -> Vec<(&'static str, Vec<&CleanRule>)> {
    let mut order: Vec<&'static str> = Vec::new();
    let mut map: BTreeMap<&'static str, Vec<&CleanRule>> = BTreeMap::new();
    for rule in rules.iter().filter(|r| r.tab == tab) {
        if !map.contains_key(rule.group) {
            order.push(rule.group);
        }
        map.entry(rule.group).or_default().push(rule);
    }
    order
        .into_iter()
        .filter_map(|g| map.remove(g).map(|list| (g, list)))
        .collect()
}

/// Compute default checked rule IDs.
pub fn default_selected_ids(rules: &[CleanRule]) -> BTreeSet<String> {
    rules
        .iter()
        .filter(|r| r.default_checked)
        .map(|r| r.id.to_string())
        .collect()
}

fn chromium_profiles(user_data: &Path) -> Vec<PathBuf> {
    let mut profiles = Vec::new();
    if user_data.is_dir() {
        let default = user_data.join("Default");
        if default.is_dir() {
            profiles.push(default);
        }
        if let Ok(entries) = fs::read_dir(user_data) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("Profile ") && entry.path().is_dir() {
                    profiles.push(entry.path());
                }
            }
        }
    }
    profiles
}

fn firefox_profiles(profiles_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(profiles_dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                out.push(entry.path());
            }
        }
    }
    out
}

fn chromium_cache_targets(profiles: &[PathBuf]) -> Vec<CleanTarget> {
    let mut out = Vec::new();
    for p in profiles {
        let cache_data = p.join("Cache\\Cache_Data");
        let cache_root = p.join("Cache");
        if cache_data.exists() {
            out.push(CleanTarget::DirContents { path: cache_data });
        } else if cache_root.exists() {
            out.push(CleanTarget::DirContents { path: cache_root });
        }
        for sub in ["Code Cache", "GPUCache", "ShaderCache", "Service Worker\\CacheStorage"] {
            let full = p.join(sub);
            if full.exists() {
                out.push(CleanTarget::DirContents { path: full });
            }
        }
    }
    out
}

fn chromium_file_targets(profiles: &[PathBuf], rels: &[&str]) -> Vec<CleanTarget> {
    let mut out = Vec::new();
    for p in profiles {
        for rel in rels {
            let full = p.join(rel);
            if full.exists() {
                out.push(CleanTarget::File(full));
            }
        }
    }
    out
}

fn chromium_dir_targets(profiles: &[PathBuf], rels: &[&str]) -> Vec<CleanTarget> {
    let mut out = Vec::new();
    for p in profiles {
        for rel in rels {
            let full = p.join(rel);
            if full.exists() {
                out.push(CleanTarget::DirContents {
                    path: full,
                    
                });
            }
        }
    }
    out
}

fn chromium_json_targets(profiles: &[PathBuf], keys: &'static [&'static str]) -> Vec<CleanTarget> {
    profiles
        .iter()
        .map(|p| p.join("Preferences"))
        .filter(|f| f.is_file())
        .map(|path| CleanTarget::JsonKeys { path, keys })
        .collect()
}

fn chromium_sqlite_targets(profiles: &[PathBuf], rels: &[&str]) -> Vec<CleanTarget> {
    let mut out = Vec::new();
    for p in profiles {
        for rel in rels {
            let full = p.join(rel);
            if full.is_file() {
                out.push(CleanTarget::CompactSqlite(full));
            }
        }
    }
    out
}

/// Runtime options supplied to Custom Clean Analyze / Run Cleaner jobs.
#[derive(Debug, Clone, Default)]
pub struct CleanOptions {
    pub custom_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub cookies_to_keep: Vec<String>,
    pub secure_delete: bool,
    /// Executables to close on the worker thread before starting cleanup.
    pub close_exes: Vec<String>,
}

/// A currently running application that conflicts with one or more selected cleanup rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningAppConflict {
    pub display_name: String,
    pub rule_label: String,
    pub exe_name: String,
}

fn rule_app_display_name(rule: &CleanRule) -> String {
    match rule.group {
        "Applications" | "Internet" | "Multimedia" | "Utilities" | "Windows" => rule
            .label
            .strip_suffix(" Cache")
            .unwrap_or(rule.label)
            .to_string(),
        g => g.to_string(),
    }
}

/// Detect running applications associated with the currently selected Custom Clean rules.
pub fn running_apps_for_rules(
    rules: &[CleanRule],
    selected: &BTreeSet<String>,
) -> Vec<RunningAppConflict> {
    let active = running_process_names();
    let explorer_open = crate::win_util::has_explorer_file_windows();
    let mut seen_exes = HashSet::new();
    let mut conflicts = Vec::new();
    for rule in rules {
        if !selected.contains(rule.id) {
            continue;
        }
        if explorer_open
            && rule.group == "Windows Explorer"
            && seen_exes.insert("explorer_windows".to_string())
        {
            conflicts.push(RunningAppConflict {
                display_name: "Windows Explorer".to_string(),
                rule_label: rule.label.to_string(),
                exe_name: "explorer_windows".to_string(),
            });
            continue;
        }
        for &proc_name in rule.process_names {
            let lower = proc_name.to_ascii_lowercase();
            if active.contains(&lower) && seen_exes.insert(lower.clone()) {
                conflicts.push(RunningAppConflict {
                    display_name: rule_app_display_name(rule),
                    rule_label: rule.label.to_string(),
                    exe_name: lower,
                });
            }
        }
    }
    conflicts
}

/// Run Analyze (`delete = false`) or Run Cleaner (`delete = true`) on a background thread.
pub fn spawn_clean_job(
    mut rules: Vec<CleanRule>,
    selected: BTreeSet<String>,
    options: CleanOptions,
    delete: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<CleanProgress>,
) {
    // Inject user-specified Custom Files and Folders dynamically.
    if let Some(custom_rule) = rules.iter_mut().find(|r| r.id == "win.adv.custom_paths") {
        custom_rule.targets = options
            .custom_paths
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| CleanTarget::CustomPath(PathBuf::from(expand_env_vars(s.trim()))))
            .collect();
    }
    std::thread::spawn(move || {
        let start = Instant::now();
        if delete && !options.close_exes.is_empty() && !cancel.load(Ordering::Relaxed) {
            let _ = tx.send(CleanProgress::Step {
                fraction: 0.0,
                current_label: format!(
                    "Closing {} running application(s)...",
                    options.close_exes.len()
                ),
            });
            crate::win_util::close_running_processes(&options.close_exes, &cancel);
        }
        let active_procs = running_process_names();
        let todo: Vec<&CleanRule> = rules.iter().filter(|r| selected.contains(r.id)).collect();
        let total_rules = todo.len().max(1);

        let mut results = Vec::new();
        let mut total_items = 0u64;
        let mut total_bytes = 0u64;
        let mut total_skipped = 0u64;
        let mut cancelled = false;

        for (idx, rule) in todo.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let _ = tx.send(CleanProgress::Step {
                fraction: idx as f32 / total_rules as f32,
                current_label: format!("{} - {}", rule.group, rule.label),
            });

            let proc_running = rule
                .process_names
                .iter()
                .any(|p| active_procs.contains(*p));

            // Respect Cookies to Keep allowlist safely on cookie DB rules.
            let is_cookie_rule = rule.id.ends_with(".cookies");
            if is_cookie_rule && !options.cookies_to_keep.is_empty() {
                let res = RuleResult {
                    id: rule.id.to_string(),
                    group: rule.group.to_string(),
                    label: rule.label.to_string(),
                    warning: Some(format!(
                        "Preserved cookies because {} domain(s) are in Cookies to Keep.",
                        options.cookies_to_keep.len()
                    )),
                    ..Default::default()
                };
                results.push(res);
                continue;
            }

            let mut res = RuleResult {
                id: rule.id.to_string(),
                group: rule.group.to_string(),
                label: rule.label.to_string(),
                warning: if proc_running {
                    Some(format!(
                        "{} is currently running (some files may be skipped).",
                        rule.group
                    ))
                } else {
                    None
                },
                ..Default::default()
            };

            let mut seen_paths = HashSet::new();
            for target in &rule.targets {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                execute_target(target, delete, &options, &cancel, &mut res, &mut seen_paths);
            }

            if res.items_count > 0 || res.skipped_count > 0 || res.warning.is_some() {
                total_items += res.items_count;
                total_bytes += res.bytes;
                total_skipped += res.skipped_count;
                results.push(res);
            }
        }

        let _ = tx.send(CleanProgress::Done(CleanSummary {
            is_clean_run: delete,
            total_items,
            total_bytes,
            total_skipped,
            elapsed_ms: start.elapsed().as_millis(),
            results,
            cancelled,
        }));
    });
}

fn execute_target(
    target: &CleanTarget,
    delete: bool,
    options: &CleanOptions,
    cancel: &AtomicBool,
    res: &mut RuleResult,
    seen: &mut HashSet<PathBuf>,
) {
    match target {
        CleanTarget::CompactSqlite(path) => {
            if !path.is_file() || is_path_excluded(path, &options.exclude_paths) {
                return;
            }
            if delete {
                match compact_sqlite_db(path) {
                    Ok(saved) => record_item(
                        res,
                        saved,
                        &format!("Compacted {} (saved {})", path.display(), crate::format::format_bytes(saved)),
                    ),
                    Err(e) => {
                        res.skipped_count += 1;
                        res.warning = Some(e);
                    }
                }
            } else {
                let sz = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                record_item(res, sz, &format!("SQLite DB: {}", path.display()));
            }
        }
        CleanTarget::WipeFreeSpace(drive) => {
            if delete {
                match wipe_free_space_drive(drive, cancel) {
                    Ok(written) => record_item(
                        res,
                        0,
                        &format!("Wiped {} of free space on {drive}", crate::format::format_bytes(written)),
                    ),
                    Err(e) => {
                        res.skipped_count += 1;
                        res.warning = Some(e);
                    }
                }
            } else {
                record_item(res, 0, &format!("Free space on {drive} (leaves 512 MB buffer)"));
            }
        }
        CleanTarget::DirContents { path, .. } => {
            if !path.is_dir() {
                return;
            }
            process_dir_recursive(path, delete, options, cancel, res, seen, None, None, true, true);
        }
        CleanTarget::DirFiltered {
            dir,
            prefix,
            suffix,
            recursive,
        } => {
            if !dir.is_dir() {
                return;
            }
            process_dir_recursive(
                dir,
                delete,
                options,
                cancel,
                res,
                seen,
                *prefix,
                *suffix,
                *recursive,
                false,
            );
        }
        CleanTarget::File(path) => {
            if !path.is_file() || is_path_excluded(path, &options.exclude_paths) || !seen.insert(path.clone()) {
                return;
            }
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if delete {
                match remove_file_checked(path, options.secure_delete) {
                    Ok(()) => record_item(res, size, &path.to_string_lossy()),
                    Err(_) => res.skipped_count += 1,
                }
            } else {
                record_item(res, size, &path.to_string_lossy());
            }
        }
        CleanTarget::DirExtensions { dir, exts } => {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let path = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_file() || ft.is_symlink() {
                    continue;
                }
                let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !exts.iter().any(|ext| name_lower.ends_with(ext)) {
                    continue;
                }
                if !seen.insert(path.clone()) || is_path_excluded(&path, &options.exclude_paths) {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if delete {
                    match remove_file_checked(&path, options.secure_delete) {
                        Ok(()) => record_item(res, size, &path.to_string_lossy()),
                        Err(_) => res.skipped_count += 1,
                    }
                } else {
                    record_item(res, size, &path.to_string_lossy());
                }
            }
        }
        CleanTarget::ChildSubdirs { parent, subdir } => {
            let Ok(entries) = fs::read_dir(parent) else {
                return;
            };
            for entry in entries.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let child = entry.path().join(subdir);
                if child.is_dir() {
                    process_dir_recursive(&child, delete, options, cancel, res, seen, None, None, true, true);
                }
            }
        }
        CleanTarget::DirExcludeExtensions { dir, exclude_exts } => {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let path = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_file() || ft.is_symlink() {
                    continue;
                }
                let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if exclude_exts.iter().any(|ext| name_lower.ends_with(ext)) {
                    continue;
                }
                if !seen.insert(path.clone()) || is_path_excluded(&path, &options.exclude_paths) {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if delete {
                    match remove_file_checked(&path, options.secure_delete) {
                        Ok(()) => record_item(res, size, &path.to_string_lossy()),
                        Err(_) => res.skipped_count += 1,
                    }
                } else {
                    record_item(res, size, &path.to_string_lossy());
                }
            }
        }
        CleanTarget::JsonKeys { path, keys } => {
            if !path.is_file() {
                return;
            }
            let Ok(raw) = fs::read_to_string(path) else {
                return;
            };
            let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                return;
            };
            let mut found = 0u64;
            for dotted in *keys {
                if remove_json_dotted_key(&mut val, dotted, delete) {
                    found += 1;
                }
            }
            if found > 0 {
                if delete {
                    if let Ok(updated) = serde_json::to_string(&val) {
                        if fs::write(path, updated).is_ok() {
                            res.items_count += found;
                            push_sample(res, &format!("{} ({found} preference key(s))", path.display()));
                        } else {
                            res.skipped_count += found;
                        }
                    }
                } else {
                    res.items_count += found;
                    push_sample(res, &format!("{} ({found} preference key(s))", path.display()));
                }
            }
        }
        CleanTarget::BrokenShortcuts { dir } => {
            if !dir.is_dir() {
                return;
            }
            let broken = find_broken_shortcuts(dir);
            for path in broken {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !seen.insert(path.clone()) || is_path_excluded(&path, &options.exclude_paths) {
                    continue;
                }
                let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if delete {
                    match remove_file_checked(&path, options.secure_delete) {
                        Ok(()) => record_item(res, size, &path.to_string_lossy()),
                        Err(_) => res.skipped_count += 1,
                    }
                } else {
                    record_item(res, size, &path.to_string_lossy());
                }
            }
        }
        CleanTarget::MissingEnvPath { hive, subkey, value_name, view } => {
            let Some(key) = RegKey::open_read(*hive, subkey, *view) else {
                return;
            };
            let Some((val_type, raw_bytes)) = key.read_raw_value(value_name) else {
                return;
            };
            let u16s: Vec<u16> = raw_bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let raw = crate::win_util::from_wide(&u16s);
            drop(key);
            let mut valid = Vec::new();
            let mut missing = Vec::new();
            for entry in raw.split(';') {
                let t = entry.trim();
                if t.is_empty() {
                    continue;
                }
                let exp = expand_env_vars(t);
                // Keep entries with unexpanded env vars or on non-fixed/unplugged drives conservatively.
                if exp.contains('%')
                    || !crate::win_util::is_on_fixed_drive(&exp)
                    || Path::new(&exp).exists()
                {
                    valid.push(t.to_string());
                } else {
                    missing.push(t.to_string());
                }
            }
            if missing.is_empty() {
                return;
            }
            if delete {
                if let Ok(wkey) = RegKey::open_write(*hive, subkey, *view) {
                    if wkey
                        .write_string_with_type(value_name, &valid.join(";"), val_type)
                        .is_ok()
                    {
                        for m in missing {
                            record_item(res, 0, &format!("PATH -> {m}"));
                        }
                    } else {
                        res.skipped_count += missing.len() as u64;
                    }
                } else {
                    res.skipped_count += missing.len() as u64;
                }
            } else {
                for m in missing {
                    record_item(res, 0, &format!("PATH -> {m}"));
                }
            }
        }
        CleanTarget::RegistryTreeValues { hive, subkey, view } => {
            clear_reg_tree_values(*hive, subkey, *view, delete, res, 0);
        }
        CleanTarget::CustomPath(path) => {
            if is_path_excluded(path, &options.exclude_paths) {
                return;
            }
            if path.is_file() {
                if !seen.insert(path.clone()) {
                    return;
                }
                let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                if delete {
                    match remove_file_checked(path, options.secure_delete) {
                        Ok(()) => record_item(res, size, &path.to_string_lossy()),
                        Err(_) => res.skipped_count += 1,
                    }
                } else {
                    record_item(res, size, &path.to_string_lossy());
                }
            } else if path.is_dir() {
                process_dir_recursive(path, delete, options, cancel, res, seen, None, None, true, true);
            }
        }
        CleanTarget::RegistrySingleValue {
            hive,
            subkey,
            value_name,
            view,
        } => {
            let Some(key) = RegKey::open_read(*hive, subkey, *view) else {
                return;
            };
            if key.read_raw_value(value_name).is_none() {
                return;
            }
            drop(key);
            if delete {
                if let Ok(wkey) = RegKey::open_write(*hive, subkey, *view) {
                    if wkey.delete_value(value_name).is_ok() {
                        record_item(
                            res,
                            0,
                            &format!("{}\\{subkey} -> {value_name}", hive.short_name()),
                        );
                    } else {
                        res.skipped_count += 1;
                    }
                } else {
                    res.skipped_count += 1;
                }
            } else {
                record_item(
                    res,
                    0,
                    &format!("{}\\{subkey} -> {value_name}", hive.short_name()),
                );
            }
        }
        CleanTarget::RegistryValues { hive, subkey, view } => {
            let Some(key) = RegKey::open_read(*hive, subkey, *view) else {
                return;
            };
            let names: Vec<String> = key
                .value_names()
                .into_iter()
                .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("MRUList"))
                .collect();
            drop(key);

            if names.is_empty() {
                return;
            }
            if delete {
                match RegKey::open_write(*hive, subkey, *view) {
                    Ok(wkey) => {
                        for name in names {
                            if wkey.delete_value(&name).is_ok() {
                                record_item(
                                    res,
                                    0,
                                    &format!("{}\\{} -> {}", hive.short_name(), subkey, name),
                                );
                            } else {
                                res.skipped_count += 1;
                            }
                        }
                        // Also reset MRUList ordering if present.
                        let _ = wkey.delete_value("MRUList");
                    }
                    Err(_) => {
                        res.skipped_count += names.len() as u64;
                    }
                }
            } else {
                for name in names {
                    record_item(
                        res,
                        0,
                        &format!("{}\\{} -> {}", hive.short_name(), subkey, name),
                    );
                }
            }
        }
        CleanTarget::RecycleBin => {
            let (count, bytes) = query_recycle_bin();
            if count == 0 && bytes == 0 {
                return;
            }
            if delete {
                if empty_recycle_bin() {
                    res.items_count += count.max(1);
                    res.bytes += bytes;
                    push_sample(res, "Recycle Bin emptied");
                } else {
                    res.skipped_count += count;
                    res.warning = Some("Could not empty Recycle Bin completely.".to_string());
                }
            } else {
                res.items_count += count.max(1);
                res.bytes += bytes;
                push_sample(res, &format!("Recycle Bin ({count} items)"));
            }
        }
        CleanTarget::Clipboard => {
            if delete {
                if clear_clipboard() {
                    record_item(res, 0, "Windows Clipboard cleared");
                } else {
                    res.skipped_count += 1;
                }
            } else {
                record_item(res, 0, "Windows Clipboard");
            }
        }
        CleanTarget::DnsCache => {
            if delete {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let status = Command::new("ipconfig")
                    .arg("/flushdns")
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
                match status {
                    Ok(o) if o.status.success() => {
                        record_item(res, 0, "DNS Resolver Cache flushed");
                    }
                    _ => {
                        res.skipped_count += 1;
                        res.warning = Some("Failed to flush DNS cache.".to_string());
                    }
                }
            } else {
                record_item(res, 0, "DNS Resolver Cache");
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_dir_recursive(
    dir: &Path,
    delete: bool,
    options: &CleanOptions,
    cancel: &AtomicBool,
    res: &mut RuleResult,
    seen: &mut HashSet<PathBuf>,
    prefix: Option<&str>,
    suffix: Option<&str>,
    recursive: bool,
    remove_empty_subdirs: bool,
) {
    if is_path_excluded(dir, &options.exclude_paths) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let path = entry.path();
        if is_path_excluded(&path, &options.exclude_paths) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Never traverse symlinks / junctions to prevent unintended deletion outside target.
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if recursive {
                process_dir_recursive(
                    &path,
                    delete,
                    options,
                    cancel,
                    res,
                    seen,
                    prefix,
                    suffix,
                    true,
                    remove_empty_subdirs,
                );
                if delete && remove_empty_subdirs {
                    let _ = fs::remove_dir(&path);
                }
            }
        } else if ft.is_file() {
            let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if let Some(p) = prefix {
                if !name_lower.starts_with(p) {
                    continue;
                }
            }
            if let Some(s) = suffix {
                if !name_lower.ends_with(s) {
                    continue;
                }
            }
            if !seen.insert(path.clone()) {
                continue;
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if delete {
                match remove_file_checked(&path, options.secure_delete) {
                    Ok(()) => record_item(res, size, &path.to_string_lossy()),
                    Err(_) => res.skipped_count += 1,
                }
            } else {
                record_item(res, size, &path.to_string_lossy());
            }
        }
    }
}

fn record_item(res: &mut RuleResult, bytes: u64, sample: &str) {
    res.items_count += 1;
    res.bytes += bytes;
    push_sample(res, sample);
}

fn push_sample(res: &mut RuleResult, sample: &str) {
    if res.sample_paths.len() < MAX_SAMPLE_PATHS {
        res.sample_paths.push(sample.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_remove_json_dotted_key() {
        let mut val: serde_json::Value = serde_json::json!({
            "download": {
                "default_directory": "C:\\Downloads",
                "prompt_for_download": true
            }
        });
        assert!(remove_json_dotted_key(&mut val, "download.default_directory", false));
        assert!(val["download"]["default_directory"].is_string());
        assert!(remove_json_dotted_key(&mut val, "download.default_directory", true));
        assert!(val["download"].get("default_directory").is_none());
        assert_eq!(val["download"]["prompt_for_download"], true);
        assert!(!remove_json_dotted_key(&mut val, "download.missing", true));
    }
}

fn remove_json_dotted_key(root: &mut serde_json::Value, dotted: &str, delete: bool) -> bool {
    let parts: Vec<&str> = dotted.split('.').collect();
    if parts.is_empty() {
        return false;
    }
    let mut cur = root;
    for part in &parts[..parts.len() - 1] {
        let Some(next) = cur.as_object_mut().and_then(|o| o.get_mut(*part)) else {
            return false;
        };
        cur = next;
    }
    let leaf = parts[parts.len() - 1];
    if let Some(obj) = cur.as_object_mut() {
        if obj.contains_key(leaf) {
            if delete {
                obj.remove(leaf);
            }
            return true;
        }
    }
    false
}

fn find_broken_shortcuts(dir: &Path) -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let esc = dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         Get-ChildItem -LiteralPath '{esc}' -Filter *.lnk -Recurse -ErrorAction SilentlyContinue | ForEach-Object {{ \
           try {{ \
             $t = $ws.CreateShortcut($_.FullName).TargetPath; \
             if ($t -and $t -match '^[A-Za-z]:\\\\') {{ \
               $dt = [System.IO.DriveInfo]::new($t.Substring(0,3)).DriveType; \
               if ($dt -eq 'Fixed' -and -not (Test-Path -LiteralPath $t)) {{ Write-Output $_.FullName }} \
             }} \
           }} catch {{}} \
         }}"
    );
    let Ok(output) = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn clear_reg_tree_values(
    hive: RegHive,
    subkey: &str,
    view: RegView,
    delete: bool,
    res: &mut RuleResult,
    depth: usize,
) {
    if depth > 6 {
        return;
    }
    let Some(key) = RegKey::open_read(hive, subkey, view) else {
        return;
    };
    let val_names: Vec<String> = key
        .value_names()
        .into_iter()
        .filter(|n| !n.is_empty())
        .collect();
    let subkeys = key.subkey_names();
    drop(key);

    if !val_names.is_empty() {
        if delete {
            if let Ok(wkey) = RegKey::open_write(hive, subkey, view) {
                for name in val_names {
                    if wkey.delete_value(&name).is_ok() {
                        record_item(res, 0, &format!("{}\\{subkey} -> {name}", hive.short_name()));
                    } else {
                        res.skipped_count += 1;
                    }
                }
            } else {
                res.skipped_count += val_names.len() as u64;
            }
        } else {
            for name in val_names {
                record_item(res, 0, &format!("{}\\{subkey} -> {name}", hive.short_name()));
            }
        }
    }
    for child in subkeys {
        clear_reg_tree_values(hive, &format!("{subkey}\\{child}"), view, delete, res, depth + 1);
    }
}
