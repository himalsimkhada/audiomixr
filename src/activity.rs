//! An optional log of how busy AudioMixr is, for finding out what uses the CPU.
//! It holds only counts and times: no names of apps, devices or files.

use crate::desktop;
use std::{
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{self, Write as _},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub enum Work {
    /// Reading all devices and apps, and changing what does not match.
    Check,
    /// Sending an app to another output.
    Move,
    /// Word from Windows that a device or app appeared or changed.
    Announcement,
    /// Setting volumes without a full check.
    Volume,
    /// Reading the loudness for the lines.
    Lines,
    /// A reading in which every playing app was silent.
    Silent,
    /// The time since the last reading, if that was too long.
    Late,
    /// A reading made while the window had not drawn the last few.
    Undrawn,
    /// Word from Windows that the mouse moved over the window.
    Mouse,
    Redraw,
}

const NAMES: [&str; 10] = [
    "checks",
    "moves",
    "announcements",
    "volume changes",
    "line readings",
    "silent readings",
    "late readings",
    "undrawn readings",
    "mouse moves",
    "redraws",
];

#[derive(Clone, Copy, Default)]
struct Tally {
    count: u32,
    total: Duration,
    longest: Duration,
}

type Tallies = [Tally; NAMES.len()];

const NOTHING: Tally = Tally {
    count: 0,
    total: Duration::ZERO,
    longest: Duration::ZERO,
};
static ON: AtomicBool = AtomicBool::new(false);
static DONE: Mutex<Tallies> = Mutex::new([NOTHING; NAMES.len()]);

fn add(tallies: &mut Tallies, work: Work, took: Duration) {
    let tally = &mut tallies[work as usize];
    tally.count += 1;
    tally.total += took;
    tally.longest = tally.longest.max(took);
}

/// Does the work, and times it if the log is on.
pub fn timed<R>(work: Work, run: impl FnOnce() -> R) -> R {
    if !ON.load(Ordering::Relaxed) {
        return run();
    }
    let start = Instant::now();
    let result = run();
    add(&mut DONE.lock().unwrap(), work, start.elapsed());
    result
}

pub fn count(work: Work) {
    took(work, Duration::ZERO);
}

pub fn took(work: Work, time: Duration) {
    if ON.load(Ordering::Relaxed) {
        add(&mut DONE.lock().unwrap(), work, time);
    }
}

/// Task Manager shows the CPU use of about one second, so look as often.
const LOOK: Duration = Duration::from_secs(1);
/// A second with at least this share of the whole CPU gets its own line, and so
/// does one in which the lines paused.
const BUSY: f32 = 1.0;
const LOOKS_PER_SUMMARY: u32 = 60;
/// The file starts over at this size.
const MAX_SIZE: u64 = 1024 * 1024;

/// Writes the log for as long as this exists.
pub struct Log {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Log {
    pub fn start(path: &Path, start_over: bool) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if start_over && path.exists() {
            File::create(path)?;
        }
        let mut file = OpenOptions::new().append(true).create(true).open(path)?;
        writeln!(
            file,
            "{} AudioMixr {} started this log. CPU is the share of the whole PC. \
             Milliseconds are totals for the line.",
            desktop::clock(),
            env!("CARGO_PKG_VERSION"),
        )?;
        *DONE.lock().unwrap() = Tallies::default();
        ON.store(true, Ordering::Relaxed);
        let (stop, stopped) = channel::<()>();
        let thread = thread::spawn(move || {
            let mut summary = Summary::default();
            let mut before = (Instant::now(), desktop::cpu_time());
            loop {
                let ended = stopped.recv_timeout(LOOK) != Err(RecvTimeoutError::Timeout);
                let now = (Instant::now(), desktop::cpu_time());
                let second = Period {
                    length: now.0 - before.0,
                    cpu: now.1.saturating_sub(before.1),
                    done: std::mem::take(&mut *DONE.lock().unwrap()),
                };
                before = now;
                for line in summary.add(second, ended) {
                    if file.metadata().is_ok_and(|m| m.len() > MAX_SIZE) {
                        let _ = file.set_len(0);
                    }
                    // A full disk is no reason to stop the sound controls.
                    let _ = writeln!(file, "{} {line}", desktop::clock());
                }
                if ended {
                    return;
                }
            }
        });
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        ON.store(false, Ordering::Relaxed);
        self.stop = None; // wakes the thread, which writes its last line
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Default)]
struct Period {
    length: Duration,
    /// Processor time used, counting every core.
    cpu: Duration,
    done: Tallies,
}

impl Period {
    /// The share of all cores together, as in Task Manager.
    fn percent(&self) -> f32 {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        100.0 * self.cpu.as_secs_f32() / self.length.as_secs_f32().max(0.001) / cores as f32
    }

    /// Whether the lines stood still although there was something to show.
    fn paused(&self) -> bool {
        [Work::Late, Work::Undrawn]
            .iter()
            .any(|&work| self.done[work as usize].count > 0)
    }

    fn describe(&self) -> String {
        let mut text = format!("CPU {:.1}%", self.percent());
        for (name, tally) in NAMES.iter().zip(&self.done) {
            if tally.count > 0 {
                let ms = |time: Duration| time.as_secs_f32() * 1000.0;
                let _ = write!(text, " | {} {name}", tally.count);
                if tally.total >= Duration::from_micros(50) {
                    let (total, longest) = (ms(tally.total), ms(tally.longest));
                    let _ = write!(text, " {total:.1} ms, longest {longest:.1}");
                }
            }
        }
        text
    }
}

#[derive(Default)]
struct Summary {
    all: Period,
    looks: u32,
    highest: f32,
}

impl Summary {
    /// Returns the lines to write.
    fn add(&mut self, second: Period, ended: bool) -> Vec<String> {
        let mut lines = Vec::new();
        // The last look may be too short to say anything about.
        let whole = second.length >= LOOK / 2;
        if whole {
            self.highest = self.highest.max(second.percent());
            if second.percent() >= BUSY {
                lines.push(format!("busy second: {}", second.describe()));
            } else if second.paused() {
                lines.push(format!("lines paused: {}", second.describe()));
            }
        }
        self.all.length += second.length;
        self.all.cpu += second.cpu;
        for (all, new) in self.all.done.iter_mut().zip(second.done) {
            all.count += new.count;
            all.total += new.total;
            all.longest = all.longest.max(new.longest);
        }
        self.looks += 1;
        if ended || self.looks == LOOKS_PER_SUMMARY {
            let Self { all, highest, .. } = std::mem::take(self);
            lines.push(format!(
                "last {:.0} s, highest {highest:.1}%: {}",
                all.length.as_secs_f32(),
                all.describe()
            ));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second in which this share of the whole CPU was used.
    fn second(percent: f32) -> Period {
        let cores = thread::available_parallelism().unwrap().get() as f32;
        let mut done = Tallies::default();
        add(&mut done, Work::Check, Duration::from_millis(30));
        add(&mut done, Work::Check, Duration::from_millis(10));
        add(&mut done, Work::Announcement, Duration::ZERO);
        Period {
            length: LOOK,
            cpu: LOOK.mul_f32(percent / 100.0 * cores),
            done,
        }
    }

    #[test]
    fn only_busy_seconds_and_summaries_are_written() {
        let mut summary = Summary::default();
        assert!(summary.add(second(0.2), false).is_empty());
        assert_eq!(
            summary.add(second(4.0), false),
            ["busy second: CPU 4.0% | 2 checks 40.0 ms, longest 30.0 | 1 announcements"]
        );
        let mut paused = Period {
            length: LOOK,
            ..Default::default()
        };
        add(&mut paused.done, Work::Late, Duration::from_millis(400));
        assert_eq!(
            summary.add(paused, false),
            ["lines paused: CPU 0.0% | 1 late readings 400.0 ms, longest 400.0"]
        );
        let mut lines = Vec::new();
        for _ in 3..LOOKS_PER_SUMMARY {
            lines.extend(summary.add(second(0.0), false));
        }
        assert_eq!(
            lines,
            [
                "last 60 s, highest 4.0%: CPU 0.1% | 118 checks 2360.0 ms, longest 30.0 \
              | 59 announcements | 1 late readings 400.0 ms, longest 400.0"
            ]
        );
        // The next minute starts from nothing.
        let last = summary.add(second(0.0), true);
        assert!(last[0].starts_with("last 1 s, highest 0.0%"), "{last:?}");
    }
}
