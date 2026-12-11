// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The seam between the shared UI and each platform's download machinery.
//!
//! The UI is written once against this trait. Desktop will back it with the
//! axum/`yoink-core` backend (REST/WebSocket); Android backs it with
//! youtubedl-android driven over JNI. Neither implementation lives here.

/// One music-catalogue match offered in the manual tag panel. Empty strings mean
/// "unknown"; `cover_url` is an http(s) image the UI loads like a thumbnail.
#[derive(Clone, Default)]
pub struct TagResult {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: String,
    pub cover_url: String,
}

/// One finished download, shown in the Historial tab. The platform persists
/// these; the UI lists, filters and acts on them through the engine by `id`.
#[derive(Clone, Default)]
pub struct HistoryEntry {
    /// Stable key for the engine's history actions and the thumbnail.
    pub id: String,
    pub title: String,
    /// The channel / artist, empty if unknown.
    pub uploader: String,
    /// The source link ("download again"); empty for an old entry.
    pub url: String,
    /// Audio-only download (else video).
    pub audio: bool,
    /// The file's extension, e.g. "mp3"; empty if unknown.
    pub format: String,
    /// The file's size in bytes, 0 if unknown.
    pub size: u64,
    /// Days ago the download finished (0 today, 1 yesterday…), -1 if unknown.
    pub days_ago: i32,
    /// The date and time as the platform formats them, e.g. "30 nov · 14:32".
    pub when: String,
    /// The downloaded file is still there (open / share work).
    pub file_exists: bool,
    /// A thumbnail can be asked for (`request_history_thumb`).
    pub has_thumb: bool,
}

/// Where a download in the queue is.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum QueueState {
    /// Waiting behind another download.
    #[default]
    Queued,
    /// Downloading (or resolving / finding its source first).
    Running,
    /// Downloaded; merging, converting, normalizing or tagging.
    Processing,
    Done,
    Failed,
    Canceled,
}

impl QueueState {
    /// Finished one way or another (done, failed or canceled).
    pub fn finished(self) -> bool {
        matches!(
            self,
            QueueState::Done | QueueState::Failed | QueueState::Canceled
        )
    }
}

/// One entry in the download queue, shown as a card in the Cola tab.
#[derive(Clone, Default)]
pub struct QueueItem {
    /// Stable key for the queue actions and the thumbnail.
    pub id: String,
    pub title: String,
    pub audio: bool,
    /// The chosen output format (e.g. "mp3", "mp4"), shown as a small badge on
    /// the queue card's thumbnail; empty when unknown.
    pub format: String,
    /// A thumbnail can be asked for (`request_thumb` with "q:" + id).
    pub has_thumb: bool,
    pub state: QueueState,
    /// Download progress 0–100.
    pub percent: i32,
    /// yt-dlp's figures while downloading ("3.21MiB", "1.20MiB/s", "00:02"),
    /// empty when unknown.
    pub size: String,
    pub speed: String,
    pub eta: String,
    /// A step's code while running / processing (":resolve", ":source",
    /// ":normalize", ":tag") or a failure's message.
    pub detail: String,
    /// It can be started again (failed / canceled).
    pub can_retry: bool,
}

/// One live-search result (YouTube / SoundCloud), shown in the dropdown under
/// the Inicio search bar. Picking one analyzes its `url`.
#[derive(Clone, Default)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    /// A short secondary line, e.g. "uploader · 3:45".
    pub subtitle: String,
}

/// Resolved metadata for a URL, shown on Inicio once it's analyzed and before
/// anything is downloaded. Thumbnails arrive in a later pass.
#[derive(Clone, Default)]
pub struct VideoInfo {
    pub title: String,
    pub uploader: String,
    /// Preformatted runtime, e.g. "3:33" or "1:02:45"; empty if unknown.
    pub duration: String,
    /// The source has subtitles of its own (automatic captions don't count):
    /// without them the "embed subtitles" option is hidden.
    pub has_subs: bool,
    /// The source has a chapter list: without one the "chapters" option is hidden.
    pub has_chapters: bool,
    /// The source offers a lossless audio stream (FLAC/ALAC/PCM). When false, the
    /// advanced options warn that FLAC/WAV would just upscale a lossy source.
    pub source_lossless: bool,
    /// The distinct video heights the source actually offers (e.g. `[1080, 720,
    /// 480]`), so the quality picker lists real options instead of fixed tiers.
    /// Empty when unknown (the picker then falls back to the common tiers).
    pub video_heights: Vec<u32>,
}

/// What the user chose on Inicio, handed to the engine so the download actually
/// honours it (quality, container, audio format…) instead of a fixed preset.
/// Borrows the UI's strings; it only lives for the duration of the call.
pub struct DownloadRequest<'a> {
    pub url: &'a str,
    /// Audio-only extraction vs. a muxed video download.
    pub audio_only: bool,
    /// Video height label as shown in the UI: "1080p", "2160p 4K", "Mejor"…
    pub video_quality: &'a str,
    /// Muxed container for video: "mp4", "mkv", "webm".
    pub container: &'a str,
    /// Preferred video codec: "H.264", "H.265", "VP9", "AV1", or "Auto" (any).
    /// The engine prefers it and falls back to any codec if it's not available.
    pub video_codec: &'a str,
    /// Audio codec for audio-only: "mp3", "m4a", "opus", "flac", "wav".
    pub audio_format: &'a str,
    /// Audio bitrate label: "320 kbps", "192 kbps"…
    pub audio_bitrate: &'a str,
    pub embed_subs: bool,
    pub embed_chapters: bool,
    /// Fetch + embed lyrics (LRCLIB) when auto-tagging an audio download. The
    /// engine decides whether to act on it (Android does; the desktop tags via
    /// its backend and ignores this).
    pub lyrics: bool,
    /// Mint + attach a YouTube PO token for this download (Android only).
    pub po_token: bool,
    /// Relocate the finished audio into `<dir>/<Artist>/<Album>/` (Android only).
    pub music_folders: bool,
    /// Bring an audio download to this integrated loudness (LUFS), or `None` to
    /// leave it as it is (Android only; the desktop normalizes in its backend).
    pub normalize_lufs: Option<i32>,
    /// Cut SponsorBlock segments (sponsors from video, non-music parts from
    /// audio) via yt-dlp + ffmpeg (Android only).
    pub sponsorblock: bool,
    /// Trim the result to a time window, in whole seconds from the start, or
    /// `None` for no bound on that end (Android only; via yt-dlp
    /// `--download-sections`). `trim_start` defaults to 0 when only an end is set.
    pub trim_start: Option<i32>,
    pub trim_end: Option<i32>,
    /// Android only: when this audio download finishes, offer (don't force) to
    /// tag it — the UI shows a dismissible "tag this?" prompt that opens the tag
    /// panel. Set only for an Inicio "Descargar" audio download, never for one
    /// added to the queue or shared in; nothing is ever tagged automatically.
    pub tag_offer: bool,
}

/// A platform's download engine, as the shared UI sees it.
pub trait DownloadEngine {
    /// Begin a download for `req`. Must not block the UI thread; progress is
    /// surfaced separately via [`DownloadEngine::progress_lines`].
    fn start_download(&self, req: &DownloadRequest);

    /// The current progress log, oldest line first. Called every frame while a
    /// download runs, so implementations should make this cheap.
    fn progress_lines(&self) -> Vec<String>;

    /// The download queue, newest first, for the Cola tab. Called each frame on
    /// that tab, so keep it cheap. Default: empty.
    fn queue(&self) -> Vec<QueueItem> {
        Vec::new()
    }

    /// Kick off resolving `url`'s metadata off-thread. The default is a no-op,
    /// so a platform without metadata support simply shows no card.
    fn request_info(&self, _url: &str) {}

    /// Consume a finished metadata result if one is ready — `Ok` with the
    /// resolved info or `Err` with a short message — else `None` while a
    /// request is still running or none was made. Called once per frame.
    fn take_info(&self) -> Option<Result<VideoInfo, String>> {
        None
    }

    /// Consume a decoded thumbnail if one is ready, as `(width, height, rgba)`
    /// with `rgba` row-major RGBA8 (`width * height * 4` bytes). The UI uploads
    /// it as an egui texture. Default: never any (no thumbnail on that platform).
    fn take_thumbnail(&self) -> Option<(u32, u32, Vec<u8>)> {
        None
    }

    /// The finished-download history, newest first. Called each frame on the
    /// Historial tab, so implementations should keep it cheap. Default: empty.
    fn history(&self) -> Vec<HistoryEntry> {
        Vec::new()
    }

    /// Consume a saved preferences blob pushed by the platform at startup, to
    /// restore across launches. Opaque to the engine; the UI encodes/decodes it.
    /// Default: never any (nothing persisted).
    fn take_prefs(&self) -> Option<String> {
        None
    }

    /// Persist the current preferences blob (fired only when it changes).
    /// Default: no-op (that platform doesn't persist UI prefs here).
    fn save_prefs(&self, _blob: &str) {}

    /// Consume the device locale code (e.g. "es"), pushed once at startup, to
    /// seed the initial language before any persisted choice. Default: none.
    fn take_lang(&self) -> Option<String> {
        None
    }

    /// The current download folder to display in Settings, or None for the
    /// platform default. Default: none (desktop manages its own location).
    fn download_dir(&self) -> Option<String> {
        None
    }

    /// Persist a new download folder chosen in the in-app browser. Default: no-op.
    fn set_download_dir(&self, _path: &str) {}

    /// Ask the platform to check for a newer release (Android: fetch latest.json).
    /// Default: no-op (the desktop has its own updater).
    fn check_update(&self) {}

    /// A newer release the check found, as `version` (for the update banner), read
    /// once. Default: none.
    fn take_update(&self) -> Option<String> {
        None
    }

    /// Download, verify (minisign) and install the pending update. Default: no-op.
    fn install_update(&self) {}

    /// Progress of an update install in flight (Android): `Some(pct)` where
    /// `0..=99` is the download percent, `100` means it's been handed to the
    /// system installer, and a negative value means it failed; `None` when no
    /// install is running. Lets the update toast show a live state instead of
    /// looking like nothing happened. Default: none.
    fn update_progress(&self) -> Option<i32> {
        None
    }

    /// Whether the first-launch welcome/permissions flow should run, read once at
    /// startup (Android: true until the user finishes it). Default: never.
    fn take_onboarding(&self) -> bool {
        false
    }
    /// Onboarding actions (Android): ask for the notification permission, open the
    /// all-files-access screen, and mark the flow finished so it won't show again.
    fn onboard_notifications(&self) {}
    fn onboard_storage(&self) {}
    fn onboard_done(&self) {}

    /// Whether the app is exempt from the OS battery optimizer (Android):
    /// `Some(true)` exempt, `Some(false)` still restricted, `None` unknown / not
    /// applicable. The background update check only runs reliably when exempt, so
    /// Settings and the onboarding surface this. Default: none.
    fn battery_unrestricted(&self) -> Option<bool> {
        None
    }
    /// Ask the OS to exempt the app from battery optimization (Android: the
    /// system "allow background activity / ignore battery optimizations" dialog).
    /// Default: no-op.
    fn request_battery_exemption(&self) {}

    /// Tell the platform whether the UI currently has a full-screen overlay open
    /// (terms/licenses, the folder browser, the tag panel, onboarding past its
    /// first step). On Android this lets the hardware Back button close the
    /// overlay instead of leaving the app. Called only when the state changes.
    fn set_overlay(&self, _open: bool) {}
    /// Consume a pending "go back" request from the platform's Back button, read
    /// once per frame. When true, the UI closes its top-most overlay. Default:
    /// never (platforms without a Back button).
    fn take_back(&self) -> bool {
        false
    }

    /// A short status for the in-app update check, shown on the Settings update
    /// row: "checking" while a check runs, "uptodate" when none was found, or
    /// "available" when a newer one was. Empty before any check. Default: empty.
    fn update_status(&self) -> String {
        String::new()
    }

    /// Enable or disable the platform's system notifications (a finished
    /// download, a newer release). The UI calls it once at startup and whenever
    /// the toggle changes. Default: no-op (that platform doesn't notify here).
    fn set_notifications(&self, _on: bool) {}

    /// Enable/disable the aria2c external downloader (opt-in, off by default).
    /// The UI calls it once at startup and whenever the toggle changes. Default:
    /// no-op (that platform has no aria2c).
    fn set_aria2c(&self, _on: bool) {}

    /// Enable/disable auto-detecting a copied link (opt-in, off by default). When
    /// on, the platform may, on returning to the foreground, read a URL from the
    /// clipboard and offer it via [`Self::take_clipboard`]. The UI calls this
    /// whenever the toggle changes. Default: no-op.
    fn set_clipboard_detect(&self, _on: bool) {}

    /// A URL the platform auto-detected on the clipboard since the last frame
    /// (only when clipboard detection is on), to prefill the Inicio bar if it's
    /// empty. Distinct from the paste button and from a share. Default: none.
    fn take_clipboard(&self) -> Option<String> {
        None
    }

    /// Push the localized notification strings to the platform, so a system
    /// notification reads in the UI's current language. The `blob` is a
    /// U+001F-joined list in a fixed order (download done/failed, update
    /// title/body, …). The UI calls it at startup and on a language change.
    /// Default: no-op.
    fn set_notification_strings(&self, _blob: &str) {}

    /// Consume a request (from tapping the "new version" notification) to show
    /// the in-app update. Returns true once when pending. Default: never.
    fn take_show_update(&self) -> bool {
        false
    }

    /// Run a live search for `query` on `source` ("youtube"/"soundcloud"); results
    /// arrive via `take_search`. Default: no-op.
    fn search(&self, _query: &str, _source: &str) {}
    /// Read the system clipboard into the Inicio bar (the paste button). The
    /// platform reads it and hands the text back as a shared URL; a platform
    /// that can't read it on demand leaves this a no-op.
    fn paste_clipboard(&self) {}

    /// Search results that finished since the last frame, if any. Default: none.
    fn take_search(&self) -> Option<Vec<SearchHit>> {
        None
    }
    /// Search results' thumbnails that arrived since the last call, as
    /// `(hit url, width, height, rgba)`; they come after the results themselves.
    fn take_search_thumbs(&self) -> Vec<(String, u32, u32, Vec<u8>)> {
        Vec::new()
    }

    /// The app's brand logo as `(width, height, row-major RGBA8)`, for the Inicio
    /// header. The UI loads it into a texture once. Default: none (a drawn mark is
    /// used instead).
    fn take_logo(&self) -> Option<(u32, u32, Vec<u8>)> {
        None
    }

    /// Whether the system is in dark mode, for the "System" theme. Default:
    /// unknown (the UI stays dark).
    fn system_dark(&self) -> Option<bool> {
        None
    }

    /// The theme in force changed (and once at startup): a platform drawing
    /// its own system bars over the UI matches their icons to it.
    fn theme_changed(&self, _dark: bool) {}

    /// Open a history entry's file in the app the system picks for it.
    fn history_open(&self, _id: &str) {}
    /// Share a history entry's file through the system share sheet.
    fn history_share(&self, _id: &str) {}
    /// Remove one entry from the history (the file stays where it is).
    fn history_remove(&self, _id: &str) {}

    /// Search the music catalogue for a history entry's audio file (manual
    /// re-tag). `query` is the user's text ("Artist - Title"), or empty to guess
    /// from the filename. Candidates arrive via [`Self::take_tag_candidates`].
    /// Android only.
    fn tag_search(&self, _id: &str, _query: &str) {}
    /// Catalogue candidates that finished since the last frame, if any.
    fn take_tag_candidates(&self) -> Option<Vec<TagResult>> {
        None
    }

    /// Consume a pending "offer to tag this just-finished audio download"
    /// signal as `(history id, title, artist)`, pushed by the platform when an
    /// Inicio audio download completes. The UI shows a dismissible prompt that,
    /// when tapped, opens the tag panel for that entry. Default: never any.
    fn take_tag_offer(&self) -> Option<(String, String, String)> {
        None
    }
    /// Apply chosen/edited tags to a history entry's file. `fields` is a
    /// U+001F-delimited record in this order: title, artist, album, year,
    /// cover_url (NOT JSON). Write tags + cover, relocate into Artist/Album if
    /// that's on, and update the entry. Android only.
    fn tag_apply(&self, _id: &str, _fields: &str) {}
    /// Empty the history (the files stay where they are).
    fn history_clear(&self) {}
    /// Load a card's thumbnail: `key` is "h:" plus a history entry's id or "q:"
    /// plus a queue item's. It arrives through [`DownloadEngine::take_thumbs`].
    fn request_thumb(&self, _key: &str) {}
    /// Card thumbnails that arrived since the last call, as
    /// `(key, width, height, rgba)`.
    fn take_thumbs(&self) -> Vec<(String, u32, u32, Vec<u8>)> {
        Vec::new()
    }

    /// The app's version ("1.4.0"), empty if unknown.
    fn app_version(&self) -> String {
        String::new()
    }
    /// The downloader's own yt-dlp version, empty when the platform doesn't
    /// manage one (the Ajustes yt-dlp section only shows with one).
    fn ytdlp_version(&self) -> String {
        String::new()
    }
    /// The last yt-dlp action's state: "updating", "updated", "uptodate",
    /// "failed", "clearing", "cleared" or empty.
    fn ytdlp_status(&self) -> String {
        String::new()
    }
    /// Update yt-dlp now (after any download in progress).
    fn ytdlp_update(&self) {}
    /// Clear yt-dlp's cache (after any download in progress).
    fn ytdlp_clear_cache(&self) {}
    /// Open a web page in the system browser.
    fn open_url(&self, _url: &str) {}

    /// Stop a queued or running download.
    fn queue_cancel(&self, _id: &str) {}
    /// Start a failed or canceled download again.
    fn queue_retry(&self, _id: &str) {}
    /// Take a finished download off the queue.
    fn queue_remove(&self, _id: &str) {}
    /// Take every finished, failed and canceled download off the queue.
    fn queue_clear_finished(&self) {}
}
