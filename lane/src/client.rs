//! The phone's side: stays connected, sends what the owner does, and hands over what the computer says.

use crate::{Again, Said, numbered, opened};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Sent as commands when the app comes to the front and when it leaves.
pub const FRONT: &str = "\u{1}front";
pub const BACK: &str = "\u{1}back";

/// A message without an answer for this long, and nothing else heard since: the link is dead.
const DEAD: Duration = Duration::from_millis(1200);
/// When a message goes out again: what the owner does goes twice at least, for that is the way that loses packets.
const AGAIN: Duration = Duration::from_millis(15);
/// How often the link is tried while the app is in front, and how long it may stay silent then.
const ASK: Duration = Duration::from_secs(2);
const SILENT: Duration = Duration::from_secs(5);
/// A second, third and fourth try to connect start before the first has failed: a lost packet costs it a second.
const TRIES: [Duration; 4] = [Duration::ZERO, Duration::from_millis(180), Duration::from_millis(450), Duration::from_millis(1000)];
/// A shorter drop than this isn't worth telling.
const BLIP: Duration = Duration::from_millis(1200);
/// How often something goes over TCP, or the computer takes the connection for dead.
const KEEP: Duration = Duration::from_secs(20);

pub enum Event {
    /// Connected anew: what the computer says next doesn't build on what it said before.
    Up,
    Line(String),
    Blob(String, Vec<u8>),
    Down,
}

pub struct Plan {
    /// A host, with or without a port.
    pub address: String,
    pub port: u16,
    /// What a connection starts with, whole lines.
    pub hello: String,
    /// Whether a line is the computer's answer to `lane`.
    pub agreed: fn(&str) -> bool,
    /// How many bytes follow a line, if any do.
    pub blob: fn(&str) -> Option<usize>,
    /// Whether a message this old still counts on a new connection.
    pub keep: fn(&str, Duration) -> bool,
    /// Joins what piled up while sending.
    pub merge: fn(Vec<String>) -> Vec<String>,
}

enum In { Do(String), Agreed(u32), Gone(u32), End }

type News = dyn Fn(Event) -> bool + Send + Sync;

/// What came in on the present connection. Locked while news is handed over, so it stays in order.
struct Heard { conn: u32, last: u64, at: Instant }

struct Client {
    plan: Plan,
    session: String,
    conn: u32,
    /// The computer takes numbered lines. Known after the first connection, so later ones start with them.
    numbered: bool,
    said: Arc<Mutex<Said>>,
    heard: Arc<Mutex<Heard>>,
    udp: Option<Arc<UdpSocket>>,
    news: Arc<News>,
    front: bool,
    waiting: Vec<(Instant, String)>,
}

/// Runs until `commands` is closed or `news` says nobody listens.
pub fn run(plan: Plan, commands: Receiver<String>, news: impl Fn(Event) -> bool + Send + Sync + 'static) {
    let (tell, inbox) = channel();
    let doing = tell.clone();
    std::thread::spawn(move || {
        for c in commands { if doing.send(In::Do(c)).is_err() { return; } }
        let _ = doing.send(In::End);
    });
    let mut c = Client {
        plan, session: name(), conn: 0, numbered: false, said: Arc::default(),
        heard: Arc::new(Mutex::new(Heard { conn: 0, last: 0, at: Instant::now() })), udp: None, news: Arc::new(news), front: true, waiting: Vec::new(),
    };
    let (mut wait, mut lost, mut told) = (Duration::ZERO, Instant::now(), false);
    loop {
        // Whatever the owner does is worth trying at once.
        let until = Instant::now() + wait;
        while Instant::now() < until {
            match inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(In::Do(l)) => { c.note(l); break; }
                Ok(In::End) => return,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        match c.reach(lost, &mut told) {
            Some((tcp, to)) => {
                (told, lost) = (false, Instant::now());
                if !c.talk(tcp, to, &inbox, &tell) { return; }
                // A computer that hangs up at once is not asked again without a pause.
                wait = if lost.elapsed() > BLIP { Duration::ZERO } else { (wait * 2).clamp(Duration::from_millis(20), Duration::from_secs(2)) };
                lost = Instant::now();
            }
            None => wait = (wait * 2).clamp(Duration::from_millis(250), Duration::from_secs(if c.front { 2 } else { 20 })),
        }
    }
}

/// A name no other phone has.
fn name() -> String {
    use std::hash::{BuildHasher, Hasher};
    format!("{:016x}", std::hash::RandomState::new().build_hasher().finish())
}

impl Client {
    fn note(&mut self, line: String) {
        match line.as_str() { FRONT => self.front = true, BACK => self.front = false, _ => self.waiting.push((Instant::now(), line)) }
    }

    /// Connects, telling that the link is down once that takes noticeably long.
    fn reach(&self, lost: Instant, told: &mut bool) -> Option<(TcpStream, SocketAddr)> {
        let full = if self.plan.address.contains(':') { self.plan.address.clone() } else { format!("{}:{}", self.plan.address, self.plan.port) };
        let (done, first) = channel();
        std::thread::spawn(move || {
            let Some(to) = full.to_socket_addrs().ok().and_then(|mut a| a.next()) else { return };
            let began = Instant::now();
            for at in TRIES {
                std::thread::sleep(at.saturating_sub(began.elapsed()));
                let done = done.clone();
                if done.send(None).is_err() { return; }
                std::thread::spawn(move || { let _ = done.send(TcpStream::connect_timeout(&to, Duration::from_secs(3)).ok().map(|s| (s, to))); });
            }
        });
        // `None` comes with each start and each failure: the last failure closes the channel.
        loop {
            let left = if *told { Duration::from_secs(30) } else { BLIP.saturating_sub(lost.elapsed()) };
            match first.recv_timeout(left) {
                Ok(Some(found)) => return Some(found),
                Ok(None) => {}
                Err(RecvTimeoutError::Timeout) => { *told = true; (self.news)(Event::Down); }
                Err(RecvTimeoutError::Disconnected) => { if !*told && lost.elapsed() >= BLIP { *told = true; (self.news)(Event::Down); } return None; }
            }
        }
    }

    fn head(&self) -> String { format!("{}.{}", self.session, self.conn) }

    /// Datagrams come on one socket, whatever the connection.
    fn listen(&mut self, to: SocketAddr) {
        if self.udp.is_none() {
            let any: SocketAddr = if to.is_ipv4() { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
            let Ok(udp) = UdpSocket::bind(any) else { return };
            let udp = Arc::new(udp);
            let (reading, heard, said, news, session) = (Arc::downgrade(&udp), self.heard.clone(), self.said.clone(), self.news.clone(), self.session.clone());
            let _ = udp.set_read_timeout(Some(Duration::from_secs(2)));
            std::thread::spawn(move || {
                let mut buf = [0u8; 2048];
                while let Some(udp) = reading.upgrade() {
                    let Ok(n) = udp.recv(&mut buf) else { continue };
                    let Some((head, got, _, lines)) = opened(&buf[..n]) else { continue };
                    let mut h = heard.lock().unwrap();
                    if head.split_once('.') != Some((session.as_str(), h.conn.to_string().as_str())) { continue; }
                    h.at = Instant::now();
                    said.lock().unwrap().heard(got);
                    let mut any = false;
                    for (n, line) in lines { any = true; if n == h.last + 1 { h.last = n; news(Event::Line(line.to_owned())); } }
                    if any { let _ = udp.send(format!("{head} {}\n", h.last).as_bytes()); }
                }
            });
            self.udp = Some(udp);
        }
        if let Some(udp) = &self.udp { let _ = udp.connect(to); }
    }

    fn datagram(&self) {
        let heard = self.heard.lock().unwrap().last;
        let words = self.said.lock().unwrap().datagrams(&self.head(), heard);
        if let Some(udp) = &self.udp { for words in words { let _ = udp.send(words.as_bytes()); } }
    }

    /// Asks for a sign of life, which also shows the computer where datagrams go.
    fn ask(&self) {
        let words = format!("{} {} ?\n", self.head(), self.heard.lock().unwrap().last);
        if let Some(udp) = self.udp.as_ref().filter(|_| self.numbered) { let _ = udp.send(words.as_bytes()); }
    }

    /// Sends one message by both ways.
    fn say(&self, tcp: &mut TcpStream, line: &str) -> std::io::Result<()> {
        if !self.numbered { return tcp.write_all(format!("{line}\n").as_bytes()); }
        let n = self.said.lock().unwrap().add(line);
        self.datagram();
        tcp.write_all(format!("#{n} {line}\n").as_bytes())
    }

    /// One connection, from start to end; false when the app is done with it.
    fn talk(&mut self, mut tcp: TcpStream, to: SocketAddr, inbox: &Receiver<In>, tell: &Sender<In>) -> bool {
        self.conn += 1;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(4)));
        let Ok(reading) = tcp.try_clone() else { return true };
        {
            let mut h = self.heard.lock().unwrap();
            *h = Heard { conn: self.conn, last: 0, at: Instant::now() };
            if !(self.news)(Event::Up) { return false; }
        }
        self.listen(to);
        let (heard, news, conn, gone, agreed, blob) = (self.heard.clone(), self.news.clone(), self.conn, tell.clone(), self.plan.agreed, self.plan.blob);
        std::thread::spawn(move || { read(reading, &heard, &*news, conn, &gone, agreed, blob); let _ = gone.send(In::Gone(conn)); });

        let mut first = format!("{}lane {}\n", self.plan.hello, self.head());
        // What the computer may not have got comes again under its old number; what is too old to matter, as an empty line.
        for (n, at, line) in &mut self.said.lock().unwrap().lines {
            if !(self.plan.keep)(line, at.elapsed()) { line.clear(); }
            first.push_str(&format!("#{n} {line}\n"));
        }
        let mut ok = tcp.write_all(first.as_bytes()).is_ok();
        for (at, line) in std::mem::take(&mut self.waiting) {
            if (self.plan.keep)(&line, at.elapsed()) { ok = ok && self.say(&mut tcp, &line).is_ok(); }
        }
        let (mut again, mut asked, mut kept) = (Again::new(AGAIN), Instant::now(), Instant::now());
        again.sent();
        while ok {
            let now = Instant::now();
            let silent = now.saturating_duration_since(self.heard.lock().unwrap().at);
            let waits = self.said.lock().unwrap().lines.front().map(|l| l.1);
            if self.numbered && (waits.is_some_and(|at| at.elapsed() > DEAD && silent > DEAD) || (self.front && silent > SILENT)) { break; }
            let mut next = kept + KEEP;
            // An answer that stays away is asked for again and again, before the connection is given up.
            let every = if silent > ASK { ASK / 5 } else { ASK };
            if self.front && self.numbered { next = next.min(asked + every); }
            if let Some(at) = again.at { next = next.min(at); }
            if self.numbered && let Some(at) = waits { next = next.min((at + DEAD).max(now + Duration::from_millis(50))); }
            match inbox.recv_timeout(next.saturating_duration_since(now)) {
                Ok(In::Do(l)) => {
                    let mut lines = Vec::new();
                    for more in std::iter::once(In::Do(l)).chain(inbox.try_iter()) {
                        match more {
                            In::Do(l) if l == FRONT => {
                                self.front = true;
                                asked = Instant::now();
                                self.ask();
                                // Back after a while: a connection that says nothing is given up for a new one soon.
                                if silent > ASK { self.heard.lock().unwrap().at = asked.checked_sub(SILENT - Duration::from_millis(400)).unwrap_or(asked); }
                            }
                            In::Do(l) if l == BACK => self.front = false,
                            In::Do(l) => lines.push(l),
                            In::Agreed(c) if c == self.conn => self.numbered = true,
                            In::Gone(c) if c == self.conn => ok = false,
                            In::End => { let _ = tcp.shutdown(Shutdown::Both); return false; }
                            _ => {}
                        }
                    }
                    if !lines.is_empty() {
                        for line in (self.plan.merge)(lines) {
                            if ok { ok = self.say(&mut tcp, &line).is_ok(); } else { self.waiting.push((Instant::now(), line)); }
                        }
                        again.sent();
                    }
                }
                Ok(In::Agreed(c)) if c == self.conn => { 
                    self.numbered = true;
                    self.ask();
                    // Once more soon: until it arrives, the computer doesn't know where datagrams go.
                    asked = Instant::now().checked_sub(ASK - Duration::from_millis(100)).unwrap_or_else(Instant::now);
                    again.sent();
                }
                Ok(In::Gone(c)) if c == self.conn => break,
                Ok(In::End) => { let _ = tcp.shutdown(Shutdown::Both); return false; }
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    let waiting = self.numbered && !self.said.lock().unwrap().lines.is_empty();
                    if again.due(waiting) { self.datagram(); }
                    if now >= asked + every && self.front && self.numbered { asked = now; self.ask(); }
                    if now >= kept + KEEP { kept = now; ok = tcp.write_all(b"p\n").is_ok(); }
                }
            }
        }
        let _ = tcp.shutdown(Shutdown::Both);
        true
    }
}

fn read(tcp: TcpStream, heard: &Mutex<Heard>, news: &News, conn: u32, tell: &Sender<In>, agreed: fn(&str) -> bool, blob: fn(&str) -> Option<usize>) {
    let (mut r, mut line) = (BufReader::new(tcp), String::new());
    loop {
        line.clear();
        if r.read_line(&mut line).map_or(true, |n| n == 0) { return; }
        let words = line.trim_end_matches(['\r', '\n']);
        let (n, words) = numbered(words).map_or((None, words), |(n, w)| (Some(n), w));
        let bytes = match blob(words) {
            Some(size) if size <= 8 << 20 => { let mut b = vec![0; size]; if r.read_exact(&mut b).is_err() { return; } Some(b) }
            _ => None,
        };
        let mut h = heard.lock().unwrap();
        if h.conn != conn { return; }
        h.at = Instant::now();
        if let Some(n) = n { if n != h.last + 1 { continue; } h.last = n; }
        if n.is_none() && agreed(words) { let _ = tell.send(In::Agreed(conn)); continue; }
        if words.is_empty() { continue; }
        let event = match bytes { Some(b) => Event::Blob(words.to_owned(), b), None => Event::Line(words.to_owned()) };
        if !news(event) { return; }
    }
}
