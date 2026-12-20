//! Native Android remote for Doomscroller (`DOOM2` delta client + configurable layout).

#![forbid(unsafe_code)]

mod accounts;
mod burst;
mod home;
mod icons;
mod net;
mod share;
mod ui;

use home::{Layout, Layouts};
use net::News;
use rune::{
    App, AppSpec, Color, Cx, Drag, El, Haptic, Image, ImageCache, ImpactStrength, Key, KeyEvent,
    Phase, SecretInput, TextEdit, TextStyle, Tx, Waker, col, el, row, text,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Status {
    open: bool,
    source: String,
    auto: bool,
    muted: bool,
    volume: Option<u8>,
    refreshing: bool,
    paused: bool,
    speed: u32,
    signed_out: bool,
    note: String,
    post: Option<Post>,
    viewing: usize,
    video: bool,
    top: bool,
    time: f32,
    length: f32,
    thread: bool,
    depth: u8,
    can_dive: bool,
    accounts: Vec<Account>,
}

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Account { source: String, dir: String, name: String, on: bool }

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Page { source: String, field: String, failed: String }

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Post {
    id: String, author: String, handle: String, text: String, likes: u64, media: usize,
    liked: bool, reposted: bool, following: bool, interested: bool, disliked: bool, shared: bool, replies: u64,
}

pub struct Remote {
    status: Status,
    online: bool,
    tried: bool,
    out: Option<Sender<String>>,
    inbox: Option<Receiver<News>>,
    wake: Option<Waker>,
    asking: bool,
    /// The address typed was this device's, not the computer's.
    own_address: bool,
    choosing: bool,
    editing: bool,
    picked: Option<(usize, usize)>,
    layouts: Layouts,
    /// The last post of each site, shown at once when switching back to it.
    last: HashMap<String, Post>,
    leaving: String,
    draft: Option<share::Draft>,
    page: Option<Page>,
    picture: Option<Image>,
    coming: Option<Image>,
    images: Option<ImageCache>,
    typed: TextEdit,
    secret: SecretInput,
    taps: HashMap<String, u32>,
    pull: (f32, f32),
    held: bool,
    sideways: Option<bool>,
    pulling: f32,
    owed: f32,
    coasting: Option<Instant>,
    caught: bool,
    way: f32,
    toast: String,
    toast_ends: f64,
    burst: Option<(&'static str, u32)>,
    burst_ends: f64,
    burst_at: Option<(f32, f32)>,
    tapped: Option<f64>,
    dressed: bool,
    turning: Option<f32>,
    volume_ends: f64,
    scrubbing: bool,
    time_ends: f64,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            status: Status::default(), online: false, tried: false, out: None, inbox: None, wake: None,
            asking: false, own_address: false, choosing: false, editing: false, picked: None, layouts: load_layouts(), last: HashMap::new(),
            leaving: String::new(), draft: None, page: None, picture: None, coming: None, images: None,
            typed: TextEdit::new(""), secret: SecretInput::empty(), taps: HashMap::new(),
            pull: (0.0, 0.0), held: false, sideways: None, pulling: 0.0, owed: 0.0, coasting: None,
            caught: false, way: 1.0, toast: String::new(), toast_ends: 0.0, burst: None, burst_ends: 0.0,
            burst_at: None, tapped: None, dressed: false, turning: None, volume_ends: 0.0,
            scrubbing: false, time_ends: 0.0,
        }
    }
}

impl Remote {
    fn send(&mut self, cmd: impl Into<String>) { if let Some(out) = &self.out { let _ = out.send(cmd.into()); } }
    fn layout(&self) -> &Layout { self.layouts.for_source(&self.status.source) }
    fn layout_mut(&mut self) -> &mut Layout { self.layouts.for_source_mut(&self.status.source) }
    fn edit_layout(&mut self, f: impl FnOnce(&mut Layout)) { f(self.layout_mut()); self.save_layouts(); }
    fn save_layouts(&self) {
        if let Some(p) = data_file("layout.json") && let Ok(b) = serde_json::to_vec(&self.layouts) {
            let _ = p.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(p, b);
        }
    }

    fn connect(&mut self, address: String) {
        let Some(wake) = self.wake.clone() else { return };
        let ((out, commands), (news, inbox)) = (channel(), channel());
        (self.out, self.inbox, self.online, self.tried, self.asking) = (Some(out), Some(inbox), false, false, false);
        std::thread::spawn(move || net::run(address, commands, news, wake));
    }

    fn tap(&mut self, command: &'static str, tx: &mut Tx) {
        if command == "like" && self.status.thread && self.status.source == "ig" { return; }
        *self.taps.entry(command.to_owned()).or_default() += 1;
        if command == "next" { self.way = 1.0; } else if command == "prev" { self.way = -1.0; }
        let s = &mut self.status;
        let mut send = command.to_owned();
        match command {
            "x" | "ig" => {
                if s.source == command { return; }
                let was = std::mem::replace(&mut s.source, command.to_owned());
                let post = self.last.get(command).cloned();
                if let Some(post) = std::mem::replace(&mut s.post, post) && !s.thread { self.last.insert(was, post); }
                (s.thread, s.depth, s.can_dive, s.viewing, s.video, s.length, s.note) = (false, 0, false, 0, false, 0.0, String::new());
                tx.instant();
            }
            "auto" => s.auto = !s.auto,
            "mute" => s.muted = !s.muted,
            "pause" => s.paused = !s.paused,
            "open" => s.open = true,
            "quit" | "exit" => s.open = false,
            "thread" => {
                let Some(post) = &s.post else { return };
                send = format!("thread:{}", post.id);
                s.thread = true;
                s.depth = s.depth.max(1);
                s.can_dive = false;
                tx.instant();
            }
            "dive" => {
                let Some(post) = &s.post else { return };
                send = format!("dive:{}", post.id);
                s.thread = true;
                s.depth = s.depth.saturating_add(1);
                s.can_dive = false;
                tx.instant();
            }
            "back" => {
                s.depth = s.depth.saturating_sub(1);
                if s.depth == 0 { s.thread = false; }
                s.can_dive = false;
                tx.instant();
            }
            "view" => {
                let Some(post) = s.post.as_ref().filter(|p| p.media > 0) else { return };
                send = format!("view:{}", post.id);
                s.viewing = usize::from(s.viewing == 0);
                tx.instant();
            }
            "like" | "repost" | "follow" | "interested" | "notinterested" => {
                let Some(post) = &mut s.post else { return };
                let flag = match command {
                    "like" => &mut post.liked, "repost" => &mut post.reposted, "follow" => &mut post.following,
                    "interested" => &mut post.interested, _ => &mut post.disliked,
                };
                *flag = !*flag;
                let on = *flag;
                self.burst = None;
                if on { self.show_off(command, tx); }
                let Some(post) = &mut self.status.post else { return };
                send = format!("{command}:{}", post.id);
                match command {
                    "interested" if on => post.disliked = false,
                    "notinterested" if on => {
                        post.interested = false;
                        let who = post.handle.clone();
                        self.say(format!("No more from @{who}. Swipe back to undo"));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        self.send(send);
    }

    fn set_volume(&mut self, to: f32, tx: &mut Tx) {
        let to = to.round().clamp(0.0, 100.0) as u8;
        if self.status.volume == Some(to) && !(self.status.muted && to > 0) { return; }
        if to == 0 || to == 100 { tx.haptic(Haptic::Impact(ImpactStrength::Medium)); }
        (self.status.volume, self.status.muted, self.volume_ends) = (Some(to), self.status.muted && to == 0, f64::INFINITY);
        self.send(format!("vol:{to}"));
    }

    fn drag_volume(&mut self, d: &Drag, tx: &mut Tx) {
        match d.phase {
            Phase::Down => self.turning = self.status.volume.map(f32::from),
            Phase::Move => if let Some(from) = self.turning && d.dx.abs() > 3.0 { self.set_volume(from + d.dx / d.w.max(1.0) * 100.0, tx); },
            Phase::Up => self.turning = None,
        }
    }

    fn scrub(&mut self, d: &Drag, tx: &mut Tx) {
        let length = self.status.length;
        let to = ((d.x - ui::TIME_W) / (d.w - ui::TIME_W * 2.0).max(1.0)).clamp(0.0, 1.0) * length;
        let how = match d.phase {
            Phase::Down => { tx.haptic(Haptic::Impact(ImpactStrength::Light)); self.scrubbing = true; return; }
            Phase::Move => "scrub",
            Phase::Up => { self.scrubbing = false; "seek" }
        };
        if d.cancelled { return; }
        let to = to.min((length - 0.5).max(0.0));
        (self.status.time, self.time_ends) = (to, f64::INFINITY);
        self.send(format!("{how}:{to:.2}"));
    }

    fn show_off(&mut self, act: &'static str, tx: &mut Tx) {
        *self.taps.entry(act.to_owned()).or_default() += 1;
        self.burst = Some((act, self.taps.values().sum()));
        (self.burst_ends, self.burst_at) = (f64::INFINITY, None);
        tx.haptic(Haptic::Impact(ImpactStrength::Medium));
    }

    fn say(&mut self, words: impl Into<String>) { (self.toast, self.toast_ends) = (words.into(), f64::INFINITY); }

    fn double_tap(&mut self, at: (f32, f32), tx: &mut Tx) {
        let Some(post) = &self.status.post else { return };
        if post.liked { self.show_off("like", tx); } else { self.tap("like", tx); }
        self.burst_at = Some(at);
    }

    fn beside(&mut self, tx: &mut Tx) {
        let Some(post) = &self.status.post else { return };
        if self.status.open && post.media > usize::from(self.status.source == "ig") {
            let id = post.id.clone();
            tx.haptic(Haptic::Impact(ImpactStrength::Light));
            self.send(format!("beside:{id}"));
        }
    }

    fn one_tap(&self) -> Option<&'static str> {
        let st = &self.status;
        if st.viewing > 0 { return st.video.then_some("pause"); }
        if st.thread {
            if st.can_dive { return Some("dive"); }
            if st.video { return Some("pause"); }
            return (st.source == "x").then_some("back");
        }
        if st.source == "x" { Some("thread") } else { Some("pause") }
    }

    fn taps(&self, cmd: &str) -> u32 { self.taps.get(cmd).copied().unwrap_or(0) }

    fn drag(&mut self, d: &mut Drag, tx: &mut Tx) {
        if self.editing { return; }
        self.held = d.phase != Phase::Up;
        if d.phase == Phase::Down { self.sideways = None; }
        else if self.sideways.is_none() && d.dx.abs().max(d.dy.abs()) > 8.0 { self.sideways = Some(d.dx.abs() > d.dy.abs()); }
        let sideways = self.sideways == Some(true);
        let lean = |by: f32| 40.0 * (by / 160.0).tanh();
        self.pull = match (self.held, sideways) { (false, _) => (0.0, 0.0), (_, true) => (lean(d.dx), 0.0), (_, false) => (0.0, lean(d.dy)) };
        let (viewing, follows) = (self.status.viewing > 0, (self.status.source == "x" || self.status.thread) && self.status.viewing == 0);
        self.stretch(d, sideways, tx);
        let along = if sideways { d.dx } else { d.dy };
        match d.phase {
            Phase::Down => {
                (d.data, self.owed) = (0.0, 0.0);
                self.caught = self.coasting.take().is_some_and(|u| Instant::now() < u);
                if follows { self.send("hold"); }
            }
            Phase::Move if follows && !sideways && self.pulling == 0.0 && self.status.open && d.dy.abs() > 8.0 => {
                let exact = (d.data - d.dy) * gain(d.velocity[1]) + self.owed;
                let by = exact.round();
                (d.data, self.owed) = (d.dy, exact - by);
                if by != 0.0 { self.way = by.signum(); self.send(format!("by-{by}")); }
            }
            Phase::Up if !d.cancelled => {
                if self.pulling > 0.0 {
                    if self.pulling >= ENOUGH { self.tap("refresh", tx); }
                } else if d.dy.abs() < 10.0 && d.dx.abs() < 10.0 {
                    if !self.caught {
                        if self.tapped.take().is_some() { self.double_tap((d.x, d.y), tx); }
                        else { self.tapped = Some(f64::INFINITY); }
                    }
                } else if sideways && !viewing {
                    if along < -24.0 { self.beside(tx); }
                } else if follows && self.status.open {
                    if d.velocity[1].abs() > 250.0 {
                        let by = (-d.velocity[1] * gain(d.velocity[1]) / COAST).clamp(-12_000.0, 12_000.0).round();
                        self.coasting = Some(Instant::now() + Duration::from_secs_f32((by.abs() / 60.0).max(1.0).ln() / COAST));
                        self.send(format!("fling{by}"));
                    }
                } else if !follows && self.status.open && along.abs() > 24.0 {
                    self.tap(if along < 0.0 { "next" } else { "prev" }, tx);
                }
            }
            _ => {}
        }
        if d.phase == Phase::Up && self.pulling > 0.0 { self.pulling = 0.0; self.send("pull:0"); }
    }

    fn stretch(&mut self, d: &mut Drag, sideways: bool, tx: &mut Tx) {
        let st = &self.status;
        if d.phase != Phase::Move || sideways || !(st.open && st.top && st.viewing == 0 && !st.thread && (d.data == 0.0 || self.pulling > 0.0)) { return; }
        let was = std::mem::replace(&mut self.pulling, (d.dy - 8.0).max(0.0));
        let now = self.pulling;
        if now == 0.0 && was == 0.0 { return; }
        if now == 0.0 { d.data = d.dy; }
        if (was >= ENOUGH) != (now >= ENOUGH) { tx.haptic(Haptic::Impact(ImpactStrength::Medium)); }
        let r = 150.0 * (1.0 - (-now / 150.0).exp());
        self.pull = (0.0, r);
        self.send(format!("pull:{:.0}", r * 3.0));
    }
}

const ENOUGH: f32 = 115.0;
const COAST: f32 = 3.6;
fn gain(speed: f32) -> f32 { 3.0 + 5.0 * ((speed.abs() - 200.0) / 1200.0).clamp(0.0, 1.0) }
fn count(n: u64) -> String { match n { 0..1_000 => n.to_string(), 1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3), _ => format!("{:.1}M", n as f64 / 1e6) } }
fn data_file(name: &str) -> Option<PathBuf> { Some(rune::dirs::AppDirs::new("doom-phone")?.data().join(name)) }
fn saved_address() -> Option<String> { std::fs::read_to_string(data_file("address")?).ok() }
fn save_address(addr: &str) { if let Some(f) = data_file("address") { let _ = f.parent().map(std::fs::create_dir_all); let _ = std::fs::write(f, addr); } }
fn load_layouts() -> Layouts {
    let mut l: Layouts = data_file("layout.json").and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    l.migrate();
    l
}

fn view(s: &Remote, cx: &mut Cx<Remote>) -> El {
    let ([top, right, bottom, left], (width, height)) = (cx.safe_area(), cx.window_size());
    let (w, h) = (width - left - right - ui::EDGE * 2.0, height - top - bottom - ui::EDGE * 1.5);
    let (name, page) = if let Some(page) = &s.page { ("sign in", accounts::sign_in(s, page, w, h, (cx.keyboard_inset() - bottom).max(0.0))) }
        else if s.asking { ("address", accounts::address(s, w, h)) }
        else if let Some(draft) = &s.draft { ("share", share::sheet(s, draft, w, h, (cx.keyboard_inset() - bottom).max(0.0))) }
        else if s.choosing { ("accounts", accounts::list(s, w, h)) }
        else { ("home", home::view(s, w, h)) };
    el().w_full().h_full().fill(ui::black()).child(ui::screen(name, page).absolute(left + ui::EDGE, top + ui::EDGE * 0.75))
}

fn setup(s: &mut Remote, wake: Waker) {
    (s.images, s.wake) = (Some(ImageCache::new(wake.clone())), Some(wake));
    match saved_address() { Some(addr) => s.connect(addr), None => s.asking = true }
}

const FONTS: [&[u8]; 3] = [
    include_bytes!("../fonts/OpenRunde-Medium.otf"),
    include_bytes!("../fonts/OpenRunde-Semibold.otf"),
    include_bytes!("../fonts/OpenRunde-Bold.otf"),
];

fn poll(s: &mut Remote, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.dressed {
        s.dressed = true;
        let mut fam = Vec::new();
        for f in FONTS { fam = tx.add_static_font(f); }
        if let Some(name) = fam.first() { tx.set_font_families(name, "monospace"); }
        changed = true;
    }
    if let Some(until) = s.tapped {
        if until == f64::INFINITY { s.tapped = Some(clock + 0.28); tx.wake_at(clock + 0.28); }
        else if clock >= until {
            s.tapped = None;
            if let Some(cmd) = s.one_tap() { s.tap(cmd, tx); tx.haptic(Haptic::Impact(ImpactStrength::Light)); }
            tx.animated(); changed = true;
        } else { tx.wake_at(until); }
    }
    if s.burst.is_some() {
        if s.burst_ends == f64::INFINITY { s.burst_ends = clock + burst::LASTS; }
        if clock >= s.burst_ends { s.burst = None; changed = true; } else { tx.wake_at(s.burst_ends); }
    }
    if !s.toast.is_empty() {
        if s.toast_ends == f64::INFINITY { s.toast_ends = clock + 3.5; }
        if clock >= s.toast_ends { s.toast.clear(); changed = true; tx.animated(); } else { tx.wake_at(s.toast_ends); }
    }
    if s.volume_ends == f64::INFINITY && s.turning.is_none() { s.volume_ends = clock + 0.8; tx.wake_at(s.volume_ends); }
    if s.time_ends == f64::INFINITY && !s.scrubbing { s.time_ends = clock + 1.0; tx.wake_at(s.time_ends); }
    for news in s.inbox.iter().flat_map(Receiver::try_iter).collect::<Vec<_>>() {
        let online = !matches!(news, News::Offline);
        if s.online != online { tx.animated(); }
        changed |= s.online != online || !s.tried;
        (s.online, s.tried) = (online, true);
        match news {
            News::Page(page) => { if page.is_some() != s.page.is_some() { tx.animated(); } s.turn_to(page); changed = true; }
            News::Jpeg(bytes) => { s.recv_jpeg(bytes); changed = true; }
            News::Status(mut status) => {
                if clock < s.volume_ends { (status.volume, status.muted) = (s.status.volume, s.status.muted); }
                if s.scrubbing || clock < s.time_ends { status.time = s.status.time; }
                if status == s.status { continue; }
                if !status.note.is_empty() && status.note != s.status.note { tx.haptic(Haptic::Notify(rune::HapticOutcome::Error)); }
                let structural = status.source != s.status.source
                    || status.thread != s.status.thread
                    || status.depth != s.status.depth
                    || (status.viewing > 0) != (s.status.viewing > 0);
                if structural {
                    tx.instant();
                } else if (Status { time: s.status.time, ..status.clone() }) != s.status {
                    tx.animated();
                }
                s.status = status;
                changed = true;
            }
            News::Offline => {}
        }
    }
    if s.coming.as_ref().is_some_and(|img| img.size().is_some()) { s.picture = s.coming.take(); changed = true; }
    changed
}

fn on_key(s: &mut Remote, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Key::Function(by @ (23 | 24)) = event.key && let Some(now) = s.status.volume && s.online && s.status.open {
        s.set_volume(f32::from(now) + if by == 23 { 5.0 } else { -5.0 }, tx);
        return true;
    }
    if event.key != Key::Escape { return false; }
    if s.page.is_some() { s.leave_page(); }
    else if s.asking && s.out.is_some() { s.asking = false; }
    else if s.draft.is_some() { s.draft = None; }
    else if s.choosing { (s.choosing, s.leaving) = (false, String::new()); }
    else if s.editing { (s.editing, s.picked) = (false, None); }
    else if s.status.viewing > 0 { s.tap("view", tx); }
    else if s.status.thread { s.tap("back", tx); }
    else { return false; }
    true
}

pub fn start() {
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), on_key: Some(on_key), ..AppSpec::new("Doom remote", (412.0, 915.0), Remote::default, view) };
    App::new(spec).app_id("doom-phone").run();
}

rune::android_main!(start);
