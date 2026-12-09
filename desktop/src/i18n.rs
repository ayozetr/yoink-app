// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The UI translations are single-sourced in the shared `yoink-ui` crate so the
//! desktop and Android apps share one table. This is a thin re-export; see
//! `yoink_ui::i18n` for `Lang`, `tl(lang, key)` and `detect()`.

pub use yoink_ui::i18n::*;

/// Auto-detect the UI language from the OS, for the "System" language option.
///
/// Uses the OS-native locale (`GetUserDefaultLocaleName` on Windows, `CFLocale`
/// on macOS, `LANG`/`LC_*` on Linux) via `sys-locale`, which is what makes
/// detection work on Windows and macOS — there the POSIX env vars the shared
/// [`yoink_ui::i18n::detect`] reads are usually unset, so it would always fall
/// back to English. The env-var scan stays as the last resort.
pub fn detect_lang() -> Lang {
    sys_locale::get_locale()
        .and_then(|code| yoink_ui::i18n::from_locale(&code))
        .unwrap_or_else(yoink_ui::i18n::detect)
}
