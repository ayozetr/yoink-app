// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The seam between the shared UI and each platform's download machinery.
//!
//! The UI is written once against this trait. Desktop will back it with the
//! axum/`yoink-core` backend (REST/WebSocket); Android backs it with
//! youtubedl-android driven over JNI. Neither implementation lives here.

/// Resolved metadata for a URL, shown on Inicio once it's analyzed and before
/// anything is downloaded. Thumbnails arrive in a later pass.
#[derive(Clone, Default)]
pub struct VideoInfo {
    pub title: String,
    pub uploader: String,
    /// Preformatted runtime, e.g. "3:33" or "1:02:45"; empty if unknown.
    pub duration: String,
}

/// A platform's download engine, as the shared UI sees it.
pub trait DownloadEngine {
    /// Begin downloading `url`. Must not block the UI thread; progress is
    /// surfaced separately via [`DownloadEngine::progress_lines`].
    fn start_download(&self, url: &str);

    /// The current progress log, oldest line first. Called every frame while a
    /// download runs, so implementations should make this cheap.
    fn progress_lines(&self) -> Vec<String>;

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
}
