//! Persistent `DOOM2` TCP client: applies delta status frames, maintains post LRU cache, and reads raw binary JPEGs.

use crate::{Account, Page, Post, Status};
use rune::Waker;
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub const PORT: u16 = 7666;
const POST_LRU: usize = 24;

pub enum News {
    Status(Status),
    Page(Option<Page>),
    Jpeg(Vec<u8>),
    Offline,
}

pub fn run(address: String, commands: Receiver<String>, news: Sender<News>, wake: Waker) {
    let (mut first, mut wait) = (String::from("status"), Duration::ZERO);
    loop {
        match commands.recv_timeout(wait) {
            Ok(cmd) => first = cmd,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if let Ok(stream) = connect(&address) {
            wait = Duration::ZERO;
            talk(stream, &first, &commands, &news, &wake);
        }
        first = String::from("status");
        wait = (wait * 2).clamp(Duration::from_millis(300), Duration::from_secs(20));
        if news.send(News::Offline).is_err() { return; }
        wake();
    }
}

/// The Tailscale app shows this device's own address first, so that is the one people copy.
pub fn is_this_device(address: &str) -> bool {
    let host = address.split(':').next().unwrap_or_default();
    host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| !ip.is_unspecified() && !ip.is_loopback() && std::net::UdpSocket::bind((ip, 0)).is_ok())
}

fn connect(address: &str) -> std::io::Result<TcpStream> {
    let full = if address.contains(':') { address.to_owned() } else { format!("{address}:{PORT}") };
    let to = full.to_socket_addrs()?.next().ok_or(std::io::ErrorKind::NotFound)?;
    let stream = TcpStream::connect_timeout(&to, Duration::from_secs(4))?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    Ok(stream)
}

fn apply_post_flags(p: &mut Post, f: u8) {
    p.liked = f & 1 != 0; p.reposted = f & 2 != 0; p.following = f & 4 != 0;
    p.interested = f & 8 != 0; p.disliked = f & 16 != 0; p.shared = f & 32 != 0;
}

/// Applies one compact `DOOM2` JSON delta onto the live `Status` + post LRU cache.
pub fn apply_delta(st: &mut Status, cache: &mut VecDeque<Post>, v: &Value) -> Option<News> {
    if let Some(g) = v.get("g") {
        let page = (!g.is_null()).then(|| Page {
            source: g["s"].as_str().unwrap_or_default().into(),
            field: g["k"].as_str().unwrap_or_default().into(),
            failed: g["e"].as_str().unwrap_or_default().into(),
        });
        return Some(News::Page(page));
    }
    if let Some(f) = v["f"].as_u64() {
        st.open = f & 1 != 0;
        st.source = if f & 2 != 0 { "ig" } else { "x" }.into();
        st.auto = f & 4 != 0;
        st.muted = f & 8 != 0;
        st.refreshing = f & 16 != 0;
        st.paused = f & 32 != 0;
        st.signed_out = f & 64 != 0;
        st.video = f & 128 != 0;
        st.top = f & 256 != 0;
        st.thread = f & 512 != 0;
        st.can_dive = f & 1024 != 0;
    }
    if let Some(z) = v["z"].as_u64() { st.depth = z as u8; }
    if let Some(vol) = v["v"].as_i64() { st.volume = (vol >= 0).then_some(vol as u8); }
    if let Some(s) = v["s"].as_u64() { st.speed = s as u32; }
    if let Some(w) = v["w"].as_u64() { st.viewing = w as usize; }
    if let Some(t) = v["t"].as_u64() { st.time = t as f32; }
    if let Some(d) = v["d"].as_u64() { st.length = d as f32; }
    if let Some(n) = v["n"].as_str() { st.note = n.into(); }
    if let Some(arr) = v["a"].as_array() {
        st.accounts = arr.iter().filter_map(|a| {
            let r = a.as_array()?;
            Some(Account {
                source: if r.first()?.as_u64()? != 0 { "ig" } else { "x" }.into(),
                dir: r.get(1)?.as_str()?.into(),
                name: r.get(2)?.as_str()?.into(),
                on: r.get(3)?.as_u64()? != 0,
            })
        }).collect();
    }
    if let Some(p) = v.get("p") {
        if p.is_null() {
            st.post = None;
        } else if let Some(id) = p["i"].as_str() {
            let mut post = if let Some(pos) = cache.iter().position(|c| c.id == id) {
                let hit = cache.remove(pos).unwrap();
                cache.push_back(hit.clone());
                hit
            } else {
                let np = Post {
                    id: id.into(),
                    author: p["a"].as_str().unwrap_or_default().into(),
                    handle: p["h"].as_str().unwrap_or_default().into(),
                    text: p["x"].as_str().unwrap_or_default().into(),
                    likes: p["l"].as_u64().unwrap_or(0),
                    replies: p["r"].as_u64().unwrap_or(0),
                    media: p["m"].as_u64().unwrap_or(0) as usize,
                    ..Post::default()
                };
                cache.push_back(np.clone());
                if cache.len() > POST_LRU { cache.pop_front(); }
                np
            };
            if let Some(pf) = p["f"].as_u64() { apply_post_flags(&mut post, pf as u8); }
            if let Some(last) = cache.back_mut() && last.id == post.id { *last = post.clone(); }
            st.post = Some(post);
        } else if let Some(cur) = &mut st.post {
            if let Some(pf) = p["f"].as_u64() { apply_post_flags(cur, pf as u8); }
            if let Some(l) = p["l"].as_u64() { cur.likes = l; }
            if let Some(r) = p["r"].as_u64() { cur.replies = r; }
            if let Some(c) = cache.iter_mut().find(|c| c.id == cur.id) { *c = cur.clone(); }
        }
    }
    Some(News::Status(st.clone()))
}

fn talk(mut stream: TcpStream, first: &str, commands: &Receiver<String>, news: &Sender<News>, wake: &Waker) {
    let Ok(reading) = stream.try_clone() else { return };
    let (news_r, wake_r) = (news.clone(), wake.clone());
    let reader = std::thread::spawn(move || {
        let mut r = BufReader::new(reading);
        let (mut st, mut cache, mut line) = (Status::default(), VecDeque::new(), String::new());
        loop {
            line.clear();
            let Ok(n) = r.read_line(&mut line) else { break };
            if n == 0 { break; }
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if let Some(len_s) = trimmed.strip_prefix('J') && let Ok(len) = len_s.parse::<usize>() && len <= (8 << 20) {
                let mut jpg = vec![0u8; len];
                if r.read_exact(&mut jpg).is_err() { break; }
                let _ = news_r.send(News::Jpeg(jpg));
                wake_r();
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) && let Some(item) = apply_delta(&mut st, &mut cache, &v) {
                let _ = news_r.send(item);
                wake_r();
            }
        }
    });
    let (mut out, mut sent) = (format!("DOOM2\n{first}\n"), Instant::now());
    loop {
        if !out.is_empty() {
            if stream.write_all(out.as_bytes()).is_err() { break; }
            sent = Instant::now();
            out.clear();
        }
        let before = Instant::now();
        match commands.recv_timeout(Duration::from_secs(1)) {
            Ok(cmd) => {
                let (mut drag, mut vol, mut scrub, mut pull) = (0i32, None, None, None);
                for c in std::iter::once(cmd).chain(commands.try_iter()) {
                    if let Some(by) = c.strip_prefix("by-").and_then(|n| n.parse::<i32>().ok()) { drag += by; }
                    else if c.starts_with("vol:") { vol = Some(c); }
                    else if c.starts_with("scrub:") { scrub = Some(c); }
                    else if c.starts_with("pull:") { pull = Some(c); }
                    else {
                        if drag != 0 { out.push_str(&format!("by-{drag}\n")); drag = 0; }
                        if c.starts_with("seek:") { scrub = None; }
                        out.push_str(&c); out.push('\n');
                    }
                }
                for c in [vol, scrub, pull].into_iter().flatten() { out.push_str(&c); out.push('\n'); }
                if drag != 0 { out.push_str(&format!("by-{drag}\n")); }
            }
            Err(RecvTimeoutError::Timeout) if before.elapsed() > Duration::from_secs(5) => break,
            Err(RecvTimeoutError::Timeout) => {
                if reader.is_finished() { break; }
                if sent.elapsed() > Duration::from_secs(20) { out.push_str("p\n"); }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
