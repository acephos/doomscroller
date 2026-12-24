//! Native Android remote for Doomscroller (`DOOM2` delta client + configurable layout).

#![forbid(unsafe_code)]

mod accounts;
mod burst;
mod home;
pub mod icons;
mod link;
mod net;
mod share;
pub mod ui;

use home::{Layout, Layouts};
use link::Link;
use net::News;
use rune::{
    App, AppSpec, Color, Cx, Drag, El, Haptic, Image, ImageCache, ImpactStrength, Key, KeyEvent,
    Phase, SecretInput, TextEdit, TextStyle, Tx, Waker, col, el, row, text,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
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
    /// The number of the last shared link the computer got.
    heard: u64,
    /// The account a shared link needs signed in: `ig name`.
    wants: String,
    /// The last order for T3 that is through: its name, whether it worked, and its chat.
    #[serde(skip)] ordered: (String, bool, String),
}

/// A reel or post shared to this app, until the computer says it got it.
struct Sent { n: u64, link: Link, again: f64, until: f64 }

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Account { source: String, dir: String, name: String, on: bool }

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Page { source: String, field: String, failed: String }

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Post {
    id: String, author: String, handle: String, text: String, likes: u64, media: usize,
    liked: bool, reposted: bool, following: bool, interested: bool, disliked: bool, shared: bool, replies: u64,
    /// The T3 chat it was sent to last, as `ENVIRONMENT/THREAD`.
    chat: String,
}

/// The reels before and after the one on screen, nearest first, and what the other site shows.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Near { before: Vec<Post>, after: Vec<Post>, other: Option<Post> }

/// The last state heard, kept for the next start.
#[derive(Serialize, Deserialize)]
struct Kept { address: String, status: Status, near: Near }

/// A tap on the pad, while a second one may still make it a double tap.
#[derive(Clone, Copy)]
struct Tap {
    until: f64,
    /// What it does, and whether that is done already, so that a second tap takes it back.
    what: Option<&'static str>,
    done: bool,
    /// The finger is down again.
    again: bool,
}

/// How long after a tap the finger may come down again for a double tap.
const AGAIN: f64 = 0.2;
/// How long what the owner did shows without the computer having said so: longer than a dropped link takes to show.
const UNSAID: f64 = 3.0;

pub struct Remote {
    /// What shows: the computer's state, ahead of it by what was just done here.
    status: Status,
    near: Near,
    /// The computer's last word, with the last mark it had reached.
    truth: Option<(Status, Near, Option<u64>)>,
    /// This phone's name in its marks, the last one sent, and until when to wait for it.
    name: String,
    marked: u64,
    unsaid: f64,
    online: bool,
    tried: bool,
    out: Option<Sender<String>>,
    inbox: Option<Receiver<News>>,
    wake: Option<Waker>,
    asking: bool,
    /// The address typed was this device's, not the computer's.
    own_address: bool,
    /// The address an app holding this one gives (`follow`): used as it is, never asked for or saved.
    given: Option<String>,
    choosing: bool,
    editing: bool,
    picked: Option<(usize, usize)>,
    layouts: Layouts,
    leaving: String,
    sent: Option<Sent>,
    /// The last shared link, until it is known whether its account is signed in, and then until the sign-in page closes.
    shared: Option<Link>,
    signing: Option<Link>,
    /// The size of the sign-in page on this screen.
    room: std::cell::Cell<(u32, u32)>,
    draft: Option<share::Draft>,
    /// What a post can be sent to.
    menu: share::Menu,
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
    tapped: Option<Tap>,
    /// The picture on the monitor is off its place by this finger.
    leaned: bool,
    dressed: bool,
    /// When `poll` last ran.
    looked: f64,
    turning: Option<f32>,
    volume_ends: f64,
    scrubbing: bool,
    time_ends: f64,
    /// A button an app holding this one puts first in the top bar, such as its way back.
    pub leading: Option<fn() -> El>,
    /// False while an app holding this one shows another of its pages: no error buzz then.
    pub shown: bool,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            status: Status::default(), online: false, tried: false, out: None, inbox: None, wake: None,
            asking: false, own_address: false, given: None, choosing: false, editing: false, picked: None, layouts: load_layouts(), near: Near::default(), truth: None, name: own_name(), marked: 0, unsaid: 0.0,
            leaving: String::new(), sent: None, shared: None, signing: None, room: std::cell::Cell::new((380, 700)), draft: None, menu: share::Menu::default(), page: None, picture: None, coming: None, images: None,
            typed: TextEdit::new(""), secret: SecretInput::empty(), taps: HashMap::new(),
            pull: (0.0, 0.0), held: false, sideways: None, pulling: 0.0, owed: 0.0, coasting: None,
            caught: false, way: 1.0, toast: String::new(), toast_ends: 0.0, burst: None, burst_ends: 0.0,
            burst_at: None, tapped: None, leaned: false, looked: 0.0, dressed: false, turning: None, volume_ends: 0.0,
            scrubbing: false, time_ends: 0.0, leading: None, shown: true,
        }
    }
}

impl Remote {
    /// Gives the remote what it needs to load pictures and to be woken by the network.
    pub fn attach(&mut self, wake: Waker) {
        (self.images, self.wake) = (Some(ImageCache::new(wake.clone())), Some(wake));
    }

    /// Connects to the saved address, else to `fallback`, else asks for one.
    pub fn begin(&mut self, fallback: Option<String>) {
        match saved_address().or(fallback) { Some(addr) => self.connect(addr), None => self.asking = true }
    }

    /// Saves `address` and connects to it.
    pub fn move_to(&mut self, address: String) { save_address(&address); self.connect(address); }

    /// Connects to the address the app holding this one keeps, and to nothing else: no address
    /// screen, no way to change it here, and no saved address. Call again when it changes.
    pub fn follow(&mut self, address: String) {
        if self.given.as_deref() == Some(address.as_str()) && self.out.is_some() { return; }
        (self.given, self.own_address) = (Some(address.clone()), false);
        self.connect(address);
    }

    /// True when the app holding this one decides the address.
    fn given(&self) -> bool { self.given.is_some() }
    /// The address in use, for the words on screen.
    fn address(&self) -> String { self.given.clone().or_else(saved_address).unwrap_or_default() }

    pub fn online(&self) -> bool { self.online }
    pub fn is_open(&self) -> bool { self.status.open }
    /// `x` or `ig`.
    pub fn source(&self) -> &str { &self.status.source }

    /// Opens the reel or post linked to in `text` on the computer, and shows its controls here.
    pub fn open_shared(&mut self, text: &str, tx: &mut Tx) {
        tx.instant();
        let Some(link) = Link::find(text) else { return self.say("That isn't a link to a reel or an X post") };
        (self.shared, self.signing) = (Some(link.clone()), None);
        if self.page.is_some() { self.send("page cancel"); self.turn_to(None); }
        self.hand_over(link);
    }

    fn hand_over(&mut self, link: Link) {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
        (self.draft, self.choosing, self.editing, self.picked) = (None, false, false, None);
        self.say(if link.site() == "x" { "Opening your post on the monitor" } else { "Opening your reel on the monitor" });
        self.sent = Some(Sent { n, link, again: 0.0, until: f64::INFINITY });
        let mut status = self.status.clone();
        self.expect(&mut status);
        self.status = status;
    }

    /// The account that shared the link isn't signed in on the computer: opens the sign-in page with its name in it.
    fn sign_in_sharer(&mut self) {
        let Some((site, name)) = self.status.wants.split_once(' ') else { return };
        let Some(link) = self.shared.take_if(|l| l.site() == site) else { return };
        let (w, h) = self.room.get();
        let command = format!("signin {site} {w} {h} {name}");
        self.signing = Some(link);
        self.send(command);
    }

    /// Until the computer has the shared link, shows that link's site and nothing of the post before it.
    fn expect(&self, st: &mut Status) {
        let Some(sent) = &self.sent else { return };
        (st.open, st.source, st.post, st.note) = (true, sent.link.site().into(), None, String::new());
        (st.thread, st.depth, st.can_dive, st.viewing, st.video, st.length, st.signed_out) = (false, 0, false, 0, false, 0.0, false);
    }

    /// Sends the shared link until the computer has it: the connection may have died while the app was away.
    fn deliver(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let Some(sent) = &mut self.sent else { return false };
        if sent.until == f64::INFINITY { sent.until = clock + 60.0; }
        if self.status.heard == sent.n { self.sent = None; return false; }
        if clock >= sent.until {
            self.sent = None;
            self.say("The computer didn't answer. Share it again");
            return true;
        }
        if clock >= sent.again {
            sent.again = clock + 4.0;
            let command = format!("link:{}:{}", sent.n, sent.link.url());
            self.send(command);
        }
        if let Some(sent) = &self.sent { tx.wake_at(sent.again.min(sent.until)); }
        false
    }

    /// Tells the link that this app came to the front or left it, and keeps the state for the next start.
    pub fn front(&mut self, front: bool) {
        self.send(if front { lane::FRONT } else { lane::BACK });
        if !front { self.keep(); self.stay(); }
    }

    fn keep(&self) {
        let Some((status, near, _)) = &self.truth else { return };
        let kept = Kept { address: self.address(), status: status.clone(), near: near.clone() };
        if let Some(f) = data_file("last.json") && let Ok(bytes) = serde_json::to_vec(&kept) {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(f, bytes);
        }
    }

    /// Does what already shows here, and asks to be told when it has happened: until then the
    /// computer's state is from before it, and showing that would take it back for a moment.
    fn act(&mut self, cmd: impl Into<String>) {
        self.send(cmd);
        self.marked += 1;
        self.unsaid = f64::INFINITY;
        self.send(format!("mark:{}:{}", self.name, self.marked));
    }

    /// Shows the computer's state, unless something done here isn't in it yet.
    fn adopt(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let Some((mut status, near, mark)) = self.truth.clone() else { return false };
        if mark.is_some_and(|m| m < self.marked) && clock < self.unsaid { return false; }
        self.near = near;
        if self.sent.as_ref().is_some_and(|sent| sent.n != status.heard) { self.expect(&mut status); }
        if clock < self.volume_ends { (status.volume, status.muted) = (self.status.volume, self.status.muted); }
        if self.scrubbing || clock < self.time_ends { status.time = self.status.time; }
        if status == self.status { return false; }
        if !status.note.is_empty() && status.note != self.status.note {
            self.toast.clear();
            if self.shown { tx.haptic(Haptic::Notify(rune::HapticOutcome::Error)); }
        }
        let structural = status.source != self.status.source
            || status.thread != self.status.thread
            || status.depth != self.status.depth
            || (status.viewing > 0) != (self.status.viewing > 0);
        if structural {
            tx.instant();
        } else if (Status { time: self.status.time, ..status.clone() }) != self.status {
            tx.animated();
        }
        self.status = status;
        if self.sent.as_ref().is_none_or(|sent| sent.n == self.status.heard) {
            self.sign_in_sharer();
            if self.status.post.is_some() { self.shared = None; }
        }
        true
    }

    /// Moves on to the reel next to this one, if the computer told of it.
    fn go(&mut self, next: bool) {
        let s = &mut self.status;
        if s.viewing > 0 {
            let most = s.post.as_ref().map_or(s.viewing, |p| p.media);
            s.viewing = if next { (s.viewing + 1).min(most.max(s.viewing)) } else { s.viewing - 1 };
            return;
        }
        if s.source != "ig" || s.thread { return; }
        let (from, to) = if next { (&mut self.near.after, &mut self.near.before) } else { (&mut self.near.before, &mut self.near.after) };
        if from.is_empty() { return; }
        if let Some(was) = s.post.replace(from.remove(0)) { to.insert(0, was); }
        (s.time, s.length, s.top) = (0.0, 0.0, false);
    }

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
        (self.truth, self.near, self.unsaid) = (None, Near::default(), 0.0);
        // Starts with what showed last time; the computer's word follows within moments, or the news that it is away.
        let kept: Option<Kept> = data_file("last.json").and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok());
        if let Some(k) = kept.filter(|k| k.address == address && self.sent.is_none()) {
            (self.status, self.near, self.online, self.tried) = (k.status, k.near, true, true);
        }
        std::thread::spawn(move || net::run(address, commands, news, wake));
    }

    fn tap(&mut self, command: &'static str, tx: &mut Tx) {
        if command == "like" && self.status.thread && self.status.source == "ig" { return; }
        // A tap on the pad still waiting for a second one came first.
        self.settle_tap(tx);
        *self.taps.entry(command.to_owned()).or_default() += 1;
        if command == "next" { self.way = 1.0; } else if command == "prev" { self.way = -1.0; }
        let s = &mut self.status;
        let mut send = command.to_owned();
        match command {
            "x" | "ig" => {
                if s.source == command { return; }
                let was = std::mem::replace(&mut s.source, command.to_owned());
                let post = std::mem::replace(&mut s.post, self.near.other.take());
                self.near = Near { other: post.filter(|_| !s.thread && !was.is_empty()), ..Near::default() };
                (s.time, s.paused, s.top) = (0.0, false, false);
                (s.thread, s.depth, s.can_dive, s.viewing, s.video, s.length, s.note) = (false, 0, false, 0, false, 0.0, String::new());
                tx.instant();
            }
            "next" | "prev" => self.go(command == "next"),
            "faster" => s.speed = (s.speed + 1).min(7),
            "slower" => s.speed = s.speed.saturating_sub(1).max(1),
            "refresh" => s.refreshing = true,
            "auto" => s.auto = !s.auto,
            "mute" => s.muted = !s.muted,
            "pause" => s.paused = !s.paused,
            "open" => s.open = true,
            "quit" | "exit" => s.open = false,
            "thread" => {
                let Some(post) = &s.post else { return };
                send = format!("thread:{}", post.id);
                (s.thread, s.viewing) = (true, 0);
                s.depth = s.depth.max(1);
                s.can_dive = false;
                tx.instant();
            }
            "dive" => {
                let Some(post) = &s.post else { return };
                send = format!("dive:{}", post.id);
                (s.thread, s.viewing) = (true, 0);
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
            "close_thread" => {
                (s.thread, s.depth, s.can_dive) = (false, 0, false);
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
        self.act(send);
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
        if d.phase == Phase::Down {
            self.sideways = None;
            if let Some(tap) = &mut self.tapped { tap.again = true; }
        }
        else if self.sideways.is_none() && d.dx.abs().max(d.dy.abs()) > 8.0 { self.sideways = Some(d.dx.abs() > d.dy.abs()); }
        let sideways = self.sideways == Some(true);
        let lean = |by: f32| 40.0 * (by / 160.0).tanh();
        self.pull = match (self.held, sideways) { (false, _) => (0.0, 0.0), (_, true) => (lean(d.dx), 0.0), (_, false) => (0.0, lean(d.dy)) };
        // A second touch that moves was no double tap: the first one counts.
        if self.sideways.is_some() && self.tapped.is_some_and(|t| t.again) { self.settle_tap(tx); }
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
            // On Instagram the picture on the monitor goes with the finger.
            Phase::Move if !follows && !viewing && !sideways && self.pulling == 0.0 && self.status.open && d.dy.abs() > 8.0 => {
                self.leaned = true;
                self.send(format!("lean:{:.0}", (d.dy - 8.0 * d.dy.signum()) * 3.0));
            }
            Phase::Up if !d.cancelled => {
                if self.pulling > 0.0 {
                    if self.pulling >= ENOUGH { self.tap("refresh", tx); }
                } else if d.dy.abs() < 10.0 && d.dx.abs() < 10.0 {
                    if !self.caught {
                        if let Some(first) = self.tapped.take() {
                            if let Some(what) = first.what.filter(|_| first.done) { self.tap(what, tx); }
                            self.double_tap((d.x, d.y), tx);
                        } else {
                            // Pausing can be taken back, so it doesn't wait for what the tap turns out to be.
                            let what = self.one_tap();
                            let done = what == Some("pause");
                            if done { self.tap("pause", tx); }
                            if what.is_some() { tx.haptic(Haptic::Impact(ImpactStrength::Light)); }
                            self.tapped = Some(Tap { until: f64::INFINITY, what, done, again: false });
                        }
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
                    self.leaned = false;
                    self.tap(if along < 0.0 { "next" } else { "prev" }, tx);
                }
            }
            _ => {}
        }
        if d.phase == Phase::Up && std::mem::take(&mut self.leaned) { self.send("lean:0"); }
        if d.phase == Phase::Up && self.pulling > 0.0 { self.pulling = 0.0; self.send("pull:0"); }
    }

    /// The tap stays a single one: does it, unless that is done.
    fn settle_tap(&mut self, tx: &mut Tx) {
        let Some(tap) = self.tapped.take() else { return };
        if let Some(what) = tap.what.filter(|_| !tap.done) { self.tap(what, tx); tx.animated(); }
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

/// A name for this run that no other phone has.
fn own_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    format!("{:08x}", std::hash::RandomState::new().build_hasher().finish() as u32)
}

const ENOUGH: f32 = 115.0;
const COAST: f32 = 3.6;
fn gain(speed: f32) -> f32 { 3.0 + 5.0 * ((speed.abs() - 200.0) / 1200.0).clamp(0.0, 1.0) }
fn count(n: u64) -> String { match n { 0..1_000 => n.to_string(), 1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3), _ => format!("{:.1}M", n as f64 / 1e6) } }
static FOLDER: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
/// Keeps the address and layouts in this app folder instead of Doom's own. Call before anything else.
pub fn use_folder(name: &'static str) { let _ = FOLDER.set(name); }
fn data_file(name: &str) -> Option<PathBuf> { Some(rune::dirs::AppDirs::new(FOLDER.get().copied().unwrap_or("doom-phone"))?.data().join(name)) }
fn saved_address() -> Option<String> { std::fs::read_to_string(data_file("address")?).ok().map(|a| a.trim().to_owned()).filter(|a| !a.is_empty()) }
fn save_address(addr: &str) { if let Some(f) = data_file("address") { let _ = f.parent().map(std::fs::create_dir_all); let _ = std::fs::write(f, addr); } }
fn load_layouts() -> Layouts {
    let mut l: Layouts = data_file("layout.json").and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    l.migrate();
    l
}

/// The page showing now, `w` by `h`, with `keyboard` points covered by the keyboard: its name and itself.
pub fn page(s: &Remote, w: f32, h: f32, keyboard: f32) -> (&'static str, El) {
    s.room.set(accounts::page_size(w, h));
    if let Some(page) = &s.page { ("sign in", accounts::sign_in(s, page, w, h, keyboard)) }
    else if s.asking && !s.given() { ("address", accounts::address(s, w, h)) }
    else if let Some(draft) = s.draft.as_ref().filter(|d| d.picking) { ("pick", share::picker(s, draft, w, h)) }
    else if let Some(draft) = &s.draft { ("share", share::sheet(s, draft, w, h, keyboard)) }
    else if s.choosing { ("accounts", accounts::list(s, w, h)) }
    else { ("home", home::view(s, w, h)) }
}

fn view(s: &Remote, cx: &mut Cx<Remote>) -> El {
    let ([top, right, bottom, left], (width, height)) = (cx.safe_area(), cx.window_size());
    let (w, h) = (width - left - right - ui::EDGE * 2.0, height - top - bottom - ui::EDGE * 1.5);
    let (name, page) = page(s, w, h, (cx.keyboard_inset() - bottom).max(0.0));
    el().w_full().h_full().fill(ui::black()).child(ui::screen(name, page).absolute(left + ui::EDGE, top + ui::EDGE * 0.75))
}

fn setup(s: &mut Remote, wake: Waker) { s.attach(wake); s.begin(None); }

const FONTS: [&[u8]; 3] = [
    include_bytes!("../fonts/OpenRunde-Medium.otf"),
    include_bytes!("../fonts/OpenRunde-Semibold.otf"),
    include_bytes!("../fonts/OpenRunde-Bold.otf"),
];

/// Takes in what the network sent and runs timers; true when the screen must be drawn again.
pub fn poll(s: &mut Remote, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.dressed {
        s.dressed = true;
        let mut fam = Vec::new();
        for f in FONTS { fam = tx.add_static_font(f); }
        if let Some(name) = fam.first() { tx.set_font_families(name, "monospace"); }
        changed = true;
    }
    if let Some(tap) = &mut s.tapped {
        if tap.until == f64::INFINITY { tap.until = clock + AGAIN; }
        if tap.again {} else if clock >= tap.until { s.settle_tap(tx); changed = true; } else { tx.wake_at(tap.until); }
    }
    // Something that shows without the computer's word: its state counts again when the time is up.
    if s.unsaid == f64::INFINITY { s.unsaid = clock + if s.status.open && s.truth.as_ref().is_some_and(|t| !t.0.open) { 5.0 } else { UNSAID }; }
    let until = [s.unsaid, s.volume_ends, s.time_ends];
    let mut news_came = until.iter().any(|&t| t > s.looked && t <= clock);
    s.looked = clock;
    for t in until { if t > clock && t < f64::INFINITY { tx.wake_at(t); } }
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
        // What was done while the link was down has yet to reach the computer.
        if online && !s.online { s.unsaid = f64::INFINITY; }
        (s.online, s.tried) = (online, true);
        match news {
            News::Page(page) => { if page.is_none() && s.page.is_some() { s.signed_in(tx); } if page.is_some() != s.page.is_some() { tx.animated(); } s.turn_to(page); changed = true; }
            News::Menu(menu) => { s.offer(menu); changed = true; }
            News::Jpeg(bytes) => { s.recv_jpeg(bytes); changed = true; }
            News::Status(status, near, mark) => { s.truth = Some((status, near, mark)); news_came = true; }
            News::Offline => { s.keep(); s.truth = None; }
        }
    }
    if news_came { changed |= s.adopt(clock, tx); }
    changed |= s.deliver(clock, tx);
    changed |= s.open_chat(clock, tx);
    if s.coming.as_ref().is_some_and(|img| img.size().is_some()) { s.picture = s.coming.take(); changed = true; }
    changed
}

/// Volume keys and Back; false when Back has nothing left to close.
pub fn on_key(s: &mut Remote, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Key::Function(by @ (23 | 24)) = event.key && let Some(now) = s.status.volume && s.online && s.status.open {
        s.set_volume(f32::from(now) + if by == 23 { 5.0 } else { -5.0 }, tx);
        return true;
    }
    if event.key != Key::Escape { return false; }
    if s.page.is_some() { s.leave_page(tx); }
    else if s.asking && s.out.is_some() { s.asking = false; }
    else if s.draft.is_some() { s.leave_draft(); }
    else if s.choosing { (s.choosing, s.leaving) = (false, String::new()); }
    else if s.editing { (s.editing, s.picked) = (false, None); }
    else if s.status.viewing > 0 { s.tap("view", tx); }
    else if s.status.thread { s.tap("back", tx); }
    else { return false; }
    true
}

pub fn start() {
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), on_key: Some(on_key), ..AppSpec::new("Doom remote", (412.0, 915.0), Remote::default, view) };
    App::new(spec).app_id("doom-phone").on_share(|s: &mut Remote, content, tx| s.open_shared(content.text.as_deref().unwrap_or_default(), tx))
        .on_focus(|s: &mut Remote, front, _| s.front(front)).run();
}

#[cfg(feature = "app")]
rune::android_main!(start);
