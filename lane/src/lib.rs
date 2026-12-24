//! One line of messages between a phone and a computer, made for a Wi-Fi link that loses packets.
//!
//! Every message goes over TCP. Small ones also go as a datagram, and again and again until the other
//! side says it has them, the first time after 15 ms: a lost packet costs that instead of TCP's 200 ms
//! and more. Messages carry a number: the first copy to arrive counts, each happens once and in order.
//! What the computer never got is sent again on the next connection, and its number keeps it from
//! happening twice.
//!
//! On TCP: `lane SESSION.CONNECTION` from the phone, then lines as `#NUMBER message`. A datagram is
//! `SESSION.CONNECTION HEARD` (the highest number got from the other side), then the lines the other side
//! may not have; with no lines it is only an answer, or a question when it ends with `?`.

#![forbid(unsafe_code)]

mod client;
/// Only for the tests of the phone's side: the computers run `blood/`.
#[cfg(test)]
mod server;

pub use client::{BACK, Event, FRONT, Plan, run};
#[cfg(test)]
use server::{Conn, Hub};

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// What fits in one datagram through Tailscale, and how many go out at once.
const ROOM: usize = 1150;
const MOST: usize = 4;
/// How many lines are kept until the other side has them.
const KEPT: usize = 256;

/// What one side has said, until the other has it.
#[derive(Default)]
struct Said {
    last: u64,
    lines: VecDeque<(u64, Instant, String)>,
}

impl Said {
    /// Numbers a line. One that doesn't fit in a datagram is only counted.
    fn add(&mut self, line: &str) -> u64 {
        self.last += 1;
        self.lines.push_back((self.last, Instant::now(), line.to_owned()));
        if self.lines.len() > KEPT { self.lines.pop_front(); }
        self.last
    }

    fn heard(&mut self, upto: u64) { while self.lines.front().is_some_and(|l| l.0 <= upto) { self.lines.pop_front(); } }

    /// The lines the other side may not have, oldest first: they count in order. One that doesn't fit
    /// comes over TCP, and the ones after it wait for it.
    fn datagrams(&self, head: &str, heard: u64) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (n, _, line) in self.lines.iter().take_while(|l| l.2.len() + 80 <= ROOM) {
            if out.last().is_none_or(|d| d.len() + line.len() + 24 > ROOM) {
                if out.len() == MOST { break; }
                out.push(format!("{head} {heard}\n"));
            }
            if let Some(d) = out.last_mut() { d.push_str(&format!("#{n} {line}\n")); }
        }
        out
    }
}

/// When to send again what the other side hasn't said it has.
struct Again { first: Duration, wait: Duration, at: Option<Instant> }

impl Again {
    fn new(first: Duration) -> Self { Self { first, wait: first, at: None } }
    /// Something new went out.
    fn sent(&mut self) { (self.wait, self.at) = (self.first, Some(Instant::now() + self.first)); }
    /// Whether it is time. The waits grow, so a dead link isn't flooded.
    fn due(&mut self, waiting: bool) -> bool {
        if !waiting { self.at = None; }
        let now = Instant::now();
        if self.at.is_none_or(|at| now < at) { return false; }
        self.wait = (self.wait * 2).min(Duration::from_millis(250));
        self.at = Some(now + self.wait);
        true
    }
}

/// `#12 next` as (12, "next").
fn numbered(line: &str) -> Option<(u64, &str)> {
    let (n, rest) = line.strip_prefix('#')?.split_once(' ')?;
    Some((n.parse().ok()?, rest))
}

/// A datagram's head, what its sender has heard, whether it wants an answer, and its lines.
fn opened(datagram: &[u8]) -> Option<(&str, u64, bool, impl Iterator<Item = (u64, &str)>)> {
    let (head, lines) = std::str::from_utf8(datagram).ok()?.split_once('\n')?;
    let mut words = head.split(' ');
    let (head, heard) = (words.next()?, words.next()?.parse().ok()?);
    Some((head, heard, words.next() == Some("?"), lines.lines().filter_map(numbered)))
}

#[cfg(test)]
mod tests;
