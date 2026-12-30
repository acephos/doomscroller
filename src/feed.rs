//! Parses X and Instagram JSON/HTML payloads into normalized [`Post`] records and pagination cursors.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize, Default)]
pub enum Source {
    #[default]
    X,
    Instagram,
}

impl Source {
    pub const ALL: [Source; 2] = [Source::X, Source::Instagram];
    pub fn index(self) -> usize { self as usize }
    pub fn name(self) -> &'static str { match self { Self::X => "X", Self::Instagram => "Instagram" } }
    pub fn slug(self) -> &'static str { match self { Self::X => "x", Self::Instagram => "ig" } }
    pub fn from_slug(s: &str) -> Option<Self> { Self::ALL.into_iter().find(|x| x.slug() == s) }
    pub fn login(self) -> &'static str { match self { Self::X => "https://x.com/i/flow/login", Self::Instagram => "https://www.instagram.com/accounts/login/" } }
    pub fn logout(self) -> &'static str { match self { Self::X => "https://x.com/logout", Self::Instagram => "https://www.instagram.com/accounts/logout/" } }
    pub fn home(self) -> &'static str { match self { Self::X => "https://x.com/home", Self::Instagram => "https://www.instagram.com/reels/" } }
    pub fn session_cookie(self) -> (&'static str, &'static str) { match self { Self::X => ("x.com", "auth_token"), Self::Instagram => ("instagram.com", "sessionid") } }

    pub fn whoami(self) -> &'static str {
        match self {
            Self::X => "(s => { const me = s?.entities?.users?.entities?.[s?.session?.user_id]; const name = document.querySelector('nav a[aria-label=Profile]')?.getAttribute('href')?.slice(1) || me?.screen_name; const face = document.querySelector(`img[alt='@${name}']`)?.src || document.querySelector('[data-testid=SideNav_AccountSwitcher_Button] img')?.src || me?.profile_image_url_https; return name ? name + ' ' + (face || '').replace('_normal.', '_bigger.') : ''; })(window.__INITIAL_STATE__)",
            Self::Instagram => "(() => { for (const { textContent: t } of document.scripts) { const i = t.indexOf('\"PolarisViewer\",[],{'); if (i < 0) continue; const me = t.slice(i); const of = k => JSON.parse(me.match(new RegExp(`\"${k}\":(\"[^\"]*\")`))?.[1] || '\"\"'); if (of('username')) return of('username') + ' ' + of('profile_pic_url'); } const me = [...document.querySelectorAll('a[href]')].map(a => [a.getAttribute('href').replaceAll('/', ''), a]).find(([n, a]) => a.getAttribute('href') === `/${n}/` && a.querySelector('img')?.alt === `${n}'s profile picture`); return me ? me[0] + ' ' + me[1].querySelector('img').src : ''; })()",
        }
    }

    pub fn wants(self, url: &str) -> bool {
        match self {
            Self::X => url.contains("/HomeTimeline") || url.contains("/HomeLatestTimeline"),
            Self::Instagram => url.contains("instagram.com/graphql/query") || url.contains("instagram.com/api/graphql") || url.contains("/api/v1/clips/") || url.contains("/api/v1/feed/"),
        }
    }

    pub fn parse(self, json: &Value) -> Vec<Post> {
        let mut posts = Vec::new();
        match self {
            Self::X => walk_x(json, &mut posts),
            Self::Instagram => walk_ig(json, &mut posts),
        }
        posts
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Media { pub image: String, pub video: Option<String>, pub w: f32, pub h: f32 }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preview { pub title: String, pub site: String, pub url: String, pub image: Option<Media> }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Poll { pub choices: Vec<(String, u64)>, pub ends: i64 }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Article { pub title: String, pub text: String, pub cover: Option<Media> }

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Post {
    pub id: String,
    pub author: String,
    pub handle: String,
    pub avatar: String,
    pub text: String,
    pub at: i64,
    pub media: Vec<Media>,
    pub likes: u64,
    pub replies: u64,
    pub reposts: u64,
    pub views: u64,
    pub reposted_by: Option<String>,
    pub quote: Option<Box<Post>>,
    #[serde(default)] pub liked: bool,
    #[serde(default)] pub reposted: bool,
    #[serde(default)] pub saved: bool,
    #[serde(default)] pub following: bool,
    #[serde(default)] pub disliked: bool,
    #[serde(default)] pub shared: bool,
    /// The T3 chat it was sent to last, as `ENVIRONMENT/THREAD`.
    #[serde(default, skip_serializing_if = "String::is_empty")] pub chat: String,
    #[serde(default)] pub verified: bool,
    #[serde(default)] pub reply_to: Option<String>,
    #[serde(default)] pub preview: Option<Preview>,
    #[serde(default)] pub poll: Option<Poll>,
    #[serde(default)] pub article: Option<Article>,
    #[serde(default)] pub context: Option<String>,
    #[serde(default)] pub links: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act { Like, Repost, Follow, Interested, NotInterested, Share }

impl Act {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "like" => Self::Like, "repost" => Self::Repost, "follow" => Self::Follow,
            "interested" => Self::Interested, "notinterested" => Self::NotInterested,
            _ => return None,
        })
    }
    pub fn flag(self, post: &mut Post) -> &mut bool {
        match self {
            Self::Like => &mut post.liked, Self::Repost => &mut post.reposted, Self::Follow => &mut post.following,
            Self::Interested => &mut post.saved, Self::NotInterested => &mut post.disliked, Self::Share => &mut post.shared,
        }
    }
}

fn s(v: &Value) -> String { v.as_str().unwrap_or_default().to_owned() }
fn num(v: &Value) -> u64 { v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0) }

/// Finds X's `Bottom` timeline cursor or Instagram's `end_cursor` / `max_id` in a parsed JSON response.
pub fn cursor(source: Source, v: &Value) -> Option<String> {
    match source {
        Source::X => find_x_cursor(v),
        Source::Instagram => find_ig_cursor(v),
    }
}

fn find_x_cursor(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            if m.get("cursorType").and_then(Value::as_str) == Some("Bottom")
                && let Some(val) = m.get("value").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                return Some(val.to_owned());
            }
            m.values().find_map(find_x_cursor)
        }
        Value::Array(a) => a.iter().find_map(find_x_cursor),
        _ => None,
    }
}

fn find_ig_cursor(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            for k in ["end_cursor", "max_id"] {
                if let Some(val) = m.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    return Some(val.to_owned());
                }
            }
            m.values().find_map(find_ig_cursor)
        }
        Value::Array(a) => a.iter().find_map(find_ig_cursor),
        _ => None,
    }
}

/// Extracts embedded reels, pagination cursor, and `PolarisViewer` (`username pic`) from Instagram `/reels/` HTML.
pub fn ig_reels_html(html: &str) -> (Vec<Post>, Option<String>, Option<String>) {
    let (mut posts, mut cur, mut who) = (Vec::new(), None, None);
    let mut rest = html;
    let marker = r#"type="application/json""#;
    while let Some(i) = rest.find(marker) {
        let after = &rest[i + marker.len()..];
        let Some(gt) = after.find('>') else { break };
        let body = &after[gt + 1..];
        let Some(end) = body.find("</script>") else { break };
        let slice = &body[..end];
        rest = &body[end + 9..];
        if who.is_none() && let Some(at) = slice.find(r#""PolarisViewer",[],{"#) {
            let chunk = &slice[at..];
            let grab = |k: &str| {
                let pat = format!(r#""{k}":"#);
                let p = chunk.find(&pat)? + pat.len();
                let mut de = serde_json::Deserializer::from_str(&chunk[p..]).into_iter::<String>();
                de.next()?.ok()
            };
            if let Some(u) = grab("username").filter(|s| !s.is_empty()) {
                who = Some(format!("{u} {}", grab("profile_pic_url").unwrap_or_default()));
            }
        }
        if slice.contains("video_versions") && let Ok(doc) = serde_json::from_str::<Value>(slice) {
            walk_ig(&doc, &mut posts);
            if cur.is_none() { cur = find_ig_cursor(&doc); }
        }
    }
    (posts, cur, who)
}

// ---- X ----

fn walk_x(v: &Value, out: &mut Vec<Post>) {
    match v {
        Value::Object(m) => {
            if let Some(r) = v.pointer("/tweet_results/result") {
                if !m.contains_key("promotedMetadata") { out.extend(tweet(r, 0)); }
                return;
            }
            m.values().for_each(|x| walk_x(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| walk_x(x, out)),
        _ => {}
    }
}

/// A post's page: the posts it answers, itself and its replies, in order.
/// X sends them as plain data in a script since 2026-12-30, and as JSON inside strings before that.
pub fn thread(html: &str) -> Vec<Post> {
    let (mut posts, mut whole, mut rest) = (Vec::new(), Vec::<(String, Article)>::new(), html);
    for (at, key) in html.match_indices("\"threaded_conversation").chain(html.match_indices("\"tweet_result_by_rest_id")) {
        let Some((_, data)) = html[at + key.len()..].split_once("\":").filter(|(name, _)| name.len() < 40) else { continue };
        let Some(Ok(json)) = serde_json::Deserializer::from_str(data).into_iter::<Value>().next() else { continue };
        if key.starts_with("\"tw") { whole.extend(whole_article(&json)); } else { walk_x(&json, &mut posts); }
    }
    while let Some(start) = rest.find("\"{\\\"") {
        let text = &rest[start..];
        let mut esc = false;
        let Some(end) = text[1..].find(|c| { let done = c == '"' && !esc; esc = c == '\\' && !esc; done }) else { break };
        let lit = &text[..end + 2];
        rest = &text[end + 2..];
        if (lit.contains("threaded_conversation") || lit.contains("tweet_result_by_rest_id"))
            && let Ok(raw) = serde_json::from_str::<String>(&plain_escapes(lit))
            && let Ok(json) = serde_json::from_str::<Value>(&raw)
        {
            walk_x(&json, &mut posts);
            whole.extend(json.pointer("/data/tweet_result_by_rest_id").and_then(whole_article));
        }
    }
    for post in &mut posts {
        if let Some((_, best)) = whole.iter().filter(|(id, _)| *id == post.id).max_by_key(|(_, a)| a.text.len())
            && best.text.len() > post.article.as_ref().map_or(0, |a| a.text.len())
        {
            post.article = Some(best.clone());
        }
    }
    let mut seen = std::collections::HashSet::new();
    posts.retain(|p| seen.insert(p.id.clone()));
    posts
}

fn whole_article(alone: &Value) -> Option<(String, Article)> {
    let id = alone["rest_id"].as_str().or_else(|| alone.pointer("/result/rest_id").and_then(Value::as_str))?;
    Some((id.to_owned(), article(alone.get("result")?)?))
}

fn plain_escapes(lit: &str) -> String {
    let mut out = String::with_capacity(lit.len());
    let mut chars = lit.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\\' {
            match chars.next() { Some('x') => out.push_str("u00"), Some(n) => out.push(n), None => {} }
        }
    }
    out
}

fn picture(v: &Value, [url, w, h]: [&str; 3]) -> Option<Media> {
    let dim = |k| v.pointer(k).and_then(Value::as_f64);
    Some(Media {
        image: v.pointer(url)?.as_str().filter(|u| !u.is_empty())?.to_owned(),
        video: None,
        w: dim(w).unwrap_or(1200.0) as f32,
        h: dim(h).unwrap_or(628.0) as f32,
    })
}

fn card(v: &Value) -> (Option<Preview>, Option<Poll>) {
    let legacy = &v["legacy"];
    let values = legacy["binding_values"].as_array();
    let get = |k: &str| values?.iter().find(|b| b["key"] == k).map(|b| &b["value"]);
    let str_v = |k: &str| get(k).and_then(|v| v["string_value"].as_str());
    if legacy["name"].as_str().unwrap_or_default().starts_with("poll") {
        let choices: Vec<_> = (1..=4).map_while(|i| {
            let votes = str_v(&format!("choice{i}_count")).and_then(|n| n.parse().ok()).unwrap_or(0);
            Some((str_v(&format!("choice{i}_label"))?.to_owned(), votes))
        }).collect();
        let ends = str_v("end_datetime_utc").and_then(iso_time).unwrap_or(0);
        return (None, (!choices.is_empty()).then_some(Poll { choices, ends }));
    }
    if let Some(raw) = str_v("unified_card") && let Ok(c) = serde_json::from_str::<Value>(raw) {
        let parts = |k: &str| c[k].as_object().into_iter().flat_map(|m| m.values().cloned());
        let (Some(detail), Some(link)) = (
            parts("component_objects").find(|x| x["type"] == "details"),
            parts("destination_objects").find_map(|d| d.pointer("/data/url_data").cloned()),
        ) else { return (None, None) };
        let title = detail.pointer("/data/title/content").and_then(Value::as_str).unwrap_or_default()
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{200b}').to_owned();
        let image = parts("media_entities").find_map(|m| picture(&m, ["/media_url_https", "/original_info/width", "/original_info/height"]));
        return (Some(Preview { title, site: s(&link["vanity"]), url: s(&link["url"]), image }), None);
    }
    let Some(title) = str_v("title") else { return (None, None) };
    let image = ["summary_photo_image", "player_image", "thumbnail_image"]
        .iter().find_map(|k| picture(get(k)?, ["/image_value/url", "/image_value/width", "/image_value/height"]));
    (Some(Preview {
        title: title.to_owned(),
        site: str_v("vanity_url").or_else(|| str_v("domain")).unwrap_or_default().to_owned(),
        url: str_v("card_url").unwrap_or_default().to_owned(),
        image,
    }), None)
}

fn article(v: &Value) -> Option<Article> {
    let v = v.pointer("/article/article_results/result")?;
    let text = [&v["plain_text"], &v["preview_text"]].into_iter().find_map(Value::as_str).unwrap_or_default().trim().to_owned();
    let cover = v.pointer("/cover_media_results/result/media_info").and_then(|c| {
        picture(c, ["/original_img_url", "/original_img_width", "/original_img_height"])
            .map(|m| Media { image: format!("{}?name=medium", m.image), ..m })
    });
    Some(Article { title: s(&v["title"]), text, cover })
}

fn tweet(v: &Value, depth: u8) -> Option<Post> {
    let v = v.get("tweet").unwrap_or(v);
    let legacy = v.get("legacy")?;
    let field = |new: &str, old: &str| v.pointer(new).filter(|f| !f.is_null()).or_else(|| legacy.get(old)).unwrap_or(&Value::Null);
    let quoted_post = v.pointer("/quoted_tweet_results/result").or_else(|| v.pointer("/quoted_status_result/result")).map(|q| q.get("result").unwrap_or(q));
    let user = v.pointer("/core/user_results/result")?;
    let uf = |new: &str, old: &str| user.pointer(new).or_else(|| user.pointer(old)).map(s).unwrap_or_default();
    let (author, handle) = (uf("/core/name", "/legacy/name"), uf("/core/screen_name", "/legacy/screen_name"));
    let reposted = ["reposted_tweet_results", "retweeted_tweet_results"].iter()
        .find_map(|k| v.get(k)?.get("result")).map(|q| q.get("result").unwrap_or(q))
        .or_else(|| legacy.pointer("/retweeted_status_result/result"));
    if let Some(inner) = reposted {
        let mut post = tweet(inner, depth)?;
        post.reposted_by = Some(author);
        return Some(post);
    }
    let note = v.pointer("/note_tweet/note_tweet_results/result");
    let mut text = s(note.and_then(|n| n.get("text")).unwrap_or(field("/details/full_text", "full_text")));
    if note.is_none() && let Some(from) = v.pointer("/details/display_text_range/0").and_then(Value::as_u64) && text.starts_with('@') {
        text = text.chars().skip(from as usize).collect();
    }
    let note_urls = note.and_then(|n| n.pointer("/entity_set/urls")).and_then(Value::as_array);
    let urls = v.get("url_entities").or_else(|| legacy.pointer("/entities/urls")).and_then(Value::as_array);
    let (mut preview, poll) = v.get("card").map(card).unwrap_or_default();
    let mut links = Vec::new();
    for url in note_urls.into_iter().chain(urls).flatten() {
        let full = s(&url["expanded_url"]);
        let is_q = depth == 0 && quoted_post.is_some() && full.contains("/status/");
        if let Some(short) = url["url"].as_str() {
            text = text.replace(short, if is_q { "" } else { url["display_url"].as_str().unwrap_or_default() });
        }
        if let Some(pv) = &mut preview && url["url"] == pv.url.as_str() { pv.url.clone_from(&full); }
        if !full.is_empty() && !links.contains(&full) { links.push(full); }
    }
    let items = v.get("media_entities2").or_else(|| legacy.pointer("/extended_entities/media")).or_else(|| legacy.pointer("/entities/media")).and_then(Value::as_array);
    let mut media = Vec::new();
    for m in items.into_iter().flatten() {
        if let Some(short) = m["url"].as_str() { text = text.replace(short, ""); }
        media.push(Media {
            image: format!("{}?name=medium", s(&m["media_url_https"])),
            video: m.pointer("/video_info/variants").and_then(Value::as_array).and_then(|a| best_mp4(a)),
            w: m.pointer("/original_info/width").and_then(Value::as_f64).unwrap_or(16.0) as f32,
            h: m.pointer("/original_info/height").and_then(Value::as_f64).unwrap_or(9.0) as f32,
        });
    }
    let article = article(v);
    if article.is_some() && text.split_whitespace().count() == 1 { text.clear(); }
    if !media.is_empty() && let Some((rest, last)) = text.trim_end().rsplit_once(char::is_whitespace) && last.starts_with("https://t.co/") {
        text = rest.to_owned();
    }
    Some(Post {
        id: s(&v["rest_id"]), author, handle,
        avatar: uf("/avatar/image_url", "/legacy/profile_image_url_https").replace("_normal.", "_x96."),
        text: unescape(text.trim()),
        at: v.pointer("/details/created_at_ms").map_or_else(|| twitter_time(legacy["created_at"].as_str().unwrap_or_default()).unwrap_or(0), |ms| num(ms) as i64 / 1000),
        media,
        likes: num(field("/counts/favorite_count", "favorite_count")),
        replies: num(field("/counts/reply_count", "reply_count")),
        reposts: num(field("/counts/retweet_count", "retweet_count")) + num(field("/counts/quote_count", "quote_count")),
        views: num(&v["views"]["count"]),
        liked: *field("/perspective/favorited", "favorited") == true,
        reposted: *field("/perspective/retweeted", "retweeted") == true,
        following: user["relationship_perspectives"]["following"] == true || user["legacy"]["following"] == true,
        verified: user.pointer("/verification/is_blue_verified") == Some(&Value::Bool(true)) || user["is_blue_verified"] == true,
        reply_to: v.pointer("/reply_to_user_results/result/core/screen_name").or_else(|| legacy.get("in_reply_to_screen_name")).and_then(Value::as_str).map(str::to_owned),
        preview, poll, article, links,
        context: v.pointer("/birdwatch_pivot/note/summary/text").and_then(Value::as_str).map(|t| {
            unescape(t.split(' ').filter(|w| !w.trim().starts_with("https://t.co/")).collect::<Vec<_>>().join(" ").trim())
        }),
        quote: (depth == 0).then_some(quoted_post).flatten().and_then(|q| tweet(q, 1)).map(Box::new),
        ..Post::default()
    })
}

fn best_mp4(variants: &[Value]) -> Option<String> {
    variants.iter().filter(|v| v["content_type"] == "video/mp4").filter_map(|v| {
        let url = v["url"].as_str()?;
        let short = url.split('/').find_map(|p| { let (w, h) = p.split_once('x')?; Some(w.parse::<u64>().ok()?.min(h.parse().ok()?)) }).unwrap_or(0);
        (short <= 1080).then_some((num(&v["bitrate"]), url))
    }).max_by_key(|(b, _)| *b).map(|(_, u)| u.to_owned())
}

fn unescape(t: &str) -> String { t.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&") }

fn twitter_time(t: &str) -> Option<i64> {
    let mut p = t.split(' ').skip(1);
    let mon = "JanFebMarAprMayJunJulAugSepOctNovDec".find(p.next()?)? as i64 / 3 + 1;
    let day: i64 = p.next()?.parse().ok()?;
    let mut clk = p.next()?.split(':').map(|n| n.parse::<i64>().ok());
    let (h, m, sec) = (clk.next()??, clk.next()??, clk.next()??);
    Some(days(p.nth(1)?.parse().ok()?, mon, day) * 86_400 + h * 3600 + m * 60 + sec)
}

fn iso_time(t: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| t.get(r)?.parse::<i64>().ok();
    Some(days(n(0..4)?, n(5..7)?, n(8..10)?) * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?)
}

fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

// ---- Instagram ----

fn walk_ig(v: &Value, out: &mut Vec<Post>) {
    match v {
        Value::Object(m) => {
            if m.contains_key("code") && (m.get("image_versions2").is_some_and(Value::is_object) || m.get("carousel_media").is_some_and(Value::is_array)) && v.pointer("/user/username").is_some() {
                let is_ad = m.get("ad_id").is_some_and(|a| !a.is_null())
                    || m.contains_key("injected")
                    || m.get("is_paid_partnership") == Some(&Value::Bool(true))
                    || m.get("ad_action").is_some_and(|a| !a.is_null())
                    || m.get("product_type").and_then(Value::as_str) == Some("ad");
                if !is_ad { out.extend(reel(v)); }
                return;
            }
            m.values().for_each(|x| walk_ig(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| walk_ig(x, out)),
        _ => {}
    }
}

/// The post in Instagram's answer to `/api/v1/media/{pk}/info/`. It was asked for by name, so nothing is held back as an ad.
pub fn ig_one(v: &Value) -> Option<Post> { reel(v.pointer("/items/0")?) }

fn reel(v: &Value) -> Option<Post> {
    let media: Vec<Media> = match v["carousel_media"].as_array() {
        Some(slides) if !slides.is_empty() => slides.iter().filter_map(ig_media).collect(),
        _ => ig_media(v).into_iter().collect(),
    };
    if media.is_empty() { return None; }
    let user = &v["user"];
    let (handle, name) = (s(&user["username"]), s(&user["full_name"]));
    Some(Post {
        id: s(&v["code"]),
        author: if name.is_empty() { handle.clone() } else { name },
        handle, avatar: s(&user["profile_pic_url"]),
        text: v.pointer("/caption/text").map(s).unwrap_or_default().trim().to_owned(),
        at: num(&v["taken_at"]) as i64, media,
        likes: num(&v["like_count"]), replies: num(&v["comment_count"]),
        views: num(&v["play_count"]).max(num(&v["view_count"])),
        liked: v["has_liked"] == true, saved: v["has_viewer_saved"] == true,
        following: user["friendship_status"]["following"] == true,
        ..Post::default()
    })
}

fn ig_media(v: &Value) -> Option<Media> {
    let best = |list: &Value| {
        let all = list.as_array()?;
        let pick = all.iter().filter(|c| num(&c["width"]) <= 1080).max_by_key(|c| num(&c["width"])).or(all.first())?;
        Some((pick["url"].as_str()?.to_owned(), num(&pick["width"]), num(&pick["height"])))
    };
    let (image, iw, ih) = best(&v["image_versions2"]["candidates"])?;
    let dim = |k: &str, f: u64| match num(&v[k]) { 0 => f.max(1) as f32, n => n as f32 };
    Some(Media { image, video: best(&v["video_versions"]).map(|(u, ..)| u), w: dim("original_width", iw), h: dim("original_height", ih) })
}

/// Decodes an Instagram shortcode (`DgkNanCogjn`) into its numeric media pk (`4045417368516692199`).
/// A private account's codes are longer; only their first 11 letters are the pk.
pub fn ig_shortcode_to_pk(code: &str) -> Option<u128> {
    const ALPHA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut id = 0u128;
    for b in code.bytes().take(11) {
        let pos = ALPHA.iter().position(|&c| c == b)? as u128;
        id = id.checked_mul(64)?.checked_add(pos)?;
    }
    (id > 0).then_some(id)
}

/// Where the next page of comments or of replies to one starts.
pub fn ig_comments_next(v: &Value) -> Option<String> {
    let (more, at) = if v["child_comments"].is_array() { ("has_more_head_child_comments", "next_min_child_cursor") } else { ("has_more_headload_comments", "next_min_id") };
    (v[more] == true).then(|| s(&v[at])).filter(|c| !c.is_empty())
}

/// Parses Instagram `/api/v1/media/{pk}/comments/` and `child_comments/` JSON into [`Post`] entries.
pub fn ig_comments(v: &Value) -> Vec<Post> {
    let list = v["comments"].as_array().or_else(|| v["child_comments"].as_array());
    let mut out = Vec::new();
    for c in list.into_iter().flatten() {
        let id = c["pk"].as_str().map(str::to_owned).or_else(|| c["pk"].as_u64().map(|n| n.to_string())).unwrap_or_default();
        let user = &c["user"];
        let handle = s(&user["username"]);
        let name = s(&user["full_name"]);
        let text = s(&c["text"]).trim().to_owned();
        if id.is_empty() || handle.is_empty() || text.is_empty() { continue; }
        out.push(Post {
            id,
            author: if name.is_empty() { handle.clone() } else { name },
            handle,
            avatar: s(&user["profile_pic_url"]),
            text,
            at: num(&c["created_at"]) as i64,
            likes: num(&c["comment_like_count"]),
            replies: num(&c["child_comment_count"]),
            liked: c["has_liked_comment"] == true,
            verified: user["is_verified"] == true,
            ..Post::default()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_twitter_dates() {
        assert_eq!(twitter_time("Wed Oct 10 20:19:24 +0000 2018"), Some(1_539_202_764));
        assert_eq!(twitter_time("nonsense"), None);
    }

    #[test]
    fn picks_the_sharpest_video_that_fits() {
        let v = [
            json!({"content_type":"application/x-mpegURL","url":"a/pl/x.m3u8"}),
            json!({"content_type":"video/mp4","bitrate":950,"url":"https://v/vid/avc1/480x852/a.mp4"}),
            json!({"content_type":"video/mp4","bitrate":2176,"url":"https://v/vid/avc1/720x1280/b.mp4"}),
            json!({"content_type":"video/mp4","bitrate":25128,"url":"https://v/vid/avc1/2160x3840/c.mp4"}),
        ];
        assert_eq!(best_mp4(&v).unwrap(), "https://v/vid/avc1/720x1280/b.mp4");
    }

    #[test]
    fn parses_timelines_reels_threads_articles_and_cards() {
        let t = |id: &str| json!({"rest_id":id,"core":{"user_results":{"result":{"core":{"name":"Ann","screen_name":"ann"}}}},
            "legacy":{"full_text":"hi &amp; bye https://t.co/m","created_at":"Wed Oct 10 20:19:24 +0000 2018",
            "favorite_count":3,"extended_entities":{"media":[{"url":"https://t.co/m","media_url_https":"https://p/a.jpg","original_info":{"width":100,"height":200}}]}}});
        let feed = json!({"data":{"entries":[{"itemContent":{"tweet_results":{"result":t("1")}}},{"itemContent":{"promotedMetadata":{},"tweet_results":{"result":t("2")}}},{"itemContent":{"tweet_results":{"result":{"__typename":"T","tweet":t("3")}}}}]}});
        let posts = Source::X.parse(&feed);
        assert_eq!(posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["1", "3"]);
        assert_eq!((posts[0].text.as_str(), posts[0].media[0].h), ("hi & bye", 200.0));

        let np = |id: &str| json!({"rest_id":id,"core":{"user_results":{"result":{"core":{"name":"Ann","screen_name":"ann"}}}},"legacy":{"lang":"en"},
            "details":{"full_text":"see https://t.co/l https://t.co/m","created_at_ms":1_797_649_147_000_i64},
            "counts":{"favorite_count":148,"retweet_count":14,"quote_count":3,"reply_count":34},
            "perspective":{"favorited":true,"retweeted":false},
            "url_entities":[{"url":"https://t.co/l","display_url":"a.com","expanded_url":"https://a.com"}],
            "media_entities2":[{"url":"https://t.co/m","media_url_https":"https://p/a.jpg","original_info":{"width":1,"height":2},"video_info":{"variants":[{"content_type":"video/mp4","bitrate":9,"url":"https://v/a.mp4"}]}}]});
        let mut outer = np("1");
        outer["quoted_tweet_results"] = json!({"rest_id":"2","result":{"__typename":"X","result":np("2")}});
        let p = &Source::X.parse(&json!([{"tweet_results":{"result":outer}}]))[0];
        assert_eq!((p.text.as_str(), p.at, p.likes, p.reposts, p.liked, p.quote.as_ref().unwrap().id.as_str()), ("see a.com", 1_797_649_147, 148, 17, true, "2"));

        let ig = json!({"data":{"edges":[{"node":{"media":{"code":"abc","taken_at":5,"like_count":9,"user":{"username":"bob","full_name":"","profile_pic_url":"p"},"caption":{"text":"yo"},"image_versions2":{"candidates":[{"url":"i","width":640,"height":1136}]},"video_versions":[{"url":"v","width":720,"height":1280}]}}}]}});
        let rp = Source::Instagram.parse(&ig);
        assert_eq!((rp.len(), rp[0].author.as_str(), rp[0].media[0].video.as_deref()), (1, "bob", Some("v")));

        let user = r#"{"user_results":{"result":{"core":{"name":"A","screen_name":"a"},"verification":{"is_blue_verified":true}}}}"#;
        let conv = format!(r#"{{"data":{{"threaded_conversation_with_injections_v2":[{{"tweet_results":{{"result":{{"rest_id":"1","legacy":{{}},"core":{user},"details":{{"full_text":"a <b> \"c\""}},"birdwatch_pivot":{{"note":{{"summary":{{"text":"Not so. https://t.co/x"}}}}}},"article":{{"article_results":{{"result":{{"title":"T","preview_text":"short"}}}}}}}}}}}},{{"tweet_results":{{"result":{{"rest_id":"2","legacy":{{}},"core":{user},"details":{{"full_text":"r"}},"reply_to_user_results":{{"result":{{"core":{{"screen_name":"a"}}}}}}}}}}}}]}}}}"#);
        let full = r#"{"data":{"tweet_result_by_rest_id":{"rest_id":"1","result":{"__typename":"Tweet","article":{"article_results":{"result":{"title":"T","plain_text":"the whole long article body"}}}}}}}"#;
        let html = format!("<script>a({{value:{}}});b({{value:{}}})</script>", serde_json::to_string(&conv).unwrap().replace('<', "\\x3C"), serde_json::to_string(full).unwrap());
        let tp = thread(&html);
        assert_eq!((tp.len(), tp[0].text.as_str(), tp[0].context.as_deref(), tp[0].verified, tp[1].reply_to.as_deref()), (2, "a <b> \"c\"", Some("Not so."), true, Some("a")));
        assert_eq!(tp[0].article.as_ref().unwrap().text, "the whole long article body");
        let plain = thread(&format!("<script>x.push([\"q:\\\"threaded_conversation\\\":\",{{\"kind\":0,\"value\":{conv}}},{{\"kind\":0,\"value\":{full}}}])</script>"));
        assert_eq!(serde_json::to_value(&plain).unwrap(), serde_json::to_value(&tp).unwrap());

        let val = |k: &str, t: &str| json!({"key": k, "value": {"string_value": t}});
        let (_, poll) = card(&json!({"legacy":{"name":"poll2choice_text_only","binding_values":[val("choice1_label","Yes"),val("choice1_count","3"),val("choice2_label","No"),val("choice2_count","1"),val("end_datetime_utc","1970-01-02T00:00:01Z")]}}));
        assert_eq!((poll.as_ref().unwrap().choices[0].1, poll.unwrap().ends), (3, 86_401));
        let (pv, _) = card(&json!({"legacy":{"name":"summary","binding_values":[val("title","News"),val("vanity_url","example.com"),val("card_url","https://t.co/a")]}}));
        assert_eq!(pv.unwrap().site, "example.com");

        assert_eq!(ig_shortcode_to_pk("DgkNanCogjn"), Some(4_045_417_368_516_692_199));
        assert_eq!(ig_shortcode_to_pk("DgkNanCogjnAAAAAAAAAAAAAAAAAAAAAAAAAAAA"), Some(4_045_417_368_516_692_199));
        let one = json!({"items":[{"code":"abc","is_paid_partnership":true,"user":{"username":"bob"},"image_versions2":{"candidates":[{"url":"i","width":9,"height":16}]}}]});
        assert_eq!((ig_one(&one).unwrap().id.as_str(), Source::Instagram.parse(&one).len()), ("abc", 0));
        assert!(ig_one(&json!({"items":[],"status":"ok"})).is_none());
        assert_eq!(ig_comments_next(&json!({"comments":[],"has_more_headload_comments":true,"next_min_id":"N"})).as_deref(), Some("N"));
        assert_eq!(ig_comments_next(&json!({"child_comments":[],"has_more_head_child_comments":false,"next_min_child_cursor":"N"})), None);
        let cs = ig_comments(&json!({"comments":[{"pk":"184","text":"great reel","created_at":100,"comment_like_count":42,"child_comment_count":7,"has_liked_comment":true,"user":{"username":"u1","full_name":"User One","profile_pic_url":"p","is_verified":true}}]}));
        assert_eq!((cs.len(), cs[0].id.as_str(), cs[0].handle.as_str(), cs[0].likes, cs[0].replies, cs[0].liked, cs[0].verified), (1, "184", "u1", 42, 7, true, true));
    }

    #[test]
    #[ignore = "needs saved pages"]
    fn real_pages() {
        for f in std::fs::read_dir(std::env::var("PROBE").unwrap()).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap();
            let posts = serde_json::from_str(&text).map_or_else(|_| thread(&text), |j| Source::X.parse(&j));
            println!("{:?}: {} posts", f.file_name(), posts.len());
        }
    }
}
