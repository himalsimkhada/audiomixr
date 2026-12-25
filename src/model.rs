//! Channels, saved app choices, and the settings file. No Windows code here.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub name: String,
    /// 0.0 to 1.0
    pub volume: f32,
    pub muted: bool,
    /// Output device id. `None` follows the Windows default.
    pub device: Option<String>,
    /// Remembered so the UI can name a device that is unplugged.
    #[serde(default)]
    pub device_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub volume: f32,
    pub muted: bool,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppEntry {
    /// Index into `Config::channels`. `None` means the Default channel. Such
    /// an entry is dropped once the app is fully handed back to Windows.
    pub channel: Option<usize>,
    /// The app's volume before AudioMixr first touched it.
    pub original: Level,
    /// Whether AudioMixr has chosen this app's output, and so must undo that.
    #[serde(default = "yes")]
    pub routed: bool,
    /// Friendly name, remembered for when the app is closed.
    #[serde(default)]
    pub name: String,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub channels: Vec<Channel>,
    /// For apps that are not on a channel. At full volume and not muted, those
    /// apps are left alone entirely.
    #[serde(default)]
    pub default: Level,
    /// Keyed by lower-case exe name, so app updates that change the folder
    /// (Discord does this) keep their channel.
    #[serde(default)]
    pub apps: BTreeMap<String, AppEntry>,
    #[serde(default)]
    pub settings: Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show_in_tray: bool,
    pub lines: Lines,
    /// Write down how busy AudioMixr is.
    pub log: bool,
}

/// When the lines beside playing apps move with the sound.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Lines {
    /// Not shown at all.
    Off,
    /// While AudioMixr is the window in front.
    Focused,
    /// Whenever the window is open.
    On,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            show_in_tray: true,
            lines: Lines::On,
            log: false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let channel = |name: &str| Channel {
            name: name.into(),
            volume: 1.0,
            muted: false,
            device: None,
            device_name: String::new(),
        };
        Self {
            channels: ["Game", "Chat", "Media", "Aux"].map(channel).into(),
            default: Level::default(),
            apps: BTreeMap::new(),
            settings: Settings::default(),
        }
    }
}

impl Config {
    /// Missing file gives defaults; an unreadable one is an error, so that we
    /// never silently overwrite it.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut config: Self = serde_json::from_str(&text)?;
        for channel in &mut config.channels {
            channel.volume = channel.volume.clamp(0.0, 1.0);
        }
        config.default.volume = config.default.volume.clamp(0.0, 1.0);
        let count = config.channels.len();
        for app in config.apps.values_mut() {
            app.original.volume = app.original.volume.clamp(0.0, 1.0);
            app.channel = app.channel.filter(|&c| c < count);
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write then rename, so a crash cannot leave half a file.
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(tmp, path)
    }

    /// Whether going from `old` to this can take more than setting volumes.
    pub fn needs_check(&self, old: &Self) -> bool {
        let devices =
            |c: &Self| -> Vec<_> { c.channels.iter().map(|c| c.device.clone()).collect() };
        // Apps are handed back to Windows once Default changes nothing.
        let plain = |c: &Self| c.default == Level::default();
        self.apps != old.apps || devices(self) != devices(old) || plain(self) != plain(old)
    }

    pub fn channel_of(&self, exe: &str) -> Option<usize> {
        self.apps.get(exe).and_then(|a| a.channel)
    }

    /// Puts an app on a channel, or takes it off with `None`. `current` is its
    /// volume now, kept only the first time so it can be restored later.
    pub fn assign(&mut self, exe: &str, channel: Option<usize>, current: Level) {
        match self.apps.get_mut(exe) {
            Some(app) => {
                app.channel = channel;
                app.routed |= channel.is_some();
            }
            None if channel.is_some() => {
                let app = AppEntry {
                    channel,
                    original: current,
                    routed: true,
                    name: String::new(),
                };
                self.apps.insert(exe.to_owned(), app);
            }
            None => {}
        }
    }

    /// While the Default channel changes anything, every app on it needs an
    /// entry, to remember its own volume. Returns whether any was added.
    pub fn adopt(&mut self, sessions: &[Session]) -> bool {
        let before = self.apps.len();
        if self.default != Level::default() {
            for s in sessions {
                self.apps.entry(s.exe.clone()).or_insert_with(|| AppEntry {
                    channel: None,
                    original: s.level,
                    routed: false,
                    name: String::new(),
                });
            }
        }
        self.apps.len() != before
    }

    /// Windows has the app back on its default output, and at its own volume
    /// unless the Default channel changes that.
    pub fn released(&mut self, exe: &str) -> bool {
        match self.apps.get_mut(exe) {
            Some(app) if app.channel.is_none() => {
                if self.default == Level::default() {
                    self.apps.remove(exe);
                    true
                } else {
                    std::mem::take(&mut app.routed)
                }
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// Unique per audio stream.
    pub id: String,
    pub pid: u32,
    /// Lower-case exe name.
    pub exe: String,
    pub level: Level,
    pub playing: bool,
}

#[derive(Debug, PartialEq)]
pub struct Icon {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    pub name: String,
    pub icon: Option<Arc<Icon>>,
}

/// "discord.exe" becomes "Discord", for apps that do not name themselves.
pub fn name_from_exe(exe: &str) -> String {
    let name = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut chars = name.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Name and icon, by exe name.
    pub apps: BTreeMap<String, AppInfo>,
    pub devices: Vec<Device>,
    /// Id of the device Windows plays on by default.
    pub default_device: Option<String>,
    pub sessions: Vec<Session>,
}

/// Windows session identifiers look like
/// `{0.0.0.0}.{guid}|\Device\HarddiskVolume3\Apps\Game.exe%b{guid}`.
/// Reading the name from here works even for protected games that refuse
/// to be opened.
#[cfg(any(windows, test))]
pub fn exe_from_session_id(id: &str) -> Option<String> {
    let path = id.split_once('|')?.1.split("%b").next()?;
    let name = path.rsplit('\\').next()?;
    let name = name.to_lowercase();
    // Store apps may have a package name or "#" here instead of a path.
    name.ends_with(".exe").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exe_name() {
        let id = r"{0.0.0.00000000}.{abc}|\Device\HarddiskVolume3\My Apps\Discord.exe%b{0000}";
        assert_eq!(exe_from_session_id(id).as_deref(), Some("discord.exe"));
        assert_eq!(exe_from_session_id("{a}|#%b{0}"), None);
        assert_eq!(exe_from_session_id("junk"), None);
        let store_app = "{a}|Some.Package_8wekyb3d8bbwe!App%b{0}";
        assert_eq!(exe_from_session_id(store_app), None);
    }

    #[test]
    fn original_volume_survives_channel_changes() {
        let mut c = Config::default();
        c.assign(
            "a.exe",
            Some(0),
            Level {
                volume: 0.4,
                muted: false,
            },
        );
        c.assign(
            "a.exe",
            Some(1),
            Level {
                volume: 0.9,
                muted: true,
            },
        );
        assert_eq!(c.channel_of("a.exe"), Some(1));
        assert_eq!(c.apps["a.exe"].original.volume, 0.4);
    }

    #[test]
    fn settings_round_trip_and_bad_file_is_an_error() {
        let dir = std::env::temp_dir().join(format!("audiomixr-test-{}", std::process::id()));
        let path = dir.join("config.json");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        let mut c = Config::default();
        c.assign(
            "a.exe",
            Some(2),
            Level {
                volume: 0.5,
                muted: false,
            },
        );
        c.save(&path).unwrap();
        c.save(&path).unwrap(); // replacing an existing file works too
        assert_eq!(Config::load(&path).unwrap(), c);
        // A file from before there were settings still loads.
        fs::write(&path, r#"{"channels":[]}"#).unwrap();
        assert!(Config::load(&path).unwrap().settings.show_in_tray);
        // So does one from 0.5.2, which had another setting for the lines.
        let old = r#"{"channels":[],"settings":{"always_animate":false}}"#;
        fs::write(&path, old).unwrap();
        assert_eq!(Config::load(&path).unwrap().settings.lines, Lines::On);
        fs::write(&path, "{broken").unwrap();
        assert!(Config::load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
