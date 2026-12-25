//! Makes Windows match the config. Each change is sent once, not on every
//! pass, so a volume the user changes elsewhere is not fought over.

use crate::{
    activity::{self, Work},
    model::{Config, Level, Session, Snapshot},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};

/// Reads how loud each playing app is right now, from 0 to 1, by exe name.
pub type Loudness = Box<dyn FnMut() -> Vec<(String, f32)> + Send>;

/// How long to remember where an app was sent once its sound has gone. Sending
/// it anywhere makes its sound stop for a moment; forgetting it then would
/// mean sending it again, which stops the sound again, without end.
const REMEMBER: Duration = Duration::from_secs(10);

struct Route {
    exe: String,
    device: Option<String>,
    seen: Instant,
}

pub trait Backend {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    /// `None` means follow the Windows default. Returns whether that changed
    /// anything; if so, the app's sound may stop for a moment.
    fn set_route(&mut self, pid: u32, device: Option<&str>) -> Result<bool, String>;
    fn set_level(&mut self, session_id: &str, level: Level) -> Result<(), String>;
    /// Changes the default output for all of Windows.
    fn set_default_device(&mut self, device: &str) -> Result<(), String>;
    /// For the apps playing in the last snapshot.
    fn loudness(&mut self) -> Loudness {
        Box::new(Vec::new)
    }
}

#[derive(Default)]
pub struct Engine {
    routes: HashMap<u32, Route>,
    levels: HashMap<String, Level>,
    /// Whether the last `sync` sent an app to another output.
    pub moved: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub snapshot: Snapshot,
    /// Apps now fully handed back to Windows; their saved entry can go.
    pub released: Vec<String>,
    /// Exe name to what went wrong.
    pub errors: BTreeMap<String, String>,
    /// Why the default output could not be changed.
    pub default_device_error: Option<String>,
}

impl Engine {
    pub fn sync(&mut self, backend: &mut impl Backend, config: &Config) -> Result<Report, String> {
        let mut snapshot = backend.snapshot()?;
        let default_is_plain = config.default == Level::default();
        self.moved = false;
        let mut errors = BTreeMap::new();
        let mut releasing = HashSet::new();

        // Forget closed apps, since Windows reuses process ids.
        let now = Instant::now();
        for s in &snapshot.sessions {
            if let Some(route) = self.routes.get_mut(&s.pid)
                && route.exe == s.exe
            {
                route.seen = now;
            }
        }
        self.routes.retain(|_, route| now - route.seen < REMEMBER);
        self.levels
            .retain(|id, _| snapshot.sessions.iter().any(|s| s.id == *id));

        for s in &mut snapshot.sessions {
            let Some(app) = config.apps.get(&s.exe) else {
                self.routes.remove(&s.pid);
                self.levels.remove(&s.id);
                continue;
            };
            let channel = app.channel.and_then(|c| config.channels.get(c));
            if channel.is_none() && (default_is_plain || app.routed) {
                releasing.insert(s.exe.clone());
            }

            let device = channel.and_then(|c| c.device.clone());
            // Unplugged device: leave the route alone and retry when it's back.
            let available = device
                .as_ref()
                .is_none_or(|id| snapshot.devices.iter().any(|d| d.id == *id));
            let there = self
                .routes
                .get(&s.pid)
                .is_some_and(|r| r.exe == s.exe && r.device == device);
            if !available || !app.routed {
                self.routes.remove(&s.pid);
            } else if !there {
                match backend.set_route(s.pid, device.as_deref()) {
                    Ok(changed) => {
                        if changed {
                            self.moved = true;
                            activity::count(Work::Move);
                        }
                        let exe = s.exe.clone();
                        let route = Route {
                            exe,
                            device,
                            seen: now,
                        };
                        self.routes.insert(s.pid, route);
                    }
                    Err(e) => {
                        errors.insert(s.exe.clone(), e);
                    }
                }
            }

            if let Err(e) = self.set_level(backend, config, s) {
                errors.insert(s.exe.clone(), e);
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
            default_device_error: None,
        })
    }

    /// For when only volumes changed since the last `sync`: sets them without
    /// looking at everything again, since a slider being dragged asks for this
    /// many times a second. Returns whether all of it worked.
    pub fn set_levels(
        &mut self,
        backend: &mut impl Backend,
        config: &Config,
        sessions: &mut [Session],
    ) -> bool {
        let mut worked = true;
        for s in sessions {
            worked &= self.set_level(backend, config, s).is_ok();
        }
        worked
    }

    fn set_level(
        &mut self,
        backend: &mut impl Backend,
        config: &Config,
        s: &mut Session,
    ) -> Result<(), String> {
        let Some(app) = config.apps.get(&s.exe) else {
            return Ok(());
        };
        // The channel scales the app's own volume, so a quiet app does not
        // jump to full volume when dropped on a channel.
        let level = match app.channel.and_then(|c| config.channels.get(c)) {
            Some(c) => Level {
                volume: app.original.volume * c.volume,
                muted: c.muted,
            },
            None => Level {
                volume: app.original.volume * config.default.volume,
                muted: app.original.muted || config.default.muted,
            },
        };
        if self.levels.get(&s.id) != Some(&level) {
            backend.set_level(&s.id, level)?;
            self.levels.insert(s.id.clone(), level);
            // Keep the report current: an app's own volume may be read from it.
            s.level = level;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Device;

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
        fn set_route(&mut self, pid: u32, device: Option<&str>) -> Result<bool, String> {
            if self.fail_route {
                return Err("no".into());
            }
            self.routes.push((pid, device.map(Into::into)));
            Ok(true)
        }
        fn set_default_device(&mut self, device: &str) -> Result<(), String> {
            self.snap.default_device = Some(device.into());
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
                default_device: None,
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
        assert!(e.moved);
        e.sync(&mut f, &c).unwrap();
        assert!(!e.moved);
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
        f.snap.sessions.push(closed.clone()); // a new stream
        e.sync(&mut f, &c).unwrap();
        assert_eq!(f.routes.len(), 1, "it is still sent there");
        assert_eq!(f.levels.last().unwrap().0, "s3");
        (closed.id, closed.pid) = ("s4".into(), 9); // really restarted
        *f.snap.sessions.last_mut().unwrap() = closed;
        e.sync(&mut f, &c).unwrap();
        assert_eq!(f.routes.last().unwrap().0, 9);
        assert_eq!(f.levels.last().unwrap().0, "s4");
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
    fn default_channel_scales_other_apps_and_gives_them_back() {
        let (mut e, mut f, mut c) = setup();
        f.snap.sessions[1].level.volume = 0.6;
        c.default.volume = 0.5;
        assert!(c.adopt(&f.snap.sessions));
        let report = e.sync(&mut f, &c).unwrap();
        assert_eq!(
            f.levels.last().unwrap(),
            &(
                "s2".into(),
                Level {
                    volume: 0.3,
                    muted: false
                }
            )
        );
        // Its output was never touched, nor is it reported again and again.
        assert!(f.routes.iter().all(|(pid, _)| *pid == 1));
        assert!(report.released.is_empty());
        assert_eq!(c.channel_of("game.exe"), Some(0));

        f.snap.sessions = report.snapshot.sessions;
        c.default.volume = 1.0;
        let report = e.sync(&mut f, &c).unwrap();
        assert_eq!(report.released, ["other.exe"]);
        assert_eq!(f.levels.last().unwrap().1.volume, 0.6);
        assert!(c.released("other.exe") && !c.apps.contains_key("other.exe"));
        // Lowering it again at once must not take 0.3 for the app's own volume.
        c.default.volume = 0.5;
        c.adopt(&report.snapshot.sessions);
        assert_eq!(c.apps["other.exe"].original.volume, 0.6);
    }

    #[test]
    fn app_moved_to_a_lowered_default_channel_loses_only_its_output() {
        let (mut e, mut f, mut c) = setup();
        e.sync(&mut f, &c).unwrap();
        c.default.volume = 0.5;
        c.assign("game.exe", None, FULL);
        assert_eq!(e.sync(&mut f, &c).unwrap().released, ["game.exe"]);
        assert_eq!(f.routes.last(), Some(&(1, None)));
        assert_eq!(f.levels.last().unwrap().1.volume, 0.4);
        assert!(c.released("game.exe") && !c.released("game.exe"));
        assert_eq!(c.apps["game.exe"].original.volume, 0.8);
        assert!(e.sync(&mut f, &c).unwrap().released.is_empty());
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
