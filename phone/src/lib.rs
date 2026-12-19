//! The remote for the doomscroller on the Mac mini, as a native Android app.

#![forbid(unsafe_code)]

mod accounts;
mod burst;
mod home;
mod icons;
mod net;
mod ui;

use net::News;
use rune::{
    App, AppSpec, Color, Cx, Drag, El, Haptic, Image, ImageCache, ImpactStrength, Key, KeyEvent, Phase,
    SecretInput, TextEdit, TextStyle, Tx, Waker, col, el, row, text,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Status {
    open: bool,
    source: String,
    auto: bool,
    muted: bool,
    refreshing: bool,
    paused: bool,
    speed: u32,
    signed_out: bool,
    note: String,
    post: Option<Post>,
    /// Which photo or video of the post is open, from 1. 0 if none.
    viewing: usize,
    accounts: Vec<Account>,
}

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
struct Account {
    source: String,
    dir: String,
    name: String,
    on: bool,
}

/// The site's sign-in page as the Mac sees it.
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Page {
    source: String,
    jpeg: String,
    /// What the cursor is in: "text", "secret" or nothing.
    field: String,
    failed: String,
}

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
struct Post {
    id: String,
    author: String,
    handle: String,
    text: String,
    likes: u64,
    media: usize,
    liked: bool,
    reposted: bool,
    following: bool,
    interested: bool,
    disliked: bool,
}

pub struct Remote {
    status: Status,
    online: bool,
    tried: bool,
    out: Option<Sender<String>>,
    inbox: Option<Receiver<News>>,
    wake: Option<Waker>,
    /// Asking where the computer is, as on the first start.
    asking: bool,
    /// The accounts screen is open.
    choosing: bool,
    /// The account whose Sign out was pressed once.
    leaving: String,
    page: Option<Page>,
    picture: Option<Image>,
    /// A newer picture, shown once it is ready so the old one doesn't blink away.
    coming: Option<Image>,
    images: Option<ImageCache>,
    typed: TextEdit,
    secret: SecretInput,
    /// How often each button was tapped, so its effect plays afresh every time.
    taps: HashMap<String, u32>,
    /// How far the post leans with a finger on the pad, and whether one is there.
    pull: f32,
    held: bool,
    /// 1 if the last post came from below, -1 from above.
    way: f32,
    /// A word about the last tap, and when it goes.
    toast: String,
    toast_ends: f64,
    /// What was just switched on and a number for it, while its burst shows, and when that ends.
    burst: Option<(&'static str, u32)>,
    burst_ends: f64,
    /// Where the burst goes on the pad, if not in the middle.
    burst_at: Option<(f32, f32)>,
    /// One tap on the pad, until this time waiting to become two.
    tapped: Option<f64>,
    dressed: bool,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            status: Status::default(),
            online: false,
            tried: false,
            out: None,
            inbox: None,
            wake: None,
            asking: false,
            choosing: false,
            leaving: String::new(),
            page: None,
            picture: None,
            coming: None,
            images: None,
            typed: TextEdit::new(""),
            secret: SecretInput::empty(),
            taps: HashMap::new(),
            pull: 0.0,
            held: false,
            way: 1.0,
            toast: String::new(),
            toast_ends: 0.0,
            burst: None,
            burst_ends: 0.0,
            burst_at: None,
            tapped: None,
            dressed: false,
        }
    }
}

impl Remote {
    fn send(&mut self, command: impl Into<String>) {
        if let Some(out) = &self.out {
            let _ = out.send(command.into());
        }
    }

    /// Leaves the computer it was on, if any, for the one at `address`.
    fn connect(&mut self, address: String) {
        let Some(wake) = self.wake.clone() else { return };
        let (out, commands) = channel();
        let (news, inbox) = channel();
        (self.out, self.inbox) = (Some(out), Some(inbox));
        (self.online, self.tried, self.asking) = (false, false, false);
        std::thread::spawn(move || net::run(address, commands, news, wake));
    }

    /// Shows the change at once; the Mac's answer confirms or corrects it.
    fn tap(&mut self, command: &'static str, tx: &mut Tx) {
        *self.taps.entry(command.to_owned()).or_default() += 1;
        match command {
            "next" => self.way = 1.0,
            "prev" => self.way = -1.0,
            _ => {}
        }
        let s = &mut self.status;
        let mut send = command.to_owned();
        match command {
            "x" | "ig" => s.source = command.to_owned(),
            "auto" => s.auto = !s.auto,
            "mute" => s.muted = !s.muted,
            "pause" => s.paused = !s.paused,
            "open" => s.open = true,
            "quit" => s.open = false,
            "view" => {
                let Some(post) = s.post.as_ref().filter(|p| p.media > 0) else {
                    return;
                };
                send = format!("view:{}", post.id);
                s.viewing = usize::from(s.viewing == 0);
            }
            "like" | "repost" | "follow" | "interested" | "notinterested" => {
                let Some(post) = &mut s.post else { return };
                let on = match command {
                    "like" => &mut post.liked,
                    "repost" => &mut post.reposted,
                    "follow" => &mut post.following,
                    "interested" => &mut post.interested,
                    _ => &mut post.disliked,
                };
                *on = !*on;
                let on = *on;
                self.burst = on.then(|| (command, self.taps.values().sum()));
                self.burst_ends = f64::INFINITY;
                self.burst_at = None;
                tx.haptic(Haptic::Impact(ImpactStrength::Medium));
                // The two ratings exclude each other.
                match command {
                    "interested" if on => post.disliked = false,
                    "notinterested" if on => {
                        post.interested = false;
                        self.toast = format!("No more from @{}. Swipe back to undo", post.handle);
                        self.toast_ends = f64::INFINITY;
                    }
                    _ => {}
                }
                // Names the post, so a feed that has moved on can't get the wrong one.
                send = format!("{command}:{}", post.id);
            }
            _ => {}
        }
        self.send(send);
    }

    /// Likes the post, with the heart under the finger. Never takes a like back.
    fn double_tap(&mut self, at: (f32, f32), tx: &mut Tx) {
        let Some(post) = &self.status.post else { return };
        if post.liked {
            *self.taps.entry("like".to_owned()).or_default() += 1;
            self.burst = Some(("like", self.taps.values().sum()));
            self.burst_ends = f64::INFINITY;
            tx.haptic(Haptic::Impact(ImpactStrength::Medium));
        } else {
            self.tap("like", tx);
        }
        self.burst_at = Some(at);
    }

    fn taps(&self, command: &str) -> u32 {
        self.taps.get(command).copied().unwrap_or(0)
    }

    fn drag(&mut self, d: &mut Drag, tx: &mut Tx) {
        self.held = d.phase != Phase::Up;
        self.pull = if self.held { 40.0 * (d.dy / 160.0).tanh() } else { 0.0 };
        let viewing = self.status.viewing > 0;
        let follows = self.status.source == "x" && !viewing;
        // Photos of a post go sideways as well.
        let along = if viewing && d.dx.abs() > d.dy.abs() { d.dx } else { d.dy };
        match d.phase {
            Phase::Down => d.data = 0.0,
            Phase::Move => {
                if follows && self.status.open && d.dy.abs() > 8.0 {
                    let by = ((d.data - d.dy) * 3.0).round();
                    if by != 0.0 {
                        self.way = by.signum();
                        d.data = d.dy;
                        self.send(format!("by-{by}"));
                    }
                }
            }
            Phase::Up if !d.cancelled => {
                if d.dy.abs() < 10.0 && d.dx.abs() < 10.0 {
                    if self.tapped.take().is_some() {
                        self.double_tap((d.x, d.y), tx);
                    } else {
                        self.tapped = Some(f64::INFINITY);
                    }
                } else if !follows && self.status.open && along.abs() > 24.0 {
                    self.tap(if along < 0.0 { "next" } else { "prev" }, tx);
                }
            }
            Phase::Up => {}
        }
    }
}

fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn view(s: &Remote, cx: &mut Cx<Remote>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let (width, height) = cx.window_size();
    let w = width - left - right - ui::EDGE * 2.0;
    let h = height - top - bottom - ui::EDGE * 1.5;
    let (name, page) = if let Some(page) = &s.page {
        let keyboard = (cx.keyboard_inset() - bottom).max(0.0);
        ("sign in", accounts::sign_in(s, page, w, h, keyboard))
    } else if s.asking {
        ("address", accounts::address(s, w, h))
    } else if s.choosing {
        ("accounts", accounts::list(s, w, h))
    } else {
        ("home", home::view(s, w, h))
    };
    el().w_full()
        .h_full()
        .fill(ui::black())
        .child(ui::screen(name, page).absolute(left + ui::EDGE, top + ui::EDGE * 0.75))
}

/// The computer's address, in the app's own storage.
fn address_file() -> Option<std::path::PathBuf> {
    Some(rune::dirs::AppDirs::new("doom-phone")?.data().join("address"))
}

fn saved_address() -> Option<String> {
    std::fs::read_to_string(address_file()?).ok()
}

fn save_address(address: &str) {
    if let Some(file) = address_file() {
        let _ = file.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(file, address);
    }
}

fn setup(s: &mut Remote, wake: Waker) {
    s.images = Some(ImageCache::new(wake.clone()));
    s.wake = Some(wake);
    match saved_address() {
        Some(address) => s.connect(address),
        None => s.asking = true,
    }
}

/// Open Runde, from the lightest weight in use.
const FONTS: [&[u8]; 3] = [
    include_bytes!("../fonts/OpenRunde-Medium.otf"),
    include_bytes!("../fonts/OpenRunde-Semibold.otf"),
    include_bytes!("../fonts/OpenRunde-Bold.otf"),
];

/// How long a second tap on the pad may take, in seconds.
const DOUBLE_TAP: f64 = 0.28;

/// Only runs when the connection has news, so the app is idle between taps.
fn poll(s: &mut Remote, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.dressed {
        s.dressed = true;
        let mut family = Vec::new();
        for font in FONTS {
            family = tx.add_static_font(font);
        }
        if let Some(name) = family.first() {
            tx.set_font_families(name, "monospace");
        }
        changed = true;
    }
    if let Some(until) = s.tapped {
        if until == f64::INFINITY {
            s.tapped = Some(clock + DOUBLE_TAP);
            tx.wake_at(clock + DOUBLE_TAP);
        } else if clock >= until {
            s.tapped = None;
            s.tap("pause", tx);
            tx.haptic(Haptic::Impact(ImpactStrength::Light));
            tx.animated();
            changed = true;
        } else {
            tx.wake_at(until);
        }
    }
    if s.burst.is_some() {
        if s.burst_ends == f64::INFINITY {
            s.burst_ends = clock + burst::LASTS;
        }
        if clock >= s.burst_ends {
            s.burst = None;
            changed = true;
        } else {
            tx.wake_at(s.burst_ends);
        }
    }
    if !s.toast.is_empty() {
        if s.toast_ends == f64::INFINITY {
            s.toast_ends = clock + 3.5;
        }
        if clock >= s.toast_ends {
            s.toast.clear();
            changed = true;
            tx.animated();
        } else {
            tx.wake_at(s.toast_ends);
        }
    }
    for news in s.inbox.iter().flat_map(Receiver::try_iter).collect::<Vec<_>>() {
        let online = !matches!(news, News::Offline);
        if s.online != online {
            tx.animated();
        }
        changed |= s.online != online || !s.tried;
        (s.online, s.tried) = (online, true);
        if let News::Page(page) = news {
            if page.is_some() != s.page.is_some() {
                tx.animated();
            }
            s.turn_to(page);
            changed = true;
        } else if let News::Status(status) = news
            && status != s.status
        {
            if !status.note.is_empty() && status.note != s.status.note {
                tx.haptic(Haptic::Notify(rune::HapticOutcome::Error));
            }
            tx.animated();
            s.status = status;
            changed = true;
        }
    }
    if s.coming.as_ref().is_some_and(|image| image.size().is_some()) {
        s.picture = s.coming.take();
        changed = true;
    }
    changed
}

/// Android's Back button arrives as Escape.
fn on_key(s: &mut Remote, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape {
        return false;
    }
    if s.page.is_some() {
        s.leave_page();
    } else if s.asking && s.out.is_some() {
        s.asking = false;
    } else if s.choosing {
        (s.choosing, s.leaving) = (false, String::new());
    } else if s.status.viewing > 0 {
        s.tap("view", tx);
    } else {
        return false;
    }
    true
}

pub fn start() {
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Doom remote", (412.0, 915.0), Remote::default, view)
    };
    App::new(spec).app_id("doom-phone").run();
}

rune::android_main!(start);
