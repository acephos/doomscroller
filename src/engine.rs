//! The feed engine: a hidden Chromium signed in as the owner, loading the real pages with their
//! photos and videos blocked. The app reads the feed responses those pages receive, over a private
//! pipe (no open debugging port), and freezes the pages between fetches.

use crate::accounts;
use crate::feed::{Act, Post, Source};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub enum Cmd {
    /// Open the source if needed and fetch its next posts.
    More(Source),
    /// Reload the source from the top.
    Refresh(Source),
    /// Press one of a post's own buttons, unless it is already that way.
    Act(Press),
    /// Read a post's own page on X: the whole thread.
    Thread { handle: String, id: String },
    /// Another account was picked for this site.
    Switched(Source),
    /// Find out the names of the accounts that don't have one yet.
    Names,
    /// Sign out the account in this folder.
    SignOut(Source, String),
}

#[derive(Clone)]
pub struct Press {
    pub source: Source,
    pub id: String,
    pub handle: String,
    pub act: Act,
    pub on: bool,
}

pub enum Event {
    /// The site didn't take a press.
    Refused(Press, String),
    /// The site wants the owner to prove something, so the app must leave it alone.
    Blocked(Source),
    Posts {
        source: Source,
        posts: Vec<Post>,
        fresh: bool,
    },
    /// The posts on the page of the one with this id, or why there are none.
    Thread(String, Result<Vec<Post>, String>),
    SignedOut(Source),
    Failed(Source, String),
    /// The fetch was given up, without anything being wrong.
    Dropped(Source),
    /// The list of accounts changed.
    Accounts,
}

pub enum In {
    Cmd(Cmd),
    Cdp(Value),
    /// The browser with this process id has gone.
    Closed(u32),
}

const MEDIA: &[&str] = &[
    "*video.twimg.com*",
    "*pbs.twimg.com*",
    "*://scontent*",
    "*.mp4*",
    "*://*.fna.fbcdn.net*",
];
/// How long a page may sit without new feed data before it is frozen.
const IDLE: Duration = Duration::from_secs(4);
/// Reels to collect before the page is closed. Reopening it brings new ones, so the browser only
/// runs for a few seconds every few minutes: left open, the page takes a gigabyte and a whole core.
const BATCH: usize = 30;
const GIVE_UP: Duration = Duration::from_secs(25);

/// How long to look at what came before scrolling on: 4 to 9 seconds, never the same twice running.
fn pause(seed: Instant) -> Duration {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(seed);
    Duration::from_millis(4000 + hash % 5000)
}

/// Pages where a site asks its user to prove who they are.
const CHECKS: [&str; 4] = [
    "/challenge",
    "/checkpoint",
    "/accounts/suspended",
    "/account/access",
];

const MISSING: &str = "Hidden here only: Instagram's website has no Not interested";

fn wants_owner(path: &str) -> bool {
    CHECKS.iter().any(|check| path.starts_with(check))
}

fn page_of(press: &Press) -> String {
    let Press { id, handle, .. } = press;
    match (press.source, press.act) {
        (Source::Instagram, Act::Follow) => format!("https://www.instagram.com/{handle}/"),
        // The menu with Not interested belongs to the reels player.
        (Source::Instagram, Act::NotInterested) => format!("https://www.instagram.com/reels/{id}/"),
        (Source::Instagram, _) => format!("https://www.instagram.com/reel/{id}/"),
        (Source::X, Act::Follow) => format!("https://x.com/{handle}"),
        (Source::X, _) => format!("https://x.com/{handle}/status/{id}"),
    }
}

/// X names its buttons only for screen readers: "171 Likes. Like", with `aria-pressed` saying whether
/// it is on, and "Follow @name" or "Following @name". A refusal shows up as an alert.
fn x_script(press: &Press) -> String {
    let find = if press.act == Act::Follow {
        format!(
            "[...document.querySelectorAll('button, [role=button]')].find(e =>
                /^(un)?follow(ing)? @/i.test(label(e)) && label(e).toLowerCase().endsWith({:?}))",
            format!("@{}", press.handle.to_lowercase())
        )
    } else {
        let word = if press.act == Act::Like { "like" } else { "repost" };
        format!(
            "[...([...document.querySelectorAll('article')].find(a => a.querySelector('a[href*=\"/status/{}\"]'))
                ?.querySelectorAll('[aria-pressed]') || [])].find(e => label(e).toLowerCase().includes('{word}'))",
            press.id
        )
    };
    let is_on = if press.act == Act::Follow {
        "!/^follow @/i.test(label(button))"
    } else {
        "button.getAttribute('aria-pressed') === 'true'"
    };
    format!(
        "mayPress => {{
            if ({checks}.some(c => location.pathname.startsWith(c))) return 'blocked';
            const label = e => e.getAttribute('aria-label') || '';
            const alert = [...document.querySelectorAll('[role=alert], [role=status]')]
                .map(e => e.innerText.trim().split('\\n')[0])
                .find(t => /suspend|not permitted|unable|try again|went wrong|limit/i.test(t));
            if (alert && !mayPress) return 'said ' + alert;
            const button = {find};
            if (!button) return 'wait';
            if (({is_on}) === {on}) return 'done';
            if (!mayPress) {{
                const sure = [...document.querySelectorAll('[role=menuitem], [role=dialog] button, [role=alertdialog] button')]
                    .find(e => /^(repost|undo repost|unfollow.*)$/i.test(e.innerText.trim()));
                if (sure) sure.click();
                return 'wait';
            }}
            // The page shows its buttons a moment before they do anything.
            if (!Object.keys(button).some(k => k.startsWith('__react'))) return 'wait';
            button.click();
            return 'pressed';
        }}",
        checks = json!(CHECKS),
        on = press.on,
    )
}

/// A function of `mayPress` that answers "done" if the button is as wanted, "pressed" if it just
/// pressed it, "blocked" if the site wants the owner, and "wait" otherwise.
fn press_script(press: &Press) -> String {
    if press.source == Source::X {
        return x_script(press);
    }
    if press.act == Act::NotInterested {
        // Opens the More menu and looks for the choice; "missing" if the menu doesn't have it.
        return format!(
            "mayPress => {{
                if ({checks}.some(c => location.pathname.startsWith(c))) return 'blocked';
                const item = t => [...document.querySelectorAll('button, a, [role=button], [role=menuitem]')]
                    .find(e => e.innerText.trim().toLowerCase() === t);
                const choice = item('not interested');
                if (!mayPress) return choice ? 'wait' : 'done';
                if (choice) {{ choice.click(); return 'pressed'; }}
                if (item('copy link')) return 'missing';
                const more = [...document.querySelectorAll('svg[aria-label=More]')]
                    .filter(e => e.getBoundingClientRect().height >= 20 && !e.closest('nav'))
                    .map(e => e.closest('[role=button], button'))[0];
                if (more && Date.now() - (window.doomMore || 0) > 3000) {{ window.doomMore = Date.now(); more.click(); }}
                return 'wait';
            }}",
            checks = json!(CHECKS),
        );
    }
    let (off, on, find) = match (press.source, press.act) {
        // Comments have like buttons too, but small ones.
        (Source::Instagram, act) if act != Act::Follow => {
            let (off, on) = match act {
                Act::Like => ("Like", "Unlike"),
                Act::Repost => ("Repost", "repost"),
                _ => ("Save", "Remove"),
            };
            // The undo of a repost has gone by several names, all with that word in them.
            let find = "l => [...document.querySelectorAll(l === 'repost'
                    ? 'svg[aria-label*=\"repost\" i]:not([aria-label=\"Repost\"])' : `svg[aria-label=\"${l}\"]`)]
                .filter(e => e.getBoundingClientRect().height >= 20)
                .map(e => e.closest('[role=button],button') || e.parentElement)[0]";
            (off, on, find)
        }
        (Source::Instagram, _) => (
            "Follow",
            "Following",
            "l => [...document.querySelectorAll('header button, header [role=button]')]
                .find(e => e.innerText.trim() === l || (l === 'Following' && e.innerText.trim() === 'Requested'))",
        ),
        (Source::X, _) => unreachable!("has a script of its own"),
    };
    let (from, to) = if press.on { (off, on) } else { (on, off) };
    // Only unfollowing asks "are you sure".
    format!(
        "mayPress => {{
            if ({checks}.some(c => location.pathname.startsWith(c))) return 'blocked';
            const find = {find};
            const sure = [...document.querySelectorAll('[role=dialog] button, [role=dialog] [role=button]')]
                .find(e => e.innerText.trim() === 'Unfollow');
            if (sure && !mayPress) {{ sure.click(); return 'wait'; }}
            if (find({to:?})) return 'done';
            const button = find({from:?});
            if (!button || !mayPress) return 'wait';
            button.click();
            return 'pressed';
        }}",
        checks = json!(CHECKS),
    )
}

#[derive(Clone)]
pub struct Handle(Sender<In>);

impl Handle {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.0.send(In::Cmd(cmd));
    }
}

/// Starts the engine thread. Chromium itself only starts with the first command.
pub fn start(out: impl Fn(Event) + Send + 'static) -> (Handle, JoinHandle<()>) {
    let (bus_tx, bus) = channel();
    let handle = Handle(bus_tx.clone());
    let engine = Engine {
        bus,
        bus_tx,
        out: Box::new(out),
        browser: None,
        dir: String::new(),
        no_dislike: false,
        tabs: HashMap::new(),
        asked: HashSet::new(),
    };
    (handle, std::thread::spawn(move || engine.run()))
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

pub struct Browser {
    child: Child,
    stdin: ChildStdin,
    pending: Pending,
    next_id: u64,
}

impl Browser {
    pub fn launch(dir: &Path, bus: Sender<In>) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        // Chromium speaks the protocol on fds 3 and 4, so hand it our pipes there.
        let mut child = Command::new("sh")
            .args([
                "-c",
                r#"exec "$@" 3<&0 4>&1 0</dev/null 1>/dev/null 2>&1"#,
                "sh",
            ])
            .arg("/usr/lib/chromium/chromium")
            .arg(format!("--user-data-dir={}", dir.display()))
            .args([
                "--remote-debugging-pipe",
                "--class=doom-engine",
                "--ozone-platform=wayland",
                "--password-store=gnome-libsecret",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-sync",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-backgrounding-occluded-windows",
                "--disable-renderer-backgrounding",
                "--process-per-site",
                "--mute-audio",
                // Photos and videos are blocked, so this is plenty.
                "--disk-cache-size=50000000",
                "--window-size=1080,1600",
                "about:blank",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Chromium did not start: {e}"))?;
        let stdin = child.stdin.take().ok_or("no pipe to Chromium")?;
        let stdout = child.stdout.take().ok_or("no pipe from Chromium")?;
        let pid = child.id();
        let pending = Pending::default();
        let waiting = pending.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::with_capacity(1 << 16, stdout);
            let mut buf = Vec::new();
            while reader.read_until(0, &mut buf).is_ok_and(|n| n > 0) {
                if let Ok(msg) = serde_json::from_slice::<Value>(&buf[..buf.len() - 1]) {
                    match msg["id"]
                        .as_u64()
                        .and_then(|id| waiting.lock().unwrap().remove(&id))
                    {
                        Some(reply) => drop(reply.send(msg)),
                        None => drop(bus.send(In::Cdp(msg))),
                    }
                }
                buf.clear();
            }
            waiting.lock().unwrap().clear();
            let _ = bus.send(In::Closed(pid));
        });
        Ok(Self {
            child,
            stdin,
            pending,
            next_id: 1,
        })
    }

    /// Opens an empty page and returns its target and session.
    pub fn page(&mut self) -> Result<(String, String), String> {
        let target = self.call(None, "Target.createTarget", json!({"url": "about:blank"}))?;
        let attached = self.call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )?;
        let word = |v: &Value| v.as_str().map(str::to_owned).ok_or("no browser session");
        Ok((word(&target["targetId"])?, word(&attached["sessionId"])?))
    }

    pub fn signed_in(&mut self, source: Source) -> Result<bool, String> {
        let cookies = self.call(None, "Storage.getCookies", json!({}))?;
        let (domain, name) = source.session_cookie();
        Ok(cookies["cookies"].as_array().is_some_and(|all| {
            all.iter().any(|c| {
                c["name"] == name && c["domain"].as_str().is_some_and(|d| d.ends_with(domain))
            })
        }))
    }

    /// Runs a script and returns the text it gives.
    pub fn ask(&mut self, session: &str, js: &str) -> Result<String, String> {
        let reply = self.call(Some(session), "Runtime.evaluate", json!({"expression": js}))?;
        let value = reply.pointer("/result/value").and_then(Value::as_str);
        Ok(value.unwrap_or_default().to_owned())
    }

    pub fn close(mut self) {
        let _ = self.call(None, "Browser.close", json!({}));
        let _ = self.child.wait();
    }

    pub fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            msg["sessionId"] = session.into();
        }
        let mut bytes = msg.to_string().into_bytes();
        bytes.push(0);
        self.stdin
            .write_all(&bytes)
            .and_then(|()| self.stdin.flush())
            .map_err(|e| e.to_string())?;
        let mut reply = rx
            .recv_timeout(Duration::from_secs(15))
            .map_err(|_| format!("{method} got no answer"))?;
        match reply.get("error") {
            Some(error) => Err(format!("{method}: {}", error["message"])),
            None => Ok(reply["result"].take()),
        }
    }
}

struct Tab {
    session: String,
    frozen: bool,
    /// A fetch the app is waiting for: when it was asked, and when the page was last nudged.
    waiting: Option<(Instant, Instant)>,
    last_data: Instant,
    /// Posts delivered since the app last asked.
    got: usize,
    /// Feed responses still downloading, by request id.
    loading: HashSet<String>,
    fresh: bool,
}

struct Engine {
    bus: Receiver<In>,
    bus_tx: Sender<In>,
    out: Box<dyn Fn(Event) + Send>,
    browser: Option<Browser>,
    /// The folder of the account the browser is running with.
    dir: String,
    /// The website turned out not to offer Not interested, so don't open pages to look for it.
    no_dislike: bool,
    tabs: HashMap<Source, Tab>,
    /// The accounts whose name was looked for, found or not.
    asked: HashSet<(Source, String)>,
}

impl Engine {
    fn run(mut self) {
        loop {
            match self.bus.recv_timeout(Duration::from_millis(500)) {
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(In::Cmd(Cmd::More(source))) => self.guard(source, |e| e.more(source)),
                Ok(In::Cmd(Cmd::Refresh(source))) => self.guard(source, |e| e.refresh(source)),
                Ok(In::Cmd(Cmd::Act(press))) if press.act == Act::NotInterested && self.no_dislike => {}
                Ok(In::Cmd(Cmd::Act(press))) => {
                    if let Err(e) = self.press(&press) {
                        self.no_dislike |= e == MISSING;
                        (self.out)(Event::Refused(press, e));
                    }
                    if self.tabs.is_empty() {
                        self.close();
                    }
                }
                Ok(In::Cmd(Cmd::Thread { handle, id })) => {
                    let posts = self.thread(&handle, &id);
                    (self.out)(Event::Thread(id, posts));
                    if self.tabs.is_empty() {
                        self.close();
                    }
                }
                Ok(In::Cmd(Cmd::Switched(source))) => {
                    self.shut(source);
                    (self.out)(Event::Dropped(source));
                }
                Ok(In::Cmd(Cmd::Names)) => self.names(),
                Ok(In::Cmd(Cmd::SignOut(source, dir))) => {
                    if accounts::current(source).is_some_and(|d| d == dir) {
                        self.shut(source);
                    }
                    let done = self.sign_out(source, &dir);
                    if self.tabs.is_empty() {
                        self.close();
                    }
                    match done {
                        Ok(()) => {
                            accounts::change(|list| accounts::remove(list, source, &dir));
                            if !accounts::load().iter().any(|a| a.dir == dir) {
                                if self.dir == dir {
                                    self.close();
                                }
                                let _ = std::fs::remove_dir_all(crate::data_dir().join(&dir));
                            }
                        }
                        Err(e) => (self.out)(Event::Failed(source, e)),
                    }
                    (self.out)(Event::Accounts);
                }
                Ok(In::Cdp(msg)) => self.on_event(&msg),
                // Not if it's an earlier one: a new browser may have started since.
                Ok(In::Closed(pid))
                    if self.browser.as_ref().is_some_and(|b| b.child.id() == pid) =>
                {
                    for (source, tab) in self.tabs.drain() {
                        if tab.waiting.is_some() {
                            (self.out)(Event::Failed(source, "The browser stopped".to_owned()));
                        }
                    }
                    if let Some(mut b) = self.browser.take() {
                        let _ = b.child.wait();
                    }
                }
                Ok(In::Closed(_)) => {}
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
        }
        self.close();
    }

    /// Also lets go of the profile, so another window can sign in with it.
    fn close(&mut self) {
        if let Some(b) = self.browser.take() {
            b.close();
        }
        for (source, tab) in self.tabs.drain() {
            if tab.waiting.is_some() {
                (self.out)(Event::Dropped(source));
            }
        }
    }

    /// Has the browser running with the account in `dir`, and no other.
    fn run_as(&mut self, dir: &str) -> Result<&mut Browser, String> {
        if self.dir != dir {
            self.close();
        }
        if self.browser.is_none() {
            let folder = crate::data_dir().join(dir);
            self.browser = Some(Browser::launch(&folder, self.bus_tx.clone())?);
            self.dir = dir.to_owned();
        }
        Ok(self.browser.as_mut().expect("just launched"))
    }

    /// Signs out on the site itself, then forgets the account here whatever the site did.
    fn sign_out(&mut self, source: Source, dir: &str) -> Result<(), String> {
        let browser = self.run_as(dir)?;
        let (target, session) = browser.page()?;
        if browser.signed_in(source)? {
            let _ = browser.call(
                Some(&session),
                "Page.navigate",
                json!({"url": source.logout()}),
            );
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_secs(10) && browser.signed_in(source)? {
                std::thread::sleep(Duration::from_millis(400));
                let _ = browser.ask(
                    &session,
                    "[...document.querySelectorAll('button, [role=button]')].find(e => /^log out$/i.test(e.innerText.trim()))?.click()",
                );
            }
        }
        let cookies = browser.call(None, "Storage.getCookies", json!({}))?;
        let (domain, _) = source.session_cookie();
        // The other site's account may share this folder and stays signed in.
        for cookie in cookies["cookies"].as_array().into_iter().flatten() {
            if cookie["domain"].as_str().is_some_and(|d| d.ends_with(domain)) {
                browser.call(
                    Some(&session),
                    "Network.deleteCookies",
                    json!({"name": cookie["name"], "domain": cookie["domain"], "path": cookie["path"]}),
                )?;
            }
        }
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        Ok(())
    }

    /// Finds out whose account this is and what they look like, once.
    fn learn(&mut self, source: Source) {
        let unknown = |a: &accounts::Account| a.source == source && a.on && a.unknown();
        if !accounts::load().iter().any(unknown) {
            return;
        }
        let (Some(tab), Some(browser)) = (self.tabs.get(&source), &mut self.browser) else {
            return;
        };
        let found = browser.ask(&tab.session, source.whoami()).unwrap_or_default();
        let handle = accounts::meet(source, &found);
        if !handle.is_empty() {
            accounts::change(|list| {
                for account in list.iter_mut().filter(|a| a.source == source && a.on) {
                    account.handle.clone_from(&handle);
                }
            });
            (self.out)(Event::Accounts);
        }
    }

    /// Opens each account without a name once, only to read it.
    fn names(&mut self) {
        let unnamed = accounts::load().into_iter().filter(accounts::Account::unknown);
        for account in unnamed.collect::<Vec<_>>() {
            if self.asked.insert((account.source, account.dir.clone()))
                && let Ok(handle) = self.name_of(&account)
                && !handle.is_empty()
            {
                accounts::change(|list| {
                    for a in list.iter_mut().filter(|a| a.source == account.source && a.dir == account.dir) {
                        a.handle.clone_from(&handle);
                    }
                });
                (self.out)(Event::Accounts);
            }
        }
        if self.tabs.is_empty() {
            self.close();
        }
    }

    fn name_of(&mut self, account: &accounts::Account) -> Result<String, String> {
        let browser = self.run_as(&account.dir)?;
        if !browser.signed_in(account.source)? {
            return Ok(String::new());
        }
        let (target, session) = browser.page()?;
        let mut found = String::new();
        let on = Some(session.as_str());
        browser.call(on, "Network.enable", json!({}))?;
        browser.call(on, "Network.setBlockedURLs", json!({"urls": MEDIA}))?;
        browser.call(on, "Page.navigate", json!({"url": account.source.home()}))?;
        let asked = Instant::now();
        while found.is_empty() && asked.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(400));
            found = browser.ask(&session, account.source.whoami()).unwrap_or_default();
        }
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        Ok(accounts::meet(account.source, &found))
    }

    /// Closes a page, and the browser with it if that was the last one.
    fn shut(&mut self, source: Source) {
        let Some(tab) = self.tabs.remove(&source) else {
            return;
        };
        if self.tabs.is_empty() {
            self.close();
        } else if let Some(browser) = &mut self.browser {
            let _ = browser.call(Some(&tab.session), "Page.close", json!({}));
        }
    }

    fn guard(&mut self, source: Source, f: impl FnOnce(&mut Self) -> Result<(), String>) {
        if let Err(e) = f(self) {
            (self.out)(Event::Failed(source, e));
        }
    }

    fn call(&mut self, source: Source, method: &str, params: Value) -> Result<Value, String> {
        let session = self.tabs.get(&source).map(|t| t.session.clone());
        self.browser.as_mut().ok_or("the browser is closed")?.call(
            session.as_deref(),
            method,
            params,
        )
    }

    fn signed_in(&mut self, source: Source) -> Result<bool, String> {
        match accounts::current(source) {
            Some(dir) => self.run_as(&dir)?.signed_in(source),
            None => Ok(false),
        }
    }

    fn open(&mut self, source: Source) -> Result<(), String> {
        let browser = self.browser.as_mut().ok_or("the browser is closed")?;
        let (_, session) = browser.page()?;
        let now = Instant::now();
        let tab = Tab {
            session,
            frozen: false,
            waiting: Some((now, now)),
            last_data: now,
            got: 0,
            loading: HashSet::new(),
            fresh: true,
        };
        self.tabs.insert(source, tab);
        self.call(source, "Network.enable", json!({}))?;
        self.call(source, "Page.enable", json!({}))?;
        self.call(source, "Network.setBlockedURLs", json!({"urls": MEDIA}))?;
        self.call(
            source,
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": true}),
        )?;
        self.call(source, "Page.navigate", json!({"url": source.home()}))?;
        Ok(())
    }

    fn more(&mut self, source: Source) -> Result<(), String> {
        if !self.tabs.contains_key(&source) {
            if !self.signed_in(source)? {
                if self.tabs.is_empty() {
                    self.close();
                }
                (self.out)(Event::SignedOut(source));
                return Ok(());
            }
            return self.open(source);
        }
        self.thaw(source)?;
        let now = Instant::now();
        if let Some(tab) = self.tabs.get_mut(&source) {
            tab.waiting = Some((now, now));
            tab.got = 0;
        }
        self.nudge(source)
    }

    fn refresh(&mut self, source: Source) -> Result<(), String> {
        if !self.tabs.contains_key(&source) {
            return self.more(source);
        }
        self.thaw(source)?;
        let now = Instant::now();
        if let Some(tab) = self.tabs.get_mut(&source) {
            tab.waiting = Some((now, now));
            tab.got = 0;
            tab.loading.clear();
            tab.fresh = true;
        }
        self.call(source, "Page.navigate", json!({"url": source.home()}))
            .map(drop)
    }

    /// Opens the post (or its author) in a tab of its own, presses the button as a person would,
    /// waits until the page shows it took, and closes the tab.
    fn press(&mut self, press: &Press) -> Result<(), String> {
        let name = press.source.name();
        if !self.signed_in(press.source)? {
            return Err(format!("Not signed in to {name}"));
        }
        let browser = self.browser.as_mut().ok_or("the browser is closed")?;
        let (id, session) = browser.page()?;
        let result = (|| {
            let mut call = |method: &str, params| browser.call(Some(&session), method, params);
            call("Network.enable", json!({}))?;
            call("Network.setBlockedURLs", json!({"urls": MEDIA}))?;
            call(
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
            )?;
            call("Page.navigate", json!({"url": page_of(press)}))?;
            let script = press_script(press);
            let asked = Instant::now();
            let (mut pressed, mut held) = (false, 0);
            while asked.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(250));
                let js = format!("({script})({})", !pressed);
                let reply = call("Runtime.evaluate", json!({"expression": js}));
                let state = reply.ok().and_then(|r| {
                    r.pointer("/result/value")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
                match state.as_deref() {
                    Some("pressed") => (pressed, held) = (true, 0),
                    // The page flips the button before its request is through, and flips it back
                    // if that fails.
                    Some("done") if !pressed || held == 6 => return Ok(()),
                    Some("done") => held += 1,
                    Some(said) if said.starts_with("said ") => return Err(format!("{name}: {}", &said[5..])),
                    Some("missing") => return Err(MISSING.to_owned()),
                    Some("blocked") => {
                        return Err(format!("{name} wants you to check the account"));
                    }
                    _ => held = 0,
                }
            }
            Err(format!("{name} didn't take that"))
        })();
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": id}));
        result
    }

    /// Opens a post's page in a tab of its own, only for as long as it takes to arrive. Its data is
    /// in the page itself, so nothing on it has to run.
    fn thread(&mut self, handle: &str, id: &str) -> Result<Vec<Post>, String> {
        if !self.signed_in(Source::X)? {
            return Err("Not signed in to X".to_owned());
        }
        let browser = self.browser.as_mut().ok_or("the browser is closed")?;
        let (target, session) = browser.page()?;
        let result = (|| {
            let mut call = |method: &str, params| browser.call(Some(&session), method, params);
            call("Network.enable", json!({}))?;
            call("Network.setBlockedURLs", json!({"urls": MEDIA}))?;
            let url = format!("https://x.com/{handle}/status/{id}");
            let page = call("Page.navigate", json!({"url": url}))?;
            let request = json!({"requestId": page["loaderId"]});
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(150));
                // An error until the whole page is here.
                let Ok(body) = call("Network.getResponseBody", request.clone()) else { continue };
                let posts = crate::feed::thread(body["body"].as_str().unwrap_or_default());
                if !posts.is_empty() {
                    return Ok(posts);
                }
                let at = call(
                    "Runtime.evaluate",
                    json!({"expression": "document.readyState === 'complete' ? location.pathname : ''"}),
                )?;
                match at.pointer("/result/value").and_then(Value::as_str) {
                    Some(path) if wants_owner(path) => return Err("X wants you to check the account".to_owned()),
                    Some(path) if !path.is_empty() => return Err("X didn't show the replies".to_owned()),
                    _ => {}
                }
            }
            Err("X took too long".to_owned())
        })();
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        result
    }

    fn thaw(&mut self, source: Source) -> Result<(), String> {
        if self.tabs.get(&source).is_some_and(|t| t.frozen) {
            self.call(
                source,
                "Page.setWebLifecycleState",
                json!({"state": "active"}),
            )?;
            if let Some(tab) = self.tabs.get_mut(&source) {
                tab.frozen = false;
            }
        }
        Ok(())
    }

    /// Scrolls the hidden page to its end, so the page asks its site for more.
    fn nudge(&mut self, source: Source) -> Result<(), String> {
        let js = match source {
            Source::X => {
                "window.scrollTo(0, 0); window.scrollTo(0, document.documentElement.scrollHeight)"
            }
            Source::Instagram => {
                "(() => { let best = document.scrollingElement;
                  for (const e of document.querySelectorAll('main, main div'))
                    if (e.scrollHeight > e.clientHeight + 200 && e.clientHeight > 300
                        && /auto|scroll/.test(getComputedStyle(e).overflowY)) { best = e; break; }
                  best.scrollTo({ top: best.scrollHeight, behavior: 'instant' }); })()"
            }
        };
        self.call(source, "Runtime.evaluate", json!({"expression": js}))
            .map(drop)
    }

    fn on_event(&mut self, msg: &Value) {
        let Some(session) = msg["sessionId"].as_str() else {
            return;
        };
        let Some(source) = self
            .tabs
            .iter()
            .find(|(_, t)| t.session == session)
            .map(|(s, _)| *s)
        else {
            return;
        };
        let params = &msg["params"];
        let request = params["requestId"].as_str().unwrap_or_default();
        match msg["method"].as_str().unwrap_or_default() {
            "Network.responseReceived" => {
                if params
                    .pointer("/response/url")
                    .and_then(Value::as_str)
                    .is_some_and(|u| source.wants(u))
                    && let Some(tab) = self.tabs.get_mut(&source)
                {
                    tab.loading.insert(request.to_owned());
                }
            }
            "Network.loadingFailed" => {
                if let Some(tab) = self.tabs.get_mut(&source) {
                    tab.loading.remove(request);
                }
            }
            "Network.loadingFinished" => {
                if self
                    .tabs
                    .get_mut(&source)
                    .is_some_and(|t| t.loading.remove(request))
                {
                    let body = self.call(
                        source,
                        "Network.getResponseBody",
                        json!({"requestId": request}),
                    );
                    if let Ok(text) = body
                        .as_ref()
                        .map(|b| b["body"].as_str().unwrap_or_default())
                    {
                        self.deliver(source, text);
                    }
                }
            }
            // Instagram ships its first reels inside the page itself.
            "Page.loadEventFired" if source == Source::Instagram => {
                let js = r#"JSON.stringify([...document.querySelectorAll('script[type="application/json"]')]
                    .map(s => s.textContent).filter(t => t.includes('video_versions')).map(t => JSON.parse(t)))"#;
                if let Ok(reply) = self.call(source, "Runtime.evaluate", json!({"expression": js}))
                    && let Some(text) = reply.pointer("/result/value").and_then(Value::as_str)
                {
                    self.deliver(source, text);
                }
            }
            _ => {}
        }
    }

    fn deliver(&mut self, source: Source, text: &str) {
        // Some Instagram responses are several JSON documents, one per line.
        let mut posts = Vec::new();
        for doc in serde_json::Deserializer::from_str(text).into_iter::<Value>() {
            let Ok(doc) = doc else { break };
            posts.extend(source.parse(&doc));
        }
        if posts.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.get_mut(&source) else {
            return;
        };
        let now = Instant::now();
        tab.got += posts.len();
        tab.waiting = (source == Source::Instagram && tab.got < BATCH).then_some((now, now));
        tab.last_data = now;
        let fresh = std::mem::take(&mut tab.fresh);
        (self.out)(Event::Posts {
            source,
            posts,
            fresh,
        });
    }

    fn tick(&mut self) {
        let now = Instant::now();
        for source in Source::ALL {
            let Some(tab) = self.tabs.get_mut(&source) else {
                continue;
            };
            match tab.waiting {
                // Fewer than a batch, but enough for now.
                Some((asked, _)) if now - asked > GIVE_UP && tab.got > 0 => {
                    tab.waiting = None;
                }
                Some((asked, _)) if now - asked > GIVE_UP => {
                    tab.waiting = None;
                    self.guard(source, |e| {
                        let at = e.call(
                            source,
                            "Runtime.evaluate",
                            json!({"expression": "location.pathname"}),
                        )?;
                        let path = at.pointer("/result/value").and_then(Value::as_str);
                        if path.is_some_and(wants_owner) {
                            (e.out)(Event::Blocked(source));
                            Ok(())
                        } else if e.signed_in(source)? {
                            Err(format!("{} sent no new posts", source.name()))
                        } else {
                            e.shut(source);
                            (e.out)(Event::SignedOut(source));
                            Ok(())
                        }
                    });
                }
                Some((asked, nudged)) if now - nudged > pause(nudged) => {
                    tab.waiting = Some((asked, now));
                    let _ = self.nudge(source);
                }
                None if source == Source::Instagram && now - tab.last_data > IDLE => {
                    self.learn(source);
                    self.shut(source);
                }
                None if !tab.frozen && tab.loading.is_empty() && now - tab.last_data > IDLE => {
                    tab.frozen = true;
                    self.learn(source);
                    let _ = self.call(
                        source,
                        "Page.setWebLifecycleState",
                        json!({"state": "frozen"}),
                    );
                }
                _ => {}
            }
        }
    }
}
