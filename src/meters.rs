//! How loud each app is right now, for the three moving lines beside it.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Time between readings.
pub const TICK: Duration = Duration::from_millis(66);
/// Line heights go from 0 to this. Coarse, so tiny changes draw nothing.
pub const FULL: u8 = 16;
/// Readings to show without the window drawing any before giving up on it. It
/// is then minimised, or on the settings page.
const PATIENCE: u32 = 5;

#[derive(Default)]
pub struct Meters {
    lines: Mutex<BTreeMap<String, [u8; 3]>>,
    drawn: AtomicBool,
}

impl Meters {
    /// Heights of an app's three lines, if it has been measured.
    pub fn lines(&self, exe: &str) -> Option<[u8; 3]> {
        self.lines.lock().unwrap().get(exe).copied()
    }

    /// The window calls this each time it draws the lines.
    pub fn drawn(&self) {
        self.drawn.store(true, Ordering::Relaxed);
    }
}

/// The worker's side: turns loudness readings into lines.
#[derive(Default)]
pub struct Meter {
    levels: BTreeMap<String, [f32; 3]>,
    unseen: u32,
}

impl Meter {
    /// Whether anybody can see the lines.
    pub fn watched(&mut self, meters: &Meters) -> bool {
        if meters.drawn.swap(false, Ordering::Relaxed) {
            self.unseen = 0;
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
            let [left, middle, right] = self.levels.entry(exe).or_default();
            // Jumps up at once and falls gently. The outer lines trail behind.
            (*left, *right) = (*right * 0.8, *middle * 0.9);
            *middle = now.max(*middle * 0.7);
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

    fn peak(level: f32) -> Vec<(String, f32)> {
        vec![("a.exe".into(), 0.0), ("a.exe".into(), level)]
    }

    #[test]
    fn lines_follow_the_sound_then_rest() {
        let (meters, mut meter) = (Meters::default(), Meter::default());
        assert!(meter.update(&meters, peak(1.0)));
        assert_eq!(meters.lines("a.exe"), Some([0, FULL, 0]));
        let falling = (0..30).filter(|_| meter.update(&meters, peak(0.0))).count();
        assert!((3..30).contains(&falling));
        assert_eq!(meters.lines("a.exe"), Some([0; 3]));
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
