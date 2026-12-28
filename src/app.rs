//! Fullscreen monitor window: virtualized X/Instagram feeds, hardware video, threads, and media viewer.

use crate::accounts::{self, Account};
use crate::engine::{self, Cmd, Event, Handle, Linked, Press};
use crate::feed::{Act, Article, Media, Poll, Post, Preview, Source};
use crate::link::Link;
use crate::remote::Board;
use crate::sound::Sound;
use crate::{burst, icons, remote, share, stage};
use rune::{
    AppSpec, Color, Cx, El, GpuBudget, GrowthSpec, Image, ImageCache, ImageLimits, Key, KeyEvent,
    Live, Player, PlayerState, ScrollPos, ScrollSpec, Spring, SurfaceFit, TextStyle, Tx, Waker,
    col, el, icon, row, text,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::time::Duration;

const FEED: &str = "feed";
const PAD: f32 = 36.0;
const MAX_MEDIA: f32 = 1350.0;
const PHOTO_SECS: f64 = 6.0;
const SPEEDS: [f32; 7] = [30.0, 50.0, 75.0, 110.0, 160.0, 230.0, 340.0];
const PULL: f64 = 26.0;
/// How closely the picture follows a finger.
const FOLLOW: f64 = 45.0;
const COAST: f64 = 3.6;
const PULLED: f32 = 420.0;
const ENOUGH: f32 = 240.0;
const VOLUME_STEP: i16 = 5;
const GPU_READY: f64 = 0.6;
const LOW_WATER: usize = 12;
const OLD: i64 = 15 * 60;
/// How long a post shared from the phone may take before the feed carries on without it.
const LINK_WAIT: f64 = 45.0;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(default)]
struct Settings {
    source: Source, auto: bool, speed: usize, muted: bool,
    /// Loads replies before they are asked for. Off, because each one is another request from the owner's account.
    ahead: bool,
}

impl Default for Settings {
    fn default() -> Self { Self { source: Source::X, auto: true, speed: 2, muted: true, ahead: true } }
}

fn listed(accounts: &[Account]) -> Vec<serde_json::Value> {
    accounts.iter().map(|a| serde_json::json!({"source": a.source.slug(), "dir": a.dir, "name": a.name(), "on": a.on})).collect()
}

enum Msg {
    Feed(Event),
    Remote(String),
    Heard,
    /// The post, the phone's name for the order, and where its chat is or why there is none.
    Shared(Source, String, String, Result<String, String>),
    WarmLoaded { other: Source, feed: Feed, seen: Seen, hidden: HashSet<String> },
}

#[derive(Default, PartialEq, Clone)]
enum Trouble { #[default] None, SignedOut, Failed(String) }

#[derive(Default)]
struct Feed {
    posts: Vec<Post>,
    ids: HashSet<String>,
    visible: Range<usize>,
    loading: bool,
    fails: u32,
    dry: u32,
    retry_at: f64,
    trouble: Trouble,
    stale: bool,
    restart: bool,
    switching: bool,
    /// The post it was last at, also while the other site shows.
    here: String,
    /// How far down the screen that post's top was when the other site took over.
    top: f32,
    fetched: i64,
    dirty: bool,
}

impl Feed {
    fn cache_path(source: Source, dir: Option<&str>) -> PathBuf {
        match dir {
            Some(d) => accounts::feed_path(source, d),
            None => crate::data_dir().join(format!("{}.json", source.slug())),
        }
    }

    fn restore(source: Source, dir: Option<&str>) -> Self {
        let legacy = crate::data_dir().join(format!("{}.json", source.slug()));
        let path = Self::cache_path(source, dir);
        let posts: Vec<Post> = std::fs::read(&path).or_else(|_| std::fs::read(&legacy)).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let ids = posts.iter().map(|p| p.id.clone()).collect();
        Self { stale: !posts.is_empty(), posts, ids, ..Self::default() }
    }

    fn save(&mut self, source: Source, dir: Option<&str>) {
        if self.posts.is_empty() || !std::mem::take(&mut self.dirty) { return; }
        let from = self.visible.start.min(self.posts.len());
        let keep = &self.posts[from..(from + 40).min(self.posts.len())];
        if let Ok(bytes) = serde_json::to_vec(keep) {
            let _ = std::fs::write(Self::cache_path(source, dir), bytes);
        }
    }

    fn at(&self) -> Option<&Post> { self.posts.iter().find(|p| p.id == self.here).or_else(|| self.posts.get(self.visible.start)) }

    /// Puts a post right after the one with the id `here`. If it was further along it moves, and if it is that one it stays.
    fn put_after(&mut self, here: Option<&str>, mut post: Post) {
        if let Some(old) = self.posts.iter().position(|p| p.id == post.id) {
            let was = self.posts.remove(old);
            (post.reposted, post.shared, post.disliked) = (post.reposted | was.reposted, was.shared, was.disliked);
            post.chat = was.chat;
            if here == Some(post.id.as_str()) {
                self.posts.insert(old, post);
                (self.visible, self.restart, self.dirty) = (old..old + 1, false, true);
                return;
            }
        }
        let at = here.and_then(|id| self.posts.iter().position(|p| p.id == id)).map_or(0, |i| i + 1);
        self.ids.insert(post.id.clone());
        self.posts.insert(at, post);
        // A refresh that is still loading keeps the list up to here.
        (self.visible, self.restart, self.dirty) = (at..at + 1, false, true);
    }

    fn add(&mut self, posts: Vec<Post>) {
        for post in posts {
            if self.ids.insert(post.id.clone()) { self.posts.push(post); self.dirty = true; }
        }
    }
}

#[derive(Default)]
struct Seen { ids: HashSet<String>, order: VecDeque<String>, changed: bool }

impl Seen {
    const MOST: usize = 5000;
    fn path() -> PathBuf { crate::data_dir().join("seen.json") }
    fn load() -> Self {
        let order: VecDeque<String> = std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { ids: order.iter().cloned().collect(), order, changed: false }
    }
    fn save(&mut self) {
        if std::mem::take(&mut self.changed) && let Ok(bytes) = serde_json::to_vec(&self.order) {
            let _ = std::fs::write(Self::path(), bytes);
        }
    }
    fn add(&mut self, id: &str) {
        if !self.ids.insert(id.to_owned()) { return; }
        self.order.push_back(id.to_owned());
        self.changed = true;
        if self.order.len() > Self::MOST && let Some(old) = self.order.pop_front() { self.ids.remove(&old); }
    }
    fn sift(&self, posts: Vec<Post>, refreshed: bool) -> Vec<Post> {
        let (old, mut new): (Vec<_>, Vec<_>) = posts.into_iter().partition(|p| self.ids.contains(&p.id));
        if refreshed && new.len() < 4 { new.extend(old); }
        new
    }
}

struct Glide {
    left: f64,
    speed: f64,
    carry: f64,
    pull: f64,
    /// The post a press is heading for, and whether its place is known yet.
    aim: Option<(usize, bool)>,
}
impl Default for Glide { fn default() -> Self { Self { left: 0.0, speed: 0.0, carry: 0.0, pull: PULL, aim: None } } }

impl Glide {
    fn push(&mut self, by: f64) {
        self.pull = PULL;
        if self.left == 0.0 { self.speed = by * PULL * 0.7; }
        self.left += by;
    }
    /// Goes along with a finger, close behind it: only as smooth as a link with gaps needs.
    fn follow(&mut self, by: f64) {
        self.pull = FOLLOW;
        if self.left == 0.0 { self.speed = by * FOLLOW * 0.7; }
        self.left += by;
    }
    fn fling(&mut self, by: f64) {
        self.left += by;
        (self.pull, self.speed) = (COAST, self.left * COAST);
    }
    fn step(&mut self, dt: f64) -> f64 {
        let pulled = self.speed - self.pull * self.left;
        let decay = (-self.pull * dt).exp();
        let left = (self.left - pulled * dt) * decay;
        self.speed = (self.speed - self.pull * pulled * dt) * decay;
        let mut moved = self.left - left;
        self.left = left;
        if left.abs() < (if self.pull == COAST { 4.0 } else { 0.5 }) && self.speed.abs() < 60.0 {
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

const THREAD_CACHE_CAP: usize = 48;

struct Thread {
    key: String,
    reel_id: Option<String>,
    posts: Vec<Post>,
    at: usize,
    reading: usize,
    moved: bool,
    visible: Range<usize>,
    loading: bool,
    trouble: String,
    /// Where the next page of comments starts.
    next: Option<String>,
    saved_y: f32,
    saved_max: f32,
}
impl Thread {
    fn slot(&self, id: &str) -> String { format!("thread/{}/{id}", self.key) }
    fn scroll_key(&self) -> String { format!("thread-scroll/{}", self.key) }
    fn is_ig(&self) -> bool { self.reel_id.is_some() }
}

struct Viewer { id: String, slot: String, media: Vec<Media>, at: usize }
impl Viewer {
    fn player(&self) -> String { if self.at == 0 { self.slot.clone() } else { format!("{}/{}", self.slot, self.at) } }
}

#[derive(Deserialize)]
struct ShareOrder {
    id: String,
    #[serde(default)] prompt: String,
    /// The phone's name for this order, given back with what became of it.
    #[serde(default)] n: String,
    #[serde(default)] pick: Option<share::Pick>,
}

fn hidden_path() -> PathBuf { crate::data_dir().join("hidden.json") }
fn unix_now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

pub struct Doom {
    set: Settings,
    viewer: Option<Viewer>,
    threads: Vec<Thread>,
    thread_cache: HashMap<String, engine::Page>,
    thread_lru: VecDeque<String>,
    prefetching: HashSet<String>,
    /// What is being looked at, and since when it counts as resting on it.
    resting: (String, f64),
    accounts: Vec<Account>,
    hidden: HashSet<String>,
    feeds: [Feed; 2],
    seen: Seen,
    paused: bool,
    parked: Arc<AtomicBool>,
    engine: Option<Handle>,
    inbox: Option<Receiver<Msg>>,
    board: Arc<Board>,
    /// Something changed that the board doesn't say yet, and the post it says is current.
    unsaid: bool,
    said: String,
    /// The last mark each phone set: it knows then that what it sent before has happened.
    marks: VecDeque<(String, u64)>,
    images: Option<ImageCache>,
    held: RefCell<HashMap<String, Image>>,
    warm: Vec<String>,
    players: HashMap<String, Player>,
    seek: Option<(f64, bool)>,
    active: Option<String>,
    active_since: f64,
    rects: RefCell<HashMap<String, Live<[f32; 4]>>>,
    cards: RefCell<HashMap<String, Live<[f32; 4]>>>,
    /// Where the feed's posts are, and which one the phone shows and acts on.
    tiles: RefCell<HashMap<String, Live<[f32; 4]>>>,
    reading: String,
    pos: Rc<Cell<([f32; 2], f32)>>,
    thread_pos: Rc<Cell<([f32; 2], f32)>>,
    outbox: Option<Sender<Msg>>,
    waker: Option<Waker>,
    glide: Glide,
    /// The place in the feed the finger holds the picture off, and when it last moved.
    leaning: Option<(f32, f64)>,
    /// Where the feed was laid out last, and how far it was moved since: `pos` only follows with the next layout.
    stepped: (f32, f64),
    moving: bool,
    /// The last link the phone sent, by its number, and the one being fetched: its number, site and when it was asked for.
    heard: u64,
    desk: share::Desk,
    /// The last order for T3 that is through: its name, whether it worked, and its chat.
    ordered: (String, bool, String),
    opening: Option<(u64, Source, f64)>,
    /// A post that was just put in, until the list has moved to it, and when that was.
    landing: Option<(String, f64)>,
    /// The last post that was put in: it stays when the account changes under it.
    guest: String,
    /// The account a shared link needs signed in, as `ig name`; the phone that shared it opens the sign-in page.
    wants: String,
    /// How far this swipe has gone through a thread, and how many posts it has moved.
    swipe: (f64, u8),
    pulled: (f32, f64),
    clock: f64,
    last_time_sec: u32,
    flash: Option<(Act, f64, u32)>,
    sound: Option<Sound>,
    volume_ends: f64,
    note: String,
    now: i64,
}

impl Doom {
    fn new(parked: bool) -> Self {
        let _ = std::fs::create_dir_all(crate::data_dir());
        let set: Settings = std::fs::read(crate::data_dir().join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let accounts = accounts::load();
        let active_dir = accounts.iter().find(|a| a.source == set.source && a.on).map(|a| a.dir.as_str());
        // Load only the active feed synchronously for < 50 ms cold start; the other feed, seen & hidden load off-thread.
        let mut feeds = [Feed::default(), Feed::default()];
        feeds[set.source.index()] = Feed::restore(set.source, active_dir);
        Self {
            set, viewer: None, threads: Vec::new(), thread_cache: HashMap::new(), thread_lru: VecDeque::new(),
            prefetching: HashSet::new(), resting: Default::default(), accounts, hidden: HashSet::new(), feeds, seen: Seen::default(),
            paused: false, parked: Arc::new(AtomicBool::new(parked)), engine: None, inbox: None,
            board: Arc::default(), unsaid: true, said: String::new(), marks: VecDeque::new(), images: None, held: RefCell::default(), warm: Vec::new(),
            players: HashMap::new(), seek: None, active: None, active_since: 0.0,
            rects: RefCell::default(), cards: RefCell::default(), tiles: RefCell::default(), reading: String::new(),
            pos: Rc::new(Cell::new(([0.0; 2], 1920.0))), thread_pos: Rc::new(Cell::new(([0.0; 2], 1920.0))),
            outbox: None, waker: None, glide: Glide::default(), leaning: None, stepped: (0.0, 0.0), moving: false, heard: 0, desk: share::Desk::open(), ordered: Default::default(), opening: None, landing: None, guest: String::new(), wants: String::new(), swipe: (0.0, 0), pulled: (0.0, 0.0), clock: 0.0,
            last_time_sec: 0, flash: None, sound: None, volume_ends: 0.0, note: String::new(), now: unix_now(),
        }
    }

    fn active_dir(&self, source: Source) -> Option<&str> {
        self.accounts.iter().find(|a| a.source == source && a.on).map(|a| a.dir.as_str())
    }
    fn feed(&self) -> &Feed { &self.feeds[self.set.source.index()] }
    fn feed_mut(&mut self) -> &mut Feed { &mut self.feeds[self.set.source.index()] }
    fn top_thread(&self) -> Option<&Thread> { self.threads.last() }
    fn top_thread_mut(&mut self) -> Option<&mut Thread> { self.threads.last_mut() }
    fn still(&self) -> bool { self.paused || self.opening.is_some() || self.landing.is_some() || self.parked.load(Ordering::Relaxed) }
    fn page_height(&self) -> f32 { self.pos.get().1.max(1.0) }

    /// How far the feed is scrolled, moves not laid out yet included.
    fn offset(&self) -> f32 {
        let [offset, max] = self.pos.get().0;
        if offset != self.stepped.0 { return offset; }
        (offset + self.stepped.1 as f32).clamp(0.0, max.max(0.0))
    }

    fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec(&self.set) { let _ = std::fs::write(crate::data_dir().join("settings.json"), bytes); }
    }

    fn save_feeds(&mut self) {
        self.seen.save();
        for source in Source::ALL {
            let dir = self.active_dir(source).map(str::to_owned);
            self.feeds[source.index()].save(source, dir.as_deref());
        }
    }

    fn drop_players(&mut self) {
        let old = std::mem::take(&mut self.players);
        if !old.is_empty() { std::thread::spawn(move || drop(old)); }
        self.active = None;
    }

    fn step(&mut self, pages: f32) {
        if let Some(t) = self.threads.last_mut() {
            t.moved = true;
            if self.thread_pos.get().0[1] < 1.0 && !t.posts.is_empty() {
                let delta: isize = if pages >= 0.0 { 1 } else { -1 };
                t.reading = t.reading.saturating_add_signed(delta).min(t.posts.len() - 1);
                return;
            }
        }
        if self.reels() {
            let (to, height) = (self.offset() + self.glide.left as f32, self.page_height());
            let from = self.leaning.take().map_or_else(|| (to / height).round(), |l| l.0);
            return self.glide.push(f64::from(((from + pages) * height).clamp(0.0, self.pos.get().0[1].max(0.0)) - to));
        }
        self.step_post(pages);
    }

    /// On Instagram the picture follows the finger, `by` pixels off its place, until the swipe turns out to be one.
    fn lean(&mut self, by: f32) {
        if !self.reels() || self.landing.is_some() { return; }
        let ([_, max], height) = self.pos.get();
        let to = self.offset() + self.glide.left as f32;
        let from = self.leaning.map_or_else(|| (to / height.max(1.0)).round(), |l| l.0);
        self.leaning = (by != 0.0).then_some((from, self.clock));
        let by = f64::from((from * height - by.clamp(-0.45 * height, 0.45 * height)).clamp(0.0, max.max(0.0)) - to);
        if self.leaning.is_some() { self.glide.follow(by); } else { self.glide.push(by); }
    }

    /// Ends whatever moves, before something else covers the feed; a slide between two reels jumps to its end.
    fn settle(&mut self, tx: &mut Tx) {
        if self.reels() && (self.glide.left != 0.0 || self.leaning.is_some()) && self.landing.is_none() {
            let y = self.place() as f32 * self.page_height();
            tx.scroll_to_instant(FEED, 0.0, y);
            self.pos.set(([y, self.pos.get().0[1]], self.page_height()));
        }
        (self.glide, self.leaning) = (Glide::default(), None);
    }

    /// Instagram's feed is on screen: it always rests on a whole reel.
    fn reels(&self) -> bool { self.set.source == Source::Instagram && self.threads.is_empty() && self.viewer.is_none() }

    /// Each swipe moves a thread on by exactly one post, however fast it is. Following the finger
    /// lets the reading line race past replies wherever it moves faster than the page: near the end,
    /// or in a short thread.
    fn stepping(&self) -> bool {
        self.threads.last().is_some_and(|t| t.posts.len() > 1)
    }

    /// The list being read: how many posts, which are near the screen, the one under the reading line, and its scroll.
    fn listing(&self) -> (usize, Range<usize>, usize, [f32; 2]) {
        match self.threads.last() {
            Some(t) => (t.posts.len(), t.visible.clone(), t.reading, self.thread_pos.get().0),
            None => (self.feed().posts.len(), self.feed().visible.clone(), self.reading_at(), self.pos.get().0),
        }
    }

    fn reading_at(&self) -> usize {
        let feed = self.feed();
        feed.visible.clone().find(|i| feed.posts.get(*i).is_some_and(|p| p.id == self.reading)).unwrap_or(feed.visible.start)
    }

    /// Top and height on the screen of a post in the list being read.
    fn card(&self, at: usize) -> Option<(f32, f32)> {
        let [_, y, _, h] = match self.threads.last() {
            Some(t) => self.cards.borrow().get(&t.posts.get(at)?.id)?.get(),
            None => self.tiles.borrow().get(&self.feed().posts.get(at)?.id)?.get(),
        };
        (h > 0.0).then_some((y, h))
    }

    /// One post per press; a post taller than the screen is first read to its end.
    fn step_post(&mut self, pages: f32) {
        let ((len, _, reading, _), height) = (self.listing(), self.page_height());
        if len == 0 { return; }
        let from = self.glide.aim.map_or(reading, |a| a.0);
        if self.glide.aim.is_none() && let Some((y, h)) = self.card(from) {
            let (over, under) = (-y, y + h - height);
            let left = if pages > 0.0 { under } else { over };
            if left > 8.0 { return self.glide.push(f64::from(left.min(height * 0.7) * pages.signum())); }
        }
        let to = from.saturating_add_signed(if pages > 0.0 { 1 } else { -1 }).min(len - 1);
        if to == from { return self.glide.push(f64::from(height * 0.4 * pages.signum())); }
        self.glide.aim = Some((to, false));
        self.home_in();
    }

    /// Steers the glide so that the post aimed for ends up under the reading line.
    fn home_in(&mut self) {
        let Some((to, known)) = self.glide.aim else { return };
        let ((len, visible, reading, [offset, max]), height) = (self.listing(), self.page_height());
        if to >= len { self.glide.aim = None; return; }
        if known {
            if self.glide.left == 0.0 { self.glide.aim = None; }
            return;
        }
        if visible.contains(&to) && let Some((y, h)) = self.card(to) {
            let want = offset_for(offset + y + (h / 2.0).min(120.0), max, height);
            self.glide.aim = Some((to, true));
            self.glide.push(f64::from(want - offset) - self.glide.left);
        } else if self.glide.left == 0.0 {
            // Not laid out yet: go towards it until it is.
            self.glide.push(f64::from(if to > reading { height } else { -height }) * 0.5);
        }
    }

    fn switch(&mut self, source: Source, tx: &mut Tx) {
        self.opening = None;
        if source == self.set.source { return; }
        if self.set.source == Source::X {
            let top = self.tiles.borrow().get(&self.feed().here).map_or(0.0, |t| t.get()[1]);
            self.feed_mut().top = top;
        }
        self.set.source = source;
        self.threads.clear();
        (self.viewer, self.paused, self.glide, self.leaning) = (None, false, Glide::default(), None);
        self.drop_players();
        self.rects.borrow_mut().clear();
        tx.instant();
        self.retry();
        let feed = self.feed();
        if source == Source::Instagram && let Some(at) = feed.at().and_then(|here| feed.posts.iter().position(|p| p.id == here.id)) {
            // Where the list will be once laid out: what comes in before that counts from there.
            let (height, last) = (self.page_height(), feed.posts.len() - 1);
            self.pos.set(([at as f32 * height, last as f32 * height], height));
        }
        match feed.at() {
            Some(p) => tx.scroll_key_to(p.id.clone(), feed.top),
            None => tx.scroll_to_instant(FEED, 0.0, 0.0),
        }
        self.request();
    }

    /// Fetches a reel or post the phone shared. Whatever was playing waits for it.
    fn follow_link(&mut self, n: u64, link: Link) {
        if n == self.heard { return; }
        self.heard = n;
        self.wants.clear();
        let Some(engine) = &self.engine else { return };
        let source = if link.site() == "x" { Source::X } else { Source::Instagram };
        engine.send(Cmd::Link(n, link));
        (self.opening, self.pulled.0) = (Some((n, source, self.clock)), 0.0);
        self.note.clear();
        self.sound.iter().for_each(Sound::ask);
        self.hold_images();
    }

    /// Puts a shared post right after the one on screen and goes to it, so the feed carries on from there.
    fn arrive(&mut self, source: Source, post: Post, tx: &mut Tx) {
        self.threads.clear();
        (self.viewer, self.paused, self.glide, self.leaning) = (None, false, Glide::default(), None);
        if source != self.set.source {
            self.set.source = source;
            self.drop_players();
            self.rects.borrow_mut().clear();
            self.save();
        }
        let (id, here) = (post.id.clone(), self.current().map(|p| p.id.clone()));
        self.tiles.borrow_mut().remove(&id);
        self.feed_mut().put_after(here.as_deref(), post);
        tx.instant();
        tx.scroll_key_to(id.clone(), 0.0);
        self.reading.clone_from(&id);
        self.guest.clone_from(&id);
        self.feed_mut().here.clone_from(&id);
        (self.landing, self.active_since) = (Some((id, self.clock)), self.clock);
        self.hold_images();
        self.request();
    }

    /// True while the list is still on its way to a post that was just put in.
    fn land(&mut self) -> bool {
        let Some((id, since)) = &self.landing else { return false };
        let at = self.feed().posts.iter().position(|p| p.id == *id);
        let ([offset, max], height) = self.pos.get();
        let there = match (self.set.source, at) {
            (_, None) => true,
            (Source::Instagram, Some(at)) => (offset / height.max(1.0) - at as f32).abs() < 0.01,
            (Source::X, Some(at)) => self.card(at).is_some_and(|(y, h)| {
                let want = offset_for(offset + y + (h / 2.0).min(120.0), max, height);
                (self.glide.aim, self.glide.left) = (Some((at, true)), 0.0);
                self.glide.push(f64::from(want - offset));
                true
            }),
        };
        if there || self.clock - since > 1.0 { self.landing = None; }
        self.landing.is_some()
    }

    fn retry(&mut self) {
        let clock = self.clock;
        let feed = self.feed_mut();
        if feed.trouble == Trouble::SignedOut { feed.retry_at = clock; }
    }

    fn request(&mut self) {
        if self.parked.load(Ordering::Relaxed) { return; }
        let (source, clock) = (self.set.source, self.clock);
        let Some(engine) = &self.engine else { return };
        let feed = &mut self.feeds[source.index()];
        feed.stale |= unix_now() - feed.fetched > OLD;
        let low = feed.visible.end + LOW_WATER >= feed.posts.len();
        if (feed.stale || low) && !feed.loading && clock >= feed.retry_at {
            feed.loading = true;
            engine.send(if feed.stale { Cmd::Refresh(source) } else { Cmd::More(source) });
        }
    }

    pub fn command(&mut self, command: &str, tx: &mut Tx) {
        self.unsaid = true;
        match command {
            "x" => self.switch(Source::X, tx),
            "ig" => self.switch(Source::Instagram, tx),
            "switch" => self.switch(if self.set.source == Source::X { Source::Instagram } else { Source::X }, tx),
            "next" => self.turn(1, tx),
            "prev" => self.turn(-1, tx),
            "view" => self.view(None, 0, tx),
            "thread" | "comments" => { self.open_thread(None, tx); return; }
            "back" => { self.pop_thread(tx); return; }
            "close_thread" => { self.close_threads(tx); return; }
            "dive" => { self.dive(None, tx); return; }
            "accounts" => self.reload_accounts(tx),
            "names" => {
                if let Some(engine) = &self.engine && self.accounts.iter().any(Account::unknown) { engine.send(Cmd::Names); }
                return;
            }
            "auto" => { self.set.auto = !self.set.auto; self.active_since = self.clock; }
            "faster" => self.set.speed = (self.set.speed + 1).min(SPEEDS.len() - 1),
            "slower" => self.set.speed = self.set.speed.saturating_sub(1),
            "hold" => {
                if self.reels() { return; }
                self.swipe = (0.0, 0);
                // A step through a thread finishes landing; anything else stops under the finger.
                if self.glide.aim.is_some() && self.stepping() { return; }
                return self.glide = Glide::default();
            }
            "pause" => self.paused = !self.paused,
            "mute" => self.set.muted = !self.set.muted,
            "louder" => return self.volume(VOLUME_STEP),
            "quieter" => return self.volume(-VOLUME_STEP),
            "sound" => return self.sound.iter().for_each(Sound::ask),
            "refresh" => {
                let clock = self.clock;
                let feed = self.feed_mut();
                (feed.stale, feed.loading, feed.retry_at, feed.trouble, feed.restart) = (true, false, clock, Trouble::None, true);
                self.request();
            }
            "quit" => {
                if !self.parked.swap(true, Ordering::Relaxed) { stage::hide(); }
                (self.opening, self.landing, self.wants) = (None, None, String::new());
                self.save_feeds();
                // Release GStreamer players and decoded CPU/GPU image handles while parked to slash RAM.
                self.drop_players();
                self.warm.clear();
                self.held.borrow_mut().clear();
            }
            "exit" => {
                if !self.parked.load(Ordering::Relaxed) { stage::hide(); }
                self.save();
                self.save_feeds();
                if std::env::var_os("DOOM_FRAME_LOG").is_none() {
                    std::process::exit(0);
                }
                self.drop_players();
                self.engine = None;
                tx.quit();
            }
            "open" => {
                self.active_since = self.clock;
                self.sound.iter().for_each(Sound::ask);
                self.retry();
                self.hold_images();
            }
            "status" => return,
            other => {
                if let Some(dy) = other.strip_prefix("by-").and_then(|n| n.parse::<f32>().ok()) {
                    if self.viewer.is_some() || self.reels() { return; }
                    if self.stepping() {
                        self.swipe.0 += f64::from(dy);
                        if self.swipe.1 == 0 && self.swipe.0.abs() >= 140.0 {
                            let way = self.swipe.0.signum() as f32;
                            self.swipe = (0.0, self.swipe.1.saturating_add(1));
                            self.step(way);
                        }
                        return;
                    }
                    if let Some(t) = self.threads.last_mut() { t.moved = true; }
                    self.glide.aim = None;
                    self.glide.follow(f64::from(dy.clamp(-9000.0, 9000.0)));
                } else if let Some(dy) = other.strip_prefix("fling").and_then(|n| n.parse::<f64>().ok()) {
                    if self.viewer.is_none() && dy.is_finite() && self.stepping() {
                        if self.swipe.1 == 0 && dy != 0.0 { self.step(dy.signum() as f32); }
                        self.swipe.1 = self.swipe.1.saturating_add(1);
                    } else if self.viewer.is_none() && !self.reels() && dy.is_finite() {
                        if let Some(t) = self.threads.last_mut() { t.moved = true; }
                        self.glide.aim = None;
                        self.glide.fling(dy.clamp(-12_000.0, 12_000.0));
                    }
                } else if let Some(by) = other.strip_prefix("pull:").and_then(|n| n.parse::<f32>().ok()) {
                    self.pulled = (by.clamp(0.0, PULLED), self.clock);
                } else if let Some((how, Ok(to))) = other.split_once(':').map(|(h, n)| (h, n.parse::<f64>()))
                    && matches!(how, "scrub" | "seek") && to.is_finite()
                {
                    self.seek = Some((to.max(0.0), how == "seek"));
                    self.find_place();
                } else if let Some(by) = other.strip_prefix("lean:").and_then(|n| n.parse::<f32>().ok()) {
                    self.lean(by);
                } else if let Some((phone, n)) = other.strip_prefix("mark:").and_then(|m| m.split_once(':')) {
                    self.marks.retain(|m| m.0 != phone);
                    self.marks.push_back((phone.to_owned(), n.parse().unwrap_or(0)));
                    if self.marks.len() > 8 { self.marks.pop_front(); }
                } else if let Some(to) = other.strip_prefix("vol:").and_then(|n| n.parse().ok()) {
                    self.set_volume(to);
                } else if let Some(id) = other.strip_prefix("thread:").or_else(|| other.strip_prefix("comments:")) {
                    self.open_thread(Some(id), tx);
                } else if let Some(id) = other.strip_prefix("dive:") {
                    self.dive(Some(id), tx);
                } else if let Some(order) = other.strip_prefix("share ") && let Ok(order) = serde_json::from_str(order) {
                    self.share(order);
                } else if let Some(order) = other.strip_prefix("draft ") {
                    if let Ok(order) = serde_json::from_str::<ShareOrder>(order) && let Some(post) = self.find(&order.id).cloned() {
                        self.fetch_above(&post);
                        self.desk.prepare(post, order.pick);
                    }
                } else if other == "draft" {
                    self.desk.forget();
                } else if let Some(id) = other.strip_prefix("view:") {
                    self.view(Some(id), 0, tx);
                } else if let Some(id) = other.strip_prefix("beside:") {
                    self.beside(id, tx);
                } else if let Some((src, dir)) = other.strip_prefix("use:").and_then(|r| r.split_once(':'))
                    && let Some(src) = Source::from_slug(src)
                {
                    accounts::change(|list| accounts::choose(list, src, dir));
                    self.reload_accounts(tx);
                } else if let Some((src, dir)) = other.strip_prefix("signout:").and_then(|r| r.split_once(':'))
                    && let Some(src) = Source::from_slug(src)
                {
                    if let Some(engine) = &self.engine { engine.send(Cmd::SignOut(src, dir.to_owned())); }
                } else if let Some((n, url)) = other.strip_prefix("link:").and_then(|r| r.split_once(':')) {
                    if let (Ok(n), Some(link)) = (n.parse(), Link::find(url)) { self.follow_link(n, link); }
                } else if let Some((act, id)) = other.split_once(':') && let Some(act) = Act::parse(act) {
                    self.press(act, id);
                }
                return;
            }
        }
        self.save();
    }

    fn at_top(&self) -> bool {
        let ([offset, _], height) = self.pos.get();
        offset < (if self.set.source == Source::X { 2.0 } else { height * 0.5 })
            && self.threads.is_empty() && self.viewer.is_none() && !self.feed().restart
    }

    fn playing(&self) -> Option<&Player> {
        match &self.viewer {
            Some(v) => self.players.get(&v.player()),
            None => self.players.get(self.active.as_ref()?),
        }
    }

    fn find_place(&mut self) {
        let Some((to, exact)) = self.seek else { return };
        match self.playing() {
            Some(p) if p.is_seeking() => return,
            Some(p) if exact => p.seek(to),
            Some(p) => p.seek_fast(to),
            None => {}
        }
        self.seek = None;
    }

    fn volume(&mut self, by: i16) {
        match self.sound.as_ref().and_then(Sound::level) {
            Some(now) => self.set_volume((i16::from(now) + by).clamp(0, 100) as u8),
            None => self.sound.iter().for_each(Sound::ask),
        }
    }

    fn set_volume(&mut self, to: u8) {
        let Some(sound) = &self.sound else { return };
        sound.set(to);
        self.volume_ends = self.clock + 1.4;
        if to > 0 && self.set.muted { self.set.muted = false; self.save(); }
    }

    fn turn(&mut self, by: isize, tx: &mut Tx) {
        let Some(v) = &mut self.viewer else { return self.step(by as f32); };
        match v.at.checked_add_signed(by) {
            Some(at) if at < v.media.len() => (v.at, self.paused) = (at, false),
            Some(_) => {}
            None => self.viewer = None,
        }
        tx.instant();
    }

    fn beside(&mut self, id: &str, tx: &mut Tx) {
        if self.viewer.is_some() { return; }
        let Some(post) = self.find(id) else { return };
        let seen = main_video(post).is_some() || self.set.source == Source::Instagram;
        self.view(Some(id), usize::from(seen && viewable(post).len() > 1), tx);
    }

    fn view(&mut self, id: Option<&str>, at: usize, tx: &mut Tx) {
        if self.viewer.take().is_some() { return; }
        self.settle(tx);
        self.viewer = id.map_or_else(|| self.current(), |id| self.find(id)).and_then(|post| {
            let media = viewable(post);
            (!media.is_empty()).then(|| Viewer {
                id: post.id.clone(),
                slot: self.top_thread().map_or_else(|| post.id.clone(), |t| t.slot(&post.id)),
                media: media.to_vec(),
                at,
            })
        });
    }

    fn find(&self, id: &str) -> Option<&Post> {
        self.threads.iter().rev().flat_map(|t| &t.posts).chain(&self.feed().posts).find(|p| p.id == id)
    }

    fn cache_thread(&mut self, key: String, page: engine::Page) {
        self.prefetching.remove(&key);
        if page.0.is_empty() { return; }
        if !self.thread_cache.contains_key(&key) {
            self.thread_lru.push_back(key.clone());
            if self.thread_lru.len() > THREAD_CACHE_CAP && let Some(old) = self.thread_lru.pop_front() {
                self.thread_cache.remove(&old);
            }
        }
        self.thread_cache.insert(key, page);
    }

    /// Loads the replies to what the owner rests on, one at a time.
    fn look_ahead(&mut self, tx: &mut Tx) {
        if !self.set.ahead || self.still() || self.viewer.is_some() || self.glide.left != 0.0 { return; }
        let Some(post) = self.current().filter(|p| p.replies > 0 || p.article.is_some()) else { return };
        let reel = self.top_thread().and_then(|t| t.reel_id.clone());
        if self.top_thread().is_some_and(|t| t.loading || t.reading == t.at || (t.is_ig() && self.threads.len() > 1)) { return; }
        let (id, handle) = (post.id.clone(), post.handle.clone());
        let (key, ask) = match self.set.source {
            Source::X => (id.clone(), Cmd::Thread { handle, id, prefetch: true }),
            Source::Instagram => {
                let (reel_id, comment_id) = match reel { Some(r) => (r, Some(id)), None => (id, None) };
                (engine::ig_key(&reel_id, comment_id.as_deref()), Cmd::IgComments { reel_id, comment_id, after: None, prefetch: true })
            }
        };
        if self.thread_cache.contains_key(&key) || self.prefetching.contains(&key) { return; }
        if self.resting.0 != key { self.resting = (key, self.clock + 1.0); return tx.wake_at(self.clock + 1.0); }
        if self.clock < self.resting.1 { return tx.wake_at(self.resting.1); }
        self.prefetching.insert(key);
        if let Some(engine) = &self.engine { engine.send(ask); }
    }

    /// Loads what a reply answers while the owner still writes: the chat can't make sense of it alone.
    fn fetch_above(&mut self, post: &Post) {
        if self.set.source != Source::X || post.reply_to.is_none() || self.thread_cache.contains_key(&post.id) || self.top_thread().is_some_and(|t| t.at > 0 && t.posts[t.at].id == post.id) { return; }
        let Some(engine) = &self.engine else { return };
        if self.prefetching.insert(post.id.clone()) { engine.send(Cmd::Thread { handle: post.handle.clone(), id: post.id.clone(), prefetch: true }); }
    }

    /// Asks for the next comments before the last one is reached.
    fn more_comments(&mut self) {
        let (Some(engine), Some(t)) = (&self.engine, self.threads.last_mut()) else { return };
        if t.loading || t.reading.max(t.visible.end) + 5 < t.posts.len() { return; }
        let (Some(reel_id), Some(after)) = (t.reel_id.clone(), t.next.take()) else { return };
        t.loading = true;
        let comment_id = (t.posts[0].id != reel_id).then(|| t.posts[0].id.clone());
        engine.send(Cmd::IgComments { reel_id, comment_id, after: Some(after), prefetch: false });
    }

    fn open_thread(&mut self, id: Option<&str>, tx: &mut Tx) {
        self.settle(tx);
        if !self.threads.is_empty() && id.is_none() {
            return self.pop_thread(tx);
        }
        let Some(post) = id.map_or_else(|| self.current(), |id| self.find(id)).cloned() else { return };
        (self.viewer, self.note) = (None, String::new());
        if self.set.source == Source::X && let Some(idx) = self.threads.iter().position(|t| t.key == post.id) {
            while self.threads.len() > idx + 1 { self.pop_thread(tx); }
            return;
        }
        if let Some(parent) = self.threads.last_mut() {
            let [y, max] = self.thread_pos.get().0;
            (parent.saved_y, parent.saved_max) = (y, max);
        }
        self.cards.borrow_mut().clear();
        self.thread_pos.set(([0.0; 2], self.page_height()));
        match self.set.source {
            Source::X => {
                let key = post.id.clone();
                let mut t = Thread {
                    key: key.clone(), reel_id: None, posts: vec![post.clone()], at: 0, reading: 0,
                    moved: false, visible: 0..1, loading: false, trouble: String::new(), next: None, saved_y: 0.0, saved_max: 0.0,
                };
                let scroll_key = t.scroll_key();
                let from = self.threads.last().map_or_else(|| post.id.clone(), |p| p.slot(&post.id));
                let to = t.slot(&post.id);
                self.rects.borrow_mut().remove(&to);
                self.carry(&from, &to);
                if let Some((cached, _)) = self.thread_cache.get(&key).cloned() {
                    merge_x_thread(&mut t, cached);
                } else if let Some(engine) = &self.engine {
                    t.loading = true;
                    engine.send(Cmd::Thread { handle: post.handle.clone(), id: post.id.clone(), prefetch: false });
                } else {
                    let feed = &self.feed().posts;
                    t.posts.extend(feed.iter().skip_while(|p| p.id != post.id).skip(1).take(20).cloned().collect::<Vec<_>>());
                }
                let scroll_slot = (t.at > 0).then(|| t.slot(&post.id));
                self.threads.push(t);
                tx.instant();
                if let Some(slot) = scroll_slot { tx.scroll_key_to(slot, 0.0); } else { tx.scroll_to_instant(scroll_key, 0.0, 0.0); }
            }
            Source::Instagram => {
                let (reel_id, comment_id) = match self.threads.last().and_then(|t| t.reel_id.clone()) {
                    None => (post.id.clone(), None),
                    Some(rid) if post.id != rid => (rid, Some(post.id.clone())),
                    Some(_) => return,
                };
                let key = engine::ig_key(&reel_id, comment_id.as_deref());
                let mut t = Thread {
                    key: key.clone(), reel_id: Some(reel_id.clone()), posts: vec![post], at: 0, reading: 0,
                    moved: false, visible: 0..1, loading: false, trouble: String::new(), next: None, saved_y: 0.0, saved_max: 0.0,
                };
                let scroll_key = t.scroll_key();
                if let Some((cached, next)) = self.thread_cache.get(&key).cloned() {
                    t.posts.extend(cached);
                    t.next = next;
                    if t.posts.len() > 1 { t.reading = 1; }
                } else if let Some(engine) = &self.engine {
                    t.loading = true;
                    engine.send(Cmd::IgComments { reel_id, comment_id, after: None, prefetch: false });
                }
                self.threads.push(t);
                tx.instant();
                tx.scroll_to_instant(scroll_key, 0.0, 0.0);
            }
        }
        self.hold_images();
    }

    fn dive(&mut self, id: Option<&str>, tx: &mut Tx) {
        let Some(top) = self.threads.last() else { return };
        let Some(post) = id.map_or_else(|| self.current(), |id| self.find(id)).cloned() else { return };
        if top.posts.get(top.at).is_some_and(|p| p.id == post.id) { return; }
        self.open_thread(Some(&post.id), tx);
    }

    fn pop_thread(&mut self, tx: &mut Tx) {
        self.glide = Glide::default();
        let Some(popped) = self.threads.pop() else { return };
        self.viewer = None;
        self.cards.borrow_mut().clear();
        if !popped.is_ig() && let Some(focal) = popped.posts.get(popped.at) {
            let from = popped.slot(&focal.id);
            let to = self.threads.last().map_or_else(|| focal.id.clone(), |p| p.slot(&focal.id));
            self.carry(&from, &to);
        }
        let prefix = format!("thread/{}/", popped.key);
        self.rects.borrow_mut().retain(|k, _| !k.starts_with(&prefix));
        if let Some(parent) = self.threads.last() {
            let (restore_y, restore_max, scroll_key) = (parent.saved_y, parent.saved_max, parent.scroll_key());
            self.thread_pos.set(([restore_y, restore_max], self.page_height()));
            tx.instant();
            tx.scroll_to_instant(scroll_key, 0.0, restore_y);
        } else {
            self.thread_pos.set(([0.0; 2], self.page_height()));
            tx.instant();
        }
        self.hold_images();
    }

    fn close_threads(&mut self, tx: &mut Tx) {
        while !self.threads.is_empty() { self.pop_thread(tx); }
    }

    fn carry(&mut self, from: &str, to: &str) {
        let Some(player) = self.players.remove(from) else { return };
        self.players.insert(to.to_owned(), player);
        let mut rects = self.rects.borrow_mut();
        if let Some(was) = rects.get(from).map(Live::get) { rects.entry(to.to_owned()).or_insert_with(|| Live::new(was)); }
        if self.active.as_deref() == Some(from) { self.active = Some(to.to_owned()); }
    }

    fn look(&mut self) {
        if !self.threads.is_empty() || self.viewer.is_some() || self.parked.load(Ordering::Relaxed) { return; }
        let source = self.set.source;
        let feed = &self.feeds[source.index()];
        if feed.visible.is_empty() { return; }
        match source {
            Source::X => {
                let to = feed.visible.start.midpoint(feed.visible.end - 1);
                for post in feed.posts.iter().take(to + 1).skip(feed.visible.start) { self.seen.add(&post.id); }
            }
            Source::Instagram => {
                if let Some(id) = &self.active { self.seen.add(id); }
            }
        }
    }

    fn read_on(&mut self) -> bool {
        let Some(thread) = self.threads.last() else { return self.read_feed() };
        let ([offset, max], height) = self.thread_pos.get();
        let reading = if let Some((to, _)) = self.glide.aim {
            // Heading for a post: it is the one being read, not each one the line passes on the way.
            to.min(thread.posts.len().saturating_sub(1))
        } else if !thread.moved || max < 1.0 {
            thread.reading.min(thread.posts.len().saturating_sub(1))
        } else {
            let line = reading_line(offset, max, height);
            let cards = self.cards.borrow();
            thread.visible.clone().filter(|i| *i < thread.posts.len()).find(|i| {
                cards.get(&thread.posts[*i].id).map(Live::get).is_some_and(|[_, y, _, h]| h > 0.0 && y <= line && line < y + h)
            }).unwrap_or(thread.reading)
        };
        let changed = reading != thread.reading;
        if let Some(t) = self.threads.last_mut() { t.reading = reading; }
        changed
    }

    fn share(&mut self, order: ShareOrder) {
        let (source, Some(outbox)) = (self.set.source, self.outbox.clone()) else { return };
        let Some(post) = self.find(&order.id).cloned() else {
            return self.shared(source, &order.id, order.n, Err("That post isn't in the feed any more".to_owned()));
        };
        self.note.clear();
        self.mark(source, Act::Share, &post.id, &post.handle, true);
        self.show_off(Act::Share);
        let reel_id = self.top_thread().and_then(|t| t.reel_id.clone());
        // Also from what was loaded ahead while the owner rested on the post.
        let around = |posts: &[Post], at: usize| (posts[..at].to_vec(), posts[at + 1..].to_vec());
        let (above, replies) = match self.top_thread().filter(|t| t.posts[t.at].id == post.id) {
            Some(t) if !t.is_ig() => around(&t.posts, t.at),
            Some(t) if self.threads.len() < 2 => (Vec::new(), t.posts[t.at + 1..].to_vec()),
            // A comment under a reel means little without the reel.
            Some(t) => (self.threads[0].posts[..1].to_vec(), t.posts[t.at + 1..].to_vec()),
            None if reel_id.is_some() => (self.threads[0].posts[..1].to_vec(), Vec::new()),
            None if source == Source::X => self.thread_cache.get(&post.id)
                .and_then(|(posts, _)| Some(around(posts, posts.iter().position(|p| p.id == post.id)?))).unwrap_or_default(),
            None => (Vec::new(), self.thread_cache.get(&engine::ig_key(&post.id, None)).map_or(Vec::new(), |(posts, _)| posts.clone())),
        };
        let (waker, id) = (self.waker.clone(), post.id.clone());
        self.desk.send(share::Order { source, post, above, replies, reel_id, prompt: order.prompt, pick: order.pick }, move |done| {
            let _ = outbox.send(Msg::Shared(source, id, order.n, done));
            if let Some(w) = waker { w(); }
        });
    }

    fn shared(&mut self, source: Source, id: &str, n: String, done: Result<String, String>) {
        self.unsaid = true;
        let (worked, chat) = match done {
            Ok(chat) => (true, chat),
            Err(why) => { self.mark(source, Act::Share, id, "", false); self.note = why; (false, String::new()) }
        };
        if !chat.is_empty() {
            let feed = &mut self.feeds[source.index()];
            feed.dirty = true;
            for post in feed.posts.iter_mut().chain(self.threads.iter_mut().flat_map(|t| &mut t.posts)).filter(|p| p.id == id) { post.chat.clone_from(&chat); }
        }
        self.ordered = (n, worked, chat);
    }

    fn show_off(&mut self, act: Act) {
        self.flash = Some((act, self.clock, self.flash.as_ref().map_or(0, |f| f.2 + 1)));
    }

    /// Switches to the newly chosen account instantaneously using per-account feed caches + direct HTTP refresh.
    fn reload_accounts(&mut self, tx: &mut Tx) {
        let before = std::mem::replace(&mut self.accounts, accounts::load());
        for source in Source::ALL {
            let on = |list: &[Account]| list.iter().find(|a| a.source == source && a.on).map(|a| a.dir.clone());
            let (prev_dir, next_dir) = (on(&before), on(&self.accounts));
            if prev_dir == next_dir { continue; }
            let guest = (source == self.set.source).then(|| self.current().filter(|p| p.id == self.guest).cloned()).flatten();
            self.feeds[source.index()].save(source, prev_dir.as_deref());
            let mut restored = Feed::restore(source, next_dir.as_deref());
            restored.loading = true;
            restored.switching = true;
            restored.stale = true;
            restored.restart = true;
            self.feeds[source.index()] = restored;
            self.thread_cache.clear();
            self.thread_lru.clear();
            self.prefetching.clear();
            if source == self.set.source {
                self.threads.clear();
                (self.viewer, self.glide) = (None, Glide::default());
                self.drop_players();
                tx.scroll_to_instant(FEED, 0.0, 0.0);
            }
            if let Some(engine) = &self.engine { engine.send(Cmd::Switched(source)); }
            if let Some(post) = guest { self.arrive(source, post, tx); }
        }
        self.hold_images();
    }

    fn press(&mut self, act: Act, id: &str) {
        let source = self.set.source;
        let Some(mut post) = self.find(id).cloned() else { return };
        if matches!(act, Act::Interested | Act::NotInterested) && source == Source::X { return; }
        // Instagram's comments can't be liked from here yet, and the button would look for a reel.
        if act != Act::Follow && self.top_thread().and_then(|t| t.reel_id.as_ref()).is_some_and(|reel| reel != id) { return; }
        let press = Press { source, id: id.to_owned(), handle: post.handle.clone(), act, on: !*act.flag(&mut post) };
        let other = match act {
            Act::Interested if post.disliked => Some(Act::NotInterested),
            Act::NotInterested if post.saved => Some(Act::Interested),
            _ => None,
        };
        self.note.clear();
        if let Some(act) = other { self.carry_out(Press { act, on: false, ..press.clone() }); }
        if press.on { self.show_off(act); }
        let leave = act == Act::NotInterested && press.on;
        self.carry_out(press);
        if leave { self.step(1.0); }
    }

    fn carry_out(&mut self, press: Press) {
        self.mark(press.source, press.act, &press.id, &press.handle, press.on);
        if press.act == Act::NotInterested {
            self.hide(&press);
            if !press.on { return; }
        }
        if let Some(engine) = &self.engine { engine.send(Cmd::Act(press)); }
    }

    fn hide(&mut self, press: &Press) {
        if press.on {
            self.hidden.insert(press.handle.clone());
            let feed = &mut self.feeds[press.source.index()];
            if let Some(at) = feed.posts.iter().position(|p| p.id == press.id) {
                let mut i = 0;
                feed.posts.retain(|p| { i += 1; i <= at + 1 || p.handle != press.handle });
                feed.dirty = true;
            }
        } else {
            self.hidden.remove(&press.handle);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.hidden) { let _ = std::fs::write(hidden_path(), bytes); }
    }

    fn mark(&mut self, source: Source, act: Act, id: &str, handle: &str, on: bool) {
        let feed = &mut self.feeds[source.index()];
        feed.dirty = true;
        for post in feed.posts.iter_mut().chain(self.threads.iter_mut().flat_map(|t| &mut t.posts)) {
            if if act == Act::Follow { post.handle == handle } else { post.id == id } { *act.flag(post) = on; }
        }
    }

    fn read_feed(&mut self) -> bool {
        if self.set.source != Source::X || self.landing.is_some() || self.viewer.is_some() || self.feed().posts.is_empty() { return false; }
        let ((len, visible, reading, [offset, max]), height) = (self.listing(), self.page_height());
        let line = reading_line(offset, max.max(1.0), height);
        let under = |i: &usize| *i < len && self.card(*i).is_some_and(|(y, h)| y <= line && line < y + h);
        let Some(post) = self.feed().posts.get(visible.clone().find(under).unwrap_or(reading)) else { return false };
        if post.id == self.reading { return false; }
        self.reading = post.id.clone();
        true
    }

    fn current(&self) -> Option<&Post> {
        if let Some(v) = &self.viewer { return self.find(&v.id); }
        if let Some(t) = self.top_thread() { return t.posts.get(t.reading); }
        self.feed().posts.get(self.place())
    }

    /// Where the feed is; on Instagram, where a slide under way is going.
    fn place(&self) -> usize {
        let feed = self.feed();
        if self.set.source == Source::X { return self.reading_at(); }
        let here = || feed.posts.iter().position(|p| p.id == feed.here);
        if self.landing.is_some() { return here().unwrap_or(feed.visible.start); }
        if self.glide.left != 0.0 {
            return ((self.offset() + self.glide.left as f32) / self.page_height()).round().max(0.0) as usize;
        }
        feed.posts.iter().position(|p| Some(&p.id) == self.active.as_ref())
            .or_else(here).unwrap_or(feed.visible.start)
    }

    /// What the phone shows at once when it moves on: the reels around this one, and where the other site is.
    fn near(&self) -> serde_json::Value {
        let other = &self.feeds[1 - self.set.source.index()];
        let (posts, at) = (&self.feed().posts, self.place());
        let ahead = self.reels() && self.opening.is_none();
        let cards = |r: Range<usize>| posts.get(r.start.min(posts.len())..r.end.min(posts.len())).filter(|_| ahead).unwrap_or_default().iter().map(card);
        serde_json::json!({
            "before": cards(at.saturating_sub(2)..at).rev().collect::<Vec<_>>(), "after": cards(at + 1..at + 4).collect::<Vec<_>>(),
            "other": other.at().map(card),
        })
    }

    fn publish(&mut self) {
        self.unsaid = false;
        self.said = self.current().map_or_else(String::new, |p| p.id.clone());
        if self.threads.is_empty() && self.viewer.is_none() && !self.said.is_empty() { self.feed_mut().here = self.said.clone(); }
        let post = self.current().map(card);
        let video = match &self.viewer {
            Some(v) => v.media[v.at].video.is_some(),
            None if self.top_thread().is_some_and(Thread::is_ig) => false,
            None if self.set.source == Source::X => self.reading_slot().is_some_and(|r| self.active.as_ref() == Some(&r)),
            None => self.current().and_then(main_video).is_some(),
        };
        // A reel that is only on its way has no time yet.
        let playing = self.playing().filter(|_| self.set.source == Source::X || self.viewer.is_some() || self.active.as_ref() == Some(&self.said));
        let can_dive = self.top_thread().is_some_and(|t| {
            t.reading != t.at && t.posts.get(t.reading).is_some_and(|p| p.replies > 0)
        });
        let mut status = serde_json::json!({
            "video": video, "top": self.at_top(),
            "time": playing.map_or(0.0, |p| p.time().floor()),
            "length": playing.and_then(Player::duration).map_or(0.0, f64::floor),
            "open": !self.parked.load(Ordering::Relaxed), "source": self.set.source.slug(),
            "auto": self.set.auto, "muted": self.set.muted, "volume": self.sound.as_ref().and_then(Sound::level),
            "paused": self.paused, "speed": self.set.speed + 1, "posts": self.feed().posts.len(),
            "at": self.feed().visible.start, "loading": self.feed().loading, "refreshing": self.feed().restart,
            "playing": self.active.as_ref().and_then(|id| self.players.get(id)).map(|p| format!("{:?}", p.state())),
            "post": post, "note": self.note, "thread": !self.threads.is_empty(),
            "depth": self.threads.len(), "can_dive": can_dive,
            "replies": self.top_thread().map(|t| t.posts.len() - 1 - t.at), "replies_loading": self.top_thread().is_some_and(|t| t.loading),
            "viewing": self.viewer.as_ref().map_or(0, |v| v.at + 1),
            "accounts": listed(&self.accounts), "signed_out": self.feed().trouble == Trouble::SignedOut, "heard": self.heard, "ordered": self.ordered, "wants": self.wants,
            "near": self.near(), "marks": self.marks.iter().cloned().collect::<HashMap<_, _>>(),
        });
        // The phone already shows the site of the post on its way, and nothing of the one before it.
        if let Some((_, source, _)) = self.opening {
            for (key, value) in [("source", source.slug().into()), ("post", serde_json::Value::Null), ("video", false.into()), ("thread", false.into()),
                ("depth", 0.into()), ("can_dive", false.into()), ("viewing", 0.into()), ("signed_out", false.into())] { status[key] = value; }
        }
        self.board.put(status.to_string());
    }

    fn receive(&mut self, event: Event, tx: &mut Tx) {
        let (clock, current) = (self.clock, self.set.source);
        match event {
            Event::Posts { source, .. } if self.feeds[source.index()].switching => {}
            Event::Posts { source, mut posts, fresh } => {
                if source == Source::Instagram { posts.retain(|p| !self.hidden.contains(&p.handle)); }
                self.seen.save();
                posts = self.seen.sift(posts, self.feeds[source.index()].restart);
                let feed = &mut self.feeds[source.index()];
                (feed.loading, feed.trouble, feed.fails) = (false, Trouble::None, 0);
                if fresh && feed.stale {
                    let on_screen = source == current && !self.parked.load(Ordering::Relaxed);
                    let keep = if on_screen && !feed.restart {
                        feed.visible.end
                    } else {
                        feed.visible = 0..0;
                        if source == current { tx.scroll_to_instant(FEED, 0.0, 0.0); }
                        0
                    };
                    feed.posts.truncate(keep);
                    feed.ids = feed.posts.iter().map(|p| p.id.clone()).collect();
                    feed.restart = false;
                }
                (feed.stale, feed.fetched) = (false, unix_now());
                let before = feed.posts.len();
                feed.add(posts);
                if feed.posts.len() == before {
                    feed.dry += 1;
                    feed.retry_at = clock + 5.0 * f64::from(1 << feed.dry.min(6));
                } else {
                    feed.dry = 0;
                    let dir = self.active_dir(source).map(str::to_owned);
                    self.feeds[source.index()].save(source, dir.as_deref());
                }
            }
            Event::Thread(key, posts) => {
                if let Ok(ref p) = posts { self.cache_thread(key.clone(), p.clone()); }
                else { self.prefetching.remove(&key); }
                self.unroll(&key, posts, tx);
            }
            Event::Further(key, page) => {
                let Some(t) = self.threads.iter_mut().find(|t| t.key == key) else { return };
                t.loading = false;
                match page {
                    Ok((mut posts, next)) => {
                        posts.retain(|p| !t.posts.iter().any(|old| old.id == p.id));
                        t.next = next.filter(|_| !posts.is_empty());
                        t.posts.extend(posts);
                        let all = (t.posts[1..].to_vec(), t.next.clone());
                        self.cache_thread(key, all);
                    }
                    Err(why) => t.trouble = why,
                }
            }
            Event::Prefetched(key, posts) => {
                self.cache_thread(key.clone(), posts.clone());
                if self.top_thread().is_some_and(|t| t.key == key && t.loading) {
                    self.unroll(&key, Ok(posts), tx);
                }
            }
            Event::Linked(n, source, got) => {
                if self.opening.is_none_or(|o| o.0 != n) { return; }
                self.opening = None;
                match got {
                    Ok(Linked::Post(dir, post)) => {
                        if self.active_dir(source) != Some(dir.as_str()) {
                            accounts::change(|list| accounts::choose(list, source, &dir));
                            self.reload_accounts(tx);
                        }
                        self.arrive(source, *post, tx);
                    }
                    Ok(Linked::SignIn(name)) => self.wants = format!("{} {name}", source.slug()),
                    Err(why) => self.note = why,
                }
            }
            Event::Dropped(source) => {
                let feed = &mut self.feeds[source.index()];
                (feed.loading, feed.switching) = (false, false);
            }
            Event::Accounts => self.reload_accounts(tx),
            Event::SignedOut(source) => {
                let f = &mut self.feeds[source.index()];
                (f.restart, f.loading, f.retry_at, f.trouble) = (false, false, f64::INFINITY, Trouble::SignedOut);
            }
            Event::Failed(source, why) => {
                let f = &mut self.feeds[source.index()];
                let wait = 20.0 * f64::from(1 << f.fails.min(6));
                f.fails += 1;
                (f.restart, f.loading, f.retry_at, f.trouble) = (false, false, clock + wait, Trouble::Failed(why));
            }
            Event::Blocked(source) => {
                let f = &mut self.feeds[source.index()];
                self.note = format!("{} wants you to check the account", source.name());
                (f.restart, f.loading, f.retry_at, f.trouble) = (false, false, f64::INFINITY, Trouble::Failed(self.note.clone()));
            }
            Event::Refused(press, why) => {
                if press.act != Act::NotInterested { self.mark(press.source, press.act, &press.id, &press.handle, !press.on); }
                self.note = why;
            }
        }
    }

    fn unroll(&mut self, key: &str, posts: Result<engine::Page, String>, tx: &mut Tx) {
        let Some(thread) = self.threads.iter_mut().find(|t| t.key == key) else { return };
        thread.loading = false;
        let (posts, next) = match posts { Ok(p) => p, Err(why) => { thread.trouble = why; return; } };
        if thread.is_ig() {
            thread.next = next;
            thread.posts.truncate(1);
            thread.posts.extend(posts);
            if thread.posts.len() > 1 && !thread.moved { thread.reading = 1; }
            self.hold_images();
            return;
        }
        let id = thread.posts[thread.at].id.clone();
        if !merge_x_thread(thread, posts) {
            thread.trouble = "X didn't show the replies".into();
            return;
        }
        let slot = (thread.at > 0).then(|| thread.slot(&id));
        if let Some(slot) = slot && self.top_thread().is_some_and(|t| t.key == key) { tx.instant(); tx.scroll_key_to(slot, 0.0); }
        self.hold_images();
    }

    fn warm_up(&mut self) -> bool {
        if self.glide.left != 0.0 || self.parked.load(Ordering::Relaxed) { return false; }
        let feed = self.feed();
        let next = feed.visible.end..(feed.visible.end + 1).min(feed.posts.len());
        let other = &self.feeds[1 - self.set.source.index()];
        let warm: Vec<String> = feed.posts.get(next).unwrap_or_default().iter()
            .chain(other.posts.get(other.visible.start))
            .flat_map(|p| std::iter::once(&p.avatar).chain(p.media.iter().take(4).map(|m| &m.image)))
            .cloned().collect();
        let changed = warm != self.warm;
        self.warm = warm;
        changed
    }

    fn direct_videos(&mut self) -> bool {
        if self.parked.load(Ordering::Relaxed) { return false; }
        if self.viewer.is_some() { return self.direct_viewer(); }
        if self.top_thread().is_some_and(Thread::is_ig) {
            for p in self.players.values() { if p.is_playing() { p.pause(); } }
            return false;
        }
        let height = self.page_height();
        let (posts, visible) = match self.top_thread() { Some(t) => (&t.posts, &t.visible), None => (&self.feed().posts, &self.feed().visible) };
        let top = self.top_thread();
        let in_thread = top.is_some();
        let slot = |id: &str| top.map_or_else(|| id.to_owned(), |t| t.slot(id));
        let shown = visible.start.min(posts.len())..visible.end.min(posts.len());
        let read = (self.set.source == Source::X).then(|| self.reading_slot()).flatten();
        let active = {
            let rects = self.rects.borrow();
            posts[shown.clone()].iter().filter_map(|post| {
                let (_, video) = main_video(post)?;
                let name = slot(&post.id);
                let [_, y, _, h] = rects.get(&name)?.get();
                let (top, bot) = (y.max(0.0), (y + h).min(height));
                (bot - top > (h * 0.5).min(height * 0.5) && h > 0.0).then(|| (if read.as_ref() == Some(&name) { -1.0 } else { (y + h / 2.0 - height / 2.0).abs() }, name, video.to_owned()))
            }).min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let after = active.as_ref().and_then(|(_, id, _)| posts.iter().position(|p| slot(&p.id) == *id)).map_or(shown.start, |i| i + 1);
        let upcoming = posts[after..(after + 4).min(posts.len())].iter().find_map(|p| Some((slot(&p.id), main_video(p)?.1.to_owned())));
        let mut changed = false;
        let keep = [active.as_ref().map(|(_, id, _)| id), upcoming.as_ref().map(|(id, _)| id)];
        let settled = self.glide.left.abs() < 4.0;
        if settled {
            let done: Vec<Player> = self.players.extract_if(|id, _| !keep.contains(&Some(id))).map(|(_, p)| p).collect();
            if !done.is_empty() { changed = true; std::thread::spawn(move || drop(done)); }
        }
        let can_spawn = settled && self.clock > GPU_READY;
        for (id, url) in active.iter().map(|(_, id, u)| (id, u)).chain(upcoming.iter().map(|(id, u)| (id, u))) {
            if can_spawn && !self.players.contains_key(id) {
                let p = Player::new(url.as_str().into());
                p.set_muted(self.set.muted);
                if let Some(w) = &self.waker { p.set_waker(w.clone()); }
                p.preload();
                self.players.insert(id.clone(), p);
                changed = true;
            }
        }
        let active = active.map(|(_, id, _)| id).or_else(|| {
            let mid = (self.pos.get().0[0] / height).round() as usize;
            (self.set.source == Source::Instagram && !in_thread).then(|| self.feed().posts.get(mid).map(|p| p.id.clone())).flatten()
        });
        if active != self.active {
            self.active = active;
            self.active_since = self.clock;
            self.paused &= self.set.source != Source::X;
        }
        let advancing = self.set.auto && self.set.source == Source::Instagram;
        let flying = self.glide.left.abs() > f64::from(height) * 0.12;
        for (id, p) in &self.players {
            let on = self.active.as_ref() == Some(id) && !self.still() && !flying;
            if p.muted() != self.set.muted { p.set_muted(self.set.muted); }
            if p.looping() == advancing { p.set_looping(!advancing); }
            if on != p.is_playing() && !(on && matches!(p.state(), PlayerState::Ended) && advancing) {
                if on { p.play() } else { p.pause() }
            }
        }
        changed
    }

    fn direct_viewer(&mut self) -> bool {
        let Some(v) = &self.viewer else { return false };
        let (name, mut changed) = (v.player(), false);
        if let Some(url) = &v.media[v.at].video && !self.players.contains_key(&name) {
            let p = Player::new(url.as_str().into());
            if let Some(w) = &self.waker { p.set_waker(w.clone()); }
            let others: Vec<_> = self.players.extract_if(|id, _| *id != v.slot).collect();
            if !others.is_empty() { std::thread::spawn(move || drop(others)); }
            self.players.insert(name.clone(), p);
            changed = true;
        }
        let playing = !self.still();
        for (id, p) in &self.players {
            let on = *id == name && playing;
            p.set_muted(self.set.muted);
            p.set_looping(true);
            if on != p.is_playing() { if on { p.play() } else { p.pause() } }
        }
        self.active_since = self.clock;
        changed
    }

    /// The name the read post's video plays under.
    fn reading_slot(&self) -> Option<String> {
        let id = &self.current()?.id;
        Some(self.top_thread().map_or_else(|| id.clone(), |t| t.slot(id)))
    }

    fn scroll(&mut self, dt: f64, tx: &mut Tx) -> bool {
        if self.land() { return true; }
        self.home_in();
        if self.glide.left != 0.0 {
            let by = self.glide.step(dt);
            if by != 0.0 {
                let target = self.top_thread().map_or_else(|| FEED.to_owned(), Thread::scroll_key);
                tx.scroll_by_f64(target, None, Some(by));
                if self.threads.is_empty() {
                    let [at, max] = self.pos.get().0;
                    let to = (f64::from(self.offset()) + by).clamp(0.0, f64::from(max.max(0.0)));
                    self.stepped = (at, to - f64::from(at));
                }
            }
            return true;
        }
        if self.reels() && self.leaning.is_none() && self.off_place() { return true; }
        if !self.set.auto || self.still() || self.viewer.is_some() || !self.threads.is_empty() || self.feed().posts.is_empty() { return false; }
        match self.set.source {
            Source::X => {
                let watching = self.active.as_ref().and_then(|id| self.players.get(id)).is_some_and(Player::is_playing);
                let speed = SPEEDS[self.set.speed.min(SPEEDS.len() - 1)] * if watching { 0.45 } else { 1.0 };
                let by = self.glide.whole(f64::from(speed) * dt);
                if by != 0.0 { tx.scroll_by_f64(FEED, None, Some(by)); }
                true
            }
            Source::Instagram => {
                let Some(id) = &self.active else { return false };
                let done = match self.players.get(id).map(Player::state) {
                    Some(PlayerState::Ended) => true,
                    Some(PlayerState::Failed(_)) | None => self.clock - self.active_since > PHOTO_SECS,
                    Some(_) => false,
                };
                if done && self.leaning.is_none() && self.clock - self.active_since > 1.0 {
                    self.active_since = self.clock;
                    self.step(1.0);
                }
                self.glide.left != 0.0
            }
        }
    }

    /// Between two reels with nothing moving, after a resize for one: slides to the nearer.
    fn off_place(&mut self) -> bool {
        let (offset, max, height) = (self.offset(), self.pos.get().0[1], self.page_height());
        let by = (offset / height).round() * height - offset;
        if by.abs() < 1.0 || offset >= max || self.landing.is_some() { return false; }
        self.glide.push(f64::from(by));
        true
    }

    fn image_max(&self, url: &str, max_px: f32) -> Option<Image> {
        if url.is_empty() { return None; }
        if let Some(img) = self.held.borrow().get(url) { return Some(img.clone()); }
        let owned = url.to_owned();
        let img = self.images.as_ref()?.fetch_keyed_scaled(key(url), max_px, 1.0, move |max| download(&owned, max));
        self.held.borrow_mut().insert(url.to_owned(), img.clone());
        Some(img)
    }

    fn face(&self) -> Option<String> {
        let face = self.accounts.iter().find(|a| a.source == self.set.source && a.on && !a.handle.is_empty())?.face();
        face.exists().then(|| face.to_str().map(str::to_owned))?
    }

    /// Tighter working window `(1 behind, 3 ahead)` keeps zero pop-in while halving live decoded image RAM.
    fn hold_images(&self) {
        if self.parked.load(Ordering::Relaxed) { return; }
        let face = self.face();
        let mut urls: HashMap<&str, f32> = HashMap::new();
        if let Some(f) = face.as_deref() { urls.insert(f, 128.0); }
        fn mark_post<'a>(urls: &mut HashMap<&'a str, f32>, post: &'a Post, media_max: f32) {
            for p in [Some(post), post.quote.as_deref()].into_iter().flatten() {
                if !p.avatar.is_empty() { urls.entry(p.avatar.as_str()).or_insert(128.0); }
                for m in p.media.iter().chain(p.preview.as_ref().and_then(|c| c.image.as_ref())).chain(p.article.as_ref().and_then(|a| a.cover.as_ref())) {
                    if !m.image.is_empty() { urls.entry(m.image.as_str()).and_modify(|v| *v = v.max(media_max)).or_insert(media_max); }
                }
            }
        }
        for source in Source::ALL {
            let feed = &self.feeds[source.index()];
            let (before, after) = if source == self.set.source { (1, 3) } else { (0, 1) };
            let max_px = if source == Source::Instagram { 1920.0 } else { MAX_MEDIA };
            let near = feed.visible.start.saturating_sub(before)..(feed.visible.end + after).min(feed.posts.len());
            for post in feed.posts.get(near).unwrap_or_default() { mark_post(&mut urls, post, max_px); }
        }
        for t in self.threads.iter().rev().take(2) {
            let near = t.visible.start.saturating_sub(1)..(t.visible.end + 3).min(t.posts.len());
            for post in t.posts.get(near).unwrap_or_default() { mark_post(&mut urls, post, MAX_MEDIA); }
        }
        self.held.borrow_mut().retain(|u, _| urls.contains_key(u.as_str()));
        for (u, max_px) in urls { self.image_max(u, max_px); }
    }
}

fn merge_x_thread(thread: &mut Thread, mut posts: Vec<Post>) -> bool {
    let id = &thread.posts[thread.at].id;
    let Some(at) = posts.iter().position(|p| p.id == *id) else { return false };
    let old = &thread.posts[thread.at];
    let new = &mut posts[at];
    (new.liked, new.reposted, new.following, new.shared, new.reposted_by) = (old.liked, old.reposted, old.following, old.shared, old.reposted_by.clone());
    new.chat.clone_from(&old.chat);
    (thread.posts, thread.at, thread.reading) = (posts, at, at);
    true
}

fn reading_line(offset: f32, max: f32, height: f32) -> f32 {
    let (above, left) = (offset.max(0.0), (max - offset).max(0.0));
    if max < height { (above / max * height).min(height - 1.0) } else { (height * 0.3).min(above).max(height - 1.0 - left) }
}

/// The scroll position that puts this point of the list under the reading line.
fn offset_for(point: f32, max: f32, height: f32) -> f32 {
    let (mut low, mut high) = (0.0, max.max(0.0));
    for _ in 0..24 {
        let mid = f32::midpoint(low, high);
        if mid + reading_line(mid, max.max(1.0), height) < point { low = mid } else { high = mid }
    }
    high.round()
}

fn viewable(post: &Post) -> &[Media] {
    match &post.quote { Some(q) if post.media.is_empty() => &q.media, _ => &post.media }
}

/// A post as the phone gets it.
fn card(p: &Post) -> serde_json::Value {
    let text = if !p.text.is_empty() { p.text.clone() }
        else if let Some(a) = &p.article { if a.text.is_empty() { a.title.clone() } else { format!("{}\n{}", a.title, a.text) } }
        else if let Some(c) = &p.preview { c.title.clone() }
        else if let Some(q) = &p.quote { q.text.clone() }
        else { String::new() };
    serde_json::json!({
        "id": p.id, "author": p.author, "handle": p.handle, "text": text.chars().take(700).collect::<String>(),
        "likes": p.likes, "media": viewable(p).len(), "reposted": p.reposted, "liked": p.liked,
        "following": p.following, "interested": p.saved, "disliked": p.disliked, "shared": p.shared, "chat": p.chat, "replies": p.replies,
    })
}

fn main_video(post: &Post) -> Option<(&Media, &str)> {
    let m = viewable(post).first()?;
    Some((m, m.video.as_deref()?))
}

fn key(url: &str) -> rune::ImageId {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut id = [0; 32];
    for (i, part) in id.chunks_exact_mut(8).enumerate() {
        let mut h = DefaultHasher::new();
        (i, url).hash(&mut h);
        part.copy_from_slice(&h.finish().to_le_bytes());
    }
    id
}

pub fn download(url: &str, max: usize) -> Result<Arc<[u8]>, rune::ImageError> {
    let fail = |e: String| rune::ImageError(e);
    if url.starts_with('/') { return std::fs::read(url).map(Into::into).map_err(|e| fail(e.to_string())); }
    let saved = photo_dir().join(key(url).iter().take(16).map(|b| format!("{b:02x}")).collect::<String>());
    if let Ok(bytes) = std::fs::read(&saved) { return Ok(bytes.into()); }
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = AGENT.get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into());
    let mut res = agent.get(url).call().map_err(|e| fail(e.to_string()))?;
    let bytes = res.body_mut().with_config().limit(max as u64).read_to_vec().map_err(|e| fail(e.to_string()))?;
    let part = saved.with_extension("part");
    if std::fs::write(&part, &bytes).is_ok() { let _ = std::fs::rename(&part, &saved); }
    Ok(bytes.into())
}

fn photo_dir() -> PathBuf { crate::data_dir().join("photos") }

fn prune_photos() {
    std::thread::sleep(Duration::from_secs(3));
    let _ = std::fs::create_dir_all(photo_dir());
    let Ok(dir) = std::fs::read_dir(photo_dir()) else { return };
    let mut files: Vec<_> = dir.flatten().filter_map(|f| f.metadata().ok().map(|m| (m.modified().ok(), m.len(), f.path()))).collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0;
    for (_, size, path) in files {
        total += size;
        if total > 150 << 20 { let _ = std::fs::remove_file(path); }
    }
}

// ---- Drawing ----

fn white() -> Color { Color::srgb(0xf2f2f2) }
fn dim() -> Color { Color::srgb(0x8b8f94) }
fn pale() -> Color { Color::srgb(0xd0d3d6) }

fn count(n: u64) -> String {
    match n { 0..1_000 => n.to_string(), 1_000..10_000 => format!("{:.1}K", n as f64 / 1e3), 10_000..1_000_000 => format!("{}K", n / 1_000), _ => format!("{:.1}M", n as f64 / 1e6) }
}
fn ago(now: i64, at: i64) -> String {
    match (now - at).max(0) { s if s < 60 => "now".into(), s if s < 3600 => format!("{}m", s / 60), s if s < 86_400 => format!("{}h", s / 3600), s => format!("{}d", s / 86_400) }
}
fn photo_max(s: &Doom, url: &str, max_px: f32) -> El {
    let e = el().fill(Color::srgb(0x16181b));
    match s.image_max(url, max_px) { Some(img) => e.pixels_fit(img.pixels(), SurfaceFit::Fill), None => e }
}
fn photo(s: &Doom, url: &str) -> El { photo_max(s, url, 1920.0) }
fn avatar(s: &Doom, url: &str, sz: f32) -> El { photo_max(s, url, 128.0).size(sz, sz).radius(sz / 2.0) }

fn moving(s: &Doom, slot: &str, m: &Media, w: f32, h: f32) -> El {
    let rect = s.rects.borrow_mut().entry(slot.to_owned()).or_insert_with(|| Live::new([0.0; 4])).clone();
    let mut base = photo(s, &m.image).size(w, h).drawn_rect_into(&rect);
    if s.viewer.is_none() && let Some(p) = s.players.get(slot) {
        base = base.child(el().key("video").size(w, h).absolute(0.0, 0.0).video(p, SurfaceFit::Fill));
    }
    base
}

fn x_media(s: &Doom, slot: Option<&str>, post: &Post, width: f32, whole: bool) -> Option<El> {
    let first = post.media.first()?;
    let shape = |m: &Media| (width * m.h / m.w.max(1.0)).clamp(200.0, MAX_MEDIA);
    let lead = || match slot { Some(sl) => moving(s, sl, first, width, shape(first)), None => still(s, first, width, shape(first)) };
    if post.media.len() == 1 || (first.video.is_some() && !whole) { return Some(lead()); }
    if whole { return Some(col().gap(4.0).child(lead()).children(post.media[1..].iter().map(|m| still(s, m, width, shape(m))))); }
    let (cell, tall) = ((width - 4.0) / 2.0, (width - 4.0) / 2.0 * if post.media.len() == 2 { 1.25 } else { 0.8 });
    let mut grid = col().gap(4.0);
    for pair in post.media.chunks(2) {
        let w = if pair.len() == 1 { width } else { cell };
        grid = grid.child(row().gap(4.0).children(pair.iter().map(|m| still(s, m, w, tall))));
    }
    Some(grid)
}

fn still(s: &Doom, m: &Media, w: f32, h: f32) -> El {
    let base = photo(s, &m.image).size(w, h);
    if m.video.is_none() { return base; }
    base.center().child(el().size(96.0, 96.0).radius(48.0).fill(Color::srgba(0x0000_00b0)).center().child(icon(&icons::PLAY, 40.0).color(white())))
}

fn words(t: &str, size: f32, weight: f32, color: Color, w: f32) -> El {
    text(t.to_owned()).font(TextStyle::new(size, weight).lh((size * 1.36).round())).color(color).w(w).wrap()
}
fn framed(w: f32) -> El { col().w(w).radius(22.0).border(1.0, Color::srgb(0x2f3336)).clip_rounded(22.0) }

fn link_card(s: &Doom, c: &Preview, w: f32) -> El {
    let pic = c.image.as_ref().map(|m| photo(s, &m.image).size(w, (w * m.h / m.w.max(1.0)).clamp(160.0, 620.0)));
    framed(w).children(pic).child(col().padding(24.0).gap(8.0)
        .children((!c.site.is_empty()).then(|| words(&c.site, 23.0, 500.0, dim(), w - 48.0)))
        .children((!c.title.is_empty()).then(|| words(&c.title, 28.0, 600.0, white(), w - 48.0).max_lines(3))))
}

fn article_card(s: &Doom, a: &Article, w: f32, whole: bool) -> El {
    let pic = a.cover.as_ref().map(|m| photo(s, &m.image).size(w, (w * m.h / m.w.max(1.0)).clamp(160.0, 620.0)));
    let body = words(&a.text, if whole { 30.0 } else { 26.0 }, 400.0, if whole { white() } else { dim() }, w - 48.0);
    framed(w).children(pic).child(col().padding(24.0).gap(14.0)
        .child(words("Article", 23.0, 600.0, dim(), w - 48.0))
        .child(words(&a.title, 34.0, 700.0, white(), w - 48.0))
        .child(if whole { body } else { body.max_lines(3) }))
}

fn poll_card(s: &Doom, poll: &Poll, w: f32) -> El {
    let total: u64 = poll.choices.iter().map(|c| c.1).sum();
    let most = poll.choices.iter().map(|c| c.1).max().unwrap_or(0);
    let bars = poll.choices.iter().map(|(name, votes)| {
        let share = *votes as f32 / total.max(1) as f32;
        let fill = if *votes == most && total > 0 { colour(Act::Follow).alpha(0.55) } else { Color::srgb(0x2f3336) };
        el().size(w, 62.0).radius(14.0).clip_rounded(14.0).fill(Color::srgb(0x16181b))
            .child(el().size((w * share).max(6.0), 62.0).absolute(0.0, 0.0).fill(fill))
            .child(row().size(w, 62.0).absolute(0.0, 0.0).px(22.0).gap(16.0).items_center().justify_between()
                .child(text(name.clone()).font(TextStyle::new(27.0, 500.0)).color(white()).truncate())
                .child(text(format!("{:.0}%", share * 100.0)).font(TextStyle::new(27.0, 600.0)).color(white())))
    });
    let when = match poll.ends - s.now {
        ..=0 => "Final results".into(), ..3600 => format!("{}m left", (poll.ends - s.now) / 60 + 1),
        ..86_400 => format!("{}h left", (poll.ends - s.now) / 3600), left => format!("{}d left", left / 86_400),
    };
    col().w(w).gap(10.0).children(bars).child(words(&format!("{} votes · {when}", count(total)), 23.0, 500.0, dim(), w))
}

fn note_card(note: &str, w: f32) -> El {
    framed(w).fill(Color::srgb(0x10161d)).child(col().padding(24.0).gap(10.0)
        .child(words("Readers added context", 25.0, 650.0, colour(Act::Follow), w - 48.0))
        .child(words(note, 27.0, 400.0, white(), w - 48.0)))
}

fn colour(act: Act) -> Color {
    Color::srgb(match act { Act::Like => 0xff3b5f, Act::Repost => 0x32d583, Act::Follow => 0x5eb0ff, Act::Interested => 0xb48cff, Act::NotInterested => 0xffa23a, Act::Share => 0x3dd6d0 })
}
fn sign(act: Act) -> &'static rune::Icon {
    match act { Act::Like => &icons::HEART_ON, Act::Repost => &icons::REPOST, Act::Follow => &icons::FOLLOWING, Act::Interested => &icons::THUMB_UP_ON, Act::NotInterested => &icons::THUMB_DOWN_ON, Act::Share => &icons::SEND_ON }
}

fn badges(p: &Post) -> Option<El> {
    let pills: Vec<El> = [
        (p.liked, Act::Like, "Liked"), (p.reposted, Act::Repost, "Reposted"), (p.following, Act::Follow, "Following"),
        (p.saved, Act::Interested, "Interested"), (p.disliked, Act::NotInterested, "Not interested"), (p.shared, Act::Share, "Sent to T3"),
    ].into_iter().filter(|(on, ..)| *on).map(|(_, act, word)| {
        let ink = if act == Act::Like { white() } else { Color::srgb(0) };
        row().key(word).h(52.0).px(20.0).gap(10.0).items_center().radius(26.0).fill(colour(act))
            .child(icon(sign(act), 24.0).color(ink))
            .child(text(word).font(TextStyle::new(24.0, 650.0)).color(ink))
    }).collect();
    (!pills.is_empty()).then(|| row().gap(12.0).children(pills))
}

fn byline(s: &Doom, p: &Post, size: f32, soft: Color) -> El {
    row().gap(10.0).items_center().shrink()
        .child(text(p.author.as_str()).font(TextStyle::new(size, 650.0)).color(white()).truncate())
        .children(p.verified.then(|| icon(&icons::VERIFIED, size * 0.86).color(colour(Act::Follow))))
        .child(text(format!("@{} · {}", p.handle, ago(s.now, p.at))).font(TextStyle::new(size * 0.88, 400.0)).color(soft).truncate())
}

#[derive(Clone, Copy, PartialEq)]
enum Place { Feed, Thread, Focus }

fn x_post(s: &Doom, post: &Post, width: f32, place: Place, slot_override: Option<&str>) -> El {
    let (whole, inner) = (place == Place::Focus, width - PAD * 2.0);
    let inset = |e: El| el().px(PAD).child(e);
    let slot = slot_override.map_or_else(|| post.id.clone(), str::to_owned);
    let mut card = col().w(width).py(30.0).gap(20.0);
    if let Some(above) = match (&post.reposted_by, &post.reply_to) { (Some(w), _) => Some(format!("{w} reposted")), (None, Some(w)) => Some(format!("Replying to @{w}")), _ => None } {
        card = card.child(inset(words(&above, 23.0, 500.0, dim(), inner)));
    }
    card = card.child(row().px(PAD).w(width).gap(18.0).items_center().child(avatar(s, &post.avatar, 64.0)).child(byline(s, post, 29.0, dim()).grow(1.0)).children(badges(post)));
    if !post.text.is_empty() {
        card = card.child(inset(text(post.text.as_str()).font(TextStyle::new(33.0, 400.0).lh(44.0)).color(white()).w(inner).wrap()));
    }
    if let Some(poll) = &post.poll { card = card.child(inset(poll_card(s, poll, inner))); }
    if let Some(media) = x_media(s, Some(&slot), post, width, whole) { card = card.child(media); }
    else if let Some(article) = &post.article { card = card.child(inset(article_card(s, article, inner, whole))); }
    else if let Some(preview) = &post.preview { card = card.child(inset(link_card(s, preview, inner))); }
    if let Some(q) = &post.quote {
        let room = inner - 48.0;
        let lines = words(&q.text, 28.0, 400.0, white(), room);
        let top = col().padding(24.0).gap(14.0)
            .child(row().w(room).gap(12.0).items_center().child(avatar(s, &q.avatar, 40.0)).child(byline(s, q, 25.0, dim())))
            .children((!q.text.is_empty()).then(|| if whole { lines } else { lines.max_lines(16) }))
            .children(q.poll.as_ref().map(|p| poll_card(s, p, room)))
            .children(q.article.as_ref().map(|a| article_card(s, a, room, false)))
            .children(q.preview.as_ref().filter(|_| q.media.is_empty() && q.article.is_none()).map(|c| link_card(s, c, room)));
        card = card.child(inset(framed(inner).child(top).children(x_media(s, post.media.is_empty().then_some(slot.as_str()), q, inner, whole))));
    }
    if let Some(note) = &post.context { card = card.child(inset(note_card(note, inner))); }
    let stat = |n: u64, what: &str| text(format!("{} {what}", count(n))).font(TextStyle::new(23.0, 500.0)).color(dim());
    card.child(row().px(PAD).gap(34.0).child(stat(post.likes, "likes")).child(stat(post.replies, "replies")).child(stat(post.reposts, "reposts")).child(stat(post.views, "views")))
        .child(el().w(width).h(1.0).fill(Color::srgb(0x202327)))
}

fn reel(s: &Doom, post: &Post, width: f32, height: f32) -> El {
    let mut page = el().size(width, height).clip_rounded(0.0).fill(Color::srgb(0));
    if let Some(m) = post.media.first() {
        let h = width * m.h / m.w.max(1.0);
        let h = if h > height * 0.8 { height } else { h };
        page = page.child(moving(s, &post.id, m, width, h).absolute(0.0, (height - h) / 2.0));
    }
    let mut stats: Vec<String> = [(post.likes, "likes"), (post.replies, "comments"), (post.views, "views")]
        .into_iter().filter(|(n, _)| *n > 0).map(|(n, w)| format!("{} {w}", count(n))).collect();
    if post.media.len() > 1 { stats.push(format!("1 of {} photos", post.media.len())); }
    page.child(
        col().w(width).h(360.0).absolute(0.0, height - 360.0).gradient(Color::srgba(0), Color::srgba(0x0000_00c0))
            .justify_end().px(PAD).pb(34.0).gap(18.0)
            .child(row().gap(18.0).items_center().child(avatar(s, &post.avatar, 64.0)).child(byline(s, post, 31.0, pale())))
            .children(badges(post))
            .child(text(stats.join("   ")).font(TextStyle::new(24.0, 500.0)).color(pale())),
    )
}

fn ig_comment_card(s: &Doom, post: &Post, width: f32, focal: bool, selected: bool, depth: usize) -> El {
    let inner = width - PAD * 2.0;
    let mut card = col().w(width).py(if focal { 32.0 } else { 24.0 }).gap(14.0);
    if focal {
        let heading = if depth > 1 { "Replies" } else { "Comments" };
        card = card.child(el().px(PAD).child(text(heading).font(TextStyle::new(30.0, 700.0)).color(white())));
    }
    let sz = if focal { 60.0 } else { 52.0 };
    card = card.child(
        row().px(PAD).w(width).gap(16.0).items_center()
            .child(avatar(s, &post.avatar, sz))
            .child(byline(s, post, if focal { 28.0 } else { 26.0 }, dim()).grow(1.0))
            .children(badges(post)),
    );
    if !post.text.is_empty() {
        card = card.child(el().px(PAD).child(
            text(post.text.as_str()).font(TextStyle::new(if focal { 30.0 } else { 32.0 }, 400.0).lh(42.0)).color(white()).w(inner).wrap(),
        ));
    }
    let mut meta = row().px(PAD).gap(28.0).items_center();
    if post.likes > 0 || focal {
        meta = meta.child(text(format!("{} likes", count(post.likes))).font(TextStyle::new(23.0, 500.0)).color(dim()));
    }
    if focal && depth == 1 && post.replies > 0 {
        meta = meta.child(text(format!("{} comments", count(post.replies))).font(TextStyle::new(23.0, 500.0)).color(dim()));
    } else if !focal && post.replies > 0 {
        let word = if post.replies == 1 { "1 reply ▸".to_owned() } else { format!("{} replies ▸", count(post.replies)) };
        meta = meta.child(text(word).font(TextStyle::new(23.0, 650.0)).color(colour(Act::Follow)));
    }
    let base = card.child(meta).child(el().w(width).h(1.0).fill(Color::srgb(0x202327)))
        .fill(Color::srgb(if selected { 0x161a20 } else if focal { 0x0b0d10 } else { 0 }));
    if selected {
        el().w(width).child(base).child(el().w(5.0).h_full().absolute(0.0, 0.0).fill(colour(Act::Follow)))
    } else {
        base
    }
}

fn thread(s: &Doom, t: &Thread, width: f32, height: f32) -> El {
    let pos = s.thread_pos.clone();
    let depth = s.threads.len();
    let is_ig = t.is_ig();
    let list = col().key(format!("posts/{}", t.key)).w_full().growth(GrowthSpec::default()).virtual_rows(
        t.posts.len(), if is_ig { 260.0 } else { 500.0 },
        |s: &Doom, i| Cow::Owned(s.top_thread().and_then(|t| t.posts.get(i).map(|p| t.slot(&p.id))).unwrap_or_default()),
        move |s: &Doom, i| match s.top_thread() {
            Some(t) if i < t.posts.len() => {
                let post = &t.posts[i];
                let card = s.cards.borrow_mut().entry(post.id.clone()).or_insert_with(|| Live::new([0.0; 4])).clone();
                if t.is_ig() {
                    let selected = i == t.reading && (t.moved || i != t.at);
                    ig_comment_card(s, post, width, i == t.at, selected, depth).drawn_rect_into(&card)
                } else {
                    let fill = if t.moved && i == t.reading { 0x15181c } else { 0 };
                    let slot = t.slot(&post.id);
                    x_post(s, post, width, if i == t.at { Place::Focus } else { Place::Thread }, Some(&slot))
                        .fill(Color::srgb(fill)).drawn_rect_into(&card)
                }
            }
            _ => el(),
        },
    ).on_visible_rows(|s: &mut Doom, range| { if let Some(t) = s.top_thread_mut() { t.visible = range; } s.hold_images(); false });
    let word = if t.loading {
        if t.posts.len() > 1 { "Loading more" } else if is_ig && depth == 1 { "Loading comments" } else { "Loading replies" }
    } else if !t.trouble.is_empty() {
        &t.trouble
    } else if t.posts.len() == t.at + 1 {
        if is_ig && depth == 1 { "No comments yet" } else { "No replies yet" }
    } else {
        ""
    };
    let foot = (!word.is_empty()).then(|| row().w(width).h(160.0).center().child(text(word.to_owned()).font(TextStyle::new(28.0, 500.0)).color(dim())));
    let pad_tail = (is_ig && t.posts.len() > 1).then(|| el().w(width).h(120.0));
    el().key("over").size(width, height).absolute(0.0, 0.0).fill(Color::srgb(0)).child(
        col().key(t.scroll_key()).w_full().h_full().scroll(ScrollSpec::default())
            .on_scroll_offset(move |p: ScrollPos| pos.set(([p.offset[1], p.max[1]], p.viewport[1])))
            .child(list).children(foot).children(pad_tail),
    )
}

fn viewer(s: &Doom, v: &Viewer, width: f32, height: f32) -> El {
    let m = &v.media[v.at];
    let scale = (width / m.w.max(1.0)).min(height / m.h.max(1.0));
    let (w, h) = ((m.w * scale).round(), (m.h * scale).round());
    let mut whole = photo(s, &m.image).size(w, h).absolute(((width - w) / 2.0).round(), ((height - h) / 2.0).round());
    if let Some(p) = s.players.get(&v.player()) {
        whole = whole.child(el().key("video").size(w, h).absolute(0.0, 0.0).video(p, SurfaceFit::Fill));
    }
    el().key("viewer").size(width, height).absolute(0.0, 0.0).fill(Color::srgb(0)).child(whole)
        .children((v.media.len() >= 2).then(|| text(format!("{} of {}", v.at + 1, v.media.len())).font(TextStyle::new(24.0, 500.0)).color(pale()).absolute(PAD, PAD)))
}

fn notice(s: &Doom) -> El {
    let name = s.set.source.name();
    let (title, detail) = match &s.feed().trouble {
        Trouble::SignedOut => (format!("Sign in to {name}"), "Open Accounts in the remote to sign in.".into()),
        Trouble::Failed(why) => (format!("{name} didn't load"), format!("{why}. Trying again shortly.")),
        Trouble::None => (format!("Loading {name}"), String::new()),
    };
    col().w_full().h_full().center().gap(18.0).px(80.0)
        .child(text(title).font(TextStyle::new(44.0, 650.0)).color(white()))
        .child(text(detail).font(TextStyle::new(28.0, 400.0)).color(dim()).wrap())
}

fn view(s: &Doom, cx: &mut Cx<Doom>) -> El {
    let ((width, height), source) = (cx.window_size(), s.set.source);
    let body = if s.feed().posts.is_empty() {
        notice(s)
    } else {
        let pos = s.pos.clone();
        let mut list = col().key(source.slug()).w_full().growth(GrowthSpec::default()).virtual_rows(
            s.feed().posts.len(), if source == Source::X { 900.0 } else { height },
            |s: &Doom, i| Cow::Borrowed(s.feed().posts[i].id.as_str()),
            move |s: &Doom, i| if source == Source::X {
                let post = &s.feed().posts[i];
                let tile = s.tiles.borrow_mut().entry(post.id.clone()).or_insert_with(|| Live::new([0.0; 4])).clone();
                let fill = if post.id == s.reading { 0x15181c } else { 0 };
                x_post(s, post, width, Place::Feed, None).fill(Color::srgb(fill)).drawn_rect_into(&tile)
            } else { reel(s, &s.feed().posts[i], width, height) },
        );
        if source == Source::Instagram { list = list.virtual_row_heights(move |_: &Doom, _| height); }
        let list = list.on_visible_rows(|s: &mut Doom, range| { s.feed_mut().visible = range; s.hold_images(); false });
        col().key(FEED).w_full().h_full().scroll(ScrollSpec::default())
            .on_scroll_offset(move |p: ScrollPos| pos.set(([p.offset[1], p.max[1]], p.viewport[1])))
            .child(list).offset(0.0, s.pulled.0)
            .offset_motion(if s.pulled.0 > 0.0 { Spring::new(0.09, 0.0) } else { Spring::new(0.45, 0.3) })
    };
    let warm = s.warm.iter().enumerate().map(|(i, url)| photo(s, url).size(1.0, 1.0).absolute(i as f32, height - 1.0));
    let busy = match s.opening {
        Some((_, Source::X, _)) => Some("Opening your post"),
        Some(_) => Some("Opening your reel"),
        None => (s.feed().restart && !s.feed().posts.is_empty()).then_some("Refreshing"),
    };
    let refreshing = busy.map(|words| {
        row().key("refreshing").w(width).absolute(0.0, 40.0).justify_center().child(
            row().px(34.0).py(18.0).gap(16.0).items_center().radius(40.0).fill(Color::srgba(0x0000_00d0))
                .child(icon(&icons::REFRESH, 28.0).color(white()))
                .child(text(words).font(TextStyle::new(28.0, 600.0)).color(white())),
        )
    });
    let pulled = (s.pulled.0 > 0.0).then(|| {
        let part = (s.pulled.0 / ENOUGH).min(1.0);
        let (fill, ink) = if part < 1.0 { (Color::srgb(0x1f1f23), white()) } else { (white(), Color::srgb(0)) };
        row().key("pulled").w(width).absolute(0.0, s.pulled.0 / 2.0 - 48.0).justify_center().child(
            el().size(96.0, 96.0).radius(48.0).center().fill(fill).opacity(part).scale(0.5 + part * 0.5)
                .child(icon(&icons::REFRESH, 44.0).color(ink).rotate(s.pulled.0 / 60.0)),
        )
    });
    el().w_full().h_full().fill(Color::srgb(0))
        .child(body).children(warm)
        .children(s.top_thread().map(|t| thread(s, t, width, height)))
        .children(pulled)
        .children(s.viewer.as_ref().map(|v| viewer(s, v, width, height)))
        .children(refreshing)
        .children(s.face().map(|face| {
            el().key("face").size(52.0, 52.0).radius(26.0).fill(Color::srgba(0x0000_00c0))
                .absolute(width - 72.0, height - 72.0).child(avatar(s, &face, 44.0).absolute(4.0, 4.0))
        }))
        .children(s.flash.as_ref().map(|(act, _, n)| burst::burst(sign(*act), colour(*act), *n, 300.0, (width, height))))
        .children((s.volume_ends > 0.0).then(|| volume_bar(s, width)))
}

fn volume_bar(s: &Doom, width: f32) -> El {
    const LONG: f32 = 360.0;
    let level = f32::from(s.sound.as_ref().and_then(Sound::level).unwrap_or(0));
    let track = el().size(LONG, 12.0).radius(6.0).clip_rounded(6.0).fill(white().alpha(0.25))
        .child(el().size(LONG * level / 100.0, 12.0).absolute(0.0, 0.0).fill(white()));
    row().key("volume").w(width).absolute(0.0, 40.0).justify_center().child(
        row().px(34.0).py(20.0).gap(22.0).items_center().radius(44.0).fill(Color::srgb(0x1f1f23))
            .child(icon(if level > 0.0 { &icons::SOUND } else { &icons::MUTED }, 32.0).color(white()))
            .child(track)
            .child(text(format!("{level:.0}")).font(TextStyle::new(28.0, 600.0)).color(white()).w(54.0)),
    )
}

fn poll(s: &mut Doom, clock: f64, tx: &mut Tx) -> bool {
    let dt = (clock - s.clock).max(0.0);
    // What starts to move does so from now, not from when the window last had something to do; and
    // a frame that came late is no reason to jump.
    let dt = dt.min(if s.moving { 0.034 } else { 1.0 / 60.0 });
    s.clock = clock;
    let mut changed = false;
    for msg in s.inbox.iter().flat_map(Receiver::try_iter).collect::<Vec<_>>() {
        changed = true;
        match msg {
            Msg::Feed(ev) => s.receive(ev, tx),
            Msg::Remote(cmd) => s.command(&cmd, tx),
            Msg::Heard => {}
            Msg::Shared(src, id, n, done) => s.shared(src, &id, n, done),
            Msg::WarmLoaded { other, feed, seen, hidden } => {
                if s.feeds[other.index()].posts.is_empty() { s.feeds[other.index()] = feed; }
                for id in seen.order { s.seen.add(&id); }
                s.seen.changed = false;
                s.hidden.extend(hidden);
            }
        }
    }
    if s.flash.as_ref().is_some_and(|f| clock - f.1 > burst::LASTS) { s.flash = None; changed = true; }
    if s.pulled.0 > 0.0 {
        if clock > s.pulled.1 + 6.0 { s.pulled.0 = 0.0; changed = true; } else { tx.wake_at(s.pulled.1 + 6.1); }
    }
    if s.unsaid { s.publish(); }
    if let Some((_, at)) = s.leaning {
        if clock > at + 6.0 { s.lean(0.0); } else { tx.wake_at(at + 6.1); }
    }
    if s.volume_ends > 0.0 {
        if clock > s.volume_ends { s.volume_ends = 0.0; changed = true; } else { tx.wake_at(s.volume_ends + 0.01); }
    }
    if s.opening.is_some_and(|o| clock - o.2 > LINK_WAIT) {
        (s.opening, s.note) = (None, "That took too long. Share it again".into());
        changed = true;
    }
    s.request();
    s.look_ahead(tx);
    s.more_comments();
    s.find_place();
    s.look();
    changed |= s.read_on();
    changed |= s.direct_videos();
    changed |= s.warm_up();
    let moving = s.scroll(dt, tx);
    s.moving = moving;
    let sec = s.playing().map_or(0, |p| p.time().max(0.0) as u32);
    if changed { s.now = unix_now(); }
    if changed || s.unsaid || sec != s.last_time_sec || s.current().is_some_and(|p| p.id != s.said) {
        s.last_time_sec = sec;
        s.publish();
    }
    if clock < GPU_READY { tx.wake_at(GPU_READY); }
    else if s.parked.load(Ordering::Relaxed) {}
    else if moving { tx.wake_at(clock); }
    else { tx.wake_after(Duration::from_millis(250)); }
    changed
}

fn setup(s: &mut Doom, waker: Waker) {
    let (tx, rx): (Sender<Msg>, _) = channel();
    (s.inbox, s.outbox, s.waker) = (Some(rx), Some(tx.clone()), Some(waker.clone()));
    s.images = Some(ImageCache::new(waker.clone()).with_default_limits(ImageLimits::new().with_gpu_only(true)));
    // Warm-load inactive feed, seen.json, and hidden.json off the startup critical path.
    let other = if s.set.source == Source::X { Source::Instagram } else { Source::X };
    let other_dir = s.active_dir(other).map(str::to_owned);
    let (warm_tx, warm_wake) = (tx.clone(), waker.clone());
    std::thread::spawn(move || {
        let feed = Feed::restore(other, other_dir.as_deref());
        let seen = Seen::load();
        let hidden = std::fs::read(hidden_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let _ = warm_tx.send(Msg::WarmLoaded { other, feed, seen, hidden });
        warm_wake();
    });
    if std::env::var_os("DOOM_OFFLINE").is_none() {
        let (feed_tx, wake) = (tx.clone(), waker.clone());
        s.engine = Some(engine::start(move |ev| { let _ = feed_tx.send(Msg::Feed(ev)); wake(); }).0);
    }
    let (heard, wake) = (tx.clone(), waker.clone());
    let sound = Sound::start(move || { let _ = heard.send(Msg::Heard); wake(); });
    sound.ask();
    s.sound = Some(sound);
    s.publish();
    let (board, parked) = (s.board.clone(), s.parked.clone());
    let act = move |command: &str| {
        // The window comes and goes before it even hears of it.
        let open = command == "open" || command.starts_with("link:");
        if open || matches!(command, "quit" | "exit") {
            let was = parked.swap(!open, Ordering::Relaxed);
            board.open(open);
            if open { stage::show(); } else if !was { stage::hide(); }
        }
        let _ = tx.send(Msg::Remote(command.to_owned()));
        waker();
    };
    if let Err(e) = remote::listen(s.board.clone(), act) { eprintln!("The remote can't reach this window: {e}"); }
}

fn on_key(s: &mut Doom, event: &KeyEvent, tx: &mut Tx) -> bool {
    let command = match &event.key {
        Key::Down | Key::PageDown => "next",
        Key::Up | Key::PageUp => "prev",
        Key::Escape if s.viewer.is_some() => "view",
        Key::Escape if !s.threads.is_empty() => "back",
        Key::Escape => "quit",
        Key::Tab => "switch",
        Key::Right => "faster",
        Key::Left => "slower",
        Key::Text(t) => match t.as_str() {
            " " => "pause", "j" => "next", "k" => "prev", "a" => "auto", "m" => "mute",
            "+" | "=" => "louder", "-" => "quieter", "v" => "view", "t" => "thread",
            "r" => "refresh", "1" => "x", "2" => "ig", "q" => "quit", _ => return false,
        },
        _ => return false,
    };
    s.command(command, tx);
    true
}

pub fn run(parked: bool) {
    std::thread::spawn(prune_photos);
    if !parked { stage::show(); }
    let app_id = std::env::var("DOOM_APP_ID").unwrap_or_else(|_| "doomscroller".to_owned());
    let spec = AppSpec { setup: Some(setup), poll: Some(poll), on_key: Some(on_key), ..AppSpec::without_init("Doomscroller", (1080.0, 1920.0), view) };
    let app = spec
        .with_init(move || Doom::new(parked))
        .app_id(app_id)
        .image_gpu_budget(Some(GpuBudget { resident: 16 << 20, volatile: 8 << 20 }))
        .keep_awake(true);
    crate::bench_log::attach(app).run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_post_comes_next_and_the_feed_carries_on() {
        let post = |id: &str| Post { id: id.into(), ..Post::default() };
        let order = |f: &Feed| f.posts.iter().map(|p| p.id.clone()).collect::<String>();
        let mut feed = Feed::default();
        feed.add(["a", "b", "c", "d"].map(post).into());
        feed.put_after(Some("b"), post("n"));
        assert_eq!((order(&feed).as_str(), feed.visible.clone()), ("abncd", 2..3));
        feed.put_after(Some("n"), post("d"));
        assert_eq!((order(&feed).as_str(), feed.visible.clone()), ("abndc", 3..4));
        feed.put_after(Some("d"), post("a"));
        assert_eq!((order(&feed).as_str(), feed.visible.clone()), ("bndac", 3..4));
        feed.put_after(Some("a"), post("a"));
        assert_eq!((order(&feed).as_str(), feed.visible.clone()), ("bndac", 3..4));
        feed.add(vec![post("n"), post("e")]);
        assert_eq!(order(&feed), "bndace");
        let mut empty = Feed::default();
        empty.put_after(None, post("n"));
        assert_eq!((order(&empty).as_str(), empty.visible.clone()), ("n", 0..1));
    }

    #[test]
    fn seen_posts_make_way_for_new_ones() {
        let post = |id: &str| Post { id: id.to_owned(), ..Post::default() };
        let batch = || ["a", "b", "c", "d", "e", "f"].map(post).to_vec();
        let ids = |posts: Vec<Post>| posts.into_iter().map(|p| p.id).collect::<String>();
        let mut seen = Seen::default();
        seen.add("b");
        assert_eq!(ids(seen.sift(batch(), true)), "acdef");
        for id in ["a", "c", "d"] { seen.add(id); }
        assert_eq!(ids(seen.sift(batch(), false)), "ef");
        assert_eq!(ids(seen.sift(batch(), true)), "efabcd");
    }

    #[test]
    fn the_reading_line_reaches_every_post() {
        for max in [1.0, 900.0, 1900.0, 40_000.0] {
            let at = |o| reading_line(o, max, 1920.0);
            assert!(at(0.0) < 1.0 && at(max) > 1918.0);
            let mut last = 0.0;
            for i in 0..=1000 { let l = at(max * i as f32 / 1000.0); assert!((last..1920.0).contains(&l)); last = l; }
        }
    }

    #[test]
    fn a_press_lands_on_the_post_it_aimed_for() {
        for max in [300.0, 1900.0, 40_000.0] {
            for i in 0..=100 {
                let point = (max + 1919.0) * i as f32 / 100.0;
                let at = offset_for(point, max, 1920.0);
                assert!((0.0..=max).contains(&at) && (at + reading_line(at, max, 1920.0) - point).abs() < 12.0, "{max} {point} {at}");
            }
        }
    }

    #[test]
    fn a_fling_only_slows_down_and_lands_exactly() {
        let mut g = Glide::default();
        g.push(90.0); g.step(1.0 / 60.0);
        let before = g.left;
        g.fling(5000.0);
        let (mut at, mut last, mut frames) = (0.0, f64::INFINITY, 0.0);
        while g.left != 0.0 {
            let by = g.step(1.0 / 60.0);
            assert!(by >= 0.0 && by <= last + 4.0);
            (at, last, frames) = (at + by, by, frames + 1.0);
        }
        assert!((at - before - 5000.0).abs() <= 1.0 && frames / 60.0 < 2.2);
    }

    #[test]
    fn a_glide_lands_exactly_without_overshooting() {
        for hz in [30.0, 60.0, 120.0] {
            let mut g = Glide::default();
            g.push(1920.0);
            let (mut at, mut frames) = (0.0, 0.0);
            while g.left != 0.0 { let by = g.step(1.0 / hz); assert!(by >= 0.0 && by.fract() == 0.0); at += by; frames += 1.0; }
            assert_eq!(at, 1920.0);
            assert!(frames / hz < 0.6);
        }
    }
}
