//! Background thread that owns the audio connection.

use crate::app::Notifier;
use crate::engine::{Backend, Engine, Report};
use crate::model::Config;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

pub type Shared = Arc<Mutex<Result<Report, String>>>;

pub enum Message {
    Config(Config),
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
        let mut look_again = false;
        loop {
            publish(engine.sync(&mut backend, &config));
            let wait = if look_again {
                SECOND_LOOK
            } else if notifier.has_window() {
                CHECK_WITH_WINDOW
            } else {
                CHECK_IN_TRAY
            };
            look_again = false;
            let first = match messages.recv_timeout(wait) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            for message in std::iter::once(first).chain(messages.try_iter()) {
                match message {
                    Message::Config(new) => config = new,
                    Message::AudioChanged => look_again = true,
                }
            }
        }
    });
}
