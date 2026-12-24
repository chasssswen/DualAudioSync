#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod autostart;
mod config;
mod controller;
mod theme;
mod tray;
mod widgets;

use std::sync::Arc;

pub const APP_TITLE: &str = "DualAudio Sync";

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    if !tray::acquire_single_instance(APP_TITLE) {
        return Ok(());
    }
    let start_hidden = std::env::args().any(|a| a == "--minimized");

    let icon = egui::IconData {
        rgba: theme::LOGO_RGBA.to_vec(),
        width: 64,
        height: 64,
    };
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_inner_size([840.0, 560.0])
            .with_min_inner_size([640.0, 440.0])
            .with_icon(Arc::new(icon)),
        // Disable WGL SwapInterval blocking (`wglSwapIntervalEXT(1)`): prevents NVIDIA / Windows
        // OpenGL `SwapBuffers` from hanging indefinitely when the monitor sleeps, screen locks,
        // or DWM occludes the window during multi-hour runs. Frame rate is already timer-paced.
        vsync: false,
        ..Default::default()
    };

    eframe::run_native(
        APP_TITLE,
        native_options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(app::DualAudioApp::new(cc, start_hidden)))
        }),
    )
}
