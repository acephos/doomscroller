//! One connection to `doom remote`, kept open so a tap costs half a round trip. Commands go out a
//! line at a time; a line of JSON comes back whenever something changes.

use crate::{Page, Status};
use rune::Waker;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub const PORT: u16 = 7666;

#[derive(serde::Deserialize)]
struct Shown {
    page: Option<Page>,
}

pub enum News {
    Status(Status),
    /// The sign-in page, or nothing once that is over.
    Page(Option<Page>),
    Offline,
}

pub fn run(address: String, commands: Receiver<String>, news: Sender<News>, wake: Waker) {
    let mut first = String::from("status");
    let mut wait = Duration::ZERO;
    loop {
        // A tap while offline tries again at once instead of waiting.
        match commands.recv_timeout(wait) {
            Ok(command) => first = command,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if let Ok(stream) = connect(&address) {
            wait = Duration::ZERO;
            talk(stream, &first, &commands, &news, &wake);
        }
        first = String::from("status");
        wait = (wait * 2).clamp(Duration::from_millis(300), Duration::from_secs(20));
        if news.send(News::Offline).is_err() {
            return;
        }
        wake();
    }
}

/// `address` is a name or number, with a port if it isn't the usual one.
fn connect(address: &str) -> std::io::Result<TcpStream> {
    let full = if address.contains(':') { address.to_owned() } else { format!("{address}:{PORT}") };
    let to = full.to_socket_addrs()?.next().ok_or(std::io::ErrorKind::NotFound)?;
    let stream = TcpStream::connect_timeout(&to, Duration::from_secs(4))?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    Ok(stream)
}

/// Returns when the connection is gone.
fn talk(
    mut stream: TcpStream,
    first: &str,
    commands: &Receiver<String>,
    news: &Sender<News>,
    wake: &Waker,
) {
    let Ok(reading) = stream.try_clone() else {
        return;
    };
    let (news, wake) = (news.clone(), wake.clone());
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(reading).lines() {
            let Ok(line) = line else { break };
            let item = if line.starts_with("{\"page\":") {
                serde_json::from_str(&line).map(|s: Shown| News::Page(s.page))
            } else {
                serde_json::from_str(&line).map(News::Status)
            };
            if let Ok(item) = item {
                let _ = news.send(item);
                wake();
            }
        }
    });
    let mut out = format!("DOOM\n{first}\n");
    let mut sent = Instant::now();
    loop {
        if !out.is_empty() {
            if stream.write_all(out.as_bytes()).is_err() {
                break;
            }
            sent = Instant::now();
            out.clear();
        }
        let before = Instant::now();
        match commands.recv_timeout(Duration::from_secs(1)) {
            Ok(command) => {
                let mut drag = 0;
                let mut volume = None;
                let mut scrub = None;
                let mut pull = None;
                // A finger moves faster than the network: send where it got to, not every step.
                for command in std::iter::once(command).chain(commands.try_iter()) {
                    match command.strip_prefix("by-").and_then(|n| n.parse::<i32>().ok()) {
                        Some(by) => drag += by,
                        None if command.starts_with("vol:") => volume = Some(command),
                        None if command.starts_with("scrub:") => scrub = Some(command),
                        None if command.starts_with("pull:") => pull = Some(command),
                        None => {
                            // What the finger did before this, stays before it.
                            if drag != 0 {
                                out.push_str(&format!("by-{drag}\n"));
                                drag = 0;
                            }
                            if command.starts_with("seek:") {
                                scrub = None;
                            }
                            out.push_str(&command);
                            out.push('\n');
                        }
                    }
                }
                for command in [volume, scrub, pull].into_iter().flatten() {
                    out.push_str(&command);
                    out.push('\n');
                }
                if drag != 0 {
                    out.push_str(&format!("by-{drag}\n"));
                }
            }
            // Android stops the app in the background; don't trust a connection from before that.
            Err(RecvTimeoutError::Timeout) if before.elapsed() > Duration::from_secs(5) => break,
            Err(RecvTimeoutError::Timeout) => {
                if reader.is_finished() {
                    break;
                }
                if sent.elapsed() > Duration::from_secs(20) {
                    out.push_str("status\n");
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
