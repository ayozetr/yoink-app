// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The UI translations are single-sourced in the shared `yoink-ui` crate so the
//! desktop and Android apps share one table. This is a thin re-export; see
//! `yoink_ui::i18n` for `Lang`, `tl(lang, key)` and `detect()`.

pub use yoink_ui::i18n::*;
