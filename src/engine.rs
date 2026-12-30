//! Feed engine: fast direct-HTTP GraphQL/HTML replay using per-account captured sessions
//! (~250-600 ms, 0 Chromium RAM), with automatic self-healing Chromium CDP capture & action fallback.

use crate::accounts;
use crate::feed::{self, Act, Post, Source};
use crate::link::Link;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub enum Cmd {
    More(Source),
    Refresh(Source),
    Act(Press),
    Thread { handle: String, id: String, prefetch: bool },
    IgComments { reel_id: String, comment_id: Option<String>, after: Option<String>, prefetch: bool },
    /// One reel or post, by its link; the number comes back with the answer.
    Link(u64, Link),
    Switched(Source),
    Names,
    SignOut(Source, String),
}

#[derive(Clone)]
pub struct Press { pub source: Source, pub id: String, pub handle: String, pub act: Act, pub on: bool }

/// Posts, and where the next ones start.
pub type Page = (Vec<Post>, Option<String>);

pub enum Event {
    Refused(Press, String),
    Blocked(Source),
    Posts { source: Source, posts: Vec<Post>, fresh: bool },
    Thread(String, Result<Page, String>),
    /// The next page of a list of comments.
    Further(String, Result<Page, String>),
    Prefetched(String, Page),
    Linked(u64, Source, Result<Linked, String>),
    SignedOut(Source),
    Failed(Source, String),
    Dropped(Source),
    Accounts,
}

/// What a shared link led to.
pub enum Linked {
    /// The post, and the account to show it with.
    Post(String, Box<Post>),
    /// This account shared it and isn't signed in here; empty when nobody is.
    SignIn(String),
}

pub enum In { Cmd(Cmd), Cdp(Value), Closed(u32), ThreadFallback { handle: String, id: String, link: Option<u64> }, /** A finger on the sign-in page. */ Typed(String) }

const MEDIA: &[&str] = &["*video.twimg.com*", "*pbs.twimg.com*", "*://scontent*", "*.mp4*", "*://*.fna.fbcdn.net*"];
const CHECKS: [&str; 4] = ["/challenge", "/checkpoint", "/accounts/suspended", "/account/access"];
const MISSING: &str = "Hidden here only: Instagram's website has no Not interested";
const IDLE: Duration = Duration::from_secs(3);
const GIVE_UP: Duration = Duration::from_secs(22);
/// How long a site is left alone after it asks for fewer requests.
const EASE_OFF: Duration = Duration::from_secs(15 * 60);
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static EASED: Mutex<[Option<Instant>; 2]> = Mutex::new([None; 2]);
fn eased(source: Source) -> bool { EASED.lock().unwrap()[source.index()].is_some_and(|t| t.elapsed() < EASE_OFF) }
fn slow_down(source: Source) -> String { format!("{} asked for a break. Trying again in a few minutes", source.name()) }
/// Gives back the status unless it is fine, and remembers when a site wants a break.
fn check(source: Source, status: u16) -> Result<(), u16> {
    if status == 429 { EASED.lock().unwrap()[source.index()] = Some(Instant::now()); }
    if status == 200 { Ok(()) } else { Err(status) }
}

fn wants_owner(path: &str) -> bool { CHECKS.iter().any(|c| path.starts_with(c)) }

#[derive(Clone, Serialize, Deserialize, Default)]
struct ApiSession {
    cookie: String,
    #[serde(default)]
    feed: Option<CapturedReq>,
}

#[derive(Clone, Serialize, Deserialize)]
struct CapturedReq {
    url: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

impl ApiSession {
    /// The browser these cookies belong to.
    fn agent(&self) -> &str {
        self.feed.as_ref().and_then(|f| f.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))).map_or(UA, |(_, v)| v)
    }
    fn load(source: Source, dir: &str) -> Option<Self> {
        std::fs::read(accounts::api_path(source, dir)).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }
    fn save(&self, source: Source, dir: &str) {
        let path = accounts::api_path(source, dir);
        let tmp = path.with_extension("part");
        if let Ok(bytes) = serde_json::to_vec(self)
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&tmp)
            && f.write_all(&bytes).is_ok()
        {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// Persists cookies extracted from an active Chromium session (called after sign-in or fallback capture).
pub fn save_browser_cookies(browser: &mut Browser, source: Source, dir: &str) {
    if let Some(cookie) = browser.cookie_header(source) {
        let mut sess = ApiSession::load(source, dir).unwrap_or_default();
        sess.cookie = cookie;
        sess.save(source, dir);
    }
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(12))).max_idle_age(Duration::from_secs(90)).http_status_as_error(false).build().into())
}

/// Replaces or clears pagination cursor in an X JSON body or IG form-encoded `variables=...` body.
fn with_cursor(source: Source, req: &CapturedReq, cursor: Option<&str>) -> (String, Option<String>) {
    match source {
        Source::X => {
            if let Some(body) = &req.body && let Ok(mut j) = serde_json::from_str::<Value>(body) {
                if let Some(vars) = j.get_mut("variables").and_then(Value::as_object_mut) {
                    match cursor {
                        Some(c) => { vars.insert("cursor".into(), c.into()); }
                        None => { vars.remove("cursor"); }
                    }
                    return (req.url.clone(), Some(j.to_string()));
                }
            }
            (req.url.clone(), req.body.clone())
        }
        Source::Instagram => {
            if let Some(body) = &req.body {
                let mut parts: Vec<String> = Vec::new();
                for pair in body.split('&') {
                    if let Some(enc) = pair.strip_prefix("variables=")
                        && let Ok(mut vars) = serde_json::from_str::<Value>(&pct_decode(enc))
                        && let Some(obj) = vars.as_object_mut()
                    {
                        if let Some(c) = cursor {
                            obj.insert("after".into(), c.into());
                        }
                        if obj.contains_key("first") { obj.insert("first".into(), 12.into()); }
                        parts.push(format!("variables={}", pct_encode(&vars.to_string())));
                        continue;
                    }
                    parts.push(pair.to_owned());
                }
                return (req.url.clone(), Some(parts.join("&")));
            }
            (req.url.clone(), req.body.clone())
        }
    }
}

fn pct_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v); i += 3;
        } else if b[i] == b'+' {
            out.push(b' '); i += 1;
        } else {
            out.push(b[i]); i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3 / 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(b as char); }
        else { out.push_str(&format!("%{b:02X}")); }
    }
    out
}

fn is_ig_reels_req(req: &CapturedReq) -> bool {
    // The page's own name is in every body, so only the request's name tells Reels from Home and the ads.
    req.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("x-fb-friendly-name") && v.starts_with("PolarisClipsTab"))
}

/// Fails with the site's status, or 0 when there was no usable answer.
fn http_replay(sess: &ApiSession, source: Source, cursor: Option<&str>) -> Result<Page, u16> {
    let req = sess.feed.as_ref().ok_or(0u16)?;
    // Ignore stale non-reels queries (e.g. Home Feed or AdsPool) so IG always upgrades to PolarisClipsTabDesktopPaginationQuery.
    if source == Source::Instagram && !is_ig_reels_req(req) { return Err(0); }
    let (url, body) = with_cursor(source, req, cursor);
    let mut call = if req.method == "POST" {
        let mut r = http_agent().post(&url);
        for (k, v) in &req.headers { r = r.header(k.as_str(), v.as_str()); }
        if source == Source::Instagram {
            r = r.header("Origin", "https://www.instagram.com").header("Sec-Fetch-Site", "same-origin").header("Sec-Fetch-Mode", "cors").header("Sec-Fetch-Dest", "empty");
        }
        r.header("Cookie", &sess.cookie).send(body.as_deref().unwrap_or_default().as_bytes()).map_err(|_| 0u16)?
    } else {
        let mut r = http_agent().get(&url);
        for (k, v) in &req.headers { r = r.header(k.as_str(), v.as_str()); }
        r.header("Cookie", &sess.cookie).call().map_err(|_| 0u16)?
    };
    check(source, call.status().as_u16())?;
    let text = call.body_mut().read_to_string().map_err(|_| 0u16)?;
    let (mut posts, mut next) = (Vec::new(), None);
    for doc in serde_json::Deserializer::from_str(&text).into_iter::<Value>() {
        let Ok(doc) = doc else { break };
        posts.extend(source.parse(&doc));
        if next.is_none() { next = feed::cursor(source, &doc); }
    }
    if posts.is_empty() { Err(0) } else { Ok((posts, next)) }
}

fn cookie_val<'a>(cookie: &'a str, name: &str) -> &'a str {
    cookie.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        (k == name).then_some(v)
    }).unwrap_or_default()
}

fn http_get(source: Source, url: &str, sess: &ApiSession) -> Option<String> {
    let mut res = http_agent().get(url)
        .header("User-Agent", sess.agent())
        .header("Accept", "text/html,application/xhtml+xml")
        .header("Cookie", &sess.cookie)
        .call().ok()?;
    check(source, res.status().as_u16()).ok()?;
    res.body_mut().read_to_string().ok()
}

fn ig_api(sess: &ApiSession, url: &str, referer: &str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    http_agent().get(url)
        .header("Origin", "https://www.instagram.com")
        .header("Referer", referer)
        .header("Sec-Fetch-Site", "same-origin")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("X-IG-App-ID", "936619743392459")
        .header("X-CSRFToken", cookie_val(&sess.cookie, "csrftoken"))
        .header("X-Requested-With", "XMLHttpRequest")
        .header("User-Agent", sess.agent())
        .header("Cookie", &sess.cookie)
        .call()
}

/// Instagram's short share links only say which reel they are for once they are opened.
fn unfold(sess: &ApiSession, link: &Link) -> Result<Link, String> {
    use ureq::ResponseExt;
    let res = http_agent().get(link.url()).header("User-Agent", sess.agent()).header("Accept", "text/html,application/xhtml+xml").header("Cookie", &sess.cookie).call();
    let at = res.map_err(|_| "Instagram didn't answer".to_owned())?.get_uri().to_string();
    Link::find(&at).filter(|l| matches!(l, Link::Reel { .. })).ok_or_else(|| "Instagram didn't say which reel that link is for".into())
}

/// The account that shared a reel, asked the way Instagram's own page does to say "NAME shared this with you".
/// Links copied from the website name nobody.
fn ig_sharer(sess: &ApiSession, code: &str, token: &str) -> Option<String> {
    const NAME: &str = "PolarisPostActionLoadPostQuerySharerQuery";
    let req = sess.feed.as_ref().filter(|r| is_ig_reels_req(r))?;
    let body = sharer_body(req.body.as_deref()?, NAME, feed::ig_shortcode_to_pk(code)?, token);
    let mut call = http_agent().post(&req.url);
    for (k, v) in req.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("x-fb-friendly-name") && !k.eq_ignore_ascii_case("x-root-field-name")) { call = call.header(k.as_str(), v.as_str()); }
    let mut res = call.header("X-FB-Friendly-Name", NAME)
        .header("Origin", "https://www.instagram.com").header("Sec-Fetch-Site", "same-origin").header("Sec-Fetch-Mode", "cors").header("Sec-Fetch-Dest", "empty")
        .header("Cookie", &sess.cookie).send(body.as_bytes()).ok()?;
    check(Source::Instagram, res.status().as_u16()).ok()?;
    let doc: Value = serde_json::from_str(&res.body_mut().read_to_string().ok()?).ok()?;
    let name = doc.pointer("/data/xdt_get_relationship_for_shid_logged_out/sender/username").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_owned);
    eprintln!("Instagram {} who shared the link", if name.is_some() { "said" } else { "didn't say" });
    name
}

fn sharer_body(body: &str, name: &str, pk: u128, token: &str) -> String {
    let vars = json!({"mediaId": pk.to_string(), "shid": token}).to_string();
    body.split('&').filter(|p| !["variables=", "doc_id=", "fb_api_req_friendly_name="].iter().any(|k| p.starts_with(k))).map(str::to_owned)
        .chain([format!("fb_api_req_friendly_name={name}"), format!("variables={}", pct_encode(&vars)), "doc_id=35290811890565041".into()])
        .collect::<Vec<_>>().join("&")
}

fn fetch_reel(sess: &ApiSession, code: &str) -> Result<Post, String> {
    let gone = || "Instagram won't show that reel to this account".to_owned();
    let pk = feed::ig_shortcode_to_pk(code).ok_or_else(gone)?;
    let mut res = ig_api(sess, &format!("https://www.instagram.com/api/v1/media/{pk}/info/"), &format!("https://www.instagram.com/reel/{code}/")).map_err(|_| "Instagram didn't answer".to_owned())?;
    check(Source::Instagram, res.status().as_u16()).map_err(|c| if c == 429 { slow_down(Source::Instagram) } else { gone() })?;
    let text = res.body_mut().read_to_string().map_err(|_| "Instagram didn't answer".to_owned())?;
    serde_json::from_str(&text).ok().and_then(|doc| feed::ig_one(&doc)).ok_or_else(gone)
}

/// A shared reel, from the account that shared it when Instagram names one that is signed in here.
fn fetch_ig_link(dir: String, link: Link) -> Result<Linked, String> {
    if eased(Source::Instagram) { return Err(slow_down(Source::Instagram)); }
    let sess = ApiSession::load(Source::Instagram, &dir).ok_or("Refresh Instagram once, then share it again")?;
    let link = if matches!(link, Link::Short(_)) { unfold(&sess, &link)? } else { link };
    let Link::Reel { code, by } = link else { return Err("That isn't a link to a reel".into()) };
    let (mut from, mut sess) = (dir, sess);
    if let Some(name) = by.and_then(|token| ig_sharer(&sess, &code, &token)) {
        match accounts::owned(&accounts::load(), Source::Instagram, &name) {
            accounts::Owned::Dir(own) => {
                if own != from && let Some(s) = ApiSession::load(Source::Instagram, &own) { sess = s; }
                from = own;
            }
            accounts::Owned::Unsure => {}
            accounts::Owned::No => return Ok(Linked::SignIn(name)),
        }
    }
    Ok(Linked::Post(from, Box::new(fetch_reel(&sess, &code)?)))
}

fn pick(posts: Vec<Post>, id: &str) -> Result<Linked, String> {
    let dir = accounts::current(Source::X).unwrap_or_default();
    posts.into_iter().find(|p| p.id == id).map(|p| Linked::Post(dir, Box::new(p))).ok_or_else(|| "X won't show that post to this account".to_owned())
}

/// Fetches Instagram reel top-level comments or nested child replies directly over HTTP (~250-500 ms).
fn fetch_ig_comments_http(sess: &ApiSession, reel_id: &str, comment_id: Option<&str>, after: Option<&str>) -> Result<Page, String> {
    if eased(Source::Instagram) { return Err(slow_down(Source::Instagram)); }
    let pk = feed::ig_shortcode_to_pk(reel_id).ok_or_else(|| "Could not read reel id".to_owned())?;
    let after = after.map_or_else(String::new, |a| format!("&min_id={}", pct_encode(a)));
    let url = match comment_id {
        Some(cid) => format!("https://www.instagram.com/api/v1/media/{pk}/comments/{cid}/child_comments/?{}", after.trim_start_matches('&')),
        None => format!("https://www.instagram.com/api/v1/media/{pk}/comments/?can_support_threading=true&permalink_enabled=false{after}"),
    };
    let mut res = ig_api(sess, &url, &format!("https://www.instagram.com/reel/{reel_id}/")).map_err(|e| format!("Instagram comments failed: {e}"))?;
    check(Source::Instagram, res.status().as_u16()).map_err(|c| if c == 429 { slow_down(Source::Instagram) } else { "Instagram didn't return comments".to_owned() })?;
    let text = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let doc: Value = serde_json::from_str(&text).map_err(|_| "Instagram returned unexpected comments".to_owned())?;
    Ok((feed::ig_comments(&doc), feed::ig_comments_next(&doc)))
}

pub fn ig_key(reel_id: &str, comment_id: Option<&str>) -> String {
    match comment_id { Some(c) => format!("ig:{reel_id}:{c}"), None => format!("ig:{reel_id}") }
}

type Out = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Clone)]
pub struct Handle { bus: Sender<In>, out: Out }
impl Handle {
    /// Replies and comments go out at once, so a feed that is still loading never holds them up.
    pub fn send(&self, cmd: Cmd) {
        match cmd {
            Cmd::Thread { handle, id, prefetch } => self.x_thread(handle, id, prefetch),
            Cmd::IgComments { reel_id, comment_id, after, prefetch } => self.ig_comments(reel_id, comment_id, after, prefetch),
            Cmd::Link(n, link) => self.link(n, link),
            cmd => drop(self.bus.send(In::Cmd(cmd))),
        }
    }

    fn link(&self, n: u64, link: Link) {
        let source = if link.site() == "x" { Source::X } else { Source::Instagram };
        let Some(dir) = accounts::current(source) else { return (self.out)(Event::Linked(n, source, Ok(Linked::SignIn(String::new())))); };
        let (out, bus) = (self.out.clone(), self.bus.clone());
        std::thread::spawn(move || {
            let got = match link {
                Link::Post { .. } if eased(source) => Err(slow_down(source)),
                Link::Post { handle, id } => {
                    let url = Link::Post { handle: handle.clone(), id: id.clone() }.url();
                    let posts = ApiSession::load(source, &dir).and_then(|s| http_get(source, &url, &s)).map(|html| feed::thread(&html)).unwrap_or_default();
                    if posts.is_empty() && !eased(source) { let _ = bus.send(In::ThreadFallback { handle, id, link: Some(n) }); return; }
                    if posts.is_empty() { Err(slow_down(source)) } else { pick(posts, &id) }
                }
                link => fetch_ig_link(dir, link),
            };
            (out)(Event::Linked(n, source, got));
        });
    }

    fn x_thread(&self, handle: String, id: String, prefetch: bool) {
        let Some(dir) = accounts::current(Source::X) else {
            if !prefetch { (self.out)(Event::Thread(id, Err("Not signed in to X".into()))); }
            return;
        };
        if eased(Source::X) {
            if !prefetch { (self.out)(Event::Thread(id, Err(slow_down(Source::X)))); }
            return;
        }
        let (out, bus) = (self.out.clone(), self.bus.clone());
        std::thread::spawn(move || {
            let url = format!("https://x.com/{handle}/status/{id}");
            let got = ApiSession::load(Source::X, &dir)
                .and_then(|s| http_get(Source::X, &url, &s))
                .map(|html| feed::thread(&html))
                .filter(|p| !p.is_empty() || { eprintln!("X's page for a post held no replies this can read"); false });
            match got {
                Some(posts) if prefetch => (out)(Event::Prefetched(id, (posts, None))),
                Some(posts) => (out)(Event::Thread(id, Ok((posts, None)))),
                None if prefetch => {}
                None if eased(Source::X) => (out)(Event::Thread(id, Err(slow_down(Source::X)))),
                None => { let _ = bus.send(In::ThreadFallback { handle, id, link: None }); }
            }
        });
    }

    fn ig_comments(&self, reel_id: String, comment_id: Option<String>, after: Option<String>, prefetch: bool) {
        let key = ig_key(&reel_id, comment_id.as_deref());
        let Some(dir) = accounts::current(Source::Instagram) else {
            if !prefetch { (self.out)(Event::Thread(key, Err("Not signed in to Instagram".into()))); }
            return;
        };
        let Some(sess) = ApiSession::load(Source::Instagram, &dir) else {
            if !prefetch { (self.out)(Event::Thread(key, Err("Refresh Instagram once to load comments".into()))); }
            return;
        };
        let out = self.out.clone();
        std::thread::spawn(move || {
            let res = fetch_ig_comments_http(&sess, &reel_id, comment_id.as_deref(), after.as_deref());
            match res {
                res if after.is_some() => (out)(Event::Further(key, res)),
                Ok(posts) if prefetch => (out)(Event::Prefetched(key, posts)),
                res if !prefetch => (out)(Event::Thread(key, res)),
                _ => {}
            }
        });
    }
}

pub fn start(out: impl Fn(Event) + Send + Sync + 'static) -> (Handle, JoinHandle<()>) {
    let (bus_tx, bus) = channel();
    let out: Out = Arc::new(out);
    let handle = Handle { bus: bus_tx.clone(), out: out.clone() };
    let eng = Engine {
        bus, bus_tx, out, browser: None, dir: String::new(), no_dislike: false,
        tabs: HashMap::new(), asked: HashSet::new(), cursors: HashMap::new(),
    };
    (handle, std::thread::spawn(move || eng.run()))
}

type Pending = Arc<Mutex<HashMap<u64, Sender<Value>>>>;

pub struct Browser { child: Child, stdin: ChildStdin, pending: Pending, next_id: u64 }

impl Browser {
    pub fn launch(dir: &Path, bus: Sender<In>) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut child = Command::new("sh")
            .args(["-c", r#"exec "$@" 3<&0 4>&1 0</dev/null 1>/dev/null 2>&1"#, "sh", "/usr/lib/chromium/chromium"])
            .arg(format!("--user-data-dir={}", dir.display()))
            .args([
                "--remote-debugging-pipe", "--class=doom-engine", "--ozone-platform=wayland",
                "--password-store=gnome-libsecret", "--no-first-run", "--no-default-browser-check",
                "--disable-extensions", "--disable-sync", "--disable-background-networking",
                "--disable-component-update", "--disable-backgrounding-occluded-windows",
                "--disable-renderer-backgrounding", "--process-per-site", "--mute-audio",
                "--disk-cache-size=50000000", "--window-size=1080,1600", "about:blank",
            ])
            .stdin(Stdio::piped()).stdout(Stdio::piped())
            .spawn().map_err(|e| format!("Chromium did not start: {e}"))?;
        let (stdin, stdout, pid) = (child.stdin.take().ok_or("no pipe")?, child.stdout.take().ok_or("no pipe")?, child.id());
        let (pending, waiting) = (Pending::default(), Pending::default());
        let p_clone = pending.clone();
        drop(waiting);
        std::thread::spawn(move || {
            let (mut reader, mut buf) = (BufReader::with_capacity(1 << 16, stdout), Vec::new());
            while reader.read_until(0, &mut buf).is_ok_and(|n| n > 0) {
                if let Ok(msg) = serde_json::from_slice::<Value>(&buf[..buf.len() - 1]) {
                    match msg["id"].as_u64().and_then(|id| p_clone.lock().unwrap().remove(&id)) {
                        Some(reply) => drop(reply.send(msg)),
                        None => drop(bus.send(In::Cdp(msg))),
                    }
                }
                buf.clear();
            }
            p_clone.lock().unwrap().clear();
            let _ = bus.send(In::Closed(pid));
        });
        Ok(Self { child, stdin, pending, next_id: 1 })
    }

    pub fn page(&mut self) -> Result<(String, String), String> {
        let target = self.call(None, "Target.createTarget", json!({"url": "about:blank"}))?;
        let attached = self.call(None, "Target.attachToTarget", json!({"targetId": target["targetId"], "flatten": true}))?;
        let w = |v: &Value| v.as_str().map(str::to_owned).ok_or("no browser session");
        Ok((w(&target["targetId"])?, w(&attached["sessionId"])?))
    }

    pub fn cookie_header(&mut self, source: Source) -> Option<String> {
        let (domain, key) = source.session_cookie();
        let cookies = self.call(None, "Storage.getCookies", json!({})).ok()?;
        let items: Vec<_> = cookies["cookies"].as_array()?.iter()
            .filter(|c| c["domain"].as_str().is_some_and(|d| d.ends_with(domain)))
            .filter_map(|c| Some((c["name"].as_str()?, c["value"].as_str()?)))
            .collect();
        items.iter().any(|(n, _)| *n == key).then(|| {
            items.into_iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
        })
    }

    pub fn signed_in(&mut self, source: Source) -> Result<bool, String> {
        let (domain, name) = source.session_cookie();
        let cookies = self.call(None, "Storage.getCookies", json!({}))?;
        Ok(cookies["cookies"].as_array().is_some_and(|all| {
            all.iter().any(|c| c["name"] == name && c["domain"].as_str().is_some_and(|d| d.ends_with(domain)))
        }))
    }

    pub fn ask(&mut self, session: &str, js: &str) -> Result<String, String> {
        let r = self.call(Some(session), "Runtime.evaluate", json!({"expression": js}))?;
        Ok(r.pointer("/result/value").and_then(Value::as_str).unwrap_or_default().to_owned())
    }

    pub fn close(mut self) {
        let _ = self.call(None, "Browser.close", json!({}));
        let _ = self.child.wait();
    }

    pub fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session { msg["sessionId"] = s.into(); }
        let mut bytes = msg.to_string().into_bytes();
        bytes.push(0);
        self.stdin.write_all(&bytes).and_then(|()| self.stdin.flush()).map_err(|e| e.to_string())?;
        let mut reply = rx.recv_timeout(Duration::from_secs(15)).map_err(|_| format!("{method} got no answer"))?;
        match reply.get("error") {
            Some(err) => Err(format!("{method}: {}", err["message"])),
            None => Ok(reply["result"].take()),
        }
    }
}

struct Tab {
    session: String,
    waiting: Option<(Instant, Instant)>,
    last_data: Instant,
    got: usize,
    reqs: HashMap<String, CapturedReq>,
    loading: HashSet<String>,
    fresh: bool,
    captured: bool,
}

struct Engine {
    bus: Receiver<In>,
    bus_tx: Sender<In>,
    out: Out,
    browser: Option<Browser>,
    dir: String,
    no_dislike: bool,
    tabs: HashMap<Source, Tab>,
    asked: HashSet<(Source, String)>,
    cursors: HashMap<(Source, String), String>,
}

impl Engine {
    fn run(mut self) {
        loop {
            match self.bus.recv_timeout(Duration::from_millis(400)) {
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(In::Cmd(Cmd::More(s))) => self.guard(s, |e| e.fetch(s, false)),
                Ok(In::Cmd(Cmd::Refresh(s))) => self.guard(s, |e| e.fetch(s, true)),
                Ok(In::Cmd(Cmd::Act(p))) if p.act == Act::NotInterested && self.no_dislike => {}
                Ok(In::Cmd(Cmd::Act(p))) => {
                    if let Err(e) = self.press(&p) { self.no_dislike |= e == MISSING; (self.out)(Event::Refused(p, e)); }
                    if self.tabs.is_empty() { self.close(); }
                }
                Ok(In::Cmd(Cmd::Thread { .. } | Cmd::IgComments { .. } | Cmd::Link(..))) => {}
                Ok(In::ThreadFallback { handle, id, link }) => {
                    let posts = self.thread_chromium(&handle, &id);
                    (self.out)(match link {
                        Some(n) => Event::Linked(n, Source::X, pick(posts.unwrap_or_default(), &id)),
                        None => Event::Thread(id, posts.map(|p| (p, None))),
                    });
                    if self.tabs.is_empty() { self.close(); }
                }
                Ok(In::Cmd(Cmd::Switched(s))) => {
                    self.cursors.retain(|(src, _), _| *src != s);
                    self.shut(s);
                    (self.out)(Event::Dropped(s));
                }
                Ok(In::Cmd(Cmd::Names)) => self.names(),
                Ok(In::Cmd(Cmd::SignOut(source, dir))) => {
                    if accounts::current(source).is_some_and(|d| d == dir) { self.shut(source); }
                    let done = self.sign_out(source, &dir);
                    if self.tabs.is_empty() { self.close(); }
                    accounts::purge_caches(source, &dir);
                    match done {
                        Ok(()) => {
                            accounts::change(|list| accounts::remove(list, source, &dir));
                            if !accounts::load().iter().any(|a| a.dir == dir) {
                                if self.dir == dir { self.close(); }
                                let _ = std::fs::remove_dir_all(crate::data_dir().join(&dir));
                            }
                        }
                        Err(e) => (self.out)(Event::Failed(source, e)),
                    }
                    (self.out)(Event::Accounts);
                }
                Ok(In::Cdp(msg)) => self.on_event(&msg),
                Ok(In::Closed(pid)) if self.browser.as_ref().is_some_and(|b| b.child.id() == pid) => {
                    for (s, tab) in self.tabs.drain() {
                        if tab.waiting.is_some() { (self.out)(Event::Failed(s, "The browser stopped".into())); }
                    }
                    if let Some(mut b) = self.browser.take() { let _ = b.child.wait(); }
                }
                Ok(In::Closed(_) | In::Typed(_)) | Err(RecvTimeoutError::Timeout) => {}
            }
            self.tick();
        }
        self.close();
    }

    /// Fast path: direct HTTP replay using saved per-account session; falls back to Chromium capture once.
    fn fetch(&mut self, source: Source, fresh: bool) -> Result<(), String> {
        let Some(dir) = accounts::current(source) else {
            (self.out)(Event::SignedOut(source));
            return Ok(());
        };
        if fresh && source == Source::X { self.cursors.remove(&(source, dir.clone())); }
        if let Some(sess) = ApiSession::load(source, &dir) {
            let cur = if fresh && source == Source::X { None } else { self.cursors.get(&(source, dir.clone())).cloned() };
            if eased(source) { return Err(slow_down(source)); }
            let got = match http_replay(&sess, source, cur.as_deref()) {
                // The place in the feed may have expired, so start from the top.
                Err(0) if cur.is_some() => http_replay(&sess, source, None),
                got => got,
            };
            match got {
                Ok((mut posts, mut next)) => {
                    if source == Source::Instagram && posts.len() < 12 && let Some(c2) = next.as_deref()
                        && let Ok((more, n2)) = http_replay(&sess, source, Some(c2))
                    {
                        posts.extend(more);
                        if n2.is_some() { next = n2; }
                    }
                    if let Some(c) = next { self.cursors.insert((source, dir), c); }
                    (self.out)(Event::Posts { source, posts, fresh });
                    return Ok(());
                }
                Err(429) => return Err(slow_down(source)),
                // Anything else is for the real browser, which also sees when the site wants the owner.
                Err(_) => {}
            }
        }
        // Fallback: open Chromium once to capture cookies + live Reels/HomeTimeline GraphQL template, then close.
        self.open_capture(source, &dir, fresh)
    }

    fn open_capture(&mut self, source: Source, dir: &str, fresh: bool) -> Result<(), String> {
        if !self.run_as(dir)?.signed_in(source)? {
            if self.tabs.is_empty() { self.close(); }
            (self.out)(Event::SignedOut(source));
            return Ok(());
        }
        if let Some(tab) = self.tabs.get_mut(&source) {
            let now = Instant::now();
            tab.waiting = Some((now, now));
            tab.got = 0;
            tab.loading.clear();
            tab.fresh = fresh;
            return if fresh { self.call(source, "Page.navigate", json!({"url": source.home()})).map(drop) } else { self.nudge(source) };
        }
        let (_, session) = self.browser.as_mut().ok_or("browser closed")?.page()?;
        let now = Instant::now();
        self.tabs.insert(source, Tab { session, waiting: Some((now, now)), last_data: now, got: 0, reqs: HashMap::new(), loading: HashSet::new(), fresh, captured: false });
        self.call(source, "Network.enable", json!({}))?;
        self.call(source, "Page.enable", json!({}))?;
        self.call(source, "Network.setBlockedURLs", json!({"urls": MEDIA}))?;
        self.call(source, "Emulation.setFocusEmulationEnabled", json!({"enabled": true}))?;
        self.call(source, "Page.navigate", json!({"url": source.home()}))?;
        Ok(())
    }

    fn close(&mut self) {
        if let Some(b) = self.browser.take() { b.close(); }
        for (s, tab) in self.tabs.drain() {
            if tab.waiting.is_some() { (self.out)(Event::Dropped(s)); }
        }
    }

    fn run_as(&mut self, dir: &str) -> Result<&mut Browser, String> {
        if self.dir != dir { self.close(); }
        if self.browser.is_none() {
            self.browser = Some(Browser::launch(&crate::data_dir().join(dir), self.bus_tx.clone())?);
            self.dir = dir.to_owned();
        }
        Ok(self.browser.as_mut().expect("launched"))
    }

    fn sign_out(&mut self, source: Source, dir: &str) -> Result<(), String> {
        let browser = self.run_as(dir)?;
        let (target, session) = browser.page()?;
        if browser.signed_in(source)? {
            let _ = browser.call(Some(&session), "Page.navigate", json!({"url": source.logout()}));
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_secs(10) && browser.signed_in(source)? {
                std::thread::sleep(Duration::from_millis(400));
                let _ = browser.ask(&session, "[...document.querySelectorAll('button, [role=button]')].find(e => /^log out$/i.test(e.innerText.trim()))?.click()");
            }
        }
        let cookies = browser.call(None, "Storage.getCookies", json!({}))?;
        let (domain, _) = source.session_cookie();
        for c in cookies["cookies"].as_array().into_iter().flatten() {
            if c["domain"].as_str().is_some_and(|d| d.ends_with(domain)) {
                browser.call(Some(&session), "Network.deleteCookies", json!({"name": c["name"], "domain": c["domain"], "path": c["path"]}))?;
            }
        }
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        Ok(())
    }

    fn record_whoami(&self, source: Source, found: &str) {
        let handle = accounts::meet(source, found);
        if !handle.is_empty() {
            accounts::change(|list| {
                for a in list.iter_mut().filter(|a| a.source == source && a.on) { a.handle.clone_from(&handle); }
            });
            (self.out)(Event::Accounts);
        }
    }

    fn learn(&mut self, source: Source) {
        if !accounts::load().iter().any(|a| a.source == source && a.on && a.unknown()) { return; }
        let (Some(tab), Some(browser)) = (self.tabs.get(&source), &mut self.browser) else { return };
        let found = browser.ask(&tab.session, source.whoami()).unwrap_or_default();
        self.record_whoami(source, &found);
    }

    fn names(&mut self) {
        for account in accounts::load().into_iter().filter(accounts::Account::unknown).collect::<Vec<_>>() {
            if self.asked.insert((account.source, account.dir.clone()))
                && let Ok(handle) = self.name_of(&account) && !handle.is_empty()
            {
                accounts::change(|list| {
                    for a in list.iter_mut().filter(|a| a.source == account.source && a.dir == account.dir) { a.handle.clone_from(&handle); }
                });
                (self.out)(Event::Accounts);
            }
        }
        if self.tabs.is_empty() { self.close(); }
    }

    fn name_of(&mut self, account: &accounts::Account) -> Result<String, String> {
        if account.source == Source::Instagram && let Some(sess) = ApiSession::load(Source::Instagram, &account.dir)
            && let Some(html) = http_get(Source::Instagram, Source::Instagram.home(), &sess)
            && let (_, _, Some(found)) = feed::ig_reels_html(&html)
        {
            return Ok(accounts::meet(Source::Instagram, &found));
        }
        let browser = self.run_as(&account.dir)?;
        if !browser.signed_in(account.source)? { return Ok(String::new()); }
        let (target, session) = browser.page()?;
        let on = Some(session.as_str());
        browser.call(on, "Network.enable", json!({}))?;
        browser.call(on, "Network.setBlockedURLs", json!({"urls": MEDIA}))?;
        browser.call(on, "Page.navigate", json!({"url": account.source.home()}))?;
        let (mut found, asked) = (String::new(), Instant::now());
        while found.is_empty() && asked.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(350));
            found = browser.ask(&session, account.source.whoami()).unwrap_or_default();
        }
        save_browser_cookies(browser, account.source, &account.dir);
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        Ok(accounts::meet(account.source, &found))
    }

    fn shut(&mut self, source: Source) {
        let Some(tab) = self.tabs.remove(&source) else { return };
        if self.tabs.is_empty() { self.close(); }
        else if let Some(b) = &mut self.browser { let _ = b.call(Some(&tab.session), "Page.close", json!({})); }
    }

    fn guard(&mut self, source: Source, f: impl FnOnce(&mut Self) -> Result<(), String>) {
        if let Err(e) = f(self) { (self.out)(Event::Failed(source, e)); }
    }

    fn call(&mut self, source: Source, method: &str, params: Value) -> Result<Value, String> {
        let session = self.tabs.get(&source).map(|t| t.session.clone());
        self.browser.as_mut().ok_or("browser closed")?.call(session.as_deref(), method, params)
    }

    fn thread_chromium(&mut self, handle: &str, id: &str) -> Result<Vec<Post>, String> {
        let Some(dir) = accounts::current(Source::X) else { return Err("Not signed in to X".into()) };
        let url = format!("https://x.com/{handle}/status/{id}");
        let browser = self.run_as(&dir)?;
        if !browser.signed_in(Source::X)? { return Err("Not signed in to X".into()); }
        let (target, session) = browser.page()?;
        let res = (|| {
            let mut call = |m: &str, p| browser.call(Some(&session), m, p);
            call("Network.enable", json!({}))?;
            call("Network.setBlockedURLs", json!({"urls": MEDIA}))?;
            let page = call("Page.navigate", json!({"url": url}))?;
            let req = json!({"requestId": page["loaderId"]});
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(120));
                let Ok(body) = call("Network.getResponseBody", req.clone()) else { continue };
                let posts = feed::thread(body["body"].as_str().unwrap_or_default());
                if !posts.is_empty() { return Ok(posts); }
                let at = call("Runtime.evaluate", json!({"expression": "document.readyState === 'complete' ? location.pathname : ''"}))?;
                match at.pointer("/result/value").and_then(Value::as_str) {
                    Some(p) if wants_owner(p) => return Err("X wants you to check the account".into()),
                    Some(p) if !p.is_empty() => return Err("X didn't show the replies".into()),
                    _ => {}
                }
            }
            Err("X took too long".into())
        })();
        save_browser_cookies(browser, Source::X, &dir);
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": target}));
        res
    }

    fn press(&mut self, press: &Press) -> Result<(), String> {
        let Some(dir) = accounts::current(press.source) else { return Err(format!("Not signed in to {}", press.source.name())) };
        let browser = self.run_as(&dir)?;
        if !browser.signed_in(press.source)? { return Err(format!("Not signed in to {}", press.source.name())); }
        let (id, session) = browser.page()?;
        let name = press.source.name();
        let res = (|| {
            let mut call = |m: &str, p| browser.call(Some(&session), m, p);
            call("Network.enable", json!({}))?;
            call("Network.setBlockedURLs", json!({"urls": MEDIA}))?;
            call("Emulation.setFocusEmulationEnabled", json!({"enabled": true}))?;
            call("Page.navigate", json!({"url": page_of(press)}))?;
            let (script, asked, mut tries, mut tried_at, mut held) = (press_script(press), Instant::now(), 0, Instant::now(), 0);
            let limit = Duration::from_secs(if press.source == Source::X { 30 } else { 20 });
            while asked.elapsed() < limit {
                std::thread::sleep(Duration::from_millis(200));
                // A press can land while the page rebuilds itself and be lost; it only counts once the button shows it.
                let may_press = tries == 0 || (tries < 3 && tried_at.elapsed() > Duration::from_secs(4));
                let st = call("Runtime.evaluate", json!({"expression": format!("({script})({may_press})")}))
                    .ok().and_then(|r| r.pointer("/result/value").and_then(Value::as_str).map(str::to_owned));
                match st.as_deref() {
                    Some("pressed") => (tries, tried_at, held) = (tries + 1, Instant::now(), 0),
                    Some("net_ok") => return Ok(()),
                    Some("done") if tries == 0 || held == 5 => return Ok(()),
                    Some("done") => held += 1,
                    Some(s) if s.starts_with("said ") => return Err(format!("{name}: {}", &s[5..])),
                    Some("missing") => return Err(MISSING.into()),
                    Some("blocked") => return Err(format!("{name} wants you to check the account")),
                    _ => held = 0,
                }
            }
            Err(format!("{name} didn't save that. Tap it again"))
        })();
        let _ = browser.call(None, "Target.closeTarget", json!({"targetId": id}));
        res
    }

    fn nudge(&mut self, source: Source) -> Result<(), String> {
        let js = match source {
            Source::X => "window.scrollTo(0, 0); window.scrollTo(0, document.documentElement.scrollHeight)",
            Source::Instagram => "(() => { for (const e of document.querySelectorAll('*')) { const s = getComputedStyle(e); if ((s.overflowY === 'auto' || s.overflowY === 'scroll') && e.scrollHeight > e.clientHeight + 200) e.scrollTop = e.scrollHeight; } window.scrollTo(0, document.body.scrollHeight); })()",
        };
        self.call(source, "Runtime.evaluate", json!({"expression": js})).map(drop)
    }

    fn on_event(&mut self, msg: &Value) {
        let Some(session) = msg["sessionId"].as_str() else { return };
        let Some(source) = self.tabs.iter().find(|(_, t)| t.session == session).map(|(s, _)| *s) else { return };
        let params = &msg["params"];
        let rid = params["requestId"].as_str().unwrap_or_default();
        match msg["method"].as_str().unwrap_or_default() {
            "Network.requestWillBeSent" => {
                let req = &params["request"];
                let url = req["url"].as_str().unwrap_or_default();
                if source.wants(url) && let Some(tab) = self.tabs.get_mut(&source) {
                    let headers: Vec<(String, String)> = req["headers"].as_object().into_iter().flatten()
                        .filter(|(k, _)| !matches!(k.to_ascii_lowercase().as_str(), "cookie" | "content-length" | "host" | "accept-encoding" | "x-client-transaction-id" | "x-fb-entry-nonce"))
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                        .collect();
                    let cap = CapturedReq {
                        url: url.to_owned(),
                        method: req["method"].as_str().unwrap_or("GET").to_owned(),
                        headers,
                        body: req["postData"].as_str().map(str::to_owned),
                    };
                    // On Instagram, strictly ignore AdsPool and Home Feed queries; only accept Reels ClipsTab pagination!
                    if source == Source::Instagram && !is_ig_reels_req(&cap) { return; }
                    tab.reqs.insert(rid.to_owned(), cap);
                }
            }
            "Network.responseReceived" => {
                if params.pointer("/response/url").and_then(Value::as_str).is_some_and(|u| source.wants(u))
                    && let Some(tab) = self.tabs.get_mut(&source)
                    && (source == Source::X || tab.reqs.contains_key(rid))
                {
                    tab.loading.insert(rid.to_owned());
                }
            }
            "Network.loadingFailed" => if let Some(tab) = self.tabs.get_mut(&source) { tab.loading.remove(rid); tab.reqs.remove(rid); },
            "Network.loadingFinished" => {
                if self.tabs.get_mut(&source).is_some_and(|t| t.loading.remove(rid)) {
                    let req = self.tabs.get_mut(&source).and_then(|t| t.reqs.remove(rid));
                    if let Ok(body) = self.call(source, "Network.getResponseBody", json!({"requestId": rid}))
                        && let Some(text) = body["body"].as_str()
                    {
                        self.deliver(source, text, req);
                    }
                }
            }
            "Page.loadEventFired" if source == Source::Instagram => {
                let js = r#"JSON.stringify([...document.querySelectorAll('script[type="application/json"]')].map(s => s.textContent).filter(t => t.includes('video_versions')).map(t => JSON.parse(t)))"#;
                if let Ok(r) = self.call(source, "Runtime.evaluate", json!({"expression": js}))
                    && let Some(text) = r.pointer("/result/value").and_then(Value::as_str)
                {
                    self.deliver(source, text, None);
                }
                // Trigger one scroll right away so IG fires its pagination GraphQL request for capture.
                let _ = self.nudge(source);
            }
            _ => {}
        }
    }

    fn deliver(&mut self, source: Source, text: &str, req: Option<CapturedReq>) {
        let (mut posts, mut cur) = (Vec::new(), None);
        for doc in serde_json::Deserializer::from_str(text).into_iter::<Value>() {
            let Ok(doc) = doc else { break };
            posts.extend(source.parse(&doc));
            if cur.is_none() { cur = feed::cursor(source, &doc); }
        }
        if posts.is_empty() { return; }
        let dir = self.dir.clone();
        if let Some(c) = cur { self.cursors.insert((source, dir.clone()), c); }
        if let Some(req) = req && let Some(browser) = &mut self.browser && let Some(cookie) = browser.cookie_header(source) {
            ApiSession { cookie, feed: Some(req) }.save(source, &dir);
            if let Some(tab) = self.tabs.get_mut(&source) { tab.captured = true; }
        } else if let Some(browser) = &mut self.browser {
            save_browser_cookies(browser, source, &dir);
        }
        let Some(tab) = self.tabs.get_mut(&source) else { return };
        let now = Instant::now();
        tab.got += posts.len();
        tab.last_data = now;
        // Once we have captured the GraphQL request template, stop waiting and shut Chromium promptly!
        tab.waiting = (source == Source::Instagram && !tab.captured && tab.got < 15).then_some((now, now));
        let fresh = std::mem::take(&mut tab.fresh);
        (self.out)(Event::Posts { source, posts, fresh });
    }

    fn tick(&mut self) {
        let now = Instant::now();
        for source in Source::ALL {
            let Some(tab) = self.tabs.get_mut(&source) else { continue };
            match tab.waiting {
                Some((asked, _)) if now - asked > GIVE_UP && tab.got > 0 => tab.waiting = None,
                Some((asked, _)) if now - asked > GIVE_UP => {
                    tab.waiting = None;
                    self.guard(source, |e| {
                        let path = e.call(source, "Runtime.evaluate", json!({"expression": "location.pathname"}))?
                            .pointer("/result/value").and_then(Value::as_str).map(str::to_owned);
                        if path.as_deref().is_some_and(wants_owner) { (e.out)(Event::Blocked(source)); Ok(()) }
                        else if e.browser.as_mut().is_some_and(|b| b.signed_in(source).unwrap_or(false)) { Err(format!("{} sent no new posts", source.name())) }
                        else { e.shut(source); (e.out)(Event::SignedOut(source)); Ok(()) }
                    });
                }
                Some((asked, nudged)) if now - nudged > Duration::from_secs(2) => {
                    tab.waiting = Some((asked, now));
                    let _ = self.nudge(source);
                }
                None if tab.loading.is_empty() && now - tab.last_data > IDLE => {
                    self.learn(source);
                    // Shut Chromium completely once feed + session template are captured (0 MB Chromium RAM!).
                    self.shut(source);
                }
                _ => {}
            }
        }
    }
}

fn page_of(p: &Press) -> String {
    match (p.source, p.act) {
        (Source::Instagram, Act::Follow) => format!("https://www.instagram.com/{}/", p.handle),
        (Source::Instagram, Act::NotInterested) => format!("https://www.instagram.com/reels/{}/", p.id),
        (Source::Instagram, _) => format!("https://www.instagram.com/p/{}/", p.id),
        (Source::X, Act::Follow) => format!("https://x.com/{}", p.handle),
        (Source::X, _) => format!("https://x.com/{}/status/{}", p.handle, p.id),
    }
}

/// Follows the page's own request for the press, so that Instagram's answer decides and nothing is sent twice.
const NET: &str = "(window.doomNet ||= (() => { const n = {sent: 0, ok: 0, bad: 0}, x = XMLHttpRequest.prototype, {setRequestHeader: head, send} = x; \
    x.setRequestHeader = function(k, v) { this.doom ||= /friendly-name/i.test(k) && /(like|repost|save|follow)\\w*mutation/i.test(v); return head.apply(this, arguments); }; \
    x.send = function() { if (this.doom) { n.sent++; this.addEventListener('loadend', () => { n[this.status === 200 && !/\"errors\":|\"status\":\"fail\"/.test(this.responseText) ? 'ok' : 'bad']++; }); } return send.apply(this, arguments); }; \
    return n; })())";

/// Follows X's own fetch/XHR request for Like/Repost/Follow so server confirmation decides immediately and nothing double-fires.
const X_NET: &str = "(window.doomXNet ||= (() => { const n = {sent: 0, ok: 0, bad: 0, sureAt: 0}, pat = /CreateRetweet|DeleteRetweet|FavoriteTweet|UnfavoriteTweet|friendships\\/(create|destroy)/i; \
    const f = window.fetch; \
    window.fetch = function(u) { const url = String(u?.url || u || ''); const p = f.apply(this, arguments); \
        if (pat.test(url)) { n.sent++; p.then(r => r.clone().text().then(t => { n[r.status === 200 && !/\"errors\":/.test(t) ? 'ok' : 'bad']++; }).catch(() => n.bad++), () => n.bad++); } \
        return p; }; \
    const x = XMLHttpRequest.prototype, {open, send} = x; \
    x.open = function(m, u) { this.doomX = pat.test(String(u || '')); return open.apply(this, arguments); }; \
    x.send = function() { if (this.doomX) { n.sent++; this.addEventListener('loadend', () => { n[this.status === 200 && !/\"errors\":/.test(this.responseText) ? 'ok' : 'bad']++; }); } return send.apply(this, arguments); }; \
    return n; })())";

fn press_script(p: &Press) -> String {
    if p.source == Source::X {
        let find = if p.act == Act::Follow {
            format!("[...document.querySelectorAll('button, [role=button]')].find(e => /^(un)?follow(ing)? @/i.test(label(e)) && label(e).toLowerCase().endsWith({:?}))", format!("@{}", p.handle.to_lowercase()))
        } else {
            let w = if p.act == Act::Like { "like" } else { "repost" };
            format!("[...(([...document.querySelectorAll('article')].find(a => a.querySelector('a[href*=\"/status/{id}\"] time')) || [...document.querySelectorAll('article')].find(a => a.querySelector('a[href*=\"/status/{id}\"]')))?.querySelectorAll('[aria-pressed]') || [])].find(e => label(e).toLowerCase().includes('{w}'))", id = p.id)
        };
        let is_on = if p.act == Act::Follow { "!/^follow @/i.test(label(button))" } else { "button.getAttribute('aria-pressed') === 'true'" };
        let sure_pat = match (p.act, p.on) {
            (Act::Repost, true) => "^repost$",
            (Act::Repost, false) => "^undo repost$",
            (Act::Follow, false) => "^unfollow",
            _ => "^$",
        };
        return format!("mayPress => {{ if ({c}.some(x => location.pathname.startsWith(x))) return 'blocked'; const net = {X_NET}; const label = e => e.getAttribute('aria-label') || ''; if (net.ok) return 'net_ok'; const alert = [...document.querySelectorAll('[role=alert], [role=status]')].map(e => e.innerText.trim().split('\\n')[0]).find(t => /suspend|not permitted|unable|try again|went wrong|limit/i.test(t)); if (alert && (!mayPress || net.bad)) return 'said ' + alert; if (net.bad) return 'said X refused that'; if (net.sent) return 'wait'; const button = {find}; if (!button) return 'wait'; if (({is_on}) === {on}) return 'done'; const sure = [...document.querySelectorAll('[role=menuitem], [role=dialog] button, [role=alertdialog] button')].find(e => /{sure_pat}/i.test(e.innerText.trim())); if (sure) {{ if (Date.now() - net.sureAt > 2500) {{ net.sureAt = Date.now(); sure.click(); }} return 'wait'; }} if (!mayPress || button.getAttribute('aria-expanded') === 'true') return 'wait'; if (!Object.keys(button).some(k => k.startsWith('__react'))) return 'wait'; button.click(); return 'pressed'; }}", c = json!(CHECKS), on = p.on);
    }
    if p.act == Act::NotInterested {
        return format!("mayPress => {{ if ({c}.some(x => location.pathname.startsWith(x))) return 'blocked'; const item = t => [...document.querySelectorAll('button, a, [role=button], [role=menuitem]')].find(e => e.innerText.trim().toLowerCase() === t); const ch = item('not interested'); if (!mayPress) return ch ? 'wait' : 'done'; if (ch) {{ ch.click(); return 'pressed'; }} if (item('copy link')) return 'missing'; const more = [...document.querySelectorAll('svg[aria-label=More]')].filter(e => e.getBoundingClientRect().height >= 20 && !e.closest('nav')).map(e => e.closest('[role=button], button'))[0]; if (more && Date.now() - (window.doomMore || 0) > 3000) {{ window.doomMore = Date.now(); more.click(); }} return 'wait'; }}", c = json!(CHECKS));
    }
    let (off, on, find) = match p.act {
        Act::Follow => ("Follow", "Following", "l => [...document.querySelectorAll('header button, header [role=button]')].find(e => e.innerText.trim() === l || (l === 'Following' && e.innerText.trim() === 'Requested'))"),
        act => {
            let (off, on) = match act { Act::Like => ("Like", "Unlike"), // A repost keeps its label; a tick, a third shape in the icon, is the only sign of it.
                Act::Repost => ("Repost", "Undo Repost"), _ => ("Save", "Remove") };
            (off, on, "l => [...document.querySelectorAll(`svg[aria-label=\"${l.replace('Undo ', '')}\"]`)].filter(e => e.getBoundingClientRect().height >= 24 && (!l.endsWith('Repost') || (e.innerHTML.match(/z/gi).length > 2) === (l !== 'Repost'))).map(e => e.closest('[role=button],button') || e.parentElement)[0]")
        }
    };
    let (from, to) = if p.on { (off, on) } else { (on, off) };
    format!("mayPress => {{ if ({c}.some(x => location.pathname.startsWith(x))) return 'blocked'; const net = {NET}; const find = {find}; const sure = [...document.querySelectorAll('[role=dialog] button, [role=dialog] [role=button]')].find(e => e.innerText.trim() === 'Unfollow'); if (sure && !mayPress) {{ sure.click(); return 'wait'; }} if (net.ok) return 'done'; if (net.bad) return 'said it was refused'; if (net.sent) return 'wait'; if (find({to:?})) return 'done'; const b = find({from:?}); if (!b || !mayPress || !Object.keys(b).some(k => k.startsWith('__react'))) return 'wait'; b.click(); return 'pressed'; }}", c = json!(CHECKS))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn injects_and_clears_cursors_for_x_and_ig() {
        let xr = CapturedReq { url: "https://api.x.com/g".into(), method: "POST".into(), headers: vec![], body: Some(r#"{"variables":{"count":20,"cursor":"old"}}"#.into()) };
        assert!(!with_cursor(Source::X, &xr, None).1.unwrap().contains("old"));
        assert!(with_cursor(Source::X, &xr, Some("C2")).1.unwrap().contains("\"cursor\":\"C2\""));
        let ir = CapturedReq { url: "https://www.instagram.com/api/graphql".into(), method: "POST".into(), headers: vec![("X-FB-Friendly-Name".into(), "PolarisClipsTabDesktopPaginationQuery".into())], body: Some("doc_id=1&variables=%7B%22after%22%3A%22old%22%2C%22first%22%3A10%7D".into()) };
        assert!(is_ig_reels_req(&ir));
        assert_eq!(sharer_body("fb_dtsg=T&doc_id=1&variables=%7B%7D", "N", 7, "a=="), "fb_dtsg=T&fb_api_req_friendly_name=N&variables=%7B%22mediaId%22%3A%227%22%2C%22shid%22%3A%22a%3D%3D%22%7D&doc_id=35290811890565041");
        let home = CapturedReq { headers: vec![("X-FB-Friendly-Name".into(), "PolarisFeedTimelineRootV2Query".into())], body: Some("__crn=comet.igweb.PolarisClipsTabDesktopProfiledContentRoute".into()), ..ir.clone() };
        assert!(!is_ig_reels_req(&home));
        assert!(pct_decode(&with_cursor(Source::Instagram, &ir, Some("N9")).1.unwrap()).contains("\"after\":\"N9\""));
        assert!(pct_decode(&with_cursor(Source::Instagram, &ir, None).1.unwrap()).contains("\"first\":12"));
    }
}
