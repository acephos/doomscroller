//! The window's own socket (`doom.sock`): commands come in, its state goes out. The phones reach it through the program
//! in `remote/`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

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

/// The window's state as JSON, for whoever follows it.
#[derive(Default)]
pub struct Board { now: Mutex<(u64, String)>, changed: Condvar }

impl Board {
    pub fn put(&self, status: String) { self.edit(|s| *s = status); }

    /// Says at once whether the window is open, before the window itself gets to it.
    fn edit(&self, f: impl FnOnce(&mut String)) {
        let mut now = self.now.lock().unwrap();
        now.0 += 1;
        f(&mut now.1);
        self.changed.notify_all();
    }
    pub fn open(&self, open: bool) { self.edit(|s| *s = s.replace(&format!("\"open\":{}", !open), &format!("\"open\":{open}"))); }

    /// The state once it is another than number `seen`, or as it is after `wait`.
    fn after(&self, seen: u64, wait: Duration) -> (u64, String) {
        self.changed.wait_timeout_while(self.now.lock().unwrap(), wait, |n| n.0 == seen).unwrap().0.clone()
    }
}

/// Commands that say nothing back, or whose answer is known at once.
fn quiet(command: &str) -> bool {
    matches!(command, "status" | "open" | "quit" | "exit" | "sound" | "hold")
        || ["by-", "fling", "scrub:", "seek:", "pull:", "lean:", "vol:"].iter().any(|m| command.starts_with(m))
}

/// Takes commands on the socket: one, answered with the state, or after `follow` as many as come,
/// while every new state goes back.
pub fn listen(board: Arc<Board>, act: impl Fn(&str) + Send + Sync + 'static) -> std::io::Result<()> {
    let path = socket();
    let _ = std::fs::remove_file(&path);
    let (listener, act) = (UnixListener::bind(path)?, Arc::new(act));
    std::thread::spawn(move || for stream in listener.incoming().flatten() {
        let (board, act) = (board.clone(), act.clone());
        std::thread::spawn(move || drop(attend(stream, &board, &*act)));
    });
    Ok(())
}

fn attend(mut stream: UnixStream, board: &Arc<Board>, act: &dyn Fn(&str)) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let (mut lines, mut line) = (BufReader::new(stream.try_clone()?), String::new());
    (&mut lines).take(16 << 10).read_line(&mut line)?;
    let first = line.trim();
    if first != "follow" {
        let before = board.after(u64::MAX, Duration::ZERO).0;
        if first != "status" { act(first); }
        let wait = if quiet(first) { Duration::ZERO } else { Duration::from_millis(80) };
        return writeln!(stream, "{}", board.after(before, wait).1);
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (board, mut out) = (board.clone(), stream.try_clone()?);
    std::thread::spawn(move || {
        let (mut seen, mut told) = (u64::MAX, String::new());
        loop {
            let (n, status) = board.after(seen, Duration::from_secs(3600));
            seen = n;
            if status != told {
                told = status;
                if writeln!(out, "{told}").is_err() { return; }
            }
        }
    });
    for line in lines.lines() { act(line?.trim()); }
    stream.shutdown(Shutdown::Both)
}
