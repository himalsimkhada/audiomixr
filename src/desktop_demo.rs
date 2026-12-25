//! Stand-ins for the Windows desktop features, for other systems and tests.

use crate::{
    app::Action,
    shortcut::{Shortcut, Taken},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
};

pub fn init() {}

pub fn wait_in_tray(actions: &Receiver<Action>, _tick: impl FnMut()) -> Action {
    actions.recv().unwrap_or(Action::Quit)
}

pub struct Instance;

impl Instance {
    pub fn claim(_wait: bool) -> Option<Self> {
        Some(Self)
    }
    pub fn on_show_request(self, _show: impl Fn() + Send + 'static) {}
}

pub struct Tray;

impl Tray {
    /// There is no tray here, so closing the window quits.
    pub fn new(_act: impl Fn(Action) + Clone + Send + Sync + 'static) -> Option<Self> {
        None
    }
    pub fn set_visible(&self, _visible: bool) -> bool {
        false
    }
}

pub struct Hotkeys;

impl Hotkeys {
    pub fn new(_act: impl Fn(Action) + Send + 'static, _taken: Taken) -> Self {
        Self
    }
    pub fn listen(&self, _shortcuts: Vec<Shortcut>) {}
}

pub fn refresh_startup() {}

static STARTUP: AtomicBool = AtomicBool::new(false);

pub fn startup_enabled() -> bool {
    STARTUP.load(Ordering::Relaxed)
}

pub fn set_startup(enabled: bool) -> Result<(), String> {
    STARTUP.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// Seconds since 1970 will do here.
pub fn clock() -> String {
    let now = std::time::SystemTime::UNIX_EPOCH.elapsed();
    now.unwrap_or_default().as_secs().to_string()
}

/// Not measured here.
pub fn cpu_time() -> std::time::Duration {
    std::time::Duration::ZERO
}

pub fn open(_file: &std::path::Path) {}
