// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Audio auto-tagging. The implementation lives in the shared `yoink-tag` crate
//! so the Android engine can reuse it verbatim (the download there runs through
//! youtubedl-android, but the catalogue lookup, cover + tag writing and LRCLIB
//! lyrics are identical). This is a thin re-export; see `yoink-tag/src/lib.rs`.

pub use yoink_tag::*;
