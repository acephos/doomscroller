//! Signing in from the phone. The site's own sign-in page opens in a hidden browser with a fresh
//! folder, the phone shows pictures of it, and taps and typing go straight to it. The owner answers
//! every question the site asks; nothing typed is kept or logged here.

use crate::accounts;
use crate::engine::{Browser, In};
use crate::feed::Source;
use serde_json::json;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// The line every phone should be showing, and a number that grows with each change.
static PAGE: Mutex<(u64, String)> = Mutex::new((0, String::new()));
static TYPED: Mutex<Option<Sender<String>>> = Mutex::new(None);
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// The page as it is now, if that's news to someone who last saw `seen`.
pub fn news(seen: &mut u64) -> Option<String> {
    let page = PAGE.lock().unwrap();
    (page.0 != *seen).then(|| {
        *seen = page.0;
        page.1.clone()
    })
}

fn show(page: serde_json::Value) {
    let line = json!({ "page": page }).to_string();
    let mut shown = PAGE.lock().unwrap();
    if shown.1 != line {
        *shown = (shown.0 + 1, line);
    }
}

/// Takes the commands that belong to signing in. Returns whether this was one.
pub fn command(line: &str) -> bool {
    if let Some(input) = line.strip_prefix("page ") {
        if let Some(typed) = &*TYPED.lock().unwrap() {
            let _ = typed.send(input.to_owned());
        }
        return true;
    }
    let Some(rest) = line.strip_prefix("signin ") else {
        return false;
    };
    let mut rest = rest.split(' ');
    let source = rest.next().and_then(Source::from_slug);
    let mut size = || rest.next()?.parse::<u32>().ok().map(|n| n.clamp(200, 1200));
    if let (Some(source), Some(w), Some(h)) = (source, size(), size()) {
        let mut typed = TYPED.lock().unwrap();
        if typed.is_none() {
            let (tx, rx) = channel();
            *typed = Some(tx);
            show(json!({"source": source.slug()}));
            std::thread::spawn(move || {
                let end = run(source, (w, h), &rx);
                *TYPED.lock().unwrap() = None;
                show(match end {
                    Ok(()) => json!(null),
                    Err(why) => json!({"source": source.slug(), "failed": why}),
                });
            });
        }
    }
    true
}

fn run(source: Source, size: (u32, u32), typed: &Receiver<String>) -> Result<(), String> {
    let dir = accounts::new_dir();
    let folder = crate::data_dir().join(&dir);
    // Nobody reads the browser's own messages here.
    let (bus, _messages) = channel::<In>();
    let mut browser = Browser::launch(&folder, bus)?;
    let end = session(&mut browser, source, size, typed);
    browser.close();
    if let Ok(Some(handle)) = &end {
        accounts::add(source, &dir, handle);
        let _ = crate::remote::send("accounts");
    } else {
        let _ = std::fs::remove_dir_all(folder);
    }
    end.map(drop)
}

/// Returns the account's name once signed in, or nothing if the owner gave up.
fn session(
    browser: &mut Browser,
    source: Source,
    (w, h): (u32, u32),
    typed: &Receiver<String>,
) -> Result<Option<String>, String> {
    let (_, page) = browser.page()?;
    let page = Some(page.as_str());
    browser.call(
        page,
        "Emulation.setDeviceMetricsOverride",
        json!({"width": w, "height": h, "deviceScaleFactor": 2, "mobile": false}),
    )?;
    browser.call(page, "Emulation.setScrollbarsHidden", json!({"hidden": true}))?;
    let focus = "Emulation.setFocusEmulationEnabled";
    browser.call(page, focus, json!({"enabled": true}))?;
    browser.call(page, "Page.navigate", json!({"url": source.login()}))?;
    let (mut used, mut checked) = (Instant::now(), Instant::now());
    loop {
        match typed.recv_timeout(Duration::from_millis(200)) {
            Ok(input) if input == "cancel" => return Ok(None),
            Ok(input) => {
                used = Instant::now();
                press(browser, page, &input)?;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
        if used.elapsed() > LIMIT {
            return Ok(None);
        }
        let shot = browser.call(
            page,
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": 60}),
        );
        // It can't take one in the middle of going to another page.
        if let Ok(shot) = shot {
            let field = browser.ask(
                page.unwrap_or_default(),
                "(e => !e ? '' : e.type === 'password' ? 'secret' : e.matches('input, textarea, [contenteditable=true]') ? 'text' : '')(document.activeElement)",
            );
            show(json!({
                "source": source.slug(), "jpeg": shot["data"], "field": field.unwrap_or_default(),
            }));
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if browser.signed_in(source)? {
                // It also has to write the sign-in to its folder before it closes.
                return Ok(Some(name(browser, source, page.unwrap_or_default())));
            }
        }
    }
}

fn name(browser: &mut Browser, source: Source, page: &str) -> String {
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        match browser.ask(page, source.whoami()) {
            Ok(name) if !name.is_empty() => return name,
            _ => {}
        }
    }
    String::new()
}

fn press(browser: &mut Browser, page: Option<&str>, input: &str) -> Result<(), String> {
    let (what, rest) = input.split_once(' ').unwrap_or((input, ""));
    let numbers: Vec<f64> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
    match (what, numbers.as_slice()) {
        ("tap", &[x, y]) => {
            for (kind, buttons) in [("mouseMoved", 0), ("mousePressed", 1), ("mouseReleased", 0)] {
                let button = if kind == "mouseMoved" { "none" } else { "left" };
                browser.call(
                    page,
                    "Input.dispatchMouseEvent",
                    json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": 1}),
                )?;
            }
        }
        ("wheel", &[x, y, by]) => {
            browser.call(
                page,
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": by}),
            )?;
        }
        ("type", _) => {
            browser.call(page, "Input.insertText", json!({"text": rest}))?;
        }
        ("key", _) => {
            let (code, text) = match rest {
                "Enter" => (13, "\r"),
                "Tab" => (9, ""),
                "Backspace" => (8, ""),
                _ => return Ok(()),
            };
            for kind in [if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "keyUp"] {
                let mut event = json!({"type": kind, "key": rest, "code": rest, "windowsVirtualKeyCode": code});
                if kind == "keyDown" {
                    event["text"] = text.into();
                }
                browser.call(page, "Input.dispatchKeyEvent", event)?;
            }
        }
        _ => {}
    }
    Ok(())
}
