//! Signing in from the phone. The site's own sign-in page opens in a hidden browser with a fresh
//! folder, the phone shows pictures of it, and taps and typing go straight to it. The owner answers
//! every question the site asks; nothing typed is kept or logged here.

use crate::accounts;
use crate::engine::{Browser, In};
use crate::feed::Source;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// The line every phone should be showing, and a number that grows with each change.
static PAGE: Mutex<(u64, String)> = Mutex::new((0, String::new()));
static TYPED: Mutex<Option<Sender<String>>> = Mutex::new(None);
/// How often to see which box the cursor is in, between pictures.
const LOOK: Duration = Duration::from_millis(300);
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
        } else if input == "cancel" {
            // It had already ended, with a message that is still showing.
            show(json!(null));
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
    let (bus, news) = channel::<In>();
    let mut browser = Browser::launch(&folder, bus)?;
    let end = session(&mut browser, source, size, typed, &news);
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
    news: &Receiver<In>,
) -> Result<Option<String>, String> {
    let (_, page) = browser.page()?;
    let page = page.as_str();
    let on = Some(page);
    browser.call(
        on,
        "Emulation.setDeviceMetricsOverride",
        json!({"width": w, "height": h, "deviceScaleFactor": 2, "mobile": false}),
    )?;
    browser.call(on, "Emulation.setScrollbarsHidden", json!({"hidden": true}))?;
    let focus = "Emulation.setFocusEmulationEnabled";
    browser.call(on, focus, json!({"enabled": true}))?;
    browser.call(on, "Page.enable", json!({}))?;
    browser.call(on, "Page.navigate", json!({"url": source.login()}))?;
    // Sends a picture whenever the page changes. Asking for one instead waits for the next change,
    // which in a window out of sight may never come. It's refused while a page is being replaced,
    // so it is asked for again until it starts, and once more for every new page.
    let cast = json!({"format": "jpeg", "quality": 60, "maxWidth": w * 2, "maxHeight": h * 2});
    let mut casting = false;
    let (mut used, mut checked, mut looked) = (Instant::now(), Instant::now(), Instant::now());
    let mut asked = used;
    let (mut jpeg, mut field) = (Value::Null, String::new());
    loop {
        match typed.recv_timeout(Duration::from_millis(15)) {
            Ok(input) => {
                used = Instant::now();
                for input in joined(std::iter::once(input).chain(typed.try_iter())) {
                    if input == "cancel" {
                        return Ok(None);
                    }
                    // A page that is busy or going elsewhere misses a tap; that's no reason to stop.
                    if let Err(e) = press(browser, on, &input) {
                        eprintln!("The sign-in page missed a tap: {e}");
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
        if used.elapsed() > LIMIT {
            return Ok(None);
        }
        let mut newer = None;
        for message in news.try_iter() {
            match message {
                In::Closed(_) => return Err("The sign-in page closed".to_owned()),
                In::Cdp(mut m) if m["method"] == "Page.screencastFrame" => newer = Some(m["params"].take()),
                In::Cdp(m) if m["method"] == "Page.frameNavigated" => {
                    casting &= !m["params"]["frame"]["parentId"].is_null();
                }
                _ => {}
            }
        }
        if !casting && asked.elapsed() > Duration::from_millis(100) {
            casting = browser.call(on, "Page.startScreencast", cast.clone()).is_ok();
            asked = Instant::now();
        }
        if let Some(mut frame) = newer {
            let seen = json!({"sessionId": frame["sessionId"]});
            jpeg = frame["data"].take();
            casting &= browser.call(on, "Page.screencastFrameAck", seen).is_ok();
            looked = Instant::now() - LOOK;
        }
        if looked.elapsed() >= LOOK && !jpeg.is_null() {
            looked = Instant::now();
            let js = "(e => !e ? '' : e.type === 'password' ? 'secret' : e.matches('input, textarea, [contenteditable=true]') ? 'text' : '')(document.activeElement)";
            if let Ok(now) = browser.ask(page, js) {
                field = now;
            }
            show(json!({"source": source.slug(), "jpeg": jpeg, "field": field}));
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if browser.signed_in(source)? {
                // It also has to write the sign-in to its folder before it closes.
                return Ok(Some(name(browser, source, page)));
            }
        }
    }
}

/// A finger on the page sends many small moves; those waiting together make one.
fn joined(inputs: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for input in inputs {
        if let (Some(a), Some(b)) = (out.last().and_then(|l| wheel(l)), wheel(&input)) {
            out.pop();
            out.push(format!("wheel {} {} {}", b[0], b[1], a[2] + b[2]));
        } else {
            out.push(input);
        }
    }
    out
}

fn wheel(input: &str) -> Option<[f64; 3]> {
    let mut numbers = input.strip_prefix("wheel ")?.split(' ').map(|n| n.parse().ok());
    Some([numbers.next()??, numbers.next()??, numbers.next()??])
}

fn name(browser: &mut Browser, source: Source, page: &str) -> String {
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        match browser.ask(page, source.whoami()) {
            Ok(found) if !found.is_empty() => return accounts::meet(source, &found),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_moves_become_one_and_the_rest_keep_their_order() {
        let inputs = ["tap 1 2", "wheel 5 5 10", "wheel 6 7 -4", "type a b", "wheel 1 1 1"];
        assert_eq!(
            joined(inputs.iter().map(|s| (*s).to_owned())),
            ["tap 1 2", "wheel 6 7 6", "type a b", "wheel 1 1 1"]
        );
    }
}
