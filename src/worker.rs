//! Background thread that owns the audio connection.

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

/// How often to look for newly started apps. Config changes apply at once.
const POLL: Duration = Duration::from_secs(1);

pub fn spawn<B: Backend>(
    connect: impl FnOnce() -> Result<B, String> + Send + 'static,
    mut config: Config,
    changes: Receiver<Config>,
    shared: Shared,
    notify: impl Fn() + Send + 'static,
) {
    thread::spawn(move || {
        let publish = |result: Result<Report, String>| {
            let mut current = shared.lock().unwrap();
            if *current != result {
                *current = result;
                drop(current);
                notify();
            }
        };
        let mut backend = match connect() {
            Ok(backend) => backend,
            Err(e) => return publish(Err(e)),
        };
        let mut engine = Engine::default();
        loop {
            publish(engine.sync(&mut backend, &config));
            match changes.recv_timeout(POLL) {
                Ok(new) => config = changes.try_iter().last().unwrap_or(new),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}
