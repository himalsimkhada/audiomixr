//! How loud each app is right now, for the four moving lines beside it. They
//! have a thread of their own, so that nothing else makes them stutter.

use crate::{
    activity::{self, Work},
    app::Notifier,
    engine::Loudness,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Time between readings.
const TICK: Duration = Duration::from_millis(66);
/// Line heights go from 0 to this. Coarse, so tiny changes draw nothing.
pub const FULL: u8 = 16;
/// Readings to show without the window drawing any before giving up on it. It
/// is then minimised, or on the settings page.
const PATIENCE: u32 = 15;
/// How often to see whether the window draws them again.
const UNWATCHED: Duration = Duration::from_millis(250);
/// A pause this long shows, so the log mentions it.
const LATE: Duration = Duration::from_millis(200);

#[derive(Default)]
pub struct Meters {
    lines: Mutex<BTreeMap<String, [u8; 4]>>,
    drawn: AtomicBool,
    resting: AtomicBool,
}

impl Meters {
    /// Heights of an app's four lines, if it has been measured.
    pub fn lines(&self, exe: &str) -> Option<[u8; 4]> {
        self.lines.lock().unwrap().get(exe).copied()
    }

    /// The window calls this each time it draws the lines.
    pub fn drawn(&self) {
        self.resting.store(false, Ordering::Relaxed);
        self.drawn.store(true, Ordering::Relaxed);
    }

    /// The window calls this when it shows no moving lines, on purpose.
    pub fn rest(&self) {
        self.resting.store(true, Ordering::Relaxed);
    }
}

/// The playing apps, and how to read their loudness.
pub type Playing = (Vec<String>, Loudness);

/// Moves the lines. Wants to be told what is playing after every check; until
/// then it sleeps if there is nothing to show or nobody to see it.
pub fn spawn(meters: Arc<Meters>, notifier: Notifier) -> Sender<Playing> {
    let (sender, receiver) = channel();
    thread::spawn(move || run(receiver, &meters, &notifier));
    sender
}

fn run(receiver: Receiver<Playing>, meters: &Meters, notifier: &Notifier) {
    let mut meter = Meter::default();
    let mut playing: Playing = (Vec::new(), Box::new(Vec::new));
    let mut next = Instant::now();
    // Unset while there is no reason to read.
    let mut last = None::<Instant>;
    loop {
        let (apps, read) = &mut playing;
        let received = if apps.is_empty() || !notifier.has_window() {
            last = None;
            receiver.recv().map_err(Into::into)
        } else if !meter.watched(meters) {
            last = None;
            receiver.recv_timeout(UNWATCHED)
        } else {
            let now = Instant::now();
            if now >= next {
                next = now + TICK;
                if let Some(gap) = last.replace(now).map(|last| now - last)
                    && gap >= LATE
                {
                    activity::took(Work::Late, gap);
                }
                if meter.unseen >= 3 {
                    activity::count(Work::Undrawn);
                }
                let mut peaks = activity::timed(Work::Lines, &mut *read);
                if peaks.iter().all(|(_, peak)| *peak == 0.0) {
                    activity::count(Work::Silent);
                }
                // While an app changes output it has no meter; its lines rest.
                peaks.extend(apps.iter().map(|exe| (exe.clone(), 0.0)));
                if meter.update(meters, peaks) {
                    notifier.wake_once();
                }
            }
            receiver.recv_timeout(next.saturating_duration_since(Instant::now()))
        };
        match received {
            Ok(new) => playing = new,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Turns loudness readings into lines.
#[derive(Default)]
pub struct Meter {
    levels: BTreeMap<String, [f32; 4]>,
    unseen: u32,
}

impl Meter {
    /// Whether anybody can see the lines.
    pub fn watched(&mut self, meters: &Meters) -> bool {
        if meters.drawn.swap(false, Ordering::Relaxed) {
            self.unseen = 0;
        }
        if meters.resting.load(Ordering::Relaxed) {
            return false;
        }
        self.unseen < PATIENCE
    }

    /// Takes peaks from 0 to 1. Returns whether there is anything new to draw.
    pub fn update(&mut self, meters: &Meters, peaks: Vec<(String, f32)>) -> bool {
        let mut loudest = BTreeMap::<String, f32>::new();
        for (exe, peak) in peaks {
            let level = loudest.entry(exe).or_default();
            // The square root makes quiet sounds visible too.
            *level = level.max(peak.clamp(0.0, 1.0).sqrt());
        }
        self.levels.retain(|exe, _| loudest.contains_key(exe));
        for (exe, now) in loudest {
            let [first, tallest, third, last] = self.levels.entry(exe).or_default();
            // The tallest jumps up at once and falls gently, and the others trail
            // behind it. A steady sound gives the shape of the icon.
            *last = *first * 0.73;
            *first = *third * 0.75;
            *third = *tallest * 0.74;
            *tallest = now.max(*tallest * 0.7);
        }
        let lines = self
            .levels
            .iter()
            .map(|(exe, levels)| {
                let lines = levels.map(|level| (level * FULL as f32).round() as u8);
                (exe.clone(), lines)
            })
            .collect();
        let mut shown = meters.lines.lock().unwrap();
        let changed = *shown != lines;
        *shown = lines;
        self.unseen += u32::from(changed);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    #[test]
    fn lines_start_again_soon_after_the_window_stopped_drawing() {
        let meters = Arc::new(Meters::default());
        let lines = spawn(meters.clone(), Notifier::with_window());
        let loudness = {
            let mut loud = false;
            move || {
                loud = !loud;
                peak(f32::from(u8::from(loud)))
            }
        };
        lines
            .send((vec!["a.exe".into()], Box::new(loudness)))
            .unwrap();
        // Whether the lines change within this time.
        let moving = |ms| {
            let before = meters.lines("a.exe");
            (0..ms / 10).any(|_| {
                thread::sleep(Duration::from_millis(10));
                meters.lines("a.exe") != before
            })
        };
        assert!(moving(300));
        thread::sleep(TICK * (PATIENCE + 5));
        assert!(!moving(300), "nobody is looking");
        meters.rest();
        assert!(!moving(300));
        meters.drawn(); // and nothing else tells the thread
        assert!(moving(500));
    }

    fn peak(level: f32) -> Vec<(String, f32)> {
        vec![("a.exe".into(), 0.0), ("a.exe".into(), level)]
    }

    #[test]
    fn lines_follow_the_sound_then_rest() {
        let (meters, mut meter) = (Meters::default(), Meter::default());
        assert!(meter.update(&meters, peak(1.0)));
        assert_eq!(meters.lines("a.exe"), Some([0, FULL, 0, 0]));
        for _ in 0..5 {
            meter.update(&meters, peak(1.0));
        }
        let heights = theme::ICON_BARS.map(|bar| FULL as f32 * bar / theme::ICON_BARS[1]);
        let steady = meters.lines("a.exe").unwrap().map(f32::from);
        let close = |(a, b): (f32, f32)| (a - b).abs() <= 1.0;
        assert!(steady.into_iter().zip(heights).all(close), "{steady:?}");
        let falling = (0..30).filter(|_| meter.update(&meters, peak(0.0))).count();
        assert!((3..30).contains(&falling));
        assert_eq!(meters.lines("a.exe"), Some([0; 4]));
        assert!(!meter.update(&meters, peak(0.0)), "silence draws nothing");
        meter.update(&meters, Vec::new());
        assert_eq!(meters.lines("a.exe"), None);
    }

    #[test]
    fn stops_when_nobody_is_looking() {
        let (meters, mut meter) = (Meters::default(), Meter::default());
        let mut shown = 0;
        while meter.watched(&meters) {
            meter.update(&meters, peak((shown % 2) as f32));
            shown += 1;
            assert!(shown < 50);
        }
        meters.drawn();
        assert!(meter.watched(&meters), "starts again once drawn");
        // Silence is not mistaken for a hidden window.
        meter.update(&meters, Vec::new());
        meters.drawn();
        for _ in 0..50 {
            assert!(meter.watched(&meters));
            meter.update(&meters, Vec::new());
        }
    }
}
