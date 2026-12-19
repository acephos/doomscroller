//! Phone remote relay over Tailscale TCP (`:7666`) and local Unix socket (`doom.sock`).
//! Supports `DOOM2` (delta JSON + bitflags + post LRU + raw binary JPEG), legacy `DOOM`, and HTTP.

use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 7666;
const POST_LRU: usize = 24;

fn socket() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if std::env::var_os("DOOM_DATA").is_none() => PathBuf::from(dir).join("doom.sock"),
        _ => crate::data_dir().join("doom.sock"),
    }
}

pub fn send(command: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(socket())?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "{command}")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim().to_owned())
}

pub fn listen(handle: impl Fn(String) -> String + Send + 'static) -> std::io::Result<()> {
    let path = socket();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(path)?;
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&stream).take(16 << 10).read_line(&mut line).is_ok() {
                let _ = writeln!(stream, "{}", handle(line.trim().to_owned()));
            }
        }
    });
    Ok(())
}

pub fn address() -> Option<String> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    let ip = String::from_utf8(out.stdout).ok()?.lines().next()?.trim().to_owned();
    (!ip.is_empty()).then_some(ip)
}

pub fn serve() -> Result<(), String> {
    crate::accounts::sweep();
    let port = std::env::var("DOOM_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    let listener = loop {
        match address().map(|ip| TcpListener::bind((ip.as_str(), port))) {
            Some(Ok(l)) => break l,
            Some(Err(e)) if e.kind() == std::io::ErrorKind::AddrInUse => return Err(e.to_string()),
            _ => std::thread::sleep(Duration::from_secs(5)),
        }
    };
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || drop(answer(stream)));
    }
    Ok(())
}

fn answer(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_nodelay(true)?;
    let mut head = Vec::new();
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    while let Some(line) = lines.next() {
        let line = line?;
        if head.is_empty() && matches!(line.as_str(), "DOOM" | "DOOM2") {
            return talk(stream, lines, line == "DOOM2");
        }
        if line.len() > 4096 || head.len() > 100 { return Ok(()); }
        if line.is_empty() { break; }
        head.push(line);
    }
    let req = head.first().cloned().unwrap_or_default();
    let ours = head.iter().any(|h| h.to_ascii_lowercase().starts_with("x-doom:"));
    let (status, kind, body) = match req.split(' ').take(2).collect::<Vec<_>>()[..] {
        ["GET", "/"] => ("200 OK", "text/html; charset=utf-8", include_str!("remote.html").to_owned()),
        ["GET", "/doom.apk"] => {
            let app = std::fs::read(crate::data_dir().join("doom.apk"))?;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.android.package-archive\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"doom.apk\"\r\nConnection: close\r\n\r\n", app.len())?;
            return stream.write_all(&app);
        }
        ["POST", path] if ours && path.starts_with("/do/") => ("200 OK", "application/json", run(&path[4..])),
        _ => ("404 Not Found", "text/plain", "Not found".to_owned()),
    };
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// Per-connection delta encoder for `DOOM2`: transmits only changed fields, bitflags, and post LRU hits.
#[derive(Default)]
struct Delta {
    init: bool,
    flags: u16,
    vol: i16,
    speed: u32,
    viewing: usize,
    depth: u8,
    time: u32,
    length: u32,
    note: String,
    accounts: Value,
    post_id: Option<String>,
    post_flags: u8,
    post_counts: (u64, u64),
    seen: VecDeque<String>,
}

impl Delta {
    fn encode(&mut self, raw: &str) -> Option<String> {
        let v: Value = serde_json::from_str(raw).ok()?;
        let b = |k| v[k].as_bool().unwrap_or(false);
        let flags = (u16::from(b("open")))
            | (u16::from(v["source"].as_str() == Some("ig")) << 1)
            | (u16::from(b("auto")) << 2)
            | (u16::from(b("muted")) << 3)
            | (u16::from(b("refreshing")) << 4)
            | (u16::from(b("paused")) << 5)
            | (u16::from(b("signed_out")) << 6)
            | (u16::from(b("video")) << 7)
            | (u16::from(b("top")) << 8)
            | (u16::from(b("thread")) << 9)
            | (u16::from(b("can_dive")) << 10);
        let vol = v["volume"].as_u64().map_or(-1, |n| n as i16);
        let speed = v["speed"].as_u64().unwrap_or(0) as u32;
        let viewing = v["viewing"].as_u64().unwrap_or(0) as usize;
        let depth = v["depth"].as_u64().unwrap_or(0) as u8;
        let time = v["time"].as_f64().unwrap_or(0.0) as u32;
        let length = v["length"].as_f64().unwrap_or(0.0) as u32;
        let note = v["note"].as_str().unwrap_or_default();
        let accounts = Value::Array(
            v["accounts"].as_array().into_iter().flatten().map(|a| {
                json!([usize::from(a["source"].as_str() == Some("ig")), a["dir"], a["name"], usize::from(a["on"].as_bool().unwrap_or(false))])
            }).collect(),
        );
        let mut out = Map::new();
        let first = !self.init;
        if first || flags != self.flags { self.flags = flags; out.insert("f".into(), flags.into()); }
        if first || vol != self.vol { self.vol = vol; out.insert("v".into(), vol.into()); }
        if first || speed != self.speed { self.speed = speed; out.insert("s".into(), speed.into()); }
        if first || viewing != self.viewing { self.viewing = viewing; out.insert("w".into(), viewing.into()); }
        if first || depth != self.depth { self.depth = depth; out.insert("z".into(), depth.into()); }
        if first || time != self.time { self.time = time; out.insert("t".into(), time.into()); }
        if first || length != self.length { self.length = length; out.insert("d".into(), length.into()); }
        if first || note != self.note { self.note = note.to_owned(); out.insert("n".into(), note.into()); }
        if first || accounts != self.accounts { self.accounts = accounts.clone(); out.insert("a".into(), accounts); }
        match v.get("post").filter(|p| !p.is_null()) {
            None => if self.post_id.is_some() {
                self.post_id = None;
                out.insert("p".into(), Value::Null);
            },
            Some(p) => {
                let id = p["id"].as_str().unwrap_or_default();
                let pb = |k| p[k].as_bool().unwrap_or(false);
                let pf = u8::from(pb("liked")) | (u8::from(pb("reposted")) << 1) | (u8::from(pb("following")) << 2)
                    | (u8::from(pb("interested")) << 3) | (u8::from(pb("disliked")) << 4) | (u8::from(pb("shared")) << 5);
                let counts = (p["likes"].as_u64().unwrap_or(0), p["replies"].as_u64().unwrap_or(0));
                if self.post_id.as_deref() == Some(id) {
                    if pf != self.post_flags || counts != self.post_counts {
                        let mut pm = Map::new();
                        if pf != self.post_flags { self.post_flags = pf; pm.insert("f".into(), pf.into()); }
                        if counts.0 != self.post_counts.0 { pm.insert("l".into(), counts.0.into()); }
                        if counts.1 != self.post_counts.1 { pm.insert("r".into(), counts.1.into()); }
                        self.post_counts = counts;
                        out.insert("p".into(), Value::Object(pm));
                    }
                } else {
                    let cached = self.seen.iter().any(|s| s == id);
                    self.post_id = Some(id.to_owned());
                    self.post_flags = pf;
                    self.post_counts = counts;
                    let mut pm = Map::new();
                    pm.insert("i".into(), id.into());
                    if pf != 0 || cached { pm.insert("f".into(), pf.into()); }
                    if !cached {
                        if let Some(a) = p["author"].as_str().filter(|s| !s.is_empty()) { pm.insert("a".into(), a.into()); }
                        if let Some(h) = p["handle"].as_str().filter(|s| !s.is_empty()) { pm.insert("h".into(), h.into()); }
                        if let Some(x) = p["text"].as_str().filter(|s| !s.is_empty()) { pm.insert("x".into(), x.into()); }
                        if counts.0 != 0 { pm.insert("l".into(), counts.0.into()); }
                        if counts.1 != 0 { pm.insert("r".into(), counts.1.into()); }
                        if let Some(m) = p["media"].as_u64().filter(|&m| m != 0) { pm.insert("m".into(), m.into()); }
                        self.seen.push_back(id.to_owned());
                        if self.seen.len() > POST_LRU { self.seen.pop_front(); }
                    } else {
                        if let Some(pos) = self.seen.iter().position(|s| s == id) {
                            let hit = self.seen.remove(pos).unwrap();
                            self.seen.push_back(hit);
                        }
                    }
                    out.insert("p".into(), Value::Object(pm));
                }
            }
        }
        self.init = true;
        (!out.is_empty()).then(|| Value::Object(out).to_string())
    }
}

struct Conn {
    stream: TcpStream,
    v2: bool,
    last: String,
    delta: Delta,
}

impl Conn {
    fn send_status(&mut self, status: String, always: bool) -> std::io::Result<()> {
        if self.v2 {
            if let Some(line) = self.delta.encode(&status) {
                self.stream.write_all(line.as_bytes())?;
                self.stream.write_all(b"\n")?;
            }
            return Ok(());
        }
        if always || self.last != status {
            self.last = status;
            self.stream.write_all(self.last.as_bytes())?;
            self.stream.write_all(b"\n")?;
        }
        Ok(())
    }
}

fn talk(stream: TcpStream, lines: impl Iterator<Item = std::io::Result<String>>, v2: bool) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let shared = Arc::new((Mutex::new(Conn { stream, v2, last: String::new(), delta: Delta::default() }), AtomicBool::new(true)));
    let _ = send("sound");
    let watching = shared.clone();
    std::thread::spawn(move || {
        let (mut meta_seen, mut img_seen, mut v1_seen, mut turn) = (0u64, 0u64, 0u64, 0u32);
        while watching.1.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(25));
            turn += 1;
            let err = if v2 {
                let (meta, img) = crate::signin::news_v2(&mut meta_seen, &mut img_seen);
                if meta.is_some() || img.is_some() {
                    let mut c = watching.0.lock().unwrap();
                    let mut ok = Ok(());
                    if let Some(m) = meta { ok = c.stream.write_all(m.as_bytes()).and_then(|()| c.stream.write_all(b"\n")); }
                    if ok.is_ok() && let Some(bytes) = img {
                        ok = write!(c.stream, "J{}\n", bytes.len()).and_then(|()| c.stream.write_all(&bytes));
                    }
                    ok.is_err()
                } else { false }
            } else if let Some(page) = crate::signin::news_v1(&mut v1_seen) {
                let mut c = watching.0.lock().unwrap();
                c.stream.write_all(page.as_bytes()).and_then(|()| c.stream.write_all(b"\n")).is_err()
            } else { false };
            if err || (turn % 4 == 0 && watching.0.lock().unwrap().send_status(run("status"), false).is_err()) {
                break;
            }
        }
    });
    for line in lines {
        let Ok(line) = line else { break };
        if line == "p" { continue; }
        if crate::signin::command(&line) { continue; }
        let now = run(&line);
        if ["by-", "fling", "hold", "scrub:", "seek:", "pull:"].iter().any(|m| line.starts_with(m)) {
            continue;
        }
        if shared.0.lock().unwrap().send_status(now, !v2).is_err() { break; }
    }
    shared.1.store(false, Ordering::Relaxed);
    let _ = shared.0.lock().unwrap().stream.shutdown(std::net::Shutdown::Both);
    Ok(())
}

fn run(command: &str) -> String {
    if let Ok(status) = send(command) { return status; }
    if command == "open" || command.starts_with("signout:") || command == "names" {
        let _ = Command::new("systemctl").args(["--user", "start", "doom"]).status();
        for _ in 0..400 {
            if let Ok(status) = send(command) { return status; }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    if let Some((source, dir)) = command.strip_prefix("use:").and_then(|r| r.split_once(':'))
        && let Some(source) = crate::feed::Source::from_slug(source)
    {
        crate::accounts::change(|list| crate::accounts::choose(list, source, dir));
    }
    crate::app::asleep(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delta_shrinks_ticks_flags_and_cached_posts() {
        let base = |id: &str, t: u32, liked: bool| json!({
            "open": true, "source": "x", "auto": true, "muted": false, "volume": 50,
            "refreshing": false, "paused": false, "speed": 3, "signed_out": false,
            "video": true, "top": false, "time": t, "length": 30, "thread": false, "viewing": 0, "note": "",
            "accounts": [{"source":"x","dir":"browser","name":"@alice","on":true}],
            "post": {"id": id, "author": "Bob", "handle": "bob", "text": "a".repeat(500), "likes": 10, "replies": 2, "media": 1, "liked": liked, "reposted": false, "following": false, "interested": false, "disliked": false, "shared": false}
        }).to_string();
        let mut d = Delta::default();
        let first = d.encode(&base("p1", 1, false)).unwrap();
        assert!(first.len() < base("p1", 1, false).len());
        assert_eq!(d.encode(&base("p1", 1, false)), None);
        let tick = d.encode(&base("p1", 2, false)).unwrap();
        assert_eq!(tick, r#"{"t":2}"#);
        let like = d.encode(&base("p1", 2, true)).unwrap();
        assert_eq!(like, r#"{"p":{"f":1}}"#);
        let _p2 = d.encode(&base("p2", 0, false)).unwrap();
        let back = d.encode(&base("p1", 0, true)).unwrap();
        assert_eq!(back, r#"{"p":{"f":1,"i":"p1"}}"#);
    }
}
