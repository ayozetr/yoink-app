// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The app's typefaces, matching the desktop: **Inter** for the interface and
//! **Gloock** for display titles. Without this the Android build falls back to
//! egui's built-in fonts (no Gloock), so the UI doesn't match the design. The
//! TTFs are the same bundled files the desktop embeds.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

const INTER: &[u8] = include_bytes!("../../../desktop/assets/fonts/Inter-Regular.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../../../desktop/assets/fonts/Inter-SemiBold.ttf");
const GLOOCK: &[u8] = include_bytes!("../../../desktop/assets/fonts/Gloock-Regular.ttf");

/// The custom family name for display titles (Gloock).
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// Register Inter (UI) and Gloock (titles). Call once, before the first frame.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("inter".to_owned(), Arc::new(FontData::from_static(INTER)));
    fonts.font_data.insert(
        "inter-semibold".to_owned(),
        Arc::new(FontData::from_static(INTER_SEMIBOLD)),
    );
    fonts
        .font_data
        .insert("gloock".to_owned(), Arc::new(FontData::from_static(GLOOCK)));

    // Inter leads the proportional family; egui's built-ins stay as fallback.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    // A dedicated family for display titles.
    fonts
        .families
        .insert(FontFamily::Name("display".into()), vec!["gloock".to_owned()]);
    // Semibold emphasis, falling back to Inter for any missing glyph.
    fonts.families.insert(
        FontFamily::Name("semibold".into()),
        vec!["inter-semibold".to_owned(), "inter".to_owned()],
    );

    ctx.set_fonts(fonts);
}
