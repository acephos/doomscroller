//! The computer's side: a `Hub` for each port, a `Conn` for each phone that connects.

use crate::{Again, Said, numbered, opened};
use std::collections::HashMap;
use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// When an answer goes out again. At home the phone has said by then that it has it.
const AGAIN: Duration = Duration::from_millis(40);
/// A line this old is left to TCP.
const OLD: Duration = Duration::from_secs(3);
/// How long a phone that went away can come back and carry on.
const REMEMBERED: Duration = Duration::from_secs(120);

struct Session {
    /// The last message that happened. Locked while one happens, so they stay in order.
    done: Arc<Mutex<u64>>,
    conn: Arc<Conn>,
    seen: Instant,
}

#[derive(Default)]
pub struct Hub {
    udp: OnceLock<UdpSocket>,
    sessions: Mutex<HashMap<String, Session>>,
}

enum Say {
    Line(String),
    Blob(String, Vec<u8>),
    /// The answer to `lane`: everything after it is numbered.
    Agree(String),
    Ack,
    End,
}

/// One phone's connection.
pub struct Conn {
    out: Mutex<Sender<Say>>,
    stream: TcpStream,
    act: Box<dyn Fn(&str) + Send + Sync>,
    over: AtomicBool,
    lane: OnceLock<Lane>,
}

struct Lane {
    head: String,
    hub: Arc<Hub>,
    done: Arc<Mutex<u64>>,
    /// Whether a numbered line came over TCP yet.
    begun: AtomicBool,
    peer: Mutex<Option<SocketAddr>>,
    said: Mutex<Said>,
}

impl Hub {
    /// Takes datagrams on `address`, the one phones connect to.
    pub fn bind(self: &Arc<Self>, address: impl ToSocketAddrs) -> std::io::Result<()> {
        let udp = UdpSocket::bind(address)?;
        let reading = udp.try_clone()?;
        if self.udp.set(udp).is_err() { return Ok(()); }
        let hub = Arc::clone(self);
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            loop {
                let Ok((n, from)) = reading.recv_from(&mut buf) else { std::thread::sleep(Duration::from_millis(20)); continue };
                let Some((head, heard, asks, lines)) = opened(&buf[..n]) else { continue };
                let Some(conn) = hub.find(head) else { continue };
                let Some(lane) = conn.lane.get() else { continue };
                *lane.peer.lock().unwrap() = Some(from);
                lane.said.lock().unwrap().heard(heard);
                let mut any = asks;
                for (n, line) in lines { any = true; conn.happen(n, line); }
                if any { conn.put(Say::Ack); }
            }
        });
        Ok(())
    }

    /// As if the program had been started anew: everything it knows of its phones is here.
    #[cfg(test)]
    pub(crate) fn forget(&self) { self.sessions.lock().unwrap().clear(); }

    fn find(&self, head: &str) -> Option<Arc<Conn>> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.get_mut(head.split_once('.')?.0)?;
        session.seen = Instant::now();
        (session.conn.lane.get()?.head == head).then(|| session.conn.clone())
    }
}

impl Conn {
    /// `act` does what one line asks. It runs on the threads that listen, so it must not wait.
    pub fn new(stream: TcpStream, act: impl Fn(&str) + Send + Sync + 'static) -> std::io::Result<Arc<Self>> {
        let writing = stream.try_clone()?;
        let (out, lines) = channel();
        let conn = Arc::new(Self { out: Mutex::new(out), stream, act: Box::new(act), over: AtomicBool::new(false), lane: OnceLock::new() });
        let writer = Arc::downgrade(&conn);
        std::thread::spawn(move || {
            write(writing, &lines, &|| writer.upgrade());
            if let Some(c) = writer.upgrade() { c.end(); }
        });
        Ok(conn)
    }

    /// One line that came over TCP. `agree` makes the answer that says datagrams may come.
    pub fn take(self: &Arc<Self>, hub: &Arc<Hub>, line: &str, agree: impl Fn() -> String) {
        if let Some(head) = line.strip_prefix("lane ") {
            if hub.udp.get().is_some() { self.join(hub, head.trim(), agree()); }
        } else if let Some((n, line)) = numbered(line).filter(|_| self.lane.get().is_some()) { self.begin(n); self.happen(n, line); }
        else { (self.act)(line); }
    }

    fn join(self: &Arc<Self>, hub: &Arc<Hub>, head: &str, agree: String) {
        let Some((name, _)) = head.split_once('.').filter(|_| head.len() <= 48 && self.lane.get().is_none()) else { return };
        let mut sessions = hub.sessions.lock().unwrap();
        sessions.retain(|_, s| s.seen.elapsed() < REMEMBERED || !s.conn.over());
        let done = sessions.get(name).map_or_else(Arc::default, |s| s.done.clone());
        if let Some(old) = sessions.get(name) {
            // Nothing more may happen by way of the connection this one takes over from.
            let _in_order = done.lock().unwrap();
            old.conn.end();
        }
        let _ = self.lane.set(Lane { head: head.to_owned(), hub: hub.clone(), done: done.clone(), begun: AtomicBool::new(false), peer: Mutex::default(), said: Mutex::default() });
        self.put(Say::Agree(agree));
        sessions.insert(name.to_owned(), Session { done, conn: self.clone(), seen: Instant::now() });
    }

    /// A connection's first line over TCP is the oldest the phone still has. When that is not the next
    /// one here, this computer was started anew or forgot the phone, and counts from there.
    fn begin(&self, n: u64) {
        let Some(lane) = self.lane.get().filter(|l| !l.begun.swap(true, Ordering::Relaxed)) else { return };
        let mut done = lane.done.lock().unwrap();
        if !self.over() && n > *done + 1 { *done = n - 1; }
    }

    fn happen(&self, n: u64, line: &str) {
        let Some(lane) = self.lane.get() else { return };
        let mut done = lane.done.lock().unwrap();
        if self.over() || n != *done + 1 { return; }
        *done = n;
        // An empty line stands for one that came too late to matter.
        if !line.is_empty() { (self.act)(line); }
    }

    fn put(&self, say: Say) -> bool { !self.over() && self.out.lock().unwrap().send(say).is_ok() }

    /// Queues a line for the phone; false once the connection is over.
    pub fn say(&self, line: impl Into<String>) -> bool { self.put(Say::Line(line.into())) }

    /// Queues a line with bytes after it.
    pub fn blob(&self, line: impl Into<String>, bytes: Vec<u8>) -> bool { self.put(Say::Blob(line.into(), bytes)) }

    pub fn over(&self) -> bool { self.over.load(Ordering::Relaxed) }

    pub fn end(&self) {
        if self.over.swap(true, Ordering::Relaxed) { return; }
        let _ = self.out.lock().unwrap().send(Say::End);
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

fn write(mut tcp: TcpStream, lines: &Receiver<Say>, conn: &dyn Fn() -> Option<Arc<Conn>>) {
    let (mut numbered, mut again) = (false, Again::new(AGAIN));
    loop {
        let wait = again.at.map_or(Duration::from_secs(3600), |at| at.saturating_duration_since(Instant::now()));
        let say = match lines.recv_timeout(wait) { Ok(s) => Some(s), Err(RecvTimeoutError::Timeout) => None, Err(RecvTimeoutError::Disconnected) => return };
        let Some(conn) = conn() else { return };
        let lane = conn.lane.get();
        let datagram = |ack_only: bool| {
            let Some(lane) = lane else { return };
            let (Some(peer), Some(udp)) = (*lane.peer.lock().unwrap(), lane.hub.udp.get()) else { return };
            let heard = *lane.done.lock().unwrap();
            let words = if ack_only { vec![format!("{} {heard}\n", lane.head)] } else { lane.said.lock().unwrap().datagrams(&lane.head, heard) };
            for words in words { let _ = udp.send_to(words.as_bytes(), peer); }
        };
        let sent = match say {
            None => {
                let waiting = lane.is_some_and(|l| l.said.lock().unwrap().lines.back().is_some_and(|l| l.1.elapsed() < OLD));
                if again.due(waiting) { datagram(false); }
                Ok(())
            }
            Some(Say::End) => return,
            Some(Say::Ack) => { datagram(true); Ok(()) }
            Some(Say::Agree(line)) => { numbered = true; tcp.write_all(format!("{line}\n").as_bytes()) }
            Some(Say::Line(line)) => match lane.filter(|_| numbered) {
                Some(lane) => {
                    let n = lane.said.lock().unwrap().add(&line);
                    datagram(false);
                    again.sent();
                    tcp.write_all(format!("#{n} {line}\n").as_bytes())
                }
                None => tcp.write_all(format!("{line}\n").as_bytes()),
            },
            Some(Say::Blob(line, bytes)) => {
                let head = match lane.filter(|_| numbered) {
                    // Too large for a datagram, and only counted: the ones after it wait for TCP to bring it.
                    Some(lane) => { let mut said = lane.said.lock().unwrap(); said.lines.clear(); said.last += 1; format!("#{} {line}\n", said.last) }
                    None => format!("{line}\n"),
                };
                tcp.write_all(head.as_bytes()).and_then(|()| tcp.write_all(&bytes))
            }
        };
        if sent.is_err() { return; }
    }
}
