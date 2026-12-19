//! "Send to T3": saves a post where an agent can read it, then starts a T3 Code thread about it.
//! What that thread does is written in the folder's own AGENTS.md.

use crate::feed::{Post, Source};
use serde_json::json;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const MODEL: [&str; 6] = ["--provider", "antigravity", "--model", "gemini-helium", "--option", "thought_level=high"];
/// Answers to pass along: often they say what is wrong with the post.
const REPLIES: usize = 20;

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The folder of the Social Finds project.
fn folder() -> PathBuf {
    std::env::var_os("DOOM_FINDS").map_or_else(|| home().join("Projects/social-finds"), Into::into)
}

/// The message for the thread. Without a request from the owner it asks for a check of the post.
fn message(source: Source, post: &Post, name: &str, link: &str, request: &str) -> String {
    let kind = if source == Source::X { "post on X" } else { "Instagram reel" };
    let request = match request.trim() {
        "" => {
            "Analyse it. List what it mentions: topics, tools, people, claims and GitHub repositories. \
             Research those on the web and check whether what it says is true. Then tell me what it is \
             worth and whether it could help me."
        }
        request => request,
    };
    format!("{request}\n\nThe find: finds/{name}, a {kind} by @{}\n{link}", post.handle)
}

/// Takes a few seconds, so it belongs on a thread of its own.
pub fn send(source: Source, post: &Post, replies: &[Post], request: &str) -> Result<(), String> {
    let link = match source {
        Source::X => format!("https://x.com/{}/status/{}", post.handle, post.id),
        Source::Instagram => format!("https://www.instagram.com/reel/{}/", post.id),
    };
    let name = format!("{}-{}", source.slug(), post.id);
    let find = folder().join("finds").join(&name);
    let replies = &replies[..replies.len().min(REPLIES)];
    let saved = json!({"link": link, "post": post, "replies": replies});
    std::fs::create_dir_all(&find).map_err(|e| e.to_string())?;
    std::fs::write(find.join("post.json"), format!("{saved:#}")).map_err(|e| e.to_string())?;

    // Only until the thread names itself.
    let blurb = if !post.text.is_empty() {
        post.text.as_str()
    } else if let Some(a) = &post.article {
        a.title.as_str()
    } else if let Some(c) = &post.preview {
        c.title.as_str()
    } else {
        ""
    };
    let words: String = blurb.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(48).collect();
    let t3 = std::env::var_os("DOOM_T3").map_or_else(|| home().join(".local/bin/t3"), Into::into);
    let mut child = Command::new(t3)
        .args(["thread", "start", "--title", format!("@{}: {words}", post.handle).trim_end_matches(": ")])
        .args(MODEL)
        .arg(folder())
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "T3 Code isn't installed".to_owned())?;
    let text = message(source, post, &name, &link, request);
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if done.status.success() {
        return Ok(());
    }
    eprintln!("t3: {}", String::from_utf8_lossy(&done.stderr));
    Err("T3 Code didn't take that. Is it running?".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_words_replace_the_usual_request() {
        let post = Post { handle: "a".into(), ..Post::default() };
        let usual = message(Source::X, &post, "x-1", "L", "  ");
        assert!(usual.starts_with("Analyse it.") && usual.ends_with("finds/x-1, a post on X by @a\nL"));
        assert!(message(Source::X, &post, "x-1", "L", "Is it free?").starts_with("Is it free?\n\nThe find"));
    }
}
