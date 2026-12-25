//! Runs the window. In the tray there is no window at all, to save memory;
//! `main` opens one when asked.

use crate::{desktop::Tray, theme, ui::Mixer};
use eframe::egui::{Context, Ui, ViewportBuilder, ViewportCommand};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex, mpsc::Receiver},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Show,
    Quit,
}

/// Lets other threads redraw the window, if there is one right now.
#[derive(Clone, Default)]
pub struct Notifier(Arc<Mutex<Option<Context>>>);

impl Notifier {
    pub fn wake(&self) {
        // Copied out first: a repaint must not run while the lock is held.
        let ctx = self.0.lock().unwrap().clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }
}

pub struct State {
    pub mixer: Mixer,
    pub actions: Receiver<Action>,
    pub tray: Option<Tray>,
    pub tray_shown: bool,
    pub quitting: bool,
    /// Start minimised, when opened by Windows without a tray icon.
    pub minimize: bool,
}

impl State {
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
pub fn run_window(state: &Rc<RefCell<State>>, notifier: &Notifier) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("AudioMixr")
            .with_icon(theme::window_icon())
            .with_inner_size([1040.0, 600.0])
            .with_min_inner_size([860.0, 480.0]),
        ..Default::default()
    };
    let app = App(state.clone());
    let result = eframe::run_native(
        "AudioMixr",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            *notifier.0.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    );
    *notifier.0.lock().unwrap() = None;
    let mixer = &mut state.borrow_mut().mixer;
    mixer.save();
    mixer.forget_window();
    result
}

struct App(Rc<RefCell<State>>);

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let state = &mut *self.0.borrow_mut();
        state.mixer.collect_released();
        state.update_tray();
        while let Ok(action) = state.actions.try_recv() {
            match action {
                Action::Show => {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                Action::Quit => {
                    state.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if state.mixer.restart {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if std::mem::take(&mut state.minimize) {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.0.borrow_mut().mixer.window(ui);
    }
}
