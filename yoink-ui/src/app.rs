// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The shared Yoink screen, rendered the same on desktop and mobile.
//!
//! Deliberately eframe-agnostic: it takes an [`egui::Ui`] and a
//! [`DownloadEngine`], so each platform wraps it in its own `eframe::App` while
//! bringing its own eframe feature set. This is the mobile-first shape — a
//! bottom navigation over four screens (Inicio · Cola · Historial · Ajustes),
//! matching the agreed mockup. The real data wiring (history, queue, settings
//! persistence) lands on top of this as the engine grows.

use crate::engine::{DownloadEngine, DownloadRequest, SearchHit, TagResult, VideoInfo};

/// The manual tag panel's state (Android): a history audio entry being re-tagged
/// from the catalogue, with the search box, the candidates, and the editable
/// fields the chosen candidate prefills.
struct TagPanel {
    id: String,
    title: String,
    query: String,
    searched: bool,
    candidates: Vec<TagResult>,
    selected: Option<usize>,
    f_title: String,
    f_artist: String,
    f_album: String,
    f_year: String,
    cover_url: String,
}
use crate::i18n::{tl, Lang};
use egui::{Color32, FontFamily, RichText, Sense};
use std::time::Duration;

/// The main content column is capped at this width (points): phones are
/// narrower so it fills the screen, while landscape and tablets center it so
/// text, controls and the thumbnail don't stretch across the whole display.
const CONTENT_MAX_WIDTH: f32 = 600.0;
/// Horizontal breathing room on both edges of the screen, so the title, input
/// and content don't hug the display edges (matches the desktop's gutter).
const GUTTER: f32 = 18.0;

/// The four bottom-nav destinations. Registro lives inside Ajustes on mobile.
#[derive(PartialEq, Eq, Clone, Copy, Default)]
pub enum Tab {
    #[default]
    Inicio,
    Cola,
    Historial,
    Ajustes,
}

/// What to pull down: a video (with a container) or just the audio track.
#[derive(PartialEq, Eq, Clone, Copy, Default)]
pub enum Kind {
    #[default]
    Video,
    Audio,
}

/// The Theme setting: follow the system, or a fixed light / dark.
#[derive(PartialEq, Eq, Clone, Copy, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Loudness targets offered when "Normalize audio" is on: (LUFS, what it is).
const LOUDNESS_TARGETS: [(i32, &str); 21] = [
    (-5, ""),
    (-6, ""),
    (-7, ""),
    (-8, ""),
    (-9, ""),
    (-10, ""),
    (-11, ""),
    (-12, ""),
    (-13, ""),
    (-14, "Spotify/YouTube"),
    (-15, "Deezer"),
    (-16, "Apple Music"),
    (-17, ""),
    (-18, ""),
    (-19, ""),
    (-20, ""),
    (-21, ""),
    (-22, ""),
    (-23, "EBU R128"),
    (-24, ""),
    (-25, ""),
];

/// UI-only state for the shared screen (no platform types beyond egui's own).
pub struct YoinkApp {
    pub tab: Tab,
    pub url: String,
    pub kind: Kind,
    pub video_quality: String,
    pub container: String,
    /// Preferred video codec label ("H.264", "H.265", "VP9", "AV1", or the
    /// "any" label). Default is H.264 — the most widely playable (Discord,
    /// WhatsApp, old players); the engine prefers it and falls back if absent.
    pub video_codec: String,
    pub audio_format: String,
    pub audio_bitrate: String,
    pub embed_subs: bool,
    pub embed_chapters: bool,
    /// The active UI language (persisted; seeded from the device locale).
    pub lang: Lang,
    /// The language follows the device's (the "System" choice).
    pub lang_system: bool,
    /// The device's language, as the platform reported it.
    device_lang: Lang,
    // Ajustes
    pub theme_mode: ThemeMode,
    /// The theme in force (from `theme_mode`, and the system's for System).
    pub dark: bool,
    pub normalize_audio: bool,
    /// The loudness target for normalized audio, in LUFS.
    pub normalize_lufs: i32,
    pub music_folders: bool,
    pub fetch_lyrics: bool,
    /// Cut SponsorBlock segments (video sponsors / non-music audio parts).
    pub sponsorblock: bool,
    /// Route downloads through the aria2c external downloader (Android only,
    /// opt-in, off by default). Kotlin persists the same flag and restores it at
    /// startup, so no startup push is needed from here.
    pub aria2c: bool,
    /// Auto-detect a copied link (Android only, opt-in, off by default): on
    /// returning to the app, a URL on the clipboard prefills the Inicio bar if
    /// it's empty. Kotlin persists the same flag and restores it at startup.
    pub clipboard_detect: bool,
    pub check_updates: bool,
    /// Let the app post system notifications (a finished download, a new version).
    /// Android backs it with a channel + POST_NOTIFICATIONS; other platforms
    /// ignore it. Kotlin persists the same flag, so no startup push is needed.
    pub notifications: bool,
    /// The language the platform's notification strings were last pushed in, so
    /// they're re-pushed on startup and whenever the UI language changes.
    notif_lang: Option<Lang>,
    /// Mint a YouTube PO token in a WebView to clear the "confirm you're not a
    /// bot" wall (Android only; opt-in, like the desktop's auto mode). The engine
    /// decides whether to act on it.
    pub po_token: bool,
    /// The window height in points, sampled at the top of `ui()` each frame, so
    /// the metadata thumbnail can cap its height to a fraction of the screen
    /// (keeps the options visible in landscape).
    screen_h: f32,
    /// System-bar insets in points, set by the platform wrapper each frame (the
    /// status bar at the top, the gesture/navigation bar at the bottom). Android
    /// fills these from its content rect; desktop and web leave them at 0. Added
    /// to egui's own `safe_area_insets` (which only cover iOS today).
    pub safe_top: f32,
    pub safe_bottom: f32,
    /// Resolved metadata for the current URL (title/uploader/duration), shown as
    /// a card above the options once analysis finishes.
    info: Option<VideoInfo>,
    /// A short message when analysis failed, shown in place of the card.
    info_error: Option<String>,
    /// The current URL's thumbnail, uploaded as a texture once its pixels
    /// arrive from the engine. Cleared whenever the URL changes.
    thumbnail: Option<egui::TextureHandle>,
    /// The brand logo texture (Inicio header), loaded once from the engine.
    logo_tex: Option<egui::TextureHandle>,
    /// True while a metadata request is in flight.
    analyzing: bool,
    /// The last URL we asked the engine to analyze, so each distinct link is
    /// analyzed once rather than on every keystroke.
    last_analyzed: String,
    /// Live-search state (when the bar holds a query, not a URL).
    search_source: String,
    search_hits: Vec<SearchHit>,
    /// The results' thumbnails by hit url, uploaded as they arrive.
    search_thumbs: std::collections::HashMap<String, egui::TextureHandle>,
    /// The search result just picked (its url, what the result already said and
    /// its thumbnail), shown on the card at once while the link is analyzed.
    preview: Option<(String, VideoInfo, Option<egui::TextureHandle>)>,
    /// Historial: the search text, the kind filter (0 all, 1 audio, 2 video), the
    /// entry whose actions are open, the "clear history?" question, and the
    /// thumbnails loaded / asked for so far.
    hist_query: String,
    hist_filter: usize,
    hist_open: Option<String>,
    /// When the history-clear trash was first tapped (two-tap confirm, like the
    /// Cola): a second tap within a few seconds clears, else it disarms.
    hist_clear_armed_at: Option<f64>,
    /// The manual tag panel for a history audio entry, when open (Android).
    tag_panel: Option<TagPanel>,
    /// A pending "¿Etiquetar el audio?" offer (Android), as `(history id, title,
    /// artist)`, shown as a dismissible banner after an Inicio audio download
    /// finishes; tapping it opens the tag panel for that entry.
    tag_offer: Option<(String, String, String)>,
    /// The first-launch onboarding (Android): the current step (0..=4) while it
    /// runs, else None. `onboard_checked` makes the startup pull happen once;
    /// `onboard_notif_chosen` gates leaving the notifications step.
    onboarding: Option<usize>,
    onboard_checked: bool,
    onboard_notif_chosen: bool,
    card_thumbs: std::collections::HashMap<String, egui::TextureHandle>,
    thumbs_asked: std::collections::HashSet<String>,
    /// When the queue's "clear finished" trash was first tapped: the next tap
    /// within a few seconds confirms (so it isn't cleared by one stray tap).
    clear_armed_at: Option<f64>,
    /// Whether the collapsible "advanced options" block on Inicio is open. The
    /// good defaults (best quality, MP4/MP3, H.264) cover the common case, so it
    /// starts closed; not persisted, so every session starts tidy.
    show_advanced: bool,
    /// Optional trim window, as the user typed it ("m:ss", "h:mm:ss" or plain
    /// seconds); empty means no bound on that end. Parsed to seconds for the
    /// request. Android only (yt-dlp `--download-sections`); not persisted.
    trim_start_str: String,
    trim_end_str: String,
    /// The theme the engine was last told about (`theme_changed`).
    told_dark: Option<bool>,
    /// Whether the engine was last told an overlay is open (`set_overlay`), so the
    /// hardware Back button can route to closing it (Android).
    told_overlay: Option<bool>,
    /// When "Add to queue" was last tapped, for its brief confirmation.
    added_at: Option<f64>,
    /// The last query handed to the engine, and the time a pending query was last
    /// edited (to debounce typing before firing a search).
    last_searched: String,
    search_at: Option<f64>,
    searching: bool,
    /// The preferences blob last persisted, so we only re-save when something
    /// actually changed.
    prefs_snapshot: String,
    /// When set, the in-app folder browser is open at this path (Android, to pick
    /// a download folder without launching a system picker — that crashes the
    /// NativeActivity). `None` means the normal screens are shown.
    browse: Option<String>,
    /// When set, the in-app legal reader is open, as `(title i18n key, body)` for
    /// the Terms of Use / open-source licenses, filled from the bundled Markdown
    /// (same text as the desktop's modals). `None` means it's closed.
    legal: Option<(&'static str, &'static str)>,
    /// Pin the shared scroll area to the top on the next frame. The settings list
    /// and the legal reader share one `ScrollArea`, so opening the reader from the
    /// bottom of Settings would otherwise land mid-page; set this when it opens.
    scroll_to_top: bool,
    /// Last vertical offset of the shared scroll area, to notice when the page is
    /// scrolled so an open ComboBox popup can be dismissed (on a touch screen a
    /// scroll doesn't count as the click-outside that would otherwise close it,
    /// so the popup hangs anchored to the top of the page).
    last_scroll_off: f32,
    /// Where a touch press began (position + time), to detect a left/right swipe
    /// that moves between tabs.
    swipe_start: Option<(egui::Pos2, f64)>,
    /// The tab the content transition is currently animating to, and when it
    /// started — for a quick fade + rise whenever the tab changes.
    anim_tab: Tab,
    anim_at: f64,
    /// Fire the update check once per launch (when `check_updates` is on).
    update_checked: bool,
    /// The newer version an update check found (e.g. "5.2.0"), shown as a banner
    /// with an "update" action. `None` when up to date.
    update_version: Option<String>,
    /// The user closed the update toast with its X. Hides it until next launch
    /// (the update is still installable from Ajustes).
    update_dismissed: bool,
    /// Display family for headings, so a theme toggle can re-apply the style.
    /// Desktop passes Gloock; mobile passes its own (Proportional for now).
    heading_family: FontFamily,
}

impl Default for YoinkApp {
    fn default() -> Self {
        Self {
            tab: Tab::Inicio,
            url: String::new(),
            kind: Kind::Video,
            video_quality: "Mejor".into(),
            container: "mp4".into(),
            video_codec: "H.264".into(),
            audio_format: "mp3".into(),
            audio_bitrate: "320 kbps".into(),
            lang: Lang::En,
            lang_system: true,
            device_lang: Lang::En,
            theme_mode: ThemeMode::System,
            normalize_lufs: -14,
            embed_subs: false,
            embed_chapters: true,
            dark: true,
            normalize_audio: false,
            music_folders: true,
            fetch_lyrics: true,
            sponsorblock: false,
            // On by default: aria2c speeds up http/https downloads, is scoped away
            // from fragmented streams, and auto-falls back to the built-in
            // downloader on any failure, so it can only ever help.
            aria2c: true,
            clipboard_detect: false,
            check_updates: true,
            notifications: true,
            notif_lang: None,
            po_token: false,
            screen_h: 0.0,
            safe_top: 0.0,
            safe_bottom: 0.0,
            info: None,
            info_error: None,
            thumbnail: None,
            logo_tex: None,
            analyzing: false,
            last_analyzed: String::new(),
            search_source: "youtube".to_string(),
            search_hits: Vec::new(),
            search_thumbs: std::collections::HashMap::new(),
            preview: None,
            hist_query: String::new(),
            hist_filter: 0,
            hist_open: None,
            hist_clear_armed_at: None,
            tag_panel: None,
            tag_offer: None,
            onboarding: None,
            onboard_checked: false,
            onboard_notif_chosen: false,
            clear_armed_at: None,
            show_advanced: false,
            trim_start_str: String::new(),
            trim_end_str: String::new(),
            card_thumbs: std::collections::HashMap::new(),
            thumbs_asked: std::collections::HashSet::new(),
            told_dark: None,
            told_overlay: None,
            added_at: None,
            last_searched: String::new(),
            search_at: None,
            searching: false,
            prefs_snapshot: String::new(),
            browse: None,
            legal: None,
            scroll_to_top: false,
            last_scroll_off: 0.0,
            swipe_start: None,
            anim_tab: Tab::Inicio,
            anim_at: 0.0,
            update_checked: false,
            update_version: None,
            update_dismissed: false,
            heading_family: FontFamily::Proportional,
        }
    }
}

impl YoinkApp {
    /// Build a screen that re-applies the theme with `heading_family` when the
    /// user toggles dark/light.
    pub fn new(heading_family: FontFamily) -> Self {
        Self {
            heading_family,
            ..Default::default()
        }
    }

    /// Encode the persistable preferences as a stable U+001F-delimited blob.
    fn prefs_blob(&self) -> String {
        let b = |v: bool| if v { "1" } else { "0" };
        [
            match self.theme_mode {
                ThemeMode::System => "s",
                ThemeMode::Dark => "1",
                ThemeMode::Light => "0",
            }
            .to_string(),
            b(self.kind == Kind::Audio).to_string(),
            self.video_quality.clone(),
            self.container.clone(),
            self.audio_format.clone(),
            self.audio_bitrate.clone(),
            b(self.embed_subs).to_string(),
            b(self.embed_chapters).to_string(),
            b(self.normalize_audio).to_string(),
            b(self.music_folders).to_string(),
            b(self.fetch_lyrics).to_string(),
            b(self.check_updates).to_string(),
            if self.lang_system {
                "system"
            } else {
                self.lang.code()
            }
            .to_string(),
            b(self.po_token).to_string(),
            self.normalize_lufs.to_string(),
            b(self.notifications).to_string(),
            b(self.sponsorblock).to_string(),
            b(self.aria2c).to_string(),
            self.video_codec.clone(),
            b(self.clipboard_detect).to_string(),
        ]
        .join("\u{1f}")
    }

    /// Apply a blob produced by [`Self::prefs_blob`]. Missing/short fields keep
    /// their current value, so a format change never corrupts state.
    fn apply_prefs(&mut self, ctx: &egui::Context, blob: &str) {
        let f: Vec<&str> = blob.split('\u{1f}').collect();
        let get = |i: usize| f.get(i).copied().unwrap_or("");
        let bool_at = |i: usize, cur: bool| match get(i) {
            "1" => true,
            "0" => false,
            _ => cur,
        };
        // "1" / "0" were the old dark / light switch; "s" follows the system.
        self.theme_mode = match get(0) {
            "s" => ThemeMode::System,
            "1" => ThemeMode::Dark,
            "0" => ThemeMode::Light,
            _ => self.theme_mode,
        };
        if self.theme_mode != ThemeMode::System {
            self.dark = self.theme_mode == ThemeMode::Dark;
        }
        self.kind = match get(1) {
            "1" => Kind::Audio,
            "0" => Kind::Video,
            _ => self.kind,
        };
        if !get(2).is_empty() {
            self.video_quality = get(2).to_string();
        }
        if !get(3).is_empty() {
            self.container = get(3).to_string();
        }
        if !get(4).is_empty() {
            self.audio_format = get(4).to_string();
        }
        if !get(5).is_empty() {
            self.audio_bitrate = get(5).to_string();
        }
        self.embed_subs = bool_at(6, self.embed_subs);
        self.embed_chapters = bool_at(7, self.embed_chapters);
        self.normalize_audio = bool_at(8, self.normalize_audio);
        self.music_folders = bool_at(9, self.music_folders);
        self.fetch_lyrics = bool_at(10, self.fetch_lyrics);
        self.check_updates = bool_at(11, self.check_updates);
        if get(12) == "system" {
            self.lang_system = true;
            self.lang = self.device_lang;
        } else if let Some(l) = Lang::from_code(get(12)) {
            self.lang_system = false;
            self.lang = l;
        }
        self.po_token = bool_at(13, self.po_token);
        if let Ok(lufs) = get(14).parse::<i32>() {
            if LOUDNESS_TARGETS.iter().any(|(v, _)| *v == lufs) {
                self.normalize_lufs = lufs;
            }
        }
        self.notifications = bool_at(15, self.notifications);
        self.sponsorblock = bool_at(16, self.sponsorblock);
        self.aria2c = bool_at(17, self.aria2c);
        if !get(18).is_empty() {
            self.video_codec = get(18).to_string();
        }
        self.clipboard_detect = bool_at(19, self.clipboard_detect);
        crate::theme::apply(ctx, self.dark, self.heading_family.clone());
    }

    /// Jump to Inicio with a URL handed in from outside the UI — the Android
    /// "Compartir a Yoink" share intent today, and the desktop `yoink://`
    /// deep-link / "Send to Yoink" extension later. It only prefills the field
    /// and surfaces the screen; the user still reviews the options and taps
    /// Descargar, matching the agreed share-sheet mockup.
    pub fn open_shared_url(&mut self, url: impl Into<String>) {
        self.url = url.into();
        self.tab = Tab::Inicio;
    }

    /// Render one frame into the root `Ui` that eframe 0.37 hands to
    /// `eframe::App::ui`. Platform-agnostic: desktop and Android both call this.
    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        // Sample the window height before the panels consume it, for the
        // thumbnail's height cap (see info_card).
        self.screen_h = ui.available_height();
        // Seed the language from the device locale (platform-pushed) before a
        // persisted choice, if any, overrides it below.
        if let Some(code) = engine.take_lang() {
            if let Some(l) = Lang::from_code(&code) {
                self.device_lang = l;
                if self.lang_system {
                    self.lang = l;
                }
            }
        }
        // Restore persisted preferences once (platform-pushed), then persist on
        // any later change — the snapshot makes this a no-op most frames.
        if let Some(blob) = engine.take_prefs() {
            self.apply_prefs(ui.ctx(), &blob);
            self.prefs_snapshot = self.prefs_blob();
        }
        // A link auto-detected on the clipboard (opt-in) prefills the Inicio bar,
        // but only when it's empty, so it never clobbers what you're typing.
        if let Some(u) = engine.take_clipboard() {
            if self.url.trim().is_empty() {
                self.url = u;
                self.tab = Tab::Inicio;
            }
        }
        // Catalogue candidates for the open tag panel.
        if let Some(cands) = engine.take_tag_candidates() {
            if let Some(p) = self.tag_panel.as_mut() {
                p.candidates = cands;
                p.searched = true;
            }
        }
        // A just-finished Inicio audio download offers to be tagged. We never tag
        // automatically; the user taps the banner to open the panel, or dismisses
        // it. A newer offer replaces an older unanswered one.
        if let Some(offer) = engine.take_tag_offer() {
            if self.tag_panel.is_none() {
                self.tag_offer = Some(offer);
            }
        }
        // First-launch onboarding: pulled once, then it drives its own steps.
        if !self.onboard_checked {
            self.onboard_checked = true;
            if engine.take_onboarding() {
                self.onboarding = Some(0);
            }
        }
        // The System theme follows the system's dark mode as it changes.
        if self.theme_mode == ThemeMode::System {
            let dark = engine.system_dark().unwrap_or(true);
            if dark != self.dark {
                self.dark = dark;
                crate::theme::apply(ui.ctx(), self.dark, self.heading_family.clone());
            }
        }
        if self.told_dark != Some(self.dark) {
            self.told_dark = Some(self.dark);
            engine.theme_changed(self.dark);
        }
        let prefs = self.prefs_blob();
        if prefs != self.prefs_snapshot {
            engine.save_prefs(&prefs);
            self.prefs_snapshot = prefs;
        }

        // Check for a newer release once per launch (when enabled); the result
        // shows up as a banner on Inicio.
        // Push the notification strings in the UI's language, so a system
        // notification reads in the user's language (re-pushed on a change).
        if self.notif_lang != Some(self.lang) {
            self.notif_lang = Some(self.lang);
            let blob = [
                tl(self.lang, "notif.download_done"),
                tl(self.lang, "notif.download_failed"),
                tl(self.lang, "notif.update_title"),
                tl(self.lang, "notif.update_body"),
                tl(self.lang, "notif.newyear_title"),
                tl(self.lang, "notif.newyear_body"),
                tl(self.lang, "notif.lunar_title"),
                tl(self.lang, "notif.lunar_body"),
                tl(self.lang, "notif.diwali_title"),
                tl(self.lang, "notif.diwali_body"),
                // Also greet on the Lunar New Year (Chinese 春节 / Korean 설날)…
                if self.lang == Lang::Zh || self.lang == Lang::Ko {
                    "1"
                } else {
                    "0"
                },
                // …and on Diwali (Hindi).
                if self.lang == Lang::Hi { "1" } else { "0" },
                tl(self.lang, "notif.downloading"),
            ]
            .join("\u{1f}");
            engine.set_notification_strings(&blob);
        }
        // Tapping the "new version" notification jumps to the Inicio banner.
        if engine.take_show_update() {
            self.tab = Tab::Inicio;
        }
        if self.check_updates && !self.update_checked {
            self.update_checked = true;
            engine.check_update();
        }
        if self.update_version.is_none() {
            self.update_version = engine.take_update();
        }

        let accent = ui.visuals().hyperlink_color;
        let dim = ui.visuals().weak_text_color();

        // Load the brand logo once (the platform hands over decoded RGBA).
        if self.logo_tex.is_none() {
            if let Some((w, h, rgba)) = engine.take_logo() {
                let (w, h) = (w as usize, h as usize);
                if w > 0 && h > 0 && rgba.len() == w * h * 4 {
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    self.logo_tex = Some(ui.ctx().load_texture(
                        "yoink_logo",
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }

        // On an edge-to-edge platform (Android 15+ targetSdk 35 draws under the
        // status/navigation bars), keep our chrome clear of them. Zero on desktop.
        let insets = ui.ctx().input(|i| i.safe_area_insets()).0;
        let pad_top = insets.top.max(self.safe_top);
        let pad_bottom = insets.bottom.max(self.safe_bottom);

        let side_gutter = GUTTER + insets.left;

        // Hardware Back (Android): close the top-most overlay instead of leaving
        // the app. The platform only routes Back here while an overlay is open
        // (set_overlay below keeps it informed).
        if engine.take_back() {
            if self.browse.is_some() {
                self.browse = None;
            } else if self.tag_panel.is_some() {
                self.tag_panel = None;
            } else if self.legal.is_some() {
                self.legal = None;
            } else if let Some(s) = self.onboarding {
                if s > 0 {
                    self.onboarding = Some(s - 1);
                }
            }
            ui.ctx().request_repaint();
        }
        let has_overlay = self.legal.is_some()
            || self.browse.is_some()
            || self.tag_panel.is_some()
            || self.onboarding.is_some_and(|s| s > 0);
        if self.told_overlay != Some(has_overlay) {
            self.told_overlay = Some(has_overlay);
            engine.set_overlay(has_overlay);
        }

        // First launch: the welcome + permissions flow takes over the whole screen
        // (no tabs, no nav) until the user finishes it.
        if self.onboarding.is_some() {
            self.onboarding_view(ui, engine, pad_top, pad_bottom, side_gutter);
            return;
        }

        // Top bar: the current screen's title in the display face.
        egui::Panel::top("yoink_top")
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(10.0 + pad_top);
                ui.horizontal(|ui| {
                    ui.add_space(side_gutter);
                    // Brand mark on Inicio: the real Yoink logo once it's loaded,
                    // otherwise a drawn eighth note (no font/asset dependency).
                    if self.tab == Tab::Inicio {
                        let sz = 34.0;
                        if let Some(tex) = &self.logo_tex {
                            ui.add(egui::Image::new((tex.id(), egui::vec2(sz, sz))));
                        } else {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(sz, sz), Sense::hover());
                            let p = ui.painter();
                            p.rect_filled(rect, egui::CornerRadius::same(9), accent);
                            let c = rect.center();
                            let w = egui::Color32::WHITE;
                            p.circle_filled(egui::pos2(c.x - 4.0, c.y + 6.0), 4.2, w);
                            p.line_segment(
                                [egui::pos2(c.x, c.y + 6.0), egui::pos2(c.x, c.y - 8.0)],
                                egui::Stroke::new(2.2, w),
                            );
                            p.line_segment(
                                [egui::pos2(c.x, c.y - 8.0), egui::pos2(c.x + 6.0, c.y - 4.0)],
                                egui::Stroke::new(2.2, w),
                            );
                        }
                        ui.add_space(10.0);
                    }
                    // The tag panel takes over the page title with its own name.
                    ui.heading(if self.tag_panel.is_some() {
                        tl(self.lang, "tag.title")
                    } else {
                        match self.tab {
                            Tab::Inicio => "Yoink",
                            Tab::Cola => tl(self.lang, "tab.cola"),
                            Tab::Historial => tl(self.lang, "tab.historial"),
                            Tab::Ajustes => tl(self.lang, "tab.ajustes"),
                        }
                    });
                });
                ui.add_space(8.0);
            });

        // Bottom navigation.
        egui::Panel::bottom("yoink_nav").show(ui, |ui| {
            ui.add_space(6.0);
            let mut next = self.tab;
            let items = [
                (Tab::Inicio, "home", tl(self.lang, "tab.inicio")),
                (Tab::Cola, "queue", tl(self.lang, "tab.cola")),
                (Tab::Historial, "history", tl(self.lang, "tab.historial")),
                (Tab::Ajustes, "settings", tl(self.lang, "tab.ajustes")),
            ];
            ui.columns(items.len(), |cols| {
                for (i, (tab, icon, label)) in items.iter().enumerate() {
                    let selected = self.tab == *tab;
                    cols[i].vertical_centered(|ui| {
                        let color = if selected { accent } else { dim };
                        // The active tab's icon sits in an accent pill, the label
                        // below it; both states share the margin so the row doesn't
                        // jump. The whole column is the tap target.
                        let mut frame =
                            egui::Frame::default().inner_margin(egui::Margin::symmetric(18, 4));
                        if selected {
                            frame = frame
                                .fill(accent.gamma_multiply(0.16))
                                .corner_radius(egui::CornerRadius::same(15));
                        }
                        let r = ui
                            .scope(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                frame.show(ui, |ui| {
                                    ui.add(crate::icons::img(icon, 22.0, color));
                                });
                                ui.label(RichText::new(*label).color(color).size(12.5));
                            })
                            .response
                            .interact(Sense::click());
                        if r.clicked() {
                            next = *tab;
                        }
                    });
                }
            });
            // Tapping a nav destination leaves the tag panel (like a back).
            if next != self.tab {
                self.tag_panel = None;
            }
            self.tab = next;
            ui.add_space(6.0 + pad_bottom);
        });

        // Update toast: a newer release is available. A dismissable card that
        // floats just above the bottom nav (it used to be a banner at the top of
        // Inicio). Tapping "Actualizar" shows live download progress so it never
        // looks like nothing happened.
        if let Some(ver) = self.update_version.clone() {
            if !self.update_dismissed && !has_overlay {
                let pal = crate::theme::palette(self.dark);
                let progress = engine.update_progress();
                egui::Panel::bottom("yoink_update_toast")
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            // Same side gutters + width cap + centering as the
                            // content column, so the card lines up with it.
                            let avail = ui.available_width();
                            let col = (avail - side_gutter * 2.0).clamp(0.0, CONTENT_MAX_WIDTH);
                            let margin = ((avail - col) * 0.5).max(0.0);
                            ui.add_space(margin);
                            ui.allocate_ui(egui::vec2(col, 0.0), |ui| {
                                egui::Frame::new()
                                    .fill(pal.surface_hi)
                                    .stroke(egui::Stroke::new(1.0, pal.accent.gamma_multiply(0.55)))
                                    .corner_radius(egui::CornerRadius::same(14))
                                    .inner_margin(egui::Margin::symmetric(14, 10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        // One row, vertically centered on the tallest
                                        // item (the button), so the icon + text line
                                        // up with it.
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(crate::icons::img(
                                                    "redownload",
                                                    18.0,
                                                    pal.accent,
                                                ));
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} {ver}",
                                                        tl(self.lang, "m.update.available")
                                                    ))
                                                    .color(pal.fg)
                                                    .strong(),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        // Close (X) — far right.
                                                        let x =
                                                            egui::Button::image(crate::icons::img(
                                                                "x", 16.0, pal.fg_dim,
                                                            ))
                                                            .frame(false);
                                                        if ui.add(x).clicked() {
                                                            self.update_dismissed = true;
                                                        }
                                                        ui.add_space(6.0);
                                                        self.update_toast_action(
                                                            ui, &pal, engine, progress,
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    });
                            });
                        });
                        ui.add_space(8.0);
                    });
            }
        }

        // Central content for the active tab, in a centered column capped at a
        // readable width: full width on a phone, centered on landscape/tablets so
        // text lines and the thumbnail don't stretch across the whole screen.
        // Hide the scroll bar: it's a thin line hugging the right edge on a touch
        // screen (you flick to scroll), e.g. once "Opciones avanzadas" is expanded.
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if self.scroll_to_top {
            // Pin to the top for this one frame (e.g. opening the legal reader
            // from the bottom of Settings), then let the user scroll freely.
            scroll = scroll.vertical_scroll_offset(0.0);
            self.scroll_to_top = false;
        }
        // A quick fade + rise whenever the active tab changes, so switching tabs
        // (by swipe or by tapping the nav) feels animated instead of snapping.
        let now = ui.input(|i| i.time);
        if self.tab != self.anim_tab {
            self.anim_tab = self.tab;
            self.anim_at = now;
        }
        let raw = ((now - self.anim_at) / 0.18).clamp(0.0, 1.0) as f32;
        let eased = raw * raw * (3.0 - 2.0 * raw); // smoothstep
        if raw < 1.0 {
            ui.ctx().request_repaint();
        }
        let scroll_out = scroll.show(ui, |ui| {
            ui.add_space(6.0 + (1.0 - eased) * 10.0);
            // A side gutter on phones; centered and width-capped on wide
            // screens so lines and the thumbnail don't stretch edge to edge.
            let avail = ui.available_width();
            let col = (avail - side_gutter * 2.0).clamp(0.0, CONTENT_MAX_WIDTH);
            let margin = ((avail - col) * 0.5).max(0.0);
            ui.scope(|ui| {
                ui.multiply_opacity(eased);
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_max_width(col);
                        if let Some((title_key, body)) = self.legal {
                            self.legal_view(ui, title_key, body);
                        } else if self.browse.is_some() {
                            self.folder_browser(ui, engine);
                        } else if self.tag_panel.is_some() {
                            self.tag_view(ui, engine);
                        } else {
                            self.tag_offer_banner(ui, engine);
                            match self.tab {
                                Tab::Inicio => self.inicio(ui, engine),
                                Tab::Cola => self.cola(ui, engine),
                                Tab::Historial => self.historial(ui, engine),
                                Tab::Ajustes => self.ajustes(ui, engine),
                            }
                        }
                    });
                });
            });
            ui.add_space(12.0);
        });

        // Dismiss an open ComboBox popup (e.g. the language picker) as soon as the
        // page is scrolled, so it doesn't stay pinned to the top while you move
        // through the list — a touch scroll isn't a click-outside, so egui won't
        // close it on its own.
        let off = scroll_out.state.clamped_offset().y;
        if (off - self.last_scroll_off).abs() > 2.0 && egui::Popup::is_any_open(ui.ctx()) {
            egui::Popup::close_all(ui.ctx());
        }
        self.last_scroll_off = off;

        // Swipe left/right to move between tabs (touch). We read the touch Start /
        // End events (which carry explicit positions, so a one-frame fling still
        // has a real delta) and switch on a quick, mostly-horizontal drag past a
        // threshold; taps, vertical scrolls and slow drags are ignored. Disabled
        // while the folder browser or the legal reader is open.
        if self.browse.is_none() && self.legal.is_none() && self.tag_panel.is_none() {
            let mut start_pos = None;
            let mut end_pos = None;
            let time = ui.input(|i| {
                for ev in &i.events {
                    if let egui::Event::Touch { phase, pos, .. } = ev {
                        match phase {
                            egui::TouchPhase::Start => start_pos = Some(*pos),
                            egui::TouchPhase::End => end_pos = Some(*pos),
                            egui::TouchPhase::Cancel => end_pos = None,
                            egui::TouchPhase::Move => {}
                        }
                    }
                }
                i.time
            });
            if let Some(p) = start_pos {
                self.swipe_start = Some((p, time));
            }
            if let (Some(end), Some((start, t0))) = (end_pos, self.swipe_start) {
                let (dx, dy) = (end.x - start.x, end.y - start.y);
                if time - t0 < 0.7 && dx.abs() > 80.0 && dx.abs() > dy.abs() * 1.5 {
                    let tabs = [Tab::Inicio, Tab::Cola, Tab::Historial, Tab::Ajustes];
                    if let Some(idx) = tabs.iter().position(|t| *t == self.tab) {
                        let next = if dx < 0.0 {
                            (idx + 1).min(tabs.len() - 1)
                        } else {
                            idx.saturating_sub(1)
                        };
                        self.tab = tabs[next];
                    }
                }
                self.swipe_start = None;
            }
        }

        // Keep animating only when something is live: the queue's progress, or a
        // metadata analysis on Inicio. Everything else stays idle.
        if self.tab == Tab::Cola || (self.tab == Tab::Inicio && self.analyzing) {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    }

    /// The right-hand control of the update toast: the "Actualizar" button when
    /// idle, or a live status (spinner + percent while downloading, "opening
    /// installer" once handed over, or a retry on failure) while an install runs.
    /// Called inside a right-to-left layout, so widgets are added right to left.
    fn update_toast_action(
        &self,
        ui: &mut egui::Ui,
        pal: &crate::theme::Palette,
        engine: &dyn DownloadEngine,
        progress: Option<i32>,
    ) {
        match progress {
            None => {
                let action = egui::Button::new(
                    RichText::new(tl(self.lang, "m.update.action")).color(pal.accent_fg),
                )
                .fill(pal.accent)
                .corner_radius(egui::CornerRadius::same(8));
                if ui.add(action).clicked() {
                    engine.install_update();
                }
            }
            Some(p) if p < 0 => {
                let retry = egui::Button::new(
                    RichText::new(tl(self.lang, "m.update.retry")).color(pal.accent_fg),
                )
                .fill(pal.accent)
                .corner_radius(egui::CornerRadius::same(8));
                if ui.add(retry).clicked() {
                    engine.install_update();
                }
                ui.add_space(8.0);
                ui.label(RichText::new(tl(self.lang, "m.update.failed")).color(pal.err));
            }
            Some(p) if p >= 100 => {
                ui.label(RichText::new(tl(self.lang, "m.update.installing")).color(pal.fg_dim));
                ui.add_space(6.0);
                ui.add(egui::Spinner::new().size(16.0).color(pal.accent));
            }
            Some(p) => {
                ui.label(
                    RichText::new(format!("{} {p}%", tl(self.lang, "m.update.downloading")))
                        .color(pal.fg_dim),
                );
                ui.add_space(6.0);
                ui.add(egui::Spinner::new().size(16.0).color(pal.accent));
                ui.ctx().request_repaint();
            }
        }
    }

    // ---- Inicio -----------------------------------------------------------

    fn inicio(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        // The link bar: a taller field (easier to hit on a phone) with a paste
        // button beside it that drops the clipboard in, as a share would.
        const BAR_HEIGHT: f32 = 46.0;
        let resp = ui
            .horizontal(|ui| {
                let gap = ui.spacing().item_spacing.x;
                let field_width = (ui.available_width() - BAR_HEIGHT - gap).max(80.0);
                let resp = ui.add_sized(
                    [field_width, BAR_HEIGHT],
                    egui::TextEdit::singleline(&mut self.url)
                        .hint_text(tl(self.lang, "inicio.url_hint"))
                        .font(egui::TextStyle::Body)
                        .margin(egui::Margin::symmetric(12, 0))
                        .align(egui::Align2::LEFT_CENTER),
                );
                let fg = ui.visuals().text_color();
                let paste = ui.add_sized(
                    [BAR_HEIGHT, BAR_HEIGHT],
                    egui::Button::image(crate::icons::img("paste", 20.0, fg)),
                );
                if paste.clicked() {
                    engine.paste_clipboard();
                }
                resp
            })
            .inner;
        ui.add_space(12.0);

        // Fold in any analysis result that finished since the last frame.
        if let Some(result) = engine.take_info() {
            self.analyzing = false;
            match result {
                Ok(info) => {
                    self.info = Some(info);
                    self.info_error = None;
                }
                Err(msg) => {
                    self.info = None;
                    self.info_error = Some(msg);
                }
            }
        }

        let trimmed = self.url.trim().to_string();
        if trimmed.is_empty() {
            self.info = None;
            self.info_error = None;
            self.thumbnail = None;
            self.analyzing = false;
            self.last_analyzed.clear();
            // "Added to the queue" for a few seconds after Add to queue.
            if let Some(at) = self.added_at {
                let now = ui.input(|i| i.time);
                if now - at < 3.0 {
                    let pal = crate::theme::palette(self.dark);
                    egui::Frame::new()
                        .fill(pal.accent.gamma_multiply(0.16))
                        .corner_radius(egui::CornerRadius::same(12))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.add(crate::icons::img("check", 18.0, pal.accent));
                                ui.label(
                                    RichText::new(tl(self.lang, "m.cola.added")).color(pal.fg),
                                );
                            });
                        });
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                } else {
                    self.added_at = None;
                }
            }
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.heading(tl(self.lang, "inicio.empty_title"));
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tl(self.lang, "m.inicio.empty_sub"))
                        .color(ui.visuals().weak_text_color()),
                );
            });
            return;
        }

        let is_url = trimmed.starts_with("http://") || trimmed.starts_with("https://");

        // Search mode: the bar holds a query, not a link. Show a source toggle and
        // a live-results dropdown; picking a result fills the bar with its URL
        // (analyzed next frame). The download options stay hidden until then.
        if !is_url {
            self.search_bar(ui, engine, &trimmed);
            return;
        }

        // Analyze a new link once it looks like a URL and we're not mid-edit, so
        // typing doesn't fire a yt-dlp probe per keystroke. A shared or pasted
        // URL arrives unfocused and triggers right away.
        if is_url && trimmed != self.last_analyzed && !resp.has_focus() {
            self.last_analyzed = trimmed.clone();
            self.info = None;
            self.info_error = None;
            self.thumbnail = None;
            if let Some((url, info, thumb)) = self.preview.take() {
                if url == trimmed {
                    self.info = Some(info);
                    self.thumbnail = thumb;
                }
            }
            self.analyzing = true;
            engine.request_info(&trimmed);
        }

        // Upload the thumbnail's pixels as a texture once they arrive. The engine
        // sends a link's thumbnail after its metadata, so one that comes while a
        // link is still being analyzed is the previous link's and is dropped; the
        // real one replaces a search result's preview.
        if let Some((w, h, rgba)) = engine.take_thumbnail() {
            if !self.analyzing {
                let (w, h) = (w as usize, h as usize);
                if w > 0 && h > 0 && rgba.len() == w * h * 4 {
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    self.thumbnail = Some(ui.ctx().load_texture(
                        "yoink_thumb",
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }

        self.info_card(ui);

        // Vídeo / Audio segmented control: two equal halves across the column.
        let video = self.kind == Kind::Video;
        if let Some(pick_video) = segmented(
            ui,
            video,
            tl(self.lang, "kind.video"),
            tl(self.lang, "kind.audio"),
            self.dark,
        ) {
            self.kind = if pick_video { Kind::Video } else { Kind::Audio };
        }

        // Advanced options sit behind a toggle: the defaults (best quality,
        // MP4 + H.264 video, 320 kbps MP3 audio) suit most downloads, so the
        // common path is just pick Vídeo/Audio and hit Descargar.
        ui.add_space(6.0);
        let chevron = if self.show_advanced {
            "chevron-up"
        } else {
            "chevron-down"
        };
        if ui
            .add_sized(
                egui::vec2(ui.available_width(), 34.0),
                egui::Button::image_and_text(
                    crate::icons::img(chevron, 14.0, ui.visuals().weak_text_color()),
                    RichText::new(tl(self.lang, "inicio.advanced")).size(13.5),
                )
                .frame(false),
            )
            .clicked()
        {
            self.show_advanced = !self.show_advanced;
        }
        if self.show_advanced {
            match self.kind {
                Kind::Video => {
                    combo_row(
                        ui,
                        tl(self.lang, "field.container"),
                        "c",
                        &mut self.container,
                        &["mp4", "mkv", "webm"],
                        true,
                    );
                    // Quality options follow the content's REAL available heights
                    // (so e.g. a TikTok clip never offers 4K); before/without an
                    // analysis they fall back to the common tiers. "Best" (localized)
                    // sits last; the resolution labels are universal.
                    let qbest = tl(self.lang, "quality.best");
                    let mut heights: Vec<u32> = self
                        .info
                        .as_ref()
                        .map(|i| i.video_heights.clone())
                        .unwrap_or_default();
                    if heights.is_empty() {
                        heights = vec![2160, 1440, 1080, 720, 480];
                    }
                    heights.sort_unstable_by(|a, b| b.cmp(a));
                    heights.dedup();
                    let mut qlabels: Vec<String> =
                        heights.iter().map(|h| quality_label(*h)).collect();
                    qlabels.push(qbest.to_string());
                    // Keep the selection valid for this content (a saved "1080p HD"
                    // or an untranslated "Mejor" resets to the current "Best").
                    if !qlabels.iter().any(|o| o == &self.video_quality) {
                        self.video_quality = qbest.to_string();
                    }
                    let qopts: Vec<&str> = qlabels.iter().map(String::as_str).collect();
                    combo_row(
                        ui,
                        tl(self.lang, "field.quality"),
                        "q",
                        &mut self.video_quality,
                        &qopts,
                        false,
                    );
                    // Codec: H.264 by default (plays everywhere); the rest trade
                    // compatibility for size / higher resolutions.
                    combo_row(
                        ui,
                        tl(self.lang, "field.codec"),
                        "vc",
                        &mut self.video_codec,
                        // Not uppercased: "Auto" should read as "Auto", not "AUTO"
                        // (the codec names are already in their canonical casing).
                        &["H.264", "H.265", "VP9", "AV1", "Auto"],
                        false,
                    );
                    // Subtitles and chapters only when the source has them.
                    let (has_subs, has_chapters) = self
                        .info
                        .as_ref()
                        .map_or((false, false), |i| (i.has_subs, i.has_chapters));
                    if has_subs || has_chapters {
                        ui.add_space(6.0);
                    }
                    if has_subs {
                        toggle_row(ui, tl(self.lang, "field.subs"), &mut self.embed_subs);
                    }
                    if has_chapters {
                        toggle_row(
                            ui,
                            tl(self.lang, "field.chapters"),
                            &mut self.embed_chapters,
                        );
                    }
                }
                Kind::Audio => {
                    combo_row(
                        ui,
                        tl(self.lang, "field.format"),
                        "af",
                        &mut self.audio_format,
                        &["mp3", "m4a", "opus", "flac", "wav"],
                        true,
                    );
                    // FLAC/WAV stay selectable, but when the source has no lossless
                    // stream they'd just upscale a lossy one — a note under Formato.
                    if self.info.as_ref().is_some_and(|i| !i.source_lossless) {
                        let pal = crate::theme::palette(self.dark);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(crate::icons::img("circle-help", 13.0, pal.fg_dim));
                            ui.add_space(5.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(tl(self.lang, "inicio.lossless_warn"))
                                        .size(11.5)
                                        .color(pal.fg_dim),
                                )
                                .wrap(),
                            );
                        });
                        ui.add_space(2.0);
                    }
                    combo_row(
                        ui,
                        tl(self.lang, "m.field.bitrate"),
                        "ab",
                        &mut self.audio_bitrate,
                        &["320 kbps", "256 kbps", "192 kbps", "128 kbps"],
                        false,
                    );
                }
            }
            // Trim to a time window (Android only; yt-dlp --download-sections).
            // Both blank = whole file, so it never touches a normal download.
            if cfg!(target_os = "android") {
                ui.add_space(6.0);
                let end_hint = tl(self.lang, "field.trim_end_hint");
                // A plain left-to-right row (label, start, –, end) so the fields
                // read in order; `row` is right-to-left and would reverse them.
                ui.horizontal(|ui| {
                    ui.add_space(2.0);
                    ui.label(RichText::new(tl(self.lang, "field.trim")).size(15.0));
                    let w = 54.0;
                    let right = ui.available_width();
                    ui.add_space((right - (w * 2.0 + 24.0)).max(8.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.trim_start_str)
                            .hint_text("0:00")
                            .desired_width(w),
                    );
                    ui.label("–");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.trim_end_str)
                            .hint_text(end_hint)
                            .desired_width(w),
                    );
                });
            }
        }

        ui.add_space(16.0);
        let accent = ui.visuals().hyperlink_color;
        let full = egui::vec2(ui.available_width(), 44.0);
        let download = ui
            .add_sized(
                full,
                egui::Button::new(
                    RichText::new(tl(self.lang, "action.download"))
                        .color(Color32::WHITE)
                        .strong(),
                )
                .fill(accent),
            )
            .clicked();
        ui.add_space(8.0);
        let enqueue = ui
            .add_sized(
                egui::vec2(ui.available_width(), 42.0),
                egui::Button::new(tl(self.lang, "inicio.add_queue")),
            )
            .clicked();
        // Download goes to Cola to watch it; Add to queue stays here with an
        // empty bar, ready for the next link.
        if download || enqueue {
            let mut req = self.download_request();
            // Only a "Descargar" (Inicio) audio download offers to tag when it
            // finishes; "Añadir a la cola" and video never do, and nothing is
            // ever tagged automatically.
            req.tag_offer = download && req.audio_only;
            engine.start_download(&req);
            // A trim window is specific to this video, not a sticky default like
            // quality/codec, so clear it once the download is on its way.
            self.trim_start_str.clear();
            self.trim_end_str.clear();
            if download {
                self.tab = Tab::Cola;
            } else {
                self.url.clear();
                self.added_at = Some(ui.input(|i| i.time));
            }
        }
    }

    /// The current URL + the chosen options, as the engine's download request.
    fn download_request(&self) -> DownloadRequest<'_> {
        let (trim_start, trim_end) = self.trim_window();
        DownloadRequest {
            url: self.url.trim(),
            audio_only: self.kind == Kind::Audio,
            video_quality: &self.video_quality,
            container: &self.container,
            video_codec: &self.video_codec,
            audio_format: &self.audio_format,
            audio_bitrate: &self.audio_bitrate,
            // A hidden option (the source has none) asks for nothing.
            embed_subs: self.embed_subs && self.info.as_ref().is_some_and(|i| i.has_subs),
            embed_chapters: self.embed_chapters
                && self.info.as_ref().is_some_and(|i| i.has_chapters),
            lyrics: self.fetch_lyrics,
            po_token: self.po_token,
            music_folders: self.music_folders,
            normalize_lufs: self.normalize_audio.then_some(self.normalize_lufs),
            sponsorblock: self.sponsorblock,
            trim_start,
            trim_end,
            // Set by the caller for the "Descargar" (Inicio) button only.
            tag_offer: false,
        }
    }

    /// The validated trim bounds for the request. If both parse but start >= end
    /// the range is empty and yt-dlp would fail the whole download, so drop the
    /// trim and fall back to the full file instead of silently failing.
    fn trim_window(&self) -> (Option<i32>, Option<i32>) {
        let start = Self::parse_time(&self.trim_start_str);
        let end = Self::parse_time(&self.trim_end_str);
        match (start, end) {
            (Some(s), Some(e)) if s >= e => (None, None),
            _ => (start, end),
        }
    }

    /// Parse a user-typed timestamp into whole seconds: plain seconds ("90"),
    /// "m:ss", or "h:mm:ss". Blank or malformed input yields `None` (no bound).
    fn parse_time(s: &str) -> Option<i32> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let mut secs: i32 = 0;
        for part in s.split(':') {
            let n: i32 = part.trim().parse().ok()?;
            if n < 0 {
                return None;
            }
            secs = secs.checked_mul(60)?.checked_add(n)?;
        }
        Some(secs)
    }

    /// Search mode: a YouTube/SoundCloud source toggle, a debounced live search,
    /// and a dropdown of results. Picking one loads its URL into the bar.
    fn search_bar(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine, query: &str) {
        let now = ui.input(|i| i.time);

        // Source toggle, the same control as Video / Audio.
        let prev_source = self.search_source.clone();
        if let Some(youtube) = segmented(
            ui,
            self.search_source == "youtube",
            "YouTube",
            "SoundCloud",
            self.dark,
        ) {
            self.search_source = if youtube { "youtube" } else { "soundcloud" }.to_string();
        }
        if self.search_source != prev_source {
            self.last_searched.clear(); // re-search on the new source
            self.search_hits.clear();
        }

        // Debounce typing, then fire a single search.
        if query != self.last_searched {
            self.last_searched = query.to_string();
            self.search_at = Some(now);
            self.search_hits.clear();
        }
        if let Some(at) = self.search_at {
            if now - at >= 0.35 {
                self.search_at = None;
                self.searching = true;
                engine.search(query, &self.search_source);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
        }
        if let Some(hits) = engine.take_search() {
            self.search_hits = hits;
            self.search_thumbs.clear();
            self.searching = false;
        }
        for (url, w, h, rgba) in engine.take_search_thumbs() {
            // A thumbnail of an older search has no hit to go with any more.
            if self.search_hits.iter().any(|hit| hit.url == url) {
                // Guard the engine's buffer: ColorImage::from_rgba_unmultiplied
                // asserts w*h*4 == len, so a malformed/partial decode would panic
                // and take down the whole UI (same guard as the logo/thumbnail sites).
                let (w, h) = (w as usize, h as usize);
                if w == 0 || h == 0 || rgba.len() != w * h * 4 {
                    continue;
                }
                let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                let tex = ui.ctx().load_texture(
                    format!("yoink-search-{url}"),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                self.search_thumbs.insert(url, tex);
            }
        }

        // Results.
        if self.searching && self.search_hits.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| ui.spinner());
            ui.ctx().request_repaint_after(Duration::from_millis(120));
            return;
        }
        let mut pick = None;
        let pal = crate::theme::palette(self.dark);
        let square = self.search_source == "soundcloud";
        for hit in &self.search_hits {
            let r = egui::Frame::new()
                .fill(pal.surface)
                .stroke(egui::Stroke::new(1.0, pal.line))
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        // The thumbnail (16:9 for YouTube, square cover art for
                        // SoundCloud), a placeholder with a note until it loads.
                        let size = if square {
                            egui::vec2(64.0, 64.0)
                        } else {
                            egui::vec2(112.0, 63.0)
                        };
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        let radius = egui::CornerRadius::same(8);
                        match self.search_thumbs.get(&hit.url) {
                            Some(tex) => paint_cover(ui, tex, rect, radius),
                            None => {
                                ui.painter().rect_filled(rect, radius, pal.surface_hi);
                                crate::icons::img("queue", 22.0, pal.fg_dim).paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        rect.center(),
                                        egui::vec2(22.0, 22.0),
                                    ),
                                );
                            }
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            // The title on at most two lines, cut with an ellipsis.
                            let mut job = egui::text::LayoutJob::simple(
                                hit.title.clone(),
                                egui::FontId::proportional(14.5),
                                pal.fg,
                                ui.available_width(),
                            );
                            job.wrap.max_rows = 2;
                            ui.label(job);
                            if !hit.subtitle.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&hit.subtitle).size(12.5).color(pal.fg_dim),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    });
                })
                .response
                .interact(Sense::click());
            if r.clicked() {
                pick = Some(hit.url.clone());
                self.preview = Some((
                    hit.url.clone(),
                    VideoInfo {
                        title: hit.title.clone(),
                        uploader: hit.subtitle.clone(),
                        ..Default::default()
                    },
                    self.search_thumbs.get(&hit.url).cloned(),
                ));
            }
            ui.add_space(8.0);
        }
        if let Some(url) = pick {
            self.url = url;
            self.last_analyzed.clear();
            self.last_searched.clear();
            self.search_hits.clear();
            self.searching = false;
        } else if !self.searching
            && self.search_hits.is_empty()
            && self.search_at.is_none()
            && query == self.last_searched
        {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tl(self.lang, "m.search.empty"))
                        .color(ui.visuals().weak_text_color()),
                );
            });
        }
    }

    /// The metadata card above the options: the thumbnail (once it arrives) over
    /// a spinner while analyzing, the resolved title + uploader · duration once
    /// ready, or a short error.
    fn info_card(&self, ui: &mut egui::Ui) {
        let has_content = self.analyzing
            || self.info.is_some()
            || self.info_error.is_some()
            || self.thumbnail.is_some();
        if !has_content {
            return;
        }
        // A raised card: the thumbnail across its top with the runtime in a
        // badge over the corner, then the title and the channel below.
        const RADIUS: u8 = 14;
        let pal = crate::theme::palette(self.dark);
        let duration = self
            .info
            .as_ref()
            .map(|i| i.duration.as_str())
            .unwrap_or("");
        egui::Frame::new()
            .fill(pal.surface)
            .stroke(egui::Stroke::new(1.0, pal.line))
            .corner_radius(egui::CornerRadius::same(RADIUS))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;

                if let Some(tex) = &self.thumbnail {
                    let avail = ui.available_width();
                    let size = tex.size_vec2();
                    let aspect = if size.x > 0.0 {
                        size.y / size.x
                    } else {
                        9.0 / 16.0
                    };
                    // Cap the height to a fraction of the window so a short or
                    // landscape layout keeps the options visible; a capped image
                    // sits centred on a dark band of the full width.
                    let max_h = if self.screen_h > 0.0 {
                        (self.screen_h * 0.3).clamp(130.0, 280.0)
                    } else {
                        260.0
                    };
                    let h = (avail * aspect).min(max_h);
                    let w = h / aspect;
                    let (band, _) = ui.allocate_exact_size(egui::vec2(avail, h), Sense::hover());
                    let top = egui::CornerRadius {
                        nw: RADIUS - 1,
                        ne: RADIUS - 1,
                        sw: 0,
                        se: 0,
                    };
                    if w < avail - 0.5 {
                        ui.painter().rect_filled(band, top, Color32::BLACK);
                    }
                    let img = egui::Rect::from_center_size(band.center(), egui::vec2(w, h));
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), img.size()))
                        .corner_radius(if w < avail - 0.5 {
                            egui::CornerRadius::ZERO
                        } else {
                            top
                        })
                        .paint_at(ui, img);
                    if !duration.is_empty() {
                        let p = ui.painter();
                        let galley = p.layout_no_wrap(
                            duration.to_string(),
                            egui::FontId::proportional(12.5),
                            Color32::WHITE,
                        );
                        let pad = egui::vec2(7.0, 3.0);
                        let badge = egui::Rect::from_min_size(
                            band.right_bottom() - galley.size() - pad * 2.0 - egui::vec2(8.0, 8.0),
                            galley.size() + pad * 2.0,
                        );
                        p.rect_filled(
                            badge,
                            egui::CornerRadius::same(6),
                            Color32::from_black_alpha(190),
                        );
                        p.galley(badge.min + pad, galley, Color32::WHITE);
                    }
                }

                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(info) = &self.info {
                            let title = if info.title.is_empty() {
                                tl(self.lang, "m.inicio.ready")
                            } else {
                                &info.title
                            };
                            ui.label(RichText::new(title).strong().size(16.0).color(pal.fg));
                            // The runtime rides on the thumbnail; without one it
                            // joins the channel line. A playlist's entry count
                            // arrives as a ":entries:N" code to localize here.
                            let uploader = match info.uploader.strip_prefix(":entries:") {
                                Some(n) => format!("{n} {}", tl(self.lang, "info.videos")),
                                None => info.uploader.clone(),
                            };
                            let meta = if self.thumbnail.is_some() || info.duration.is_empty() {
                                uploader.clone()
                            } else if uploader.is_empty() {
                                info.duration.clone()
                            } else {
                                format!("{} · {}", uploader, info.duration)
                            };
                            if !meta.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new(meta).size(13.5).color(pal.fg_dim));
                            }
                            if self.analyzing {
                                ui.add_space(8.0);
                            }
                        }
                        if self.analyzing {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(tl(self.lang, "inicio.analyzing"))
                                        .color(pal.fg_dim),
                                );
                            });
                        } else if let Some(err) = &self.info_error {
                            ui.label(RichText::new(self.err_text(err)).color(pal.err));
                        }
                    });
            });
        ui.add_space(14.0);
    }

    // ---- Cola -------------------------------------------------------------

    fn cola(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        use crate::engine::QueueState as S;
        let items = engine.queue();
        let pal = crate::theme::palette(self.dark);
        self.take_card_thumbs(ui, engine);
        if items.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.add(crate::icons::img("queue", 40.0, pal.fg_dim));
                ui.add_space(12.0);
                ui.label(
                    RichText::new(tl(self.lang, "cola.empty"))
                        .size(16.0)
                        .color(pal.fg),
                );
                ui.add_space(4.0);
                ui.label(RichText::new(tl(self.lang, "m.cola.empty_sub")).color(pal.fg_dim));
            });
            return;
        }
        // Keep the progress moving while anything runs.
        if items.iter().any(|i| !i.state.finished()) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }

        // Summary: running · waiting · done, and clear the finished ones.
        let running = items
            .iter()
            .filter(|i| matches!(i.state, S::Running | S::Processing))
            .count();
        let waiting = items.iter().filter(|i| i.state == S::Queued).count();
        let done = items.iter().filter(|i| i.state == S::Done).count();
        let finished = items.iter().filter(|i| i.state.finished()).count();
        let mut parts = Vec::new();
        if running > 0 {
            parts.push(format!(
                "{running} {}",
                tl(self.lang, "cola.running").to_lowercase()
            ));
        }
        if waiting > 0 {
            parts.push(format!("{waiting} {}", tl(self.lang, "cola.queued")));
        }
        if done > 0 {
            parts.push(format!("{done} {}", tl(self.lang, "cola.completed_n")));
        }
        for (state, key) in [
            (S::Failed, "m.cola.failed"),
            (S::Canceled, "m.cola.canceled"),
        ] {
            let n = items.iter().filter(|i| i.state == state).count();
            if n > 0 {
                parts.push(format!("{n} {}", tl(self.lang, key).to_lowercase()));
            }
        }
        let status = parts.join(" · ");
        // A compact trash icon pinned to the right clears the finished ones; the
        // status fills the rest and truncates, so a wide button no longer covers
        // "N ha fallado" on a narrow screen.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if finished > 0 {
                    // Two-tap confirm: the first tap arms (the trash turns red —
                    // a cue that shows on touch, where there's no hover tooltip),
                    // a second tap within a few seconds clears, and it disarms on
                    // its own after that so a stray tap can't wipe the list.
                    let now = ui.input(|i| i.time);
                    let armed = self.clear_armed_at.is_some_and(|t| now - t < 3.0);
                    let color = if armed { pal.err } else { pal.fg_dim };
                    let tip = tl(
                        self.lang,
                        if armed {
                            "cola.clear_confirm"
                        } else {
                            "cola.clear_done"
                        },
                    );
                    let r = ui
                        .add(
                            egui::Button::image(crate::icons::img("trash", 18.0, color))
                                .frame(false)
                                .min_size(egui::vec2(34.0, 30.0)),
                        )
                        .on_hover_text(tip);
                    if r.clicked() {
                        if armed {
                            engine.queue_clear_finished();
                            self.clear_armed_at = None;
                        } else {
                            self.clear_armed_at = Some(now);
                        }
                    }
                    if armed {
                        // Re-evaluate the arm timeout even without other input.
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(400));
                    }
                    ui.add_space(6.0);
                }
                let avail = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(avail, 30.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(status).size(13.0).color(pal.fg_dim))
                                .truncate(),
                        );
                    },
                );
            },
        );
        ui.add_space(10.0);

        for item in &items {
            egui::Frame::new()
                .fill(pal.surface)
                .stroke(egui::Stroke::new(1.0, pal.line))
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.horizontal(|ui| {
                        // Thumbnail, or the kind's icon until it loads.
                        let size = egui::vec2(80.0, 45.0);
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        let radius = egui::CornerRadius::same(8);
                        let key = format!("q:{}", item.id);
                        if let Some(tex) = self.card_thumbs.get(&key) {
                            paint_cover(ui, tex, rect, radius);
                        } else {
                            ui.painter().rect_filled(rect, radius, pal.surface_hi);
                            let icon = if item.audio { "music" } else { "video" };
                            crate::icons::img(icon, 20.0, pal.fg_dim).paint_at(
                                ui,
                                egui::Rect::from_center_size(rect.center(), egui::vec2(20.0, 20.0)),
                            );
                            if item.has_thumb
                                && ui.is_rect_visible(rect)
                                && self.thumbs_asked.insert(key.clone())
                            {
                                engine.request_thumb(&key);
                            }
                        }
                        // A small format badge (MP3, MP4…) in the thumbnail's
                        // bottom-right corner, over whatever's behind it.
                        if !item.format.is_empty() {
                            let galley = ui.painter().layout_no_wrap(
                                item.format.to_uppercase(),
                                egui::FontId::proportional(9.5),
                                Color32::WHITE,
                            );
                            let pad = egui::vec2(5.0, 2.0);
                            let bsize = galley.size() + pad * 2.0;
                            let bmin = rect.right_bottom() - bsize - egui::vec2(3.0, 3.0);
                            ui.painter().rect_filled(
                                egui::Rect::from_min_size(bmin, bsize),
                                egui::CornerRadius::same(4),
                                Color32::from_black_alpha(190),
                            );
                            ui.painter().galley(bmin + pad, galley, Color32::WHITE);
                        }
                        ui.add_space(4.0);
                        // The card's one action, on the right: cancel while it's
                        // going, retry / remove once it's over.
                        let action_w = 34.0;
                        let text_w = (ui.available_width() - action_w - 8.0).max(60.0);
                        ui.vertical(|ui| {
                            ui.set_width(text_w);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            let mut job = egui::text::LayoutJob::simple(
                                item.title.clone(),
                                egui::FontId::proportional(14.5),
                                pal.fg,
                                text_w,
                            );
                            job.wrap.max_rows = 2;
                            ui.label(job);
                            let (status, color) = self.queue_status(item, &pal);
                            ui.add(
                                egui::Label::new(RichText::new(status).size(12.5).color(color))
                                    .truncate(),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let icon_btn = |ui: &mut egui::Ui, icon: &str, color: Color32| {
                                ui.add(
                                    egui::Button::image(crate::icons::img(icon, 18.0, color))
                                        .frame(false)
                                        .min_size(egui::vec2(action_w, action_w)),
                                )
                                .clicked()
                            };
                            match item.state {
                                S::Queued | S::Running | S::Processing => {
                                    if icon_btn(ui, "x", pal.fg_dim) {
                                        engine.queue_cancel(&item.id);
                                    }
                                }
                                S::Failed | S::Canceled if item.can_retry => {
                                    if icon_btn(ui, "redownload", pal.accent) {
                                        engine.queue_retry(&item.id);
                                    }
                                }
                                _ => {
                                    if icon_btn(ui, "x", pal.fg_dim) {
                                        engine.queue_remove(&item.id);
                                    }
                                }
                            }
                        });
                    });
                    // A slim progress bar under a running / processing download.
                    if matches!(item.state, S::Running | S::Processing) {
                        ui.add_space(8.0);
                        let (bar, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 5.0),
                            Sense::hover(),
                        );
                        let p = ui.painter();
                        p.rect_filled(bar, egui::CornerRadius::same(3), pal.surface_hi);
                        let indeterminate = item.state == S::Processing
                            || (item.percent <= 0 && item.size.is_empty());
                        if indeterminate {
                            // The sweep is an animation, so drive it at the
                            // display's refresh rate while it's on screen —
                            // otherwise the queue's 250ms poll cadence makes it
                            // stutter at ~4 fps. Only runs while a bar is visible.
                            ui.ctx().request_repaint();
                            // A short segment sweeping across.
                            let t = ui.input(|i| i.time) as f32;
                            let w = bar.width() * 0.3;
                            let x = bar.min.x + (t * 0.6).fract() * (bar.width() + w) - w;
                            let seg = egui::Rect::from_min_max(
                                egui::pos2(x.max(bar.min.x), bar.min.y),
                                egui::pos2((x + w).min(bar.max.x), bar.max.y),
                            );
                            p.rect_filled(seg, egui::CornerRadius::same(3), pal.accent);
                        } else {
                            let frac = (item.percent as f32 / 100.0).clamp(0.0, 1.0);
                            let fill = egui::Rect::from_min_size(
                                bar.min,
                                egui::vec2(bar.width() * frac, bar.height()),
                            );
                            p.rect_filled(fill, egui::CornerRadius::same(3), pal.accent);
                        }
                    }
                });
            ui.add_space(8.0);
        }
    }

    /// Localize an engine failure code (":err_*") to the UI language; any other
    /// string (e.g. yt-dlp's own English message) passes through unchanged.
    fn err_text(&self, detail: &str) -> String {
        match detail {
            ":err_url" => tl(self.lang, "err.url"),
            ":err_not_ready" => tl(self.lang, "err.not_ready"),
            ":err_music" => tl(self.lang, "err.music"),
            ":err_no_match" => tl(self.lang, "err.no_match"),
            ":err_analyze" => tl(self.lang, "err.analyze"),
            other => other,
        }
        .to_string()
    }

    /// A queue item's status line and its colour.
    fn queue_status(
        &self,
        item: &crate::engine::QueueItem,
        pal: &crate::theme::Palette,
    ) -> (String, Color32) {
        use crate::engine::QueueState as S;
        let step = |code: &str| -> Option<&str> {
            Some(match code {
                ":resolve" => tl(self.lang, "cola.resolving"),
                ":source" => tl(self.lang, "m.cola.source"),
                ":normalize" => tl(self.lang, "m.cola.normalizing"),
                ":tag" => tl(self.lang, "m.cola.tagging"),
                _ => return None,
            })
        };
        match item.state {
            S::Queued => (tl(self.lang, "cola.pending").to_string(), pal.fg_dim),
            S::Running => {
                if let Some(s) = step(&item.detail) {
                    return (s.to_string(), pal.fg_dim);
                }
                if item.size.is_empty() {
                    return (tl(self.lang, "progress.preparing").to_string(), pal.fg_dim);
                }
                let mut parts = vec![format!("{}%", item.percent), item.size.clone()];
                if !item.speed.is_empty() {
                    parts.push(item.speed.clone());
                }
                if !item.eta.is_empty() {
                    parts.push(item.eta.trim_start_matches("00:").to_string());
                }
                (parts.join(" · "), pal.fg_dim)
            }
            S::Processing => (
                step(&item.detail)
                    .unwrap_or(tl(self.lang, "progress.processing"))
                    .to_string(),
                pal.fg_dim,
            ),
            S::Done => (tl(self.lang, "inicio.downloaded").to_string(), pal.ok),
            S::Failed => (
                if item.detail.is_empty() {
                    tl(self.lang, "m.cola.failed").to_string()
                } else {
                    self.err_text(&item.detail)
                },
                pal.err,
            ),
            S::Canceled => (tl(self.lang, "m.cola.canceled").to_string(), pal.fg_dim),
        }
    }

    /// Upload the card thumbnails (history and queue) that arrived.
    fn take_card_thumbs(&mut self, ui: &egui::Ui, engine: &dyn DownloadEngine) {
        for (key, w, h, rgba) in engine.take_thumbs() {
            // Guard the engine's buffer (see the search-thumb site): a mismatched
            // w*h*4 vs len would panic egui and crash the UI.
            let (w, h) = (w as usize, h as usize);
            if w == 0 || h == 0 || rgba.len() != w * h * 4 {
                continue;
            }
            let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let tex = ui.ctx().load_texture(
                format!("yoink-card-{key}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.card_thumbs.insert(key, tex);
        }
    }

    // ---- Historial --------------------------------------------------------

    fn historial(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let entries = engine.history();
        let pal = crate::theme::palette(self.dark);
        self.take_card_thumbs(ui, engine);
        if entries.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.add(crate::icons::img("history", 40.0, pal.fg_dim));
                ui.add_space(12.0);
                ui.label(
                    RichText::new(tl(self.lang, "hist.empty"))
                        .size(16.0)
                        .color(pal.fg),
                );
                ui.add_space(4.0);
                ui.label(RichText::new(tl(self.lang, "m.hist.empty_sub")).color(pal.fg_dim));
            });
            return;
        }

        // Search + count / clear.
        ui.add_sized(
            [ui.available_width(), 42.0],
            egui::TextEdit::singleline(&mut self.hist_query)
                .hint_text(tl(self.lang, "hist.search"))
                .margin(egui::Margin::symmetric(12, 0))
                .align(egui::Align2::LEFT_CENTER),
        );
        ui.add_space(10.0);
        let labels = [
            tl(self.lang, "music.all"),
            tl(self.lang, "kind.audio"),
            tl(self.lang, "kind.video"),
        ];
        let width = ui.available_width();
        if let Some(i) = segmented_n(ui, width, 38.0, self.hist_filter, &labels, self.dark) {
            self.hist_filter = i;
        }
        ui.add_space(8.0);
        // A compact trash icon pinned to the right empties the history; the count
        // fills the rest and truncates, so the confirm never overlaps it (the old
        // inline "¿Vaciar historial?" row drew on top of the count). Two-tap, like
        // the Cola: the first tap arms (the trash turns red), a second within a few
        // seconds clears, and it disarms on its own so a stray tap can't wipe it.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if !entries.is_empty() {
                    let now = ui.input(|i| i.time);
                    let armed = self.hist_clear_armed_at.is_some_and(|t| now - t < 3.0);
                    let color = if armed { pal.err } else { pal.fg_dim };
                    let tip = tl(
                        self.lang,
                        if armed {
                            "hist.clear_confirm"
                        } else {
                            "action.clear"
                        },
                    );
                    let r = ui
                        .add(
                            egui::Button::image(crate::icons::img("trash", 18.0, color))
                                .frame(false)
                                .min_size(egui::vec2(34.0, 30.0)),
                        )
                        .on_hover_text(tip);
                    if r.clicked() {
                        if armed {
                            engine.history_clear();
                            self.hist_clear_armed_at = None;
                            self.hist_open = None;
                        } else {
                            self.hist_clear_armed_at = Some(now);
                        }
                    }
                    if armed {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(400));
                    }
                    ui.add_space(6.0);
                }
                let avail = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(avail, 30.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {}",
                                entries.len(),
                                tl(self.lang, "hist.downloads")
                            ))
                            .size(13.0)
                            .color(pal.fg_dim),
                        );
                    },
                );
            },
        );
        ui.add_space(6.0);

        let query = self.hist_query.trim().to_lowercase();
        let shown: Vec<&crate::engine::HistoryEntry> = entries
            .iter()
            .filter(|e| match self.hist_filter {
                1 => e.audio,
                2 => !e.audio,
                _ => true,
            })
            .filter(|e| {
                query.is_empty()
                    || e.title.to_lowercase().contains(&query)
                    || e.uploader.to_lowercase().contains(&query)
            })
            .collect();
        if shown.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tl(self.lang, "m.hist.no_match")).color(pal.fg_dim));
            });
            return;
        }

        // Grouped by when: today, yesterday, this week, earlier.
        let group = |d: i32| match d {
            0 => 0,
            1 => 1,
            2..=6 => 2,
            _ => 3,
        };
        let mut last_group = None;
        let mut redownload = None;
        let mut open_tag: Option<(String, String, String)> = None;
        for e in shown {
            let g = group(e.days_ago);
            if last_group != Some(g) {
                last_group = Some(g);
                let head = match g {
                    0 => tl(self.lang, "m.hist.today"),
                    1 => tl(self.lang, "m.hist.yesterday"),
                    2 => tl(self.lang, "hist.thisweek"),
                    _ => tl(self.lang, "m.hist.older"),
                };
                section(ui, &head.to_uppercase());
            }
            let open = self.hist_open.as_deref() == Some(e.id.as_str());
            // The card senses taps below its actions (UiBuilder::sense), so a tap
            // anywhere but on an action opens / closes it.
            let card = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
                egui::Frame::new()
                    .fill(pal.surface)
                    .stroke(egui::Stroke::new(
                        1.0,
                        if open {
                            pal.accent.gamma_multiply(0.6)
                        } else {
                            pal.line
                        },
                    ))
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // Text here isn't selectable, so a tap reaches the card.
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.horizontal(|ui| {
                            // The thumbnail, asked for once it scrolls into view; the
                            // kind's icon until it arrives (or when there is none).
                            let size = egui::vec2(96.0, 54.0);
                            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                            let radius = egui::CornerRadius::same(8);
                            let key = format!("h:{}", e.id);
                            if let Some(tex) = self.card_thumbs.get(&key) {
                                paint_cover(ui, tex, rect, radius);
                            } else {
                                ui.painter().rect_filled(rect, radius, pal.surface_hi);
                                // An entry from before kinds were recorded gets neither.
                                let icon = if e.url.is_empty() {
                                    "history"
                                } else if e.audio {
                                    "music"
                                } else {
                                    "video"
                                };
                                crate::icons::img(icon, 22.0, pal.fg_dim).paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        rect.center(),
                                        egui::vec2(22.0, 22.0),
                                    ),
                                );
                                if e.has_thumb
                                    && ui.is_rect_visible(rect)
                                    && self.thumbs_asked.insert(key.clone())
                                {
                                    engine.request_thumb(&key);
                                }
                            }
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                let mut job = egui::text::LayoutJob::simple(
                                    e.title.clone(),
                                    egui::FontId::proportional(14.5),
                                    pal.fg,
                                    ui.available_width(),
                                );
                                job.wrap.max_rows = 2;
                                ui.label(job);
                                let mut meta: Vec<String> = Vec::new();
                                if !e.uploader.is_empty() {
                                    meta.push(e.uploader.clone());
                                }
                                if !e.format.is_empty() {
                                    meta.push(e.format.to_uppercase());
                                }
                                if e.size > 0 {
                                    meta.push(human_size(e.size));
                                }
                                if !meta.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(meta.join(" · "))
                                                .size(12.5)
                                                .color(pal.fg_dim),
                                        )
                                        .truncate(),
                                    );
                                }
                                if !e.file_exists && !e.url.is_empty() {
                                    ui.label(
                                        RichText::new(tl(self.lang, "m.hist.missing"))
                                            .size(12.0)
                                            .color(pal.err),
                                    );
                                } else if !e.when.is_empty() {
                                    ui.label(RichText::new(&e.when).size(12.0).color(pal.fg_dim));
                                }
                            });
                        });
                        if open {
                            ui.add_space(8.0);
                            // Audio entries get a 5th action: re-run the catalogue
                            // auto-tag (the download-time one is silent and only fires
                            // on a music match, so this is the manual retry).
                            let ncols = if e.audio { 5 } else { 4 };
                            ui.columns(ncols, |cols| {
                                let act =
                                    |ui: &mut egui::Ui, icon: &str, text: &str, enabled: bool| {
                                        ui.vertical_centered(|ui| {
                                            let color = if enabled { pal.fg } else { pal.line };
                                            let r = ui
                                                .scope(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 2.0;
                                                    ui.add(crate::icons::img(icon, 20.0, color));
                                                    ui.label(
                                                        RichText::new(text).size(12.0).color(color),
                                                    );
                                                })
                                                .response
                                                .interact(Sense::click());
                                            enabled && r.clicked()
                                        })
                                        .inner
                                    };
                                if act(
                                    &mut cols[0],
                                    "play",
                                    tl(self.lang, "action.open"),
                                    e.file_exists,
                                ) {
                                    engine.history_open(&e.id);
                                }
                                if act(
                                    &mut cols[1],
                                    "share",
                                    tl(self.lang, "m.hist.share"),
                                    e.file_exists,
                                ) {
                                    engine.history_share(&e.id);
                                }
                                if act(
                                    &mut cols[2],
                                    "redownload",
                                    tl(self.lang, "m.hist.again"),
                                    !e.url.is_empty(),
                                ) {
                                    redownload = Some(e.url.clone());
                                }
                                if e.audio
                                    && act(
                                        &mut cols[3],
                                        "tag",
                                        tl(self.lang, "hist.autotag"),
                                        e.file_exists,
                                    )
                                {
                                    open_tag =
                                        Some((e.id.clone(), e.title.clone(), e.uploader.clone()));
                                }
                                if act(
                                    &mut cols[ncols - 1],
                                    "trash",
                                    tl(self.lang, "cola.remove"),
                                    true,
                                ) {
                                    engine.history_remove(&e.id);
                                }
                            });
                        }
                    });
            });
            if card.response.clicked() {
                self.hist_open = if open { None } else { Some(e.id.clone()) };
            }
            ui.add_space(8.0);
        }
        if let Some(url) = redownload {
            self.open_shared_url(url);
            self.hist_open = None;
        }
        if let Some((id, title, artist)) = open_tag {
            self.open_tag_panel(engine, id, title, artist);
            self.hist_open = None;
        }
    }

    /// Open the interactive tag panel for an audio entry, prefilling the search
    /// with "Artist - Title" (just the title when the artist is unknown) and
    /// kicking off the catalogue lookup at once. Shared by the Historial re-tag
    /// action and the post-download "¿Etiquetar?" offer.
    fn open_tag_panel(
        &mut self,
        engine: &dyn DownloadEngine,
        id: String,
        title: String,
        artist: String,
    ) {
        let query = if artist.is_empty() {
            title.clone()
        } else {
            format!("{artist} - {title}")
        };
        engine.tag_search(&id, &query);
        self.tag_panel = Some(TagPanel {
            id,
            title,
            query,
            searched: false,
            candidates: Vec::new(),
            selected: None,
            f_title: String::new(),
            f_artist: String::new(),
            f_album: String::new(),
            f_year: String::new(),
            cover_url: String::new(),
        });
    }

    /// The dismissible "¿Etiquetar el audio?" prompt shown at the top of the
    /// content after an Inicio audio download finishes (Android). "Etiquetar"
    /// opens the tag panel for that entry; "Ahora no" dismisses it. Nothing is
    /// ever tagged unless the user opts in here.
    fn tag_offer_banner(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let Some((id, title, artist)) = self.tag_offer.clone() else {
            return;
        };
        let pal = crate::theme::palette(self.dark);
        egui::Frame::new()
            .fill(pal.accent.gamma_multiply(0.16))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(crate::icons::img("tag", 18.0, pal.accent));
                    ui.label(
                        RichText::new(tl(self.lang, "tag.offer_q"))
                            .color(pal.fg)
                            .strong(),
                    );
                });
                if !title.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(&title).color(pal.fg_dim));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let tag = ui.add(
                        egui::Button::new(
                            RichText::new(tl(self.lang, "tag.offer_yes")).color(pal.accent_fg),
                        )
                        .fill(pal.accent)
                        .corner_radius(egui::CornerRadius::same(8)),
                    );
                    let dismiss = ui.add(egui::Button::new(RichText::new(tl(
                        self.lang,
                        "tag.offer_no",
                    ))));
                    if tag.clicked() {
                        self.tag_offer = None;
                        self.open_tag_panel(engine, id, title, artist);
                    } else if dismiss.clicked() {
                        self.tag_offer = None;
                    }
                });
            });
        ui.add_space(12.0);
    }

    // ---- Manual tag panel (Android) ---------------------------------------

    /// The interactive re-tag panel for a history audio entry: a manual search,
    /// a list of catalogue candidates (cover + artist/title/album/year), and the
    /// chosen candidate's editable fields, applied to the file on "Aplicar".
    fn tag_view(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        // Pick up any covers that finished loading (requested below, by URL key).
        self.take_card_thumbs(ui, engine);
        let pal = crate::theme::palette(self.dark);
        let mut panel = match self.tag_panel.take() {
            Some(p) => p,
            None => return,
        };
        let mut close = false;

        // A close button + the entry being tagged (the page title above already
        // reads "Etiquetar audio", so no heading is repeated here).
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::image(crate::icons::img("x", 16.0, pal.fg_dim)).frame(false))
                .clicked()
            {
                close = true;
            }
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(RichText::new(&panel.title).size(14.0).color(pal.fg_dim))
                    .truncate(),
            );
        });
        ui.add_space(12.0);

        // Manual search (prefilled with the guessed artist/title).
        ui.horizontal(|ui| {
            let te = ui.add_sized(
                [ui.available_width() - 52.0, 42.0],
                egui::TextEdit::singleline(&mut panel.query)
                    .hint_text(tl(self.lang, "tag.search_hint"))
                    .margin(egui::Margin::symmetric(10, 0))
                    .align(egui::Align2::LEFT_CENTER),
            );
            let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let go = ui
                .add_sized(
                    [44.0, 42.0],
                    egui::Button::image(crate::icons::img("search", 18.0, pal.fg)),
                )
                .clicked();
            if go || enter {
                engine.tag_search(&panel.id, panel.query.trim());
                panel.candidates.clear();
                panel.searched = false;
                panel.selected = None;
            }
        });
        ui.add_space(12.0);

        // Candidates.
        if panel.candidates.is_empty() {
            let key = if panel.searched {
                "tag.none"
            } else {
                "tag.searching"
            };
            ui.add_space(8.0);
            ui.label(
                RichText::new(tl(self.lang, key))
                    .size(13.0)
                    .color(pal.fg_dim),
            );
        } else {
            for i in 0..panel.candidates.len() {
                let c = panel.candidates[i].clone();
                let selected = panel.selected == Some(i);
                if !c.cover_url.is_empty() && self.thumbs_asked.insert(c.cover_url.clone()) {
                    engine.request_thumb(&c.cover_url);
                }
                let resp = egui::Frame::new()
                    .fill(if selected {
                        pal.surface_hi
                    } else {
                        pal.surface
                    })
                    .stroke(egui::Stroke::new(
                        if selected { 1.5 } else { 1.0 },
                        if selected { pal.accent } else { pal.line },
                    ))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(48.0, 48.0), Sense::hover());
                            let radius = egui::CornerRadius::same(6);
                            if let Some(tex) = self.card_thumbs.get(&c.cover_url) {
                                paint_cover(ui, tex, rect, radius);
                            } else {
                                ui.painter().rect_filled(rect, radius, pal.surface_hi);
                                crate::icons::img("music", 18.0, pal.fg_dim).paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        rect.center(),
                                        egui::vec2(18.0, 18.0),
                                    ),
                                );
                            }
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&c.title).size(14.0).color(pal.fg));
                                let mut sub = c.artist.clone();
                                if !c.album.is_empty() {
                                    sub = if sub.is_empty() {
                                        c.album.clone()
                                    } else {
                                        format!("{sub} · {}", c.album)
                                    };
                                }
                                if !c.year.is_empty() {
                                    sub = if sub.is_empty() {
                                        c.year.clone()
                                    } else {
                                        format!("{sub} · {}", c.year)
                                    };
                                }
                                ui.label(RichText::new(sub).size(12.0).color(pal.fg_dim));
                            });
                        });
                    })
                    .response;
                if ui
                    .interact(resp.rect, resp.id.with(("tagc", i)), Sense::click())
                    .clicked()
                {
                    panel.selected = Some(i);
                    panel.f_title = c.title.clone();
                    panel.f_artist = c.artist.clone();
                    panel.f_album = c.album.clone();
                    panel.f_year = c.year.clone();
                    panel.cover_url = c.cover_url.clone();
                }
                ui.add_space(8.0);
            }
        }

        // Editable fields + apply, once a candidate is chosen.
        if panel.selected.is_some() {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(8.0);
            tag_field(ui, &pal, tl(self.lang, "tag.f_title"), &mut panel.f_title);
            tag_field(ui, &pal, tl(self.lang, "tag.f_artist"), &mut panel.f_artist);
            tag_field(ui, &pal, tl(self.lang, "tag.f_album"), &mut panel.f_album);
            tag_field(ui, &pal, tl(self.lang, "tag.f_year"), &mut panel.f_year);
            ui.add_space(10.0);
            if ui
                .add_sized(
                    [ui.available_width(), 44.0],
                    egui::Button::new(
                        RichText::new(tl(self.lang, "tag.apply"))
                            .color(Color32::WHITE)
                            .strong(),
                    )
                    .fill(pal.accent),
                )
                .clicked()
            {
                let fields = [
                    panel.f_title.trim(),
                    panel.f_artist.trim(),
                    panel.f_album.trim(),
                    panel.f_year.trim(),
                    panel.cover_url.as_str(),
                ]
                .join("\u{1f}");
                engine.tag_apply(&panel.id, &fields);
                close = true;
            }
        }
        ui.add_space(12.0);

        if !close {
            self.tag_panel = Some(panel);
        }
    }

    // ---- Onboarding (Android, first launch) -------------------------------

    /// The welcome + permissions flow (Editorial style), six steps, shown once.
    /// Full-screen: no tabs, no nav. The permission steps trigger the platform
    /// prompts; the notifications step can't be left without choosing.
    fn onboarding_view(
        &mut self,
        ui: &mut egui::Ui,
        engine: &dyn DownloadEngine,
        pad_top: f32,
        pad_bottom: f32,
        side_gutter: f32,
    ) {
        let pal = crate::theme::palette(self.dark);
        let es = self.lang == Lang::Es;
        let t = |a: &'static str, b: &'static str| if es { a } else { b };
        let display = egui::FontFamily::Name("display".into());

        // The folder picker, opened from the storage step's "Cambiar".
        if self.browse.is_some() {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(pad_top + 12.0);
                ui.horizontal(|ui| {
                    ui.add_space(side_gutter);
                    ui.vertical(|ui| {
                        ui.set_max_width(ui.available_width() - side_gutter);
                        self.folder_browser(ui, engine);
                    });
                });
                ui.add_space(pad_bottom + 20.0);
            });
            return;
        }

        let step = self.onboarding.unwrap_or(0);

        // Footer: progress dots + the primary button.
        let btn_label = match step {
            0 => t("Empezar", "Get started"),
            1 => t("Continuar", "Continue"),
            2 => t("Activar notificaciones", "Turn on notifications"),
            3 => t("Continuar", "Continue"),
            4 => t("Dar acceso y continuar", "Grant access & continue"),
            _ => t("Empezar a usar Yoink", "Start using Yoink"),
        };
        egui::Panel::bottom("ob_foot")
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(side_gutter);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - side_gutter).min(CONTENT_MAX_WIDTH));
                        ui.horizontal(|ui| {
                            for i in 0..6usize {
                                let on = i == step;
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(if on { 20.0 } else { 7.0 }, 7.0),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    r,
                                    egui::CornerRadius::same(3),
                                    if on { pal.fg } else { pal.line },
                                );
                                ui.add_space(5.0);
                            }
                        });
                        ui.add_space(12.0);
                        let (fill, fg) = if self.dark {
                            (pal.fg, pal.canvas)
                        } else {
                            (pal.accent, pal.accent_fg)
                        };
                        let b = egui::Button::new(
                            RichText::new(btn_label).size(15.5).strong().color(fg),
                        )
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(13));
                        if ui.add_sized([ui.available_width(), 50.0], b).clicked() {
                            self.onboard_advance(engine);
                        }
                    });
                });
                ui.add_space(pad_bottom + 18.0);
            });

        // Top: "Quizás luego" (notifications step only), disguised, top-right.
        egui::Panel::top("ob_top")
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(pad_top + 10.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width() - side_gutter, 22.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if step == 2
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(t("Quizás luego", "Maybe later"))
                                            .size(13.0)
                                            .underline()
                                            .color(pal.fg_dim),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                        {
                            self.onboard_notif_chosen = true;
                            self.onboarding = Some(3);
                        }
                    },
                );
            });

        // Central content.
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(ui.available_height() * 0.06 + 8.0);
            ui.horizontal(|ui| {
                ui.add_space(side_gutter);
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - side_gutter).min(CONTENT_MAX_WIDTH));
                    ui.label(RichText::new(format!("0{} / 06", step + 1)).size(13.0).strong().color(pal.accent));
                    ui.add_space(14.0);
                    // Icon tile.
                    let (ir, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), Sense::hover());
                    match (step, self.logo_tex.as_ref()) {
                        // Welcome / features: the real app logo once it's loaded.
                        (0 | 1, Some(tex)) => {
                            egui::Image::new((tex.id(), ir.size()))
                                .corner_radius(egui::CornerRadius::same(16))
                                .paint_at(ui, ir);
                        }
                        _ => {
                            let icon = match step {
                                0 | 1 => "music",
                                2 => "bell",
                                3 => "download",
                                4 => "folder",
                                _ => "check",
                            };
                            ui.painter().rect_filled(ir, egui::CornerRadius::same(16), pal.accent);
                            crate::icons::img(icon, 30.0, Color32::WHITE)
                                .paint_at(ui, egui::Rect::from_center_size(ir.center(), egui::vec2(30.0, 30.0)));
                        }
                    }
                    ui.add_space(20.0);
                    // Title (big display face).
                    let (title, size) = match step {
                        0 => (t("Yoink", "Yoink"), 44.0),
                        1 => (t("Pega un enlace y listo", "Paste a link, done"), 31.0),
                        2 => (t("Activa las notificaciones", "Turn on notifications"), 31.0),
                        3 => (t("Funcionamiento en segundo plano", "Working in the background"), 31.0),
                        4 => (t("Dónde guardar tus descargas", "Where to save your downloads"), 31.0),
                        _ => (t("¡Todo listo!", "All set!"), 31.0),
                    };
                    ui.label(RichText::new(title).family(display.clone()).size(size).color(pal.fg));
                    ui.add_space(12.0);
                    if step == 4 {
                        // "Android 11" highlighted in the accent.
                        let run = |job: &mut egui::text::LayoutJob, s: &str, c: Color32| {
                            job.append(s, 0.0, egui::TextFormat { color: c, font_id: egui::FontId::proportional(14.0), line_height: Some(20.0), ..Default::default() });
                        };
                        let mut job = egui::text::LayoutJob::default();
                        run(&mut job, t("A partir de ", "From "), pal.fg_dim);
                        run(&mut job, "Android 11", pal.accent);
                        run(&mut job, t(" Yoink requiere este permiso para poder guardar y gestionar el contenido correctamente.", " on, Yoink needs this permission to save and manage your content properly."), pal.fg_dim);
                        ui.label(job);
                    } else {
                        let sub = match step {
                            0 => t("Descarga vídeo y audio en máxima calidad.", "Download video and audio at top quality."),
                            1 => t("Comparte a Yoink desde cualquier app, o pega la URL. Tú eliges formato y calidad.", "Share to Yoink from any app, or paste the URL. You pick the format and quality."),
                            2 => t("Las descargas van en segundo plano. Te avisamos cuando una termina, si algo falla, y cuando hay una versión nueva de Yoink.", "Downloads run in the background. We let you know when one finishes, if something fails, and when there's a new version of Yoink."),
                            3 => t("Para que Yoink funcione correctamente en segundo plano —terminar descargas o comprobar si hay versiones nuevas aunque la app esté cerrada— permite que se salte el ahorro de batería.", "For Yoink to work properly in the background —finishing downloads or checking for new versions even when the app is closed— allow it to skip battery optimization."),
                            _ => t("Pega un enlace o comparte algo a Yoink y empieza a descargar.", "Paste a link or share something to Yoink and start downloading."),
                        };
                        ui.label(RichText::new(sub).size(14.0).color(pal.fg_dim));
                    }

                    // Per-step extras.
                    match step {
                        0 => {
                            ui.add_space(18.0);
                            // "+1000" in Inter so the plus renders cleanly, not Gloock.
                            ui.label(RichText::new(t("Más de 1000 webs compatibles", "Over 1000 supported sites")).size(16.0).strong().color(pal.accent));
                            ui.add_space(14.0);
                            // A wide, shuffled mix of video sites and music services,
                            // all supported on Android (yt-dlp + the music importers).
                            onboard_chips(
                                ui,
                                &pal,
                                &[
                                    "YouTube", "Spotify", "TikTok", "Apple Music", "Instagram",
                                    "SoundCloud", "Vimeo", "TIDAL", "X", "Deezer", "Dailymotion",
                                    "YouTube Music", "Facebook", "Amazon Music", "Bluesky", "Threads",
                                    "Reddit",
                                ],
                            );
                        }
                        1 => {
                            ui.add_space(20.0);
                            onboard_perk(ui, &pal, "sliders", t("Recorta y elige códec", "Trim and pick a codec"), "MP4/MP3, 4K, H.264…");
                            onboard_perk(ui, &pal, "tag", t("Portada, artista y letras", "Cover, artist and lyrics"), t("Te ofrece etiquetar el audio.", "Offers to tag your audio."));
                            onboard_perk(ui, &pal, "queue", t("Cola e historial", "Queue and history"), t("Descarga en lote y revisa luego.", "Batch-download and review later."));
                            onboard_perk(ui, &pal, "plus", t("Y muchos más…", "And many more…"), t("SponsorBlock, listas, portapapeles…", "SponsorBlock, playlists, clipboard…"));
                        }
                        2 => {
                            ui.add_space(20.0);
                            onboard_perk(ui, &pal, "check", t("Cuando acaba una descarga", "When a download finishes"), t("Tu archivo, listo y guardado.", "Your file, ready and saved."));
                            onboard_perk(ui, &pal, "x", t("Si algo falla", "If something fails"), t("No te quedas esperando sin más.", "You won't be left waiting."));
                            onboard_perk(ui, &pal, "download", t("Nuevas versiones", "New versions"), t("Te avisamos cuando hay update.", "We'll tell you when there's an update."));
                            ui.add_space(12.0);
                            ui.label(RichText::new(t("Las puedes quitar en Ajustes cuando quieras.", "You can turn them off in Settings anytime.")).size(11.5).color(pal.fg_dim));
                        }
                        3 => {
                            ui.add_space(22.0);
                            if engine.battery_unrestricted() == Some(true) {
                                // Already exempt — confirm it and move on.
                                ui.horizontal(|ui| {
                                    ui.add(crate::icons::img("check", 20.0, pal.ok));
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(t("Listo: Yoink puede trabajar en segundo plano.", "Done: Yoink can work in the background.")).size(14.0).color(pal.fg));
                                });
                            } else {
                                let b = egui::Button::new(
                                    RichText::new(t("Permitir que se salte el ahorro de batería", "Allow it to skip battery optimization"))
                                        .size(15.0).strong().color(pal.accent_fg),
                                )
                                .fill(pal.accent)
                                .corner_radius(egui::CornerRadius::same(13));
                                if ui.add_sized([ui.available_width(), 48.0], b).clicked() {
                                    engine.request_battery_exemption();
                                }
                                ui.add_space(10.0);
                                ui.label(RichText::new(t("Se abrirá un diálogo del sistema; elige «Permitir». Puedes hacerlo luego en Ajustes.", "A system dialog opens; choose \"Allow\". You can also do it later in Settings.")).size(11.5).color(pal.fg_dim));
                            }
                        }
                        4 => {
                            ui.add_space(18.0);
                            let dir = engine.download_dir().unwrap_or_else(|| "Download/Yoink".to_string());
                            egui::Frame::new()
                                .fill(pal.surface)
                                .stroke(egui::Stroke::new(1.0, pal.line))
                                .corner_radius(egui::CornerRadius::same(14))
                                .inner_margin(egui::Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add(crate::icons::img("folder", 18.0, pal.accent));
                                        ui.add_space(10.0);
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new(t("CARPETA", "FOLDER")).size(10.0).color(pal.fg_dim));
                                            // The last two real path segments (e.g. "Download/Yoink"),
                                            // whatever the folder actually is — never a localized guess.
                                            let short = {
                                                let d = dir.trim_end_matches('/');
                                                let mut it = d.rsplit('/');
                                                match (it.next(), it.next()) {
                                                    (Some(a), Some(b)) if !b.is_empty() => format!("{b}/{a}"),
                                                    (Some(a), _) => a.to_string(),
                                                    _ => dir.clone(),
                                                }
                                            };
                                            ui.label(RichText::new(short).size(13.0).strong().color(pal.fg));
                                        });
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ui.button(t("Cambiar", "Change")).clicked() {
                                                self.browse = Some(engine.download_dir().unwrap_or_else(|| "/storage/emulated/0".to_string()));
                                            }
                                        });
                                    });
                                });
                            ui.add_space(12.0);
                            ui.label(RichText::new(t("Cámbiala aquí mismo o luego en Ajustes.", "Change it here or later in Settings.")).size(11.5).color(pal.fg_dim));
                        }
                        _ => {}
                    }
                    ui.add_space(16.0);
                });
            });
        });
    }

    /// Advance the onboarding one step, firing the step's permission request.
    fn onboard_advance(&mut self, engine: &dyn DownloadEngine) {
        let step = self.onboarding.unwrap_or(0);
        match step {
            2 => {
                engine.onboard_notifications();
                self.onboard_notif_chosen = true;
            }
            4 => engine.onboard_storage(),
            _ => {}
        }
        if step >= 5 {
            engine.onboard_done();
            self.onboarding = None;
        } else {
            self.onboarding = Some(step + 1);
        }
    }

    // ---- Ajustes ----------------------------------------------------------

    fn ajustes(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let pal = crate::theme::palette(self.dark);

        // Preferences: appearance plus the app-wide preference toggles.
        section(ui, &tl(self.lang, "m.sec.preferences").to_uppercase());
        settings_card(ui, &pal, |ui| {
            row(ui, tl(self.lang, "set.theme"), |ui| {
                let modes = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];
                let labels = [
                    tl(self.lang, "theme.system"),
                    tl(self.lang, "theme.light"),
                    tl(self.lang, "theme.dark"),
                ];
                let current = modes
                    .iter()
                    .position(|m| *m == self.theme_mode)
                    .unwrap_or(0);
                if let Some(i) = segmented_n(ui, 216.0, 34.0, current, &labels, self.dark) {
                    self.theme_mode = modes[i];
                    let dark = match self.theme_mode {
                        ThemeMode::System => engine.system_dark().unwrap_or(true),
                        ThemeMode::Dark => true,
                        ThemeMode::Light => false,
                    };
                    if dark != self.dark {
                        self.dark = dark;
                        crate::theme::apply(ui.ctx(), self.dark, self.heading_family.clone());
                    }
                }
            });
            card_divider(ui, &pal);
            row(ui, tl(self.lang, "set.language"), |ui| {
                let system = tl(self.lang, "lang.system").to_string();
                let shown = if self.lang_system {
                    system.clone()
                } else {
                    self.lang.label().to_string()
                };
                egui::ComboBox::from_id_salt("lang")
                    .width(120.0)
                    .popup_style(egui::style::StyleModifier::new(hide_combo_scrollbar))
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.lang_system,
                                format!("{system} ({})", self.device_lang.label()),
                            )
                            .clicked()
                        {
                            self.lang_system = true;
                            self.lang = self.device_lang;
                        }
                        for l in Lang::ALL {
                            if ui
                                .selectable_label(!self.lang_system && self.lang == l, l.label())
                                .clicked()
                            {
                                self.lang_system = false;
                                self.lang = l;
                            }
                        }
                    });
            });
            card_divider(ui, &pal);
            // System notifications (finished download, new version). The engine
            // is told only when it changes (so it never prompts at startup).
            let notif_before = self.notifications;
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.notifications"),
                tl(self.lang, "m.set.notifications_help"),
                &mut self.notifications,
            );
            if self.notifications != notif_before {
                engine.set_notifications(self.notifications);
            }
            // Auto-detect a copied link and prefill the Inicio bar (Android only;
            // reading the clipboard shows a system note, so it's opt-in).
            if cfg!(target_os = "android") {
                card_divider(ui, &pal);
                let clip_before = self.clipboard_detect;
                help_toggle(
                    ui,
                    &pal,
                    tl(self.lang, "set.clipboard"),
                    tl(self.lang, "m.set.clipboard_help"),
                    &mut self.clipboard_detect,
                );
                if self.clipboard_detect != clip_before {
                    engine.set_clipboard_detect(self.clipboard_detect);
                }
            }
            card_divider(ui, &pal);
            // Check for a newer release on launch.
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.updates"),
                tl(self.lang, "m.set.updates_help"),
                &mut self.check_updates,
            );
            // Battery optimization: the periodic background update check only runs
            // reliably when the app is exempt. Show the state + a button to grant
            // it. Android-only (desktop has no such thing).
            if cfg!(target_os = "android") {
                if let Some(exempt) = engine.battery_unrestricted() {
                    card_divider(ui, &pal);
                    detail_row(
                        ui,
                        &pal,
                        tl(self.lang, "set.battery"),
                        tl(self.lang, "m.set.battery_help"),
                        |ui| {
                            if exempt {
                                ui.add(crate::icons::img("check", 18.0, pal.ok));
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(tl(self.lang, "m.set.battery_ok"))
                                        .color(pal.fg_dim),
                                );
                            } else {
                                let b = egui::Button::new(
                                    RichText::new(tl(self.lang, "m.set.battery_allow"))
                                        .color(pal.accent_fg),
                                )
                                .fill(pal.accent);
                                if ui.add(b).clicked() {
                                    engine.request_battery_exemption();
                                }
                            }
                        },
                    );
                }
            }
        });

        // Downloads.
        section(ui, &tl(self.lang, "set.downloads").to_uppercase());
        settings_card(ui, &pal, |ui| {
            if engine.download_dir().is_some() || cfg!(target_os = "android") {
                let dir = engine
                    .download_dir()
                    .unwrap_or_else(|| "Download/Yoink".to_string());
                // The folder under its label, the picker on the right.
                let mut pick = false;
                detail_row(ui, &pal, tl(self.lang, "m.set.folder"), &dir, |ui| {
                    pick = ui.button(tl(self.lang, "m.set.folder.pick")).clicked();
                });
                if pick {
                    // The in-app browser at the current folder (no system picker).
                    self.browse = Some(
                        engine
                            .download_dir()
                            .unwrap_or_else(|| "/storage/emulated/0".to_string()),
                    );
                }
                card_divider(ui, &pal);
            }
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.music_folders"),
                tl(self.lang, "m.set.music_folders_help"),
                &mut self.music_folders,
            );
            card_divider(ui, &pal);
            // "Simultaneous downloads" = aria2c's multi-connection downloader
            // (opt-in; its binary is fetched lazily and it falls back to the
            // built-in downloader when it isn't ready).
            let aria2c_before = self.aria2c;
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.concurrent"),
                tl(self.lang, "m.set.concurrent_help"),
                &mut self.aria2c,
            );
            if self.aria2c != aria2c_before {
                engine.set_aria2c(self.aria2c);
            }
        });

        // Processing: what Yoink does to a file once it's downloaded.
        section(ui, &tl(self.lang, "m.sec.processing").to_uppercase());
        settings_card(ui, &pal, |ui| {
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.normalize"),
                tl(self.lang, "m.set.normalize_help"),
                &mut self.normalize_audio,
            );
            if self.normalize_audio {
                row(ui, tl(self.lang, "set.loudness"), |ui| {
                    egui::ComboBox::from_id_salt("lufs")
                        .width(120.0)
                        .popup_style(egui::style::StyleModifier::new(hide_combo_scrollbar))
                        .selected_text(format!("{} LUFS", self.normalize_lufs))
                        .show_ui(ui, |ui| {
                            for (lufs, what) in LOUDNESS_TARGETS {
                                let text = if what.is_empty() {
                                    format!("{lufs} LUFS")
                                } else {
                                    format!("{lufs} · {what}")
                                };
                                ui.selectable_value(&mut self.normalize_lufs, lufs, text);
                            }
                        });
                });
            }
            card_divider(ui, &pal);
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.sponsorblock"),
                tl(self.lang, "m.set.sponsorblock_help"),
                &mut self.sponsorblock,
            );
            card_divider(ui, &pal);
            help_toggle(
                ui,
                &pal,
                tl(self.lang, "set.lyrics"),
                tl(self.lang, "m.set.lyrics_help"),
                &mut self.fetch_lyrics,
            );
        });

        // yt-dlp: the platform's own copy (Android), when it reports one.
        let ytdlp = engine.ytdlp_version();
        if !ytdlp.is_empty() {
            section(ui, "YT-DLP");
            settings_card(ui, &pal, |ui| {
                let status = engine.ytdlp_status();
                let busy = status == "clearing";
                // yt-dlp ships pinned inside each release and is owner-managed —
                // the end user never updates it (it could break downloads), so the
                // version is shown read-only, with no in-app update button.
                detail_row(ui, &pal, tl(self.lang, "m.set.version"), &ytdlp, |_ui| {});
                card_divider(ui, &pal);
                let cache_note = match status.as_str() {
                    "clearing" => tl(self.lang, "m.set.clearing"),
                    "cleared" => tl(self.lang, "m.set.cleared"),
                    _ => tl(self.lang, "m.set.cache_help"),
                };
                detail_row(
                    ui,
                    &pal,
                    tl(self.lang, "set.clear_cache"),
                    cache_note,
                    |ui| {
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(tl(self.lang, "set.clear_cache_btn")),
                            )
                            .clicked()
                        {
                            engine.ytdlp_clear_cache();
                        }
                    },
                );
                card_divider(ui, &pal);
                help_toggle(
                    ui,
                    &pal,
                    tl(self.lang, "m.set.po_token"),
                    tl(self.lang, "m.set.po_token_help"),
                    &mut self.po_token,
                );
            });
        }

        // App + about.
        section(ui, &tl(self.lang, "m.sec.app").to_uppercase());
        let mut open_terms = false;
        let mut open_licenses = false;
        settings_card(ui, &pal, |ui| {
            // About (version + GitHub) on top. "Media Downloader" is the brand
            // tagline — like the desktop, it's En-only so it's never translated.
            let version = engine.app_version();
            let tagline = tl(self.lang, "about.subtitle");
            let about = if version.is_empty() {
                format!("Yoink {tagline}")
            } else {
                format!("Yoink {tagline} · {version}")
            };
            detail_row(ui, &pal, tl(self.lang, "set.about"), &about, |ui| {
                if ui.button("GitHub").clicked() {
                    engine.open_url("https://github.com/ayozetr/yoink-app");
                }
            });
            card_divider(ui, &pal);
            // Update the app in place: check now, and install when one is found.
            let ustatus = engine.update_status();
            let uprogress = engine.update_progress();
            let note = if let Some(p) = uprogress {
                // An install is running — mirror the toast's live state here.
                if p < 0 {
                    tl(self.lang, "m.update.failed").to_string()
                } else if p >= 100 {
                    tl(self.lang, "m.update.installing").to_string()
                } else {
                    format!("{} {p}%", tl(self.lang, "m.update.downloading"))
                }
            } else if let Some(ver) = &self.update_version {
                format!("{} {ver}", tl(self.lang, "m.update.available"))
            } else {
                match ustatus.as_str() {
                    "checking" => tl(self.lang, "m.update.checking").to_string(),
                    "uptodate" => tl(self.lang, "about.uptodate").to_string(),
                    _ => tl(self.lang, "m.update.check_help").to_string(),
                }
            };
            detail_row(ui, &pal, tl(self.lang, "m.update.check"), &note, |ui| {
                if self.update_version.is_some() {
                    if ui.button(tl(self.lang, "m.update.action")).clicked() {
                        engine.install_update();
                    }
                } else {
                    let checking = ustatus == "checking";
                    if ui
                        .add_enabled(
                            !checking,
                            egui::Button::new(tl(self.lang, "m.update.check_btn")),
                        )
                        .clicked()
                    {
                        engine.check_update();
                    }
                }
            });
            card_divider(ui, &pal);
            // Report a problem — opens the project's GitHub issues.
            detail_row(
                ui,
                &pal,
                tl(self.lang, "set.report"),
                tl(self.lang, "m.set.report_help"),
                |ui| {
                    if ui.button("Issues").clicked() {
                        engine.open_url("https://github.com/ayozetr/yoink-app/issues");
                    }
                },
            );
            card_divider(ui, &pal);
            // Support the project (Ko-fi): short label, the link below it.
            detail_row(
                ui,
                &pal,
                tl(self.lang, "about.support"),
                "ko-fi.com/ayozetr",
                |ui| {
                    if ui.button("Ko-fi").clicked() {
                        engine.open_url("https://ko-fi.com/ayozetr");
                    }
                },
            );
            card_divider(ui, &pal);
            // Terms of Use + open-source licenses, as in-app readers.
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.link(tl(self.lang, "about.terms")).clicked() {
                    open_terms = true;
                }
                ui.add_space(14.0);
                if ui.link(tl(self.lang, "about.licenses")).clicked() {
                    open_licenses = true;
                }
            });
            ui.add_space(6.0);
        });
        if open_terms {
            self.legal = Some(("about.terms", DISCLAIMER_MD));
            self.scroll_to_top = true;
        } else if open_licenses {
            self.legal = Some(("about.licenses", LICENSES_MD));
            self.scroll_to_top = true;
        }
        // A small, centered nudge to the fuller desktop app, below the card.
        ui.add_space(10.0);
        ui.vertical_centered(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(tl(self.lang, "about.more_desktop"))
                        .size(12.0)
                        .color(pal.fg_dim),
                )
                .halign(egui::Align::Center)
                .wrap(),
            );
        });
        ui.add_space(12.0);
    }

    /// The in-app legal reader (Android): Terms of Use / open-source licenses,
    /// rendered from the bundled Markdown with a back control. Shown in place of
    /// the normal screens while `self.legal` is set.
    fn legal_view(&mut self, ui: &mut egui::Ui, title_key: &'static str, body: &'static str) {
        let pal = crate::theme::palette(self.dark);
        section(ui, &tl(self.lang, title_key).to_uppercase());
        if ui
            .add(
                egui::Button::new(format!("←  {}", tl(self.lang, "action.back")))
                    .corner_radius(egui::CornerRadius::same(10)),
            )
            .clicked()
        {
            self.legal = None;
            return;
        }
        ui.add_space(10.0);
        settings_card(ui, &pal, |ui| {
            render_legal_md(ui, &pal, body);
        });
        ui.add_space(12.0);
    }

    /// The in-app folder browser (Android): navigate shared storage and pick a
    /// download folder, listing directories with `std::fs` (the app has All-files
    /// access). No system picker is launched — that destroys the egui surface and
    /// crashes the NativeActivity.
    fn folder_browser(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let path = self.browse.clone().unwrap_or_default();
        let pal = crate::theme::palette(self.dark);
        section(ui, &tl(self.lang, "m.folder.title").to_uppercase());
        // Where we are, then use it / cancel.
        egui::Frame::new()
            .fill(pal.surface_hi)
            .corner_radius(egui::CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(crate::icons::img("folder", 18.0, pal.accent));
                    ui.add(egui::Label::new(RichText::new(&path).size(13.0).color(pal.fg)).wrap());
                });
            });
        ui.add_space(10.0);
        let width = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let mut done = false;
        ui.horizontal(|ui| {
            let use_it = egui::Button::new(
                RichText::new(tl(self.lang, "m.folder.use"))
                    .color(pal.accent_fg)
                    .strong(),
            )
            .fill(pal.accent)
            .corner_radius(egui::CornerRadius::same(10));
            if ui.add_sized([(width - gap) * 0.62, 42.0], use_it).clicked() {
                engine.set_download_dir(&path);
                done = true;
            }
            let cancel = egui::Button::new(tl(self.lang, "action.cancel"))
                .corner_radius(egui::CornerRadius::same(10));
            if ui.add_sized([(width - gap) * 0.38, 42.0], cancel).clicked() {
                done = true;
            }
        });
        if done {
            self.browse = None;
            return;
        }
        ui.add_space(12.0);

        // One row per folder, up a level first.
        let mut go = None;
        let mut folder_row =
            |ui: &mut egui::Ui, icon: &str, name: &str, target: String, chevron: bool| {
                let (rect, r) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::click());
                let p = ui.painter();
                if r.hovered() || r.is_pointer_button_down_on() {
                    p.rect_filled(rect, egui::CornerRadius::same(10), pal.surface_hi);
                }
                let ic = egui::Rect::from_center_size(
                    egui::pos2(rect.min.x + 22.0, rect.center().y),
                    egui::vec2(20.0, 20.0),
                );
                crate::icons::img(icon, 20.0, pal.fg_dim).paint_at(ui, ic);
                let galley = ui.painter().layout(
                    name.to_string(),
                    egui::FontId::proportional(15.0),
                    pal.fg,
                    rect.width() - 90.0,
                );
                let y = rect.center().y - galley.size().y / 2.0;
                ui.painter()
                    .galley(egui::pos2(rect.min.x + 44.0, y), galley, pal.fg);
                if chevron {
                    let cr = egui::Rect::from_center_size(
                        egui::pos2(rect.max.x - 18.0, rect.center().y),
                        egui::vec2(16.0, 16.0),
                    );
                    crate::icons::img("chevron-right", 16.0, pal.fg_dim).paint_at(ui, cr);
                }
                if r.clicked() {
                    go = Some(target);
                }
            };
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let parent = parent.to_string_lossy().to_string();
            // Not above what the app may list (Android's /storage/emulated isn't).
            if !parent.is_empty() && std::fs::read_dir(&parent).is_ok() {
                folder_row(ui, "chevron-up", "..", parent, false);
            }
        }
        // Subdirectories, sorted, hidden ones skipped.
        let mut dirs: Vec<String> = std::fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| !n.starts_with('.'))
            .collect();
        dirs.sort_by_key(|d| d.to_lowercase());
        for d in dirs {
            let target = format!("{}/{d}", path.trim_end_matches('/'));
            folder_row(ui, "folder", &d, target, true);
        }
        if let Some(target) = go {
            self.browse = Some(target);
        }
    }
}

// ---- small shared widgets -------------------------------------------------

/// A settings group: rounded card, rows inside separated by `card_divider`.
fn settings_card(ui: &mut egui::Ui, pal: &crate::theme::Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(egui::Stroke::new(1.0, pal.line))
        .corner_radius(egui::CornerRadius::same(14))
        .inner_margin(egui::Margin::symmetric(14, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.style_mut().interaction.selectable_labels = false;
            add(ui);
        });
    ui.add_space(14.0);
}

/// A hairline between rows of a settings card.
fn card_divider(ui: &mut egui::Ui, pal: &crate::theme::Palette) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(r, egui::CornerRadius::ZERO, pal.line);
}

/// A row with a label over a dim second line, and `add` on the right.
fn detail_row(
    ui: &mut egui::Ui,
    pal: &crate::theme::Palette,
    label: &str,
    detail: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let right_w = 104.0;
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - right_w).max(80.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(label).color(pal.fg));
            ui.add(egui::Label::new(RichText::new(detail).size(12.5).color(pal.fg_dim)).wrap());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
    ui.add_space(8.0);
}

/// A switch row with a short explanation under its label.
fn help_toggle(
    ui: &mut egui::Ui,
    pal: &crate::theme::Palette,
    label: &str,
    help: &str,
    on: &mut bool,
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let right_w = 64.0;
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - right_w).max(80.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(label).color(pal.fg));
            ui.add(egui::Label::new(RichText::new(help).size(12.5).color(pal.fg_dim)).wrap());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            toggle(ui, on);
        });
    });
    ui.add_space(8.0);
}

/// Terms of Use and the open-source licenses, bundled as Markdown — the same
/// text the desktop shows in its About modals (the dependency list is generated
/// for the desktop/backend build; close enough for the shared licenses view).
const DISCLAIMER_MD: &str = include_str!("../../docs/DISCLAIMER.md");
const LICENSES_MD: &str = include_str!("../../docs/DEPENDENCIES.md");

/// Turn Markdown links `[text](url)` into just their visible `text`, leaving any
/// other brackets alone. Used by the legal reader so a URL doesn't show raw.
fn flatten_md_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if bytes[i] == b'[' {
            if let Some(close) = s[i + 1..].find("](") {
                let text_end = i + 1 + close;
                if let Some(paren) = s[text_end + 2..].find(')') {
                    out.push_str(&s[i + 1..text_end]);
                    i = text_end + 2 + paren + 1;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Render a small subset of Markdown (headings, bullets, rules, emphasis) for
/// the legal reader, mirroring the desktop's `render_markdown`. Uses the
/// "semibold" font family (registered by the Android font setup) for emphasis.
fn render_legal_md(ui: &mut egui::Ui, pal: &crate::theme::Palette, body: &str) {
    let semibold = FontFamily::Name("semibold".into());
    // Drop the inline markers we don't style, so they don't show raw: flatten
    // `[text](url)` links to their text, then strip bold/italic/code markers.
    let clean = |s: &str| {
        flatten_md_links(s)
            .replace("**", "")
            .replace(['*', '`'], "")
    };
    // Join soft-wrapped lines of a paragraph so egui re-wraps to the panel width.
    let mut para = String::new();
    let semi = semibold.clone();
    let flush = |ui: &mut egui::Ui, para: &mut String| {
        if para.is_empty() {
            return;
        }
        let t = para.trim();
        if t.len() > 4 && t.starts_with("**") && t.ends_with("**") {
            ui.label(RichText::new(clean(t)).family(semi.clone()).color(pal.fg));
        } else {
            ui.label(RichText::new(clean(t)).color(pal.fg_dim));
        }
        para.clear();
    };
    for line in body.lines() {
        let t = line.trim();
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
                egui::Stroke::new(1.0, pal.line),
            );
            ui.add_space(7.0);
        } else if let Some(h) = t.strip_prefix("## ").or_else(|| t.strip_prefix("### ")) {
            flush(ui, &mut para);
            ui.add_space(6.0);
            ui.label(
                RichText::new(clean(h))
                    .family(semibold.clone())
                    .color(pal.fg),
            );
            ui.add_space(2.0);
        } else if let Some(h) = t.strip_prefix("# ") {
            flush(ui, &mut para);
            ui.add_space(6.0);
            ui.label(
                RichText::new(clean(h))
                    .size(15.0)
                    .family(semibold.clone())
                    .color(pal.fg),
            );
            ui.add_space(2.0);
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush(ui, &mut para);
            ui.label(RichText::new(format!("•  {}", clean(b))).color(pal.fg_dim));
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(t);
        }
    }
    flush(ui, &mut para);
}

/// Hide a ComboBox popup's scroll bar: on a touch screen it's dead weight (you
/// flick to scroll), so make it take no width and draw nothing while the list
/// stays scrollable. Passed as a ComboBox `popup_style`.
fn hide_combo_scrollbar(style: &mut egui::Style) {
    let s = &mut style.spacing.scroll;
    s.floating = true;
    s.bar_width = 0.0;
    s.bar_inner_margin = 0.0;
    s.bar_outer_margin = 0.0;
    s.floating_allocated_width = 0.0;
    s.dormant_handle_opacity = 0.0;
    s.active_handle_opacity = 0.0;
    s.interact_handle_opacity = 0.0;
    s.dormant_background_opacity = 0.0;
    s.active_background_opacity = 0.0;
    s.interact_background_opacity = 0.0;
}

/// An uppercase section header for the settings list.
fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .size(11.0)
            .color(ui.visuals().weak_text_color())
            .strong(),
    );
    ui.add_space(4.0);
}

/// Height of a label + control row, so the label centres on the control.
const ROW_HEIGHT: f32 = 40.0;

/// A row of `ROW_HEIGHT` with the label on the left and `add` pushed to the
/// right, both centred vertically.
fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    // Lay the row out right-to-left: the control is pinned to the right at its
    // natural width, then the label fills whatever is left and truncates if the
    // control is wide — so a long label (e.g. "Objetivo de sonoridad") never
    // overlaps the selector on a narrow phone.
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, ROW_HEIGHT));
            add(ui);
            ui.add_space(10.0);
            // Fill the rest on the left with the label, kept left-aligned and
            // truncating, so short labels don't drift right and long ones don't
            // collide with the control.
            let avail = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(avail, ROW_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(label).color(ui.visuals().text_color()))
                            .truncate(),
                    );
                },
            );
        },
    );
    ui.add_space(2.0);
}

/// A label on the left and a dropdown pushed to the right. `upper` shows the
/// options in capitals (file formats: MP4, FLAC…); the stored value is unchanged.
/// A video height as a quality label: the common tiers get a "4K"/"2K"/"HD"
/// suffix, any other (e.g. a 576p TikTok clip) is just "<h>p". The leading digits
/// are what the download parses back into a `[height<=…]` selector.
fn quality_label(h: u32) -> String {
    match h {
        2160 => "2160p 4K".to_string(),
        1440 => "1440p 2K".to_string(),
        1080 => "1080p HD".to_string(),
        _ => format!("{h}p"),
    }
}

fn combo_row(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    selected: &mut String,
    options: &[&str],
    upper: bool,
) {
    let shown = |o: &str| {
        if upper {
            o.to_uppercase()
        } else {
            o.to_string()
        }
    };
    row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(118.0)
            .popup_style(egui::style::StyleModifier::new(hide_combo_scrollbar))
            .selected_text(shown(selected))
            .show_ui(ui, |ui| {
                for o in options {
                    ui.selectable_value(selected, (*o).to_string(), shown(o));
                }
            });
    });
}

/// A label on the left and a switch pushed to the right.
fn toggle_row(ui: &mut egui::Ui, label: &str, on: &mut bool) {
    row(ui, label, |ui| {
        toggle(ui, on);
    });
}

/// A two-option segmented control across the full width. Returns `Some(true)`
/// when the first option was tapped, `Some(false)` for the second.
fn segmented(ui: &mut egui::Ui, first: bool, a: &str, b: &str, dark: bool) -> Option<bool> {
    let width = ui.available_width();
    let picked = segmented_n(ui, width, 42.0, if first { 0 } else { 1 }, &[a, b], dark);
    ui.add_space(10.0);
    picked.map(|i| i == 0)
}

/// A segmented control `width` × `height`: a track with the chosen option in an
/// accent pill. Returns the index of the option tapped this frame.
fn segmented_n(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    selected: usize,
    labels: &[&str],
    dark: bool,
) -> Option<usize> {
    let pal = crate::theme::palette(dark);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    let p = ui.painter();
    let n = labels.len().max(1) as f32;
    let font = egui::FontId::proportional(if height < 40.0 { 14.0 } else { 15.0 });
    p.rect_filled(
        rect,
        egui::CornerRadius::same((height * 0.3) as u8),
        pal.surface_hi,
    );
    let mut picked = None;
    for (i, text) in labels.iter().enumerate() {
        let part = egui::Rect::from_min_size(
            egui::pos2(rect.min.x + i as f32 * rect.width() / n, rect.min.y),
            egui::vec2(rect.width() / n, rect.height()),
        );
        let r = ui.interact(
            part,
            ui.make_persistent_id(("yoink_segmented", labels[0], i)),
            Sense::click(),
        );
        let radius = egui::CornerRadius::same((height * 0.25) as u8);
        if i == selected {
            p.rect_filled(part.shrink(3.0), radius, pal.accent);
        } else if r.hovered() {
            p.rect_filled(part.shrink(3.0), radius, pal.line);
        }
        p.text(
            part.center(),
            egui::Align2::CENTER_CENTER,
            *text,
            font.clone(),
            if i == selected {
                pal.accent_fg
            } else {
                pal.fg_dim
            },
        );
        if r.clicked() {
            picked = Some(i);
        }
    }
    picked
}

/// An iOS-style switch, themed from the ambient palette (accent when on).
fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = egui::vec2(42.0, 24.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let accent = ui.visuals().hyperlink_color;
    let off = ui.visuals().extreme_bg_color;
    let track: Color32 = (egui::Rgba::from(off) * (1.0 - t) + egui::Rgba::from(accent) * t).into();
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same((size.y / 2.0) as u8), track);
    let knob_x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), t);
    ui.painter()
        .circle_filled(egui::pos2(knob_x, rect.center().y), 9.0, Color32::WHITE);
    resp
}

/// Paint `tex` into `rect` like CSS `object-fit: cover`: scaled to fill, the
/// longer side cropped evenly, with rounded corners.
/// An outlined chip for the onboarding welcome screen.
fn onboard_chip(ui: &mut egui::Ui, pal: &crate::theme::Palette, text: &str) {
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, pal.line))
        .corner_radius(egui::CornerRadius::same(255))
        .inner_margin(egui::Margin::symmetric(11, 5))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(pal.fg_dim));
        });
}

/// Lay chips out in centered rows that fit the width (a real wrapping flow, since
/// egui's horizontal_wrapped left-aligns and measures awkwardly here).
fn onboard_chips(ui: &mut egui::Ui, pal: &crate::theme::Palette, items: &[&str]) {
    let gap = 7.0;
    let avail = ui.available_width();
    let width_of = |ui: &egui::Ui, c: &str| -> f32 {
        let g = ui.painter().layout_no_wrap(
            c.to_string(),
            egui::FontId::proportional(11.5),
            pal.fg_dim,
        );
        g.size().x + 24.0
    };
    let mut rows: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut cur_w = 0.0;
    for &c in items {
        let w = width_of(ui, c);
        let next = if cur.is_empty() { w } else { cur_w + gap + w };
        if !cur.is_empty() && next > avail {
            rows.push(std::mem::take(&mut cur));
            cur_w = 0.0;
        }
        cur_w = if cur.is_empty() { w } else { cur_w + gap + w };
        cur.push(c);
    }
    if !cur.is_empty() {
        rows.push(cur);
    }
    for row in rows {
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for c in row {
                    onboard_chip(ui, pal, c);
                }
            });
        });
        ui.add_space(gap);
    }
}

/// A left-aligned icon + title + subtitle row for the onboarding steps.
fn onboard_perk(
    ui: &mut egui::Ui,
    pal: &crate::theme::Palette,
    icon: &str,
    title: &str,
    sub: &str,
) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::hover());
        ui.painter()
            .rect_filled(r, egui::CornerRadius::same(9), pal.surface_hi);
        crate::icons::img(icon, 16.0, pal.accent).paint_at(
            ui,
            egui::Rect::from_center_size(r.center(), egui::vec2(16.0, 16.0)),
        );
        ui.add_space(11.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(13.5).strong().color(pal.fg));
            ui.label(RichText::new(sub).size(11.5).color(pal.fg_dim));
        });
    });
    ui.add_space(12.0);
}

/// A labeled single-line text field for the tag panel (label above the input).
fn tag_field(ui: &mut egui::Ui, pal: &crate::theme::Palette, label: &str, value: &mut String) {
    ui.label(RichText::new(label).size(12.0).color(pal.fg_dim));
    ui.add_space(3.0);
    ui.add_sized(
        [ui.available_width(), 38.0],
        egui::TextEdit::singleline(value)
            .margin(egui::Margin::symmetric(10, 0))
            .align(egui::Align2::LEFT_CENTER),
    );
    ui.add_space(8.0);
}

fn paint_cover(
    ui: &egui::Ui,
    tex: &egui::TextureHandle,
    rect: egui::Rect,
    radius: egui::CornerRadius,
) {
    let t = tex.size_vec2();
    let (box_aspect, img_aspect) = (rect.width() / rect.height(), t.x / t.y.max(1.0));
    let uv = if img_aspect > box_aspect {
        let f = box_aspect / img_aspect;
        egui::Rect::from_min_max(
            egui::pos2((1.0 - f) / 2.0, 0.0),
            egui::pos2((1.0 + f) / 2.0, 1.0),
        )
    } else {
        let f = img_aspect / box_aspect;
        egui::Rect::from_min_max(
            egui::pos2(0.0, (1.0 - f) / 2.0),
            egui::pos2(1.0, (1.0 + f) / 2.0),
        )
    };
    egui::Image::new(egui::load::SizedTexture::new(tex.id(), rect.size()))
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
}

/// A byte count for people: "820 KB", "4.2 MB", "1.3 GB".
fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}
