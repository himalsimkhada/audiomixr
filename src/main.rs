#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod activity;
mod app;
#[cfg(windows)]
mod app_info;
#[cfg(any(not(windows), test))]
mod demo_audio;
#[cfg_attr(windows, path = "desktop_windows.rs")]
#[cfg_attr(not(windows), path = "desktop_demo.rs")]
mod desktop;
mod engine;
mod meters;
mod model;
mod raster;
mod shortcut;
mod theme;
mod ui;
mod updater;
mod window;
#[cfg(windows)]
mod windows_audio;
mod worker;

use app::{Action, State};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
};
use worker::Message;

#[cfg(not(windows))]
fn connect(_changes: Sender<Message>) -> Result<demo_audio::DemoAudio, String> {
    Ok(demo_audio::DemoAudio::new())
}
#[cfg(windows)]
use windows_audio::WindowsAudio;
#[cfg(windows)]
fn connect(changes: Sender<Message>) -> Result<WindowsAudio, String> {
    WindowsAudio::new(changes)
}

/// `%APPDATA%\AudioMixr\config.json`, or the temp folder for the demo.
fn config_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("AudioMixr")
        .join("config.json")
}

fn main() -> Result<(), String> {
    let has_arg = |name: &str| std::env::args().any(|arg| arg == name);
    let Some(instance) = desktop::Instance::claim(has_arg("--restarted")) else {
        return Ok(()); // the running copy shows itself instead
    };
    desktop::init();
    // Given when Windows starts AudioMixr, and when it closes to the tray.
    let in_background = has_arg("--startup");
    // Keeps starting with Windows right if the exe was moved.
    desktop::refresh_startup();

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

    let notifier = app::Notifier::default();
    let (changes, receiver) = mpsc::channel();
    let shared = Arc::new(Mutex::new(Ok(Default::default())));
    let meters = Arc::new(meters::Meters::default());
    let audio_changes = changes.clone();
    worker::spawn(
        move || connect(audio_changes),
        config.clone(),
        receiver,
        shared.clone(),
        meters.clone(),
        notifier.clone(),
    );

    let update = updater::Shared::default();
    updater::clean_up();

    let (act, actions) = mpsc::channel();
    let wake = notifier.clone();
    let act = move |action| {
        let _ = act.send(action);
        wake.wake();
    };
    let show = act.clone();
    instance.on_show_request(move || show(Action::Show));
    let taken = Arc::default();
    let hotkeys = desktop::Hotkeys::new(act.clone(), Arc::clone(&taken));
    let tray = desktop::Tray::new(act);

    let mut mixer = ui::Mixer::new(config, path, changes, shared, meters, update, file_error);
    mixer.taken = taken;
    let mut state = State {
        mixer,
        actions,
        hotkeys,
        listening: Vec::new(),
        tray,
        tray_shown: false,
        quitting: false,
        minimize: false,
    };
    state.update_tray();
    state.update_hotkeys();
    let mut in_tray = in_background && state.tray_shown;
    state.minimize = in_background && !in_tray;
    let mut events = None; // made late, as the tray does fine without
    loop {
        if in_tray {
            loop {
                let State { mixer, actions, .. } = &mut state;
                match desktop::wait_in_tray(actions, || mixer.collect_released()) {
                    Action::Show => break,
                    Action::Quit => return Ok(()),
                    Action::Mute(shortcut) => mixer.toggle_mute(shortcut),
                }
            }
        }
        let events = match &mut events {
            Some(events) => events,
            none => none.insert(window::new_loop()?),
        };
        app::run_window(events, &mut state, &notifier)?;
        state.update_tray();
        let mixer = &state.mixer;
        in_tray = state.tray_shown;
        if state.quitting || !(in_tray || mixer.restart) {
            return Ok(());
        }
        if mixer.updating() {
            continue; // let the update finish in this copy
        }
        // Graphics memory stays in use even after the window has closed, so
        // hand over to a fresh copy, which has never opened one. It also picks
        // up an installed update.
        let mut args = vec!["--restarted"];
        if !mixer.restart {
            args.push("--startup");
        }
        let started = std::env::current_exe()
            .and_then(|exe| std::process::Command::new(exe).args(args).spawn());
        if started.is_ok() || !in_tray {
            return Ok(());
        }
    }
}
