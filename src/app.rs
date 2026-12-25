//! Runs the window. In the tray there is no window at all, to save memory;
//! `main` opens one when asked.

use crate::{
    desktop::{Hotkeys, Tray},
    shortcut::Shortcut,
    theme,
    ui::Mixer,
    window::{self, Contents, Request},
};
use egui::{Context, Ui};
use std::{
    sync::{Arc, Mutex, mpsc::Receiver},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Show,
    Quit,
    /// Mutes the channel with this shortcut, or unmutes it.
    #[cfg_attr(not(windows), allow(dead_code))]
    Mute(Shortcut),
}

/// Lets other threads redraw the window, if there is one right now.
#[derive(Clone, Default)]
pub struct Notifier(Arc<Mutex<Option<Context>>>);

impl Notifier {
    #[cfg(test)]
    pub fn with_window() -> Self {
        Self(Arc::new(Mutex::new(Some(Context::default()))))
    }

    pub fn has_window(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }

    pub fn wake(&self) {
        self.wake_after(Duration::ZERO);
    }

    /// For the moving lines. egui draws twice when asked to draw at once, but
    /// only once when there is any delay.
    pub fn wake_once(&self) {
        self.wake_after(Duration::from_millis(1));
    }

    fn wake_after(&self, delay: Duration) {
        // Copied out first: a repaint must not run while the lock is held.
        let ctx = self.0.lock().unwrap().clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint_after(delay);
        }
    }
}

pub struct State {
    pub mixer: Mixer,
    pub actions: Receiver<Action>,
    pub hotkeys: Hotkeys,
    /// What `hotkeys` listens for.
    pub listening: Vec<Shortcut>,
    pub tray: Option<Tray>,
    pub tray_shown: bool,
    pub quitting: bool,
    /// Start minimised, when opened by Windows without a tray icon.
    pub minimize: bool,
}

impl State {
    /// Listens for the shortcuts in use. Costs nothing until one is pressed.
    pub fn update_hotkeys(&mut self) {
        let wanted = self.mixer.shortcuts();
        if wanted != self.listening {
            self.hotkeys.listen(wanted.clone());
            self.listening = wanted;
        }
    }

    /// Shows or removes the tray icon to match the setting. `tray_shown` stays
    /// false if the icon cannot be shown; closing the window then quits, since
    /// there would be no way back to it.
    pub fn update_tray(&mut self) {
        let wanted = self.mixer.config.settings.show_in_tray;
        if let Some(tray) = &self.tray
            && wanted != self.tray_shown
        {
            self.tray_shown = tray.set_visible(wanted) && wanted;
        }
    }
}

/// Shows the window and returns once it has closed.
pub fn run_window(
    events: &mut window::Loop,
    state: &mut State,
    notifier: &Notifier,
) -> Result<(), String> {
    let ctx = Context::default();
    theme::apply(&ctx);
    *notifier.0.lock().unwrap() = Some(ctx.clone());
    state.mixer.window_opened();
    let result = window::run(events, ctx, state);
    *notifier.0.lock().unwrap() = None;
    state.mixer.save();
    state.mixer.forget_window();
    result
}

impl Contents for State {
    fn poll(&mut self) -> Option<Request> {
        self.mixer.collect_released();
        self.update_tray();
        self.update_hotkeys();
        if self.mixer.restart {
            return Some(Request::Close);
        }
        if std::mem::take(&mut self.minimize) {
            return Some(Request::Minimize);
        }
        match self.actions.try_recv().ok()? {
            Action::Show => Some(Request::Show),
            Action::Mute(shortcut) => {
                self.mixer.toggle_mute(shortcut);
                None
            }
            Action::Quit => {
                self.quitting = true;
                Some(Request::Close)
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui) {
        self.mixer.window(ui);
    }
}
