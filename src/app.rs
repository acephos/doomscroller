//! The window: one virtualised feed per source, drawn by Rune.

use crate::engine::{self, Cmd, Event, Handle, Press};
use crate::feed::{Act, Media, Post, Source};
use crate::accounts::{self, Account};
use crate::{burst, icons, remote, stage};
use rune::{
    AppSpec, Color, Cx, El, GrowthSpec, Image, ImageCache, Key, KeyEvent, Live, Player,
    PlayerState, ScrollPos, ScrollSpec, SurfaceFit, TextStyle, Tx, Waker, col, el, icon, row, text,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FEED: &str = "feed";
const PAD: f32 = 36.0;
const MAX_MEDIA: f32 = 1350.0;
/// Seconds a photo stays up on Instagram while auto scroll is on.
const PHOTO_SECS: f64 = 6.0;
const SPEEDS: [f32; 7] = [30.0, 50.0, 75.0, 110.0, 160.0, 230.0, 340.0];
/// How hard a scroll is pulled to where it's going, per second. It gets there in about 0.25 s.
const PULL: f64 = 26.0;
/// Seconds after the start when the window certainly has its GPU.
const GPU_READY: f64 = 0.6;
/// Ask for more once this few posts are left below.
const LOW_WATER: usize = 12;
/// Posts older than this, in seconds, are replaced from the start of the feed.
const OLD: i64 = 15 * 60;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(default)]
struct Settings {
    source: Source,
    auto: bool,
    speed: usize,
    muted: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Source::X,
            auto: true,
            speed: 2,
            muted: true,
        }
    }
}

enum Msg {
    Feed(Event),
    Remote(String),
}

#[derive(Default, PartialEq, Clone)]
enum Trouble {
    #[default]
    None,
    SignedOut,
    Failed(String),
}

#[derive(Default)]
struct Feed {
    posts: Vec<Post>,
    ids: HashSet<String>,
    visible: Range<usize>,
    loading: bool,
    /// How many fetches in a row went wrong.
    fails: u32,
    /// Don't ask again before this time, after a fetch that failed.
    retry_at: f64,
    trouble: Trouble,
    /// The posts are old, so fetch from the start of the feed instead of its end.
    stale: bool,
    /// Asked for by the owner: the next batch replaces everything and shows from the top.
    restart: bool,
    /// Another account was picked, and posts of the one before may still arrive.
    switching: bool,
    /// When posts last arrived, in Unix seconds.
    fetched: i64,
}

impl Feed {
    fn cache_path(source: Source) -> std::path::PathBuf {
        crate::data_dir().join(format!("{}.json", source.slug()))
    }

    fn restore(source: Source) -> Self {
        let posts: Vec<Post> = std::fs::read(Self::cache_path(source))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let ids = posts.iter().map(|p| p.id.clone()).collect();
        Self {
            stale: !posts.is_empty(),
            posts,
            ids,
            ..Self::default()
        }
    }

    fn save(&self, source: Source) {
        let from = self.visible.start.min(self.posts.len());
        let keep = &self.posts[from..(from + 40).min(self.posts.len())];
        if let Ok(bytes) = serde_json::to_vec(keep) {
            let _ = std::fs::write(Self::cache_path(source), bytes);
        }
    }

    fn add(&mut self, posts: Vec<Post>) {
        for post in posts {
            if self.ids.insert(post.id.clone()) {
                self.posts.push(post);
            }
        }
    }
}

/// A scroll on its way. It moves in whole pixels only: then the screen can shift what it already
/// drew, while any fraction means drawing all of it again, too slow for 120 Hz on this GPU.
#[derive(Default)]
struct Glide {
    /// Pixels still to go.
    left: f64,
    speed: f64,
    /// Part of a pixel owed to the next frame.
    carry: f64,
}

impl Glide {
    fn push(&mut self, by: f64) {
        if self.left == 0.0 {
            // Leaves at speed instead of easing in, so it answers the tap on the first frame.
            self.speed = by * PULL * 0.7;
        }
        self.left += by;
    }

    /// The whole pixels to move this frame.
    fn step(&mut self, dt: f64) -> f64 {
        // An exact critically damped spring, so a late frame lands where it should.
        let pulled = self.speed - PULL * self.left;
        let decay = (-PULL * dt).exp();
        let left = (self.left - pulled * dt) * decay;
        self.speed = (self.speed - PULL * pulled * dt) * decay;
        let mut moved = self.left - left;
        self.left = left;
        if left.abs() < 0.5 && self.speed.abs() < 60.0 {
            moved += left;
            (self.left, self.speed) = (0.0, 0.0);
        }
        self.whole(moved)
    }

    fn whole(&mut self, moved: f64) -> f64 {
        self.carry += moved;
        let whole = self.carry.round();
        self.carry -= whole;
        whole
    }
}

/// One post's photos and videos, full screen over the feed.
struct Viewer {
    id: String,
    media: Vec<Media>,
    at: usize,
}

impl Viewer {
    /// The name its video's player goes by. The first video carries on from the feed's own.
    fn player(&self) -> String {
        match self.at {
            0 => self.id.clone(),
            at => format!("{}/{at}", self.id),
        }
    }
}

pub struct Doom {
    set: Settings,
    viewer: Option<Viewer>,
    accounts: Vec<Account>,
    /// Instagram authors marked Not interested.
    hidden: HashSet<String>,
    feeds: [Feed; 2],
    paused: bool,
    /// Out of sight but ready: nothing moves or plays.
    parked: Arc<AtomicBool>,
    engine: Option<Handle>,
    inbox: Option<Receiver<Msg>>,
    status: Arc<Mutex<String>>,
    images: Option<ImageCache>,
    /// Decoded photos near the viewport. Dropping one frees its GPU memory.
    held: RefCell<HashMap<String, Image>>,
    /// Photos just below, kept on the GPU. Copying one there takes 40 ms, far too long to leave
    /// until it scrolls into view.
    warm: Vec<String>,
    players: HashMap<String, Player>,
    active: Option<String>,
    active_since: f64,
    /// Where each mounted post's media is drawn, written by the renderer.
    rects: RefCell<HashMap<String, Live<[f32; 4]>>>,
    pos: Rc<Cell<([f32; 2], f32)>>,
    waker: Option<Waker>,
    glide: Glide,
    clock: f64,
    published: f64,
    /// What was last pressed, shown large for a moment, and when. The number tells two apart.
    flash: Option<(Act, f64, u32)>,
    /// Why the last press didn't work, for the phone to show.
    note: String,
    now: i64,
}

fn hidden_path() -> std::path::PathBuf {
    crate::data_dir().join("hidden.json")
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Doom {
    fn new(parked: bool) -> Self {
        let _ = std::fs::create_dir_all(crate::data_dir());
        let set = std::fs::read(crate::data_dir().join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            set,
            viewer: None,
            accounts: accounts::load(),
            hidden: std::fs::read(hidden_path())
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            feeds: Source::ALL.map(Feed::restore),
            paused: false,
            parked: Arc::new(AtomicBool::new(parked)),
            engine: None,
            inbox: None,
            status: Arc::default(),
            images: None,
            held: RefCell::default(),
            warm: Vec::new(),
            players: HashMap::new(),
            active: None,
            active_since: 0.0,
            rects: RefCell::default(),
            pos: Rc::new(Cell::new(([0.0; 2], 1920.0))),
            waker: None,
            glide: Glide::default(),
            clock: 0.0,
            published: 0.0,
            flash: None,
            note: String::new(),
            now: unix_now(),
        }
    }

    fn feed(&self) -> &Feed {
        &self.feeds[self.set.source.index()]
    }

    fn feed_mut(&mut self) -> &mut Feed {
        &mut self.feeds[self.set.source.index()]
    }

    fn still(&self) -> bool {
        self.paused || self.parked.load(Ordering::Relaxed)
    }

    fn page_height(&self) -> f32 {
        self.pos.get().1.max(1.0)
    }

    fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec(&self.set) {
            let _ = std::fs::write(crate::data_dir().join("settings.json"), bytes);
        }
    }

    /// Saves where each feed was left, so the next start has posts at once.
    fn save_feeds(&self) {
        for source in Source::ALL {
            let feed = &self.feeds[source.index()];
            if !feed.posts.is_empty() {
                feed.save(source);
            }
        }
    }

    fn step(&mut self, pages: f32) {
        let (offset, height) = (self.pos.get().0[0], self.page_height());
        let going_to = offset + self.glide.left as f32;
        let y = match self.set.source {
            Source::X => going_to + pages * height * 0.8,
            Source::Instagram => ((going_to / height).round() + pages) * height,
        };
        self.glide.push(f64::from(y.max(0.0) - going_to));
    }

    fn switch(&mut self, source: Source, tx: &mut Tx) {
        if source == self.set.source {
            return;
        }
        self.set.source = source;
        self.viewer = None;
        self.glide = Glide::default();
        // Stopping a video takes a moment; don't hold up the next frame for it.
        let players = std::mem::take(&mut self.players);
        std::thread::spawn(move || drop(players));
        self.active = None;
        self.rects.borrow_mut().clear();
        tx.instant();
        self.retry();
        let feed = self.feed();
        match feed.posts.get(feed.visible.start) {
            Some(post) => tx.scroll_key_to(post.id.clone(), 0.0),
            None => tx.scroll_to_instant(FEED, 0.0, 0.0),
        }
        self.request();
    }

    /// Looks again whether the feed coming on screen has been signed in to.
    fn retry(&mut self) {
        let clock = self.clock;
        let feed = self.feed_mut();
        if feed.trouble == Trouble::SignedOut {
            feed.retry_at = clock;
        }
    }

    /// Fetches for the feed on screen when it is old or running low. Never for the other one or
    /// while parked: these are the owner's own accounts, so they only load what someone is there to
    /// see. Saved posts make opening and switching instant anyway.
    fn request(&mut self) {
        if self.parked.load(Ordering::Relaxed) {
            return;
        }
        let (source, clock) = (self.set.source, self.clock);
        let Some(engine) = &self.engine else { return };
        let feed = &mut self.feeds[source.index()];
        feed.stale |= unix_now() - feed.fetched > OLD;
        let low = feed.visible.end + LOW_WATER >= feed.posts.len();
        if (feed.stale || low) && !feed.loading && clock >= feed.retry_at {
            feed.loading = true;
            engine.send(if feed.stale {
                Cmd::Refresh(source)
            } else {
                Cmd::More(source)
            });
        }
    }

    /// Runs one command from a key, the phone or `doom COMMAND`.
    pub fn command(&mut self, command: &str, tx: &mut Tx) {
        match command {
            "x" => self.switch(Source::X, tx),
            "ig" => self.switch(Source::Instagram, tx),
            "switch" => self.switch(
                if self.set.source == Source::X {
                    Source::Instagram
                } else {
                    Source::X
                },
                tx,
            ),
            "next" => self.turn(1, tx),
            "prev" => self.turn(-1, tx),
            "view" => self.view(None),
            "accounts" => self.reload_accounts(tx),
            "auto" => {
                self.set.auto = !self.set.auto;
                self.active_since = self.clock;
            }
            "faster" => self.set.speed = (self.set.speed + 1).min(SPEEDS.len() - 1),
            "slower" => self.set.speed = self.set.speed.saturating_sub(1),
            "pause" => self.paused = !self.paused,
            "mute" => self.set.muted = !self.set.muted,
            "refresh" => {
                let clock = self.clock;
                let feed = self.feed_mut();
                (feed.stale, feed.loading, feed.retry_at) = (true, false, clock);
                (feed.trouble, feed.restart) = (Trouble::None, true);
                self.request();
            }
            "quit" => {
                if !self.parked.swap(true, Ordering::Relaxed) {
                    stage::hide();
                }
                self.save_feeds();
            }
            "exit" => {
                if !self.parked.load(Ordering::Relaxed) {
                    stage::hide();
                }
                self.save();
                self.save_feeds();
                tx.quit();
            }
            // The listener has already shown the window.
            "open" => {
                self.active_since = self.clock;
                self.retry();
            }
            "status" => return,
            other => {
                if let Some(dy) = other
                    .strip_prefix("by-")
                    .and_then(|n| n.parse::<f32>().ok())
                {
                    if self.viewer.is_some() {
                        return;
                    }
                    // The finger's moves arrive in bursts; the glide joins them up.
                    self.glide.push(f64::from(dy.clamp(-4000.0, 4000.0)));
                } else if let Some(id) = other.strip_prefix("view:") {
                    self.view(Some(id));
                } else if let Some((source, dir)) = other
                    .strip_prefix("use:")
                    .and_then(|rest| rest.split_once(':'))
                    && let Some(source) = Source::from_slug(source)
                {
                    accounts::change(|list| accounts::choose(list, source, dir));
                    self.reload_accounts(tx);
                    self.publish();
                } else if let Some((source, dir)) = other
                    .strip_prefix("signout:")
                    .and_then(|rest| rest.split_once(':'))
                    && let Some(source) = Source::from_slug(source)
                {
                    if let Some(engine) = &self.engine {
                        engine.send(Cmd::SignOut(source, dir.to_owned()));
                    }
                } else if let Some((act, id)) = other.split_once(':')
                    && let Some(act) = Act::parse(act)
                {
                    self.press(act, id);
                    self.publish();
                }
                return;
            }
        }
        self.save();
    }

    /// The next page of the feed, or the next photo of the post that is open. Going past the last
    /// one closes it.
    fn turn(&mut self, by: isize, tx: &mut Tx) {
        let Some(viewer) = &mut self.viewer else {
            return self.step(by as f32);
        };
        match viewer.at.checked_add_signed(by) {
            Some(at) if at < viewer.media.len() => viewer.at = at,
            _ => self.viewer = None,
        }
        tx.instant();
    }

    /// Opens what is in a post, the current one if not named, or closes it again.
    fn view(&mut self, id: Option<&str>) {
        if self.viewer.take().is_some() {
            return;
        }
        self.glide = Glide::default();
        let named = id.map(|id| self.feed().posts.iter().find(|p| p.id == id));
        self.viewer = named.unwrap_or_else(|| self.current()).and_then(|post| {
            let media = viewable(post);
            (!media.is_empty()).then(|| Viewer {
                id: post.id.clone(),
                media: media.to_vec(),
                at: 0,
            })
        });
    }

    /// Reads the accounts again and starts over on each site that now has another one.
    fn reload_accounts(&mut self, tx: &mut Tx) {
        let before = std::mem::replace(&mut self.accounts, accounts::load());
        for source in Source::ALL {
            let on = |list: &[Account]| {
                let mut list = list.iter();
                list.find(|a| a.source == source && a.on).map(|a| a.dir.clone())
            };
            if on(&before) == on(&self.accounts) {
                continue;
            }
            let _ = std::fs::remove_file(Feed::cache_path(source));
            self.feeds[source.index()] = Feed {
                loading: true,
                switching: true,
                stale: true,
                ..Feed::default()
            };
            if source == self.set.source {
                self.viewer = None;
                self.glide = Glide::default();
                tx.scroll_to_instant(FEED, 0.0, 0.0);
            }
            if let Some(engine) = &self.engine {
                engine.send(Cmd::Switched(source));
            }
        }
    }

    /// Likes, follows or saves a post, or takes that back. Only ever from the owner's own tap.
    /// Shows at once, and is undone if the site doesn't take it.
    fn press(&mut self, act: Act, id: &str) {
        let source = self.set.source;
        let Some(post) = self.feed_mut().posts.iter_mut().find(|p| p.id == id) else {
            return;
        };
        let rating = matches!(act, Act::Interested | Act::NotInterested);
        if rating && source == Source::X {
            return;
        }
        let press = Press {
            source,
            id: id.to_owned(),
            handle: post.handle.clone(),
            act,
            on: !*act.flag(post),
        };
        // The two ratings exclude each other.
        let other = match act {
            Act::Interested if post.disliked => Some(Act::NotInterested),
            Act::NotInterested if post.saved => Some(Act::Interested),
            _ => None,
        };
        self.note.clear();
        if let Some(act) = other {
            self.carry_out(Press {
                act,
                on: false,
                ..press.clone()
            });
        }
        if press.on {
            let n = self.flash.as_ref().map_or(0, |f| f.2 + 1);
            self.flash = Some((act, self.clock, n));
        }
        let leave = act == Act::NotInterested && press.on;
        self.carry_out(press);
        if leave {
            self.step(1.0);
        }
    }

    fn carry_out(&mut self, press: Press) {
        self.mark(&press, press.on);
        if press.act == Act::NotInterested {
            self.hide(&press);
            if !press.on {
                // Nothing to take back on the website.
                return;
            }
        }
        if let Some(engine) = &self.engine {
            engine.send(Cmd::Act(press));
        }
    }

    /// Takes an author's posts out from here on, or lets new ones in again.
    fn hide(&mut self, press: &Press) {
        if press.on {
            self.hidden.insert(press.handle.clone());
            let feed = &mut self.feeds[press.source.index()];
            if let Some(at) = feed.posts.iter().position(|p| p.id == press.id) {
                let mut i = 0;
                feed.posts.retain(|p| {
                    i += 1;
                    i <= at + 1 || p.handle != press.handle
                });
            }
        } else {
            self.hidden.remove(&press.handle);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.hidden) {
            let _ = std::fs::write(hidden_path(), bytes);
        }
    }

    fn mark(&mut self, press: &Press, on: bool) {
        for post in &mut self.feeds[press.source.index()].posts {
            let same = match press.act {
                Act::Follow => post.handle == press.handle,
                _ => post.id == press.id,
            };
            if same {
                *press.act.flag(post) = on;
            }
        }
    }

    /// The post the owner is looking at.
    fn current(&self) -> Option<&Post> {
        let feed = self.feed();
        if let Some(viewer) = &self.viewer {
            return feed.posts.iter().find(|p| p.id == viewer.id);
        }
        let active = self.active.as_ref();
        feed.posts
            .iter()
            .find(|p| Some(&p.id) == active)
            .or_else(|| {
                feed.posts
                    .get(feed.visible.start.midpoint(feed.visible.end))
            })
            .or_else(|| feed.posts.get(feed.visible.start))
    }

    fn publish(&self) {
        let post = self.current().map(|p| {
            serde_json::json!({
                "id": p.id, "author": p.author, "handle": p.handle,
                "text": p.text.chars().take(280).collect::<String>(), "likes": p.likes,
                "media": viewable(p).len(), "reposted": p.reposted,
                "liked": p.liked, "following": p.following, "interested": p.saved, "disliked": p.disliked,
            })
        });
        let status = serde_json::json!({
            "open": !self.parked.load(Ordering::Relaxed), "source": self.set.source.slug(), "auto": self.set.auto, "muted": self.set.muted,
            "paused": self.paused, "speed": self.set.speed + 1, "posts": self.feed().posts.len(),
            "at": self.feed().visible.start, "loading": self.feed().loading, "refreshing": self.feed().restart,
            "playing": self.active.as_ref().and_then(|id| self.players.get(id)).map(|p| format!("{:?}", p.state())),
            "post": post, "note": self.note,
            "viewing": self.viewer.as_ref().map_or(0, |v| v.at + 1),
            "accounts": self.accounts.iter().map(|a| serde_json::json!({
                "source": a.source.slug(), "dir": a.dir, "name": a.name(), "on": a.on,
            })).collect::<Vec<_>>(),
            "signed_out": self.feed().trouble == Trouble::SignedOut,
        });
        *self.status.lock().unwrap() = status.to_string();
    }

    fn receive(&mut self, event: Event, tx: &mut Tx) {
        let clock = self.clock;
        let current = self.set.source;
        match event {
            Event::Posts { source, .. } if self.feeds[source.index()].switching => {}
            Event::Posts {
                source,
                mut posts,
                fresh,
            } => {
                if source == Source::Instagram {
                    posts.retain(|p| !self.hidden.contains(&p.handle));
                }
                let feed = &mut self.feeds[source.index()];
                (feed.loading, feed.trouble, feed.fails) = (false, Trouble::None, 0);
                if fresh && feed.stale {
                    // Posts on screen stay put and the new ones follow. Out of sight, start over.
                    let on_screen = source == current && !self.parked.load(Ordering::Relaxed);
                    let keep = if on_screen && !feed.restart {
                        feed.visible.end
                    } else {
                        feed.visible = 0..0;
                        if source == current {
                            tx.scroll_to_instant(FEED, 0.0, 0.0);
                        }
                        0
                    };
                    feed.posts.truncate(keep);
                    feed.ids = feed.posts.iter().map(|p| p.id.clone()).collect();
                    feed.restart = false;
                }
                feed.stale = false;
                feed.fetched = unix_now();
                let before = feed.posts.len();
                feed.add(posts);
                if feed.posts.len() == before {
                    feed.retry_at = clock + 5.0;
                }
            }
            Event::Dropped(source) => {
                let feed = &mut self.feeds[source.index()];
                (feed.loading, feed.switching) = (false, false);
            }
            Event::Accounts => self.reload_accounts(tx),
            Event::SignedOut(source) => {
                let feed = &mut self.feeds[source.index()];
                feed.restart = false;
                (feed.loading, feed.retry_at, feed.trouble) =
                    (false, f64::INFINITY, Trouble::SignedOut);
            }
            Event::Failed(source, why) => {
                let feed = &mut self.feeds[source.index()];
                feed.restart = false;
                // 20 s, then twice as long each time, up to 20 min.
                let wait = 20.0 * f64::from(1 << feed.fails.min(6));
                feed.fails += 1;
                (feed.loading, feed.retry_at, feed.trouble) =
                    (false, clock + wait, Trouble::Failed(why));
            }
            Event::Blocked(source) => {
                let feed = &mut self.feeds[source.index()];
                feed.restart = false;
                self.note = format!("{} wants you to check the account", source.name());
                (feed.loading, feed.retry_at, feed.trouble) =
                    (false, f64::INFINITY, Trouble::Failed(self.note.clone()));
            }
            Event::Refused(press, why) => {
                // That one still works here, whatever the website says.
                if press.act != Act::NotInterested {
                    self.mark(&press, !press.on);
                }
                self.note = why;
            }
        }
    }

    /// Picks the photos to have ready on the GPU, only while the feed is at rest.
    fn warm_up(&mut self) -> bool {
        let gliding = self.glide.left != 0.0;
        if gliding {
            return false;
        }
        let feed = self.feed();
        let next = feed.visible.end..(feed.visible.end + 2).min(feed.posts.len());
        let other = &self.feeds[1 - self.set.source.index()];
        let posts = feed.posts.get(next).unwrap_or_default().iter();
        let warm: Vec<String> = posts
            .chain(other.posts.get(other.visible.start))
            .flat_map(|p| {
                std::iter::once(&p.avatar).chain(p.media.iter().take(4).map(|m| &m.image))
            })
            .cloned()
            .collect();
        let changed = warm != self.warm;
        self.warm = warm;
        changed
    }

    /// The video nearest the middle of the screen plays; the next one down is loaded ready.
    fn direct_videos(&mut self) -> bool {
        if self.viewer.is_some() {
            return self.direct_viewer();
        }
        let height = self.page_height();
        let feed = self.feed();
        let shown = feed.visible.start..feed.visible.end.min(feed.posts.len());
        let rects = self.rects.borrow();
        let active = feed.posts[shown.clone()]
            .iter()
            .filter_map(|post| {
                let (_, video) = main_video(post)?;
                let [_, y, _, h] = rects.get(&post.id)?.get();
                let (top, bottom) = (y.max(0.0), (y + h).min(height));
                // Half of it, or half the screen, has to be in view.
                (bottom - top > (h * 0.5).min(height * 0.5) && h > 0.0).then(|| {
                    (
                        (y + h / 2.0 - height / 2.0).abs(),
                        post.id.clone(),
                        video.to_owned(),
                    )
                })
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        drop(rects);

        let after = match &active {
            Some((_, id, _)) => feed
                .posts
                .iter()
                .position(|p| p.id == *id)
                .map_or(shown.start, |i| i + 1),
            None => shown.start,
        };
        let upcoming = feed.posts[after..(after + 4).min(feed.posts.len())]
            .iter()
            .find_map(|p| Some((p.id.clone(), main_video(p)?.1.to_owned())));

        let mut changed = false;
        let keep = [
            active.as_ref().map(|(_, id, _)| id),
            upcoming.as_ref().map(|(id, _)| id),
        ];
        // Starting or stopping a player takes tens of milliseconds, so not while the feed moves.
        let settled = self.glide.left.abs() < 4.0;
        if settled {
            let done: Vec<Player> = self
                .players
                .extract_if(|id, _| !keep.contains(&Some(id)))
                .map(|(_, player)| player)
                .collect();
            if !done.is_empty() {
                changed = true;
                std::thread::spawn(move || drop(done));
            }
        }
        let wanted = active
            .iter()
            .map(|(_, id, url)| (id, url))
            .chain(upcoming.iter().map(|(id, url)| (id, url)));
        // The first ones also wait for the window's GPU, without which their frames are copied by
        // the processor.
        let settled = settled && self.clock > GPU_READY;
        for (id, url) in wanted {
            if settled && !self.players.contains_key(id) {
                let player = Player::new(url.as_str().into());
                player.set_muted(self.set.muted);
                if let Some(waker) = &self.waker {
                    player.set_waker(waker.clone());
                }
                player.preload();
                self.players.insert(id.clone(), player);
                changed = true;
            }
        }

        let active = active.map(|(_, id, _)| id).or_else(|| {
            // On Instagram a photo also takes its turn.
            let middle = (self.pos.get().0[0] / height).round() as usize;
            (self.set.source == Source::Instagram)
                .then(|| self.feed().posts.get(middle).map(|p| p.id.clone()))
                .flatten()
        });
        if active != self.active {
            self.active = active;
            self.active_since = self.clock;
        }
        let advancing = self.set.auto && self.set.source == Source::Instagram;
        // Mid-flight the GPU has a screenful to move; videos rest until the page has all but landed.
        let flying = self.glide.left.abs() > f64::from(height) * 0.12;
        for (id, player) in &self.players {
            let on = self.active.as_ref() == Some(id) && !self.still() && !flying;
            if player.muted() != self.set.muted {
                player.set_muted(self.set.muted);
            }
            if player.looping() == advancing {
                player.set_looping(!advancing);
            }
            let ended = matches!(player.state(), PlayerState::Ended);
            if on != player.is_playing() && !(on && ended && advancing) {
                if on { player.play() } else { player.pause() }
            }
        }
        changed
    }

    /// Plays the open photo or video alone.
    fn direct_viewer(&mut self) -> bool {
        let Some(viewer) = &self.viewer else {
            return false;
        };
        let name = viewer.player();
        let mut changed = false;
        if let Some(url) = &viewer.media[viewer.at].video
            && !self.players.contains_key(&name)
        {
            let player = Player::new(url.as_str().into());
            if let Some(waker) = &self.waker {
                player.set_waker(waker.clone());
            }
            let others = self
                .players
                .extract_if(|id, _| *id != viewer.id)
                .collect::<Vec<_>>();
            std::thread::spawn(move || drop(others));
            self.players.insert(name.clone(), player);
            changed = true;
        }
        let playing = !self.still();
        for (id, player) in &self.players {
            let on = *id == name && playing;
            player.set_muted(self.set.muted);
            player.set_looping(true);
            if on != player.is_playing() {
                if on { player.play() } else { player.pause() }
            }
        }
        self.active_since = self.clock;
        changed
    }

    /// Moves the feed, by request or by itself. Returns whether it needs the next frame too.
    fn scroll(&mut self, dt: f64, tx: &mut Tx) -> bool {
        if self.glide.left != 0.0 {
            let by = self.glide.step(dt);
            if by != 0.0 {
                tx.scroll_by_f64(FEED, None, Some(by));
            }
            return true;
        }
        let resting = self.still() || self.viewer.is_some();
        if !self.set.auto || resting || self.feed().posts.is_empty() {
            return false;
        }
        match self.set.source {
            Source::X => {
                // Ease off while a video is playing in the middle.
                let watching = self
                    .active
                    .as_ref()
                    .and_then(|id| self.players.get(id))
                    .is_some_and(Player::is_playing);
                let speed = SPEEDS[self.set.speed.min(SPEEDS.len() - 1)]
                    * if watching { 0.45 } else { 1.0 };
                let by = self.glide.whole(f64::from(speed) * dt);
                if by != 0.0 {
                    tx.scroll_by_f64(FEED, None, Some(by));
                }
                true
            }
            Source::Instagram => {
                let Some(id) = &self.active else { return false };
                let done = match self.players.get(id).map(Player::state) {
                    Some(PlayerState::Ended) => true,
                    Some(PlayerState::Failed(_)) | None => {
                        self.clock - self.active_since > PHOTO_SECS
                    }
                    Some(_) => false,
                };
                if done && self.clock - self.active_since > 1.0 {
                    self.active_since = self.clock;
                    self.step(1.0);
                }
                self.glide.left != 0.0
            }
        }
    }

    fn image(&self, url: &str) -> Option<Image> {
        if url.is_empty() {
            return None;
        }
        if let Some(image) = self.held.borrow().get(url) {
            return Some(image.clone());
        }
        let owned = url.to_owned();
        let image = self
            .images
            .as_ref()?
            .fetch_keyed(key(url), move |max| download(&owned, max));
        self.held.borrow_mut().insert(url.to_owned(), image.clone());
        Some(image)
    }

    /// Starts the photos just ahead and drops those far away. The other feed keeps the ones it
    /// would show first, so switching to it has them ready.
    fn hold_images(&self) {
        let mut urls = HashSet::new();
        for source in Source::ALL {
            let feed = &self.feeds[source.index()];
            let (before, after) = if source == self.set.source {
                (2, 6)
            } else {
                (0, 1)
            };
            let near = feed.visible.start.saturating_sub(before)
                ..(feed.visible.end + after).min(feed.posts.len());
            for post in feed.posts.get(near).unwrap_or_default() {
                for p in [Some(post), post.quote.as_deref()].into_iter().flatten() {
                    urls.insert(p.avatar.as_str());
                    urls.extend(p.media.iter().map(|m| m.image.as_str()));
                }
            }
        }
        self.held
            .borrow_mut()
            .retain(|url, _| urls.contains(url.as_str()));
        for url in urls {
            self.image(url);
        }
    }
}

/// What opens from a post: its own photos and videos, or those of the post it quotes.
fn viewable(post: &Post) -> &[Media] {
    match &post.quote {
        Some(quote) if post.media.is_empty() => &quote.media,
        _ => &post.media,
    }
}

fn main_video(post: &Post) -> Option<(&Media, &str)> {
    let media = post.media.first()?;
    Some((media, media.video.as_deref()?))
}

/// A cache key from two independent hashes of the address.
fn key(url: &str) -> rune::ImageId {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut id = [0; 32];
    for (i, part) in id.chunks_exact_mut(8).enumerate() {
        let mut hasher = DefaultHasher::new();
        (i, url).hash(&mut hasher);
        part.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    id
}

fn download(url: &str, max: usize) -> Result<Arc<[u8]>, rune::ImageError> {
    let fail = |e: String| rune::ImageError(e);
    if url.starts_with('/') {
        return std::fs::read(url)
            .map(Into::into)
            .map_err(|e| fail(e.to_string()));
    }
    let saved = photo_dir().join(
        key(url)
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    );
    if let Ok(bytes) = std::fs::read(&saved) {
        return Ok(bytes.into());
    }
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into()
    });
    let mut response = agent.get(url).call().map_err(|e| fail(e.to_string()))?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(max as u64)
        .read_to_vec()
        .map_err(|e| fail(e.to_string()))?;
    // Renamed into place so a crash can't leave half a photo behind.
    let partial = saved.with_extension("part");
    if std::fs::write(&partial, &bytes).is_ok() {
        let _ = std::fs::rename(&partial, &saved);
    }
    Ok(bytes.into())
}

fn photo_dir() -> std::path::PathBuf {
    crate::data_dir().join("photos")
}

/// Keeps the newest 150 MB of downloaded photos.
fn prune_photos() {
    let _ = std::fs::create_dir_all(photo_dir());
    let Ok(dir) = std::fs::read_dir(photo_dir()) else {
        return;
    };
    let mut files: Vec<_> = dir
        .flatten()
        .filter_map(|f| {
            f.metadata()
                .ok()
                .map(|m| (m.modified().ok(), m.len(), f.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0;
    for (_, size, path) in files {
        total += size;
        if total > 150 << 20 {
            let _ = std::fs::remove_file(path);
        }
    }
}

// ---- Drawing ----

fn white() -> Color {
    Color::srgb(0xf2f2f2)
}
fn dim() -> Color {
    Color::srgb(0x8b8f94)
}

/// Secondary text over video.
fn pale() -> Color {
    Color::srgb(0xd0d3d6)
}

fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}K", n as f64 / 1e3),
        10_000..1_000_000 => format!("{}K", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn ago(now: i64, at: i64) -> String {
    match (now - at).max(0) {
        s if s < 60 => "now".to_owned(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

fn photo(s: &Doom, url: &str) -> El {
    let el = el().fill(Color::srgb(0x16181b));
    match s.image(url) {
        Some(image) => el.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => el,
    }
}

fn avatar(s: &Doom, url: &str, size: f32) -> El {
    photo(s, url).size(size, size).radius(size / 2.0)
}

/// A photo, or a poster with its video over it once there is a player.
fn moving(s: &Doom, post: &Post, media: &Media, w: f32, h: f32) -> El {
    let rect = s
        .rects
        .borrow_mut()
        .entry(post.id.clone())
        .or_insert_with(|| Live::new([0.0; 4]))
        .clone();
    let mut base = photo(s, &media.image).size(w, h).drawn_rect_into(&rect);
    if s.viewer.is_none()
        && let Some(player) = s.players.get(&post.id)
    {
        base = base.child(
            el().key("video")
                .size(w, h)
                .absolute(0.0, 0.0)
                .video(player, SurfaceFit::Fill),
        );
    }
    base
}

fn x_media(s: &Doom, post: &Post, width: f32) -> Option<El> {
    let first = post.media.first()?;
    if post.media.len() == 1 || first.video.is_some() {
        let h = (width * first.h / first.w.max(1.0)).clamp(200.0, MAX_MEDIA);
        return Some(moving(s, post, first, width, h));
    }
    let cell = (width - 4.0) / 2.0;
    let tall = if post.media.len() == 2 {
        cell * 1.25
    } else {
        cell * 0.8
    };
    let mut grid = col().gap(4.0);
    for pair in post.media.chunks(2) {
        let w = if pair.len() == 1 { width } else { cell };
        grid = grid.child(
            row()
                .gap(4.0)
                .children(pair.iter().map(|m| photo(s, &m.image).size(w, tall))),
        );
    }
    Some(grid)
}

fn colour(act: Act) -> Color {
    Color::srgb(match act {
        Act::Like => 0xff3b5f,
        Act::Repost => 0x32d583,
        Act::Follow => 0x5eb0ff,
        Act::Interested => 0xb48cff,
        Act::NotInterested => 0xffa23a,
    })
}

/// Everything the owner did to a post, each in a pill of its own colour.
fn badges(post: &Post) -> Option<El> {
    let all = [
        (post.liked, Act::Like, "Liked"),
        (post.reposted, Act::Repost, "Reposted"),
        (post.following, Act::Follow, "Following"),
        (post.saved, Act::Interested, "Interested"),
        (post.disliked, Act::NotInterested, "Not interested"),
    ];
    let pills: Vec<El> = all
        .into_iter()
        .filter(|(on, ..)| *on)
        .map(|(_, act, word)| {
            let ink = if act == Act::Like {
                white()
            } else {
                Color::srgb(0)
            };
            row()
                .key(word)
                .h(52.0)
                .px(20.0)
                .gap(10.0)
                .items_center()
                .radius(26.0)
                .fill(colour(act))
                .child(icon(sign(act), 24.0).color(ink))
                .child(text(word).font(TextStyle::new(24.0, 650.0)).color(ink))
        })
        .collect();
    (!pills.is_empty()).then(|| row().gap(12.0).children(pills))
}

fn sign(act: Act) -> &'static rune::Icon {
    match act {
        Act::Like => &icons::HEART_ON,
        Act::Repost => &icons::REPOST,
        Act::Follow => &icons::FOLLOWING,
        Act::Interested => &icons::THUMB_UP_ON,
        Act::NotInterested => &icons::THUMB_DOWN_ON,
    }
}

fn byline(s: &Doom, post: &Post, size: f32, soft: Color) -> El {
    row()
        .gap(10.0)
        .items_center()
        .shrink()
        .child(
            text(post.author.as_str())
                .font(TextStyle::new(size, 650.0))
                .color(white())
                .truncate(),
        )
        .child(
            text(format!("@{} · {}", post.handle, ago(s.now, post.at)))
                .font(TextStyle::new(size * 0.88, 400.0))
                .color(soft)
                .truncate(),
        )
}

fn x_post(s: &Doom, post: &Post, width: f32) -> El {
    let inner = width - PAD * 2.0;
    let body = TextStyle::new(33.0, 400.0).lh(44.0);
    let mut card = col().w(width).py(30.0).gap(20.0);
    if let Some(who) = &post.reposted_by {
        let label = text(format!("{who} reposted"))
            .font(TextStyle::new(23.0, 500.0))
            .color(dim());
        card = card.child(el().px(PAD).child(label));
    }
    card = card.child(
        row()
            .px(PAD)
            .w(width)
            .gap(18.0)
            .items_center()
            .child(avatar(s, &post.avatar, 64.0))
            // The name gives way to the badges, so a press never moves the post.
            .child(byline(s, post, 29.0, dim()).grow(1.0))
            .children(badges(post)),
    );
    if !post.text.is_empty() {
        card = card.child(
            el().px(PAD).child(
                text(post.text.as_str())
                    .font(body)
                    .color(white())
                    .w(inner)
                    .wrap(),
            ),
        );
    }
    if let Some(media) = x_media(s, post, width) {
        card = card.child(media);
    }
    if let Some(quote) = &post.quote {
        let mut inside = col()
            .w(inner)
            .radius(22.0)
            .border(1.0, Color::srgb(0x2f3336))
            .clip_rounded(22.0)
            .child(
                col()
                    .padding(24.0)
                    .gap(14.0)
                    .child(
                        row()
                            .gap(12.0)
                            .items_center()
                            .child(avatar(s, &quote.avatar, 40.0))
                            .child(byline(s, quote, 25.0, dim())),
                    )
                    .child(
                        text(quote.text.as_str())
                            .font(TextStyle::new(28.0, 400.0).lh(38.0))
                            .color(white())
                            .w(inner - 48.0)
                            .wrap()
                            .max_lines(8),
                    ),
            );
        if let Some(m) = quote.media.first() {
            inside = inside.child(
                photo(s, &m.image).size(inner, (inner * m.h / m.w.max(1.0)).clamp(200.0, 700.0)),
            );
        }
        card = card.child(el().px(PAD).child(inside));
    }
    let stat = |n: u64, what: &str| {
        text(format!("{} {what}", count(n)))
            .font(TextStyle::new(23.0, 500.0))
            .color(dim())
    };
    card.child(
        row()
            .px(PAD)
            .gap(34.0)
            .child(stat(post.likes, "likes"))
            .child(stat(post.replies, "replies"))
            .child(stat(post.reposts, "reposts"))
            .child(stat(post.views, "views")),
    )
    .child(el().w(width).h(1.0).fill(Color::srgb(0x202327)))
}

fn reel(s: &Doom, post: &Post, width: f32, height: f32) -> El {
    let mut page = el()
        .size(width, height)
        .clip_rounded(0.0)
        .fill(Color::srgb(0));
    if let Some(media) = post.media.first() {
        // Reels fill the screen; anything much wider is shown whole instead of cropped.
        let h = width * media.h / media.w.max(1.0);
        let h = if h > height * 0.8 { height } else { h };
        page = page.child(moving(s, post, media, width, h).absolute(0.0, (height - h) / 2.0));
    }
    let mut caption = col()
        .w(width)
        .h(560.0)
        .absolute(0.0, height - 560.0)
        .gradient(Color::srgba(0), Color::srgba(0x0000_00d0))
        .justify_end()
        .px(PAD)
        .pb(48.0)
        .gap(18.0)
        .child(
            row()
                .gap(18.0)
                .items_center()
                .child(avatar(s, &post.avatar, 64.0))
                .child(byline(s, post, 31.0, pale())),
        );
    if !post.text.is_empty() {
        let style = TextStyle::new(28.0, 400.0).lh(38.0);
        caption = caption.child(
            text(post.text.as_str())
                .font(style)
                .color(white())
                .w(width - PAD * 2.0)
                .wrap()
                .max_lines(3),
        );
    }
    let mut stats = Vec::new();
    for (n, what) in [
        (post.likes, "likes"),
        (post.replies, "comments"),
        (post.views, "views"),
    ] {
        if n > 0 {
            stats.push(format!("{} {what}", count(n)));
        }
    }
    if post.media.len() > 1 {
        stats.push(format!("1 of {} photos", post.media.len()));
    }
    let caption = caption.children(badges(post)).child(
        text(stats.join("   "))
            .font(TextStyle::new(24.0, 500.0))
            .color(pale()),
    );
    page.child(caption)
}

/// The open photo or video, whole and as large as the screen allows.
fn viewer(s: &Doom, v: &Viewer, width: f32, height: f32) -> El {
    let media = &v.media[v.at];
    let scale = (width / media.w.max(1.0)).min(height / media.h.max(1.0));
    let (w, h) = ((media.w * scale).round(), (media.h * scale).round());
    let (x, y) = (((width - w) / 2.0).round(), ((height - h) / 2.0).round());
    let mut whole = photo(s, &media.image).size(w, h).absolute(x, y);
    if let Some(player) = s.players.get(&v.player()) {
        whole = whole.child(
            el().key("video")
                .size(w, h)
                .absolute(0.0, 0.0)
                .video(player, SurfaceFit::Fill),
        );
    }
    let page = el()
        .key("viewer")
        .size(width, height)
        .absolute(0.0, 0.0)
        .fill(Color::srgb(0))
        .child(whole);
    if v.media.len() < 2 {
        return page;
    }
    page.child(
        text(format!("{} of {}", v.at + 1, v.media.len()))
            .font(TextStyle::new(24.0, 500.0))
            .color(pale())
            .absolute(PAD, PAD),
    )
}

fn notice(s: &Doom) -> El {
    let name = s.set.source.name();
    let (title, detail) = match &s.feed().trouble {
        Trouble::SignedOut => (
            format!("Sign in to {name}"),
            "Open Accounts in the remote to sign in.".to_owned(),
        ),
        Trouble::Failed(why) => (
            format!("{name} didn't load"),
            format!("{why}. Trying again shortly."),
        ),
        Trouble::None => (format!("Loading {name}"), String::new()),
    };
    col()
        .w_full()
        .h_full()
        .center()
        .gap(18.0)
        .px(80.0)
        .child(text(title).font(TextStyle::new(44.0, 650.0)).color(white()))
        .child(
            text(detail)
                .font(TextStyle::new(28.0, 400.0))
                .color(dim())
                .wrap(),
        )
}

fn view(s: &Doom, cx: &mut Cx<Doom>) -> El {
    let (width, height) = cx.window_size();
    let source = s.set.source;
    let root = el().w_full().h_full().fill(Color::srgb(0));
    let body = if s.feed().posts.is_empty() {
        notice(s)
    } else {
        let pos = s.pos.clone();
        let estimate = if source == Source::X { 900.0 } else { height };
        let mut list = col()
            .key(source.slug())
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                s.feed().posts.len(),
                estimate,
                |s: &Doom, i| Cow::Borrowed(s.feed().posts[i].id.as_str()),
                move |s: &Doom, i| {
                    let post = &s.feed().posts[i];
                    if source == Source::X {
                        x_post(s, post, width)
                    } else {
                        reel(s, post, width, height)
                    }
                },
            );
        if source == Source::Instagram {
            list = list.virtual_row_heights(move |_: &Doom, _| height);
        }
        let list = list.on_visible_rows(|s: &mut Doom, range| {
            s.feed_mut().visible = range;
            s.hold_images();
            false
        });
        col()
            .key(FEED)
            .w_full()
            .h_full()
            .scroll(ScrollSpec::default())
            .on_scroll_offset(move |p: ScrollPos| pos.set(([p.offset[1], p.max[1]], p.viewport[1])))
            .child(list)
    };
    // Drawing a photo is what moves it to the GPU, and one pixel of it is enough.
    let warm = s.warm.iter().enumerate().map(|(i, url)| {
        photo(s, url)
            .size(1.0, 1.0)
            .absolute(i as f32, height - 1.0)
    });
    let open = s.viewer.as_ref().map(|v| viewer(s, v, width, height));
    let refreshing = (s.feed().restart && !s.feed().posts.is_empty()).then(|| {
        row()
            .key("refreshing")
            .w(width)
            .absolute(0.0, 40.0)
            .justify_center()
            .child(
                row()
                    .px(34.0)
                    .py(18.0)
                    .gap(16.0)
                    .items_center()
                    .radius(40.0)
                    .fill(Color::srgba(0x0000_00d0))
                    .child(icon(&icons::REFRESH, 28.0).color(white()))
                    .child(
                        text("Refreshing")
                            .font(TextStyle::new(28.0, 600.0))
                            .color(white()),
                    ),
            )
    });
    let pressed = s
        .flash
        .as_ref()
        .map(|(act, _, n)| burst::burst(sign(*act), colour(*act), *n, 300.0, (width, height)));
    root.child(body)
        .children(warm)
        .children(open)
        .children(refreshing)
        .children(pressed)
}

fn poll(s: &mut Doom, clock: f64, tx: &mut Tx) -> bool {
    // The first frame after a rest counts as one frame, or the scroll would start with a jump.
    let dt = clock - s.clock;
    let dt = if dt > 0.1 { 1.0 / 120.0 } else { dt.max(0.0) };
    s.clock = clock;
    let mut changed = false;
    let messages: Vec<Msg> = s.inbox.iter().flat_map(Receiver::try_iter).collect();
    for message in messages {
        changed = true;
        match message {
            Msg::Feed(event) => s.receive(event, tx),
            Msg::Remote(command) => s.command(&command, tx),
        }
    }
    if s.flash.as_ref().is_some_and(|f| clock - f.1 > burst::LASTS) {
        s.flash = None;
        changed = true;
    }
    s.request();
    changed |= s.direct_videos();
    changed |= s.warm_up();
    let moving = s.scroll(dt, tx);
    if changed {
        s.now = unix_now();
    }
    if changed || clock - s.published > 0.2 {
        s.published = clock;
        s.publish();
    }
    if clock < GPU_READY {
        tx.wake_at(GPU_READY);
    } else if s.parked.load(Ordering::Relaxed) {
        // Nothing until the waker says the window is wanted again.
    } else if moving {
        tx.wake_at(clock);
    } else {
        tx.wake_after(Duration::from_millis(250));
    }
    changed
}

fn setup(s: &mut Doom, waker: Waker) {
    let (tx, rx): (Sender<Msg>, _) = channel();
    s.inbox = Some(rx);
    s.images = Some(ImageCache::new(waker.clone()));
    s.waker = Some(waker.clone());
    let (feed_tx, wake) = (tx.clone(), waker.clone());
    // Measuring runs use a fixed feed and no browser.
    if std::env::var_os("DOOM_OFFLINE").is_none() {
        let (engine, _) = engine::start(move |event| {
            let _ = feed_tx.send(Msg::Feed(event));
            wake();
        });
        s.engine = Some(engine);
    }
    let status = s.status.clone();
    let parked = s.parked.clone();
    let listening = remote::listen(move |command| {
        // Opening answers at once; other commands wait a moment so the status shows their effect.
        let changes = !matches!(command.as_str(), "status" | "open" | "quit");
        // Moved from here, not from the next frame, so opening doesn't wait for the app to wake.
        match command.as_str() {
            "open" => {
                if parked.swap(false, Ordering::Relaxed) {
                    stage::show();
                }
            }
            "quit" => {
                if !parked.swap(true, Ordering::Relaxed) {
                    stage::hide();
                }
            }
            _ => {}
        }
        // Reading the status must not wake a resting app.
        if command != "status" {
            let _ = tx.send(Msg::Remote(command));
            waker();
        }
        if changes {
            std::thread::sleep(Duration::from_millis(40));
        }
        let open = !parked.load(Ordering::Relaxed);
        status
            .lock()
            .unwrap()
            .replace(&format!("\"open\":{}", !open), &format!("\"open\":{open}"))
    });
    if let Err(e) = listening {
        eprintln!("The remote can't reach this window: {e}");
    }
}

fn on_key(s: &mut Doom, event: &KeyEvent, tx: &mut Tx) -> bool {
    let command = match &event.key {
        Key::Down | Key::PageDown => "next",
        Key::Up | Key::PageUp => "prev",
        Key::Escape if s.viewer.is_some() => "view",
        Key::Tab => "switch",
        Key::Right => "faster",
        Key::Left => "slower",
        Key::Escape => "quit",
        Key::Text(t) => match t.as_str() {
            " " => "pause",
            "j" => "next",
            "k" => "prev",
            "a" => "auto",
            "m" => "mute",
            "v" => "view",
            "r" => "refresh",
            "1" => "x",
            "2" => "ig",
            "q" => "quit",
            _ => return false,
        },
        _ => return false,
    };
    s.command(command, tx);
    true
}

pub fn run(parked: bool) {
    std::thread::spawn(prune_photos);
    if !parked {
        stage::show();
    }
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::without_init("Doomscroller", (1080.0, 1920.0), view)
    };
    let app = spec
        .with_init(move || Doom::new(parked))
        .app_id("doomscroller")
        .keep_awake(true);
    crate::bench_log::attach(app).run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_lands_exactly_without_overshooting() {
        for hz in [30.0, 60.0, 120.0] {
            let mut glide = Glide::default();
            glide.push(1920.0);
            let (mut at, mut frames) = (0.0, 0.0);
            while glide.left != 0.0 {
                let by = glide.step(1.0 / hz);
                assert!(by >= 0.0 && by.fract() == 0.0);
                at += by;
                frames += 1.0;
            }
            assert_eq!(at, 1920.0);
            assert!(frames / hz < 0.6, "{frames} frames at {hz} Hz");
        }
    }
}
