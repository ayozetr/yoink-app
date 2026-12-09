// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The egui application: the tabbed shell and the download screen. This is the
//! native replacement for the React UI; it drives the same `yoink-core` backend
//! over the REST/WS contract (see [`crate::api`]).

use egui::RichText;

use crate::api::{
    is_music_url, Backend, Cmd, DownloadReq, Evt, HistoryEntry, MusicInfo, MusicTrack, SearchItem,
    Settings, VideoLite,
};
use crate::i18n::{tl, Lang};
use crate::theme;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Inicio,
    Cola,
    Historial,
    Ajustes,
    Logs,
}

enum Preview {
    None,
    Video(VideoLite),
    Playlist { title: String, count: usize },
    Music(MusicInfo),
}

enum Status {
    Idle,
    Analyzing,
    Downloading,
    Done(String),
    Error(String),
}

/// Which download owns the single in-flight slot (the backend serves one at a
/// time, so the UI gates on this).
#[derive(Clone, Copy, PartialEq)]
enum ActiveDl {
    /// A manual download from the Inicio tab. `audio` records what was requested
    /// at the time, so the interactive tag panel opens only for an audio file
    /// (reading the live `kind` would misfire if the toggle changed mid-download).
    Inicio { audio: bool },
    Queue(u64),
}

enum QStatus {
    Pending,
    Downloading,
    Done,
    Error(String),
}

/// How the UI theme is chosen: follow the OS, or a fixed dark/light.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }
    fn from_str(s: &str) -> ThemeMode {
        match s {
            "dark" => ThemeMode::Dark,
            "light" => ThemeMode::Light,
            _ => ThemeMode::System,
        }
    }
}

/// Local UI preferences persisted outside the backend settings (the web keeps
/// these in `localStorage`): the theme choice and the language override.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct UiPrefs {
    #[serde(default)]
    theme: String,
    /// `None` = follow the OS language; otherwise a [`Lang::code`].
    #[serde(default)]
    lang: Option<String>,
}

/// Base directory for the desktop UI's own small config files. Mirrors the
/// backend's path logic so it also works on Windows, where a GUI process has no
/// `HOME` (the backend uses `USERPROFILE`; see `backend-rs` `data_dir`). Without
/// this the Windows build silently lost every UI pref — theme, language, presets
/// and the "what's new" marker never persisted.
fn config_base() -> Option<std::path::PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
    if let Some(x) = var("XDG_CONFIG_HOME") {
        return Some(std::path::PathBuf::from(x));
    }
    #[cfg(target_os = "windows")]
    if let Some(a) = var("APPDATA") {
        return Some(std::path::PathBuf::from(a));
    }
    if let Some(h) = var("HOME") {
        return Some(std::path::PathBuf::from(h).join(".config"));
    }
    #[cfg(target_os = "windows")]
    if let Some(u) = var("USERPROFILE") {
        return Some(std::path::PathBuf::from(u).join(".config"));
    }
    None
}

/// The `<config>/yoink` directory the UI stores its JSON under.
fn config_dir() -> Option<std::path::PathBuf> {
    config_base().map(|b| b.join("yoink"))
}

/// Where UI prefs live (`<config>/yoink/ui.json`).
fn prefs_path() -> Option<std::path::PathBuf> {
    config_dir().map(|d| d.join("ui.json"))
}

fn load_prefs() -> UiPrefs {
    prefs_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_prefs(theme_mode: ThemeMode, lang_mode: Option<Lang>) {
    let prefs = UiPrefs {
        theme: theme_mode.as_str().to_string(),
        lang: lang_mode.map(|l| l.code().to_string()),
    };
    if let Some(path) = prefs_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(&prefs) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// A saved format preset: a named bundle of the advanced selectors, applied to
/// the current media in one click. Local convenience state, persisted as JSON.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Preset {
    name: String,
    kind: String,
    quality: String,
    container: String,
    audio_format: String,
    bitrate: String,
    codec: String,
    #[serde(default)]
    embed_subs: bool,
    #[serde(default)]
    embed_chapters: bool,
}

/// Where presets live (`<config>/yoink/presets.json`).
fn presets_path() -> Option<std::path::PathBuf> {
    config_dir().map(|d| d.join("presets.json"))
}

/// Load saved presets (empty on any problem).
fn load_presets() -> Vec<Preset> {
    presets_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Persist presets to disk (best-effort).
fn save_presets(presets: &[Preset]) {
    if let Some(path) = presets_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(presets) {
            let _ = std::fs::write(path, json);
        }
    }
}

/// What a queue item downloads: a plain URL (yt-dlp) or a resolved music track
/// (match → download → tag).
enum QSource {
    Url(String),
    Music(Box<MusicTrack>),
}

struct QueueItem {
    id: u64,
    label: String,
    kind: String,
    quality: String,
    container: String,
    audio: String,
    bitrate: String,
    source: QSource,
    status: QStatus,
    progress: f32,
    expanded: bool, // per-item format options panel open
}

/// Stage of the interactive audio tag panel.
#[derive(PartialEq)]
enum TagStage {
    Loading,
    Review,
    Applying,
}

/// State of the slide-in audio tag panel (auto-tag after a manual audio download,
/// or re-tagging from history).
struct Autotag {
    path: String,
    filename: String,
    stage: TagStage,
    candidates: Vec<crate::api::TagCandidate>,
    selected: i32, // -1 = manual edit / no catalogue match
    title: String,
    artist: String,
    album: String,
    year: String,
    genre: String,
    track_number: Option<i64>,
    cover_url: Option<String>,
    embed_lyrics: bool,
    anim: f32,         // slide-in progress 0..1
    manual_open: bool, // the "search manually" sub-panel is expanded
    manual_artist: String,
    manual_title: String,
}

pub struct App {
    backend: Backend,
    minter: crate::minter::Minter,
    dark: bool,
    theme_mode: ThemeMode,
    os_dark: Option<bool>,           // last probed OS light/dark preference
    theme_probe: std::time::Instant, // throttles re-probing the OS theme
    os_dark_tx: std::sync::mpsc::Sender<Option<bool>>, // background OS-theme probe result
    os_dark_rx: std::sync::mpsc::Receiver<Option<bool>>,
    os_probe_inflight: bool,         // a background OS-theme probe is running
    win_round_applied: Option<bool>, // last native window-rounding state pushed to DWM (Windows)
    lang: Lang,                      // the resolved UI language
    lang_mode: Option<Lang>,         // None = follow the OS language
    template_custom: bool,           // filename template: custom (free-text) vs a preset
    tab: Tab,
    url: String,
    prev_url: String, // last-seen url, to detect edits without relying on changed()
    analyze_pending: Option<std::time::Instant>, // debounce: auto-analyze a typed/pasted URL once it settles
    last_analyze: String, // the URL last sent to analyze(), so we don't re-analyze it
    prev_source: String,  // last-seen search source, to re-search when it changes
    searching: bool,      // a search query is debouncing or in flight (shows a spinner)
    kind: String,
    quality: String,
    container: String,
    audio_format: String,
    // Advanced options (single download).
    codec: String,   // any | h264 | h265 | vp9 | av1
    bitrate: String, // best | 320 | 256 | 192 | 128
    trim_start: String,
    trim_end: String,
    embed_subs: bool,
    subtitle_lang: String,
    embed_chapters: bool,
    source: String, // "youtube" | "soundcloud" for the search selector
    search_results: Vec<SearchItem>,
    music_filter: String, // music-import track filter
    music_selected: std::collections::HashSet<usize>, // selected track indices
    vr_layout: String,    // chosen immersive layout for a VR download
    cache_cleared: Option<bool>, // last "clear yt-dlp cache" result (feedback)
    search_pending: Option<std::time::Instant>,
    preview: Preview,
    status: Status,
    progress: f32,
    speed: Option<String>,
    eta: Option<String>,
    dl_phase: String, // current download phase: "downloading" | "processing"
    settings: Option<Settings>,
    settings_note: Option<String>,
    settings_scroll_to: Option<String>,
    settings_failed: bool,  // the backend never answered the settings request
    active_section: String, // settings section currently in view (for the nav scrollspy)
    history: Vec<HistoryEntry>,
    history_loaded: bool,
    hist_confirm: bool,       // "Clear history" awaiting the confirm click
    autotag: Option<Autotag>, // the open audio tag panel, if any
    hist_query: String,
    hist_hover: Option<usize>, // history row under the pointer (actions show on hover)
    logs_text: String,
    logs_path: String,
    logs_loaded: bool,
    active: Option<ActiveDl>,
    queue: Vec<QueueItem>,
    queue_url: String,
    next_qid: u64,
    queue_started: bool,
    q_drag: Option<u64>, // id of the queue item being dragged to reorder
    q_kind: String,
    q_quality: String,
    q_container: String,
    q_audio: String,
    q_bitrate: String,
    advanced_open: bool,
    supported_open: bool,
    presets: Vec<Preset>,
    preset_naming: bool,
    preset_name: String,
    update_available: Option<String>,
    update_asset_url: Option<String>,
    update_signature: Option<String>,
    update_progress: Option<f32>,
    update_error: Option<String>,
    update_dismissed: bool,
    update_checking: bool,         // a manual "check for updates" is in flight
    update_checked: bool,          // a check has completed (so we can show "up to date")
    startup_update_checked: bool,  // the one-time startup check has been triggered
    about_checked: bool,           // the user pressed "Check" in About (gates "up to date" there)
    ytdlp_version: Option<String>, // installed yt-dlp version, shown in About
    whatsnew: Vec<(String, String)>,
    whatsnew_open: bool,
    terms_open: bool,
    licenses_open: bool,
    deeplink_rx: std::sync::mpsc::Receiver<String>,
    tray_rx: std::sync::mpsc::Receiver<crate::tray::TrayMsg>,
    discord: crate::discord::Discord, // optional Discord Rich Presence
    discord_state: crate::discord::Presence, // last presence sent (dedup)
    window_hidden: bool,              // true while minimized to the tray
    tray_active: bool,                // a tray icon was actually created (safe to hide-to-tray)
    shot: Option<(String, std::time::Instant)>, // (output path, started) for YOINK_SHOT
    focus_url: bool,                  // a pending Ctrl+L: focus the URL field next frame
}

/// The OS light/dark preference, or `None` if it can't be determined. Tries
/// egui's own `system_theme` first (set by the windowing layer on macOS), then
/// the platform preference via `dark-light` — the XDG desktop portal on
/// Wayland/KDE and the registry on Windows. winit's `system_theme` is skipped on
/// Windows: it's unreliable for our borderless window there (as on Wayland), so
/// we read the registry directly instead.
fn detect_os_dark(ctx: &egui::Context) -> Option<bool> {
    if !cfg!(target_os = "windows") {
        if let Some(t) = ctx.system_theme() {
            return Some(t == egui::Theme::Dark);
        }
    }
    // dark-light 3.0: detect() returns Result<Mode, _> and Mode::Default became
    // Mode::Unspecified — treat both "unspecified" and any error as "unknown".
    match dark_light::detect() {
        Ok(dark_light::Mode::Dark) => Some(true),
        Ok(dark_light::Mode::Light) => Some(false),
        _ => None,
    }
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        pending: Option<String>,
        deeplink_rx: std::sync::mpsc::Receiver<String>,
        tray_rx: std::sync::mpsc::Receiver<crate::tray::TrayMsg>,
    ) -> App {
        // Default to following the OS; resolve the initial value from it (dark if
        // the system theme isn't known yet). The per-frame check in `ui` keeps it
        // in sync afterwards.
        let prefs = load_prefs();
        let theme_mode = if prefs.theme.is_empty() {
            ThemeMode::System
        } else {
            ThemeMode::from_str(&prefs.theme)
        };
        let lang_mode = prefs.lang.as_deref().and_then(crate::i18n::Lang::from_code);
        let os_dark = detect_os_dark(&cc.egui_ctx);
        let (os_dark_tx, os_dark_rx) = std::sync::mpsc::channel::<Option<bool>>();
        let dark = match theme_mode {
            ThemeMode::System => os_dark.unwrap_or(true),
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
        };
        crate::fonts::install(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, dark);
        // The web UI renders at a more generous scale; match it so controls and
        // text feel as spacious (overridable via YOINK_ZOOM for tuning).
        let zoom = std::env::var("YOINK_ZOOM")
            .ok()
            .and_then(|z| z.parse().ok())
            .unwrap_or(1.2_f32);
        cc.egui_ctx.set_zoom_factor(zoom);
        // Enables egui::Image to load remote thumbnails (JPEG/PNG/WebP over http).
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let mut app = App {
            backend: Backend::spawn(cc.egui_ctx.clone()),
            minter: crate::minter::Minter::new(crate::api::port()),
            dark,
            theme_mode,
            os_dark,
            theme_probe: std::time::Instant::now(),
            os_dark_tx,
            os_dark_rx,
            os_probe_inflight: false,
            win_round_applied: None,
            lang: lang_mode.unwrap_or_else(crate::i18n::detect_lang),
            lang_mode,
            template_custom: false,
            tab: Tab::Inicio,
            url: String::new(),
            prev_url: String::new(),
            analyze_pending: None,
            last_analyze: String::new(),
            prev_source: "youtube".into(),
            searching: false,
            kind: "video".into(),
            quality: "best".into(),
            container: "mp4".into(),
            audio_format: "mp3".into(),
            codec: "any".into(),
            bitrate: "best".into(),
            trim_start: String::new(),
            trim_end: String::new(),
            embed_subs: false,
            subtitle_lang: String::new(),
            embed_chapters: false,
            source: "youtube".into(),
            search_results: Vec::new(),
            music_filter: String::new(),
            music_selected: std::collections::HashSet::new(),
            vr_layout: "180_sbs".into(),
            cache_cleared: None,
            search_pending: None,
            preview: Preview::None,
            status: Status::Idle,
            progress: 0.0,
            speed: None,
            eta: None,
            dl_phase: String::new(),
            settings: None,
            settings_note: None,
            settings_scroll_to: None,
            settings_failed: false,
            active_section: "sec.general".into(),
            history: Vec::new(),
            history_loaded: false,
            hist_confirm: false,
            autotag: None,
            hist_query: String::new(),
            hist_hover: None,
            logs_text: String::new(),
            logs_path: String::new(),
            logs_loaded: false,
            active: None,
            queue: Vec::new(),
            queue_url: String::new(),
            next_qid: 0,
            queue_started: false,
            q_drag: None,
            q_kind: "video".into(),
            q_quality: "best".into(),
            q_container: "mp4".into(),
            q_audio: "mp3".into(),
            q_bitrate: "best".into(),
            advanced_open: false,
            supported_open: false,
            presets: load_presets(),
            preset_naming: false,
            preset_name: String::new(),
            update_available: None,
            update_asset_url: None,
            update_signature: None,
            update_progress: None,
            update_error: None,
            update_dismissed: false,
            update_checking: false,
            update_checked: false,
            startup_update_checked: false,
            about_checked: false,
            ytdlp_version: None,
            whatsnew: Vec::new(),
            whatsnew_open: false,
            terms_open: false,
            licenses_open: false,
            deeplink_rx,
            tray_rx,
            discord: crate::discord::Discord::spawn(true),
            discord_state: crate::discord::Presence::Idle,
            window_hidden: false,
            tray_active: false,
            shot: std::env::var("YOINK_SHOT")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|p| (p, std::time::Instant::now())),
            focus_url: false,
        };
        // A link the app was launched with (yoink://…) analyzes straight away.
        if let Some(url) = pending {
            app.url = url;
            app.analyze();
        }
        if std::env::var("YOINK_FAKE_UPDATE").is_ok() {
            app.update_available = Some("4.5.0".into());
            app.update_asset_url = Some("https://example.invalid/Yoink.AppImage".into());
            app.update_signature = Some("fake".into());
            if let Ok(p) = std::env::var("YOINK_FAKE_UPDATE_PROGRESS") {
                app.update_progress = p.parse().ok();
            }
        }
        // First launch after an update: fetch "what's new" since the last-seen version.
        let marker = whatsnew_marker();
        let last = marker
            .as_ref()
            .and_then(|m| std::fs::read_to_string(m).ok())
            .unwrap_or_default();
        let current = env!("CARGO_PKG_VERSION");
        if last.trim() != current {
            app.backend.send(Cmd::LoadWhatsNew {
                since: last.trim().to_string(),
            });
            if let Some(m) = &marker {
                if let Some(dir) = m.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(m, current);
            }
        }
        // Screenshot helpers (YOINK_SHOT): pick a tab / pre-analyze a URL to capture.
        if let Ok(t) = std::env::var("YOINK_SHOT_TAB") {
            app.tab = match t.as_str() {
                "cola" => Tab::Cola,
                "historial" => Tab::Historial,
                "ajustes" => Tab::Ajustes,
                "logs" => Tab::Logs,
                _ => Tab::Inicio,
            };
        }
        if std::env::var("YOINK_SHOT_LIGHT").is_ok() {
            app.theme_mode = ThemeMode::Light;
        }
        if let Ok(u) = std::env::var("YOINK_SHOT_URL") {
            if !u.is_empty() {
                app.url = u.clone();
                if is_url(&u) {
                    app.analyze();
                } else {
                    app.backend.send(Cmd::Search {
                        query: u,
                        source: app.source.clone(),
                    });
                }
            }
        }
        if std::env::var("YOINK_SHOT_ADV").is_ok() {
            app.advanced_open = true;
        }
        if std::env::var("YOINK_SHOT_PREVIEW").is_ok() {
            // Seed a fake video preview so the preview + advanced panel render
            // without hitting the network.
            app.preview = Preview::Video(VideoLite {
                title: "Big Buck Bunny — Official Blender Foundation Short Film".into(),
                thumbnail_url: None,
                uploader: Some("Blender Foundation".into()),
                duration_string: Some("9:56".into()),
                has_audio: true,
                source_lossless: false,
                is_vr: false,
                vr_layout: None,
                subtitle_langs: vec!["en".into(), "es".into()],
                has_chapters: true,
                formats: vec![crate::api::FmtLite {
                    resolution: Some("2160p".into()),
                    filesize: Some(734_003_200),
                    has_audio: false,
                }],
            });
            app.status = Status::Idle;
        }
        if std::env::var("YOINK_SHOT_SITES").is_ok() {
            app.supported_open = true;
        }
        if let Ok(sec) = std::env::var("YOINK_SHOT_SCROLL") {
            app.tab = Tab::Ajustes;
            app.settings_scroll_to = Some(sec);
        }
        if std::env::var("YOINK_SHOT_QUEUE").is_ok() {
            app.tab = Tab::Cola;
            let mk = |id, label: &str, kind: &str, st, pr| QueueItem {
                id,
                label: label.into(),
                kind: kind.into(),
                quality: "best".into(),
                container: "mp4".into(),
                audio: "mp3".into(),
                bitrate: "best".into(),
                source: QSource::Url("https://www.youtube.com/watch?v=x".into()),
                status: st,
                progress: pr,
                expanded: false,
            };
            app.queue = vec![
                mk(
                    1,
                    "Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film",
                    "video",
                    QStatus::Downloading,
                    0.42,
                ),
                mk(2, "Never Gonna Give You Up", "audio", QStatus::Pending, 0.0),
                mk(
                    3,
                    "Together Forever (Official Video)",
                    "video",
                    QStatus::Done,
                    1.0,
                ),
            ];
        }
        if std::env::var("YOINK_SHOT_WHATSNEW").is_ok() {
            app.whatsnew = vec![(
                "v4.5.0".into(),
                "## Novedades de la cola\n- Cada elemento guarda su propio formato\n- Barras de progreso por descarga\n\nTambién se pulió el modal de webs soportadas y los ajustes.".into(),
            )];
            app.whatsnew_open = true;
        }
        app
    }

    fn drain_events(&mut self) {
        while let Ok(evt) = self.backend.rx.try_recv() {
            match evt {
                Evt::Settings(s) => {
                    self.minter.set_auto(s.po_token_mode == "auto");
                    self.discord.set_enabled(s.discord_rpc);
                    // A loaded template that isn't one of the presets is a custom one.
                    self.template_custom = !TEMPLATE_PRESETS
                        .iter()
                        .any(|(v, _)| *v == s.filename_template);
                    // Run the one-time startup update check now that we know the
                    // user's preference (honouring the "check for updates" setting).
                    if !self.startup_update_checked {
                        self.startup_update_checked = true;
                        // Not under Flatpak: there, Flatpak owns updates (see
                        // api::running_in_flatpak) and the AppImage is unaffected.
                        if s.check_updates && !crate::api::running_in_flatpak() {
                            self.backend.send(Cmd::CheckUpdate);
                        }
                    }
                    self.settings_failed = false;
                    self.settings = Some(*s);
                }
                Evt::SettingsLoadFailed => self.settings_failed = true,
                Evt::SettingsSaved => self.settings_note = Some("Guardado".into()),
                Evt::CacheCleared(ok) => self.cache_cleared = Some(ok),
                Evt::UpdateAvailable {
                    version,
                    asset_url,
                    signature,
                } => {
                    self.update_available = Some(version);
                    self.update_asset_url = asset_url;
                    self.update_signature = signature;
                    self.update_checking = false;
                    self.update_checked = true;
                }
                Evt::UpToDate => {
                    self.update_checking = false;
                    self.update_checked = true;
                }
                Evt::UpdateProgress(pct) => self.update_progress = Some(pct),
                Evt::UpdateInstalled(path) => {
                    self.minter.shutdown();
                    // Linux: relaunch the swapped-in AppImage, but *after* this
                    // process is gone. A detached `sh` (own process group, so it
                    // survives our exit) waits a moment, then execs the new binary.
                    // Without the delay the new instance starts while our single-
                    // instance socket is still live, sees "another instance", and
                    // quietly exits — the "updated but never reopened" bug.
                    #[cfg(not(target_os = "windows"))]
                    {
                        use std::os::unix::process::CommandExt;
                        let _ = std::process::Command::new("sh")
                            .arg("-c")
                            .arg(r#"sleep 1; exec "$0""#)
                            .arg(&path)
                            .process_group(0)
                            .spawn();
                    }
                    // Windows: the NSIS installer is already running; it replaces
                    // the (locked) files once we exit and relaunches the app, so
                    // here we just quit to release the locks.
                    #[cfg(target_os = "windows")]
                    let _ = &path;
                    std::process::exit(0);
                }
                Evt::UpdateError(e) => {
                    self.update_progress = None;
                    self.update_error = Some(e);
                }
                Evt::WhatsNew(entries) => {
                    if !entries.is_empty() {
                        self.whatsnew = entries;
                        // Don't pop it over a screenshot capture (unless forced).
                        self.whatsnew_open =
                            self.shot.is_none() || std::env::var("YOINK_SHOT_WHATSNEW").is_ok();
                    }
                }
                Evt::History(h) => {
                    self.history = h;
                    // Prefetched at startup — don't refetch when the tab opens.
                    self.history_loaded = true;
                }
                Evt::Logs { path, content } => {
                    self.logs_path = path;
                    self.logs_text = content;
                    self.logs_loaded = true;
                }
                Evt::YtdlpVersion(v) => self.ytdlp_version = Some(v),
                Evt::Analyzing => self.status = Status::Analyzing,
                Evt::Info(v) => {
                    // Seed the VR layout picker from the detected projection.
                    if v.is_vr {
                        self.vr_layout =
                            v.vr_layout.clone().unwrap_or_else(|| "180_sbs".to_string());
                    }
                    self.preview = Preview::Video(v);
                    self.status = Status::Idle;
                    self.search_results.clear();
                }
                Evt::QueueTitle { id, title } => {
                    if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
                        it.label = title;
                    }
                }
                Evt::AutotagResults {
                    candidates,
                    current,
                } => {
                    if let Some(tag) = self.autotag.as_mut() {
                        tag.candidates = candidates;
                        if !tag.candidates.is_empty() {
                            tag_fill(tag, 0);
                        } else {
                            tag.selected = -1; // no catalogue match → manual edit
                                               // Fall back to the file's existing tags so the panel
                                               // isn't empty (re-tagging, or an unmatched track).
                            if let Some(c) = current {
                                if !c.title.is_empty() {
                                    tag.title = c.title;
                                }
                                if !c.artist.is_empty() {
                                    tag.artist = c.artist;
                                }
                                if !c.album.is_empty() {
                                    tag.album = c.album;
                                }
                                if !c.year.is_empty() {
                                    tag.year = c.year;
                                }
                                if !c.genre.is_empty() {
                                    tag.genre = c.genre;
                                }
                            }
                        }
                        tag.stage = TagStage::Review;
                    }
                }
                Evt::AutotagApplied { ok } => {
                    if ok {
                        self.autotag = None; // tags written → close + refresh history
                        self.backend.send(Cmd::LoadHistory);
                    } else if let Some(tag) = self.autotag.as_mut() {
                        tag.stage = TagStage::Review;
                    }
                }
                Evt::SearchResults { query, items } => {
                    // Only accept the response for exactly what's typed now. A
                    // response for an earlier keystroke (the field has moved on, or
                    // was cleared / turned into a URL) is a stale result and would
                    // otherwise clobber the current ones with unrelated hits.
                    if query == self.url.trim() && !query.is_empty() {
                        self.search_results = items;
                        self.searching = false;
                    }
                }
                Evt::Playlist { title, count } => {
                    self.preview = Preview::Playlist { title, count };
                    self.status = Status::Idle;
                }
                Evt::Music(info) => {
                    // Default to every track selected; clear any previous filter.
                    self.music_selected = (0..info.tracks.len()).collect();
                    self.music_filter.clear();
                    self.preview = Preview::Music(*info);
                    self.status = Status::Idle;
                }
                Evt::AnalyzeErr(e) => {
                    self.preview = Preview::None;
                    self.status = Status::Error(e);
                }
                Evt::Progress {
                    percent,
                    speed,
                    eta,
                    status,
                } => {
                    let frac = (percent / 100.0).clamp(0.0, 1.0);
                    match self.active {
                        Some(ActiveDl::Queue(id)) => {
                            if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
                                it.progress = frac;
                            }
                        }
                        _ => {
                            self.status = Status::Downloading;
                            self.progress = frac;
                            self.speed = speed;
                            self.eta = eta;
                            self.dl_phase = status;
                        }
                    }
                }
                Evt::Done(path) => {
                    if self.settings.as_ref().is_some_and(|s| s.notify_on_complete) {
                        notify_done(tl(self.lang, "inicio.downloaded"), &path);
                    }
                    // Refresh the history live so a finished download shows up
                    // right away — the Historial tab only loads lazily once, so
                    // without this a new entry appears only after a restart.
                    self.backend.send(Cmd::LoadHistory);
                    match self.active.take() {
                        Some(ActiveDl::Queue(id)) => {
                            if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
                                it.progress = 1.0;
                                it.status = QStatus::Done;
                            }
                        }
                        other => {
                            self.progress = 1.0;
                            self.status = Status::Done(path.clone());
                            // A manual audio download opens the interactive tag
                            // panel (the queue tags silently instead). Gate on what
                            // was actually downloaded, not the live `kind` toggle,
                            // so a video download never pops the tag panel.
                            if matches!(other, Some(ActiveDl::Inicio { audio: true })) {
                                let filename = std::path::Path::new(&path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("")
                                    .to_string();
                                self.open_autotag(path, filename);
                            }
                        }
                    }
                }
                Evt::DownloadErr(e) => match self.active.take() {
                    Some(ActiveDl::Queue(id)) => {
                        if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
                            it.status = QStatus::Error(e);
                        }
                    }
                    _ => self.status = Status::Error(e),
                },
            }
        }
    }

    /// Mirror the current state to Discord Rich Presence. Only runs while the window
    /// is open — hiding to the tray clears the presence separately.
    fn update_discord(&mut self) {
        if self.window_hidden {
            return;
        }
        let p = if self.active.is_some() {
            crate::discord::Presence::Downloading
        } else {
            crate::discord::Presence::Idle
        };
        if p != self.discord_state {
            self.discord_state = p;
            self.discord.set(p);
        }
    }

    /// Start the next queued item when the queue is running and nothing else is.
    fn pump_queue(&mut self) {
        if self.active.is_some() || !self.queue_started {
            return;
        }
        let Some(it) = self
            .queue
            .iter_mut()
            .find(|i| matches!(i.status, QStatus::Pending))
        else {
            return;
        };
        it.status = QStatus::Downloading;
        it.progress = 0.0;
        let id = it.id;
        self.active = Some(ActiveDl::Queue(id));
        match &it.source {
            QSource::Url(url) => {
                let kind = it.kind.clone();
                let is_audio = kind == "audio";
                self.backend.send(Cmd::Download(
                    Box::new(DownloadReq {
                        url: url.clone(),
                        quality: (!is_audio).then(|| it.quality.clone()),
                        kind,
                        container: it.container.clone(),
                        audio_format: it.audio.clone(),
                        audio_bitrate: (is_audio && it.bitrate != "best")
                            .then(|| it.bitrate.clone()),
                        ..Default::default()
                    }),
                ));
            }
            QSource::Music(track) => {
                self.backend.send(Cmd::ImportTrack(track.clone()));
            }
        }
    }

    /// Stop the queue: abort the active download and leave its item pending.
    fn queue_stop(&mut self) {
        self.backend.send(Cmd::CancelDownload);
        if let Some(ActiveDl::Queue(id)) = self.active.take() {
            if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
                it.status = QStatus::Pending;
                it.progress = 0.0;
            }
        }
        self.queue_started = false;
    }

    /// Cancel the manual (Inicio) download in flight: abort it and return the
    /// tab to idle so the user can start another. The backend kills yt-dlp when
    /// the WS download task is aborted; no further events arrive for it.
    fn inicio_cancel(&mut self) {
        self.backend.send(Cmd::CancelDownload);
        self.active = None;
        self.status = Status::Idle;
        self.progress = 0.0;
        self.speed = None;
        self.eta = None;
        self.dl_phase.clear();
    }

    /// Skip the current download: abort it, drop its item, and let the queue move on.
    fn queue_skip(&mut self) {
        self.backend.send(Cmd::CancelDownload);
        if let Some(ActiveDl::Queue(id)) = self.active.take() {
            self.queue.retain(|i| i.id != id);
        }
    }

    fn queue_add(&mut self) {
        let url = self.queue_url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let id = self.next_qid;
        self.queue.push(QueueItem {
            id,
            label: url.clone(),
            kind: self.q_kind.clone(),
            quality: self.q_quality.clone(),
            container: self.q_container.clone(),
            audio: self.q_audio.clone(),
            bitrate: self.q_bitrate.clone(),
            source: QSource::Url(url.clone()),
            status: QStatus::Pending,
            progress: 0.0,
            expanded: false,
        });
        self.next_qid += 1;
        self.queue_url.clear();
        // Resolve the content title in the background so the row shows the name,
        // not the raw link (if it's not already a URL, skip — nothing to resolve).
        if is_url(&url) {
            self.backend.send(Cmd::ResolveTitle { id, url });
        }
    }

    /// Enqueue every track of a resolved music import (match → download → tag).
    fn enqueue_music(&mut self, info: &MusicInfo) {
        for (i, t) in info.tracks.iter().enumerate() {
            // Only the picked tracks (the panel defaults to all selected).
            if !self.music_selected.contains(&i) {
                continue;
            }
            self.queue.push(QueueItem {
                id: self.next_qid,
                label: format!("{} — {}", t.artists, t.title),
                kind: "music".into(),
                quality: "best".into(),
                container: "mp4".into(),
                audio: "mp3".into(),
                bitrate: "best".into(),
                source: QSource::Music(Box::new(t.clone())),
                status: QStatus::Pending,
                progress: 0.0,
                expanded: false,
            });
            self.next_qid += 1;
        }
        self.queue_started = true; // music import starts immediately
    }

    fn analyze(&mut self) {
        let url = self.url.trim().to_string();
        if url.is_empty() {
            return;
        }
        // Remember what we analyzed so the auto-analyze debounce doesn't re-fire
        // for the same URL (and cancel any pending auto-analyze).
        self.analyze_pending = None;
        self.last_analyze = url.clone();
        self.preview = Preview::None;
        self.status = Status::Analyzing;
        self.search_results.clear();
        self.search_pending = None;
        if is_music_url(&url) {
            self.backend.send(Cmd::ResolveMusic(url));
        } else {
            self.backend.send(Cmd::Analyze(url));
        }
    }

    /// Analyze a picked search result.
    fn pick(&mut self, url: String) {
        self.url = url;
        self.analyze();
    }

    fn start_download(&mut self) {
        if self.active.is_some() {
            return; // one download at a time
        }
        let video = self.kind == "video";
        self.active = Some(ActiveDl::Inicio { audio: !video });
        self.progress = 0.0;
        self.speed = None;
        self.eta = None;
        self.status = Status::Downloading;
        let is_vr = video && matches!(&self.preview, Preview::Video(v) if v.is_vr);
        self.backend.send(Cmd::Download(
            Box::new(DownloadReq {
                url: self.url.trim().to_string(),
                kind: self.kind.clone(),
                quality: video.then(|| self.quality.clone()),
                container: self.container.clone(),
                audio_format: self.audio_format.clone(),
                video_codec: (video && self.codec != "any").then(|| self.codec.clone()),
                audio_bitrate: (!video && self.bitrate != "best").then(|| self.bitrate.clone()),
                embed_subs: video && self.embed_subs,
                subtitle_lang: (video && self.embed_subs && !self.subtitle_lang.is_empty())
                    .then(|| self.subtitle_lang.clone()),
                embed_chapters: video && self.embed_chapters,
                trim_start: parse_timecode(&self.trim_start),
                trim_end: parse_timecode(&self.trim_end),
                is_vr,
                vr_layout: is_vr.then(|| self.vr_layout.clone()),
                auto_vr: false,
                // Size estimate for the backend's free-disk pre-check (best-effort).
                estimated_size: match &self.preview {
                    Preview::Video(v) => v.estimated_size(&self.kind, &self.quality),
                    _ => None,
                },
            }),
        ));
    }
}

/// The shared frame for a custom modal panel (surface fill, rounded, bordered,
/// with a soft drop shadow).
fn modal_frame(p: theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(16)
        .stroke(egui::Stroke::new(1.0, p.line))
        .shadow(egui::epaint::Shadow {
            offset: [0, 12],
            blur: 48,
            spread: 0,
            color: egui::Color32::from_black_alpha(140),
        })
        .inner_margin(egui::Margin::same(22))
}

/// A modal close button (an X that lights up on hover). Returns its response.
fn close_button(ui: &mut egui::Ui, p: theme::Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let hov = resp.hovered();
    if hov {
        ui.painter().rect_filled(rect, 8.0, p.surface_hi);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if hov { p.fg } else { p.fg_dim };
    let irect = egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0));
    crate::icons::img("x", 16.0, col).paint_at(ui, irect);
    resp
}

/// A small square icon button (26×26) that lights up on hover. Returns true when
/// clicked. Used for the queue row's remove/reorder controls.
fn icon_btn(ui: &mut egui::Ui, p: theme::Palette, icon: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
    let hov = resp.hovered();
    if hov {
        ui.painter().rect_filled(rect, 7.0, p.surface_hi);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if hov { p.fg } else { p.fg_dim };
    let ir = egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0));
    crate::icons::img(icon, 14.0, col).paint_at(ui, ir);
    resp.clicked()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WinBtn {
    Minimize,
    Maximize,
    Close,
}

/// A custom window-control button (minimize / maximize / close). On hover the
/// glyph lights up instead of drawing a background: brighter for minimize and
/// maximize, red for close. The glyphs are drawn directly so they stay crisp.
fn win_btn(ui: &mut egui::Ui, p: theme::Palette, kind: WinBtn) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(44.0, 34.0), egui::Sense::click());
    let hov = resp.hovered();
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if hov {
        if kind == WinBtn::Close {
            egui::Color32::from_rgb(237, 80, 80)
        } else {
            // Full-contrast foreground (works in both light and dark themes).
            p.fg
        }
    } else {
        p.fg_dim
    };
    let c = rect.center();
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.3, col);
    let h = 5.0; // half-extent of each glyph
    match kind {
        WinBtn::Minimize => {
            painter.line_segment([egui::pos2(c.x - h, c.y), egui::pos2(c.x + h, c.y)], stroke);
        }
        WinBtn::Maximize => {
            let r = egui::Rect::from_center_size(c, egui::vec2(h * 2.0, h * 2.0));
            painter.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Inside);
        }
        WinBtn::Close => {
            painter.line_segment(
                [egui::pos2(c.x - h, c.y - h), egui::pos2(c.x + h, c.y + h)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(c.x - h, c.y + h), egui::pos2(c.x + h, c.y - h)],
                stroke,
            );
        }
    }
    resp
}

/// Edge/corner resize handles for the borderless window — thin interactive strips
/// in a foreground layer that start a compositor resize on drag (elsewhere the
/// pointer falls through to the UI below).
fn resize_handles(ctx: &egui::Context) {
    use egui::{CursorIcon as Cur, ResizeDirection as Dir};
    let r = ctx.content_rect();
    let b = 6.0;
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    };
    let handles = [
        // Edges first, then corners (corners are added later so they win overlap).
        (
            "rz_n",
            rect(r.left() + b, r.top(), r.right() - b, r.top() + b),
            Dir::North,
            Cur::ResizeVertical,
        ),
        (
            "rz_s",
            rect(r.left() + b, r.bottom() - b, r.right() - b, r.bottom()),
            Dir::South,
            Cur::ResizeVertical,
        ),
        (
            "rz_w",
            rect(r.left(), r.top() + b, r.left() + b, r.bottom() - b),
            Dir::West,
            Cur::ResizeHorizontal,
        ),
        (
            "rz_e",
            rect(r.right() - b, r.top() + b, r.right(), r.bottom() - b),
            Dir::East,
            Cur::ResizeHorizontal,
        ),
        (
            "rz_nw",
            rect(r.left(), r.top(), r.left() + b, r.top() + b),
            Dir::NorthWest,
            Cur::ResizeNwSe,
        ),
        (
            "rz_ne",
            rect(r.right() - b, r.top(), r.right(), r.top() + b),
            Dir::NorthEast,
            Cur::ResizeNeSw,
        ),
        (
            "rz_sw",
            rect(r.left(), r.bottom() - b, r.left() + b, r.bottom()),
            Dir::SouthWest,
            Cur::ResizeNeSw,
        ),
        (
            "rz_se",
            rect(r.right() - b, r.bottom() - b, r.right(), r.bottom()),
            Dir::SouthEast,
            Cur::ResizeNwSe,
        ),
    ];
    egui::Area::new(egui::Id::unique("resize-handles"))
        .order(egui::Order::Foreground)
        .fixed_pos(r.min)
        .show(ctx, |ui| {
            for (id, hr, dir, cur) in handles {
                let resp = ui.interact(hr, egui::Id::unique(id), egui::Sense::drag());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(cur);
                }
                if resp.drag_started() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                }
            }
        });
}

/// Dim the app behind a modal with a *rounded* overlay, painted on a layer above
/// the UI but below the modal. A modal's own backdrop is a full rectangle that
/// would paint over (and square off) the window's transparent rounded corners,
/// so modals set their backdrop transparent and call this instead.
fn rounded_backdrop(ctx: &egui::Context, radius: f32) {
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::unique("modal-backdrop"),
    ))
    .rect_filled(
        ctx.content_rect(),
        radius,
        egui::Color32::from_black_alpha(170),
    );
}

/// Open a URL in the user's default browser (fire-and-forget).
fn open_url(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

/// Max width of the centered content container (header + body share it), so the
/// brand, tabs and content all line up — the web UI's `max-w` container.
const CONTENT_W: f32 = 860.0;

/// Width of the Settings right rail ("on this page" index) panel.
const SETTINGS_RAIL_W: f32 = 210.0;

/// The manually-verified sites shown in the "supported sites" dialog
/// (slug for the bundled logo, display name, homepage).
const SUPPORTED_SITES: &[(&str, &str, &str)] = &[
    ("youtube", "YouTube", "https://youtube.com"),
    ("dailymotion", "Dailymotion", "https://dailymotion.com"),
    ("tiktok", "TikTok", "https://tiktok.com"),
    ("facebook", "Facebook", "https://facebook.com"),
    ("instagram", "Instagram", "https://instagram.com"),
    ("threads", "Threads", "https://threads.com"),
    ("x", "X (Twitter)", "https://x.com"),
    ("reddit", "Reddit", "https://reddit.com"),
    ("bluesky", "Bluesky", "https://bsky.app"),
    ("pinterest", "Pinterest", "https://pinterest.com"),
    ("vk", "VK", "https://vk.com"),
    ("vimeo", "Vimeo", "https://vimeo.com"),
    ("twitch", "Twitch", "https://twitch.tv"),
    ("kick", "Kick", "https://kick.com"),
    ("medal", "Medal", "https://medal.tv"),
    ("youtubemusic", "YouTube Music", "https://music.youtube.com"),
    ("spotify", "Spotify", "https://spotify.com"),
    ("deezer", "Deezer", "https://deezer.com"),
    ("applemusic", "Apple Music", "https://music.apple.com"),
    ("tidal", "Tidal", "https://tidal.com"),
    ("amazonmusic", "Amazon Music", "https://music.amazon.com"),
    ("soundcloud", "SoundCloud", "https://soundcloud.com"),
    ("bandlab", "BandLab", "https://bandlab.com"),
    ("bandcamp", "Bandcamp", "https://bandcamp.com"),
];

/// A friendly source label for a queue item (the platform for a URL, else music).
fn queue_source(it: &QueueItem, lang: Lang) -> String {
    match &it.source {
        QSource::Music(_) => tl(lang, "kind.audio").to_string(),
        QSource::Url(u) => {
            let host = u
                .split("://")
                .nth(1)
                .unwrap_or(u)
                .split('/')
                .next()
                .unwrap_or("")
                .trim_start_matches("www.");
            let key = host.split('.').next().unwrap_or(host);
            match key {
                "youtube" | "youtu" => "YouTube".to_string(),
                "soundcloud" => "SoundCloud".to_string(),
                "music" => "YouTube Music".to_string(),
                "" => cap_first(&it.kind),
                other => cap_first(other),
            }
        }
    }
}

/// Capitalise the first letter ("spotify" -> "Spotify").
fn cap_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Format a millisecond duration as "m:ss".
fn fmt_ms(ms: i64) -> String {
    let total = ms / 1000;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Parse a "m:ss" / "h:mm:ss" / plain-seconds timecode into seconds.
fn parse_timecode(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut secs = 0.0;
    for part in s.split(':') {
        secs = secs * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    Some(secs)
}

/// Corner radius of the (borderless, transparent) window.
// Unused on Windows, where DWM rounds the corners instead of win_radius.
#[cfg_attr(target_os = "windows", allow(dead_code))]
const WINDOW_RADIUS: f32 = 11.0;

impl eframe::App for App {
    // Transparent framebuffer so the window corners we don't paint stay clear.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Poll a little even when idle, so deep links handed over by another launch
        // are picked up promptly (and progress bars stay smooth).
        ctx.request_repaint_after(std::time::Duration::from_millis(400));

        // Keep the native window-corner rounding in sync with the setting (on
        // Windows this drives DWM; a no-op elsewhere). Runs on the first frame
        // (None) and whenever the user toggles the setting.
        let want_round = self
            .settings
            .as_ref()
            .map(|s| s.rounded_corners)
            .unwrap_or(true);
        if self.win_round_applied != Some(want_round) {
            self.win_round_applied = Some(want_round);
            crate::win_chrome::set_rounding(want_round);
        }

        // Tray menu clicks.
        while let Ok(msg) = self.tray_rx.try_recv() {
            match msg {
                crate::tray::TrayMsg::Ready => self.tray_active = true,
                crate::tray::TrayMsg::Show => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.window_hidden = false;
                }
                crate::tray::TrayMsg::Quit => {
                    self.minter.shutdown();
                    std::process::exit(0);
                }
            }
        }
        // Close-to-tray when the setting is on — but only if a tray icon actually
        // exists, so the window can always be brought back. Without this guard a
        // platform/session with no tray (tray build failed) would hide the window
        // with no way to restore it short of killing the process.
        if ctx.input(|i| i.viewport().close_requested())
            && self.tray_active
            && self
                .settings
                .as_ref()
                .map(|s| s.minimize_to_tray)
                .unwrap_or(false)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            // Hidden in the tray → no Rich Presence (it shows only while open).
            self.window_hidden = true;
            self.discord.set(crate::discord::Presence::Hidden);
            self.discord_state = crate::discord::Presence::Hidden;
        }

        self.drain_events();
        self.update_discord();
        // A yoink:// link handed over by another launch: analyze it and raise.
        while let Ok(url) = self.deeplink_rx.try_recv() {
            self.url = url;
            self.tab = Tab::Inicio;
            self.analyze();
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.pump_queue();

        // Keyboard shortcuts (documented in Ajustes → Atajos). COMMAND is Ctrl on
        // Linux/Windows, ⌘ on macOS.
        let sc_focus = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::L);
        let sc_settings = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Comma);
        if ctx.input_mut(|i| i.consume_shortcut(&sc_focus)) {
            self.tab = Tab::Inicio;
            self.focus_url = true;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&sc_settings)) {
            self.tab = if self.tab == Tab::Ajustes {
                Tab::Inicio
            } else {
                Tab::Ajustes
            };
        }

        // Resolve the effective theme (System follows the OS) and re-apply on change.
        if self.theme_mode == ThemeMode::System {
            if cfg!(target_os = "windows") {
                // winit's system_theme is unreliable for our borderless window on
                // Windows (as on Wayland), so read the registry directly via
                // dark-light. It's a fast, non-blocking call, so poll it on the UI
                // thread, throttled to ~2s (enough to catch a live light/dark flip).
                if self.theme_probe.elapsed().as_secs_f32() > 2.0 {
                    self.theme_probe = std::time::Instant::now();
                    self.os_dark = match dark_light::detect() {
                        Ok(dark_light::Mode::Dark) => Some(true),
                        Ok(dark_light::Mode::Light) => Some(false),
                        _ => self.os_dark,
                    };
                }
            } else if let Some(t) = ctx.system_theme() {
                // winit's system_theme is cheap and on-thread; use it when available.
                self.os_dark = Some(t == egui::Theme::Dark);
            } else {
                // Otherwise probe the XDG portal — but OFF the UI thread (the DBus
                // call can block). Poll the last result, and re-probe every ~2s.
                while let Ok(v) = self.os_dark_rx.try_recv() {
                    self.os_dark = v;
                    self.os_probe_inflight = false;
                }
                if !self.os_probe_inflight && self.theme_probe.elapsed().as_secs_f32() > 2.0 {
                    self.os_probe_inflight = true;
                    self.theme_probe = std::time::Instant::now();
                    let tx = self.os_dark_tx.clone();
                    let ctx2 = ctx.clone();
                    std::thread::spawn(move || {
                        let v = match dark_light::detect() {
                            Ok(dark_light::Mode::Dark) => Some(true),
                            Ok(dark_light::Mode::Light) => Some(false),
                            _ => None,
                        };
                        let _ = tx.send(v);
                        ctx2.request_repaint();
                    });
                }
            }
        }
        let want_dark = match self.theme_mode {
            ThemeMode::System => self.os_dark.unwrap_or(self.dark),
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
        };
        if want_dark != self.dark {
            self.dark = want_dark;
            theme::apply(&ctx, want_dark);
        }

        // System language follows the OS locale live.
        if self.lang_mode.is_none() {
            let detected = crate::i18n::detect_lang();
            if detected != self.lang {
                self.lang = detected;
            }
        }

        // React to any change of the URL/search field (typing, paste, clearing) or
        // a flip of the search source. Tracked by value rather than
        // TextEdit::changed(), which didn't fire reliably for this field, so the
        // live search dropdown stayed empty.
        let source_changed = self.source != self.prev_source;
        if self.url != self.prev_url || source_changed {
            // A big jump in length is a paste (vs. typing one char) — paste a URL
            // and it's analyzed at once; type one and we wait for it to settle.
            let pasted = self.url.trim().len() > self.prev_url.trim().len() + 8;
            self.prev_url = self.url.clone();
            self.prev_source = self.source.clone();
            let q = self.url.trim();
            let is_u = is_url(q);
            let empty = q.is_empty();
            let is_new = q != self.last_analyze;
            if empty || is_u {
                self.search_results.clear();
                self.search_pending = None;
                self.searching = false;
                self.analyze_pending = None;
                // Auto-analyze a URL that landed in the field, once (paste → now,
                // typing → debounced below), so the user never has to press Enter
                // or the Analyze button for a pasted link.
                if is_u && is_new {
                    if pasted {
                        self.analyze();
                    } else {
                        self.analyze_pending = Some(std::time::Instant::now());
                    }
                }
            } else {
                self.search_pending = Some(std::time::Instant::now());
                self.searching = true; // show the spinner until results land
                                       // Typing a new query clears a leftover preview from a previous
                                       // analyze, so the search dropdown is visible again (it only shows
                                       // when there's no preview card).
                self.preview = Preview::None;
                self.status = Status::Idle;
            }
        }
        // Debounced search: fire once the typed query settles.
        if let Some(at) = self.search_pending {
            if at.elapsed().as_millis() > 200 {
                self.search_pending = None;
                let q = self.url.trim().to_string();
                if !q.is_empty() && !is_url(&q) {
                    self.backend.send(Cmd::Search {
                        query: q,
                        source: self.source.clone(),
                    });
                }
            }
        }
        // Debounced auto-analyze: fire once a typed URL settles (a paste was
        // already analyzed immediately above).
        if let Some(at) = self.analyze_pending {
            if at.elapsed().as_millis() > 450 {
                self.analyze_pending = None;
                let q = self.url.trim().to_string();
                if is_url(&q) && q != self.last_analyze {
                    self.analyze();
                }
            }
        }
        // Lazy-load the history the first time its tab is opened.
        if self.tab == Tab::Historial && !self.history_loaded {
            self.history_loaded = true;
            self.backend.send(Cmd::LoadHistory);
        }
        if self.tab == Tab::Logs && !self.logs_loaded {
            self.logs_loaded = true;
            self.backend.send(Cmd::LoadLogs);
        }
        let p = theme::palette(self.dark);
        let lang = self.lang;

        // The window is borderless and transparent: paint a single rounded
        // background behind everything, and keep every panel's fill transparent,
        // so the four corners outside this rounded rect stay clear — rounded
        // window corners that we control, consistent across platforms.
        let radius = self.win_radius(&ctx);
        ui.painter()
            .rect_filled(ctx.content_rect(), radius, p.canvas);

        // Our own title bar (native decoration is off): a flat AMOLED strip with
        // the window controls on the right. The empty area drags the window; a
        // double-click toggles maximize. No right margin, so the close button's
        // hover fill reaches the window edge.
        egui::Panel::top("titlebar")
            .show_separator_line(false)
            .exact_size(34.0)
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 0,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                let bar = ui.max_rect();
                let drag = ui.interact(
                    bar,
                    egui::Id::unique("titlebar_drag"),
                    egui::Sense::click_and_drag(),
                );
                if drag.double_clicked() {
                    let maxed = ui.input(|i| i.viewport().maximized).unwrap_or(false);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                } else if drag.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                // Just the window controls on the right — no icon or wordmark here
                // (the brand sits right below); the rest of the strip drags.
                ui.horizontal_centered(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if win_btn(ui, p, WinBtn::Close).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if win_btn(ui, p, WinBtn::Maximize).clicked() {
                            let maxed = ui.input(|i| i.viewport().maximized).unwrap_or(false);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                        }
                        if win_btn(ui, p, WinBtn::Minimize).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                    });
                });
            });

        egui::Panel::top("topbar")
            .show_separator_line(false)
            .frame(
                // Same AMOLED canvas as the body — a seamless header, no gray band
                // or dividing line (matches the flat web UI).
                egui::Frame::new()
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 12,
                        bottom: 10,
                    }),
            )
            .show(ui, |ui| {
                let avail = ui.available_width();
                let pad = ((avail - CONTENT_W.min(avail)) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        // Brand: the real Yoink logo (the gradient tile with the
                        // music-note + play mark, the same image the web UI and the
                        // title bar use) + the Gloock wordmark.
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Image::from_bytes(
                                    "bytes://brand-logo",
                                    include_bytes!("../assets/icon.png") as &[u8],
                                )
                                .fit_to_exact_size(egui::vec2(28.0, 28.0))
                                .corner_radius(8),
                            );
                            ui.add_space(9.0);
                            ui.label(
                                RichText::new("Yoink")
                                    .size(20.0)
                                    .family(crate::fonts::display())
                                    .color(p.fg),
                            );
                        });
                        ui.add_space(8.0);
                        // Pill tabs with icons (compact).
                        ui.horizontal(|ui| {
                            ui.spacing_mut().button_padding = egui::vec2(11.0, 7.0);
                            ui.spacing_mut().item_spacing.x = 5.0;
                            for (tab, key, ic) in [
                                (Tab::Inicio, "tab.inicio", "home"),
                                (Tab::Cola, "tab.cola", "queue"),
                                (Tab::Historial, "tab.historial", "history"),
                                (Tab::Ajustes, "tab.ajustes", "settings"),
                                (Tab::Logs, "tab.logs", "logs"),
                            ] {
                                let active = self.tab == tab;
                                let (fg, fill) = if active {
                                    (p.accent_fg, p.accent)
                                } else {
                                    (p.fg_dim, egui::Color32::TRANSPARENT)
                                };
                                // The Queue tab shows a live item count, like the web.
                                let text = if tab == Tab::Cola && !self.queue.is_empty() {
                                    format!("{} · {}", tl(lang, key), self.queue.len())
                                } else {
                                    tl(lang, key).to_string()
                                };
                                let btn = egui::Button::image_and_text(
                                    crate::icons::img(ic, 14.0, fg),
                                    RichText::new(text).size(13.0).color(fg),
                                )
                                .fill(fill)
                                .stroke(egui::Stroke::NONE)
                                .corner_radius(8);
                                if ui.add(btn).clicked() {
                                    self.tab = tab;
                                }
                            }
                        });
                    });
                });
            });

        // Update banner.
        let show_update = self.update_available.is_some()
            && !self.update_dismissed
            && self
                .settings
                .as_ref()
                .map(|s| s.check_updates)
                .unwrap_or(true);
        if show_update {
            let version = self.update_available.clone().unwrap_or_default();
            // A compact floating toast in the bottom-left corner, instead of the
            // old full-width bar that pushed the whole page down.
            egui::Area::new(egui::Id::unique("update-toast"))
                .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(16.0, -16.0))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(p.surface_hi)
                        .corner_radius(12)
                        .stroke(egui::Stroke::new(1.0, p.accent.gamma_multiply(0.5)))
                        .shadow(egui::epaint::Shadow {
                            offset: [0, 6],
                            blur: 24,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(120),
                        })
                        .inner_margin(egui::Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(300.0);
                            ui.vertical(|ui| {
                                // Row 1: icon + message, with a dismiss ✕ on the
                                // right (hidden mid-download).
                                ui.horizontal(|ui| {
                                    crate::icons::show(ui, "download", 15.0, p.accent);
                                    ui.add_space(6.0);
                                    if let Some(pct) = self.update_progress {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}%",
                                                tl(lang, "update.downloading"),
                                                (pct * 100.0) as u32
                                            ))
                                            .color(p.fg),
                                        );
                                    } else if self.update_error.is_some() {
                                        ui.label(
                                            RichText::new(tl(lang, "update.failed")).color(p.fg),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {version}",
                                                tl(lang, "update.available")
                                            ))
                                            .color(p.fg),
                                        );
                                    }
                                    if self.update_progress.is_none() {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::image(crate::icons::img(
                                                            "x", 13.0, p.fg_dim,
                                                        ))
                                                        .frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    self.update_dismissed = true;
                                                }
                                            },
                                        );
                                    }
                                });
                                // Row 2: the progress bar, or the action button.
                                if let Some(pct) = self.update_progress {
                                    ui.add_space(8.0);
                                    ui.add(
                                        egui::ProgressBar::new(pct)
                                            .desired_width(272.0)
                                            .desired_height(6.0)
                                            .corner_radius(3),
                                    );
                                } else {
                                    ui.add_space(10.0);
                                    // In-place update when we can replace the binary
                                    // (an AppImage or the Windows .exe) and the
                                    // release has a matching asset; otherwise fall
                                    // back to the releases page. A prior failure also
                                    // falls back.
                                    let can_self_update = self.update_error.is_none()
                                        && crate::api::self_update_target().is_some()
                                        && self.update_asset_url.is_some()
                                        && self.update_signature.is_some();
                                    let label = if can_self_update {
                                        tl(lang, "update.install")
                                    } else {
                                        tl(lang, "update.view")
                                    };
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(label).color(p.accent_fg),
                                                    )
                                                    .fill(p.accent)
                                                    .corner_radius(8),
                                                )
                                                .clicked()
                                            {
                                                if can_self_update {
                                                    self.update_progress = Some(0.0);
                                                    self.backend.send(Cmd::SelfUpdate {
                                                        url: self
                                                            .update_asset_url
                                                            .clone()
                                                            .unwrap_or_default(),
                                                        signature: self
                                                            .update_signature
                                                            .clone()
                                                            .unwrap_or_default(),
                                                    });
                                                } else {
                                                    open_url(
                                                        "https://github.com/ayozetr/yoink-app/releases/latest",
                                                    );
                                                }
                                            }
                                        },
                                    );
                                }
                            });
                        });
                });
        }

        // Settings "on this page" nav (sticky right column).
        if self.tab == Tab::Ajustes {
            egui::Panel::right("settings-nav")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(SETTINGS_RAIL_W)
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::TRANSPARENT)
                        .inner_margin(egui::Margin::symmetric(20, 24)),
                )
                .show(ui, |ui| {
                    // A compact "on this page" index with a hairline on its left
                    // that spans only the list (header + items), like the web rail.
                    let full_w = ui.available_width();
                    let origin = ui.cursor().min;
                    let line_x = origin.x;
                    let text_x = origin.x + 14.0;
                    let mut y = origin.y;

                    ui.painter().text(
                        egui::pos2(text_x, y),
                        egui::Align2::LEFT_TOP,
                        tl(lang, "set.onpage"),
                        egui::FontId::proportional(10.5),
                        p.fg_dim.gamma_multiply(0.75),
                    );
                    y += 22.0;

                    let item_h = 23.0;
                    for (key, label) in [
                        // Same sections, in the same order, as the web's rail.
                        ("sec.general", "set.general"),
                        ("sec.downloads", "set.downloads"),
                        ("sec.quality", "set.quality"),
                        ("sec.options", "set.options"),
                        ("sec.sponsorblock", "set.sponsorblock"),
                        ("sec.network", "set.network"),
                        ("sec.shortcuts", "set.shortcuts"),
                        ("sec.extension", "set.extension"),
                        ("sec.about", "set.about"),
                    ] {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(line_x, y),
                            egui::vec2(full_w, item_h),
                        );
                        let resp = ui.interact(rect, egui::Id::unique(key), egui::Sense::click());
                        let hov = resp.hovered();
                        let active = self.active_section == key;
                        let col = if active {
                            p.accent
                        } else if hov {
                            p.fg
                        } else {
                            p.fg_dim
                        };
                        if hov {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        ui.painter().text(
                            egui::pos2(text_x, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            tl(lang, label),
                            egui::FontId::proportional(13.0),
                            col,
                        );
                        if resp.clicked() {
                            self.settings_scroll_to = Some(key.to_string());
                        }
                        y += item_h;
                    }

                    // The hairline on the left, spanning header + items only.
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(line_x, origin.y),
                            egui::pos2(line_x + 1.0, y),
                        ),
                        0.0,
                        p.line,
                    );
                    ui.allocate_space(egui::vec2(full_w, y - origin.y));
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 10,
                        bottom: 20,
                    }),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        // A centered container (the same width the header uses), so
                        // the content lines up with the brand/tabs, like the web UI.
                        let avail = ui.available_width();
                        let (pad, w) = if self.tab == Tab::Ajustes {
                            // Settings has a right rail (a separate panel), which
                            // shrinks this area. Align the left edge with the brand
                            // anyway — the brand centers over the full width, rail
                            // included — then run the column up to the rail.
                            let full = avail + SETTINGS_RAIL_W;
                            let container = CONTENT_W.min(full - 8.0);
                            let pad = ((full - container) / 2.0).max(0.0);
                            (pad, (avail - pad - 16.0).max(200.0))
                        } else {
                            let w = CONTENT_W.min(avail - 8.0);
                            (((avail - w) / 2.0).max(0.0), w)
                        };
                        ui.horizontal_top(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_width(w);
                                match self.tab {
                                    Tab::Inicio => self.ui_inicio(ui, p),
                                    Tab::Historial => self.ui_historial(ui, p),
                                    Tab::Ajustes => self.ui_ajustes(ui, p),
                                    Tab::Cola => self.ui_cola(ui, p),
                                    Tab::Logs => self.ui_logs(ui, p),
                                }
                            });
                        });
                    });
            });

        // Supported-sites dialog — an egui Modal (it dims only the background and
        // closes on backdrop click / Escape), with a custom title-bar-less panel.
        if self.supported_open {
            rounded_backdrop(&ctx, self.win_radius(&ctx));
            // Cap the dialog to the window so a short window never clips it; the
            // grid scrolls inside if it doesn't fit.
            let grid_max_h = (ctx.content_rect().height() - 210.0).max(200.0);
            let resp = egui::Modal::new(egui::Id::unique("sites_modal"))
                .frame(modal_frame(p))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .show(&ctx, |ui| {
                    ui.set_width(560.0);
                    // Header: globe + title (left), close (right).
                    ui.horizontal(|ui| {
                        crate::icons::show(ui, "globe", 18.0, p.accent);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tl(lang, "sites.title"))
                                .size(19.0)
                                .family(crate::fonts::display())
                                .color(p.fg),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if close_button(ui, p).clicked() {
                                self.supported_open = false;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(tl(lang, "sites.intro")).color(p.fg_dim));
                    ui.add_space(16.0);
                    // A 4-column grid of clickable logo + name tiles, each
                    // lightening and gaining an accent border on hover. It scrolls
                    // inside the capped height so a short window never clips it.
                    let lighten = |c: egui::Color32, d: u8| {
                        egui::Color32::from_rgb(
                            c.r().saturating_add(d),
                            c.g().saturating_add(d),
                            c.b().saturating_add(d),
                        )
                    };
                    let cols = 4;
                    egui::ScrollArea::vertical()
                        .max_height(grid_max_h)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            for row in SUPPORTED_SITES.chunks(cols) {
                                ui.columns(cols, |c| {
                                    for (i, (slug, name, url)) in row.iter().enumerate() {
                                        let col = &mut c[i];
                                        let w = col.available_width();
                                        let (rect, resp) = col.allocate_exact_size(
                                            egui::vec2(w, 76.0),
                                            egui::Sense::click(),
                                        );
                                        let hov = resp.hovered();
                                        let fill = if hov {
                                            lighten(p.surface_hi, 16)
                                        } else {
                                            p.surface_hi
                                        };
                                        let border = if hov { p.accent } else { p.line };
                                        col.painter().rect_filled(rect, 12.0, fill);
                                        col.painter().rect_stroke(
                                            rect,
                                            12.0,
                                            egui::Stroke::new(1.0, border),
                                            egui::StrokeKind::Inside,
                                        );
                                        let mut cui = col.new_child(
                                            egui::UiBuilder::new().max_rect(rect).layout(
                                                egui::Layout::top_down(egui::Align::Center),
                                            ),
                                        );
                                        cui.add_space(16.0);
                                        crate::icons::show_site(&mut cui, slug, 22.0, p.fg);
                                        cui.add_space(9.0);
                                        cui.label(RichText::new(*name).small().color(p.fg));
                                        if hov {
                                            col.ctx()
                                                .set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if resp.clicked() {
                                            open_url(url);
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                            }
                        });
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(tl(lang, "sites.footer"))
                                .small()
                                .color(p.fg_dim),
                        );
                    });
                });
            if resp.should_close() {
                self.supported_open = false;
            }
        }

        // "What's new" popup after an update — same custom modal look as the
        // supported-sites dialog (dimmed backdrop + title-bar-less panel).
        if self.whatsnew_open {
            rounded_backdrop(&ctx, self.win_radius(&ctx));
            let resp = egui::Modal::new(egui::Id::unique("whatsnew_modal"))
                .frame(modal_frame(p))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .show(&ctx, |ui| {
                    ui.set_width(520.0);
                    ui.horizontal(|ui| {
                        crate::icons::show(ui, "sparkles", 18.0, p.accent);
                        ui.add_space(8.0);
                        // The version lives in the title (e.g. "Novedades · v4.4.0");
                        // the newest entry names it. With several versions the
                        // per-version heading below keeps them apart.
                        let title = match self.whatsnew.first() {
                            Some((ver, _)) => format!("{} · {}", tl(lang, "whatsnew.title"), ver),
                            None => tl(lang, "whatsnew.title").to_string(),
                        };
                        ui.label(
                            RichText::new(title)
                                .size(19.0)
                                .family(crate::fonts::display())
                                .color(p.fg),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if close_button(ui, p).clicked() {
                                self.whatsnew_open = false;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show(ui, |ui| {
                            // Only label each version when several are shown at once;
                            // a single version is already named in the modal title.
                            let multi = self.whatsnew.len() > 1;
                            for (ver, notes) in &self.whatsnew {
                                if multi {
                                    ui.label(
                                        RichText::new(ver)
                                            .size(17.0)
                                            .family(crate::fonts::display())
                                            .color(p.fg),
                                    );
                                    ui.add_space(6.0);
                                }
                                render_markdown(ui, p, notes);
                                ui.add_space(14.0);
                            }
                        });
                    ui.add_space(14.0);
                    let btn = egui::Button::new(
                        RichText::new(format!("  {}  ", tl(lang, "whatsnew.close")))
                            .color(p.accent_fg),
                    )
                    .fill(p.accent)
                    .corner_radius(9)
                    .min_size(egui::vec2(0.0, 36.0));
                    if ui.add(btn).clicked() {
                        self.whatsnew_open = false;
                    }
                });
            if resp.should_close() {
                self.whatsnew_open = false;
            }
        }

        // Terms of Use and Open-source licenses — scrollable text modals, same
        // look as the other dialogs, filled from the bundled Markdown.
        let radius = self.win_radius(&ctx);
        for (open, title_key, body) in [
            (&mut self.terms_open, "about.terms", DISCLAIMER_MD),
            (&mut self.licenses_open, "about.licenses", LICENSES_MD),
        ] {
            if !*open {
                continue;
            }
            rounded_backdrop(&ctx, radius);
            let mut close = false;
            let resp = egui::Modal::new(egui::Id::unique(title_key))
                .frame(modal_frame(p))
                .backdrop_color(egui::Color32::TRANSPARENT)
                .show(&ctx, |ui| {
                    ui.set_width(560.0);
                    ui.horizontal(|ui| {
                        crate::icons::show(ui, "logs", 18.0, p.accent);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tl(lang, title_key))
                                .size(19.0)
                                .family(crate::fonts::display())
                                .color(p.fg),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if close_button(ui, p).clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                        )
                        .show(ui, |ui| {
                            render_markdown(ui, p, body);
                        });
                });
            if close || resp.should_close() {
                *open = false;
            }
        }

        // The slide-in audio tag panel (on top of everything).
        self.ui_autotag_panel(&ctx, p);

        // Borderless window: our own edge/corner resize handles.
        resize_handles(&ctx);

        self.maybe_screenshot(&ctx);
    }
}

impl App {
    /// Open the auto-tag panel for a downloaded audio file (identify on open).
    fn open_autotag(&mut self, path: String, filename: String) {
        let embed = self.settings.as_ref().is_some_and(|s| s.fetch_lyrics);
        self.autotag = Some(Autotag {
            path: path.clone(),
            filename,
            stage: TagStage::Loading,
            candidates: Vec::new(),
            selected: -1,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            year: String::new(),
            genre: String::new(),
            track_number: None,
            // Show the file's currently-embedded cover (if any) while identifying;
            // a catalogue match replaces it. 404s silently when there's none.
            cover_url: Some(crate::api::media_cover_url(&path)),
            embed_lyrics: embed,
            anim: 0.0,
            manual_open: false,
            manual_artist: String::new(),
            manual_title: String::new(),
        });
        self.backend.send(Cmd::AutotagIdentify { path });
    }

    /// The slide-in audio tag panel (review the catalogue match, edit fields,
    /// apply tags + cover + lyrics), docked on the right with an open animation.
    fn ui_autotag_panel(&mut self, ctx: &egui::Context, p: theme::Palette) {
        if self.autotag.is_none() {
            return;
        }
        let lang = self.lang;
        let (mut dismiss, mut apply, mut do_search) = (false, false, false);
        let mut pick: Option<usize> = None;
        {
            let radius = self.win_radius(ctx) as u8;
            let tag = self.autotag.as_mut().unwrap();
            let dt = ctx.input(|i| i.stable_dt).min(0.05);
            tag.anim = (tag.anim + dt * 6.0).min(1.0);
            if tag.anim < 1.0 {
                ctx.request_repaint();
            }
            let w = 340.0;
            let screen = ctx.content_rect();
            let x = screen.right() - w * tag.anim;
            let area = egui::Area::new(egui::Id::unique("autotag-panel"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(x, screen.top()))
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(p.surface_hi)
                        // Round the panel's right corners to match the window, so the
                        // full-height panel doesn't square off the window's rounded
                        // right edge.
                        .corner_radius(egui::CornerRadius {
                            nw: 0,
                            ne: radius,
                            sw: 0,
                            se: radius,
                        })
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(w - 32.0);
                            ui.set_min_height(screen.height() - 2.0);
                            ui.horizontal(|ui| {
                                crate::icons::show(ui, "tag", 16.0, p.accent);
                                ui.add_space(6.0);
                                ui.label(RichText::new(tl(lang, "tag.title")).strong().color(p.fg));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_btn(ui, p, "x") {
                                            dismiss = true;
                                        }
                                    },
                                );
                            });
                            ui.add_space(2.0);
                            ui.label(RichText::new(&tag.filename).small().color(p.fg_dim));
                            ui.add_space(14.0);
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .max_height(screen.height() - 110.0)
                                .show(ui, |ui| {
                                    match tag.stage {
                                        TagStage::Loading | TagStage::Applying => {
                                            ui.add_space(24.0);
                                            ui.vertical_centered(|ui| {
                                                ui.add(
                                                    egui::Spinner::new().size(22.0).color(p.accent),
                                                );
                                                ui.add_space(8.0);
                                                let k = if tag.stage == TagStage::Loading {
                                                    "tag.searching"
                                                } else {
                                                    "tag.applying"
                                                };
                                                ui.label(
                                                    RichText::new(tl(lang, k)).color(p.fg_dim),
                                                );
                                            });
                                        }
                                        TagStage::Review => {
                                            let usable = w - 32.0;
                                            let field =
                                                |ui: &mut egui::Ui, lab: &str, v: &mut String| {
                                                    ui.label(
                                                        RichText::new(lab).small().color(p.fg_dim),
                                                    );
                                                    ui.add_space(2.0);
                                                    ui.add(
                                                        egui::TextEdit::singleline(v)
                                                            .desired_width(f32::INFINITY),
                                                    );
                                                    ui.add_space(8.0);
                                                };
                                            // Cover (left) + Title / Artist (right), the two
                                            // fields kept compact so they sit within the
                                            // cover's height (not spilling below it).
                                            let cover =
                                                tag.cover_url.clone().filter(|s| !s.is_empty());
                                            let cover_sz = 112.0;
                                            ui.horizontal(|ui| {
                                                if let Some(c) = &cover {
                                                    ui.add(
                                                        egui::Image::from_uri(
                                                            crate::api::thumb_url(c.clone()),
                                                        )
                                                        .fit_to_exact_size(egui::vec2(
                                                            cover_sz, cover_sz,
                                                        ))
                                                        .corner_radius(10),
                                                    );
                                                } else {
                                                    let (r, _) = ui.allocate_exact_size(
                                                        egui::vec2(cover_sz, cover_sz),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().rect_filled(r, 10.0, p.surface_hi);
                                                }
                                                ui.add_space(12.0);
                                                ui.vertical(|ui| {
                                                    ui.set_width(usable - cover_sz - 14.0);
                                                    let cf =
                                                |ui: &mut egui::Ui, lab: &str, v: &mut String| {
                                                    ui.label(
                                                        RichText::new(lab).small().color(p.fg_dim),
                                                    );
                                                    ui.add(
                                                        egui::TextEdit::singleline(v)
                                                            .desired_width(f32::INFINITY),
                                                    );
                                                    ui.add_space(4.0);
                                                };
                                                    cf(ui, tl(lang, "tag.f_title"), &mut tag.title);
                                                    cf(
                                                        ui,
                                                        tl(lang, "tag.f_artist"),
                                                        &mut tag.artist,
                                                    );
                                                });
                                            });
                                            ui.add_space(4.0);
                                            // Album + Year.
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_width(usable * 0.58);
                                                    field(
                                                        ui,
                                                        tl(lang, "tag.f_album"),
                                                        &mut tag.album,
                                                    );
                                                });
                                                ui.vertical(|ui| {
                                                    field(
                                                        ui,
                                                        tl(lang, "tag.f_year"),
                                                        &mut tag.year,
                                                    );
                                                });
                                            });
                                            // Genre.
                                            field(ui, tl(lang, "tag.f_genre"), &mut tag.genre);
                                            // Versions — pick a catalogue match (cover + album / year · #).
                                            if tag.candidates.len() > 1 {
                                                ui.add_space(2.0);
                                                ui.label(
                                                    RichText::new(tl(lang, "tag.version"))
                                                        .small()
                                                        .color(p.fg_dim),
                                                );
                                                ui.add_space(4.0);
                                                for (i, c) in tag.candidates.iter().enumerate() {
                                                    let bg = if i as i32 == tag.selected {
                                                        p.accent.gamma_multiply(0.18)
                                                    } else {
                                                        p.surface
                                                    };
                                                    let resp = egui::Frame::new()
                                                        .fill(bg)
                                                        .corner_radius(7)
                                                        .inner_margin(egui::Margin::symmetric(8, 6))
                                                        .show(ui, |ui| {
                                                            ui.set_width(usable - 16.0);
                                                            ui.horizontal(|ui| {
                                                                if let Some(cu) = c
                                                                    .cover_url
                                                                    .as_deref()
                                                                    .filter(|s| !s.is_empty())
                                                                {
                                                                    ui.add(
                                                                        egui::Image::from_uri(
                                                                            crate::api::thumb_url(
                                                                                cu,
                                                                            ),
                                                                        )
                                                                        .fit_to_exact_size(
                                                                            egui::vec2(32.0, 32.0),
                                                                        )
                                                                        .corner_radius(5),
                                                                    );
                                                                } else {
                                                                    let (r, _) = ui
                                                                        .allocate_exact_size(
                                                                            egui::vec2(32.0, 32.0),
                                                                            egui::Sense::hover(),
                                                                        );
                                                                    ui.painter().rect_filled(
                                                                        r,
                                                                        5.0,
                                                                        p.surface_hi,
                                                                    );
                                                                }
                                                                ui.add_space(8.0);
                                                                ui.vertical(|ui| {
                                                                    let top = c
                                                                        .album
                                                                        .clone()
                                                                        .filter(|s| !s.is_empty())
                                                                        .unwrap_or_else(|| {
                                                                            c.title.clone()
                                                                        });
                                                                    ui.label(
                                                                        RichText::new(top)
                                                                            .small()
                                                                            .color(p.fg),
                                                                    );
                                                                    let mut sub = c
                                                                        .year
                                                                        .clone()
                                                                        .unwrap_or_default();
                                                                    if let Some(tn) = c.track_number
                                                                    {
                                                                        sub = if sub.is_empty() {
                                                                            format!("#{tn}")
                                                                        } else {
                                                                            format!("{sub} · #{tn}")
                                                                        };
                                                                    }
                                                                    if !sub.is_empty() {
                                                                        ui.label(
                                                                            RichText::new(sub)
                                                                                .small()
                                                                                .color(p.fg_dim),
                                                                        );
                                                                    }
                                                                });
                                                            });
                                                        })
                                                        .response;
                                                    if resp.interact(egui::Sense::click()).clicked()
                                                    {
                                                        pick = Some(i);
                                                    }
                                                    ui.add_space(4.0);
                                                }
                                            }
                                            // "Not right? Search manually" → artist + title + search.
                                            ui.add_space(2.0);
                                            if ui
                                                .add(
                                                    egui::Button::image_and_text(
                                                        crate::icons::img("search", 12.0, p.accent),
                                                        RichText::new(tl(lang, "tag.manual"))
                                                            .small()
                                                            .color(p.accent),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            {
                                                tag.manual_open = !tag.manual_open;
                                                if tag.manual_open
                                                    && tag.manual_artist.is_empty()
                                                    && tag.manual_title.is_empty()
                                                {
                                                    tag.manual_artist = tag.artist.clone();
                                                    tag.manual_title = tag.title.clone();
                                                }
                                            }
                                            if tag.manual_open {
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    let iw = (usable - 44.0) / 2.0;
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut tag.manual_artist,
                                                        )
                                                        .hint_text(tl(lang, "tag.f_artist"))
                                                        .desired_width(iw),
                                                    );
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut tag.manual_title,
                                                        )
                                                        .hint_text(tl(lang, "tag.f_title"))
                                                        .desired_width(iw),
                                                    );
                                                    if ui
                                                        .add(
                                                            egui::Button::image(crate::icons::img(
                                                                "search", 15.0, p.fg,
                                                            ))
                                                            .min_size(egui::vec2(30.0, 28.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        do_search = true;
                                                    }
                                                });
                                            }
                                            ui.add_space(10.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(tl(lang, "set.lyrics"))
                                                        .small()
                                                        .color(p.fg_dim),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        toggle(ui, &mut tag.embed_lyrics, p);
                                                    },
                                                );
                                            });
                                            ui.add_space(14.0);
                                            // Discard (left) + Apply tags (right).
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(tl(lang, "tag.discard"))
                                                                .color(p.fg_dim),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    dismiss = true;
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::image_and_text(
                                                                    crate::icons::img(
                                                                        "check",
                                                                        15.0,
                                                                        p.accent_fg,
                                                                    ),
                                                                    RichText::new(tl(
                                                                        lang,
                                                                        "tag.apply",
                                                                    ))
                                                                    .color(p.accent_fg),
                                                                )
                                                                .fill(p.accent)
                                                                .corner_radius(9)
                                                                .min_size(egui::vec2(150.0, 34.0)),
                                                            )
                                                            .clicked()
                                                        {
                                                            apply = true;
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    }
                                });
                        });
                });
            // Clicking anywhere outside the panel closes it — but only once it
            // has fully slid in, so the click that opened it doesn't dismiss it on
            // the same frame.
            if tag.anim >= 1.0 && area.response.clicked_elsewhere() {
                dismiss = true;
            }
        }
        if dismiss {
            self.autotag = None;
            return;
        }
        if let Some(i) = pick {
            if let Some(t) = self.autotag.as_mut() {
                tag_fill(t, i);
            }
        }
        if do_search {
            if let Some(t) = self.autotag.as_ref() {
                // Use the manual artist/title when given, else the current fields.
                let (artist, title) = if t.manual_artist.is_empty() && t.manual_title.is_empty() {
                    (t.artist.clone(), t.title.clone())
                } else {
                    (t.manual_artist.clone(), t.manual_title.clone())
                };
                self.backend.send(Cmd::AutotagSearch { artist, title });
            }
        }
        if apply {
            if let Some(t) = self.autotag.as_mut() {
                t.stage = TagStage::Applying;
                let args = crate::api::ApplyArgs {
                    path: t.path.clone(),
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    year: t.year.clone(),
                    genre: t.genre.clone(),
                    track_number: t.track_number,
                    cover_url: t.cover_url.clone(),
                    embed_lyrics: t.embed_lyrics,
                };
                self.backend.send(Cmd::AutotagApply(Box::new(args)));
            }
        }
    }

    /// The window corner radius right now: squared off when maximized (so it
    /// fills the screen edge-to-edge) or when the user turned rounded corners off,
    /// otherwise the rounded default.
    fn win_radius(&self, ctx: &egui::Context) -> f32 {
        // On Windows the window is opaque and DWM rounds its corners natively
        // (see win_chrome), so the app must paint a square background — any
        // self-rounding here would show the opaque surface in the corner gap.
        #[cfg(target_os = "windows")]
        {
            let _ = ctx;
            0.0
        }
        #[cfg(not(target_os = "windows"))]
        {
            let maxed = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
            let rounded = self
                .settings
                .as_ref()
                .map(|s| s.rounded_corners)
                .unwrap_or(true);
            if maxed || !rounded {
                0.0
            } else {
                WINDOW_RADIUS
            }
        }
    }

    /// YOINK_SHOT mode: after a few frames (so fonts/SVGs/thumbnails have loaded),
    /// capture the framebuffer to a PNG and exit — a way to see the UI headlessly.
    fn maybe_screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, started)) = self.shot.as_ref() else {
            return;
        };
        ctx.request_repaint();
        let delay = std::env::var("YOINK_SHOT_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(700);
        if started.elapsed().as_millis() as u64 >= delay {
            let path = path.clone();
            self.shot = None; // fire once
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |img: std::sync::Arc<egui::ColorImage>| {
                    let [w, h] = img.size;
                    let mut buf = Vec::with_capacity(w * h * 4);
                    for px in &img.pixels {
                        buf.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
                    }
                    if let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, buf) {
                        let _ = rgba.save(&path);
                    }
                    std::process::exit(0);
                }),
            ));
        }
    }

    fn ui_inicio(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let lang = self.lang;
        ui.add_space(6.0);

        // URL bar: a rounded pill field + a soft-violet Analyze button to the right.
        let analyzing = matches!(self.status, Status::Analyzing);
        ui.horizontal(|ui| {
            let total = ui.available_width();
            let pill = egui::Frame::new()
                .fill(p.surface_hi)
                .stroke(egui::Stroke::new(1.0, p.line))
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(total - 128.0);
                    ui.horizontal(|ui| {
                        // Fix the row height up front so every item (glyph, combo,
                        // divider, field) centers on the SAME height. Without this,
                        // egui centers the first item (the glyph) on the row height
                        // known so far, before the taller combo grows the row — so
                        // the glyph ends up sitting too high.
                        ui.set_min_height(26.0);
                        // A small, subtle brand glyph for the selected source,
                        // integrated with the picker, then a faint divider — like
                        // the web (not a big saturated logo).
                        let slug = if self.source == "soundcloud" {
                            "soundcloud"
                        } else {
                            "youtube"
                        };
                        // Paint the glyph with a small downward nudge so its center
                        // matches the combo label's optical center (text ink sits
                        // below the geometric row center, so a centered glyph looks
                        // high).
                        let (grect, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 26.0), egui::Sense::hover());
                        crate::icons::site_img(slug, 14.0, p.fg_dim).paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                grect.center() + egui::vec2(0.0, 3.5),
                                egui::vec2(14.0, 14.0),
                            ),
                        );
                        ui.add_space(4.0);
                        // egui strokes this combo's border with a 1px line. At a
                        // fractional pixels_per_point (a 1.15 desktop scale × our 1.2
                        // zoom ≈ 1.38) that stroke straddles the physical pixel grid and
                        // the bottom edge renders blurry/thin — it looks "cut". So mute
                        // egui's own border and paint our own, snapped to whole physical
                        // pixels and drawn inside the rect, so all four edges are crisp.
                        // Borderless source picker: the glyph (left) + label + chevron
                        // read as one flat unit — no inner box, like the web.
                        ui.scope(|ui| {
                            let w = &mut ui.visuals_mut().widgets;
                            w.inactive.bg_stroke = egui::Stroke::NONE;
                            w.hovered.bg_stroke = egui::Stroke::NONE;
                            w.active.bg_stroke = egui::Stroke::NONE;
                            w.open.bg_stroke = egui::Stroke::NONE;
                            w.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                            w.hovered.weak_bg_fill = p.surface_hi;
                            w.active.weak_bg_fill = p.surface_hi;
                            w.open.weak_bg_fill = p.surface_hi;
                            // Tight internal padding so the label sits right after the
                            // glyph (the default 12px left padding left the glyph
                            // visually stranded far from the text).
                            ui.spacing_mut().button_padding = egui::vec2(3.0, 6.0);
                            let r = egui::ComboBox::from_id_salt("source")
                                .popup_style(hide_combo_scrollbar.into())
                                .selected_text(if self.source == "soundcloud" {
                                    "SoundCloud"
                                } else {
                                    "YouTube"
                                })
                                .show_ui(ui, |ui| {
                                    style_combo_items(ui);
                                    ui.selectable_value(
                                        &mut self.source,
                                        "youtube".into(),
                                        "YouTube",
                                    );
                                    ui.selectable_value(
                                        &mut self.source,
                                        "soundcloud".into(),
                                        "SoundCloud",
                                    );
                                })
                                .response;
                            if r.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                        });
                        ui.add_space(8.0);
                        // Faint vertical divider between the source picker and input.
                        let (dr, _) =
                            ui.allocate_exact_size(egui::vec2(1.0, 22.0), egui::Sense::hover());
                        ui.painter().rect_filled(dr, 0.0, p.line);
                        ui.add_space(8.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.url)
                                .id(egui::Id::unique("url_field"))
                                .hint_text(tl(lang, "inicio.url_hint"))
                                .frame(egui::Frame::NONE)
                                .desired_width(ui.available_width() - 26.0),
                        );
                        if self.focus_url {
                            self.focus_url = false;
                            resp.request_focus();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.analyze();
                        }
                        if ui
                            .add(
                                egui::Button::image(crate::icons::img("paste", 15.0, p.fg_dim))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            // Paste from the clipboard and analyze straight away.
                            if let Ok(text) =
                                arboard::Clipboard::new().and_then(|mut c| c.get_text())
                            {
                                let text = text.trim().to_string();
                                if !text.is_empty() {
                                    self.url = text;
                                    self.analyze();
                                }
                            }
                        }
                    });
                });
            ui.add_space(8.0);
            // Match the Analyze button's height to the input pill beside it.
            let btn = egui::Button::image_and_text(
                crate::icons::img("search", 15.0, p.accent),
                RichText::new(tl(lang, "inicio.analyze")).color(p.accent),
            )
            .fill(p.accent.gamma_multiply(0.18))
            .corner_radius(10)
            .min_size(egui::vec2(104.0, pill.response.rect.height()));
            if ui.add_enabled(!analyzing, btn).clicked() {
                self.analyze();
            }
        });
        // "Supported sites" hint, right-aligned under the bar (fixed height so it
        // doesn't grab the column's remaining vertical space).
        ui.add_space(3.0);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 16.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.add_space(112.0);
                // Clickable hint that lights up on hover (dim → full foreground).
                let txt = tl(lang, "inicio.supported").to_string();
                let font = egui::TextStyle::Small.resolve(ui.style());
                let galley = ui
                    .painter()
                    .layout_no_wrap(txt.clone(), font.clone(), p.fg_dim);
                let (rect, resp) = ui.allocate_exact_size(galley.size(), egui::Sense::click());
                let col = if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    p.fg
                } else {
                    p.fg_dim
                };
                ui.painter()
                    .text(rect.min, egui::Align2::LEFT_TOP, &txt, font, col);
                if resp.clicked() {
                    self.supported_open = true;
                }
            },
        );

        // Search results dropdown (when typing a query, not a URL). Shows a spinner
        // while a search is debouncing / in flight, then the results.
        if (self.searching || !self.search_results.is_empty())
            && matches!(self.preview, Preview::None)
        {
            ui.add_space(8.0);
            let mut picked: Option<String> = None;
            egui::Frame::new()
                .fill(p.surface)
                .corner_radius(10)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    if self.searching {
                        ui.horizontal(|ui| {
                            ui.add_space(2.0);
                            ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                            ui.add_space(6.0);
                            let src = if self.source == "soundcloud" {
                                "SoundCloud"
                            } else {
                                "YouTube"
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} {src}…",
                                    tl(lang, "inicio.searching_in")
                                ))
                                .color(p.fg_dim),
                            );
                        });
                        if !self.search_results.is_empty() {
                            ui.add_space(2.0);
                        }
                    }
                    for r in self.search_results.iter().take(8) {
                        let mut sub = r.uploader.clone().unwrap_or_default();
                        if let Some(d) = r.duration_string.as_deref().filter(|d| !d.is_empty()) {
                            if !sub.is_empty() {
                                sub.push_str("  ·  ");
                            }
                            sub.push_str(d);
                        }
                        let full = ui.available_width();
                        let resp =
                            ui.allocate_response(egui::vec2(full, 56.0), egui::Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(resp.rect, 6.0, p.surface_hi);
                        }
                        let mut inner = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(resp.rect.shrink2(egui::vec2(22.0, 6.0)))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        if let Some(t) = r.thumbnail_url.as_deref().filter(|s| !s.is_empty()) {
                            inner.add(
                                egui::Image::from_uri(crate::api::thumb_url(t))
                                    .fit_to_exact_size(egui::vec2(54.0, 31.0))
                                    .corner_radius(4),
                            );
                            inner.add_space(10.0);
                        }
                        inner.vertical(|ui| {
                            ui.label(RichText::new(&r.title).color(p.fg));
                            if !sub.is_empty() {
                                ui.label(RichText::new(&sub).small().color(p.fg_dim));
                            }
                        });
                        if resp.clicked() {
                            picked = Some(r.url.clone());
                        }
                    }
                });
            if let Some(u) = picked {
                self.pick(u);
            }
        }

        // Status line.
        match &self.status {
            Status::Analyzing => {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tl(lang, "inicio.analyzing")).color(p.fg_dim));
                });
            }
            Status::Error(e) => {
                ui.add_space(10.0);
                ui.label(RichText::new(format!("⚠ {e}")).color(p.err));
            }
            _ => {}
        }

        // Empty state: a centered icon + prompt when nothing is loaded.
        if matches!(self.preview, Preview::None)
            && !matches!(self.status, Status::Analyzing | Status::Error(_))
        {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                crate::icons::show(ui, "cloud", 44.0, p.fg_dim);
                ui.add_space(12.0);
                ui.label(
                    RichText::new(tl(lang, "inicio.empty_title"))
                        .strong()
                        .color(p.fg),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(tl(lang, "inicio.empty_sub"))
                        .small()
                        .color(p.fg_dim),
                );
            });
        }

        // Preview + download controls.
        match &self.preview {
            Preview::Video(v) => {
                let v = v.clone();
                ui.add_space(20.0);
                ui.label(
                    RichText::new(tl(lang, "inicio.preview"))
                        .small()
                        .color(p.fg_dim),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some(thumb) = v.thumbnail_url.as_deref().filter(|s| !s.is_empty()) {
                        ui.add(
                            egui::Image::from_uri(crate::api::thumb_url(thumb))
                                .fit_to_exact_size(egui::vec2(116.0, 65.0))
                                .corner_radius(6),
                        );
                        ui.add_space(14.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(&v.title)
                                .size(19.0)
                                .family(crate::fonts::display())
                                .color(p.fg),
                        );
                        ui.add_space(4.0);
                        let mut meta = Vec::new();
                        if let Some(u) = &v.uploader {
                            meta.push(u.clone());
                        }
                        // The best available resolution, like the web ("2160p available"),
                        // falling back to the duration when formats carry no height.
                        if let Some(h) = v.best_height() {
                            meta.push(format!("{h}p {}", tl(lang, "inicio.available")));
                        } else if let Some(d) = &v.duration_string {
                            meta.push(d.clone());
                        }
                        if v.is_vr {
                            meta.push("VR".into());
                        }
                        ui.label(RichText::new(meta.join("  ·  ")).small().color(p.fg_dim));
                    });
                });
                ui.add_space(16.0);
                let (ha, bh, bs) = (
                    v.has_audio,
                    v.best_height(),
                    v.estimated_size(&self.kind, &self.quality),
                );
                let (hs, hc) = (!v.subtitle_langs.is_empty(), v.has_chapters);
                let sl = v.source_lossless;
                let vr = v.is_vr;
                self.ui_download_controls(ui, p, ha, bh, bs, hs, hc, sl, vr);
                self.ui_progress(ui, p);
            }
            Preview::Playlist { title, count } => {
                let (title, count) = (title.clone(), *count);
                ui.add_space(14.0);
                card(ui, p, |ui| {
                    ui.label(RichText::new(&title).size(17.0).strong().color(p.fg));
                    ui.label(
                        RichText::new(format!(
                            "{} · {count} {}",
                            tl(lang, "inicio.playlist"),
                            tl(lang, "inicio.playlist_items")
                        ))
                        .color(p.fg_dim),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tl(lang, "inicio.playlist_soon"))
                            .small()
                            .color(p.fg_dim),
                    );
                });
            }
            Preview::Music(info) => {
                let info = info.clone();
                let single = info.tracks.len() == 1;
                ui.add_space(14.0);
                let mut import = false;
                // "IMPORT" eyebrow, like the web.
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "music", 12.0, p.accent);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(tl(lang, "music.label"))
                            .small()
                            .color(p.accent),
                    );
                });
                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    // A larger, square cover (track cover for a single, else the set's).
                    let cover = if single {
                        info.tracks[0].cover_url.as_deref()
                    } else {
                        info.cover_url.as_deref()
                    }
                    .filter(|s| !s.is_empty())
                    .or(info.cover_url.as_deref());
                    if let Some(c) = cover.filter(|s| !s.is_empty()) {
                        ui.add(
                            egui::Image::from_uri(crate::api::thumb_url(c))
                                .fit_to_exact_size(egui::vec2(132.0, 132.0))
                                .corner_radius(8),
                        );
                        ui.add_space(14.0);
                    }
                    ui.vertical(|ui| {
                        let title = if single {
                            &info.tracks[0].title
                        } else {
                            &info.name
                        };
                        ui.label(
                            RichText::new(title)
                                .size(21.0)
                                .family(crate::fonts::display())
                                .color(p.fg),
                        );
                        if single {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(&info.tracks[0].artists)
                                    .size(14.0)
                                    .color(p.fg),
                            );
                        }
                        ui.add_space(4.0);
                        let mut meta = vec![cap_first(&info.source)];
                        if single {
                            let t = &info.tracks[0];
                            if let Some(y) = t.year.as_deref().filter(|y| !y.is_empty()) {
                                meta.push(y.to_string());
                            }
                            if let Some(ms) = t.duration_ms {
                                meta.push(fmt_ms(ms));
                            }
                        } else {
                            if let Some(sub) = info.subtitle.as_deref().filter(|s| !s.is_empty()) {
                                meta.push(sub.to_string());
                            }
                            meta.push(format!("{} {}", info.tracks.len(), tl(lang, "music.songs")));
                        }
                        ui.label(RichText::new(meta.join("  ·  ")).small().color(p.fg_dim));
                    });
                });
                // Playlist/album: a filter box + a selectable track list, so the
                // import can be narrowed to the picked tracks (like the legacy).
                if !single {
                    ui.add_space(10.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.music_filter)
                            .hint_text(tl(lang, "music.filter"))
                            .desired_width(f32::INFINITY),
                    );
                    let q = self.music_filter.trim().to_lowercase();
                    let shown: Vec<usize> = info
                        .tracks
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            q.is_empty()
                                || t.title.to_lowercase().contains(&q)
                                || t.artists.to_lowercase().contains(&q)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let all = !shown.is_empty()
                            && shown.iter().all(|i| self.music_selected.contains(i));
                        if ui.selectable_label(all, tl(lang, "music.all")).clicked() {
                            for i in &shown {
                                if all {
                                    self.music_selected.remove(i);
                                } else {
                                    self.music_selected.insert(*i);
                                }
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} / {}",
                                    self.music_selected.len(),
                                    info.tracks.len()
                                ))
                                .small()
                                .color(p.fg_dim),
                            );
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for i in &shown {
                                let t = &info.tracks[*i];
                                let sel = self.music_selected.contains(i);
                                if ui
                                    .selectable_label(sel, format!("{} — {}", t.artists, t.title))
                                    .clicked()
                                {
                                    if sel {
                                        self.music_selected.remove(i);
                                    } else {
                                        self.music_selected.insert(*i);
                                    }
                                }
                            }
                        });
                }
                // Info note (why the audio is matched, not pulled from the source).
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "help", 13.0, p.fg_dim);
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(tl(lang, "music.hint"))
                            .small()
                            .color(p.fg_dim),
                    );
                });
                ui.add_space(12.0);
                // Wide import button.
                let label = if single {
                    tl(lang, "music.download").to_string()
                } else {
                    format!(
                        "{} ({})",
                        tl(lang, "music.import_sel"),
                        self.music_selected.len()
                    )
                };
                let btn = egui::Button::image_and_text(
                    crate::icons::img("download", 15.0, p.accent_fg),
                    RichText::new(label).color(p.accent_fg),
                )
                .fill(p.accent)
                .corner_radius(10)
                .min_size(egui::vec2(ui.available_width(), 44.0));
                let can_import = single || !self.music_selected.is_empty();
                if ui.add_enabled(can_import, btn).clicked() {
                    import = true;
                }
                if import {
                    self.enqueue_music(&info);
                    self.tab = Tab::Cola;
                    self.preview = Preview::None;
                }
            }
            Preview::None => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ui_download_controls(
        &mut self,
        ui: &mut egui::Ui,
        p: theme::Palette,
        has_audio: bool,
        best_h: Option<u32>,
        best_size: Option<i64>,
        has_subs: bool,
        has_chapters: bool,
        source_lossless: bool,
        is_vr: bool,
    ) {
        let lang = self.lang;
        ui.horizontal(|ui| {
            // Video / Audio segmented pills. Audio stays selectable even when no
            // audio stream was detected (often a bot-walled metadata extraction) —
            // the real download re-extracts and usually recovers it; a warning
            // shows below. Mirrors the legacy, which never blocked the choice.
            for (k, key, enabled) in [("video", "kind.video", true), ("audio", "kind.audio", true)]
            {
                let active = self.kind == k;
                let (fg, fill) = if active {
                    (p.accent_fg, p.accent)
                } else {
                    (p.fg_dim, p.surface_hi)
                };
                ui.add_enabled_ui(enabled, |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new(tl(lang, key)).color(fg))
                                .fill(fill)
                                .corner_radius(8)
                                .min_size(egui::vec2(72.0, 34.0)),
                        )
                        .clicked()
                    {
                        self.kind = k.to_string();
                    }
                });
            }
            ui.add_space(10.0);
            // Wide Download button, with the chosen format summarised — the way
            // the web does it: "2160p · MP4 · ≈ 1.3 GB" when "best" resolves to a
            // concrete height, plus a rough size estimate.
            let summary = if self.kind == "video" {
                let q = match best_h {
                    Some(h) if self.quality == "best" => format!("{h}p"),
                    _ => opt_label(lang, &self.quality),
                };
                let mut s = format!("{q} · {}", opt_label(lang, &self.container));
                if let Some(sz) = best_size {
                    s.push_str(&format!(" · ≈ {}", human_bytes(sz)));
                }
                s
            } else {
                let mut s = opt_label(lang, &self.audio_format);
                if let Some(sz) = best_size {
                    s.push_str(&format!(" · ≈ {}", human_bytes(sz)));
                }
                s
            };
            let busy = self.active.is_some();
            let label = format!("{}   ·  {summary}", tl(lang, "action.download"));
            let btn = egui::Button::image_and_text(
                crate::icons::img("download", 16.0, p.accent_fg),
                RichText::new(label).color(p.accent_fg),
            )
            .fill(p.accent)
            .corner_radius(10)
            .min_size(egui::vec2(ui.available_width(), 38.0));
            if ui.add_enabled(!busy, btn).clicked() {
                self.start_download();
            }
        });

        // No audio stream was detected — usually a bot-walled metadata
        // extraction. Warn (amber) but let the user try anyway; the download
        // re-extracts and usually recovers it. Mirrors the legacy's warning.
        if self.kind == "audio" && !has_audio {
            let amber = egui::Color32::from_rgb(222, 170, 90);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "help", 13.0, amber);
                ui.add_space(5.0);
                ui.label(
                    RichText::new(tl(lang, "inicio.no_audio_warn"))
                        .small()
                        .color(amber),
                );
            });
        }

        // Lossless (FLAC/WAV) only makes sense from a lossless source — warn when
        // an audio download's source has none (it would upscale to MP3 anyway).
        if self.kind == "audio" && has_audio && !source_lossless {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "help", 13.0, p.fg_dim);
                ui.add_space(5.0);
                ui.label(
                    RichText::new(tl(lang, "inicio.lossless_warn"))
                        .small()
                        .color(p.fg_dim),
                );
            });
        }

        // Add to queue · Advanced options (subtle link row).
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::image_and_text(
                        crate::icons::img("add", 14.0, p.fg_dim),
                        RichText::new(tl(lang, "inicio.add_queue"))
                            .small()
                            .color(p.fg_dim),
                    )
                    .frame(false),
                )
                .clicked()
            {
                self.q_kind = self.kind.clone();
                self.q_quality = self.quality.clone();
                self.q_container = self.container.clone();
                self.q_audio = self.audio_format.clone();
                self.q_bitrate = self.bitrate.clone();
                self.queue_url = self.url.clone();
                self.queue_add();
            }
            ui.add_space(14.0);
            if ui
                .add(
                    egui::Button::image_and_text(
                        crate::icons::img("options", 14.0, p.fg_dim),
                        RichText::new(tl(lang, "inicio.advanced"))
                            .small()
                            .color(p.fg_dim),
                    )
                    .frame(false),
                )
                .clicked()
            {
                self.advanced_open = !self.advanced_open;
            }
        });

        // Collapsible advanced options: FORMAT (+ codec/bitrate), subtitles /
        // chapters when the source has them, and a trim range — like the web.
        if self.advanced_open {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);

            // Presets: apply a saved format bundle, or save the current one.
            adv_row(ui, p, tl(lang, "preset.plural"), |ui| {
                let presets = self.presets.clone();
                let mut apply: Option<usize> = None;
                let mut del: Option<usize> = None;
                for (i, pr) in presets.iter().enumerate() {
                    egui::Frame::new()
                        .fill(p.surface)
                        .corner_radius(8)
                        .stroke(egui::Stroke::new(1.0, p.line))
                        .inner_margin(egui::Margin {
                            left: 10,
                            right: 4,
                            top: 2,
                            bottom: 2,
                        })
                        .show(ui, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(&pr.name).small().color(p.fg))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                apply = Some(i);
                            }
                            let (xr, xresp) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let hov = xresp.hovered();
                            if hov {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let xc = if hov { p.err } else { p.fg_dim };
                            crate::icons::img("x", 11.0, xc).paint_at(
                                ui,
                                egui::Rect::from_center_size(xr.center(), egui::vec2(11.0, 11.0)),
                            );
                            if xresp.clicked() {
                                del = Some(i);
                            }
                        });
                }
                if self.preset_naming {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.preset_name)
                            .hint_text(tl(lang, "preset.name"))
                            .desired_width(120.0),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.preset_naming = false;
                        self.preset_name.clear();
                    } else if (ui
                        .add(
                            egui::Button::new(
                                RichText::new(tl(lang, "action.save"))
                                    .small()
                                    .color(p.accent),
                            )
                            .fill(p.accent.gamma_multiply(0.16))
                            .corner_radius(8),
                        )
                        .clicked()
                        || enter)
                        && !self.preset_name.trim().is_empty()
                    {
                        self.presets.push(Preset {
                            name: self.preset_name.trim().to_string(),
                            kind: self.kind.clone(),
                            quality: self.quality.clone(),
                            container: self.container.clone(),
                            audio_format: self.audio_format.clone(),
                            bitrate: self.bitrate.clone(),
                            codec: self.codec.clone(),
                            embed_subs: self.embed_subs,
                            embed_chapters: self.embed_chapters,
                        });
                        save_presets(&self.presets);
                        self.preset_naming = false;
                        self.preset_name.clear();
                    }
                } else if ui
                    .add(
                        egui::Button::image_and_text(
                            crate::icons::img("plus", 12.0, p.fg_dim),
                            RichText::new(tl(lang, "preset.save_current"))
                                .small()
                                .color(p.fg_dim),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    self.preset_naming = true;
                    self.preset_name.clear();
                }
                if let Some(i) = apply {
                    let pr = &self.presets[i];
                    self.kind = pr.kind.clone();
                    self.quality = pr.quality.clone();
                    self.container = pr.container.clone();
                    self.audio_format = pr.audio_format.clone();
                    self.bitrate = pr.bitrate.clone();
                    self.codec = pr.codec.clone();
                    self.embed_subs = pr.embed_subs;
                    self.embed_chapters = pr.embed_chapters;
                }
                if let Some(i) = del {
                    self.presets.remove(i);
                    save_presets(&self.presets);
                }
            });

            let kind = self.kind.clone();
            adv_row(ui, p, tl(lang, "adv.format"), |ui| {
                if kind == "video" {
                    // Qualities follow the analyzed video's real heights (so a
                    // TikTok clip never offers 4K); fall back to the common tiers
                    // when nothing is analyzed yet.
                    let qvals: Vec<String> = match &self.preview {
                        Preview::Video(v) => v.heights(),
                        _ => Vec::new(),
                    }
                    .iter()
                    .map(u32::to_string)
                    .collect();
                    let mut qopts: Vec<&str> = vec!["best"];
                    if qvals.is_empty() {
                        qopts.extend_from_slice(&["2160", "1440", "1080", "720", "480"]);
                    } else {
                        qopts.extend(qvals.iter().map(String::as_str));
                    }
                    if !qopts.contains(&self.quality.as_str()) {
                        self.quality = "best".to_string();
                    }
                    combo_bare(ui, lang, "aq", &mut self.quality, &qopts);
                    combo_bare(
                        ui,
                        lang,
                        "ac",
                        &mut self.container,
                        &["mp4", "mov", "mkv", "webm"],
                    );
                    combo_bare(
                        ui,
                        lang,
                        "acd",
                        &mut self.codec,
                        &["any", "h264", "h265", "vp9", "av1"],
                    );
                } else {
                    combo_bare(
                        ui,
                        lang,
                        "af",
                        &mut self.audio_format,
                        &["mp3", "m4a", "opus", "flac", "wav"],
                    );
                    combo_bare(
                        ui,
                        lang,
                        "abr",
                        &mut self.bitrate,
                        &["best", "320", "256", "192", "128"],
                    );
                }
            });
            if kind == "video" && has_subs {
                adv_row(ui, p, tl(lang, "field.subs"), |ui| {
                    toggle(ui, &mut self.embed_subs, p);
                });
            }
            if kind == "video" && has_chapters {
                adv_row(ui, p, tl(lang, "field.chapters"), |ui| {
                    toggle(ui, &mut self.embed_chapters, p);
                });
            }
            // Immersive (VR) projection/layout — only for a source flagged VR.
            if kind == "video" && is_vr {
                adv_row(ui, p, tl(lang, "adv.vr"), |ui| {
                    combo_bare(
                        ui,
                        lang,
                        "vr",
                        &mut self.vr_layout,
                        &[
                            "180_sbs",
                            "180_tb",
                            "180_mono",
                            "360_sbs",
                            "360_tb",
                            "360_mono",
                            "fisheye190",
                            "fisheye200",
                        ],
                    );
                });
            }
            adv_row(ui, p, tl(lang, "adv.trim"), |ui| {
                let field = |ui: &mut egui::Ui, v: &mut String, hint: &str| {
                    ui.add(
                        egui::TextEdit::singleline(v)
                            .hint_text(hint)
                            .desired_width(88.0),
                    );
                };
                field(ui, &mut self.trim_start, "0:00");
                ui.label(RichText::new("→").color(p.fg_dim));
                field(ui, &mut self.trim_end, "m:ss");
            });
        }
    }

    fn ui_progress(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        match &self.status {
            Status::Downloading => {
                ui.add_space(12.0);
                let lang = self.lang;
                let pct = (self.progress * 100.0).round() as i32;
                // Phase (post-processing/merging vs downloading, or preparing when
                // nothing is moving yet).
                let processing = self.dl_phase == "processing" || self.dl_phase == "merging";
                let label = if processing {
                    tl(lang, "progress.processing")
                } else if self.progress == 0.0 && self.speed.is_none() {
                    tl(lang, "progress.preparing")
                } else {
                    tl(lang, "progress.downloading")
                };
                // Right-side detail: "merging" while processing, else speed · ETA.
                let detail = if processing {
                    tl(lang, "progress.merging").to_string()
                } else {
                    let mut parts = Vec::new();
                    if let Some(s) = &self.speed {
                        parts.push(s.clone());
                    }
                    if let Some(e) = &self.eta {
                        parts.push(format!("ETA {e}"));
                    }
                    parts.join("  ·  ")
                };
                // Status (left) · "pct% · detail" (right), bar below — legacy layout.
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(p.fg));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let right = if detail.is_empty() {
                            format!("{pct}%")
                        } else {
                            format!("{pct}%  ·  {detail}")
                        };
                        ui.label(RichText::new(right).small().color(p.accent));
                    });
                });
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(self.progress).desired_height(8.0));
                // Let a manual download be cancelled (the queue has its own Stop).
                if matches!(self.active, Some(ActiveDl::Inicio { .. })) {
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::image_and_text(
                                    crate::icons::img("stop", 13.0, p.err),
                                    RichText::new(tl(lang, "cola.stop")).color(p.err),
                                )
                                .fill(p.err.gamma_multiply(0.14))
                                .corner_radius(9)
                                .min_size(egui::vec2(0.0, 32.0)),
                            )
                            .clicked()
                        {
                            self.inicio_cancel();
                        }
                    });
                }
            }
            Status::Done(path) => {
                ui.add_space(12.0);
                let label = tl(self.lang, "inicio.downloaded");
                ui.label(RichText::new(format!("✓ {label}: {path}")).color(p.ok));
            }
            Status::Error(e) => {
                // Surface a download failure right where the progress bar was.
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "x", 15.0, p.err);
                    ui.add_space(5.0);
                    ui.label(RichText::new(e.clone()).color(p.err));
                });
            }
            _ => {}
        }
    }

    fn ui_historial(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let lang = self.lang;
        ui.add_space(16.0);

        // Stat header: big Gloock numbers + a Refrescar action.
        let count = self.history.len();
        let total: i64 = self.history.iter().filter_map(|e| e.filesize).sum();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    big_stat(ui, p, &count.to_string(), tl(lang, "hist.downloads"));
                    ui.add_space(36.0);
                    big_stat(ui, p, &human_bytes(total), tl(lang, "hist.transferred"));
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // "Clear history" (records only; files stay). Two-click confirm so a
                // misclick doesn't wipe everything.
                let (text, col) = if self.hist_confirm {
                    (tl(lang, "hist.clear_confirm"), p.err)
                } else {
                    (tl(lang, "action.clear"), p.fg_dim)
                };
                if ui
                    .add(
                        egui::Button::image_and_text(
                            crate::icons::img("trash", 14.0, col),
                            RichText::new(text).small().color(col),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    if self.hist_confirm {
                        self.backend.send(Cmd::ClearHistory);
                        self.hist_confirm = false;
                    } else {
                        self.hist_confirm = true;
                    }
                }
            });
        });
        ui.add_space(12.0);

        if self.history.is_empty() {
            self.hist_confirm = false; // nothing to clear
            ui.add_space(24.0);
            ui.label(RichText::new(tl(lang, "hist.empty")).color(p.fg_dim));
            return;
        }

        // Search filter.
        egui::Frame::new()
            .fill(p.surface_hi)
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    crate::icons::show(ui, "search", 15.0, p.fg_dim);
                    ui.add_space(6.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.hist_query)
                            .hint_text(tl(lang, "hist.search"))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
        ui.add_space(8.0);

        let q = self.hist_query.to_lowercase();
        // "This week" section label.
        ui.add_space(4.0);
        ui.label(
            RichText::new(tl(lang, "hist.thisweek"))
                .small()
                .color(p.fg_dim),
        );

        let mut open_file: Option<String> = None;
        let mut open_folder: Option<String> = None;
        let mut reanalyze: Option<String> = None;
        let mut retag: Option<(String, String)> = None; // (path, filename)
                                                        // The pointer position from the previous frame drives which row shows its
                                                        // actions (egui is immediate-mode, so the hovered row is known one frame
                                                        // late — imperceptible, as a pointer move already triggers a repaint).
        let hovered_row = self.hist_hover;
        let mut next_hover: Option<usize> = None;
        for (idx, e) in self
            .history
            .iter()
            .filter(|e| q.is_empty() || e.title.to_lowercase().contains(&q))
            .enumerate()
        {
            let is_hovered = hovered_row == Some(idx);
            let fr = egui::Frame::new()
                .fill(if is_hovered {
                    p.surface
                } else {
                    egui::Color32::TRANSPARENT
                })
                .inner_margin(egui::Margin::symmetric(6, 8))
                .corner_radius(8)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let label = badge_label(e);
                        let is_audio = !matches!(
                            label.as_str(),
                            "MP4" | "MOV" | "MKV" | "WEBM" | "M4V" | "AVI" | "FLV"
                        );
                        fmt_badge(ui, p, &label);
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width() - 190.0);
                            ui.label(RichText::new(&e.title).strong().color(p.fg));
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                if e.status == "completed" {
                                    crate::icons::show(ui, "check", 13.0, p.ok);
                                    ui.add_space(2.0);
                                } else if e.status == "error" {
                                    crate::icons::show(ui, "x", 13.0, p.err);
                                    ui.add_space(2.0);
                                }
                                let mut meta = Vec::new();
                                if let Some(q) = e.quality.as_deref().filter(|q| !q.is_empty()) {
                                    meta.push(q.to_string());
                                }
                                if let Some(sz) = e.filesize {
                                    meta.push(human_bytes(sz));
                                }
                                ui.label(RichText::new(meta.join("  ·  ")).small().color(p.fg_dim));
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Hovering swaps the relative time for the action icons
                            // (right → left): redownload, then folder · play · retag
                            // for a completed audio.
                            if is_hovered {
                                let done = e.status == "completed";
                                let path = e.filepath.clone().filter(|_| done);
                                if !e.url.is_empty() && icon_btn(ui, p, "redownload") {
                                    reanalyze = Some(e.url.clone());
                                }
                                if let Some(path) = &path {
                                    if icon_btn(ui, p, "folder") {
                                        open_folder = Some(path.clone());
                                    }
                                    if icon_btn(ui, p, "play") {
                                        open_file = Some(path.clone());
                                    }
                                    if is_audio && icon_btn(ui, p, "tag") {
                                        retag = Some((path.clone(), e.title.clone()));
                                    }
                                }
                            } else {
                                ui.label(
                                    RichText::new(relative(&e.created_at, lang))
                                        .small()
                                        .color(p.fg_dim),
                                );
                            }
                        });
                    });
                });
            if ui.rect_contains_pointer(fr.response.rect) {
                next_hover = Some(idx);
            }
        }
        self.hist_hover = next_hover;
        if let Some(path) = open_file {
            self.backend.send(Cmd::Open(path));
        }
        if let Some(path) = open_folder {
            // Open the containing directory.
            let dir = std::path::Path::new(&path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(path);
            self.backend.send(Cmd::Open(dir));
        }
        if let Some(url) = reanalyze {
            self.url = url;
            self.tab = Tab::Inicio;
            self.analyze();
        }
        if let Some((path, filename)) = retag {
            self.open_autotag(path, filename);
        }
    }

    fn ui_cola(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let lang = self.lang;
        ui.add_space(16.0);
        ui.label(
            RichText::new(tl(lang, "tab.cola"))
                .size(26.0)
                .family(crate::fonts::display())
                .color(p.fg),
        );
        ui.add_space(12.0);

        // Add box: a pill field + an Add button.
        ui.horizontal(|ui| {
            let total = ui.available_width();
            egui::Frame::new()
                .fill(p.surface_hi)
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(14, 9))
                .show(ui, |ui| {
                    ui.set_width(total - 100.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.queue_url)
                            .hint_text(tl(lang, "cola.add_hint"))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.queue_add();
                    }
                });
            ui.add_space(8.0);
            if ui
                .add(
                    egui::Button::image_and_text(
                        crate::icons::img("add", 15.0, p.fg_dim),
                        RichText::new(tl(lang, "action.add")).color(p.fg_dim),
                    )
                    .fill(p.surface_hi)
                    .corner_radius(10)
                    .min_size(egui::vec2(84.0, 38.0)),
                )
                .clicked()
            {
                self.queue_add();
            }
        });

        // FORMAT row: the pickers used for new URL items + a Start button.
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            // Fix the row height first so the label centers on the full (combo)
            // height instead of being laid out high before the combo grows the row.
            ui.set_min_height(34.0);
            ui.label(
                RichText::new(tl(lang, "cola.format"))
                    .small()
                    .color(p.fg_dim),
            );
            ui.add_space(6.0);
            combo_bare(ui, lang, "q.kind", &mut self.q_kind, &["video", "audio"]);
            // Order: Type → Format → Quality, the same for video and audio.
            if self.q_kind == "video" {
                combo_bare(
                    ui,
                    lang,
                    "q.c",
                    &mut self.q_container,
                    &["mp4", "mov", "mkv", "webm"],
                );
                combo_bare(
                    ui,
                    lang,
                    "q.q",
                    &mut self.q_quality,
                    &["best", "2160", "1440", "1080", "720", "480"],
                );
            } else {
                combo_bare(
                    ui,
                    lang,
                    "q.a",
                    &mut self.q_audio,
                    &["mp3", "m4a", "opus", "flac", "wav"],
                );
                // Audio quality (bitrate), the counterpart to video resolution.
                combo_bare(
                    ui,
                    lang,
                    "q.br",
                    &mut self.q_bitrate,
                    &["best", "320", "256", "192", "128"],
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let running = self.queue_started && matches!(self.active, Some(ActiveDl::Queue(_)));
                if running {
                    // While a queue item is downloading: Stop (rightmost) + Skip, like
                    // the web. right_to_left adds rightmost-first.
                    if ui
                        .add(
                            egui::Button::image_and_text(
                                crate::icons::img("stop", 13.0, p.err),
                                RichText::new(tl(lang, "cola.stop")).color(p.err),
                            )
                            .fill(p.err.gamma_multiply(0.14))
                            .corner_radius(9)
                            .min_size(egui::vec2(0.0, 34.0)),
                        )
                        .clicked()
                    {
                        self.queue_stop();
                    }
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::image_and_text(
                                crate::icons::img("skip", 13.0, p.fg),
                                RichText::new(tl(lang, "cola.skip")).color(p.fg),
                            )
                            .fill(p.surface_hi)
                            .corner_radius(9)
                            .min_size(egui::vec2(0.0, 34.0)),
                        )
                        .clicked()
                    {
                        self.queue_skip();
                    }
                } else if ui
                    .add_enabled(
                        !self.queue.is_empty(),
                        egui::Button::image_and_text(
                            crate::icons::img("play", 14.0, p.accent),
                            RichText::new(tl(lang, "action.start")).color(p.accent),
                        )
                        .fill(p.accent.gamma_multiply(0.18))
                        .corner_radius(9)
                        .min_size(egui::vec2(0.0, 34.0)),
                    )
                    .clicked()
                {
                    self.queue_started = true;
                }
            });
        });

        if self.queue.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tl(lang, "cola.empty")).color(p.fg_dim));
            });
            return;
        }

        // Overall progress summary + a full-width bar, like the web.
        let total = self.queue.len();
        let done = self
            .queue
            .iter()
            .filter(|i| matches!(i.status, QStatus::Done))
            .count();
        let cur = self
            .queue
            .iter()
            .find(|i| matches!(i.status, QStatus::Downloading))
            .map(|i| i.progress)
            .unwrap_or(0.0);
        let overall = if total == 0 {
            0.0
        } else {
            ((done as f32 + cur) / total as f32).clamp(0.0, 1.0)
        };
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{done} {} {total} {}",
                    tl(lang, "cola.of"),
                    tl(lang, "cola.downloaded")
                ))
                .small()
                .color(p.fg_dim),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{:.0}%", overall * 100.0))
                        .small()
                        .color(p.fg_dim),
                );
                if done > 0 {
                    ui.add_space(14.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(tl(lang, "cola.clear_done"))
                                    .small()
                                    .color(p.fg_dim),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.queue.retain(|i| !matches!(i.status, QStatus::Done));
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.add(
            egui::ProgressBar::new(overall)
                .desired_height(4.0)
                .corner_radius(2.0)
                .fill(p.accent),
        );
        ui.add_space(8.0);

        let mut remove: Option<u64> = None;
        let mut drag_start: Option<u64> = None;
        let mut row_rects: Vec<(u64, egui::Rect)> = Vec::new();
        let dragging = self.q_drag;
        for it in self.queue.iter_mut() {
            let is_dragged = dragging == Some(it.id);
            let frame = egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(6, 9))
                .corner_radius(8)
                .fill(if is_dragged {
                    p.surface_hi
                } else {
                    egui::Color32::TRANSPARENT
                });
            let resp = frame
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // Drag handle (reorder). Pending/queued items only.
                        let reorderable = !matches!(it.status, QStatus::Downloading);
                        let (hr, hresp) = ui.allocate_exact_size(
                            egui::vec2(16.0, 24.0),
                            if reorderable {
                                egui::Sense::drag()
                            } else {
                                egui::Sense::hover()
                            },
                        );
                        if reorderable {
                            let gc = if hresp.hovered() || is_dragged {
                                p.fg
                            } else {
                                p.fg_dim.gamma_multiply(0.6)
                            };
                            let c = hr.center();
                            for dy in [-5.0, 0.0, 5.0] {
                                for dx in [-2.5, 2.5] {
                                    ui.painter().circle_filled(c + egui::vec2(dx, dy), 1.1, gc);
                                }
                            }
                            if hresp.drag_started() {
                                drag_start = Some(it.id);
                            }
                            hresp.on_hover_cursor(egui::CursorIcon::Grab);
                        }
                        ui.add_space(4.0);
                        // Status dot.
                        let dot = match &it.status {
                            QStatus::Pending => p.fg_dim,
                            QStatus::Downloading => p.accent,
                            QStatus::Done => p.ok,
                            QStatus::Error(_) => p.err,
                        };
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(12.0, 14.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, dot);
                        ui.add_space(6.0);
                        let is_url = matches!(it.source, QSource::Url(_));
                        ui.vertical(|ui| {
                            ui.set_width(ui.available_width() - 64.0);
                            let label: String = it.label.chars().take(72).collect();
                            // No elided-text tooltip: when the title is too long it
                            // would pop a floating box on hover/drag (the reorder
                            // handle is right beside it), which looked like the row
                            // being "dragged out".
                            ui.add(
                                egui::Label::new(RichText::new(label).color(p.fg))
                                    .truncate()
                                    .show_tooltip_when_elided(false),
                            );
                            ui.add_space(2.0);
                            let (extra, col) = match &it.status {
                                QStatus::Pending => (String::new(), p.fg_dim),
                                QStatus::Downloading if it.progress <= 0.0 => {
                                    // The item is being resolved (yt-dlp extracting
                                    // info) before any bytes move, like the web.
                                    (format!("  ·  {}", tl(lang, "cola.resolving")), p.accent)
                                }
                                QStatus::Downloading => {
                                    (format!("  ·  {:.0}%", it.progress * 100.0), p.accent)
                                }
                                QStatus::Done => (format!("  ·  {}", tl(lang, "cola.done")), p.ok),
                                QStatus::Error(e) => (format!("  ·  {e}"), p.err),
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{}{extra}", queue_source(it, lang)))
                                        .small()
                                        .color(col),
                                )
                                .truncate()
                                .show_tooltip_when_elided(false),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !matches!(it.status, QStatus::Downloading) {
                                // X (remove) rightmost, then the per-item options
                                // toggle (URL items only — music has a fixed format).
                                if icon_btn(ui, p, "x") {
                                    remove = Some(it.id);
                                }
                                if is_url && icon_btn(ui, p, "options") {
                                    it.expanded = !it.expanded;
                                }
                            }
                        });
                    });
                    // Per-item format options, like the web's per-row settings.
                    if it.expanded
                        && matches!(it.source, QSource::Url(_))
                        && !matches!(it.status, QStatus::Downloading)
                    {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space(26.0);
                            combo_bare(
                                ui,
                                lang,
                                &format!("qi.k{}", it.id),
                                &mut it.kind,
                                &["video", "audio"],
                            );
                            if it.kind == "video" {
                                combo_bare(
                                    ui,
                                    lang,
                                    &format!("qi.c{}", it.id),
                                    &mut it.container,
                                    &["mp4", "mov", "mkv", "webm"],
                                );
                                combo_bare(
                                    ui,
                                    lang,
                                    &format!("qi.q{}", it.id),
                                    &mut it.quality,
                                    &["best", "2160", "1440", "1080", "720", "480"],
                                );
                            } else {
                                combo_bare(
                                    ui,
                                    lang,
                                    &format!("qi.a{}", it.id),
                                    &mut it.audio,
                                    &["mp3", "m4a", "opus", "flac", "wav"],
                                );
                                combo_bare(
                                    ui,
                                    lang,
                                    &format!("qi.b{}", it.id),
                                    &mut it.bitrate,
                                    &["best", "320", "256", "192", "128"],
                                );
                            }
                        });
                    }
                })
                .response;
            row_rects.push((it.id, resp.rect));
        }
        if let Some(id) = remove {
            self.queue.retain(|i| i.id != id);
        }
        // Drag-to-reorder: live-move the dragged item to the row under the pointer,
        // and drop when the button is released.
        if let Some(id) = drag_start {
            self.q_drag = Some(id);
        }
        if let Some(d) = self.q_drag {
            let (down, py) =
                ui.input(|i| (i.pointer.any_down(), i.pointer.interact_pos().map(|p| p.y)));
            if !down {
                self.q_drag = None;
            } else if let Some(py) = py {
                if let Some((target, _)) = row_rects
                    .iter()
                    .find(|(_, r)| py >= r.min.y && py <= r.max.y)
                {
                    let from = self.queue.iter().position(|i| i.id == d);
                    let to = self.queue.iter().position(|i| i.id == *target);
                    if let (Some(from), Some(to)) = (from, to) {
                        if from != to && !matches!(self.queue[to].status, QStatus::Downloading) {
                            let item = self.queue.remove(from);
                            self.queue.insert(to, item);
                        }
                    }
                }
            }
            ui.ctx().request_repaint();
        }
    }

    fn ui_logs(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let lang = self.lang;
        ui.add_space(16.0);
        ui.label(
            RichText::new(tl(lang, "tab.logs"))
                .size(26.0)
                .family(crate::fonts::display())
                .color(p.fg),
        );
        ui.add_space(4.0);
        let lines = self.logs_text.lines().count();
        let sub = if self.logs_path.is_empty() {
            String::new()
        } else {
            format!("{}  ·  {lines}", self.logs_path)
        };
        // The log path (left) and the toolbar (right) share one line, like the web.
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.label(RichText::new(sub).small().color(p.fg_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let txt_btn = |ui: &mut egui::Ui, icon: &str, label: &str| {
                    ui.add(
                        egui::Button::image_and_text(
                            crate::icons::img(icon, 14.0, p.fg_dim),
                            RichText::new(label).small().color(p.fg_dim),
                        )
                        .frame(false),
                    )
                    .clicked()
                };
                // right_to_left adds rightmost-first, so this reads
                // "Refresh · Copy · Export · Clear" left-to-right.
                if txt_btn(ui, "trash", tl(lang, "action.clear")) {
                    self.backend.send(Cmd::ClearLogs);
                }
                ui.add_space(12.0);
                if txt_btn(ui, "download", tl(lang, "action.export")) && !self.logs_path.is_empty()
                {
                    self.backend.send(Cmd::Open(self.logs_path.clone()));
                }
                ui.add_space(12.0);
                if txt_btn(ui, "paste", tl(lang, "action.copy")) {
                    ui.ctx().copy_text(self.logs_text.clone());
                }
                ui.add_space(12.0);
                if txt_btn(ui, "redownload", tl(lang, "action.refresh")) {
                    self.backend.send(Cmd::LoadLogs);
                }
            });
        });
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(p.surface)
            .corner_radius(10)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.logs_text)
                                    .monospace()
                                    .size(11.0)
                                    .color(p.fg_dim),
                            )
                            .wrap(),
                        );
                    });
            });
    }

    fn ui_ajustes(&mut self, ui: &mut egui::Ui, p: theme::Palette) {
        let lang = self.lang;
        ui.add_space(16.0);

        let Some(mut s) = self.settings.clone() else {
            ui.add_space(24.0);
            if self.settings_failed {
                ui.label(RichText::new(tl(lang, "state.load_failed")).color(p.err));
                ui.add_space(8.0);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!("  {}  ", tl(lang, "action.retry")))
                                .color(p.accent),
                        )
                        .fill(p.accent.gamma_multiply(0.16))
                        .corner_radius(9)
                        .min_size(egui::vec2(0.0, 32.0)),
                    )
                    .clicked()
                {
                    self.settings_failed = false;
                    self.backend.send(Cmd::ReloadSettings);
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tl(lang, "state.loading")).color(p.fg_dim));
                });
            }
            return;
        };
        let mut lang_sel = self.lang_mode; // None = follow the OS
        let scroll_to = self.settings_scroll_to.take();
        // Scrollspy: the deepest section whose heading has reached the viewport top
        // is the active one — the right-rail nav paints it in the accent colour.
        let active = std::cell::RefCell::new(self.active_section.clone());

        let heading = |ui: &mut egui::Ui, sec: &str, key: &str| {
            settings_section();
            ui.add_space(10.0);
            let r = ui.label(
                RichText::new(tl(lang, key))
                    .size(26.0)
                    .family(crate::fonts::display())
                    .color(p.fg),
            );
            if scroll_to.as_deref() == Some(sec) {
                r.scroll_to_me(Some(egui::Align::TOP));
            }
            if r.rect.top() <= ui.clip_rect().top() + 90.0 {
                *active.borrow_mut() = sec.to_string();
            }
            ui.add_space(2.0);
        };

        // General.
        heading(ui, "sec.general", "set.general");
        setting_row(ui, p, tl(lang, "set.language"), |ui| {
            crisp_combo(ui, p, |ui| {
                egui::ComboBox::from_id_salt("lang")
                    .popup_style(hide_combo_scrollbar.into())
                    .width(CTRL_COMBO_W)
                    .selected_text(match self.lang_mode {
                        None => tl(lang, "lang.system"),
                        Some(l) => l.label(),
                    })
                    .show_ui(ui, |ui| {
                        style_combo_items(ui);
                        ui.selectable_value(&mut lang_sel, None, tl(lang, "lang.system"));
                        for l in Lang::ALL {
                            ui.selectable_value(&mut lang_sel, Some(l), l.label());
                        }
                    })
                    .response
            });
        });
        let mut mode = self.theme_mode;
        let mode_label = |m: ThemeMode| match m {
            ThemeMode::System => tl(lang, "theme.system"),
            ThemeMode::Dark => tl(lang, "theme.dark"),
            ThemeMode::Light => tl(lang, "theme.light"),
        };
        setting_row(ui, p, tl(lang, "set.theme"), |ui| {
            crisp_combo(ui, p, |ui| {
                egui::ComboBox::from_id_salt("theme")
                    .popup_style(hide_combo_scrollbar.into())
                    .width(CTRL_COMBO_W)
                    .selected_text(mode_label(mode))
                    .show_ui(ui, |ui| {
                        style_combo_items(ui);
                        ui.selectable_value(
                            &mut mode,
                            ThemeMode::System,
                            mode_label(ThemeMode::System),
                        );
                        ui.selectable_value(
                            &mut mode,
                            ThemeMode::Dark,
                            mode_label(ThemeMode::Dark),
                        );
                        ui.selectable_value(
                            &mut mode,
                            ThemeMode::Light,
                            mode_label(ThemeMode::Light),
                        );
                    })
                    .response
            });
        });
        if mode != self.theme_mode {
            self.theme_mode = mode;
            // Apply immediately; the per-frame resolver keeps System in sync.
            let dark = match mode {
                ThemeMode::System => {
                    self.os_dark = detect_os_dark(&ui.ctx().clone());
                    self.theme_probe = std::time::Instant::now();
                    self.os_dark.unwrap_or(self.dark)
                }
                ThemeMode::Dark => true,
                ThemeMode::Light => false,
            };
            self.dark = dark;
            theme::apply(&ui.ctx().clone(), dark);
            save_prefs(self.theme_mode, self.lang_mode);
        }
        setting_row(ui, p, tl(lang, "set.updates"), |ui| {
            toggle(ui, &mut s.check_updates, p);
        });
        setting_row(ui, p, tl(lang, "set.notify"), |ui| {
            toggle(ui, &mut s.notify_on_complete, p);
        });
        setting_row_help(
            ui,
            p,
            tl(lang, "set.tray"),
            tl(lang, "set.tray_help"),
            |ui| {
                toggle(ui, &mut s.minimize_to_tray, p);
            },
        );
        setting_row(ui, p, tl(lang, "set.autostart"), |ui| {
            toggle(ui, &mut s.launch_at_startup, p);
        });
        setting_row(ui, p, tl(lang, "set.rounded"), |ui| {
            toggle(ui, &mut s.rounded_corners, p);
        });
        setting_row_help(
            ui,
            p,
            tl(lang, "set.discord"),
            tl(lang, "set.discord_help"),
            |ui| {
                toggle(ui, &mut s.discord_rpc, p);
            },
        );

        // Downloads.
        ui.add_space(20.0);
        heading(ui, "sec.downloads", "set.downloads");
        ui.add_space(12.0);
        ui.label(RichText::new(tl(lang, "set.dir")).small().color(p.fg_dim));
        ui.add_space(3.0);
        if path_field(ui, p, &mut s.download_dir) {
            let mut dlg = rfd::FileDialog::new();
            if !s.download_dir.is_empty() {
                dlg = dlg.set_directory(&s.download_dir);
            }
            if let Some(dir) = dlg.pick_folder() {
                s.download_dir = dir.to_string_lossy().into_owned();
            }
        }
        settings_row_rendered();
        setting_row(ui, p, tl(lang, "field.kind"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.kind",
                &mut s.default_kind,
                &["video", "audio"],
            );
        });
        setting_row(ui, p, tl(lang, "field.quality"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.q",
                &mut s.default_quality,
                &["best", "2160", "1440", "1080", "720", "480"],
            );
        });
        setting_row(ui, p, tl(lang, "field.container"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.c",
                &mut s.default_container,
                &["mp4", "mov", "mkv", "webm"],
            );
        });
        setting_row(ui, p, tl(lang, "field.audio"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.a",
                &mut s.default_audio_format,
                &["mp3", "m4a", "opus", "flac", "wav"],
            );
        });
        ui.add_space(10.0);
        ui.label(
            RichText::new(tl(lang, "set.filename"))
                .small()
                .color(p.fg_dim),
        );
        ui.add_space(3.0);
        // A preset picker (plus a "Custom…" entry) like the web — the raw templates
        // were lost in the port. The selected text shows the preset's friendly label.
        let cur_label = if self.template_custom {
            tl(lang, "set.filename_custom").to_string()
        } else {
            TEMPLATE_PRESETS
                .iter()
                .find(|(v, _)| *v == s.filename_template)
                .map(|(_, l)| l.to_string())
                .unwrap_or_else(|| s.filename_template.clone())
        };
        let tpl_w = (ui.available_width() - 2.0).max(200.0);
        crisp_combo(ui, p, |ui| {
            egui::ComboBox::from_id_salt("filename_tpl")
                .popup_style(hide_combo_scrollbar.into())
                .width(tpl_w)
                .selected_text(cur_label)
                .show_ui(ui, |ui| {
                    style_combo_items(ui);
                    for (val, label) in TEMPLATE_PRESETS {
                        if ui
                            .selectable_label(
                                !self.template_custom && s.filename_template == val,
                                label,
                            )
                            .clicked()
                        {
                            self.template_custom = false;
                            s.filename_template = val.to_string();
                        }
                    }
                    if ui
                        .selectable_label(self.template_custom, tl(lang, "set.filename_custom"))
                        .clicked()
                    {
                        self.template_custom = true;
                    }
                })
                .response
        });
        if self.template_custom {
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut s.filename_template)
                    .hint_text("%(title)s")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 7)),
            );
        }
        // Live example of the resulting filename.
        ui.add_space(4.0);
        let ext = if s.default_kind == "audio" {
            s.default_audio_format.clone()
        } else {
            s.default_container.clone()
        };
        ui.horizontal(|ui| {
            crate::icons::show(ui, "chevron-right", 12.0, p.fg_dim);
            ui.add_space(2.0);
            ui.label(
                RichText::new(template_example(&s.filename_template, &ext))
                    .monospace()
                    .small()
                    .color(p.fg_dim),
            );
        });
        setting_row_help(
            ui,
            p,
            tl(lang, "set.embed_subs"),
            tl(lang, "set.embed_subs_help"),
            |ui| {
                toggle(ui, &mut s.default_embed_subs, p);
            },
        );
        setting_row(ui, p, tl(lang, "set.embed_chapters"), |ui| {
            toggle(ui, &mut s.default_embed_chapters, p);
        });

        // Quality.
        ui.add_space(20.0);
        heading(ui, "sec.quality", "set.quality");
        setting_row(ui, p, tl(lang, "set.bitrate"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.br",
                &mut s.audio_bitrate,
                &["best", "320", "256", "192", "128"],
            );
        });
        setting_row(ui, p, tl(lang, "set.vcodec"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.vc",
                &mut s.video_codec,
                &["any", "h264", "h265", "vp9", "av1"],
            );
        });

        // Processing.
        ui.add_space(20.0);
        heading(ui, "sec.options", "set.options");
        setting_row(ui, p, tl(lang, "set.autotag"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.at",
                &mut s.autotag_source,
                &["auto", "apple", "deezer", "musicbrainz"],
            );
        });
        // The description changes with the selected source (as in the web).
        ui.label(
            RichText::new(tl(
                lang,
                match s.autotag_source.as_str() {
                    "apple" => "set.autotag_hint_apple",
                    "deezer" => "set.autotag_hint_deezer",
                    "musicbrainz" => "set.autotag_hint_musicbrainz",
                    _ => "set.autotag_hint_auto",
                },
            ))
            .small()
            .color(p.fg_dim),
        );
        ui.add_space(6.0);
        setting_row(ui, p, tl(lang, "set.normalize"), |ui| {
            toggle(ui, &mut s.normalize_audio, p);
        });
        // Loudness target slider, shown only while normalization is on.
        if s.normalize_audio {
            // The note names the well-known standard only when the value lands on it,
            // instead of always reading "Spotify/YouTube".
            let note = match s.normalize_lufs {
                -23 => "EBU R128",
                -16 => "Apple Music",
                -14 => "Spotify/YouTube",
                _ => "",
            };
            egui::Frame::new()
                .fill(p.surface)
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tl(lang, "set.loudness")).small().color(p.fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} LUFS", s.normalize_lufs))
                                    .small()
                                    .strong()
                                    .color(p.accent),
                            );
                            if !note.is_empty() {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!("· {note}")).small().color(p.fg_dim),
                                );
                            }
                        });
                    });
                    ui.add_space(8.0);
                    // A cleaner handle: a filled accent track up to a solid accent dot,
                    // on a slim rail (instead of egui's grey default).
                    ui.scope(|ui| {
                        let v = ui.visuals_mut();
                        v.widgets.inactive.bg_fill = p.accent;
                        v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
                        v.widgets.hovered.bg_fill = p.accent;
                        v.widgets.hovered.bg_stroke =
                            egui::Stroke::new(3.0, p.accent.gamma_multiply(0.3));
                        v.widgets.active.bg_fill = p.accent;
                        v.widgets.active.bg_stroke =
                            egui::Stroke::new(3.0, p.accent.gamma_multiply(0.4));
                        v.selection.bg_fill = p.accent;
                        v.handle_shape = egui::style::HandleShape::Circle;
                        ui.spacing_mut().slider_width = ui.available_width() - 6.0;
                        ui.spacing_mut().slider_rail_height = 5.0;
                        ui.add(
                            egui::Slider::new(&mut s.normalize_lufs, -23..=-9)
                                .trailing_fill(true)
                                .show_value(false),
                        );
                    });
                });
            ui.add_space(6.0);
        }
        setting_row_help(ui, p, tl(lang, "set.nfo"), tl(lang, "set.nfo_help"), |ui| {
            toggle(ui, &mut s.nfo_sidecars, p);
        });
        setting_row_help(
            ui,
            p,
            tl(lang, "set.music_folders"),
            tl(lang, "set.music_folders_help"),
            |ui| {
                toggle(ui, &mut s.music_folders, p);
            },
        );
        setting_row_help(
            ui,
            p,
            tl(lang, "set.prefer_lossless"),
            tl(lang, "set.prefer_lossless_help"),
            |ui| {
                toggle(ui, &mut s.prefer_soundcloud_lossless, p);
            },
        );
        setting_row_help(
            ui,
            p,
            tl(lang, "set.lyrics"),
            tl(lang, "set.lyrics_help"),
            |ui| {
                toggle(ui, &mut s.fetch_lyrics, p);
            },
        );
        if s.fetch_lyrics {
            setting_row_help(
                ui,
                p,
                tl(lang, "set.lyrics_lrc"),
                tl(lang, "set.lyrics_lrc_help"),
                |ui| {
                    toggle(ui, &mut s.lyrics_lrc, p);
                },
            );
        }

        // SponsorBlock.
        ui.add_space(20.0);
        heading(ui, "sec.sponsorblock", "set.sponsorblock");
        setting_row_help(
            ui,
            p,
            tl(lang, "set.sb_enabled"),
            tl(lang, "set.sb_help"),
            |ui| {
                toggle(ui, &mut s.sponsorblock_enabled, p);
            },
        );
        if s.sponsorblock_enabled {
            setting_row(ui, p, tl(lang, "set.sb_action"), |ui| {
                combo_bare(
                    ui,
                    lang,
                    "set.sba",
                    &mut s.sponsorblock_action,
                    &["remove", "mark"],
                );
            });
        }

        // Network & access.
        ui.add_space(20.0);
        heading(ui, "sec.network", "set.network");
        setting_row_help(
            ui,
            p,
            tl(lang, "set.proxy"),
            tl(lang, "set.proxy_help"),
            |ui| {
                let mut v = s.proxy.clone().unwrap_or_default();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut v)
                            .hint_text("http://…")
                            .desired_width(220.0),
                    )
                    .changed()
                {
                    s.proxy = (!v.is_empty()).then_some(v);
                }
            },
        );
        setting_row(ui, p, tl(lang, "set.ratelimit"), |ui| {
            let mut v = s.rate_limit.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut v)
                        .hint_text("1M")
                        .desired_width(220.0),
                )
                .changed()
            {
                s.rate_limit = (!v.is_empty()).then_some(v);
            }
        });
        setting_row(ui, p, tl(lang, "set.cookies"), |ui| {
            let mut v = s.cookies_from_browser.clone().unwrap_or_default();
            combo_bare(
                ui,
                lang,
                "set.ck",
                &mut v,
                &["", "chrome", "firefox", "chromium", "edge", "brave"],
            );
            s.cookies_from_browser = (!v.is_empty()).then_some(v);
        });
        // YouTube PO token — part of network access, as in the web UI.
        setting_row(ui, p, tl(lang, "set.potoken"), |ui| {
            combo_bare(
                ui,
                lang,
                "set.mode",
                &mut s.po_token_mode,
                &["off", "manual", "auto"],
            );
        });
        ui.label(
            RichText::new(tl(lang, "set.potoken_desc"))
                .small()
                .color(p.fg_dim),
        );
        ui.add_space(6.0);
        // Clear yt-dlp's cache — recovers from a flagged YouTube visitor_data
        // ("no audio" / "confirm you're not a bot") when a PO token + cookies
        // don't help. Mirrors the legacy button.
        let mut clear_cache = false;
        let cache_cleared = self.cache_cleared;
        setting_row(ui, p, tl(lang, "set.clear_cache"), |ui| {
            if ui
                .add(egui::Button::new(
                    RichText::new(format!("  {}  ", tl(lang, "set.clear_cache_btn")))
                        .color(p.accent),
                ))
                .clicked()
            {
                clear_cache = true;
            }
            if let Some(ok) = cache_cleared {
                ui.add_space(6.0);
                ui.label(RichText::new(if ok { "✓" } else { "✗" }).color(if ok {
                    p.ok
                } else {
                    p.err
                }));
            }
        });
        if clear_cache {
            self.backend.send(Cmd::ClearYtdlpCache);
            self.cache_cleared = None;
        }
        ui.add_space(6.0);

        // Shortcuts.
        ui.add_space(20.0);
        heading(ui, "sec.shortcuts", "set.shortcuts");
        ui.add_space(8.0);
        let shortcuts: [(&str, &[&str]); 4] = [
            ("sc.focus_url", &["Ctrl", "L"]),
            ("sc.settings", &["Ctrl", ","]),
            ("sc.analyze", &["Enter"]),
            ("sc.close", &["Esc"]),
        ];
        for (key, keys) in shortcuts {
            ui.add_space(7.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tl(lang, key)).color(p.fg));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for k in keys.iter().rev() {
                        kbd_chip(ui, p, k);
                    }
                });
            });
        }
        ui.add_space(10.0);
        ui.label(RichText::new(tl(lang, "sc.note")).small().color(p.fg_dim));

        // Extension.
        ui.add_space(20.0);
        heading(ui, "sec.extension", "set.extension");
        ui.add_space(4.0);
        ui.label(RichText::new(tl(lang, "ext.intro")).color(p.fg_dim));
        if ext_row(ui, p, lang, "Firefox", "Mozilla Add-ons") {
            open_url("https://addons.mozilla.org/firefox/addon/send-to-yoink/");
        }
        if ext_row(ui, p, lang, "Chrome", "Chrome Web Store") {
            open_url("https://chromewebstore.google.com/detail/ccbngfpojjboddajeialdgppooagdhkp");
        }
        ui.add_space(10.0);
        // "Or, if you prefer, install it manually" — a subtle link that lights up
        // (an accent pill) on hover, so it's clear it's the clickable option.
        {
            let txt = tl(lang, "ext.manual");
            let font = egui::FontId::proportional(12.0);
            let galley = ui
                .painter()
                .layout_no_wrap(txt.to_owned(), font.clone(), p.accent);
            let (rect, resp) = ui
                .allocate_exact_size(galley.size() + egui::vec2(20.0, 12.0), egui::Sense::click());
            let hov = resp.hovered();
            if hov {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                ui.painter()
                    .rect_filled(rect, 7.0, p.accent.gamma_multiply(0.16));
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                txt,
                font,
                p.accent,
            );
            if resp.clicked() {
                open_url("https://github.com/ayozetr/yoink-app/releases/tag/ext-latest");
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            crate::icons::show(ui, "check", 15.0, p.accent);
            ui.add_space(4.0);
            ui.label(RichText::new(tl(lang, "ext.usage")).small().color(p.fg_dim));
        });

        // About.
        ui.add_space(20.0);
        heading(ui, "sec.about", "set.about");
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::from_bytes(
                    "bytes://app-icon.png",
                    include_bytes!("../assets/icon.png") as &[u8],
                )
                .fit_to_exact_size(egui::vec2(54.0, 54.0))
                .corner_radius(14),
            );
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Yoink").size(19.0).strong().color(p.fg));
                ui.label(
                    RichText::new(tl(lang, "about.subtitle"))
                        .small()
                        .color(p.fg_dim),
                );
                let ver = match &self.ytdlp_version {
                    Some(y) => format!("v{}  ·  yt-dlp {y}", env!("CARGO_PKG_VERSION")),
                    None => format!("v{}", env!("CARGO_PKG_VERSION")),
                };
                ui.label(RichText::new(ver).monospace().size(11.0).color(p.fg_dim));
            });
        });
        ui.add_space(14.0);
        // The "Updates" label on the left, a control pinned to the right edge of the
        // visible area (egui's right_to_left layout misbehaves against the scroll clip
        // here, so place it by hand). The "up to date" status only appears once the
        // user has pressed Check — by default it is just the button.
        let mut recheck = false;
        let row_h = 32.0;
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), row_h),
            egui::Sense::hover(),
        );
        let rx = row.right().min(ui.clip_rect().right() - 2.0);
        ui.painter().text(
            egui::pos2(row.left(), row.center().y),
            egui::Align2::LEFT_CENTER,
            tl(lang, "about.updates"),
            egui::FontId::proportional(14.0),
            p.fg,
        );
        // A right-anchored pill sized to its own text (plus padding), painted by hand
        // so the label never wraps. Returns its left edge and whether it was clicked.
        let pill = |ui: &mut egui::Ui, label: &str, filled: bool| -> (f32, bool) {
            let font = egui::FontId::proportional(12.0);
            let col = if filled { p.accent } else { p.fg };
            let tw = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font.clone(), col)
                .size()
                .x;
            let bw = tw + 26.0;
            let br = egui::Rect::from_min_size(
                egui::pos2(rx - bw, row.center().y - 14.0),
                egui::vec2(bw, 28.0),
            );
            let resp = ui.interact(br, egui::Id::unique(label), egui::Sense::click());
            let hov = resp.hovered();
            if hov {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if filled {
                let a = if hov { 0.26 } else { 0.16 };
                ui.painter()
                    .rect_filled(br, 14.0, p.accent.gamma_multiply(a));
            } else {
                if hov {
                    ui.painter()
                        .rect_filled(br, 14.0, p.line.gamma_multiply(0.5));
                }
                ui.painter().rect_stroke(
                    br,
                    14.0,
                    egui::Stroke::new(1.0, p.line),
                    egui::StrokeKind::Inside,
                );
            }
            ui.painter()
                .text(br.center(), egui::Align2::CENTER_CENTER, label, font, col);
            (br.left(), resp.clicked())
        };
        if let Some(v) = self.update_available.clone() {
            // An update exists (from any check): offer to view it.
            let (_, clicked) = pill(ui, &format!("{} {v}", tl(lang, "about.view_release")), true);
            if clicked {
                open_url("https://github.com/ayozetr/yoink-app/releases/latest");
            }
        } else if self.update_checking {
            ui.painter().text(
                egui::pos2(rx, row.center().y),
                egui::Align2::RIGHT_CENTER,
                tl(lang, "about.checking"),
                egui::FontId::proportional(12.0),
                p.fg_dim,
            );
        } else if self.about_checked {
            // Only after a manual check: a "Check" button with "✓ up to date" left of it.
            let (left, clicked) = pill(ui, tl(lang, "about.check"), false);
            recheck = clicked;
            let status = tl(lang, "about.uptodate");
            let font = egui::FontId::proportional(12.0);
            let sw = ui
                .painter()
                .layout_no_wrap(status.to_owned(), font.clone(), p.ok)
                .size()
                .x;
            let sx = left - 12.0;
            ui.painter().text(
                egui::pos2(sx, row.center().y),
                egui::Align2::RIGHT_CENTER,
                status,
                font,
                p.ok,
            );
            crate::icons::img("check", 14.0, p.ok).paint_at(
                ui,
                egui::Rect::from_min_size(
                    egui::pos2(sx - sw - 18.0, row.center().y - 7.0),
                    egui::vec2(14.0, 14.0),
                ),
            );
        } else {
            // Default: just the Check button.
            let (_, clicked) = pill(ui, tl(lang, "about.check"), false);
            recheck = clicked;
        }
        if recheck {
            self.about_checked = true;
            self.update_checking = true;
            self.backend.send(Cmd::CheckUpdate);
        }
        ui.add_space(8.0);
        if about_link_row(
            ui,
            p,
            "sparkles",
            RichText::new(tl(lang, "whatsnew.title")),
            None,
        ) {
            if self.whatsnew.is_empty() {
                self.backend.send(Cmd::LoadWhatsNew {
                    since: String::new(),
                });
            } else {
                self.whatsnew_open = true;
            }
        }
        if about_link_row(
            ui,
            p,
            "github",
            RichText::new(tl(lang, "about.developed").to_string()),
            Some("ayozetr"),
        ) {
            open_url("https://github.com/ayozetr");
        }
        if about_link_row(
            ui,
            p,
            "coffee",
            RichText::new(tl(lang, "about.donate")),
            None,
        ) {
            open_url("https://ko-fi.com/ayozetr");
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if small_link(ui, p, tl(lang, "about.licenses")) {
                self.licenses_open = true;
            }
            ui.add_space(14.0);
            if small_link(ui, p, tl(lang, "about.terms")) {
                self.terms_open = true;
            }
        });

        // Bottom spacer so the last rows clear the floating Save button below.
        ui.add_space(60.0);

        // A floating Save button that stays put while the settings scroll, so you
        // never have to reach the bottom to save (like the web's sticky footer).
        egui::Area::new(egui::Id::unique("settings-save-float"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -20.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .corner_radius(12)
                    .stroke(egui::Stroke::new(1.0, p.line))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // Match the row height to the Save button so the
                            // "saved" note centers vertically against it instead of
                            // sitting high (same fix as the advanced-options rows).
                            ui.set_min_height(32.0);
                            if self.settings_note.is_some() {
                                ui.label(
                                    RichText::new(format!("✓ {}", tl(lang, "state.saved")))
                                        .color(p.ok),
                                );
                                ui.add_space(8.0);
                            }
                            let label = format!("  {}  ", tl(lang, "action.save"));
                            let btn = egui::Button::new(RichText::new(label).color(p.accent_fg))
                                .fill(p.accent)
                                .corner_radius(9)
                                .min_size(egui::vec2(0.0, 32.0));
                            if ui.add(btn).clicked() {
                                self.settings_note = None;
                                set_autostart(s.launch_at_startup);
                                self.backend.send(Cmd::SaveSettings(Box::new(s.clone())));
                            }
                        });
                    });
            });

        if lang_sel != self.lang_mode {
            self.lang_mode = lang_sel;
            self.lang = lang_sel.unwrap_or_else(crate::i18n::detect_lang);
            save_prefs(self.theme_mode, self.lang_mode);
        }
        self.active_section = active.into_inner();
        // Keep edits in memory until saved.
        self.settings = Some(s);
    }
}

/// Where the last-seen app version is recorded (for the "what's new" popup).
fn whatsnew_marker() -> Option<std::path::PathBuf> {
    config_dir().map(|d| d.join("last-version"))
}

/// Enable or disable launch-at-startup, per platform.
#[cfg(target_os = "linux")]
fn set_autostart(enabled: bool) {
    let Some(dir) = config_base().map(|b| b.join("autostart")) else {
        return;
    };
    let path = dir.join("yoink.desktop");
    if enabled {
        // The real launchable path, not a bare name: the AppImage ($APPIMAGE), or
        // this executable — `yoink-desktop` isn't on $PATH for a portable build.
        let exec = std::env::var_os("APPIMAGE")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "yoink-desktop".into());
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            &path,
            format!(
                "[Desktop Entry]\nType=Application\nName=Yoink\nExec={exec} %u\n\
                 Icon=yoink\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
            ),
        );
    } else {
        let _ = std::fs::remove_file(&path);
    }
}

/// Windows: add/remove a `Yoink` value under the HKCU `…\CurrentVersion\Run` key,
/// so the app launches at sign-in. Uses the current executable's path, quoted.
#[cfg(target_os = "windows")]
fn set_autostart(enabled: bool) {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide("Yoink");
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        ) != ERROR_SUCCESS
        {
            return;
        }
        if enabled {
            let exe = std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !exe.is_empty() {
                let value = wide(&format!("\"{exe}\""));
                // REG_SZ data is the UTF-16 string including its NUL, measured in bytes.
                let bytes = value.len() * std::mem::size_of::<u16>();
                RegSetValueExW(
                    hkey,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    value.as_ptr() as *const u8,
                    bytes as u32,
                );
            }
        } else {
            // Missing value → ERROR_FILE_NOT_FOUND; ignore, the end state is the same.
            RegDeleteValueW(hkey, name.as_ptr());
        }
        RegCloseKey(hkey);
    }
}

/// Other platforms: no launch-at-startup mechanism wired yet.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn set_autostart(_enabled: bool) {}

/// Fire a desktop notification for a finished download (off the UI thread, since
/// the D-Bus call can block briefly).
fn notify_done(verb: &str, path: &str) {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let body = format!("{verb}: {name}");
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary("Yoink").body(&body);
        // Windows attributes a toast to the launching process (shows "Windows
        // PowerShell") unless we give it our own registered AppUserModelID. The
        // installer registers this id and main() sets it on the process; it
        // matches the legacy Tauri identifier.
        #[cfg(target_os = "windows")]
        n.app_id("app.yoink.desktop");
        let _ = n.show();
    });
}

/// A relative time ("hace 3 h" / "3 h ago") from an RFC3339 timestamp.
/// Localized relative time ("5 days ago", "hace 2 meses") from an RFC3339
/// timestamp, via the `timeago` crate (12 of our 14 languages; Indonesian and
/// Hindi fall back to English). Very recent times read "just now".
fn relative(iso: &str, lang: Lang) -> String {
    use chrono::{DateTime, Utc};
    let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
        return iso.chars().take(10).collect();
    };
    let secs = (Utc::now() - dt.with_timezone(&Utc)).num_seconds().max(0) as u64;
    if secs < 45 {
        return tl(lang, "time.now").to_string();
    }
    let iso_lang = match lang {
        Lang::En | Lang::Id | Lang::Hi => isolang::Language::Eng,
        Lang::Es => isolang::Language::Spa,
        Lang::Fr => isolang::Language::Fra,
        Lang::De => isolang::Language::Deu,
        Lang::It => isolang::Language::Ita,
        Lang::Pt => isolang::Language::Por,
        Lang::Ru => isolang::Language::Rus,
        Lang::Pl => isolang::Language::Pol,
        Lang::Uk => isolang::Language::Ukr,
        Lang::Zh => isolang::Language::Zho,
        Lang::Ja => isolang::Language::Jpn,
        Lang::Ko => isolang::Language::Kor,
    };
    let Some(boxed) =
        timeago::from_isolang(iso_lang).or_else(|| timeago::from_isolang(isolang::Language::Eng))
    else {
        // Never panic the per-frame render loop — fall back to the raw date.
        return iso.chars().take(10).collect();
    };
    timeago::Formatter::with_language(boxed).convert(std::time::Duration::from_secs(secs))
}

/// Heuristic: looks like a link (so analyze it) rather than a search query.
fn is_url(s: &str) -> bool {
    let s = s.trim();
    s.starts_with("http")
        || s.contains("://")
        || (s.contains('.') && !s.contains(' ') && s.len() > 3)
}

fn human_bytes(n: i64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// A pill switch (the settings toggle), violet when on.
fn toggle(ui: &mut egui::Ui, on: &mut bool, p: theme::Palette) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(38.0, 22.0), egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let bg = if *on { p.accent } else { p.line };
    ui.painter().rect_filled(rect, 11.0, bg);
    if !*on {
        // A hairline so the off state still reads as a switch on panels whose
        // background shares the track's tone (e.g. the autotag panel on surface_hi).
        ui.painter().rect_stroke(
            rect,
            11.0,
            egui::Stroke::new(1.0, p.fg_dim.gamma_multiply(0.3)),
            egui::StrokeKind::Inside,
        );
    }
    let knob_x = if *on {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    ui.painter().circle_filled(
        egui::pos2(knob_x, rect.center().y),
        8.0,
        egui::Color32::WHITE,
    );
    resp
}

thread_local! {
    // True when the next `setting_row` is the first in its section (so it draws
    // no divider above it). `settings_section` resets it.
    static SETTINGS_FIRST_ROW: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Call at the start of each settings section so its first row skips the divider.
fn settings_section() {
    SETTINGS_FIRST_ROW.with(|f| f.set(true));
}

/// Mark that a custom (non-`setting_row`) row was rendered, so the next
/// `setting_row` draws a divider above it.
fn settings_row_rendered() {
    SETTINGS_FIRST_ROW.with(|f| f.set(false));
}

/// A settings row: label on the left, control on the right, with a hairline
/// divider above it (skipped for the first row of a section).
fn setting_row(ui: &mut egui::Ui, p: theme::Palette, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    // A hairline between rows (as in the web), skipped for the first row of a
    // section.
    if !SETTINGS_FIRST_ROW.with(|f| f.replace(false)) {
        ui.add_space(4.0);
        let (sep, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(sep, 0.0, p.line.gamma_multiply(0.5));
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        // Give the row some height so a control (a combo) is centered with room
        // above and below, instead of filling the row flush to the clip edge
        // where its focused/hovered border would be cut.
        ui.set_min_height(34.0);
        ui.label(RichText::new(label).color(p.fg));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}

/// A settings row with a help glyph after the label that reveals `help` on hover
/// (as the web UI's ⓘ tooltips did).
fn setting_row_help(
    ui: &mut egui::Ui,
    p: theme::Palette,
    label: &str,
    help: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    if !SETTINGS_FIRST_ROW.with(|f| f.replace(false)) {
        ui.add_space(4.0);
        let (sep, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(sep, 0.0, p.line.gamma_multiply(0.5));
    }
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.label(RichText::new(label).color(p.fg));
        ui.add_space(5.0);
        let resp = ui.add(crate::icons::img("help", 14.0, p.fg_dim).sense(egui::Sense::hover()));
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Help);
        }
        resp.on_hover_text(help);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}

/// A small keycap chip (monospace key name on a rounded inset), as in the web's
/// Shortcuts list. Laid out right-to-left, so callers add keys in reverse.
fn kbd_chip(ui: &mut egui::Ui, p: theme::Palette, label: &str) {
    let font = egui::FontId::new(11.0, egui::FontFamily::Monospace);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), p.fg_dim);
    let w = (galley.size().x + 14.0).max(22.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 22.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 6.0, p.surface_hi);
    ui.painter().rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0, p.line),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        p.fg,
    );
    ui.add_space(5.0);
}

/// An extension row: a browser name + store caption on the left, an "Install"
/// pill on the right. Returns true when the pill is clicked.
fn ext_row(ui: &mut egui::Ui, p: theme::Palette, lang: Lang, name: &str, store: &str) -> bool {
    let mut clicked = false;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(name).color(p.fg));
            ui.label(RichText::new(store).small().color(p.fg_dim));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn = egui::Button::image_and_text(
                crate::icons::img("download", 13.0, p.accent),
                RichText::new(tl(lang, "ext.get")).small().color(p.accent),
            )
            .fill(p.accent.gamma_multiply(0.16))
            .corner_radius(255)
            .min_size(egui::vec2(0.0, 28.0));
            clicked = ui.add(btn).clicked();
        });
    });
    ui.add_space(4.0);
    let (sep, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(sep, 0.0, p.line.gamma_multiply(0.5));
    clicked
}

/// An "About" link row: an accent icon, a label, and a chevron that nudges right
/// on hover. Returns true when clicked.
fn about_link_row(
    ui: &mut egui::Ui,
    p: theme::Palette,
    icon: &str,
    text: RichText,
    bold_tail: Option<&str>,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::click());
    let hov = resp.hovered();
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tcol = if hov { p.accent } else { p.fg };
    let ir = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    crate::icons::img(icon, 16.0, p.accent).paint_at(ui, ir);
    let main = ui.painter().text(
        egui::pos2(rect.left() + 26.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text.text(),
        egui::FontId::proportional(14.0),
        tcol,
    );
    // An emphasized trailing word (e.g. the developer's handle), in semibold.
    if let Some(tail) = bold_tail {
        ui.painter().text(
            egui::pos2(main.right() + 5.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            tail,
            egui::FontId::new(14.0, crate::fonts::semibold()),
            tcol,
        );
    }
    let chev = rect.right() - 14.0 + if hov { 2.0 } else { 0.0 };
    crate::icons::img("chevron", 14.0, p.fg_dim).paint_at(
        ui,
        egui::Rect::from_min_size(
            egui::pos2(chev, rect.center().y - 7.0),
            egui::vec2(14.0, 14.0),
        ),
    );
    // Hairline separator, centered in the inter-row gap (egui adds item_spacing
    // above this rect) so the row's text sits centered between two separators.
    let sep_y = rect.top() - ui.spacing().item_spacing.y / 2.0;
    ui.painter().rect_filled(
        egui::Rect::from_min_size(egui::pos2(rect.left(), sep_y), egui::vec2(w, 1.0)),
        0.0,
        p.line.gamma_multiply(0.5),
    );
    resp.clicked()
}

/// A small inline text link that brightens from dim to full on hover.
fn small_link(ui: &mut egui::Ui, p: theme::Palette, text: &str) -> bool {
    let font = egui::FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), p.fg_dim);
    let (rect, resp) =
        ui.allocate_exact_size(galley.size() + egui::vec2(2.0, 6.0), egui::Sense::click());
    let hov = resp.hovered();
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().text(
        rect.left_center() + egui::vec2(1.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        if hov { p.fg } else { p.fg_dim },
    );
    resp.clicked()
}

/// Render a small subset of Markdown (headings, bullets, paragraphs) as egui
/// labels — enough for the release notes and the legal/licenses text.
fn render_markdown(ui: &mut egui::Ui, p: theme::Palette, body: &str) {
    // Strip the inline markers we don't render as styling (bold/italic/code) so
    // they don't show raw. `**` first, then any remaining single `*` (italic).
    let clean = |s: &str| s.replace("**", "").replace(['*', '`'], "");
    // Soft line breaks inside a paragraph (as GitHub release notes hard-wrap at
    // ~80 cols) are joined into one label, so egui re-wraps to the panel width
    // instead of leaving a ragged gap after every source line. A blank line,
    // heading, bullet or rule flushes the pending paragraph.
    let mut para = String::new();
    let flush = |ui: &mut egui::Ui, para: &mut String| {
        if para.is_empty() {
            return;
        }
        let t = para.trim();
        // A paragraph that is entirely bold reads as emphasis.
        if t.len() > 4 && t.starts_with("**") && t.ends_with("**") {
            ui.label(
                RichText::new(clean(t))
                    .family(crate::fonts::semibold())
                    .color(p.fg),
            );
        } else {
            ui.label(RichText::new(clean(t)).color(p.fg_dim));
        }
        para.clear();
    };
    for line in body.lines() {
        let t = line.trim();
        // Horizontal rule: a line made only of -, _ or * (3 or more).
        let is_rule = t.len() >= 3
            && (t.bytes().all(|c| c == b'-')
                || t.bytes().all(|c| c == b'_')
                || t.bytes().all(|c| c == b'*'));
        if t.is_empty() {
            flush(ui, &mut para);
            ui.add_space(4.0);
        } else if is_rule {
            flush(ui, &mut para);
            ui.add_space(7.0);
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().hline(
                rect.x_range(),
                rect.center().y,
                egui::Stroke::new(1.0, p.line),
            );
            ui.add_space(7.0);
        } else if let Some(h) = t.strip_prefix("## ").or_else(|| t.strip_prefix("### ")) {
            flush(ui, &mut para);
            ui.add_space(6.0);
            ui.label(
                RichText::new(clean(h))
                    .family(crate::fonts::semibold())
                    .color(p.fg),
            );
            ui.add_space(2.0);
        } else if let Some(h) = t.strip_prefix("# ") {
            flush(ui, &mut para);
            ui.add_space(6.0);
            ui.label(
                RichText::new(clean(h))
                    .size(15.0)
                    .family(crate::fonts::semibold())
                    .color(p.fg),
            );
            ui.add_space(2.0);
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush(ui, &mut para);
            ui.label(RichText::new(format!("•  {}", clean(b))).color(p.fg_dim));
        } else {
            // A plain text line: join it onto the pending paragraph.
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(t);
        }
    }
    flush(ui, &mut para);
}

/// A big Gloock number with a small uppercase caption, as in the history header.
fn big_stat(ui: &mut egui::Ui, p: theme::Palette, value: &str, label: &str) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(value)
                .size(28.0)
                .family(crate::fonts::display())
                .color(p.fg),
        );
        ui.label(
            RichText::new(label.to_uppercase())
                .size(10.0)
                .color(p.fg_dim),
        );
    });
}

/// The format label for a history row's badge (file extension, else the kind).
fn badge_label(e: &HistoryEntry) -> String {
    e.filepath
        .as_deref()
        .and_then(|p| std::path::Path::new(p).extension())
        .and_then(|x| x.to_str())
        .map(str::to_uppercase)
        .unwrap_or_else(|| e.kind.to_uppercase())
}

/// Copy a catalogue candidate's fields into the tag panel's editable inputs.
fn tag_fill(tag: &mut Autotag, i: usize) {
    if let Some(c) = tag.candidates.get(i) {
        tag.selected = i as i32;
        tag.title = c.title.clone();
        tag.artist = c.artist.clone();
        tag.album = c.album.clone().unwrap_or_default();
        tag.year = c.year.clone().unwrap_or_default();
        tag.genre = c.genre.clone().unwrap_or_default();
        tag.track_number = c.track_number;
        tag.cover_url = c.cover_url.clone();
    }
}

/// A small violet rounded badge: a media-type icon (video camera / music note)
/// above the format label (e.g. MP4 / MP3), as in the history list.
fn fmt_badge(ui: &mut egui::Ui, p: theme::Palette, label: &str) {
    let is_video = matches!(
        label,
        "MP4" | "MOV" | "MKV" | "WEBM" | "M4V" | "AVI" | "FLV"
    );
    let icon = if is_video { "video" } else { "music" };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 10.0, p.accent.gamma_multiply(0.9));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(4.0))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    child.add_space(3.0);
    child.add(crate::icons::img(icon, 15.0, p.accent_fg));
    child.add_space(2.0);
    child.label(
        RichText::new(label)
            .size(9.0)
            .color(p.accent_fg)
            .family(crate::fonts::semibold()),
    );
}

/// A raised surface card with padding and a hairline border.
/// A flat, de-boxed content block (the v4 look): no border or fill, just a little
/// vertical breathing room. Grouping comes from whitespace, not boxes.
fn card(ui: &mut egui::Ui, _p: theme::Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A labelled dropdown bound to a string from a fixed option list. `id` is a
/// stable salt so the widget keeps its identity when the label is translated.
/// Just the dropdown (no label), for the right slot of a settings row.
/// A human label for a raw selector value (formats upper-cased, qualities as
/// "1080p"/"320 kbps", the special ones translated) — so no combo shows a bare
/// backend token like "best" or "mp4".
fn opt_label(lang: Lang, v: &str) -> String {
    let t =
        |en: &'static str, es: &'static str| (if lang == Lang::En { en } else { es }).to_string();
    match v {
        "" => t("None", "Ninguna"),
        "video" => tl(lang, "kind.video").to_string(),
        "audio" => tl(lang, "kind.audio").to_string(),
        "best" => t("Best available", "Mejor disponible"),
        "off" => t("Off", "Desactivado"),
        "manual" => "Manual".to_string(),
        "auto" => t("Auto", "Automático"),
        "any" => t("Any", "Cualquiera"),
        "remove" => t("Remove", "Eliminar"),
        "mark" => t("Mark as chapters", "Marcar como capítulos"),
        "apple" => "Apple Music".to_string(),
        "deezer" => "Deezer".to_string(),
        "musicbrainz" => "MusicBrainz".to_string(),
        "chrome" => "Chrome".to_string(),
        "firefox" => "Firefox".to_string(),
        "chromium" => "Chromium".to_string(),
        "edge" => "Edge".to_string(),
        "brave" => "Brave".to_string(),
        "mp4" => "MP4".to_string(),
        "mov" => "MOV".to_string(),
        "mkv" => "MKV".to_string(),
        "webm" => "WebM".to_string(),
        "mp3" => "MP3".to_string(),
        "m4a" => "M4A".to_string(),
        "opus" => "Opus".to_string(),
        "flac" => "FLAC".to_string(),
        "wav" => "WAV".to_string(),
        "180_sbs" => "180° SBS".to_string(),
        "180_tb" => "180° TB".to_string(),
        "180_mono" => "180° Mono".to_string(),
        "360_sbs" => "360° SBS".to_string(),
        "360_tb" => "360° TB".to_string(),
        "360_mono" => "360° Mono".to_string(),
        "fisheye190" => "Fisheye 190°".to_string(),
        "fisheye200" => "Fisheye 200°".to_string(),
        "h264" => "H.264".to_string(),
        "h265" => "H.265".to_string(),
        "vp9" => "VP9".to_string(),
        "av1" => "AV1".to_string(),
        "320" | "256" | "192" | "128" => format!("{v} kbps"),
        // Any other bare number is a video height, including non-standard ones
        // (a 576p/1024p social clip) and low ones (144p/240p) — the audio bitrates
        // above are matched first, so this never mislabels one.
        d if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) => format!("{d}p"),
        _ => v.to_string(),
    }
}

/// An advanced-options row: a small uppercase label on the left, controls on
/// the right (the web's "FORMAT / TRIM / …" rows).
fn adv_row(ui: &mut egui::Ui, p: theme::Palette, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        // Fix the row height first so the label centers on the full (combo/input)
        // height instead of being laid out high before the controls grow the row
        // (matches the Cola FORMAT row).
        ui.set_min_height(34.0);
        ui.allocate_ui_with_layout(
            egui::vec2(88.0, 34.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new(label.to_uppercase()).small().color(p.fg_dim));
            },
        );
        ui.add_space(10.0);
        content(ui);
    });
    ui.add_space(10.0);
}

/// A consistent width for Settings dropdowns, so the select column lines up
/// (like the web's fixed-width control column) instead of hugging each label.
const CTRL_COMBO_W: f32 = 168.0;

/// Legal/attribution text shown in the About modals, bundled from the repo root
/// (English is the canonical version, as on the web).
const DISCLAIMER_MD: &str = include_str!("../../docs/DISCLAIMER.md");
const LICENSES_MD: &str = include_str!("../../docs/DEPENDENCIES.md");

/// Filename-template presets as `(yt-dlp value, display label)`, mirroring the web.
/// The `%(autotag...)s` sentinels are renamed to the tagged metadata by the backend.
const TEMPLATE_PRESETS: [(&str, &str); 6] = [
    ("%(title)s", "%(title)s"),
    ("%(uploader)s - %(title)s", "%(uploader)s - %(title)s"),
    ("%(upload_date)s - %(title)s", "%(upload_date)s - %(title)s"),
    ("%(title)s [%(id)s]", "%(title)s [%(id)s]"),
    ("%(autotag)s", "%(artist)s - %(title)s (auto-tag)"),
    ("%(autotag_ta)s", "%(title)s - %(artist)s (auto-tag)"),
];

/// Render a yt-dlp output template as a concrete sample filename for a live preview.
fn template_example(tpl: &str, ext: &str) -> String {
    match tpl {
        "%(autotag)s" => "The Notorious B.I.G. - Big Poppa.mp3".to_string(),
        "%(autotag_ta)s" => "Big Poppa - The Notorious B.I.G..mp3".to_string(),
        _ => {
            let sample = |k: &str| match k {
                "title" => "Big Poppa (Official Music Video)",
                "uploader" => "The Notorious B.I.G.",
                "upload_date" => "20110906",
                "id" => "phaJXp_zMYM",
                "playlist_index" => "01",
                "ext" => "mp3",
                _ => "",
            };
            // Replace each %(key)s token; leave unknown keys as-is.
            let mut out = String::new();
            let mut rest = if tpl.is_empty() { "%(title)s" } else { tpl };
            while let Some(start) = rest.find("%(") {
                out.push_str(&rest[..start]);
                rest = &rest[start..];
                if let Some(end) = rest.find(")s") {
                    let key = &rest[2..end];
                    let v = sample(key);
                    if v.is_empty() {
                        out.push_str(&rest[..end + 2]);
                    } else {
                        out.push_str(v);
                    }
                    rest = &rest[end + 2..];
                } else {
                    break;
                }
            }
            out.push_str(rest);
            format!("{out}.{ext}")
        }
    }
}

/// A text field for a filesystem path with a folder-picker button inside it (right
/// edge), opening the OS directory chooser. Returns true when the button is clicked.
fn path_field(ui: &mut egui::Ui, p: theme::Palette, value: &mut String) -> bool {
    let mut pick = false;
    egui::Frame::new()
        .fill(p.surface_hi)
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                let avail = ui.available_width();
                ui.add_sized(
                    [avail - 26.0, 22.0],
                    egui::TextEdit::singleline(value).frame(egui::Frame::NONE),
                );
                let r =
                    ui.add(crate::icons::img("folder", 18.0, p.fg_dim).sense(egui::Sense::click()));
                if r.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                pick = r.clicked();
            });
        });
    pick
}

/// Make a combo popup's scrollbar invisible (the list still scrolls by wheel),
/// matching the web's borderless selects. Applied per-combo via `popup_style`, so
/// other scroll areas (history, logs, the what's-new modal) keep their scrollbar.
fn hide_combo_scrollbar(style: &mut egui::Style) {
    style.spacing.scroll.dormant_handle_opacity = 0.0;
    style.spacing.scroll.interact_handle_opacity = 0.0;
    style.spacing.scroll.active_handle_opacity = 0.0;
}

/// Run a combo with egui's own 1px border muted, then paint our own border
/// snapped to whole physical pixels and drawn inside the rect. egui's stroke
/// straddles the pixel grid, so at a fractional pixels_per_point (e.g. a 1.15
/// desktop scale × our 1.2 zoom ≈ 1.38) one edge renders blurry/thin and the
/// border looks "cut"; a snapped inside-stroke keeps all four edges crisp.
fn crisp_combo(
    ui: &mut egui::Ui,
    p: theme::Palette,
    show: impl FnOnce(&mut egui::Ui) -> egui::Response,
) {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = egui::Stroke::NONE;
        w.hovered.bg_stroke = egui::Stroke::NONE;
        w.active.bg_stroke = egui::Stroke::NONE;
        w.open.bg_stroke = egui::Stroke::NONE;
        let r = show(ui);
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let ppp = ui.ctx().pixels_per_point();
        let snap = |v: f32| (v * ppp).round() / ppp;
        let rect = egui::Rect::from_min_max(
            egui::pos2(snap(r.rect.min.x), snap(r.rect.min.y)),
            egui::pos2(snap(r.rect.max.x), snap(r.rect.max.y)),
        );
        let col = if r.hovered() || r.has_focus() {
            p.accent
        } else {
            p.line
        };
        ui.painter().rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.0, col),
            egui::StrokeKind::Inside,
        );
    });
}

/// Style a combo's open popup like the web's Select menu: each option highlights
/// with a fill only (selected = accent tint, hovered = a lighter surface) and no
/// 1px outline. An outline's stroke straddles the physical pixel grid at a
/// fractional pixels_per_point and renders one edge thin, so some options looked
/// "cut"; a fill has no edge to cut. Call at the top of a combo's `show_ui`.
fn style_combo_items(ui: &mut egui::Ui) {
    let p = theme::palette(ui.visuals().dark_mode);
    ui.visuals_mut().selection.stroke = egui::Stroke::NONE;
    ui.visuals_mut().selection.bg_fill = p.accent.gamma_multiply(0.15);
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.bg_stroke = egui::Stroke::NONE;
    w.hovered.bg_stroke = egui::Stroke::NONE;
    w.hovered.bg_fill = p.surface_hi;
    w.hovered.weak_bg_fill = p.surface_hi;
    w.active.bg_stroke = egui::Stroke::NONE;
    w.active.bg_fill = p.surface_hi;
    w.active.weak_bg_fill = p.surface_hi;
}

fn combo_bare(ui: &mut egui::Ui, lang: Lang, id: &str, value: &mut String, options: &[&str]) {
    let p = theme::palette(ui.visuals().dark_mode);
    crisp_combo(ui, p, |ui| {
        egui::ComboBox::from_id_salt(id)
            .popup_style(hide_combo_scrollbar.into())
            // Tall enough for every option, so these short lists never scroll
            // (egui's default popup caps at ~200px, which a 6-item list overflows).
            .height((options.len() as f32).mul_add(40.0, 16.0))
            .width(CTRL_COMBO_W)
            .selected_text(opt_label(lang, value))
            .show_ui(ui, |ui| {
                style_combo_items(ui);
                for opt in options {
                    ui.selectable_value(value, opt.to_string(), opt_label(lang, opt));
                }
            })
            .response
    });
}
