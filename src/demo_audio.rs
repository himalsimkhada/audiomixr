//! Pretend devices and apps, so the window can be worked on without Windows.

use crate::engine::{Backend, Loudness};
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
            default_device: Some("headset".into()),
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
    fn set_route(&mut self, _pid: u32, _device: Option<&str>) -> Result<bool, String> {
        Ok(true)
    }
    fn set_level(&mut self, id: &str, level: Level) -> Result<(), String> {
        for s in self.0.sessions.iter_mut().filter(|s| s.id == id) {
            s.level = level;
        }
        Ok(())
    }
    fn set_default_device(&mut self, device: &str) -> Result<(), String> {
        self.0.default_device = Some(device.into());
        Ok(())
    }
    fn loudness(&mut self) -> Loudness {
        let playing = self.0.sessions.iter().filter(|s| s.playing);
        let playing: Vec<_> = playing.map(|s| (s.exe.clone(), s.pid)).collect();
        Box::new(move || {
            let time = std::time::SystemTime::UNIX_EPOCH
                .elapsed()
                .map_or(0.0, |t| (t.as_millis() % 1_000_000) as f32 / 1000.0);
            let beat = |pid: u32| (time * (4.0 + pid as f32)).sin().powi(2);
            let loud = playing.iter();
            loud.map(|(exe, pid)| (exe.clone(), 0.7 * beat(*pid)))
                .collect()
        })
    }
}
