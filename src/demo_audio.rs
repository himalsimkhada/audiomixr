//! Pretend devices and apps, so the window can be worked on without Windows.

use crate::engine::Backend;
use crate::model::{AppInfo, Device, Level, Session, Snapshot};

pub struct DemoAudio(pub Snapshot);

impl DemoAudio {
    pub fn new() -> Self {
        let device = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
        };
        let session = |pid: u32, exe: &str, playing| Session {
            id: exe.into(),
            pid,
            exe: exe.into(),
            level: Level {
                volume: 1.0,
                muted: false,
            },
            playing,
        };
        let app = |exe: &str, name: &str| {
            (
                exe.into(),
                AppInfo {
                    name: name.into(),
                    icon: None,
                },
            )
        };
        Self(Snapshot {
            apps: [
                app("chrome.exe", "Google Chrome"),
                app("discord.exe", "Discord"),
                app("eldenring.exe", "ELDEN RING"),
                app("spotify.exe", "Spotify"),
            ]
            .into(),
            devices: vec![
                device("headset", "Headphones (Arctis Nova 7)"),
                device("speakers", "Speakers (Realtek Audio)"),
            ],
            sessions: vec![
                session(1, "chrome.exe", true),
                session(2, "discord.exe", true),
                session(3, "eldenring.exe", true),
                session(4, "spotify.exe", false),
            ],
        })
    }
}

impl Backend for DemoAudio {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        Ok(self.0.clone())
    }
    fn set_route(&mut self, _pid: u32, _device: Option<&str>) -> Result<(), String> {
        Ok(())
    }
    fn set_level(&mut self, id: &str, level: Level) -> Result<(), String> {
        for s in self.0.sessions.iter_mut().filter(|s| s.id == id) {
            s.level = level;
        }
        Ok(())
    }
}
