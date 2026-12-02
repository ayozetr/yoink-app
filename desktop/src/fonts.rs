// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The app's typefaces, matching the web UI: **Inter** for the interface and
//! **Gloock** for display titles (`font-display`). Both are bundled (converted
//! from the project's `@fontsource` woff2 to TTF) and registered on startup.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

const INTER: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const GLOOCK: &[u8] = include_bytes!("../assets/fonts/Gloock-Regular.ttf");

/// The custom family name for display titles (Gloock).
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// The custom family name for semibold UI text (Inter SemiBold) — egui's default
/// fonts have no bold face, so a real weight is bundled for emphasis.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Register Inter (UI) and Gloock (titles). Call once, before the first frame.
/// Where Linux, Windows and macOS keep a font for each script the bundled ones
/// lack (emoji, CJK, Devanagari, Arabic, Hebrew, Thai); see yoink_ui::fonts.
const SYSTEM_FALLBACKS: &[&[&str]] = &[
    // Emoji first, so symbols they share with the script fonts (❤, ☀…) come in
    // color; drawn through epaint's color_fonts.
    &[
        "/usr/share/fonts/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf",
        "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
        "/usr/share/fonts/joypixels/JoyPixels.ttf",
        "C:\\Windows\\Fonts\\seguiemj.ttf",
        "/System/Library/Fonts/Apple Color Emoji.ttc",
    ],
    &[
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ],
    // Windows has no single CJK face: Japanese and Korean come separately.
    &[
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "C:\\Windows\\Fonts\\meiryo.ttc",
    ],
    &["C:\\Windows\\Fonts\\malgun.ttf"],
    &[
        "/usr/share/fonts/noto/NotoSansDevanagari-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
        "/usr/share/fonts/google-noto/NotoSansDevanagari-Regular.ttf",
        "/usr/share/fonts/google-noto-vf/NotoSansDevanagari[wght].ttf",
        "C:\\Windows\\Fonts\\Nirmala.ttf",
        "/System/Library/Fonts/Kohinoor.ttc",
    ],
    &[
        "/usr/share/fonts/noto/NotoNaskhArabic-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoNaskhArabic-Regular.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ],
    &[
        "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
    ],
    &[
        "/usr/share/fonts/noto/NotoSansThai-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
        "C:\\Windows\\Fonts\\LeelawUI.ttf",
    ],
];

/// Register Inter (UI) and Gloock (titles). The system's fallbacks for other
/// scripts are read on a thread of their own and swapped in when ready, so they
/// don't delay the first frame.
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

    // Inter leads the proportional family; egui's built-in fonts stay as fallback
    // for any glyph Inter lacks.
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());

    // A dedicated family for titles.
    // Inter covers what Gloock lacks (Cyrillic and Greek titles).
    fonts.families.insert(
        FontFamily::Name("display".into()),
        vec!["gloock".to_owned(), "inter".to_owned()],
    );

    // Semibold emphasis; fall back to egui's default fonts for missing glyphs.
    fonts.families.insert(
        FontFamily::Name("semibold".into()),
        vec!["inter-semibold".to_owned(), "inter".to_owned()],
    );
    fonts
}
