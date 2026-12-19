//! The volume of the speaker the computer plays through, whichever that is. A thread runs `wpctl`,
//! so a slow one can't hold up a frame.

use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

const SPEAKER: &str = "@DEFAULT_AUDIO_SINK@";
/// No speaker, or not asked yet.
const UNKNOWN: u8 = u8::MAX;

pub struct Sound {
    level: Arc<AtomicU8>,
    /// Where it should go, until the thread has seen to it.
    wanted: Arc<Mutex<Option<u8>>>,
    ring: Sender<()>,
}

impl Sound {
    /// `news` runs when the volume turns out to be different from what was shown.
    pub fn start(news: impl Fn() + Send + 'static) -> Self {
        let level = Arc::new(AtomicU8::new(UNKNOWN));
        let wanted = Arc::new(Mutex::new(None));
        let (ring, rung) = channel::<()>();
        let (now, next) = (level.clone(), wanted.clone());
        // Tests move only the number.
        let real = std::env::var_os("DOOM_OFFLINE").is_none();
        std::thread::spawn(move || {
            let mut silenced = false;
            while rung.recv().is_ok() {
                // A finger is faster than `wpctl`: only where it got to counts.
                rung.try_iter().for_each(drop);
                let target = next.lock().unwrap().take();
                if !real {
                    let _ = now.compare_exchange(UNKNOWN, 50, Ordering::Relaxed, Ordering::Relaxed);
                } else if let Some(to) = target {
                    if silenced && to > 0 {
                        wpctl(&["set-mute", SPEAKER, "0"]);
                        silenced = false;
                    }
                    wpctl(&["set-volume", SPEAKER, &format!("{:.2}", f32::from(to) / 100.0)]);
                } else {
                    let heard = wpctl(&["get-volume", SPEAKER]);
                    silenced = heard.contains("MUTED");
                    let next = next.lock().unwrap();
                    if next.is_none() {
                        now.store(read(&heard), Ordering::Relaxed);
                    }
                }
                news();
            }
        });
        Self { level, wanted, ring }
    }

    /// From 0 to 100, if known.
    pub fn level(&self) -> Option<u8> {
        Some(self.level.load(Ordering::Relaxed)).filter(|&l| l != UNKNOWN)
    }

    /// Looks again: the speaker may have changed, or its own buttons were used.
    pub fn ask(&self) {
        let _ = self.ring.send(());
    }

    pub fn set(&self, to: u8) {
        let to = to.min(100);
        {
            let mut wanted = self.wanted.lock().unwrap();
            *wanted = Some(to);
            self.level.store(to, Ordering::Relaxed);
        }
        let _ = self.ring.send(());
    }
}

fn wpctl(args: &[&str]) -> String {
    let out = Command::new("wpctl").args(args).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Reads `Volume: 0.50`, with ` [MUTED]` after it if the speaker itself is off.
fn read(heard: &str) -> u8 {
    let mut words = heard.split_whitespace().skip(1);
    match words.next().and_then(|w| w.parse::<f32>().ok()) {
        Some(_) if words.next().is_some() => 0,
        Some(level) => (level * 100.0).round().clamp(0.0, 100.0) as u8,
        None => UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_wpctl_says() {
        assert_eq!(read("Volume: 0.45\n"), 45);
        assert_eq!(read("Volume: 1.20\n"), 100);
        assert_eq!(read("Volume: 0.45 [MUTED]\n"), 0);
        assert_eq!(read(""), UNKNOWN);
    }
}
