#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(not(windows), test))]
mod demo_audio;
mod engine;
mod model;
mod ui;
#[cfg(windows)]
mod windows_audio;
mod worker;

use eframe::egui::{self, CentralPanel, ViewportBuilder};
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

struct App(ui::Mixer);

impl eframe::App for App {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.0.collect_released();
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        CentralPanel::default().show(ui, |ui| self.0.show(ui));
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.0.save();
    }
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
            .with_inner_size([1000.0, 460.0])
            .with_min_inner_size([800.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native(
        "AudioMixr",
        options,
        Box::new(move |cc| {
            let (tx, rx) = mpsc::channel();
            let shared = Arc::new(Mutex::new(Ok(Default::default())));
            let ctx = cc.egui_ctx.clone();
            worker::spawn(connect, config.clone(), rx, shared.clone(), move || ctx.request_repaint());
            Ok(Box::new(App(ui::Mixer::new(config, path, tx, shared, file_error))))
        }),
    )
}
