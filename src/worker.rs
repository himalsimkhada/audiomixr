//! Background thread that owns the audio connection.

use crate::app::Notifier;
use crate::engine::{Backend, Engine, Report};
use crate::meters::{self, Meter, Meters};
use crate::model::Config;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

pub type Shared = Arc<Mutex<Result<Report, String>>>;

pub enum Message {
    Config(Config),
    /// Make this the default output for all of Windows.
    SetDefaultDevice(String),
    /// Somebody started looking at the window, so bring it up to date.
    Look,
    /// Windows says that a device or app appeared or changed.
    #[cfg_attr(not(windows), allow(dead_code))]
    AudioChanged,
}

/// Windows announces new apps and devices, so checking is mostly for what it
/// does not announce: an app going silent or closing. That only matters
/// while someone is looking.
const CHECK_WITH_WINDOW: Duration = Duration::from_secs(2);
const CHECK_IN_TRAY: Duration = Duration::from_secs(15);
/// A new app may not be listed yet when it is announced, and an app sent to
/// another output starts a new stream there, so look often for a while.
const CHECK_WHILE_SETTLING: Duration = Duration::from_millis(250);
const SETTLING: Duration = Duration::from_secs(2);

/// Bridges the gap while an app changes output: its old stream has stopped and
/// the new one has not started, but it should not seem to have gone silent.
#[derive(Default)]
struct Settling {
    until: Option<Instant>,
    /// When each app was last really playing.
    heard: BTreeMap<String, Instant>,
}

impl Settling {
    fn start(&mut self, now: Instant) {
        self.until = Some(now + SETTLING);
    }

    fn active(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    fn apply(&mut self, report: &mut Report, now: Instant) {
        let sessions = &mut report.snapshot.sessions;
        for s in sessions.iter().filter(|s| s.playing) {
            self.heard.insert(s.exe.clone(), now);
        }
        // Long enough to cover the time between two ordinary checks as well.
        let recent = CHECK_WITH_WINDOW + SETTLING;
        self.heard.retain(|_, heard| now - *heard < recent);
        if self.active(now) {
            for s in sessions.iter_mut() {
                s.playing |= self.heard.contains_key(&s.exe);
            }
        }
    }
}

pub fn spawn<B: Backend>(
    connect: impl FnOnce() -> Result<B, String> + Send + 'static,
    mut config: Config,
    messages: Receiver<Message>,
    shared: Shared,
    meters: Arc<Meters>,
    notifier: Notifier,
) {
    thread::spawn(move || {
        let publish = |result: Result<Report, String>| {
            let mut current = shared.lock().unwrap();
            if *current != result {
                *current = result;
                drop(current);
                notifier.wake();
            }
        };
        let mut backend = match connect() {
            Ok(backend) => backend,
            Err(e) => return publish(Err(e)),
        };
        let mut engine = Engine::default();
        let mut meter = Meter::default();
        let mut default_device_error = None;
        let mut settling = Settling::default();
        // Apps with moving lines.
        let mut playing = Vec::<String>::new();
        let mut next_sync = Instant::now();
        let mut last_sync = next_sync;
        let mut next_reading = next_sync;
        loop {
            if Instant::now() >= next_sync {
                let mut result = engine.sync(&mut backend, &config);
                if let Ok(report) = &mut result {
                    report
                        .default_device_error
                        .clone_from(&default_device_error);
                }
                let now = Instant::now();
                if engine.moved {
                    settling.start(now);
                }
                playing.clear();
                if let Ok(report) = &mut result {
                    settling.apply(report, now);
                    let sessions = report.snapshot.sessions.iter();
                    playing.extend(sessions.filter(|s| s.playing).map(|s| s.exe.clone()));
                }
                publish(result);
                last_sync = now;
                next_sync = now
                    + if settling.active(now) {
                        CHECK_WHILE_SETTLING
                    } else if notifier.has_window() {
                        CHECK_WITH_WINDOW
                    } else {
                        CHECK_IN_TRAY
                    };
            }

            let mut wake_at = next_sync;
            if !playing.is_empty() && notifier.has_window() && meter.watched(&meters) {
                if Instant::now() >= next_reading {
                    next_reading = Instant::now() + meters::TICK;
                    // Between two streams an app has no meter; its lines rest.
                    let mut peaks = backend.peaks();
                    peaks.extend(playing.iter().map(|exe| (exe.clone(), 0.0)));
                    if meter.update(&meters, peaks) {
                        notifier.wake_once();
                    }
                }
                wake_at = wake_at.min(next_reading);
            }

            let wait = wake_at.saturating_duration_since(Instant::now());
            let first = match messages.recv_timeout(wait) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let mut urgent = false;
            for message in std::iter::once(first).chain(messages.try_iter()) {
                match message {
                    Message::Config(new) => {
                        config = new;
                        urgent = true;
                    }
                    Message::SetDefaultDevice(id) => {
                        default_device_error = backend.set_default_device(&id).err();
                        settling.start(Instant::now());
                        urgent = true;
                    }
                    Message::Look => urgent = true,
                    Message::AudioChanged => settling.start(Instant::now()),
                }
            }
            // A full check is not cheap, and some apps make Windows announce
            // new streams over and over.
            next_sync = if urgent {
                Instant::now()
            } else {
                next_sync.min(last_sync + CHECK_WHILE_SETTLING)
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo_audio::DemoAudio, model::Session};

    fn report(playing: bool) -> Report {
        let mut snapshot = DemoAudio::new().0;
        snapshot.sessions.truncate(1);
        snapshot.sessions[0].playing = playing;
        Report {
            snapshot,
            ..Default::default()
        }
    }

    fn shown_playing(settling: &mut Settling, playing: bool, now: Instant) -> bool {
        let mut report = report(playing);
        settling.apply(&mut report, now);
        report.snapshot.sessions.iter().any(|s: &Session| s.playing)
    }

    #[test]
    fn an_app_changing_output_does_not_seem_silent() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut settling = Settling::default();
        assert!(shown_playing(&mut settling, true, start));
        // Moved just before the next ordinary check would have come.
        settling.start(after(1900));
        assert!(shown_playing(&mut settling, false, after(1900)));
        assert!(shown_playing(&mut settling, false, after(2400)));
        assert!(shown_playing(&mut settling, true, after(2900)));
        assert!(!settling.active(after(3900)));
        // Pausing without a move shows at once, and is never hidden for long.
        assert!(!shown_playing(&mut settling, false, after(4000)));
        settling.start(after(20_000));
        assert!(!shown_playing(&mut settling, false, after(20_000)));
    }

    #[test]
    fn a_flood_of_announcements_does_not_cause_a_flood_of_checks() {
        use std::sync::atomic::{AtomicU32, Ordering};
        struct Counting(DemoAudio, Arc<AtomicU32>);
        impl Backend for Counting {
            fn snapshot(&mut self) -> Result<crate::model::Snapshot, String> {
                self.1.fetch_add(1, Ordering::Relaxed);
                self.0.snapshot()
            }
            fn set_route(&mut self, _: u32, _: Option<&str>) -> Result<(), String> {
                Ok(())
            }
            fn set_level(&mut self, _: &str, _: crate::model::Level) -> Result<(), String> {
                Ok(())
            }
            fn set_default_device(&mut self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        let checks = Arc::new(AtomicU32::new(0));
        let (messages, receiver) = std::sync::mpsc::channel();
        let backend = Counting(DemoAudio::new(), checks.clone());
        spawn(
            || Ok(backend),
            Config::default(),
            receiver,
            Shared::new(Mutex::new(Ok(Report::default()))),
            Arc::default(),
            Notifier::default(),
        );
        for _ in 0..200 {
            messages.send(Message::AudioChanged).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        let checks = checks.load(Ordering::Relaxed);
        assert!((2..=8).contains(&checks), "{checks} checks in a second");
    }

    /// Runs the real thread: the old stream stops when the app is moved, and
    /// the new one starts a little later.
    #[test]
    fn lines_keep_going_when_an_app_moves() {
        struct Moving(DemoAudio, Option<Instant>);
        impl Backend for Moving {
            fn snapshot(&mut self) -> Result<crate::model::Snapshot, String> {
                let mut snapshot = self.0.snapshot()?;
                let gap = Duration::from_millis(600);
                snapshot.sessions[0].playing = self.1.is_none_or(|at| at.elapsed() > gap);
                Ok(snapshot)
            }
            fn set_route(&mut self, _: u32, _: Option<&str>) -> Result<(), String> {
                self.1 = Some(Instant::now());
                Ok(())
            }
            fn set_level(&mut self, _: &str, _: crate::model::Level) -> Result<(), String> {
                Ok(())
            }
            fn set_default_device(&mut self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        let (messages, receiver) = std::sync::mpsc::channel();
        let shared = Shared::new(Mutex::new(Ok(Report::default())));
        let mut config = Config::default();
        let backend = || Ok(Moving(DemoAudio::new(), None));
        spawn(
            backend,
            config.clone(),
            receiver,
            shared.clone(),
            Arc::default(),
            Notifier::default(),
        );
        let playing = || {
            let shared = shared.lock().unwrap();
            let sessions = &shared.as_ref().unwrap().snapshot.sessions;
            sessions.iter().any(|s| s.exe == "chrome.exe" && s.playing)
        };
        thread::sleep(Duration::from_millis(200));
        assert!(playing());
        config.assign("chrome.exe", Some(2), Default::default());
        messages.send(Message::Config(config)).unwrap();
        messages.send(Message::AudioChanged).unwrap();
        for _ in 0..60 {
            thread::sleep(Duration::from_millis(50));
            assert!(playing(), "seemed silent during the move");
        }
    }
}
