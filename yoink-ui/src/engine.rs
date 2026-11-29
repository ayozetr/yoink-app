// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The seam between the shared UI and each platform's download machinery.
//!
//! The UI is written once against this trait. Desktop will back it with the
//! axum/`yoink-core` backend (REST/WebSocket); Android backs it with
//! youtubedl-android driven over JNI. Neither implementation lives here.

/// A platform's download engine, as the shared UI sees it.
pub trait DownloadEngine {
    /// Begin downloading `url`. Must not block the UI thread; progress is
    /// surfaced separately via [`DownloadEngine::progress_lines`].
    fn start_download(&self, url: &str);

    /// The current progress log, oldest line first. Called every frame while a
    /// download runs, so implementations should make this cheap.
    fn progress_lines(&self) -> Vec<String>;
}
