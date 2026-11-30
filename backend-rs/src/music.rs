// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Music-import resolvers (Spotify/Deezer/Apple/Tidal/Amazon → track metadata).
//! The implementation lives in the shared `yoink-music` crate so the Android
//! engine can reuse it verbatim. Thin re-export; see `yoink-music/src/music.rs`.

pub use yoink_music::music::*;
