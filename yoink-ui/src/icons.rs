// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The Lucide line icons the shared screen uses, taken from the desktop app's
//! bundled set (`desktop/assets/icons`, white stroke) and tinted at paint time.
//! The platform installs an SVG image loader (`egui_extras`) at startup; without
//! one the icon simply doesn't paint.

use egui::{Color32, Image, Vec2};

macro_rules! svg {
    ($file:literal) => {
        (
            concat!("bytes://yoink-ui/", $file, ".svg"),
            include_bytes!(concat!("../../desktop/assets/icons/", $file, ".svg")) as &[u8],
        )
    };
}

/// An icon by name ("home", "queue", "history", "settings", "paste", "play",
/// "share", "redownload", "trash", "music", "video", "search", "x", "check",
/// "folder", "chevron-right", "chevron-up"), `size`
/// points square, tinted `color`.
pub fn img(name: &str, size: f32, color: Color32) -> Image<'static> {
    let (uri, bytes) = match name {
        "home" => svg!("house"),
        "queue" => svg!("list-music"),
        "history" => svg!("history"),
        "settings" => svg!("settings"),
        "paste" => svg!("clipboard"),
        "play" => svg!("play"),
        "share" => svg!("share-2"),
        "redownload" => svg!("rotate-ccw"),
        "trash" => svg!("trash-2"),
        "music" => svg!("music"),
        "video" => svg!("video"),
        "search" => svg!("search"),
        "x" => svg!("x"),
        "check" => svg!("circle-check-big"),
        "folder" => svg!("folder-open"),
        "chevron-right" => svg!("chevron-right"),
        "chevron-up" => svg!("chevron-up"),
        "chevron-down" => svg!("chevron-down"),
        "tag" => svg!("tag"),
        "bell" => svg!("bell"),
        "download" => svg!("download"),
        "plus" => svg!("plus"),
        "sliders" => svg!("sliders-horizontal"),
        _ => svg!("circle-help"),
    };
    Image::from_bytes(uri, bytes)
        .tint(color)
        .fit_to_exact_size(Vec2::splat(size))
}
