// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres

//! The shared Yoink screen, rendered the same on desktop and mobile.
//!
//! This is deliberately eframe-agnostic: it takes an [`egui::Context`] and a
//! [`DownloadEngine`], so each platform wraps it in its own `eframe::App` while
//! bringing its own eframe feature set. Today this is the minimal skeleton
//! screen; the real Yoink screens move here incrementally.

use crate::engine::DownloadEngine;
use std::time::Duration;

/// UI-only state for the shared screen (no platform types).
#[derive(Default)]
pub struct YoinkApp {
    pub url: String,
}

impl YoinkApp {
    /// Render one frame into the root `Ui` that eframe 0.37 hands to
    /// `eframe::App::ui`. Platform-agnostic: desktop and Android both call this.
    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &dyn DownloadEngine) {
        ui.add_space(40.0);
        ui.heading("Yoink");
        ui.label("UI egui compartida · escritorio + móvil");
        ui.separator();

        ui.horizontal(|ui| {
            ui.label("URL:");
            ui.add(
                egui::TextEdit::singleline(&mut self.url)
                    .hint_text("https://…")
                    .desired_width(f32::INFINITY),
            );
        });
        ui.add_space(8.0);
        if ui.button("⬇  Descargar").clicked() && !self.url.trim().is_empty() {
            engine.start_download(self.url.trim());
        }

        ui.add_space(12.0);
        ui.separator();
        ui.label("Progreso:");
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in engine.progress_lines() {
                    ui.monospace(line);
                }
            });

        ui.ctx()
            .request_repaint_after(Duration::from_millis(200));
    }
}
