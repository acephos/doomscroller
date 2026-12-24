//! `doom signin SITE WIDTH HEIGHT [NAME]`: the sign-in page in a hidden browser, for `remote/`, which passes it on to the
//! phones. Hears what the finger does, line by line (`tap X Y`, `wheel X Y BY`, `type TEXT`, `key NAME`, `cancel`), and
//! says `{"g":page}` lines and pictures as `J<length>` with the bytes behind it. The last line is `{"g":null}`, or
//! says why it failed.

use crate::accounts;
use crate::engine::{self, Browser, In};
use crate::feed::Source;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Puts the cursor in the empty username box of either site's sign-in page.
const NAME_BOX: &str = "(e => { if (!e || e.value || !e.getBoundingClientRect().height || !Object.keys(e).some(k => k.startsWith('__react'))) return ''; e.focus(); return document.activeElement === e ? 'here' : ''; })(document.querySelector('input[name=username], input[name=email], input[autocomplete~=username], input[name=text]'))";
const LOOK: Duration = Duration::from_millis(300);
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// What was said last, to say only what is new.
#[derive(Default)]
struct Said { page: String, picture: Vec<u8> }

impl Said {
    fn page(&mut self, page: Value) {
        let line = json!({"g": page}).to_string();
        if self.page == line { return; }
        let _ = writeln!(std::io::stdout().lock(), "{line}");
        self.page = line;
    }

    fn picture(&mut self, raw: Vec<u8>) {
        if self.picture == raw { return; }
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "J{}", raw.len()).and_then(|()| out.write_all(&raw)).and_then(|()| out.flush());
        self.picture = raw;
    }
}

/// False when it was asked for in a way that makes no sense.
pub fn serve(args: &[String]) -> bool {
    let source = args.first().and_then(|s| Source::from_slug(s));
    let dim = |i: usize| args.get(i)?.parse::<u32>().ok().map(|n| n.clamp(200, 1200));
    let (Some(source), Some(w), Some(h)) = (source, dim(1), dim(2)) else { return false };
    let mut said = Said::default();
    match run(source, (w, h), args.get(3).cloned().unwrap_or_default(), &mut said) {
        Ok(()) => said.page(Value::Null),
        Err(why) => said.page(json!({"s": source.slug(), "e": why})),
    }
    true
}

fn run(source: Source, size: (u32, u32), name: String, said: &mut Said) -> Result<(), String> {
    let dir = accounts::new_dir();
    let folder = crate::data_dir().join(&dir);
    let (bus, news) = channel::<In>();
    listen(bus.clone());
    let mut browser = Browser::launch(&folder, bus)?;
    let end = session(&mut browser, source, size, name, said, &news);
    if end.as_ref().is_ok_and(Option::is_some) {
        engine::save_browser_cookies(&mut browser, source, &dir);
    }
    browser.close();
    if let Ok(Some(handle)) = &end {
        accounts::add(source, &dir, handle);
        let _ = crate::remote::send("accounts");
    } else {
        let _ = std::fs::remove_dir_all(folder);
    }
    end.map(drop)
}

/// The finger's side. Its end, when `remote/` is gone, is a cancel.
fn listen(bus: Sender<In>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) { if bus.send(In::Typed(line)).is_err() { return; } }
        let _ = bus.send(In::Typed("cancel".into()));
    });
}

fn session(browser: &mut Browser, source: Source, (w, h): (u32, u32), mut fill: String, said: &mut Said, news: &Receiver<In>) -> Result<Option<String>, String> {
    let (_, page) = browser.page()?;
    let on = Some(page.as_str());
    browser.call(on, "Emulation.setDeviceMetricsOverride", json!({"width": w, "height": h, "deviceScaleFactor": 2, "mobile": false}))?;
    browser.call(on, "Emulation.setScrollbarsHidden", json!({"hidden": true}))?;
    browser.call(on, "Emulation.setFocusEmulationEnabled", json!({"enabled": true}))?;
    browser.call(on, "Page.enable", json!({}))?;
    browser.call(on, "Page.navigate", json!({"url": source.login()}))?;
    let cast = json!({"format": "jpeg", "quality": 58, "maxWidth": w * 2, "maxHeight": h * 2});
    let (mut casting, mut used, mut checked, mut looked) = (false, Instant::now(), Instant::now(), Instant::now());
    let (mut asked, mut has_img, mut field) = (used, false, String::new());
    let slug = source.slug();
    loop {
        // Whatever comes first, a tap or a picture; and now and then a look at the page.
        let first = match news.recv_timeout(if casting { Duration::from_millis(100) } else { Duration::from_millis(20) }) {
            Ok(first) => Some(first),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        };
        let (mut newer, mut typed) = (None, Vec::new());
        for msg in first.into_iter().chain(news.try_iter()) {
            match msg {
                In::Typed(input) => typed.push(input),
                In::Closed(_) => return Err("The sign-in page closed".into()),
                In::Cdp(mut m) if m["method"] == "Page.screencastFrame" => newer = Some(m["params"].take()),
                In::Cdp(m) if m["method"] == "Page.frameNavigated" => casting &= !m["params"]["frame"]["parentId"].is_null(),
                _ => {}
            }
        }
        if !typed.is_empty() { used = Instant::now(); }
        for input in joined(typed.into_iter()) {
            if input == "cancel" { return Ok(None); }
            if let Err(e) = press(browser, on, &input) { eprintln!("The sign-in page missed a tap: {e}"); }
        }
        if used.elapsed() > LIMIT { return Ok(None); }
        if !casting && asked.elapsed() > Duration::from_millis(100) {
            casting = browser.call(on, "Page.startScreencast", cast.clone()).is_ok();
            asked = Instant::now();
        }
        if let Some(frame) = newer {
            if let Some(data) = frame["data"].as_str() {
                said.picture(b64_decode(data));
                has_img = true;
            }
            casting &= browser.call(on, "Page.screencastFrameAck", json!({"sessionId": frame["sessionId"]})).is_ok();
            looked = Instant::now() - LOOK;
        }
        if looked.elapsed() >= LOOK && has_img {
            looked = Instant::now();
            // The username goes in once its box is there; then the password's box, if it shows, is next.
            if !fill.is_empty() && browser.ask(&page, NAME_BOX).is_ok_and(|at| at == "here") {
                let _ = browser.call(on, "Input.insertText", json!({"text": std::mem::take(&mut fill)}));
                let _ = browser.ask(&page, "document.querySelector('input[type=password]')?.focus()");
            }
            let js = "(e => !e ? '' : e.type === 'password' ? 'secret' : e.matches('input, textarea, [contenteditable=true]') ? 'text' : '')(document.activeElement)";
            if let Ok(now) = browser.ask(&page, js) { field = now; }
            said.page(json!({"s": slug, "k": field}));
        }
        if checked.elapsed() > Duration::from_secs(1) {
            checked = Instant::now();
            if browser.signed_in(source)? {
                return Ok(Some(name(browser, source, &page)));
            }
        }
    }
}

fn b64_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for c in text.bytes() {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        bits = (bits << 6) | u32::from(six);
        have += 6;
        if have >= 8 { have -= 8; out.push((bits >> have) as u8); }
    }
    out
}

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
    let mut n = input.strip_prefix("wheel ")?.split(' ').map(|s| s.parse().ok());
    Some([n.next()??, n.next()??, n.next()??])
}

fn name(browser: &mut Browser, source: Source, page: &str) -> String {
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        if let Ok(found) = browser.ask(page, source.whoami()) && !found.is_empty() {
            return accounts::meet(source, &found);
        }
    }
    String::new()
}

fn press(browser: &mut Browser, page: Option<&str>, input: &str) -> Result<(), String> {
    let (what, rest) = input.split_once(' ').unwrap_or((input, ""));
    let nums: Vec<f64> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
    match (what, nums.as_slice()) {
        ("tap", &[x, y]) => for (kind, buttons, btn) in [("mouseMoved", 0, "none"), ("mousePressed", 1, "left"), ("mouseReleased", 0, "left")] {
            browser.call(page, "Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": btn, "buttons": buttons, "clickCount": 1}))?;
        },
        ("wheel", &[x, y, by]) => { browser.call(page, "Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": by}))?; }
        ("type", _) => { browser.call(page, "Input.insertText", json!({"text": rest}))?; }
        ("key", _) => {
            let (code, text) = match rest { "Enter" => (13, "\r"), "Tab" => (9, ""), "Backspace" => (8, ""), _ => return Ok(()) };
            for kind in [if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "keyUp"] {
                let mut ev = json!({"type": kind, "key": rest, "code": rest, "windowsVirtualKeyCode": code});
                if kind == "keyDown" { ev["text"] = text.into(); }
                browser.call(page, "Input.dispatchKeyEvent", ev)?;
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
        assert_eq!(joined(inputs.iter().map(|s| (*s).to_owned())), ["tap 1 2", "wheel 6 7 6", "type a b", "wheel 1 1 1"]);
    }
}
