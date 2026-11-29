// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The design system — Yoink's "Flat Minimal" look expressed as typed tokens.
//!
//! The palette and the egui mapping now live in the shared [`yoink_ui`] crate so
//! the desktop and the Android app render from one source of truth. This module
//! is a thin desktop-facing shim: it re-exports the shared tokens and wires the
//! desktop's own display font (Gloock) into the shared [`apply`].

pub use yoink_ui::theme::{palette, Palette};

/// Map the palette onto egui's style for the whole app. Call on startup and
/// whenever the theme toggles. Passes the desktop's Gloock display family to the
/// shared implementation (mobile passes its own).
pub fn apply(ctx: &egui::Context, dark: bool) {
    yoink_ui::theme::apply(ctx, dark, crate::fonts::display());
}
