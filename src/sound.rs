//! The volume of the system's default speaker, over an open connection to the sound server:
//! starting `wpctl` each time takes 23 ms, asking over the connection 0.2. `wpctl` is what is left when that fails.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
            let mut server = None;
            while rung.recv().is_ok() {
                rung.try_iter().for_each(drop);
                let target = next.lock().unwrap().take();
                if !real {
                    let _ = now.compare_exchange(UNKNOWN, 50, Ordering::Relaxed, Ordering::Relaxed);
                } else if let Some(to) = target {
                    set(&mut server, to);
                } else {
                    let heard = get(&mut server);
                    if next.lock().unwrap().is_none() { now.store(heard, Ordering::Relaxed); }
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

/// Asks the server, anew if the connection it had is gone.
fn ask<T>(server: &mut Option<Server>, f: impl Fn(&mut Server) -> std::io::Result<T>) -> Option<T> {
    for _ in 0..2 {
        if server.is_none() { *server = Some(Server::open().ok()?); }
        match f(server.as_mut()?) { Ok(got) => return Some(got), Err(_) => *server = None }
    }
    None
}

fn set(server: &mut Option<Server>, to: u8) {
    if ask(server, |s| s.set(to)).is_some() { return; }
    if to > 0 { wpctl(&["set-mute", SINK, "0"]); }
    wpctl(&["set-volume", SINK, &format!("{:.2}", f32::from(to) / 100.0)]);
}

fn get(server: &mut Option<Server>) -> u8 {
    match ask(server, Server::sink) {
        Some((_, _, true)) => 0,
        Some((_, level, false)) => level,
        None => read(&wpctl(&["get-volume", SINK])),
    }
}

/// The few words of PulseAudio's protocol this needs, which PipeWire speaks too.
struct Server { stream: UnixStream, asked: u32 }

const FULL: f32 = 65536.0;
const DEFAULT: &[u8] = b"t@DEFAULT_SINK@\0";
/// The tag of a number.
const N: u8 = b'L';

fn number(n: u32) -> [u8; 5] { let [a, b, c, d] = n.to_be_bytes(); [N, a, b, c, d] }

impl Server {
    fn open() -> std::io::Result<Self> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or(std::io::ErrorKind::NotFound)?;
        let stream = UnixStream::connect(PathBuf::from(dir).join("pulse/native"))?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        let mut server = Self { stream, asked: 0 };
        // Version 32, and an empty cookie: this user's own socket needs none.
        server.ask(8, &[&number(32)[..], &[b'x'], &256u32.to_be_bytes(), &[0; 256]].concat())?;
        let name = [&b"Ptapplication.name\0"[..], &number(5), b"x", &5u32.to_be_bytes(), b"Doom\0N"].concat();
        server.ask(9, &name)?;
        Ok(server)
    }

    fn ask(&mut self, what: u32, words: &[u8]) -> std::io::Result<Vec<u8>> {
        self.asked += 1;
        let size = (words.len() + 10) as u32;
        let mut out: Vec<u8> = [size, u32::MAX, 0, 0, 0].iter().flat_map(|n| n.to_be_bytes()).collect();
        for part in [&number(what)[..], &number(self.asked), words] { out.extend_from_slice(part); }
        self.stream.write_all(&out)?;
        loop {
            let mut head = [0; 20];
            self.stream.read_exact(&mut head)?;
            let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if size > 1 << 20 { return Err(std::io::ErrorKind::InvalidData.into()); }
            let mut body = vec![0; size];
            self.stream.read_exact(&mut body)?;
            if body.get(5..10) != Some(&number(self.asked)[..]) { continue; }
            return if body[..5] == number(2) { Ok(body.split_off(10)) } else { Err(std::io::ErrorKind::Other.into()) };
        }
    }

    /// The default speaker: how many channels it has, its volume, and whether it is muted.
    fn sink(&mut self) -> std::io::Result<(u8, u8, bool)> {
        let words = [&number(u32::MAX)[..], DEFAULT].concat();
        parse(&self.ask(21, &words)?).ok_or_else(|| std::io::ErrorKind::InvalidData.into())
    }

    fn set(&mut self, to: u8) -> std::io::Result<()> {
        let (channels, _, muted) = self.sink()?;
        let sink = [&number(u32::MAX)[..], DEFAULT].concat();
        if muted && to > 0 { self.ask(39, &[&sink[..], b"0"].concat())?; }
        let level = ((f32::from(to) / 100.0 * FULL).round() as u32).to_be_bytes();
        self.ask(36, &[&sink[..], &[b'v', channels], &level.repeat(channels.into())].concat()).map(drop)
    }
}

fn parse(sink: &[u8]) -> Option<(u8, u8, bool)> {
    let mut rest = sink.get(5..)?;
    for _ in 0..2 {
        rest = if rest.first()? == &b'N' { &rest[1..] } else { &rest[rest.iter().position(|b| *b == 0)? + 1..] };
    }
    let rest = rest.get(7..)?;
    let rest = rest.get(2 + usize::from(*rest.get(1)?) + 5..)?;
    let channels = *rest.get(1).filter(|_| rest[0] == b'v')?;
    let level = u32::from_be_bytes(rest.get(2..6)?.try_into().ok()?);
    let muted = *rest.get(2 + usize::from(channels) * 4)? == b'1';
    Some((channels, (level as f32 / FULL * 100.0).round().clamp(0.0, 100.0) as u8, muted))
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

    #[test]
    fn reads_what_the_sound_server_says() {
        let level = (0.45 * FULL) as u32;
        let sink = |name: &[u8], muted: &[u8]| [&number(3)[..], name, b"tSpeakers\0", b"a", &[3, 2, 0, 0, 187, 128], b"m", &[2, 1, 2], &number(7), b"v", &[2], &level.to_be_bytes().repeat(2), muted].concat();
        assert_eq!(parse(&sink(b"talsa\0", b"0")), Some((2, 45, false)));
        assert_eq!(parse(&sink(b"N", b"1")), Some((2, 45, true)));
        assert_eq!(parse(b"L"), None);
    }

    /// Run by hand (`--ignored`): sets the volume to what it is.
    #[test]
    #[ignore]
    fn the_real_server_takes_it() {
        let mut s = Server::open().unwrap();
        let (channels, now, muted) = s.sink().unwrap();
        let began = std::time::Instant::now();
        for _ in 0..50 { s.set(now).unwrap(); }
        println!("{channels} channels at {now}, muted {muted}: {:?} each", began.elapsed() / 50);
        assert_eq!(s.sink().unwrap().1, now);
    }
}
