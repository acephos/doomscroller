//! Remote phone sign-in via hidden Chromium screencast; streams raw binary JPEGs + separate field metadata.

use crate::accounts;
use crate::engine::{self, Browser, In};
use crate::feed::Source;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    meta_seq: u64,
    meta_v2: String,
    meta_v1: Value,
    img_seq: u64,
    jpeg_raw: Vec<u8>,
    jpeg_b64: String,
}

static STATE: Mutex<State> = Mutex::new(State {
    meta_seq: 0, meta_v2: String::new(), meta_v1: Value::Null,
    img_seq: 0, jpeg_raw: Vec::new(), jpeg_b64: String::new(),
});
static TYPED: Mutex<Option<Sender<String>>> = Mutex::new(None);
const LOOK: Duration = Duration::from_millis(300);
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// Returns (meta_v2_json, raw_jpeg_bytes) updates since `(meta_seen, img_seen)` for DOOM2 clients.
pub fn news_v2(meta_seen: &mut u64, img_seen: &mut u64) -> (Option<String>, Option<Vec<u8>>) {
    let st = STATE.lock().unwrap();
    let meta = (st.meta_seq != *meta_seen).then(|| { *meta_seen = st.meta_seq; st.meta_v2.clone() });
    let img = (st.img_seq != *img_seen && !st.jpeg_raw.is_empty()).then(|| { *img_seen = st.img_seq; st.jpeg_raw.clone() });
    (meta, img)
}

/// Legacy DOOM v1 JSON line (base64 JPEG in JSON).
pub fn news_v1(seen: &mut u64) -> Option<String> {
    let st = STATE.lock().unwrap();
    let ver = st.meta_seq.wrapping_mul(31).wrapping_add(st.img_seq);
    (ver != *seen).then(|| {
        *seen = ver;
        let mut p = st.meta_v1.clone();
        if let Some(obj) = p.as_object_mut() && !st.jpeg_b64.is_empty() {
            obj.insert("jpeg".into(), st.jpeg_b64.clone().into());
        }
        json!({"page": p}).to_string()
    })
}

fn set_meta(v2: Value, v1: Value, clear_img: bool) {
    let line = json!({"g": v2}).to_string();
    let mut st = STATE.lock().unwrap();
    if clear_img {
        st.jpeg_raw.clear();
        st.jpeg_b64.clear();
    }
    if st.meta_v2 != line {
        st.meta_seq += 1;
        st.meta_v2 = line;
        st.meta_v1 = v1;
    }
}

fn set_jpeg(b64: String) {
    let raw = b64_decode(&b64);
    let mut st = STATE.lock().unwrap();
    if st.jpeg_raw != raw {
        st.img_seq += 1;
        st.jpeg_raw = raw;
        st.jpeg_b64 = b64;
    }
}

pub fn command(line: &str) -> bool {
    if let Some(input) = line.strip_prefix("page ") {
        if let Some(typed) = &*TYPED.lock().unwrap() { let _ = typed.send(input.to_owned()); }
        else if input == "cancel" { set_meta(Value::Null, Value::Null, true); }
        return true;
    }
    let Some(rest) = line.strip_prefix("signin ") else { return false };
    let mut parts = rest.split(' ');
    let source = parts.next().and_then(Source::from_slug);
    let mut dim = || parts.next()?.parse::<u32>().ok().map(|n| n.clamp(200, 1200));
    if let (Some(source), Some(w), Some(h)) = (source, dim(), dim()) {
        let mut typed = TYPED.lock().unwrap();
        if typed.is_none() {
            let (tx, rx) = channel();
            *typed = Some(tx);
            let slug = source.slug();
            set_meta(json!({"s": slug}), json!({"source": slug}), true);
            std::thread::spawn(move || {
                let end = run(source, (w, h), &rx);
                *TYPED.lock().unwrap() = None;
                match end {
                    Ok(()) => set_meta(Value::Null, Value::Null, true),
                    Err(why) => set_meta(json!({"s": slug, "e": why}), json!({"source": slug, "failed": why}), true),
                }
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

fn session(browser: &mut Browser, source: Source, (w, h): (u32, u32), typed: &Receiver<String>, news: &Receiver<In>) -> Result<Option<String>, String> {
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
        match typed.recv_timeout(Duration::from_millis(15)) {
            Ok(input) => {
                used = Instant::now();
                for input in joined(std::iter::once(input).chain(typed.try_iter())) {
                    if input == "cancel" { return Ok(None); }
                    if let Err(e) = press(browser, on, &input) { eprintln!("The sign-in page missed a tap: {e}"); }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
        if used.elapsed() > LIMIT { return Ok(None); }
        let mut newer = None;
        for msg in news.try_iter() {
            match msg {
                In::Closed(_) => return Err("The sign-in page closed".into()),
                In::Cdp(mut m) if m["method"] == "Page.screencastFrame" => newer = Some(m["params"].take()),
                In::Cdp(m) if m["method"] == "Page.frameNavigated" => casting &= !m["params"]["frame"]["parentId"].is_null(),
                _ => {}
            }
        }
        if !casting && asked.elapsed() > Duration::from_millis(100) {
            casting = browser.call(on, "Page.startScreencast", cast.clone()).is_ok();
            asked = Instant::now();
        }
        if let Some(frame) = newer {
            if let Some(data) = frame["data"].as_str() {
                set_jpeg(data.to_owned());
                has_img = true;
            }
            casting &= browser.call(on, "Page.screencastFrameAck", json!({"sessionId": frame["sessionId"]})).is_ok();
            looked = Instant::now() - LOOK;
        }
        if looked.elapsed() >= LOOK && has_img {
            looked = Instant::now();
            let js = "(e => !e ? '' : e.type === 'password' ? 'secret' : e.matches('input, textarea, [contenteditable=true]') ? 'text' : '')(document.activeElement)";
            if let Ok(now) = browser.ask(&page, js) { field = now; }
            set_meta(json!({"s": slug, "k": field}), json!({"source": slug, "field": field}), false);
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
