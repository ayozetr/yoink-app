// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! YouTube match scorer. The implementation lives in the shared `yoink-music`
//! crate so the Android engine can reuse it verbatim when matching a resolved
//! track to a YouTube candidate. Thin re-export; see `yoink-music/src/matching.rs`.

pub use yoink_music::matching::*;
