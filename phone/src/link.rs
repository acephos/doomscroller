//! Finds the reel or post in what Instagram's or X's Share button gives. Compiled into the phone app and the monitor app.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// The reel's code, and Instagram's token for the account that shared it.
    Reel { code: String, by: Option<String> },
    /// Instagram's short share link, which only says where the reel is once it is opened.
    Short(String),
    Post { handle: String, id: String },
}

impl Link {
    /// The first reel or post linked to in `text`.
    pub fn find(text: &str) -> Option<Self> { text.split_whitespace().find_map(Self::read) }

    fn read(word: &str) -> Option<Self> {
        let rest = &word[word.find("https://").or_else(|| word.find("http://"))?..];
        let rest = rest.split_once("://")?.1.split('#').next()?;
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut parts = rest.split('/').filter(|p| !p.is_empty());
        let host = parts.next()?.to_ascii_lowercase();
        let parts: Vec<&str> = parts.collect();
        let site = ["www.", "m.", "mobile."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(&host);
        let name = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        match (site, &parts[..]) {
            ("instagram.com", ["share", "reel" | "p", code] | ["share", code]) if name(code) => Some(Self::Short(parts.join("/"))),
            ("instagram.com", ["reel" | "reels" | "p" | "tv", code, ..] | [_, "reel" | "p", code, ..]) if name(code) => Some(Self::Reel { code: (*code).to_owned(), by: token(query) }),
            ("x.com" | "twitter.com", ["i", "web", "status", id, ..]) => Self::post("i", id),
            ("x.com" | "twitter.com", [handle, "status", id, ..]) if name(handle) => Self::post(handle, id),
            _ => None,
        }
    }

    fn post(handle: &str, id: &str) -> Option<Self> {
        let id: String = id.chars().take_while(char::is_ascii_digit).collect();
        (!id.is_empty() && id.len() <= 20).then(|| Self::Post { handle: handle.to_owned(), id })
    }

    /// `ig` or `x`.
    pub fn site(&self) -> &'static str { if matches!(self, Self::Post { .. }) { "x" } else { "ig" } }

    /// The same link, for whichever account is in use.
    #[allow(dead_code)] // The phone's.
    pub fn plain(&self) -> Self {
        match self { Self::Reel { code, .. } => Self::Reel { code: code.clone(), by: None }, other => other.clone() }
    }

    pub fn url(&self) -> String {
        match self {
            Self::Reel { code, by: None } => format!("https://www.instagram.com/reel/{code}/"),
            Self::Reel { code, by: Some(token) } => format!("https://www.instagram.com/reel/{code}/?igsh={token}"),
            Self::Short(path) => format!("https://www.instagram.com/{path}/"),
            Self::Post { handle, id } => format!("https://x.com/{handle}/status/{id}"),
        }
    }
}

/// Instagram keeps renaming the part that says who shared a link (`igshid`, `igsh`, `knvt`...), so it is told by its look.
fn token(query: &str) -> Option<String> {
    query.split('&').filter_map(|p| p.split_once('=')).filter(|(k, _)| !k.starts_with("utm_") && !matches!(*k, "img_index" | "hl" | "next"))
        .map(|(_, v)| v.replace("%3D", "=").replace("%3d", "="))
        .find(|v| (8..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'=')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_reels_and_posts_in_shared_text() {
        let by = |c: &str, by: Option<&str>| Some(Link::Reel { code: c.into(), by: by.map(str::to_owned) });
        let reel = |c: &str| by(c, None);
        let post = |h: &str, i: &str| Some(Link::Post { handle: h.into(), id: i.into() });
        for (text, want) in [
            ("https://www.instagram.com/reel/DgkNanCogjn/?igsh=MWx5dGVzdA==", by("DgkNanCogjn", Some("MWx5dGVzdA=="))),
            ("https://www.instagram.com/reel/abc/?utm_source=ig_web_copy_link&knvt=MWx5dGVzdA%3D%3D", by("abc", Some("MWx5dGVzdA=="))),
            ("Look at this https://instagram.com/reels/Dgk_N-n/", reel("Dgk_N-n")),
            ("https://www.instagram.com/some.one/reel/abc/", reel("abc")),
            ("https://www.instagram.com/p/abc?img_index=1", reel("abc")),
            ("https://www.instagram.com/share/reel/BAx9_z", Some(Link::Short("share/reel/BAx9_z".into()))),
            ("https://www.instagram.com/share/BAx9_z/", Some(Link::Short("share/BAx9_z".into()))),
            ("https://x.com/ann/status/2134647710464774642?s=20", post("ann", "2134647710464774642")),
            ("words\nhttps://twitter.com/ann/status/12/photo/1", post("ann", "12")),
            ("https://x.com/i/web/status/12", post("i", "12")),
            ("https://www.instagram.com/stories/ann/123/", None),
            ("https://www.instagram.com/ann/", None),
            ("https://instagram.com.evil.example/reel/abc/", None),
            ("https://evil.example/x.com/ann/status/12", None),
            ("https://x.com/ann/status/", None),
            ("no link here", None),
        ] {
            assert_eq!(Link::find(text), want, "{text}");
            if let Some(link) = want { assert_eq!(link.plain().url().find('?'), None); assert_eq!(Link::find(&link.url()), Some(link)); }
        }
    }
}
