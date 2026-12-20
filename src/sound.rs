//! System default PipeWire sink volume via `wpctl` on a dedicated worker thread.

use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const UNKNOWN: u8 = u8::MAX;

pub struct Sound {
    level: Arc<AtomicU8>,
    wanted: Arc<Mutex<Option<u8>>>,
    ring: Sender<()>,
}

impl Sound {
    pub fn start(news: impl Fn() + Send + 'static) -> Self {
        let (level, wanted) = (Arc::new(AtomicU8::new(UNKNOWN)), Arc::new(Mutex::new(None)));
        let (ring, rung) = channel();
        let (now, next, real) = (level.clone(), wanted.clone(), std::env::var_os("DOOM_OFFLINE").is_none());
        std::thread::spawn(move || {
            let mut muted = false;
            while rung.recv().is_ok() {
                rung.try_iter().for_each(drop);
                let target = next.lock().unwrap().take();
                if !real {
                    let _ = now.compare_exchange(UNKNOWN, 50, Ordering::Relaxed, Ordering::Relaxed);
                } else if let Some(to) = target {
                    if muted && to > 0 { wpctl(&["set-mute", SINK, "0"]); muted = false; }
                    wpctl(&["set-volume", SINK, &format!("{:.2}", f32::from(to) / 100.0)]);
                } else {
                    let heard = wpctl(&["get-volume", SINK]);
                    muted = heard.contains("MUTED");
                    if next.lock().unwrap().is_none() { now.store(read(&heard), Ordering::Relaxed); }
                }
                news();
            }
        });
        Self { level, wanted, ring }
    }

    pub fn level(&self) -> Option<u8> { Some(self.level.load(Ordering::Relaxed)).filter(|&l| l != UNKNOWN) }
    pub fn ask(&self) { let _ = self.ring.send(()); }
    pub fn set(&self, to: u8) {
        let to = to.min(100);
        *self.wanted.lock().unwrap() = Some(to);
        self.level.store(to, Ordering::Relaxed);
        let _ = self.ring.send(());
    }
}

fn wpctl(args: &[&str]) -> String {
    Command::new("wpctl").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn read(heard: &str) -> u8 {
    let mut w = heard.split_whitespace().skip(1);
    match w.next().and_then(|s| s.parse::<f32>().ok()) {
        Some(_) if w.next().is_some() => 0,
        Some(v) => (v * 100.0).round().clamp(0.0, 100.0) as u8,
        None => UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_what_wpctl_says() {
        assert_eq!((read("Volume: 0.45\n"), read("Volume: 1.20\n"), read("Volume: 0.45 [MUTED]\n"), read("")), (45, 100, 0, UNKNOWN));
    }
}
