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

use crate::engine::{DownloadEngine, DownloadRequest, SearchHit, VideoInfo};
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

/// UI-only state for the shared screen (no platform types beyond egui's own).
pub struct YoinkApp {
    pub tab: Tab,
    pub url: String,
    pub kind: Kind,
    pub video_quality: String,
    pub container: String,
    pub audio_format: String,
    pub audio_bitrate: String,
    pub embed_subs: bool,
    pub embed_chapters: bool,
    /// The active UI language (persisted; seeded from the device locale).
    pub lang: Lang,
    // Ajustes
    pub dark: bool,
    pub normalize_audio: bool,
    pub music_folders: bool,
    pub fetch_lyrics: bool,
    pub check_updates: bool,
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
    /// Where a touch press began (position + time), to detect a left/right swipe
    /// that moves between tabs.
    swipe_start: Option<(egui::Pos2, f64)>,
    /// Fire the update check once per launch (when `check_updates` is on).
    update_checked: bool,
    /// The newer version an update check found (e.g. "5.2.0"), shown as a banner
    /// with an "update" action. `None` when up to date.
    update_version: Option<String>,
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
            video_quality: "1080p".into(),
            container: "mp4".into(),
            audio_format: "mp3".into(),
            audio_bitrate: "320 kbps".into(),
            lang: Lang::En,
            embed_subs: false,
            embed_chapters: true,
            dark: true,
            normalize_audio: false,
            music_folders: true,
            fetch_lyrics: true,
            check_updates: true,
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
            last_searched: String::new(),
            search_at: None,
            searching: false,
            prefs_snapshot: String::new(),
            browse: None,
            swipe_start: None,
            update_checked: false,
            update_version: None,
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
            b(self.dark).to_string(),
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
            self.lang.code().to_string(),
            b(self.po_token).to_string(),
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
        self.dark = bool_at(0, self.dark);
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
        if let Some(l) = Lang::from_code(get(12)) {
            self.lang = l;
        }
        self.po_token = bool_at(13, self.po_token);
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
                self.lang = l;
            }
        }
        // Restore persisted preferences once (platform-pushed), then persist on
        // any later change — the snapshot makes this a no-op most frames.
        if let Some(blob) = engine.take_prefs() {
            self.apply_prefs(ui.ctx(), &blob);
            self.prefs_snapshot = self.prefs_blob();
        }
        let prefs = self.prefs_blob();
        if prefs != self.prefs_snapshot {
            engine.save_prefs(&prefs);
            self.prefs_snapshot = prefs;
        }

        // Check for a newer release once per launch (when enabled); the result
        // shows up as a banner on Inicio.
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
                    ui.heading(match self.tab {
                        Tab::Inicio => "Yoink",
                        Tab::Cola => tl(self.lang, "tab.cola"),
                        Tab::Historial => tl(self.lang, "tab.historial"),
                        Tab::Ajustes => tl(self.lang, "tab.ajustes"),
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
                        let mut frame = egui::Frame::default()
                            .inner_margin(egui::Margin::symmetric(18, 4));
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
            self.tab = next;
            ui.add_space(6.0 + pad_bottom);
        });

        // Central content for the active tab, in a centered column capped at a
        // readable width: full width on a phone, centered on landscape/tablets so
        // text lines and the thumbnail don't stretch across the whole screen.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                // A side gutter on phones; centered and width-capped on wide
                // screens so lines and the thumbnail don't stretch edge to edge.
                let avail = ui.available_width();
                let col = (avail - side_gutter * 2.0).clamp(0.0, CONTENT_MAX_WIDTH);
                let margin = ((avail - col) * 0.5).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_max_width(col);
                        if self.browse.is_some() {
                            self.folder_browser(ui, engine);
                        } else {
                            match self.tab {
                                Tab::Inicio => self.inicio(ui, engine),
                                Tab::Cola => self.cola(ui, engine),
                                Tab::Historial => self.historial(ui, engine),
                                Tab::Ajustes => self.ajustes(ui, engine),
                            }
                        }
                    });
                });
                ui.add_space(12.0);
            });

        // Swipe left/right to move between tabs (touch). We read the touch Start /
        // End events (which carry explicit positions, so a one-frame fling still
        // has a real delta) and switch on a quick, mostly-horizontal drag past a
        // threshold; taps, vertical scrolls and slow drags are ignored. Disabled
        // while the folder browser is open.
        if self.browse.is_none() {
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

    // ---- Inicio -----------------------------------------------------------

    fn inicio(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        // Update banner: a newer release is available.
        if let Some(ver) = self.update_version.clone() {
            let accent = ui.visuals().hyperlink_color;
            egui::Frame::group(ui.style())
                .fill(accent.gamma_multiply(0.14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {ver}",
                                tl(self.lang, "m.update.available")
                            ))
                            .strong(),
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui.button(tl(self.lang, "m.update.action")).clicked() {
                                    engine.install_update();
                                }
                            },
                        );
                    });
                });
            ui.add_space(10.0);
        }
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
                combo_row(
                    ui,
                    tl(self.lang, "field.quality"),
                    "q",
                    &mut self.video_quality,
                    &["2160p 4K", "1440p", "1080p", "720p", "480p", "Mejor"],
                    false,
                );
                // Subtitles and chapters only when the source has them.
                let (has_subs, has_chapters) = self
                    .info
                    .as_ref()
                    .map_or((false, false), |i| (i.has_subs, i.has_chapters));
                if has_subs || has_chapters {
                    ui.add_space(4.0);
                    ui.separator();
                }
                if has_subs {
                    toggle_row(ui, tl(self.lang, "field.subs"), &mut self.embed_subs);
                }
                if has_chapters {
                    toggle_row(ui, tl(self.lang, "field.chapters"), &mut self.embed_chapters);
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

        ui.add_space(16.0);
        let accent = ui.visuals().hyperlink_color;
        let full = egui::vec2(ui.available_width(), 44.0);
        let download = ui
            .add_sized(
                full,
                egui::Button::new(
                    RichText::new(tl(self.lang, "action.download")).color(Color32::WHITE).strong(),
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
        if download || enqueue {
            let req = self.download_request();
            engine.start_download(&req);
            self.tab = Tab::Cola;
        }
    }

    /// The current URL + the chosen options, as the engine's download request.
    fn download_request(&self) -> DownloadRequest<'_> {
        DownloadRequest {
            url: self.url.trim(),
            audio_only: self.kind == Kind::Audio,
            video_quality: &self.video_quality,
            container: &self.container,
            audio_format: &self.audio_format,
            audio_bitrate: &self.audio_bitrate,
            // A hidden option (the source has none) asks for nothing.
            embed_subs: self.embed_subs && self.info.as_ref().is_some_and(|i| i.has_subs),
            embed_chapters: self.embed_chapters
                && self.info.as_ref().is_some_and(|i| i.has_chapters),
            lyrics: self.fetch_lyrics,
            po_token: self.po_token,
            music_folders: self.music_folders,
        }
    }

    /// Search mode: a YouTube/SoundCloud source toggle, a debounced live search,
    /// and a dropdown of results. Picking one loads its URL into the bar.
    fn search_bar(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine, query: &str) {
        let now = ui.input(|i| i.time);

        // Source toggle, the same control as Video / Audio.
        let prev_source = self.search_source.clone();
        if let Some(youtube) =
            segmented(ui, self.search_source == "youtube", "YouTube", "SoundCloud", self.dark)
        {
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
                let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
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
                            Some(tex) => {
                                // Cover the box: crop the image's longer side.
                                let t = tex.size_vec2();
                                let (box_aspect, img_aspect) = (size.x / size.y, t.x / t.y.max(1.0));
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
                                egui::Image::new(egui::load::SizedTexture::new(tex.id(), size))
                                    .uv(uv)
                                    .corner_radius(radius)
                                    .paint_at(ui, rect);
                            }
                            None => {
                                ui.painter().rect_filled(rect, radius, pal.surface_hi);
                                crate::icons::img("queue", 22.0, pal.fg_dim).paint_at(
                                    ui,
                                    egui::Rect::from_center_size(rect.center(), egui::vec2(22.0, 22.0)),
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
        let has_content =
            self.analyzing || self.info.is_some() || self.info_error.is_some() || self.thumbnail.is_some();
        if !has_content {
            return;
        }
        // A raised card: the thumbnail across its top with the runtime in a
        // badge over the corner, then the title and the channel below.
        const RADIUS: u8 = 14;
        let pal = crate::theme::palette(self.dark);
        let duration = self.info.as_ref().map(|i| i.duration.as_str()).unwrap_or("");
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
                    let aspect = if size.x > 0.0 { size.y / size.x } else { 9.0 / 16.0 };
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
                        .corner_radius(if w < avail - 0.5 { egui::CornerRadius::ZERO } else { top })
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
                        p.rect_filled(badge, egui::CornerRadius::same(6), Color32::from_black_alpha(190));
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
                            // joins the channel line.
                            let meta = if self.thumbnail.is_some() || info.duration.is_empty() {
                                info.uploader.clone()
                            } else if info.uploader.is_empty() {
                                info.duration.clone()
                            } else {
                                format!("{} · {}", info.uploader, info.duration)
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
                            ui.label(RichText::new(err).color(pal.err));
                        }
                    });
            });
        ui.add_space(14.0);
    }

    // ---- Cola -------------------------------------------------------------

    fn cola(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let items = engine.queue();
        if items.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                let dim = ui.visuals().weak_text_color();
                ui.label(RichText::new(tl(self.lang, "cola.empty")).color(dim));
                ui.add_space(4.0);
                ui.label(RichText::new(tl(self.lang, "m.cola.empty_sub")).color(dim));
            });
            return;
        }
        for item in &items {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&item.title).strong());
                ui.add_space(4.0);
                if item.percent < 0 {
                    let warn = ui.visuals().warn_fg_color;
                    ui.label(RichText::new(&item.detail).color(warn).size(12.0));
                } else {
                    let frac = (item.percent as f32 / 100.0).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                    if !item.detail.is_empty() {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(&item.detail)
                                .color(ui.visuals().weak_text_color())
                                .size(12.0),
                        );
                    }
                }
            });
            ui.add_space(8.0);
        }
    }

    // ---- Historial --------------------------------------------------------

    fn historial(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let entries = engine.history();
        if entries.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                let dim = ui.visuals().weak_text_color();
                ui.label(RichText::new(tl(self.lang, "hist.empty")).color(dim));
                ui.add_space(4.0);
                ui.label(RichText::new(tl(self.lang, "m.hist.empty_sub")).color(dim));
            });
            return;
        }
        for e in &entries {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&e.title).strong());
                if !e.subtitle.is_empty() {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(&e.subtitle)
                            .color(ui.visuals().weak_text_color())
                            .size(12.0),
                    );
                }
            });
            ui.add_space(8.0);
        }
    }

    // ---- Ajustes ----------------------------------------------------------

    fn ajustes(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        section(ui, &tl(self.lang, "m.sec.appearance").to_uppercase());
        row(ui, tl(self.lang, "set.theme"), |ui| {
            let was = self.dark;
            if ui.selectable_label(self.dark, tl(self.lang, "theme.dark")).clicked() {
                self.dark = true;
            }
            if ui.selectable_label(!self.dark, tl(self.lang, "theme.light")).clicked() {
                self.dark = false;
            }
            if self.dark != was {
                crate::theme::apply(ui.ctx(), self.dark, self.heading_family.clone());
            }
        });
        row(ui, tl(self.lang, "set.language"), |ui| {
            egui::ComboBox::from_id_salt("lang")
                .width(118.0)
                .selected_text(self.lang.label())
                .show_ui(ui, |ui| {
                    for l in Lang::ALL {
                        ui.selectable_value(&mut self.lang, l, l.label());
                    }
                });
        });
        ui.add_space(6.0);
        ui.separator();

        section(ui, &tl(self.lang, "set.downloads").to_uppercase());
        // Download folder: a picker button (Android opens the system folder
        // picker) plus the current destination below. Only platforms that
        // override download_dir/pick_folder show a real path here.
        if engine.download_dir().is_some() || cfg!(target_os = "android") {
            row(ui, tl(self.lang, "m.set.folder"), |ui| {
                if ui.button(tl(self.lang, "m.set.folder.pick")).clicked() {
                    // Open the in-app browser at the current folder (or the
                    // shared-storage root), so no system picker is launched.
                    self.browse = Some(
                        engine
                            .download_dir()
                            .unwrap_or_else(|| "/storage/emulated/0".to_string()),
                    );
                }
            });
            let dir = engine
                .download_dir()
                .unwrap_or_else(|| "Download/Yoink".to_string());
            ui.label(RichText::new(dir).small().color(ui.visuals().weak_text_color()));
            ui.add_space(4.0);
        }
        toggle_row(ui, tl(self.lang, "set.normalize"), &mut self.normalize_audio);
        toggle_row(ui, tl(self.lang, "set.music_folders"), &mut self.music_folders);
        toggle_row(ui, tl(self.lang, "set.lyrics"), &mut self.fetch_lyrics);
        ui.add_space(6.0);
        ui.separator();

        section(ui, &tl(self.lang, "m.sec.app").to_uppercase());
        toggle_row(ui, tl(self.lang, "set.updates"), &mut self.check_updates);
        toggle_row(ui, tl(self.lang, "m.set.po_token"), &mut self.po_token);

        ui.add_space(16.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Yoink 0.1.0 · yt-dlp + ffmpeg")
                    .color(ui.visuals().weak_text_color())
                    .size(12.0),
            );
        });
    }

    /// The in-app folder browser (Android): navigate shared storage and pick a
    /// download folder, listing directories with `std::fs` (the app has All-files
    /// access). No system picker is launched — that destroys the egui surface and
    /// crashes the NativeActivity.
    fn folder_browser(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        let path = self.browse.clone().unwrap_or_default();
        section(ui, &tl(self.lang, "m.folder.title").to_uppercase());
        ui.label(
            RichText::new(&path)
                .small()
                .color(ui.visuals().weak_text_color()),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(tl(self.lang, "m.folder.use")).clicked() {
                engine.set_download_dir(&path);
                self.browse = None;
            }
            if ui.button(tl(self.lang, "action.cancel")).clicked() {
                self.browse = None;
            }
        });
        if self.browse.is_none() {
            return;
        }
        ui.add_space(6.0);
        ui.separator();
        // Up one level.
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let parent = parent.to_string_lossy().to_string();
            if !parent.is_empty() && ui.button("..").clicked() {
                self.browse = Some(parent);
                return;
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
            // A trailing slash marks a folder (egui's default font has no folder
            // glyph, so no emoji icon).
            if ui.button(format!("{d}/")).clicked() {
                self.browse = Some(format!("{}/{d}", path.trim_end_matches('/')));
                return;
            }
        }
    }
}

// ---- small shared widgets -------------------------------------------------

/// A dim, slightly emphasized row label.
fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).color(ui.visuals().weak_text_color()).strong());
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
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, ROW_HEIGHT));
            field_label(ui, label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
        },
    );
    ui.add_space(2.0);
}

/// A label on the left and a dropdown pushed to the right. `upper` shows the
/// options in capitals (file formats: MP4, FLAC…); the stored value is unchanged.
fn combo_row(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    selected: &mut String,
    options: &[&str],
    upper: bool,
) {
    let shown = |o: &str| if upper { o.to_uppercase() } else { o.to_string() };
    row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(118.0)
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

/// A two-option segmented control across the full width: a track with the
/// chosen half in an accent pill. Returns `Some(true)` when the first option
/// was tapped, `Some(false)` for the second, `None` otherwise.
fn segmented(ui: &mut egui::Ui, first: bool, a: &str, b: &str, dark: bool) -> Option<bool> {
    let pal = crate::theme::palette(dark);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(12), pal.surface_hi);
    let mut picked = None;
    for (i, (text, on)) in [(a, first), (b, !first)].into_iter().enumerate() {
        let half = egui::Rect::from_min_size(
            egui::pos2(rect.min.x + i as f32 * rect.width() / 2.0, rect.min.y),
            egui::vec2(rect.width() / 2.0, rect.height()),
        );
        let r = ui.interact(half, ui.make_persistent_id(("yoink_segmented", i)), Sense::click());
        if on {
            p.rect_filled(half.shrink(3.0), egui::CornerRadius::same(10), pal.accent);
        } else if r.hovered() {
            p.rect_filled(half.shrink(3.0), egui::CornerRadius::same(10), pal.line);
        }
        p.text(
            half.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(15.0),
            if on { pal.accent_fg } else { pal.fg_dim },
        );
        if r.clicked() {
            picked = Some(i == 0);
        }
    }
    ui.add_space(10.0);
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
    let track: Color32 =
        (egui::Rgba::from(off) * (1.0 - t) + egui::Rgba::from(accent) * t).into();
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same((size.y / 2.0) as u8), track);
    let knob_x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), t);
    ui.painter()
        .circle_filled(egui::pos2(knob_x, rect.center().y), 9.0, Color32::WHITE);
    resp
}
