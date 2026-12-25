//! Background thread that owns the audio connection.

use crate::app::Notifier;
use crate::engine::{Backend, Engine, Report};
use crate::meters::{self, Meter, Meters};
use crate::model::Config;
use std::{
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
    /// Checks are rare in the tray, so bring everything up to date.
    WindowOpened,
    /// Windows says that a device or app appeared or changed.
    #[cfg_attr(not(windows), allow(dead_code))]
    AudioChanged,
}

/// Windows announces new apps and devices, so checking is mostly for what it
/// does not announce: an app going silent or closing. That only matters
/// while someone is looking.
const CHECK_WITH_WINDOW: Duration = Duration::from_secs(2);
const CHECK_IN_TRAY: Duration = Duration::from_secs(15);
/// A new app may not be listed yet when it is announced, so look again.
const SECOND_LOOK: Duration = Duration::from_millis(400);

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
        let mut look_again = false;
        let mut playing = false;
        let mut next_sync = Instant::now();
        let mut next_reading = next_sync;
        loop {
            if Instant::now() >= next_sync {
                let mut result = engine.sync(&mut backend, &config);
                if let Ok(report) = &mut result {
                    report
                        .default_device_error
                        .clone_from(&default_device_error);
                }
                playing = result
                    .as_ref()
                    .is_ok_and(|report| report.snapshot.sessions.iter().any(|s| s.playing));
                publish(result);
                next_sync = Instant::now()
                    + if look_again {
                        SECOND_LOOK
                    } else if notifier.has_window() {
                        CHECK_WITH_WINDOW
                    } else {
                        CHECK_IN_TRAY
                    };
                look_again = false;
            }

            let mut wake_at = next_sync;
            if playing && notifier.has_window() && meter.watched(&meters) {
                if Instant::now() >= next_reading {
                    next_reading = Instant::now() + meters::TICK;
                    if meter.update(&meters, backend.peaks()) {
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
            for message in std::iter::once(first).chain(messages.try_iter()) {
                match message {
                    Message::Config(new) => config = new,
                    Message::SetDefaultDevice(id) => {
                        default_device_error = backend.set_default_device(&id).err();
                    }
                    Message::WindowOpened => {}
                    Message::AudioChanged => look_again = true,
                }
            }
            next_sync = Instant::now();
        }
    });
}
