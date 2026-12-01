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

/// Where Android keeps a font for each script the bundled ones lack.
const SYSTEM_FALLBACKS: &[&[&str]] = &[
    // Emoji first, so symbols they share with the script fonts (❤, ☀…) come in
    // color; drawn through epaint's color_fonts.
    &["/system/fonts/NotoColorEmoji.ttf"],
    &["/system/fonts/NotoColorEmojiFlags.ttf"],
    &["/system/fonts/NotoSansCJK-Regular.ttc", "/system/fonts/DroidSansFallback.ttf"],
    &[
        "/system/fonts/NotoSansDevanagari-VF.ttf",
        "/system/fonts/NotoSansDevanagari-Regular.otf",
        "/system/fonts/NotoSansDevanagari-Regular.ttf",
    ],
    &["/system/fonts/NotoNaskhArabic-Regular.ttf"],
    &["/system/fonts/NotoSansHebrew-Regular.ttf"],
    &["/system/fonts/NotoSansThai-Regular.ttf"],
];

/// Register Inter (UI) and Gloock (titles). Call once, before the first frame.
/// The system's fallbacks for other scripts (yoink_ui::fonts) are read on a
/// thread of their own and swapped in when ready, so they don't delay startup.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut fonts = definitions();
        if yoink_ui::fonts::add_system_fallbacks(&mut fonts, SYSTEM_FALLBACKS) {
            ctx.set_fonts(fonts);
            ctx.request_repaint();
        }
    });
}

/// The bundled fonts: Inter leading the UI, Gloock for titles.
fn definitions() -> FontDefinitions {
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
        .insert(
            FontFamily::Name("display".into()),
            // Inter covers what Gloock lacks (Cyrillic and Greek titles).
            vec!["gloock".to_owned(), "inter".to_owned()],
        );
    // Semibold emphasis, falling back to Inter for any missing glyph.
    fonts.families.insert(
        FontFamily::Name("semibold".into()),
        vec!["inter-semibold".to_owned(), "inter".to_owned()],
    );
    fonts
}
