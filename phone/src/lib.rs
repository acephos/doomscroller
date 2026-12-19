//! The remote for the doomscroller on the Mac mini, as a native Android app.

#![forbid(unsafe_code)]

mod accounts;
mod net;

use net::News;
use rune::{
    App, AppSpec, Color, Cx, Drag, El, Haptic, Image, ImageCache, ImpactStrength, Key, KeyEvent, Phase,
    SecretInput, TextEdit, TextStyle, Tx, Waker, col, el, row, text,
};
use serde::Deserialize;
use std::sync::mpsc::{Receiver, Sender, channel};

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default)]
pub struct Status {
    open: bool,
    source: String,
    auto: bool,
    muted: bool,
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
}

const GAP: f32 = 10.0;

fn white() -> Color {
    Color::srgb(0xf2f2f2)
}
fn dim() -> Color {
    Color::srgb(0x8e8e93)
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
    fn tap(&mut self, command: &str, tx: &mut Tx) {
        tx.haptic(Haptic::Impact(ImpactStrength::Light));
        let s = &mut self.status;
        let mut send = command.to_owned();
        match command {
            "x" | "ig" => s.source = command.to_owned(),
            "auto" => s.auto = !s.auto,
            "mute" => s.muted = !s.muted,
            "pause" => s.paused = !s.paused,
            "open" => s.open = true,
            "quit" => s.open = false,
            "accounts" => {
                self.choosing = true;
                return;
            }
            "view" => {
                let Some(post) = s.post.as_ref().filter(|p| p.media > 0) else {
                    return;
                };
                send = format!("view:{}", post.id);
                s.viewing = usize::from(s.viewing == 0);
            }
            "like" | "repost" | "follow" | "interested" => {
                let Some(post) = &mut s.post else { return };
                let on = match command {
                    "like" => &mut post.liked,
                    "repost" => &mut post.reposted,
                    "follow" => &mut post.following,
                    _ => &mut post.interested,
                };
                *on = !*on;
                // Names the post, so a feed that has moved on can't get the wrong one.
                send = format!("{command}:{}", post.id);
            }
            _ => {}
        }
        self.send(send);
    }

    fn drag(&mut self, d: &mut Drag, tx: &mut Tx) {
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
                        d.data = d.dy;
                        self.send(format!("by-{by}"));
                    }
                }
            }
            Phase::Up if !d.cancelled => {
                if d.dy.abs() < 10.0 && d.dx.abs() < 10.0 {
                    self.tap(if self.status.open { "pause" } else { "open" }, tx);
                } else if !follows && self.status.open && along.abs() > 24.0 {
                    self.tap(if along < 0.0 { "next" } else { "prev" }, tx);
                }
            }
            Phase::Up => {}
        }
    }
}

fn button(label: &str, w: f32, h: f32, on: bool, command: &'static str) -> El {
    let (fill, pressed, ink) = if on {
        (white(), Color::srgb(0xc7c7cc), Color::srgb(0))
    } else {
        (Color::srgb(0x1c1c1e), Color::srgb(0x3a3a3c), white())
    };
    el().key(command)
        .role("button")
        .label(label)
        .size(w, h)
        .center()
        .radius(16.0)
        .fill(fill)
        .press_fill(pressed)
        .on_press(move |s: &mut Remote, tx: &mut Tx| s.tap(command, tx))
        .child(text(label.to_owned()).font(TextStyle::new(if w < 110.0 { 15.0 } else { 17.0 }, 600.0)).color(ink))
}

fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn pad(s: &Remote, w: f32, h: f32) -> El {
    let line = |t: String, size: f32, weight: f32, color: Color| {
        text(t)
            .font(TextStyle::new(size, weight).lh(size * 1.35))
            .color(color)
            .w(w - 40.0)
            .wrap()
    };
    let mut body = col().w(w).h(h).padding(20.0).gap(8.0);
    let st = &s.status;
    if !s.online {
        let (title, detail) = if s.tried {
            ("Can't reach the computer", "Check that Tailscale is on, and the address under Accounts. Tap to try again.")
        } else {
            ("Connecting", "")
        };
        body = body
            .justify_center()
            .child(line(title.into(), 24.0, 650.0, white()))
            .child(line(detail.into(), 16.0, 400.0, dim()));
    } else if !st.open {
        body = body
            .justify_center()
            .child(line("Tap to open".into(), 24.0, 650.0, white()));
    } else {
        if let Some(post) = &st.post {
            body = body
                .child(line(post.author.clone(), 22.0, 650.0, white()).max_lines(1))
                .child(line(
                    format!("@{} · {} likes", post.handle, count(post.likes)),
                    15.0,
                    400.0,
                    dim(),
                ))
                .child(line(post.text.clone(), 17.0, 400.0, white()).max_lines(5));
        } else if st.signed_out {
            body = body.child(line("Not signed in".into(), 22.0, 650.0, white()));
        }
        let media = st.post.as_ref().map_or(0, |p| p.media);
        let hint = if !st.note.is_empty() {
            st.note.clone()
        } else if st.viewing > 0 && media > 1 {
            format!("{} of {media}, swipe for the next", st.viewing)
        } else if st.viewing > 0 {
            "Swipe to go back to the feed".into()
        } else if st.paused {
            "Paused, tap to play".into()
        } else {
            "Swipe to scroll, tap to pause".into()
        };
        body = body
            .child(rune::spacer())
            .child(line(hint, 15.0, 500.0, if st.note.is_empty() { dim() } else { Color::srgb(0xff9f0a) }));
    }
    el().key("pad")
        .role("button")
        .label("Scroll pad")
        .size(w, h)
        .radius(24.0)
        .fill(Color::srgb(0x111113))
        .press_fill(Color::srgb(0x18181b))
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
        .touch_drags_at_once()
        .child(body)
}

fn view(s: &Remote, cx: &mut Cx<Remote>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let (width, height) = cx.window_size();
    let w = width - left - right - 24.0;
    let h = height - top - bottom - 24.0;
    let root = col()
        .w_full()
        .h_full()
        .fill(Color::srgb(0))
        .pt(top + 12.0)
        .pl(left + 12.0)
        .gap(GAP);
    if let Some(page) = &s.page {
        let keyboard = (cx.keyboard_inset() - bottom).max(0.0);
        return root.child(accounts::sign_in(s, page, w, h, keyboard));
    }
    if s.asking {
        return root.child(accounts::address(s, w));
    }
    if s.choosing {
        return root.child(accounts::list(s, w, h));
    }
    let quarter = (w - GAP * 3.0) / 4.0;
    let half = (w - GAP) / 2.0;
    let st = &s.status;
    let post = st.post.clone().unwrap_or_default();
    // Three rows of 58, the tall row of 76 and the gaps between five rows.
    let pad_h = (h - 58.0 * 3.0 - 76.0 - GAP * 4.0).max(120.0);
    let line = |buttons: [(&str, bool, &'static str); 4], h: f32| {
        row().gap(GAP).children(buttons.map(|(label, on, command)| button(label, quarter, h, on, command)))
    };
    root.child(
        row()
            .gap(GAP)
            .child(button("X", half, 58.0, st.source == "x", "x"))
            .child(button("Instagram", half, 58.0, st.source == "ig", "ig")),
    )
    .child(pad(s, w, pad_h))
    .child(line(
        [
            (if post.liked { "Liked" } else { "Like" }, post.liked, "like"),
            (if post.reposted { "Reposted" } else { "Repost" }, post.reposted, "repost"),
            (if post.following { "Following" } else { "Follow" }, post.following, "follow"),
            ("Interested", post.interested, "interested"),
        ],
        76.0,
    ))
    .child(line(
        [
            ("View", st.viewing > 0, "view"),
            ("Slower", false, "slower"),
            ("Auto", st.auto, "auto"),
            ("Faster", false, "faster"),
        ],
        58.0,
    ))
    .child(line(
        [
            ("Sound", s.online && !st.muted, "mute"),
            ("Refresh", false, "refresh"),
            ("Accounts", false, "accounts"),
            ("Close", false, "quit"),
        ],
        58.0,
    ))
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

/// Only runs when the connection has news, so the app is idle between taps.
fn poll(s: &mut Remote, _clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    for news in s.inbox.iter().flat_map(Receiver::try_iter).collect::<Vec<_>>() {
        let online = !matches!(news, News::Offline);
        changed |= s.online != online || !s.tried;
        (s.online, s.tried) = (online, true);
        if let News::Page(page) = news {
            s.turn_to(page);
            changed = true;
        } else if let News::Status(status) = news
            && status != s.status
        {
            if !status.note.is_empty() && status.note != s.status.note {
                tx.haptic(Haptic::Notify(rune::HapticOutcome::Error));
            }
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
