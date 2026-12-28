//! "Send to T3": saves a post for `~/Projects/social-finds` and starts a T3 Code chat about it, with the harness and
//! model picked on the phone.

use crate::feed::{Post, Source};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// What a post goes to until the owner picks something else.
const USUAL: [&str; 3] = ["antigravity", "gemini-helium", "high"];
/// What T3 calls the option that says how hard a model thinks.
const EFFORT: [&str; 3] = ["effort", "reasoningEffort", "thought_level"];
/// The library's own door to a harness, as T3 lists it: the same Claude, model and effort, but the first answer comes
/// from one that has only this task and tools that read (`~/Projects/social-finds/tool/claude.blood`). It is no pick.
const DOOR: [&str; 2] = ["claudeAgent", "finds"];
/// How long a chat stays prepared for an owner who is still typing. It holds about 120 MB.
const PATIENCE: Duration = Duration::from_secs(180);

fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
fn folder() -> PathBuf { std::env::var_os("DOOM_FINDS").map_or_else(|| home().join("Projects/social-finds"), Into::into) }
fn t3_home() -> PathBuf { std::env::var_os("T3CODE_HOME").map_or_else(|| home().join(".t3"), Into::into) }
fn picked_path() -> PathBuf { crate::data_dir().join("t3.json") }

/// A harness (T3 says provider), one of its models, and how hard it thinks (empty: the model has no such setting).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pick { harness: String, model: String, effort: String }

impl Pick {
    fn usual() -> Self { let [h, m, e] = USUAL.map(str::to_owned); Self { harness: h, model: m, effort: e } }
}

struct Harness { id: String, models: Vec<Model> }
struct Model { id: String, option: String, usual: String, efforts: Vec<(String, String)> }

/// The harnesses that are signed in, with the models T3 offers first: read from what T3 keeps for its own menu. The
/// phone's menu comes from `remote/menu.blood`, which has to allow the same ones.
fn harnesses(t3: &Path) -> Vec<Harness> {
    let mut files: Vec<_> = std::fs::read_dir(t3.join("caches")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    files.iter().filter_map(|f| harness(&serde_json::from_slice(&std::fs::read(f).ok()?).ok()?)).collect()
}

fn harness(v: &Value) -> Option<Harness> {
    let words = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let is = |k: &str| v[k].as_bool() == Some(true);
    if !is("enabled") || !is("installed") || !matches!(v["status"].as_str(), Some("ready" | "warning")) { return None; }
    let models: Vec<Model> = v["models"].as_array()?.iter().filter(|m| m["isLegacy"].as_bool() != Some(true)).filter_map(|m| {
        let id = words(&m["slug"])?;
        let ask = m["capabilities"]["optionDescriptors"].as_array().into_iter().flatten()
            .find(|o| o["type"] == "select" && EFFORT.iter().any(|e| o["id"] == *e));
        let mut model = Model { id, option: String::new(), usual: String::new(), efforts: Vec::new() };
        if let Some(ask) = ask {
            // Values T3 writes into the message itself aren't options of the model.
            let written = |id: &Value| ask["promptInjectedValues"].as_array().is_some_and(|l| l.contains(id));
            let options: Vec<&Value> = ask["options"].as_array().into_iter().flatten().filter(|o| !written(&o["id"])).collect();
            model.efforts = options.iter().filter_map(|o| { let id = words(&o["id"])?; Some((id.clone(), words(&o["label"]).unwrap_or(id))) }).collect();
            model.option = words(&ask["id"])?;
            model.usual = options.iter().find(|o| o["isDefault"] == true).and_then(|o| words(&o["id"]))
                .or_else(|| words(&ask["currentValue"])).filter(|u| model.efforts.iter().any(|e| e.0 == *u))
                .or_else(|| model.efforts.first().map(|e| e.0.clone())).unwrap_or_default();
        }
        Some(model)
    }).collect();
    words(&v["displayName"])?;
    (!models.is_empty()).then_some(Harness { id: words(&v["instanceId"])?, models })
}

fn find<'a>(list: &'a [Harness], pick: &Pick) -> Option<&'a Model> {
    list.iter().find(|h| h.id == pick.harness)?.models.iter()
        .find(|m| m.id == pick.model && (m.efforts.is_empty() && pick.effort.is_empty() || m.efforts.iter().any(|e| e.0 == pick.effort)))
}

/// What was picked last, else the usual, else the first there is.
fn settle(list: &[Harness], last: Option<Pick>) -> Pick {
    let first = || list.iter().find(|h| h.id != DOOR[1]).map(|h| Pick { harness: h.id.clone(), model: h.models[0].id.clone(), effort: h.models[0].usual.clone() });
    last.into_iter().chain([Pick::usual()]).find(|p| find(list, p).is_some()).or_else(first).unwrap_or_else(Pick::usual)
}

fn last() -> Option<Pick> { serde_json::from_slice(&std::fs::read(picked_path()).ok()?).ok() }

fn remember(pick: &Pick) {
    let (to, new) = (picked_path(), picked_path().with_extension("new"));
    if let Ok(bytes) = serde_json::to_vec(pick) && std::fs::write(&new, bytes).is_ok() { let _ = std::fs::rename(new, to); }
}

/// What `t3` is told of the pick. A pick T3 no longer offers is refused: it must not become another model unseen.
fn arguments(list: &[Harness], pick: Option<&Pick>) -> Result<Vec<String>, String> {
    let pick = pick.cloned().unwrap_or_else(|| settle(list, last()));
    let option = match find(list, &pick) {
        Some(m) => m.option.as_str(),
        None if list.is_empty() && pick == Pick::usual() => EFFORT[2],
        None => return Err("T3 Code no longer offers that model. Pick another".to_owned()),
    };
    let door = Pick { harness: DOOR[1].to_owned(), ..pick.clone() };
    let harness = if pick.harness == DOOR[0] && find(list, &door).is_some() { door.harness } else { pick.harness };
    let mut args = vec!["--provider".into(), harness, "--model".into(), pick.model];
    if !option.is_empty() { args.extend(["--option".into(), format!("{option}={}", pick.effort)]); }
    Ok(args)
}

fn message(source: Source, post: &Post, name: &str, link: &str, req: &str, is_comment: bool) -> String {
    let kind = match (source, is_comment) {
        (Source::X, _) => "post on X",
        (Source::Instagram, true) => "Instagram reel comment",
        (Source::Instagram, false) => "Instagram reel",
    };
    let body = match req.trim() {
        "" => "Check this find and tell me what it is worth to me.",
        r => r,
    };
    format!("{body}\n\nThe find: finds/{name}, a {kind} by @{}\n{link}", post.handle)
}

fn title(post: &Post) -> String {
    let blurb = if !post.text.is_empty() { &post.text }
        else if let Some(a) = &post.article { &a.title }
        else if let Some(c) = &post.preview { &c.title }
        else { "" };
    let words: String = blurb.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect();
    format!("@{}: {words}", post.handle).trim_end_matches(": ").to_owned()
}

/// A post to send, with the owner's words.
/// `above`: the posts it answers, oldest first.
pub struct Order { pub source: Source, pub post: Post, pub above: Vec<Post>, pub replies: Vec<Post>, pub reel_id: Option<String>, pub prompt: String, pub pick: Option<Pick> }

impl Order {
    /// Puts the post where the chat looks for it. The find's name, and what to tell the chat.
    fn save(&self) -> Result<(String, String), String> {
        let (post, id) = (&self.post, &self.post.id);
        let (link, name, is_comment) = match (self.source, self.reel_id.as_deref()) {
            (Source::X, _) => (format!("https://x.com/{}/status/{id}", post.handle), format!("x-{id}"), false),
            (Source::Instagram, Some(rid)) if rid != id => (format!("https://www.instagram.com/reel/{rid}/"), format!("ig-{rid}-c-{id}"), true),
            (Source::Instagram, _) => (format!("https://www.instagram.com/reel/{id}/"), format!("ig-{id}"), false),
        };
        let find = folder().join("finds").join(&name);
        let above = &self.above[self.above.len().saturating_sub(4)..];
        let saved = json!({"link": link, "post": post, "above": above, "replies": &self.replies[..self.replies.len().min(20)]});
        std::fs::create_dir_all(&find).map_err(|e| e.to_string())?;
        std::fs::write(find.join("post.json"), format!("{saved:#}")).map_err(|e| e.to_string())?;
        let message = message(self.source, post, &name, &link, &self.prompt, is_comment);
        Ok((name, message))
    }
}

/// Has the library's own program (`~/Projects/social-finds/tool`) do something, while nobody waits for it. It runs beside
/// Doom, not as part of it, so scrolling comes first. Without that program a chat works all the same, with more to find out.
fn finds(words: &[&str]) {
    let tool = std::env::var_os("DOOM_FINDS_TOOL").map_or_else(|| home().join(".local/bin/finds"), Into::into);
    if !tool.exists() { return; }
    let mut home = std::ffi::OsString::from("FINDS_HOME=");
    home.push(folder());
    let child = Command::new("systemd-run").args(["--user", "--quiet", "--collect", "--nice=5", "-E"]).arg(home).arg(tool).args(words)
        .stdin(Stdio::null()).stdout(Stdio::null()).spawn();
    match child {
        Ok(mut c) => { std::thread::spawn(move || c.wait()); }
        Err(e) => eprintln!("finds: {e}"),
    }
}

enum Job { Prepare(Box<Post>, Option<Pick>), Forget, Send(Box<Order>, Box<dyn FnOnce(Result<String, String>) + Send>) }

/// Starts chats. `t3` takes 1.6 s to get going and then waits for its message, so it is started when the phone opens
/// its sheet: from the tap on Send to the chat's id takes 0.35 s then instead of 2.
pub struct Desk(Sender<Job>);

impl Desk {
    pub fn open() -> Self {
        let (tell, jobs) = channel();
        std::thread::spawn(move || attend(&jobs));
        Self(tell)
    }
    pub fn prepare(&self, post: Post, pick: Option<Pick>) { let _ = self.0.send(Job::Prepare(Box::new(post), pick)); }
    pub fn forget(&self) { let _ = self.0.send(Job::Forget); }
    /// `done` hears where the chat is, as `ENVIRONMENT/THREAD`, or why there is none.
    pub fn send(&self, order: Order, done: impl FnOnce(Result<String, String>) + Send + 'static) { let _ = self.0.send(Job::Send(Box::new(order), Box::new(done))); }
}

/// `t3`, waiting for its message. Without one it ends and starts nothing.
struct Ready { args: Vec<String>, child: Child }

impl Ready {
    fn start(args: Vec<String>) -> Result<Self, String> {
        let t3 = std::env::var_os("DOOM_T3").map_or_else(|| home().join(".local/bin/t3"), Into::into);
        if !t3.exists() { return Err("T3 Code isn't installed".to_owned()); }
        // `nice`: it starts while a video plays.
        let child = Command::new("nice").arg(t3).args(["thread", "start"]).args(&args).arg(folder()).arg("-")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        Ok(Self { args, child })
    }

    /// Hands over the message. The id comes back before `t3` has tidied up after itself, which nobody waits for.
    fn tell(mut self, message: &str) -> Result<String, String> {
        let said = self.child.stdin.take().is_some_and(|mut to| to.write_all(message.as_bytes()).is_ok());
        let mut id = String::new();
        if said && let Some(out) = self.child.stdout.take() { let _ = BufReader::new(out).read_line(&mut id); }
        let id = id.trim().to_owned();
        if !id.is_empty() { self.put_away(); return Ok(id); }
        let mut why = String::new();
        if let Some(mut e) = self.child.stderr.take() { let _ = e.read_to_string(&mut why); }
        let _ = self.child.wait();
        eprintln!("t3: {}", why.trim());
        Err("T3 Code didn't take that. Is it running?".to_owned())
    }

    fn put_away(mut self) {
        drop(self.child.stdin.take());
        std::thread::spawn(move || self.child.wait());
    }
}

fn attend(jobs: &Receiver<Job>) {
    let mut ready: Option<(Ready, Instant)> = None;
    loop {
        let job = match &ready {
            Some((_, until)) => jobs.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let args = |post: &Post, pick: Option<&Pick>| arguments(&harnesses(&t3_home()), pick)
            .map(|model| ["--title".to_owned(), title(post)].into_iter().chain(model).collect::<Vec<_>>());
        match job {
            Ok(Job::Prepare(post, pick)) => {
                let Ok(args) = args(&post, pick.as_ref()) else { continue };
                if ready.as_mut().is_some_and(|(r, _)| r.args == args && matches!(r.child.try_wait(), Ok(None))) { continue; }
                if let Some((old, _)) = ready.take() { old.put_away(); }
                ready = Ready::start(args).ok().map(|r| (r, Instant::now() + PATIENCE));
            }
            Ok(Job::Send(order, done)) => {
                let args = args(&order.post, order.pick.as_ref());
                let mut kept = ready.take().map(|(r, _)| r);
                let fits = |r: &mut Ready| args.as_ref() == Ok(&r.args) && matches!(r.child.try_wait(), Ok(None));
                let waiting = if kept.as_mut().is_some_and(fits) { kept.take() } else { None };
                if let Some(old) = kept { old.put_away(); }
                std::thread::spawn(move || done(args.and_then(|args| {
                    let (name, message) = order.save()?;
                    finds(&["prep", &name]); // the chat waits for less when this begins now
                    let thread = waiting.map_or_else(|| Ready::start(args), Ok)?.tell(&message)?;
                    finds(&["started", &name, &thread]);
                    if let Some(pick) = &order.pick { remember(pick); }
                    let place = std::fs::read_to_string(t3_home().join("userdata/environment-id")).unwrap_or_default();
                    Ok(if place.trim().is_empty() { String::new() } else { format!("{}/{thread}", place.trim()) })
                })));
            }
            Ok(Job::Forget) | Err(RecvTimeoutError::Timeout) => if let Some((old, _)) = ready.take() { old.put_away(); },
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_owners_words_replace_the_usual_request() {
        let post = Post { handle: "a".into(), ..Post::default() };
        let usual = message(Source::X, &post, "x-1", "L", "  ", false);
        assert!(usual.starts_with("Check this find") && usual.ends_with("finds/x-1, a post on X by @a\nL"));
        assert!(message(Source::X, &post, "x-1", "L", "Is it free?", false).starts_with("Is it free?\n\nThe find"));
        assert!(message(Source::Instagram, &post, "ig-1-c-2", "L", "", true).contains("Instagram reel comment"));
    }

    fn pick(h: &str, m: &str, e: &str) -> Pick { Pick { harness: h.into(), model: m.into(), effort: e.into() } }

    fn list() -> Vec<Harness> {
        [json!({"enabled": true, "installed": true, "status": "ready", "instanceId": "claudeAgent", "displayName": "Claude", "models": [
            {"slug": "new", "name": "New", "capabilities": {"optionDescriptors": [
                {"id": "ultracode", "type": "boolean"},
                {"id": "effort", "type": "select", "options": [{"id": "low", "label": "Low"}, {"id": "high", "label": "High", "isDefault": true}, {"id": "ultrathink"}], "promptInjectedValues": ["ultrathink"]}]}},
            {"slug": "old", "name": "Old", "isLegacy": true}, {"slug": "bare", "name": "Bare"}]}),
         json!({"enabled": false, "installed": true, "status": "disabled", "instanceId": "off", "displayName": "Off", "models": [{"slug": "a"}]})]
            .iter().filter_map(harness).collect()
    }

    #[test]
    fn the_menu_holds_what_t3_offers() {
        let list = list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].models.iter().map(|m| (m.id.as_str(), m.usual.as_str(), m.efforts.len())).collect::<Vec<_>>(), [("new", "high", 2), ("bare", "", 0)]);
        assert_eq!(settle(&list, Some(pick("claudeAgent", "bare", ""))), pick("claudeAgent", "bare", ""));
        assert_eq!(settle(&list, Some(pick("claudeAgent", "old", "low"))), pick("claudeAgent", "new", "high"));
        assert_eq!(settle(&[], None), Pick::usual());
    }

    #[test]
    fn a_pick_becomes_arguments_or_is_refused() {
        let list = list();
        assert_eq!(arguments(&list, Some(&pick("claudeAgent", "new", "low"))).unwrap().join(" "), "--provider claudeAgent --model new --option effort=low");
        assert_eq!(arguments(&list, Some(&pick("claudeAgent", "bare", ""))).unwrap().join(" "), "--provider claudeAgent --model bare");
        for gone in [pick("claudeAgent", "old", ""), pick("claudeAgent", "new", "ultrathink"), pick("off", "a", ""), pick("claudeAgent", "new", "")] { assert!(arguments(&list, Some(&gone)).is_err()); }
        assert_eq!(arguments(&[], Some(&Pick::usual())).unwrap().join(" "), "--provider antigravity --model gemini-helium --option thought_level=high");
        assert!(arguments(&[], Some(&pick("claudeAgent", "new", "low"))).is_err());
    }

    #[test]
    fn claude_goes_through_the_librarys_door_when_t3_has_one() {
        let model = |id: &str| json!({"slug": id, "name": id, "capabilities": {"optionDescriptors": [{"id": "effort", "type": "select", "options": [{"id": "high", "label": "High"}]}]}});
        let one = |id: &str, status: &str, models: &[Value]| harness(&json!({"enabled": true, "installed": true, "status": status, "instanceId": id, "displayName": id, "models": models}));
        let told = |list: Vec<Option<Harness>>, p: Pick| arguments(&list.into_iter().flatten().collect::<Vec<_>>(), Some(&p)).map(|a| a.join(" "));
        let claude = || one("claudeAgent", "ready", &[model("a"), model("b")]);
        assert_eq!(told(vec![claude(), one("finds", "ready", &[model("a")])], pick("claudeAgent", "a", "high")).unwrap(), "--provider finds --model a --option effort=high");
        // Never another model, and never a door that is shut.
        assert_eq!(told(vec![claude(), one("finds", "ready", &[model("a")])], pick("claudeAgent", "b", "high")).unwrap(), "--provider claudeAgent --model b --option effort=high");
        assert_eq!(told(vec![claude(), one("finds", "error", &[model("a")])], pick("claudeAgent", "a", "high")).unwrap(), "--provider claudeAgent --model a --option effort=high");
        assert_eq!(settle(&[one("finds", "ready", &[model("a")]).unwrap(), claude().unwrap()], None).harness, "claudeAgent");
    }
}
