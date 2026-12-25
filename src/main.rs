#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod app_info;
#[cfg(any(not(windows), test))]
mod demo_audio;
mod engine;
mod model;
mod theme;
mod ui;
#[cfg(windows)]
mod windows_audio;
mod worker;

use eframe::egui::ViewportBuilder;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

#[cfg(not(windows))]
fn connect() -> Result<demo_audio::DemoAudio, String> {
    Ok(demo_audio::DemoAudio::new())
}
#[cfg(windows)]
use windows_audio::WindowsAudio;
#[cfg(windows)]
fn connect() -> Result<WindowsAudio, String> {
    WindowsAudio::new()
}

/// `%APPDATA%\AudioMixr\config.json`, or the temp folder for the demo.
fn config_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("AudioMixr")
        .join("config.json")
}

fn main() -> eframe::Result {
    let path = config_path();
    let (config, file_error) = match model::Config::load(&path) {
        Ok(config) => (config, None),
        Err(e) => {
            // Keep the damaged file rather than overwriting it.
            let backup = path.with_extension("bad.json");
            let _ = std::fs::rename(&path, &backup);
            let message = format!("Settings were reset ({e}). Old file: {}", backup.display());
            (model::Config::default(), Some(message))
        }
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("AudioMixr")
            .with_icon(theme::window_icon())
            .with_inner_size([1040.0, 600.0])
            .with_min_inner_size([860.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "AudioMixr",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            let (tx, rx) = mpsc::channel();
            let shared = Arc::new(Mutex::new(Ok(Default::default())));
            let ctx = cc.egui_ctx.clone();
            worker::spawn(connect, config.clone(), rx, shared.clone(), move || {
                ctx.request_repaint()
            });
            Ok(Box::new(ui::Mixer::new(
                config, path, tx, shared, file_error,
            )))
        }),
    )
}
