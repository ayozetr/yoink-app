// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Shared music-import logic reused by the backend and the Android engine:
//! resolving a Spotify/Deezer/Apple/Tidal/Amazon link into track metadata
//! (`music`) and the spotDL-ported scorer that ranks a YouTube candidate
//! against a resolved track (`matching`). Both are pure (no axum, no backend
//! types) and runtime-agnostic — the async resolvers just await reqwest.

pub mod matching;
pub mod music;
