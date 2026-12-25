//! Makes Windows match the config. Each change is sent once, not on every
//! pass, so a volume the user changes elsewhere is not fought over.

use crate::model::{Config, Level, Snapshot};
use std::collections::{BTreeMap, HashMap, HashSet};

pub trait Backend {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    /// `None` means follow the Windows default.
    fn set_route(&mut self, pid: u32, device: Option<&str>) -> Result<(), String>;
    fn set_level(&mut self, session_id: &str, level: Level) -> Result<(), String>;
}

#[derive(Default)]
pub struct Engine {
    routes: HashMap<u32, (String, Option<String>)>,
    levels: HashMap<String, Level>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub snapshot: Snapshot,
    /// Apps now fully handed back to Windows; their saved entry can go.
    pub released: Vec<String>,
    /// Exe name to what went wrong.
    pub errors: BTreeMap<String, String>,
}

impl Engine {
    pub fn sync(&mut self, backend: &mut impl Backend, config: &Config) -> Result<Report, String> {
        let snapshot = backend.snapshot()?;
        let mut errors = BTreeMap::new();
        let mut releasing = HashSet::new();

        // Forget closed apps, since Windows reuses process ids.
        self.routes.retain(|pid, (exe, _)| {
            snapshot
                .sessions
                .iter()
                .any(|s| s.pid == *pid && s.exe == *exe)
        });
        self.levels
            .retain(|id, _| snapshot.sessions.iter().any(|s| s.id == *id));

        for s in &snapshot.sessions {
            let Some(app) = config.apps.get(&s.exe) else {
                self.routes.remove(&s.pid);
                self.levels.remove(&s.id);
                continue;
            };
            let channel = app.channel.and_then(|c| config.channels.get(c));
            if channel.is_none() {
                releasing.insert(s.exe.clone());
            }

            let device = channel.and_then(|c| c.device.clone());
            // Unplugged device: leave the route alone and retry when it's back.
            let available = device
                .as_ref()
                .is_none_or(|id| snapshot.devices.iter().any(|d| d.id == *id));
            let route = (s.exe.clone(), device);
            if !available {
                self.routes.remove(&s.pid);
            } else if self.routes.get(&s.pid) != Some(&route) {
                match backend.set_route(s.pid, route.1.as_deref()) {
                    Ok(()) => {
                        self.routes.insert(s.pid, route);
                    }
                    Err(e) => {
                        errors.insert(s.exe.clone(), e);
                    }
                }
            }

            // The channel scales the app's own volume, so a quiet app does not
            // jump to full volume when dropped on a channel.
            let level = channel.map_or(app.original, |c| Level {
                volume: app.original.volume * c.volume,
                muted: c.muted,
            });
            if self.levels.get(&s.id) != Some(&level) {
                match backend.set_level(&s.id, level) {
                    Ok(()) => {
                        self.levels.insert(s.id.clone(), level);
                    }
                    Err(e) => {
                        errors.insert(s.exe.clone(), e);
                    }
                }
            }
        }

        let mut released: Vec<_> = releasing
            .into_iter()
            .filter(|exe| !errors.contains_key(exe))
            .collect();
        released.sort();
        Ok(Report {
            snapshot,
            released,
            errors,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Device, Session};

    #[derive(Default)]
    struct Fake {
        snap: Snapshot,
        routes: Vec<(u32, Option<String>)>,
        levels: Vec<(String, Level)>,
        fail_route: bool,
    }

    impl Backend for Fake {
        fn snapshot(&mut self) -> Result<Snapshot, String> {
            Ok(self.snap.clone())
        }
        fn set_route(&mut self, pid: u32, device: Option<&str>) -> Result<(), String> {
            if self.fail_route {
                return Err("no".into());
            }
            self.routes.push((pid, device.map(Into::into)));
            Ok(())
        }
        fn set_level(&mut self, id: &str, level: Level) -> Result<(), String> {
            self.levels.push((id.into(), level));
            Ok(())
        }
    }

    const FULL: Level = Level {
        volume: 1.0,
        muted: false,
    };

    fn setup() -> (Engine, Fake, Config) {
        let session = |id: &str, pid, exe: &str| Session {
            id: id.into(),
            pid,
            exe: exe.into(),
            level: FULL,
            playing: true,
        };
        let fake = Fake {
            snap: Snapshot {
                devices: vec![Device {
                    id: "headset".into(),
                    name: "Headset".into(),
                }],
                apps: BTreeMap::new(),
                sessions: vec![session("s1", 1, "game.exe"), session("s2", 2, "other.exe")],
            },
            ..Default::default()
        };
        let mut config = Config::default();
        config.channels[0].device = Some("headset".into());
        config.channels[0].volume = 0.5;
        config.assign(
            "game.exe",
            Some(0),
            Level {
                volume: 0.8,
                muted: false,
            },
        );
        (Engine::default(), fake, config)
    }

    #[test]
    fn applies_once_and_leaves_other_apps_alone() {
        let (mut e, mut f, c) = setup();
        e.sync(&mut f, &c).unwrap();
        e.sync(&mut f, &c).unwrap();
        assert_eq!(f.routes, [(1, Some("headset".into()))]);
        assert_eq!(
            f.levels,
            [(
                "s1".into(),
                Level {
                    volume: 0.4,
                    muted: false
                }
            )]
        );
    }

    #[test]
    fn restarted_app_goes_back_to_its_channel() {
        let (mut e, mut f, c) = setup();
        e.sync(&mut f, &c).unwrap();
        let mut closed = f.snap.sessions.remove(0);
        e.sync(&mut f, &c).unwrap();
        closed.id = "s3".into();
        f.snap.sessions.push(closed); // same pid, reused
        e.sync(&mut f, &c).unwrap();
        assert_eq!(f.routes.len(), 2);
        assert_eq!(f.levels.last().unwrap().0, "s3");
    }

    #[test]
    fn unplugged_device_is_retried_when_it_returns() {
        let (mut e, mut f, c) = setup();
        let devices = std::mem::take(&mut f.snap.devices);
        e.sync(&mut f, &c).unwrap();
        assert!(f.routes.is_empty());
        f.snap.devices = devices;
        e.sync(&mut f, &c).unwrap();
        assert_eq!(f.routes.len(), 1);
    }

    #[test]
    fn removing_restores_default_output_and_volume() {
        let (mut e, mut f, mut c) = setup();
        e.sync(&mut f, &c).unwrap();
        c.assign("game.exe", None, FULL);
        let report = e.sync(&mut f, &c).unwrap();
        assert_eq!(report.released, ["game.exe"]);
        assert_eq!(f.routes.last(), Some(&(1, None)));
        assert_eq!(f.levels.last().unwrap().1.volume, 0.8);
    }

    #[test]
    fn failure_is_reported_and_retried() {
        let (mut e, mut f, mut c) = setup();
        c.assign("game.exe", None, FULL);
        f.fail_route = true;
        let report = e.sync(&mut f, &c).unwrap();
        assert!(report.released.is_empty() && report.errors.contains_key("game.exe"));
        f.fail_route = false;
        assert_eq!(e.sync(&mut f, &c).unwrap().released, ["game.exe"]);
    }
}
