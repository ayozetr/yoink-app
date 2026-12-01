// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Shared Yoink UI: design tokens, screens, and the engine abstraction, used by
//! both the desktop app and the Android app. Platform binaries bring their own
//! `eframe` and implement [`DownloadEngine`].

pub mod app;
pub mod engine;
pub mod fonts;
pub mod i18n;
pub mod icons;
pub mod text;
pub mod theme;

pub use app::YoinkApp;
pub use engine::{
    DownloadEngine, DownloadRequest, HistoryEntry, QueueItem, QueueState, SearchHit, TagResult,
    VideoInfo,
};
pub use i18n::{tl, Lang};
