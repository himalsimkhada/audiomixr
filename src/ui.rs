//! The window: a card per channel, with unassigned apps in a tray below.

use crate::activity::Log;
use crate::engine::Report;
use crate::meters::{self, Meters};
use crate::model::{AppInfo, Config, Icon, Level, Lines, MAX_CHANNELS, MAX_NAME, name_from_exe};
use crate::shortcut::{Shortcut, Taken};
use crate::theme::{self, BORDER, CARD, CHIP, CHIP_HOVER, MUTED_TEXT, TEXT, WARNING, bold};
use crate::worker::{Message, Shared};
use crate::{desktop, updater};
use egui::{
    Align, Align2, Button, CentralPanel, Color32, ColorImage, ComboBox, CornerRadius, DragAndDrop,
    Frame, Id, Image, Label, Layout, Margin, ProgressBar, Rect, RichText, ScrollArea, Sense,
    Slider, Stroke, TextureHandle, TextureOptions, Ui, pos2, vec2,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, mpsc::Sender},
};

const GAP: f32 = 12.0;
/// The Default card is lower in a small window.
const TRAY_HEIGHT: std::ops::RangeInclusive<f32> = 178.0..=188.0;
const TRAY_CHIP_WIDTH: f32 = 212.0;

/// Narrower, and the names no longer fit.
const CHANNEL_WIDTH: f32 = 190.0;

/// What is carried while dragging: the exe name.
struct DraggedApp(String);

struct Tile {
    exe: String,
    name: String,
    icon: Option<Arc<Icon>>,
    running: bool,
    playing: bool,
    level: Level,
    error: Option<String>,
}

/// The page for changing the channels themselves.
#[derive(Default)]
struct Editor {
    /// The channel that waits for its new shortcut to be pressed.
    recording: Option<usize>,
    /// The channel whose removal has to be confirmed.
    removing: Option<usize>,
}

pub struct Mixer {
    pub config: Config,
    path: PathBuf,
    changes: Sender<Message>,
    shared: Shared,
    meters: Arc<Meters>,
    /// Whether the lines are moving.
    animating: bool,
    update: updater::Shared,
    unsaved: bool,
    file_error: Option<String>,
    icons: HashMap<String, TextureHandle>,
    settings_open: bool,
    editor: Option<Editor>,
    /// Shortcuts that belong to another app.
    pub taken: Taken,
    /// Whether the startup shortcut exists.
    startup: bool,
    startup_error: Option<String>,
    log: Option<Log>,
    log_error: Option<String>,
    /// Set when the user asks to restart into a new version.
    pub restart: bool,
    /// Checked by the tests: nothing may run off the window's edge.
    #[cfg(test)]
    content_width: f32,
}

impl Mixer {
    pub fn new(
        config: Config,
        path: PathBuf,
        changes: Sender<Message>,
        shared: Shared,
        meters: Arc<Meters>,
        update: updater::Shared,
        file_error: Option<String>,
    ) -> Self {
        let mut mixer = Self {
            config,
            path,
            changes,
            shared,
            meters,
            animating: false,
            update,
            unsaved: false,
            file_error,
            icons: HashMap::new(),
            settings_open: false,
            editor: None,
            taken: Taken::default(),
            startup: false,
            startup_error: None,
            log: None,
            log_error: None,
            restart: false,
            #[cfg(test)]
            content_width: 0.0,
        };
        mixer.update_log(false);
        mixer
    }

    fn log_path(&self) -> PathBuf {
        self.path.with_file_name("log.txt")
    }

    /// Starts or stops the log to match the setting.
    fn update_log(&mut self, start_over: bool) {
        self.log = None;
        self.log_error = None;
        if self.config.settings.log {
            match Log::start(&self.log_path(), start_over) {
                Ok(log) => self.log = Some(log),
                Err(e) => self.log_error = Some(e.to_string()),
            }
        }
    }

    /// Takes in new apps on the Default channel, and drops saved entries for
    /// apps that have been handed back to Windows.
    /// Also runs while the window is hidden.
    pub fn collect_released(&mut self) {
        let mut changed = self.adopt();
        let released = match &mut *self.shared.lock().unwrap() {
            Ok(report) => std::mem::take(&mut report.released),
            Err(_) => return,
        };
        for exe in released {
            changed |= self.config.released(&exe);
        }
        if changed {
            self.changed();
            self.save();
        }
    }

    fn adopt(&mut self) -> bool {
        match &*self.shared.lock().unwrap() {
            Ok(report) => self.config.adopt(&report.snapshot.sessions),
            Err(_) => false,
        }
    }

    fn changed(&mut self) {
        self.unsaved = true;
        let _ = self.changes.send(Message::Config(self.config.clone()));
    }

    pub fn save(&mut self) {
        if self.unsaved {
            self.unsaved = false;
            self.file_error = self
                .config
                .save(&self.path)
                .err()
                .map(|e| format!("Couldn't save settings: {e}"));
        }
    }

    pub fn window_opened(&self) {
        let _ = self.changes.send(Message::Look);
    }

    /// Icons belong to a window, so they are loaded again for the next one.
    pub fn forget_window(&mut self) {
        self.icons.clear();
    }

    /// Fills the whole window.
    pub fn window(&mut self, ui: &mut Ui) {
        let frame = Frame::new()
            .fill(theme::WINDOW)
            .inner_margin(Margin::same(GAP as i8));
        CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| self.show(ui));
    }

    fn show(&mut self, ui: &mut Ui) {
        let before = self.config.clone();
        let wanted = match self.config.settings.lines {
            Lines::Off => false,
            Lines::Focused => ui.input(|i| i.focused),
            Lines::On => true,
        };
        let animating = wanted && !self.settings_open && self.editor.is_none();
        if animating && !self.animating {
            // The worker has stopped measuring by now.
            let _ = self.changes.send(Message::Look);
        }
        if !animating {
            self.meters.rest();
        }
        self.animating = animating;
        if self.settings_open {
            self.settings(ui);
        } else if self.editor.is_some() {
            self.edit_channels(ui);
        } else {
            self.mixer(ui);
        }
        #[cfg(test)]
        {
            self.content_width = ui.min_rect().width();
        }
        self.adopt();
        if self.config != before {
            self.changed();
        }
        // Wait for the slider to be let go, so a drag is one write, not hundreds.
        if !ui.input(|i| i.pointer.any_down()) {
            self.save();
        }
    }

    fn mixer(&mut self, ui: &mut Ui) {
        let (report, audio_error) = match &*self.shared.lock().unwrap() {
            Ok(report) => (report.clone(), None),
            Err(e) => (Report::default(), Some(format!("Windows audio error: {e}"))),
        };
        let device_error = report
            .default_device_error
            .as_ref()
            .map(|e| format!("Couldn't change the Windows output: {e}"));
        for error in self
            .file_error
            .iter()
            .chain(&audio_error)
            .chain(&device_error)
        {
            ui.colored_label(WARNING, error);
        }
        for (exe, info) in &report.snapshot.apps {
            if let Some(app) = self.config.apps.get_mut(exe) {
                app.name.clone_from(&info.name);
            }
        }

        let tiles = tiles(&self.config, &report);
        if self.animating {
            self.meters.drawn();
        }
        self.load_icons(ui, &tiles);
        let mut dropped = None;

        let tray_height = egui::remap_clamp(ui.available_height(), 476.0..=576.0, TRAY_HEIGHT);
        let cards = vec2(
            ui.available_width(),
            ui.available_height() - tray_height - GAP,
        );
        ui.allocate_ui(cards, |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let count = self.config.channels.len();
            // Those that do not fit are a scroll away.
            let width = (CHANNEL_WIDTH + GAP) * count as f32 - GAP;
            ScrollArea::horizontal().id_salt("channels").show(ui, |ui| {
                ui.set_width(width.max(ui.available_width()));
                ui.columns(count, |columns| {
                    for (i, ui) in columns.iter_mut().enumerate() {
                        let accent = theme::channel(self.config.channels[i].look);
                        let app = drop_card(ui, cards.y, accent, |ui| {
                            self.channel_controls(ui, i, &report);
                            self.channel_apps(ui, i, &tiles);
                        });
                        if let Some(exe) = app {
                            dropped = Some((exe, Some(i)));
                        }
                    }
                });
            });
        });
        ui.add_space(GAP - ui.spacing().item_spacing.y);
        if let Some(exe) = drop_card(ui, tray_height, theme::DEFAULT, |ui| {
            self.tray(ui, &tiles, &report)
        }) {
            dropped = Some((exe, None));
        }

        if let Some((exe, target)) = dropped
            && let Some(tile) = tiles.iter().find(|t| t.exe == exe)
        {
            self.config.assign(&exe, target, tile.level);
        }
    }

    fn load_icons(&mut self, ui: &Ui, tiles: &[Tile]) {
        for tile in tiles {
            if let Some(icon) = &tile.icon
                && !self.icons.contains_key(&tile.exe)
            {
                let image = ColorImage::from_rgba_unmultiplied(icon.size, &icon.rgba);
                let texture = ui
                    .ctx()
                    .load_texture(&tile.exe, image, TextureOptions::LINEAR);
                self.icons.insert(tile.exe.clone(), texture);
            }
        }
    }

    fn channel_controls(&mut self, ui: &mut Ui, index: usize, report: &Report) {
        let channel = &mut self.config.channels[index];
        let (volume, muted) = (&mut channel.volume, &mut channel.muted);
        volume_controls(ui, &channel.name, Some(channel.look), volume, muted);

        let selected = match &channel.device {
            None => "Windows default".to_owned(),
            Some(id) => match report.snapshot.devices.iter().find(|d| d.id == *id) {
                Some(device) => device.name.clone(),
                None => format!("{} (unplugged)", channel.device_name),
            },
        };
        let combo = ComboBox::from_id_salt(("device", index))
            .width(ui.available_width())
            .truncate()
            .selected_text(&selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut channel.device, None, "Windows default");
                for device in &report.snapshot.devices {
                    let id = Some(device.id.clone());
                    if ui
                        .selectable_value(&mut channel.device, id, &device.name)
                        .clicked()
                    {
                        channel.device_name = device.name.clone();
                    }
                }
            })
            .response;
        name_for_screen_readers(ui, combo.id, format!("{} output", channel.name));
        combo.on_hover_text(selected);
        ui.add_space(4.0);
    }

    fn channel_apps(&self, ui: &mut Ui, index: usize, tiles: &[Tile]) {
        let accent = theme::channel(self.config.channels[index].look);
        let mut apps = tiles
            .iter()
            .filter(|t| self.config.channel_of(&t.exe) == Some(index))
            .peekable();
        if apps.peek().is_none() {
            empty_message(ui, "Drop apps here");
            return;
        }
        ScrollArea::vertical().id_salt(index).show(ui, |ui| {
            for tile in apps {
                self.chip(ui, tile, ui.available_width(), accent);
            }
        });
    }

    /// The Default channel: its volume on the left, its apps on the right.
    fn tray(&mut self, ui: &mut Ui, tiles: &[Tile], report: &Report) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0 * GAP;
            let left = vec2((ui.available_width() - 100.0) / 4.0, ui.available_height());
            ui.allocate_ui_with_layout(left, Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let Level { volume, muted } = &mut self.config.default;
                volume_controls(ui, "Default", None, volume, muted);
                let snapshot = &report.snapshot;
                let default = snapshot.default_device.as_ref();
                let device = snapshot.devices.iter().find(|d| Some(&d.id) == default);
                let name = device.map_or("No output device", |d| &d.name);
                let mut picked = None;
                let combo = ComboBox::from_id_salt("default device")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for d in &snapshot.devices {
                            let selected = Some(&d.id) == default;
                            if ui.selectable_label(selected, &d.name).clicked() && !selected {
                                picked = Some(d.id.clone());
                            }
                        }
                    })
                    .response;
                name_for_screen_readers(ui, combo.id, "Default output".into());
                combo.on_hover_text(format!("{name}\nChanges the default for all of Windows"));
                if let Some(id) = picked {
                    let _ = self.changes.send(Message::SetDefaultDevice(id));
                }
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.default_apps(ui, tiles);
            });
        });
    }

    fn default_apps(&mut self, ui: &mut Ui, tiles: &[Tile]) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Not on a channel").font(bold(14.0)));
            if ui.available_width() > 580.0 {
                ui.label(RichText::new("Drag an app onto a channel to move it").color(MUTED_TEXT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Settings").clicked() {
                    self.settings_open = true;
                    self.startup = desktop::startup_enabled();
                    self.startup_error = None;
                }
                if ui.button("Edit channels").clicked() {
                    self.editor = Some(Editor::default());
                }
                self.restart_button(ui);
            });
        });
        let apps: Vec<_> = tiles
            .iter()
            .filter(|t| self.config.channel_of(&t.exe).is_none())
            .collect();
        if apps.is_empty() {
            empty_message(ui, "Apps show up here when they play sound");
            return;
        }
        ScrollArea::vertical()
            .id_salt("tray")
            .auto_shrink(false)
            .show(ui, |ui| {
                let gap = ui.spacing().item_spacing.x;
                let per_row = ((ui.available_width() + gap) / (TRAY_CHIP_WIDTH + gap)).max(1.0);
                for row in apps.chunks(per_row as usize) {
                    ui.horizontal_top(|ui| {
                        for tile in row {
                            self.chip(ui, tile, TRAY_CHIP_WIDTH, theme::DEFAULT);
                        }
                    });
                }
            });
    }

    pub fn updating(&self) -> bool {
        matches!(
            *self.update.lock().unwrap(),
            updater::Status::Downloading(..)
        )
    }

    /// Shown once an update has been installed.
    fn restart_button(&mut self, ui: &mut Ui) {
        let status = self.update.lock().unwrap().clone();
        if let updater::Status::Ready(version) = status {
            if ui.button("Restart now").clicked() {
                self.restart = true;
                ui.ctx().request_repaint();
            }
            ui.label(format!("Version {version} is ready"));
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.settings_open = false;
            }
            ui.label(RichText::new("Settings").font(bold(20.0)));
        });
        ui.add_space(4.0);
        let card = Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(18));
        let page = |ui: &mut Ui| {
            ui.set_width(ui.available_width().min(620.0));
            ui.spacing_mut().item_spacing.y = 14.0;

            let about = match &self.startup_error {
                Some(error) => (format!("Couldn't change this: {error}"), WARNING),
                None if self.config.settings.show_in_tray => {
                    ("Opens in the tray when you sign in.".into(), MUTED_TEXT)
                }
                None => ("Opens minimised when you sign in.".into(), MUTED_TEXT),
            };
            let mut startup = self.startup;
            if setting(ui, "Start with Windows", about, |ui| {
                toggle(ui, &mut startup, "Start with Windows")
            }) {
                self.startup_error = desktop::set_startup(startup).err();
                self.startup = desktop::startup_enabled();
            }
            ui.separator();

            let about = "Closing the window keeps AudioMixr running in the tray. \
                         To quit, right-click its icon.";
            setting(ui, "Show in tray", (about.into(), MUTED_TEXT), |ui| {
                toggle(ui, &mut self.config.settings.show_in_tray, "Show in tray")
            });
            ui.separator();

            let lines = &mut self.config.settings.lines;
            let about = match lines {
                Lines::Off => "A dot marks playing apps instead. Uses the least CPU.",
                Lines::Focused => "Follow the sound while AudioMixr is the window in front.",
                Lines::On => "Follow the sound whenever the window is open.",
            };
            setting(ui, "Sound lines", (about.into(), MUTED_TEXT), |ui| {
                // Laid out from the right.
                for (choice, name) in [
                    (Lines::On, "On"),
                    (Lines::Focused, "Focused"),
                    (Lines::Off, "Off"),
                ] {
                    ui.selectable_value(lines, choice, name);
                }
            });
            ui.separator();

            let show_closed = &mut self.config.settings.show_closed;
            let about = if *show_closed {
                "Closed apps on a channel stay in the list, greyed out."
            } else {
                "Closed apps are hidden. AudioMixr still remembers their channel."
            };
            setting(ui, "Show closed apps", (about.into(), MUTED_TEXT), |ui| {
                toggle(ui, show_closed, "Show closed apps")
            });
            ui.separator();

            let about = match &self.log_error {
                Some(error) => (format!("Couldn't write the log: {error}"), WARNING),
                None => {
                    let about = "Notes how busy AudioMixr is, to find out what uses the CPU. \
                                 Stays on this PC and has no app names in it.";
                    (about.into(), MUTED_TEXT)
                }
            };
            let path = self.log_path();
            if setting(ui, "Log", about, |ui| {
                let changed = toggle(ui, &mut self.config.settings.log, "Log");
                if path.exists() && ui.button("Open log").clicked() {
                    desktop::open(&path);
                }
                changed
            }) {
                self.update_log(true);
            }
            ui.separator();

            use updater::Status;
            let status = self.update.lock().unwrap().clone();
            let (about, color) = match &status {
                Status::NotChecked => (
                    "Looks for a new version only when you ask.".into(),
                    MUTED_TEXT,
                ),
                Status::Checking => ("Looking for a new version…".into(), MUTED_TEXT),
                Status::UpToDate => ("You have the latest version.".into(), MUTED_TEXT),
                Status::Available(new) => (format!("Version {} is available.", new.version), TEXT),
                Status::Downloading(new, percent) => (
                    format!("Downloading version {}… {percent}%", new.version),
                    MUTED_TEXT,
                ),
                Status::Ready(_) => ("The new version is installed.".into(), MUTED_TEXT),
                Status::Failed(error) => (error.clone(), WARNING),
            };
            let version = concat!("Version ", env!("CARGO_PKG_VERSION"));
            setting(ui, version, (about, color), |ui| {
                let ctx = ui.ctx().clone();
                let redraw = move || ctx.request_repaint();
                match status {
                    Status::Ready(_) => self.restart_button(ui),
                    Status::Available(new) => {
                        if ui.button("Update").clicked() {
                            updater::install_release(self.update.clone(), new, redraw);
                        }
                    }
                    Status::Downloading(_, percent) => {
                        let bar = ProgressBar::new(f32::from(percent) / 100.0)
                            .desired_width(190.0)
                            .desired_height(8.0)
                            .fill(theme::channel(3));
                        ui.add(bar);
                    }
                    _ => {
                        let button = Button::new("Check for updates");
                        let idle = status != Status::Checking;
                        if ui.add_enabled(idle, button).clicked() {
                            updater::check(self.update.clone(), redraw);
                        }
                    }
                }
            });
        };
        // Taller than the smallest window.
        ScrollArea::vertical().show(ui, |ui| card.show(ui, page));
    }

    /// What to listen for. Nothing while a new shortcut is being chosen, or
    /// pressing one that is in use would only mute its channel.
    pub fn shortcuts(&self) -> Vec<Shortcut> {
        if self.editor.as_ref().is_some_and(|e| e.recording.is_some()) {
            return Vec::new();
        }
        self.config
            .channels
            .iter()
            .filter_map(|c| c.shortcut)
            .collect()
    }

    pub fn toggle_mute(&mut self, shortcut: Shortcut) {
        for channel in &mut self.config.channels {
            if channel.shortcut == Some(shortcut) {
                channel.muted = !channel.muted;
                self.changed();
                self.save();
                return;
            }
        }
    }

    /// Names, shortcuts, adding and removing.
    fn edit_channels(&mut self, ui: &mut Ui) {
        let mut editor = self.editor.take().unwrap_or_default();
        let mut close = false;
        ui.horizontal(|ui| {
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            close = ui.button("Back").clicked() || (escape && editor.recording.is_none());
            ui.label(RichText::new("Edit channels").font(bold(20.0)));
        });
        ui.add_space(4.0);

        if let Some(index) = editor.recording {
            let (escape, pressed) = ui.input(pressed_shortcut);
            if pressed.is_some() {
                self.config.set_shortcut(index, pressed);
            }
            if escape || pressed.is_some() {
                editor.recording = None;
            }
        }
        ScrollArea::vertical().show(ui, |ui| {
            let card = Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(18));
            card.show(ui, |ui| {
                ui.set_width(ui.available_width().min(620.0));
                let mut remove = None;
                for index in 0..self.config.channels.len() {
                    if self.edit_channel(ui, index, &mut editor) {
                        remove = Some(index);
                    }
                }
                if let Some(index) = remove {
                    self.config.remove_channel(index);
                    editor = Editor::default();
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let room = self.config.channels.len() < MAX_CHANNELS;
                    let button = Button::new("Add channel");
                    if ui.add_enabled(room, button).clicked() {
                        self.config.add_channel();
                        editor = Editor::default();
                    }
                    let about = if editor.recording.is_some() {
                        "Press Ctrl or Alt with a letter or number, or a function key. \
                         Esc cancels."
                    } else {
                        "A shortcut mutes its channel, even while you are in a game."
                    };
                    ui.label(RichText::new(about).color(MUTED_TEXT));
                });
            });
        });
        if close {
            for (i, channel) in self.config.channels.iter_mut().enumerate() {
                tidy_name(&mut channel.name, i);
            }
        } else {
            self.editor = Some(editor);
        }
    }

    /// One line of that page. Returns whether to remove the channel.
    fn edit_channel(&mut self, ui: &mut Ui, index: usize, editor: &mut Editor) -> bool {
        let count = self.config.channels.len();
        let has_apps = self.config.apps.values().any(|a| a.channel == Some(index));
        let channel = &mut self.config.channels[index];
        let mut remove = false;
        let mut clear = false;
        ui.horizontal(|ui| {
            symbol_badge(ui, channel.look);
            let before = channel.name.clone();
            let field = egui::TextEdit::singleline(&mut channel.name)
                .char_limit(MAX_NAME)
                .desired_width(170.0)
                .margin(Margin::symmetric(8, 6));
            let field = ui.add(field);
            name_for_screen_readers(ui, field.id, format!("Name of {before}"));
            if !field.has_focus() {
                tidy_name(&mut channel.name, index);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let sure = editor.removing == Some(index);
                let button = if sure {
                    Button::new(RichText::new("Really remove?").color(WARNING))
                } else {
                    Button::new("Remove")
                };
                let about = if count == 1 {
                    "There has to be one channel"
                } else if has_apps {
                    "Its apps go back to Default"
                } else {
                    "Removes this channel and its settings"
                };
                let button = ui.add_enabled(count > 1, button);
                let button = button.on_hover_text(about).on_disabled_hover_text(about);
                name_for_screen_readers(ui, button.id, format!("Remove {before}"));
                if button.clicked() {
                    remove = sure;
                    editor.removing = Some(index);
                } else if sure && button.clicked_elsewhere() {
                    editor.removing = None;
                }

                let recording = editor.recording == Some(index);
                if channel.shortcut.is_some() && !recording {
                    let button = ui.button("Clear").on_hover_text("Removes the shortcut");
                    name_for_screen_readers(ui, button.id, format!("Clear shortcut of {before}"));
                    clear = button.clicked();
                }
                let taken = channel
                    .shortcut
                    .is_some_and(|s| self.taken.lock().unwrap().contains(&s));
                let text = match channel.shortcut {
                    _ if recording => RichText::new("Press keys…").color(TEXT),
                    Some(keys) if taken => RichText::new(keys.to_string()).color(WARNING),
                    Some(keys) => RichText::new(keys.to_string()),
                    None => RichText::new("Set shortcut").color(MUTED_TEXT),
                };
                let button = ui.button(text).on_hover_text(if taken {
                    "Another app already uses these keys. Click to choose others."
                } else {
                    "Click, then press the keys that should mute this channel"
                });
                name_for_screen_readers(ui, button.id, format!("Shortcut of {before}"));
                if button.clicked() {
                    // Keys must not go to a button or name as well.
                    ui.memory_mut(|m| m.surrender_focus(button.id));
                    editor.recording = (!recording).then_some(index);
                } else if recording && button.clicked_elsewhere() {
                    editor.recording = None;
                }
                if taken && !recording {
                    ui.label(RichText::new("In use").color(WARNING));
                }
            });
        });
        if clear {
            self.config.set_shortcut(index, None);
        }
        remove
    }

    /// One draggable app.
    fn chip(&self, ui: &mut Ui, tile: &Tile, width: f32, accent: Color32) {
        let id = Id::unique(("app", &tile.exe));
        let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
        let lifted = ui.ctx().is_being_dragged(id);
        let response = ui
            .dnd_drag_source(id, DraggedApp(tile.exe.clone()), |ui| {
                Frame::new()
                    .fill(if hovered || lifted { CHIP_HOVER } else { CHIP })
                    .stroke(Stroke::new(
                        1.0,
                        if lifted { TEXT } else { Color32::TRANSPARENT },
                    ))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(width - 18.0);
                        ui.spacing_mut().interact_size.y = 24.0;
                        ui.horizontal(|ui| self.chip_contents(ui, tile, accent));
                    });
            })
            .response;
        if let Some(error) = &tile.error {
            response.on_hover_text(error);
        }
    }

    fn chip_contents(&self, ui: &mut Ui, tile: &Tile, accent: Color32) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (icon, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        let fade = if tile.running { 1.0 } else { 0.45 };
        if let Some(texture) = self.icons.get(&tile.exe) {
            Image::new(texture)
                .tint(Color32::WHITE.gamma_multiply(fade))
                .paint_at(ui, icon);
        } else {
            ui.painter().rect_filled(icon, 7.0, BORDER);
            let letter = tile
                .name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            let color = TEXT.gamma_multiply(fade);
            ui.painter().text(
                icon.center(),
                Align2::CENTER_CENTER,
                letter,
                bold(13.0),
                color,
            );
        }

        // The lines tell whether it is playing.
        let text_width = ui.available_width() - 27.0;
        let name = RichText::new(&tile.name).color(TEXT.gamma_multiply(fade.max(0.7)));
        let name = Label::new(name).truncate().selectable(false);
        if tile.error.is_some() {
            let problem = RichText::new("Couldn't move").small().color(WARNING);
            ui.vertical(|ui| {
                ui.set_width(text_width);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(name);
                ui.add(Label::new(problem).selectable(false));
            });
        } else {
            let left = Layout::left_to_right(Align::Center);
            ui.allocate_ui_with_layout(vec2(text_width, 24.0), left, |ui| {
                ui.set_width(text_width);
                ui.add(name);
            });
        }
        if tile.playing {
            let (bars, _) = ui.allocate_exact_size(vec2(19.0, 24.0), Sense::hover());
            if self.config.settings.lines == Lines::Off {
                ui.painter().circle_filled(bars.center(), 3.0, accent);
                return;
            }
            let heights = match self.meters.lines(&tile.exe) {
                Some(lines) if self.animating => {
                    lines.map(|l| egui::lerp(4.0..=20.0, l as f32 / meters::FULL as f32))
                }
                _ => theme::ICON_BARS.map(|bar| bar / 4.0),
            };
            for (i, height) in heights.into_iter().enumerate() {
                let x = bars.left() + 2.0 + i as f32 * 5.0;
                let bar = Rect::from_center_size(pos2(x, bars.center().y), vec2(3.0, height));
                ui.painter().rect_filled(bar, 1.5, accent);
            }
        }
    }
}

fn symbol_badge(ui: &mut Ui, look: usize) {
    let (badge, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
    let fill = CARD.lerp_to_gamma(theme::channel(look), 0.18);
    ui.painter().rect_filled(badge, 9.0, fill);
    theme::paint_symbol(ui.painter(), badge.center(), look, fill);
}

fn tidy_name(name: &mut String, index: usize) {
    if name.trim() != name {
        *name = name.trim().to_owned();
    }
    if name.is_empty() {
        *name = format!("Channel {}", index + 1);
    }
}

/// Whether Esc was pressed, and any keys that can be a shortcut.
fn pressed_shortcut(input: &egui::InputState) -> (bool, Option<Shortcut>) {
    let mut escape = false;
    let mut found = None;
    for event in &input.events {
        if let egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers: m,
            ..
        } = event
        {
            escape |= *key == egui::Key::Escape;
            // With Shift or AltGr the key may stand for something else.
            let keys = [Some(*key), *physical_key];
            let mut keys = keys.into_iter().flatten();
            found = found
                .or_else(|| keys.find_map(|k| Shortcut::new(m.ctrl, m.alt, m.shift, k.name())));
        }
    }
    (escape, found)
}

/// Name, mute button and volume slider.
fn volume_controls(
    ui: &mut Ui,
    name: &str,
    symbol: Option<usize>,
    volume: &mut f32,
    muted: &mut bool,
) {
    let accent = symbol.map_or(theme::DEFAULT, theme::channel);
    ui.horizontal(|ui| {
        if let Some(look) = symbol {
            symbol_badge(ui, look);
        }
        ui.add(Label::new(RichText::new(name).font(bold(17.0))).truncate());
    });

    let mut percent = (*volume * 100.0).round();
    ui.horizontal(|ui| {
        let faded = if *muted { MUTED_TEXT } else { TEXT };
        let text = RichText::new(format!("{percent}%"));
        ui.label(text.font(bold(30.0)).color(faded));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (label, color, fill) = if *muted {
                ("Muted", theme::WINDOW, accent)
            } else {
                ("Mute", MUTED_TEXT, CHIP)
            };
            let button = Button::new(RichText::new(label).color(color)).fill(fill);
            if ui.add(button).clicked() {
                *muted = !*muted;
            }
        });
    });
    let slider = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = ui.available_width();
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = if *muted { MUTED_TEXT } else { accent };
            for widget in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
            ] {
                widget.bg_fill = BORDER;
            }
            ui.add(
                Slider::new(&mut percent, 0.0..=100.0)
                    .handle_shape(egui::style::HandleShape::Circle)
                    .show_value(false),
            )
        })
        .inner;
    // egui gives the knob and the empty rail one colour, so draw our own knob.
    let radius = slider.rect.height() / 2.5;
    let travel = slider.rect.x_range().shrink(radius);
    let knob = pos2(egui::lerp(travel, percent / 100.0), slider.rect.center().y);
    if slider.hovered() || slider.dragged() || slider.has_focus() {
        let ring = accent.gamma_multiply(0.35);
        ui.painter().circle_filled(knob, radius + 3.0, ring);
    }
    let color = if *muted { MUTED_TEXT } else { TEXT };
    ui.painter().circle_filled(knob, radius, color);
    if slider.changed() {
        *volume = percent / 100.0;
    }
    name_for_screen_readers(ui, slider.id, format!("{} volume", name));
}

/// A card that lights up when an app is held over it. Returns the dropped app.
fn drop_card(
    ui: &mut Ui,
    height: f32,
    accent: Color32,
    contents: impl FnOnce(&mut Ui),
) -> Option<String> {
    let mut frame = Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .begin(ui);
    let inner = vec2(frame.content_ui.available_width(), height - 30.0);
    frame.content_ui.set_min_size(inner);
    frame.content_ui.set_max_height(inner.y);
    contents(&mut frame.content_ui);
    let response = frame.allocate_space(ui);
    if DragAndDrop::has_payload_of_type::<DraggedApp>(ui.ctx()) {
        if response.contains_pointer() {
            frame.frame.stroke = Stroke::new(1.0, accent);
            frame.frame.fill = CARD.lerp_to_gamma(accent, 0.10);
        } else {
            frame.frame.stroke = Stroke::new(1.0, BORDER.lerp_to_gamma(accent, 0.35));
        }
    }
    frame.paint(ui);
    response
        .dnd_release_payload::<DraggedApp>()
        .map(|app| app.0.clone())
}

/// One line of the settings page: text on the left, a control on the right.
fn setting<R>(
    ui: &mut Ui,
    title: &str,
    (about, color): (String, Color32),
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        let text_width = ui.available_width() - 210.0;
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(bold(14.0)));
            ui.label(RichText::new(about).color(color));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), control)
            .inner
    })
    .inner
}

/// An on/off switch. Returns true when it was just changed.
fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, name)
    });
    let t = ui.ctx().animate_bool(response.id, *on);
    let fill = CHIP_HOVER.lerp_to_gamma(theme::channel(3), t);
    ui.painter().rect_filled(rect, 12.0, fill);
    if response.has_focus() || response.hovered() {
        let ring = Stroke::new(1.0, TEXT);
        ui.painter()
            .rect_stroke(rect, 12.0, ring, egui::StrokeKind::Outside);
    }
    let x = egui::lerp(rect.x_range().shrink(12.0), t);
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    response.changed()
}

fn empty_message(ui: &mut Ui, text: &str) {
    ui.centered_and_justified(|ui| {
        ui.add(Label::new(RichText::new(text).color(MUTED_TEXT)).selectable(false));
    });
}

fn name_for_screen_readers(ui: &Ui, id: Id, name: String) {
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label(name));
}

/// One tile per app, however many streams or processes it has. Apps on a
/// channel stay listed when closed, so they can still be taken off it.
fn tiles(config: &Config, report: &Report) -> Vec<Tile> {
    let blank = |exe: &str, saved_name: &str, level| {
        let info: Option<&AppInfo> = report.snapshot.apps.get(exe);
        let name = match info {
            Some(info) => info.name.clone(),
            None if !saved_name.is_empty() => saved_name.to_owned(),
            None => name_from_exe(exe),
        };
        Tile {
            exe: exe.to_owned(),
            name,
            icon: info.and_then(|i| i.icon.clone()),
            running: false,
            playing: false,
            level,
            error: report.errors.get(exe).cloned(),
        }
    };
    let mut tiles = BTreeMap::new();
    for (exe, app) in config.apps.iter().filter(|(_, app)| app.channel.is_some()) {
        tiles.insert(exe.clone(), blank(exe, &app.name, app.original));
    }
    for s in &report.snapshot.sessions {
        let tile = tiles
            .entry(s.exe.clone())
            .or_insert_with(|| blank(&s.exe, "", s.level));
        tile.running = true;
        tile.playing |= s.playing;
    }
    // What can be heard comes first, so it is never hidden below the rest.
    let mut tiles: Vec<_> = tiles.into_values().collect();
    tiles.retain(|t| t.running || config.settings.show_closed);
    tiles.sort_by_key(|t| (!t.playing, !t.running));
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::Software;
    use crate::{demo_audio::DemoAudio, engine::Engine};
    use egui::accesskit::Role;
    use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
    use egui_kittest::{Harness, TestRenderer, kittest::Queryable};
    use std::sync::{Arc, Mutex, mpsc};

    impl eframe::App for Mixer {
        fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
            self.window(ui);
        }
    }

    fn harness() -> (Harness<'static, Mixer>, mpsc::Receiver<Message>, PathBuf) {
        harness_with(Software::default(), 1.0)
    }

    fn harness_with(
        renderer: impl TestRenderer + 'static,
        scale: f32,
    ) -> (Harness<'static, Mixer>, mpsc::Receiver<Message>, PathBuf) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("audiomixr-ui-{}-{n}", std::process::id()));
        let config = Config::default();
        let report = Engine::default()
            .sync(&mut DemoAudio::new(), &config)
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Ok(report)));
        let mixer = Mixer::new(
            config,
            dir.join("config.json"),
            tx,
            shared,
            Default::default(),
            Default::default(),
            None,
        );
        let harness = Harness::builder()
            .with_size(vec2(1040.0, 600.0))
            .with_pixels_per_point(scale)
            .renderer(renderer)
            .build_eframe(|cc| {
                theme::apply(&cc.egui_ctx);
                mixer
            });
        (harness, rx, dir)
    }

    /// Set AUDIOMIXR_SCREENSHOTS to a folder to look at the window.
    fn screenshot(h: &mut Harness<'static, Mixer>, name: &str) {
        if let Some(dir) = std::env::var_os("AUDIOMIXR_SCREENSHOTS") {
            h.render()
                .unwrap()
                .save(PathBuf::from(dir).join(format!("{name}.png")))
                .unwrap();
        }
    }

    fn drag(h: &mut Harness<'static, Mixer>, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for event in [
            Event::PointerMoved(from),
            button(from, true),
            Event::PointerMoved(from + vec2(20.0, 0.0)),
            Event::PointerMoved(to),
            button(to, false),
        ] {
            let held = event == Event::PointerMoved(to);
            h.event(event);
            h.step();
            if held {
                h.step();
                screenshot(h, "dragging");
            }
        }
        h.run();
    }

    #[test]
    fn dragging_moves_an_app_onto_a_channel_and_back() {
        let (mut h, changes, dir) = harness();
        h.run();
        let from = h.get_by_label("Discord").rect().center();
        let to = h.get_by_label("Chat").rect().center() + vec2(0.0, 200.0);
        drag(&mut h, from, to);
        assert_eq!(h.state().config.channel_of("discord.exe"), Some(1));
        let Some(Message::Config(sent)) = changes.try_iter().last() else {
            panic!("nothing sent to the worker");
        };
        assert_eq!(sent, h.state().config);
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert_eq!(saved, h.state().config);

        screenshot(&mut h, "after-drop");

        let from = h.get_by_label("Discord").rect().center();
        let to = h.get_by_label("Not on a channel").rect().center() + vec2(0.0, 80.0);
        drag(&mut h, from, to);
        assert_eq!(h.state().config.channel_of("discord.exe"), None);
        // Entry stays until the worker confirms the app was handed back.
        assert!(h.state().config.apps.contains_key("discord.exe"));
        if let Ok(report) = &mut *h.state().shared.lock().unwrap() {
            report.released = vec!["discord.exe".into()];
        }
        h.state_mut().collect_released();
        assert!(h.state().config.apps.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tray_tiles_line_up() {
        let (mut h, _changes, _dir) = harness();
        h.run();
        let top = |name| h.get_by_label(name).rect().top();
        assert_eq!(top("Google Chrome"), top("ELDEN RING"));
    }

    #[test]
    fn default_channel_changes_only_apps_not_on_a_channel() {
        let (mut h, _changes, dir) = harness();
        h.run();
        h.state_mut()
            .config
            .assign("discord.exe", Some(1), Level::default());
        h.get_all_by_label("Mute").last().unwrap().click();
        h.run();
        let config = &h.state().config;
        assert!(config.default.muted && config.channels.iter().all(|c| !c.muted));
        assert_eq!(config.channel_of("discord.exe"), Some(1));
        assert!(!config.apps["chrome.exe"].routed);
        screenshot(&mut h, "default-muted");
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert_eq!(saved, h.state().config);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Windows Media Player sorts last by file name, and used to end up out
    /// of sight below the other apps.
    #[test]
    fn a_playing_app_is_in_sight_among_many() {
        let (mut h, _changes, _dir) = harness();
        if let Ok(report) = &mut *h.state().shared.lock().unwrap() {
            let sessions = &mut report.snapshot.sessions;
            let mut add = |exe: &str, playing| {
                let mut s = sessions[0].clone();
                (s.id, s.exe, s.playing) = (exe.into(), exe.into(), playing);
                sessions.push(s);
            };
            for n in 0..8 {
                add(&format!("quiet{n}.exe"), false);
            }
            add("wmplayer.exe", true);
        }
        h.run();
        screenshot(&mut h, "many-apps");
        let bottom = h.get_by_label("Wmplayer").rect().bottom();
        assert!(bottom < 600.0 - GAP, "it is at {bottom}, out of sight");
    }

    #[test]
    fn default_channel_shows_and_changes_the_windows_output() {
        let (mut h, changes, _dir) = harness();
        h.set_size(vec2(860.0, 500.0));
        h.run();
        let combo = h.get_by_role_and_label(Role::ComboBox, "Default output");
        assert_eq!(combo.value().as_deref(), Some("Headphones (Arctis Nova 7)"));
        let bottom = combo.rect().bottom();
        assert!(bottom <= 500.0 - GAP - 8.0, "it ends at {bottom}");
        combo.click();
        h.run();
        screenshot(&mut h, "default-output");
        h.get_by_label("Speakers (Realtek Audio)").click();
        h.run();
        let sent = changes.try_iter().find_map(|m| match m {
            Message::SetDefaultDevice(id) => Some(id),
            _ => None,
        });
        assert_eq!(sent.as_deref(), Some("speakers"));
        if let Ok(report) = &mut *h.state().shared.lock().unwrap() {
            report.snapshot.default_device = None;
            report.default_device_error = Some("Access is denied".into());
        }
        h.run();
        let combo = h.get_by_role_and_label(Role::ComboBox, "Default output");
        assert_eq!(combo.value().as_deref(), Some("No output device"));
        h.get_by_label("Couldn't change the Windows output: Access is denied");
    }

    #[test]
    fn moving_lines_redraw_only_themselves() {
        use crate::{meters::Meter, raster::tests::DRAWN};
        let (mut h, _changes, _dir) = harness();
        let mut meter = Meter::default();
        let mut most = 0;
        for step in 0..12 {
            let peaks = ["chrome.exe", "discord.exe", "eldenring.exe"]
                .map(|exe| (exe.into(), (step * 5 % 7) as f32 / 7.0));
            meter.update(&h.state().meters, peaks.into());
            h.run();
            h.render().unwrap(); // also checks against a full redraw
            if step > 0 {
                most = most.max(DRAWN.get());
            }
        }
        println!("at most {most} pixels redrawn");
        assert!((1..6000).contains(&most), "{most} pixels of 624000");
        screenshot(&mut h, "moving-lines");

        // Bigger changes, with leftovers looked for in the same way.
        make_busy(&mut h);
        h.render().unwrap();
        h.get_by_label("Settings").click();
        h.run();
        h.render().unwrap();
    }

    #[test]
    fn dragging_an_app_redraws_only_part_of_the_window() {
        use crate::raster::tests::DRAWN;
        let (mut h, _changes, _dir) = harness();
        make_busy(&mut h);
        h.run();
        let from = h.get_by_label("ELDEN RING").rect().center();
        h.event(Event::PointerMoved(from));
        h.event(Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        h.step();
        let mut drawn = Vec::new();
        for step in 0..60 {
            // Fast, over every channel and Default, and back.
            let along = 1.0 - (step as f32 / 30.0 - 1.0).abs();
            let to = pos2(60.0 + 900.0 * along, 250.0 + 250.0 * along);
            h.event(Event::PointerMoved(to));
            h.step();
            h.render().unwrap(); // also checks against a full redraw
            drawn.push(DRAWN.get());
        }
        drawn.sort();
        println!("usually {} pixels redrawn", drawn[30]);
        assert!(drawn[30] < 40_000, "{} pixels of 624000", drawn[30]);
    }

    #[test]
    fn lines_rest_while_another_window_is_in_front() {
        use crate::meters::Meter;
        let (mut h, changes, _dir) = harness();
        h.state_mut().config.settings.lines = Lines::Focused;
        h.run();
        let mut meter = Meter::default();
        let loud = || vec![("chrome.exe".to_owned(), 1.0)];
        // Whether the window keeps asking for new readings.
        let mut wanted = |h: &mut Harness<'static, Mixer>| {
            for _ in 0..20 {
                meter.watched(&h.state().meters);
                meter.update(&h.state().meters, loud());
                meter.update(&h.state().meters, Vec::new());
                h.step();
            }
            meter.watched(&h.state().meters)
        };
        assert!(wanted(&mut h));
        h.input_mut().focused = false;
        assert!(!wanted(&mut h));
        h.state_mut().config.settings.lines = Lines::On;
        h.step();
        assert!(wanted(&mut h));
        h.state_mut().config.settings.lines = Lines::Off;
        h.step();
        assert!(!wanted(&mut h));
        // Coming back wakes the worker, so the lines start at once.
        h.state_mut().config.settings.lines = Lines::Focused;
        h.step();
        while changes.try_recv().is_ok() {}
        h.input_mut().focused = true;
        h.step();
        assert!(changes.try_iter().any(|m| matches!(m, Message::Look)));
        assert!(wanted(&mut h));
    }

    #[test]
    fn channels_can_be_edited() {
        let (mut h, changes, dir) = harness();
        h.state_mut()
            .config
            .assign("chrome.exe", Some(1), Level::default());
        h.run();
        h.get_by_label("Edit channels").click();
        h.run();

        // An empty name is replaced once the field is left.
        let name =
            |h: &Harness<'static, Mixer>, i: usize| h.state().config.channels[i].name.clone();
        h.get_by_label("Name of Game").click();
        h.run();
        for _ in 0..4 {
            h.key_press(egui::Key::Backspace);
        }
        h.run();
        assert_eq!(name(&h, 0), "");
        h.event(Event::Text("Games and more".into()));
        h.run();
        assert_eq!(name(&h, 0), "Games and more");

        // A shortcut needs Ctrl or Alt, and Esc only cancels.
        let keys = |h: &mut Harness<'static, Mixer>, label: &str, modifiers, key| {
            h.get_by_label(label).click();
            h.run();
            assert!(
                h.state().shortcuts().is_empty(),
                "does not listen meanwhile"
            );
            screenshot(h, "edit-shortcut");
            h.key_press_modifiers(modifiers, key);
            h.run();
        };
        let both = egui::Modifiers::CTRL | egui::Modifiers::ALT;
        keys(&mut h, "Shortcut of Chat", both, egui::Key::M);
        let chat = Shortcut::new(true, true, false, "M").unwrap();
        assert_eq!(h.state().shortcuts(), [chat]);
        keys(
            &mut h,
            "Shortcut of Chat",
            egui::Modifiers::NONE,
            egui::Key::K,
        );
        assert!(h.state().shortcuts().is_empty(), "still waiting");
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!(h.state().shortcuts(), [chat]);
        keys(
            &mut h,
            "Shortcut of Media",
            egui::Modifiers::NONE,
            egui::Key::F9,
        );
        let media = Shortcut::new(false, false, false, "F9").unwrap();
        h.state_mut().taken.lock().unwrap().push(media);
        h.run();
        h.get_by_label("In use");
        screenshot(&mut h, "edit-channels");
        h.get_by_label("Clear shortcut of Media").click();
        h.run();
        assert_eq!(h.state().shortcuts(), [chat]);

        // Pressing it mutes only its channel, and says so to the worker.
        while changes.try_recv().is_ok() {}
        h.state_mut().toggle_mute(chat);
        assert!(h.state().config.channels[1].muted && !h.state().config.channels[0].muted);
        assert!(changes.try_iter().any(|m| matches!(m, Message::Config(_))));
        h.state_mut().toggle_mute(chat);
        assert!(!h.state().config.channels[1].muted);

        // Removing asks first.
        h.get_by_label("Remove Chat").click();
        h.run();
        assert_eq!(h.state().config.channels.len(), 4);
        h.get_by_label("Remove Chat").click();
        h.run();
        assert_eq!(h.state().config.channels.len(), 3);
        assert_eq!(h.state().config.channel_of("chrome.exe"), None);

        for _ in 0..5 {
            h.get_by_label("Add channel").click();
            h.run();
        }
        assert_eq!(h.state().config.channels.len(), MAX_CHANNELS);
        h.get_by_label("Add channel").click(); // there is no room for more
        h.run();
        assert_eq!(h.state().config.channels.len(), MAX_CHANNELS);
        screenshot(&mut h, "edit-many");
        h.set_size(vec2(860.0, 500.0));
        h.run();
        screenshot(&mut h, "edit-small");
        h.get_by_label("Back").click();
        h.run();
        screenshot(&mut h, "many-channels-small");
        assert!(h.state().content_width <= 860.0);
        h.set_size(vec2(1720.0, 600.0));
        h.run();
        screenshot(&mut h, "many-channels");
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert_eq!(saved, h.state().config);
    }

    #[test]
    fn mute_button_mutes_only_its_channel() {
        let (mut h, _changes, dir) = harness();
        h.run();
        h.get_all_by_label("Mute").next().unwrap().click();
        h.run();
        assert_eq!(
            h.state().config.channels.iter().filter(|c| c.muted).count(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every channel in use, one muted, one closed app, one error, one icon.
    fn make_busy(h: &mut Harness<'static, Mixer>) {
        let full = Level {
            volume: 1.0,
            muted: false,
        };
        let config = &mut h.state_mut().config;
        for (exe, channel) in [("eldenring.exe", 0), ("discord.exe", 1), ("spotify.exe", 2)] {
            config.assign(exe, Some(channel), full);
        }
        config.assign("some-closed-app.exe", Some(2), full);
        config.channels[0].volume = 0.8;
        config.channels[0].device = Some("headset".into());
        config.channels[1].volume = 0.65;
        config.channels[2].volume = 0.4;
        config.channels[2].muted = true;
        config.channels[2].device = Some("speakers".into());
        if let Ok(report) = &mut *h.state().shared.lock().unwrap() {
            let rgba = (0..32 * 32)
                .flat_map(|i| [i as u8, (i / 4) as u8, 200, 255])
                .collect();
            let icon = Some(Arc::new(Icon {
                size: [32, 32],
                rgba,
            }));
            report.snapshot.apps.get_mut("chrome.exe").unwrap().icon = icon;
            report
                .errors
                .insert("discord.exe".into(), "Access is denied".into());
        }
        h.run();
    }

    #[test]
    fn closed_apps_can_be_hidden() {
        let (mut h, _changes, dir) = harness();
        make_busy(&mut h);
        h.get_by_label("Some-closed-app");
        let switch = |h: &mut Harness<'static, Mixer>| {
            h.get_by_label("Settings").click();
            h.run();
            h.get_by_role_and_label(Role::CheckBox, "Show closed apps")
                .click();
            h.run();
            screenshot(h, "settings-closed-apps");
            h.get_by_label("Back").click();
            h.run();
        };
        switch(&mut h);
        assert!(h.query_by_label("Some-closed-app").is_none());
        h.get_by_label("Spotify"); // open, though silent
        screenshot(&mut h, "closed-hidden");
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert!(!saved.settings.show_closed);
        assert_eq!(saved.channel_of("some-closed-app.exe"), Some(2));
        switch(&mut h);
        h.get_by_label("Some-closed-app");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The software renderer must match what a graphics card draws.
    #[test]
    fn drawing_matches_the_graphics_card() {
        for scale in [1.0, 1.5] {
            let mut images = Vec::new();
            for gpu in [false, true] {
                let (mut h, _changes, dir) = if gpu {
                    harness_with(egui_kittest::LazyRenderer::default(), scale)
                } else {
                    harness_with(Software::default(), scale)
                };
                make_busy(&mut h);
                let start = std::time::Instant::now();
                images.push(h.render().unwrap());
                println!("gpu {gpu}: {:?}", start.elapsed());
                std::fs::remove_dir_all(dir).unwrap();
            }
            assert_eq!(images[0].dimensions(), images[1].dimensions());
            assert_eq!(images[0].width(), (1040.0 * scale) as u32);
            if let Some(dir) = std::env::var_os("AUDIOMIXR_SCREENSHOTS") {
                for (i, image) in images.iter().enumerate() {
                    image
                        .save(PathBuf::from(&dir).join(format!("cmp-{scale}-{i}.png")))
                        .unwrap();
                }
            }
            let off = |limit: u8| {
                let pairs = images[0].as_raw().iter().zip(images[1].as_raw());
                pairs.filter(|(a, b)| a.abs_diff(**b) > limit).count()
            };
            let total = images[0].as_raw().len();
            println!(
                "scale {scale}: of {total} values, off by over 0/3/24: {} {} {}",
                off(0),
                off(3),
                off(24)
            );
            assert!(off(3) * 1000 < total, "too many small differences");
            assert!(off(24) * 20_000 < total, "too many visible differences");
        }
    }

    #[test]
    fn busy_window_draws_at_minimum_size() {
        let (mut h, _changes, dir) = harness();
        make_busy(&mut h);
        screenshot(&mut h, "busy");
        *h.state().update.lock().unwrap() = updater::Status::Ready("0.4.0".into());
        h.set_size(vec2(860.0, 500.0));
        h.run();
        screenshot(&mut h, "busy-small");
        h.get_by_label("Some-closed-app");
        let width = h.state().content_width;
        assert!(width <= 860.0 - 2.0 * GAP + 0.5, "content is {width} wide");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_page_changes_startup_and_tray() {
        let (mut h, _changes, dir) = harness();
        h.run();
        h.get_by_label("Settings").click();
        h.run();
        let startup = |h: &mut Harness<'static, Mixer>| {
            h.get_by_role_and_label(Role::CheckBox, "Start with Windows")
                .click();
            h.run();
            desktop::startup_enabled()
        };
        assert!(startup(&mut h), "on straight away");
        screenshot(&mut h, "settings");
        assert!(!startup(&mut h), "off straight away");

        // Nothing is looked up until the button is pressed.
        let status = |h: &Harness<'static, Mixer>| h.state().update.lock().unwrap().clone();
        assert_eq!(status(&h), updater::Status::NotChecked);
        h.get_by_label("Check for updates").click();
        h.run();
        assert_ne!(status(&h), updater::Status::NotChecked);
        *h.state().update.lock().unwrap() = updater::Status::UpToDate;
        h.run();
        h.get_by_label("You have the latest version.");

        // Finding a version only offers it.
        let new = updater::Release {
            version: "9.9.9".into(),
            sha256: String::new(),
        };
        let set = |h: &mut Harness<'static, Mixer>, status| {
            *h.state().update.lock().unwrap() = status;
            h.run();
        };
        set(&mut h, updater::Status::Available(new.clone()));
        h.get_by_label("Version 9.9.9 is available.");
        h.get_by_label("Update");
        assert!(!h.state().updating());
        screenshot(&mut h, "update-available");
        set(&mut h, updater::Status::Downloading(new, 40));
        h.get_by_label("Downloading version 9.9.9… 40%");
        assert!(h.state().updating() && h.query_by_label("Update").is_none());
        screenshot(&mut h, "update-downloading");
        set(&mut h, updater::Status::UpToDate);

        for (name, choice) in [
            ("Off", Lines::Off),
            ("Focused", Lines::Focused),
            ("On", Lines::On),
        ] {
            h.get_by_label(name).click();
            h.run();
            assert_eq!(h.state().config.settings.lines, choice);
        }
        screenshot(&mut h, "settings-lines");

        // Off unless asked for, and written right away once it is on.
        let log = dir.join("log.txt");
        assert!(!log.exists() && h.query_by_label("Open log").is_none());
        let switch = |h: &mut Harness<'static, Mixer>| {
            h.get_by_role_and_label(Role::CheckBox, "Log").click();
            h.run();
            std::fs::read_to_string(&log).unwrap().lines().count()
        };
        assert_eq!(switch(&mut h), 1);
        h.get_by_label("Open log");
        screenshot(&mut h, "settings-log");
        h.set_size(vec2(860.0, 500.0));
        h.run();
        screenshot(&mut h, "settings-small");
        h.get_by_label("Check for updates").scroll_to_me();
        h.run();
        let button = h.get_by_label("Check for updates").rect();
        assert!(button.bottom() < 500.0, "can be reached: {button}");
        screenshot(&mut h, "settings-small-end");
        h.get_by_role_and_label(Role::CheckBox, "Log")
            .scroll_to_me();
        h.run();
        assert_eq!(switch(&mut h), 2, "ends with a summary");
        assert!(h.state().log.is_none());
        assert_eq!(switch(&mut h), 1, "starts over");
        switch(&mut h);
        h.get_by_role_and_label(Role::CheckBox, "Show in tray")
            .click();
        h.run();
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert!(!saved.settings.show_in_tray && saved.settings.lines == Lines::On);
        h.get_by_label("Back").click();
        h.run();
        h.get_by_label("Not on a channel");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
