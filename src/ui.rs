//! The window: one column of unassigned apps, then one per channel.

use crate::engine::Report;
use crate::model::{Config, Level};
use crate::worker::Shared;
use eframe::egui::{
    Align, Button, Color32, ComboBox, CornerRadius, Frame, Id, Label, Layout, Margin, RichText,
    ScrollArea, Slider, Ui,
};
use std::{collections::BTreeMap, path::PathBuf, sync::mpsc::Sender};

const GREEN: Color32 = Color32::from_rgb(80, 200, 120);
const AMBER: Color32 = Color32::from_rgb(235, 170, 60);

/// What is carried while dragging: the exe name.
struct DraggedApp(String);

struct Tile {
    exe: String,
    running: bool,
    playing: bool,
    level: Level,
    error: Option<String>,
}

pub struct Mixer {
    pub config: Config,
    path: PathBuf,
    changes: Sender<Config>,
    shared: Shared,
    unsaved: bool,
    file_error: Option<String>,
}

impl Mixer {
    pub fn new(
        config: Config,
        path: PathBuf,
        changes: Sender<Config>,
        shared: Shared,
        file_error: Option<String>,
    ) -> Self {
        Self { config, path, changes, shared, unsaved: false, file_error }
    }

    /// Drops saved entries for apps that have been handed back to Windows.
    /// Also runs while the window is hidden.
    pub fn collect_released(&mut self) {
        let released = match &mut *self.shared.lock().unwrap() {
            Ok(report) => std::mem::take(&mut report.released),
            Err(_) => return,
        };
        let before = self.config.apps.len();
        for exe in released {
            if self.config.channel_of(&exe).is_none() {
                self.config.apps.remove(&exe);
            }
        }
        if self.config.apps.len() != before {
            self.changed();
            self.save();
        }
    }

    fn changed(&mut self) {
        self.unsaved = true;
        let _ = self.changes.send(self.config.clone());
    }

    pub fn save(&mut self) {
        if self.unsaved {
            self.unsaved = false;
            self.file_error =
                self.config.save(&self.path).err().map(|e| format!("Couldn't save settings: {e}"));
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let before = self.config.clone();
        let (report, audio_error) = match &*self.shared.lock().unwrap() {
            Ok(report) => (report.clone(), None),
            Err(e) => (Report::default(), Some(format!("Windows audio error: {e}"))),
        };
        for error in self.file_error.iter().chain(&audio_error) {
            ui.colored_label(AMBER, error);
        }

        let tiles = tiles(&self.config, &report);
        let mut dropped = None;
        ui.columns(self.config.channels.len() + 1, |columns| {
            for (i, ui) in columns.iter_mut().enumerate() {
                let target = i.checked_sub(1);
                let frame = Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10));
                let (_, payload) = ui.dnd_drop_zone::<DraggedApp, _>(frame, |ui| {
                    ui.set_min_size(ui.available_size());
                    match target {
                        Some(c) => self.channel_controls(ui, c, &report),
                        None => {
                            ui.heading("Apps");
                            ui.weak("Drag an app onto a channel.");
                        }
                    }
                    ui.separator();
                    ScrollArea::vertical().id_salt(i).show(ui, |ui| {
                        for tile in tiles.iter().filter(|t| self.config.channel_of(&t.exe) == target) {
                            show_tile(ui, tile);
                        }
                    });
                });
                if let Some(app) = payload {
                    dropped = Some((app.0.clone(), target));
                }
            }
        });

        if let Some((exe, target)) = dropped
            && let Some(tile) = tiles.iter().find(|t| t.exe == exe)
        {
            self.config.assign(&exe, target, tile.level);
        }
        if self.config != before {
            self.changed();
        }
        // Wait for the slider to be let go, so a drag is one write, not hundreds.
        if !ui.input(|i| i.pointer.any_down()) {
            self.save();
        }
    }

    fn channel_controls(&mut self, ui: &mut Ui, index: usize, report: &Report) {
        let channel = &mut self.config.channels[index];
        ui.horizontal(|ui| {
            ui.heading(&channel.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if channel.muted { "Muted" } else { "Mute" };
                if ui.add(Button::new(label).selected(channel.muted)).clicked() {
                    channel.muted = !channel.muted;
                }
            });
        });

        let mut percent = (channel.volume * 100.0).round();
        ui.weak(format!("Volume {percent}%"));
        ui.spacing_mut().slider_width = ui.available_width();
        let slider = ui.add(Slider::new(&mut percent, 0.0..=100.0).show_value(false));
        if slider.changed() {
            channel.volume = percent / 100.0;
        }
        name_for_screen_readers(ui, slider.id, format!("{} volume", channel.name));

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
                    if ui.selectable_value(&mut channel.device, id, &device.name).clicked() {
                        channel.device_name = device.name.clone();
                    }
                }
            })
            .response;
        name_for_screen_readers(ui, combo.id, format!("{} output", channel.name));
        combo.on_hover_text(selected);
    }
}

fn name_for_screen_readers(ui: &Ui, id: Id, name: String) {
    ui.ctx().accesskit_node_builder(id, |node| node.set_label(name));
}

/// One tile per app, however many streams or processes it has. Apps on a
/// channel stay listed when closed, so they can still be taken off it.
fn tiles(config: &Config, report: &Report) -> Vec<Tile> {
    let mut tiles = BTreeMap::new();
    for (exe, app) in config.apps.iter().filter(|(_, app)| app.channel.is_some()) {
        let tile = Tile {
            exe: exe.clone(),
            running: false,
            playing: false,
            level: app.original,
            error: None,
        };
        tiles.insert(exe.clone(), tile);
    }
    for s in &report.snapshot.sessions {
        let tile = tiles.entry(s.exe.clone()).or_insert_with(|| Tile {
            exe: s.exe.clone(),
            running: true,
            playing: false,
            level: s.level,
            error: report.errors.get(&s.exe).cloned(),
        });
        tile.running = true;
        tile.playing |= s.playing;
        tile.error = report.errors.get(&s.exe).cloned();
    }
    tiles.into_values().collect()
}

fn show_tile(ui: &mut Ui, tile: &Tile) {
    let id = Id::unique(("app", &tile.exe));
    let response = ui
        .dnd_drag_source(id, DraggedApp(tile.exe.clone()), |ui| {
            Frame::new()
                .fill(ui.visuals().widgets.inactive.bg_fill)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let name = RichText::new(display_name(&tile.exe));
                    let (name, status) = match (&tile.error, tile.running, tile.playing) {
                        (Some(_), ..) => (name, RichText::new("Couldn't move").color(AMBER)),
                        (_, false, _) => (name.weak(), RichText::new("Not running").weak()),
                        (_, _, true) => (name, RichText::new("Playing").color(GREEN)),
                        _ => (name, RichText::new("Silent").weak()),
                    };
                    ui.add(Label::new(name.strong()).truncate().selectable(false));
                    ui.add(Label::new(status.small()).selectable(false));
                });
        })
        .response;
    if let Some(error) = &tile.error {
        response.on_hover_text(error);
    }
}

fn display_name(exe: &str) -> String {
    let name = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo_audio::DemoAudio, engine::Engine};
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, vec2};
    use egui_kittest::{Harness, kittest::Queryable};
    use std::sync::{Arc, Mutex, mpsc};

    fn harness() -> (Harness<'static, Mixer>, mpsc::Receiver<Config>, PathBuf) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("audiomixr-ui-{}-{n}", std::process::id()));
        let config = Config::default();
        let report = Engine::default().sync(&mut DemoAudio::new(), &config).unwrap();
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Ok(report)));
        let mixer = Mixer::new(config, dir.join("config.json"), tx, shared, None);
        let harness = Harness::builder()
            .with_size(vec2(1000.0, 460.0))
            .build_ui_state(|ui, mixer: &mut Mixer| mixer.show(ui), mixer);
        (harness, rx, dir)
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
            h.event(event);
            h.step();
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
        assert_eq!(changes.try_iter().last().unwrap(), h.state().config);
        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert_eq!(saved, h.state().config);

        if let Some(path) = std::env::var_os("AUDIOMIXR_SCREENSHOT") {
            h.render().unwrap().save(path).unwrap();
        }

        let from = h.get_by_label("Discord").rect().center();
        let to = h.get_by_label("Apps").rect().center() + vec2(0.0, 250.0);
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
    fn mute_button_mutes_only_its_channel() {
        let (mut h, _changes, dir) = harness();
        h.run();
        h.get_all_by_label("Mute").next().unwrap().click();
        h.run();
        assert_eq!(h.state().config.channels.iter().filter(|c| c.muted).count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
