//! "Send to T3": saves a post for `~/Projects/social-finds` and spawns a T3 Code thread.

use crate::feed::{Post, Source};
use serde_json::json;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const MODEL: [&str; 6] = ["--provider", "antigravity", "--model", "gemini-helium", "--option", "thought_level=high"];

fn home() -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_default()) }
fn folder() -> PathBuf { std::env::var_os("DOOM_FINDS").map_or_else(|| home().join("Projects/social-finds"), Into::into) }

fn message(source: Source, post: &Post, name: &str, link: &str, req: &str, is_comment: bool) -> String {
    let kind = match (source, is_comment) {
        (Source::X, _) => "post on X",
        (Source::Instagram, true) => "Instagram reel comment",
        (Source::Instagram, false) => "Instagram reel",
    };
    let body = match req.trim() {
        "" => "Analyse it. List what it mentions: topics, tools, people, claims and GitHub repositories. Research those on the web and check whether what it says is true. Then tell me what it is worth and whether it could help me.",
        r => r,
    };
    format!("{body}\n\nThe find: finds/{name}, a {kind} by @{}\n{link}", post.handle)
}

pub fn send(source: Source, post: &Post, replies: &[Post], request: &str, reel_id: Option<&str>) -> Result<(), String> {
    let (link, name, is_comment) = match (source, reel_id) {
        (Source::X, _) => (format!("https://x.com/{}/status/{}", post.handle, post.id), format!("x-{}", post.id), false),
        (Source::Instagram, Some(rid)) if rid != post.id => (format!("https://www.instagram.com/reel/{rid}/"), format!("ig-{rid}-c-{}", post.id), true),
        (Source::Instagram, _) => (format!("https://www.instagram.com/reel/{}/", post.id), format!("ig-{}", post.id), false),
    };
    let find = folder().join("finds").join(&name);
    let saved = json!({"link": link, "post": post, "replies": &replies[..replies.len().min(20)]});
    std::fs::create_dir_all(&find).map_err(|e| e.to_string())?;
    std::fs::write(find.join("post.json"), format!("{saved:#}")).map_err(|e| e.to_string())?;
    let blurb = if !post.text.is_empty() { &post.text }
        else if let Some(a) = &post.article { &a.title }
        else if let Some(c) = &post.preview { &c.title }
        else { "" };
    let words: String = blurb.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect();
    let t3 = std::env::var_os("DOOM_T3").map_or_else(|| home().join(".local/bin/t3"), Into::into);
    let mut child = Command::new(t3)
        .args(["thread", "start", "--title", format!("@{}: {words}", post.handle).trim_end_matches(": ")])
        .args(MODEL)
        .arg(folder())
        .arg("-")
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "T3 Code isn't installed".to_owned())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(message(source, post, &name, &link, request, is_comment).as_bytes()).map_err(|e| e.to_string())?;
    }
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if done.status.success() { return Ok(()); }
    eprintln!("t3: {}", String::from_utf8_lossy(&done.stderr));
    Err("T3 Code didn't take that. Is it running?".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_owners_words_replace_the_usual_request() {
        let post = Post { handle: "a".into(), ..Post::default() };
        let usual = message(Source::X, &post, "x-1", "L", "  ", false);
        assert!(usual.starts_with("Analyse it.") && usual.ends_with("finds/x-1, a post on X by @a\nL"));
        assert!(message(Source::X, &post, "x-1", "L", "Is it free?", false).starts_with("Is it free?\n\nThe find"));
        assert!(message(Source::Instagram, &post, "ig-1-c-2", "L", "", true).contains("Instagram reel comment"));
    }
}
