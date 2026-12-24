//! What the computer says over `lane`, in `DOOM2`'s short form, made into the whole state again.

use crate::share::{Harness, Menu, Model, Pick};
use crate::{Account, Near, Page, Post, Status};
use lane::{Event, Plan};
use rune::Waker;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

pub const PORT: u16 = 7666;
const POST_LRU: usize = 24;

pub enum News {
    /// The state, the posts next to the one on screen, and the last of this phone's marks it counts in.
    Status(Status, Near, Option<u64>),
    Page(Option<Page>),
    Menu(Menu),
    Jpeg(Vec<u8>),
    Offline,
}

pub fn run(address: String, commands: Receiver<String>, news: Sender<News>, wake: Waker) {
    let plan = Plan {
        address, port: PORT, hello: "DOOM2\nnear\nt3\n".into(), agreed: |line| line == "lane",
        blob: |line| line.strip_prefix('J')?.parse().ok(), keep, merge,
    };
    let heard = Mutex::new(Heard::default());
    lane::run(plan, commands, move |event| {
        let mut heard = heard.lock().unwrap();
        let item = match event {
            Event::Up => { *heard = Heard::default(); return true; }
            Event::Down => Some(News::Offline),
            Event::Blob(_, jpeg) => Some(News::Jpeg(jpeg)),
            Event::Line(line) => serde_json::from_str(&line).ok().map(|v| heard.apply(&v)),
        };
        let Some(item) = item else { return true };
        let listened = news.send(item).is_ok();
        wake();
        listened
    });
}

/// Moves that only make sense while the finger makes them.
const MOVES: [&str; 6] = ["by-", "lean:", "pull:", "scrub:", "fling", "hold"];

/// What still counts after a drop: what is about one post does whenever it comes, a swipe or a switch
/// only for a moment, or it would surprise.
fn keep(line: &str, age: Duration) -> bool {
    if ["mark:", "link:", "lean:0", "pull:0"].iter().any(|k| line.starts_with(k)) { return true; }
    let most = if MOVES.iter().any(|m| line.starts_with(m)) { 1 } else if line.contains(':') || line.starts_with("page ") { 30 } else { 4 };
    age < Duration::from_secs(most)
}

/// Joins what piled up: moves add up, and of a value that changed many times the last counts.
fn merge(lines: Vec<String>) -> Vec<String> {
    let kind = |line: &str| ["by-", "vol:", "scrub:", "pull:", "lean:", "mark:"].into_iter().find(|k| line.starts_with(k));
    let mut out: Vec<String> = Vec::new();
    for mut line in lines {
        if let Some(k) = kind(&line) && let Some(back) = out.iter().rev().take_while(|l| kind(l).is_some()).position(|l| l.starts_with(k)) {
            let was = out.remove(out.len() - 1 - back);
            if k == "by-" {
                let sum = |l: &str| l[3..].parse::<i32>().unwrap_or(0);
                line = format!("by-{}", sum(&was) + sum(&line));
            }
        }
        out.push(line);
    }
    out
}

/// The Tailscale app shows this device's own address first, so that is the one people copy.
pub fn is_this_device(address: &str) -> bool {
    let host = address.split(':').next().unwrap_or_default();
    host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| !ip.is_unspecified() && !ip.is_loopback() && std::net::UdpSocket::bind((ip, 0)).is_ok())
}

/// The state as told so far on this connection.
#[derive(Default)]
struct Heard {
    status: Status,
    near: Near,
    mark: Option<u64>,
    /// The posts the computer has told, in its own order: it sends their ids only from then on.
    posts: VecDeque<Post>,
}

fn read_post(id: &str, p: &Value) -> Post {
    let words = |k| p[k].as_str().unwrap_or_default().into();
    let mut post = Post {
        id: id.into(), author: words("a"), handle: words("h"), text: words("x"),
        chat: words("c"), likes: p["l"].as_u64().unwrap_or(0), replies: p["r"].as_u64().unwrap_or(0), media: p["m"].as_u64().unwrap_or(0) as usize,
        ..Post::default()
    };
    if let Some(f) = p["f"].as_u64() { flag(&mut post, f as u8); }
    post
}

fn flag(p: &mut Post, f: u8) {
    p.liked = f & 1 != 0; p.reposted = f & 2 != 0; p.following = f & 4 != 0;
    p.interested = f & 8 != 0; p.disliked = f & 16 != 0; p.shared = f & 32 != 0;
}

/// What a post can be sent to, from the computer's short form.
fn read_menu(m: &Value) -> Menu {
    let words = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let rows = |v: &Value| v.as_array().cloned().unwrap_or_default();
    Menu {
        harnesses: rows(&m["h"]).iter().map(|h| Harness {
            id: words(&h[0]), name: words(&h[1]),
            models: rows(&h[2]).iter().map(|m| Model {
                id: words(&m[0]), name: words(&m[1]), usual: words(&m[2]),
                efforts: rows(&m[3]).iter().map(|e| (words(&e[0]), words(&e[1]))).collect(),
            }).collect(),
        }).filter(|h| !h.models.is_empty()).collect(),
        pick: Pick { harness: words(&m["u"][0]), model: words(&m["u"][1]), effort: words(&m["u"][2]) },
    }
}

impl Heard {
    fn remember(&mut self, post: Post) {
        self.posts.push_back(post);
        if self.posts.len() > POST_LRU { self.posts.pop_front(); }
    }

    fn apply(&mut self, v: &Value) -> News {
        if let Some(g) = v.get("g") {
            let words = |k| g[k].as_str().unwrap_or_default().into();
            return News::Page((!g.is_null()).then(|| Page { source: words("s"), field: words("k"), failed: words("e") }));
        }
        if let Some(m) = v.get("m") { return News::Menu(read_menu(m)); }
        let st = &mut self.status;
        if let Some(u) = v["u"].as_array() {
            let words = |i: usize| u.get(i).and_then(Value::as_str).unwrap_or_default().to_owned();
            st.ordered = (words(0), u.get(1).and_then(Value::as_bool).unwrap_or(false), words(2));
        }
        if let Some(f) = v["f"].as_u64() {
            st.open = f & 1 != 0;
            st.source = if f & 2 != 0 { "ig" } else { "x" }.into();
            st.auto = f & 4 != 0;
            st.muted = f & 8 != 0;
            st.refreshing = f & 16 != 0;
            st.paused = f & 32 != 0;
            st.signed_out = f & 64 != 0;
            st.video = f & 128 != 0;
            st.top = f & 256 != 0;
            st.thread = f & 512 != 0;
            st.can_dive = f & 1024 != 0;
        }
        if let Some(z) = v["z"].as_u64() { st.depth = z as u8; }
        if let Some(o) = v["o"].as_u64() { st.heard = o; }
        if let Some(q) = v["q"].as_str() { st.wants = q.into(); }
        if let Some(vol) = v["v"].as_i64() { st.volume = (vol >= 0).then_some(vol as u8); }
        if let Some(s) = v["s"].as_u64() { st.speed = s as u32; }
        if let Some(w) = v["w"].as_u64() { st.viewing = w as usize; }
        if let Some(t) = v["t"].as_u64() { st.time = t as f32; }
        if let Some(d) = v["d"].as_u64() { st.length = d as f32; }
        if let Some(n) = v["n"].as_str() { st.note = n.into(); }
        if let Some(e) = v["e"].as_u64() { self.mark = Some(e); }
        if let Some(arr) = v["a"].as_array() {
            st.accounts = arr.iter().filter_map(|a| {
                let r = a.as_array()?;
                Some(Account {
                    source: if r.first()?.as_u64()? != 0 { "ig" } else { "x" }.into(),
                    dir: r.get(1)?.as_str()?.into(),
                    name: r.get(2)?.as_str()?.into(),
                    on: r.get(3)?.as_u64()? != 0,
                })
            }).collect();
        }
        if let Some(p) = v.get("p") { self.current(p); }
        for p in v["c"].as_array().into_iter().flatten() {
            if let Some(id) = p["i"].as_str() { self.remember(read_post(id, p)); }
        }
        if let Some(k) = v.get("k") {
            let find = |id: &Value| self.posts.iter().find(|p| Some(p.id.as_str()) == id.as_str()).cloned();
            // Up to the first one not known: what comes after it isn't next.
            let list = |k: &Value| k.as_array().into_iter().flatten().map_while(find).collect();
            self.near = Near { before: list(&k["b"]), after: list(&k["n"]), other: find(&k["o"]) };
        }
        News::Status(self.status.clone(), self.near.clone(), self.mark)
    }

    fn current(&mut self, p: &Value) {
        if p.is_null() { self.status.post = None; return; }
        if let Some(id) = p["i"].as_str() {
            let known = self.posts.iter().position(|c| c.id == id).and_then(|at| self.posts.remove(at));
            let mut post = known.unwrap_or_else(|| read_post(id, p));
            if let Some(f) = p["f"].as_u64() { flag(&mut post, f as u8); }
            if let Some(c) = p["c"].as_str() { post.chat = c.into(); }
            self.remember(post.clone());
            self.status.post = Some(post);
        } else if let Some(cur) = &mut self.status.post {
            if let Some(f) = p["f"].as_u64() { flag(cur, f as u8); }
            if let Some(c) = p["c"].as_str() { cur.chat = c.into(); }
            if let Some(l) = p["l"].as_u64() { cur.likes = l; }
            if let Some(r) = p["r"].as_u64() { cur.replies = r; }
            let cur = cur.clone();
            for c in self.posts.iter_mut().chain(&mut self.near.before).chain(&mut self.near.after).chain(&mut self.near.other).filter(|c| c.id == cur.id) { c.clone_from(&cur); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_piles_up_is_joined_without_changing_the_order() {
        let join = |lines: &[&str]| merge(lines.iter().map(|l| (*l).to_owned()).collect()).join(" ");
        assert_eq!(join(&["by-3", "by-4", "by--2"]), "by-5");
        assert_eq!(join(&["lean:5", "lean:9", "next", "mark:a:1", "lean:0", "next", "mark:a:2"]), "lean:9 next mark:a:1 lean:0 next mark:a:2");
        assert_eq!(join(&["vol:3", "mark:a:1", "vol:4", "mark:a:2"]), "vol:4 mark:a:2");
        assert_eq!(join(&["hold", "by-3", "fling9", "hold", "by-1"]), "hold by-3 fling9 hold by-1");
        assert_eq!(join(&["scrub:1", "seek:2"]), "scrub:1 seek:2");
    }

    #[test]
    fn the_menu_and_the_chat_come_in_short_form() {
        let mut h = Heard::default();
        let News::Menu(m) = h.apply(&serde_json::from_str(r#"{"m":{"h":[["a","A",[["m","M","low",[["low","Low"]]],["n","N","",[]]]],["b","B",[]]],"u":["a","m","low"]}}"#).unwrap()) else { panic!() };
        assert_eq!((m.harnesses.len(), m.harnesses[0].models.len(), m.harnesses[0].models[0].efforts[0].1.as_str(), m.pick.model.as_str()), (1, 2, "Low", "m"));
        let mut told = |line: &str| match h.apply(&serde_json::from_str(line).unwrap()) { News::Status(s, ..) => (s.post.unwrap().chat, s.ordered), _ => panic!() };
        assert_eq!(told(r#"{"p":{"i":"1","a":"A"}}"#), (String::new(), Default::default()));
        assert_eq!(told(r#"{"p":{"c":"e/t"},"u":["x-1",true,"e/t"]}"#), ("e/t".into(), ("x-1".into(), true, "e/t".into())));
    }

    #[test]
    fn neighbours_are_told_once_and_then_by_id() {
        let mut h = Heard::default();
        let mut told = |line: &str| match h.apply(&serde_json::from_str(line).unwrap()) {
            News::Status(s, n, mark) => (s.post.map(|p| (p.id, p.author, p.liked)), n.before.iter().map(|p| p.author.clone()).collect::<String>(), n.after.iter().map(|p| p.author.clone()).collect::<String>(), mark),
            _ => panic!(),
        };
        let post = |id: &str, by: &str, liked| Some((id.to_owned(), by.to_owned(), liked));
        assert_eq!(told(r#"{"p":{"i":"1","a":"A"},"k":{"b":[],"n":["2","3"],"o":null},"c":[{"i":"2","a":"B"},{"i":"3","a":"C","f":1}],"e":0}"#), (post("1", "A", false), String::new(), "BC".into(), Some(0)));
        assert_eq!(told(r#"{"p":{"i":"2","f":0},"k":{"b":["1"],"n":["3","4"],"o":null},"c":[{"i":"4","a":"D"}],"e":7}"#), (post("2", "B", false), "A".into(), "CD".into(), Some(7)));
        assert_eq!(told(r#"{"p":{"f":1}}"#).0, post("2", "B", true));
    }
}
