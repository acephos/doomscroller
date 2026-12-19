//! The phone remote. `doom remote` runs all the time, serves one page on the Tailscale address
//! and passes its taps to the app over a local socket.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 7666;

fn socket() -> PathBuf {
    // A test copy with its own data gets its own socket, apart from the one that is always running.
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if std::env::var_os("DOOM_DATA").is_none() => {
            PathBuf::from(dir).join("doom.sock")
        }
        _ => crate::data_dir().join("doom.sock"),
    }
}

/// Sends one command to the running app and returns its status as JSON.
pub fn send(command: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(socket())?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "{command}")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim().to_owned())
}

/// Answers commands sent with [`send`]. `handle` gets each one and returns the status.
pub fn listen(handle: impl Fn(String) -> String + Send + 'static) -> std::io::Result<()> {
    let path = socket();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(path)?;
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&stream)
                .take(16 << 10)
                .read_line(&mut line)
                .is_ok()
            {
                let _ = writeln!(stream, "{}", handle(line.trim().to_owned()));
            }
        }
    });
    Ok(())
}

pub fn address() -> Option<String> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    let ip = String::from_utf8(out.stdout)
        .ok()?
        .lines()
        .next()?
        .trim()
        .to_owned();
    (!ip.is_empty()).then_some(ip)
}

pub fn serve() -> Result<(), String> {
    crate::accounts::sweep();
    // Only tests change it, to leave the real one running.
    let port = std::env::var("DOOM_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    // Tailscale may still be connecting when this starts at login.
    let listener = loop {
        match address().map(|ip| TcpListener::bind((ip.as_str(), port))) {
            Some(Ok(listener)) => break listener,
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
        // The phone app. A web page can't get here: a browser's first line is always a request.
        if head.is_empty() && line == "DOOM" {
            return talk(stream, lines);
        }
        if line.len() > 4096 || head.len() > 100 {
            return Ok(());
        }
        if line.is_empty() {
            break;
        }
        head.push(line);
    }
    let request = head.first().cloned().unwrap_or_default();
    // Other websites can't set this header, so only our own page can send commands.
    let ours = head
        .iter()
        .any(|h| h.to_ascii_lowercase().starts_with("x-doom:"));
    let (status, kind, body) = match request.split(' ').take(2).collect::<Vec<_>>()[..] {
        ["GET", "/"] => (
            "200 OK",
            "text/html; charset=utf-8",
            include_str!("remote.html").to_owned(),
        ),
        ["GET", "/doom.apk"] => {
            let app = std::fs::read(crate::data_dir().join("doom.apk"))?;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.android.package-archive\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"doom.apk\"\r\nConnection: close\r\n\r\n",
                app.len()
            )?;
            return stream.write_all(&app);
        }
        ["POST", path] if ours && path.starts_with("/do/") => {
            ("200 OK", "application/json", run(&path[4..]))
        }
        _ => ("404 Not Found", "text/plain", "Not found".to_owned()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Runs a command per line and answers each with the status, which also goes out when it changes
/// by itself.
fn talk(
    stream: TcpStream,
    lines: impl Iterator<Item = std::io::Result<String>>,
) -> std::io::Result<()> {
    // The app says something every 20 s, unless the phone has put it to sleep.
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let shared = Arc::new((Mutex::new((stream, String::new())), AtomicBool::new(true)));
    let tell = |shared: &(Mutex<(TcpStream, String)>, AtomicBool), status: String, always| {
        let (stream, last) = &mut *shared.0.lock().unwrap();
        if always || *last != status {
            *last = status;
            stream.write_all(format!("{last}\n").as_bytes())?;
        }
        std::io::Result::Ok(())
    };
    let _ = send("sound");
    let watching = shared.clone();
    let (mut seen, mut turn) = (0, 0u32);
    std::thread::spawn(move || {
        while watching.1.load(Ordering::Relaxed) {
            // Often enough for the sign-in page to follow a finger; the status changes less.
            std::thread::sleep(Duration::from_millis(25));
            turn += 1;
            let page = crate::signin::news(&mut seen).map(|page| {
                let (stream, _) = &mut *watching.0.lock().unwrap();
                stream.write_all(format!("{page}\n").as_bytes())
            });
            if page.is_some_and(|sent| sent.is_err())
                || turn % 4 == 0 && tell(&watching, run("status"), false).is_err()
            {
                break;
            }
        }
    });
    for line in lines {
        let Ok(line) = line else { break };
        if crate::signin::command(&line) {
            continue;
        }
        let now = run(&line);
        // A moving finger wants no answers: they only hold up its next move.
        if ["by-", "fling", "hold", "scrub:", "seek:", "pull:"].iter().any(|moving| line.starts_with(moving)) {
            continue;
        }
        if tell(&shared, now, true).is_err() {
            break;
        }
    }
    shared.1.store(false, Ordering::Relaxed);
    let _ = shared
        .0
        .lock()
        .unwrap()
        .0
        .shutdown(std::net::Shutdown::Both);
    Ok(())
}

fn run(command: &str) -> String {
    if let Ok(status) = send(command) {
        return status;
    }
    // After Quit or a crash. Signing out needs the app too, though not on the monitor.
    if command == "open" || command.starts_with("signout:") || command == "names" {
        let _ = Command::new("systemctl")
            .args(["--user", "start", "doom"])
            .status();
        for _ in 0..150 {
            if let Ok(status) = send(command) {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if let Some((source, dir)) = command.strip_prefix("use:").and_then(|rest| rest.split_once(':'))
        && let Some(source) = crate::feed::Source::from_slug(source)
    {
        crate::accounts::change(|list| crate::accounts::choose(list, source, dir));
    }
    crate::app::asleep(command)
}
