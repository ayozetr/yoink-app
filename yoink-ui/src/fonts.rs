// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! Fallback typefaces from the system for what the bundled fonts lack: color
//! emoji (drawn with epaint's color_fonts feature, which the platforms turn
//! on), and other scripts. Inter and egui's own fonts cover Latin, Greek and
//! Cyrillic, so emoji, the Chinese, Japanese, Korean and Hindi language names
//! (and UI), and titles in those or in Arabic, Hebrew or Thai, would show as
//! empty boxes. Nothing is bundled for them (a CJK font alone is tens of
//! megabytes): each platform lists where its system keeps one, and the first
//! file that exists in each group is used.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// Append to every family of `fonts` the first existing file of each group of
/// `candidates` (alternative paths for one script; a `.ttc` uses its first face).
/// Returns whether any was added. Reads the files, so call it off the UI thread.
pub fn add_system_fallbacks(fonts: &mut FontDefinitions, candidates: &[&[&str]]) -> bool {
    let mut added = Vec::new();
    for group in candidates {
        let Some((path, bytes)) = group
            .iter()
            .find_map(|p| std::fs::read(p).ok().map(|b| (*p, b)))
        else {
            continue;
        };
        let name = format!("system:{path}");
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
        added.push(name);
    }
    if added.is_empty() {
        return false;
    }
    let families: Vec<FontFamily> = fonts.families.keys().cloned().collect();
    for family in families {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.extend(added.iter().cloned());
        }
    }
    true
}
