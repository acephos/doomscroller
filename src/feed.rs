//! Turns the JSON that x.com and instagram.com send their own pages into plain posts.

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
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        match self {
            Source::X => "X",
            Source::Instagram => "Instagram",
        }
    }
    pub fn slug(self) -> &'static str {
        match self {
            Source::X => "x",
            Source::Instagram => "ig",
        }
    }
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.slug() == slug)
    }
    pub fn login(self) -> &'static str {
        match self {
            Source::X => "https://x.com/i/flow/login",
            Source::Instagram => "https://www.instagram.com/accounts/login/",
        }
    }
    pub fn logout(self) -> &'static str {
        match self {
            Source::X => "https://x.com/logout",
            Source::Instagram => "https://www.instagram.com/accounts/logout/",
        }
    }
    /// Finds the name of the account that is signed in, on any page of the site.
    pub fn whoami(self) -> &'static str {
        match self {
            // Photos are blocked, but the menu still names the picture. Older pages, and those of a
            // suspended account, say whose they are in their data instead.
            Source::X => {
                "(s => { const me = s?.entities?.users?.entities?.[s?.session?.user_id];
                    const name = document.querySelector('nav a[aria-label=Profile]')?.getAttribute('href')?.slice(1) || me?.screen_name;
                    const face = document.querySelector(`img[alt='@${name}']`)?.src
                        || document.querySelector('[data-testid=SideNav_AccountSwitcher_Button] img')?.src || me?.profile_image_url_https;
                    return name ? name + ' ' + (face || '').replace('_normal.', '_bigger.') : ''; })(window.__INITIAL_STATE__)"
            }
            // The page's data names its owner. The menu does too, but not in every layout.
            Source::Instagram => {
                "(() => {
                    for (const { textContent: t } of document.scripts) {
                        const me = t.slice(t.indexOf('\"PolarisViewer\",[],{'));
                        const of = key => JSON.parse(me.match(new RegExp(`\"${key}\":(\"[^\"]*\")`))?.[1] || '\"\"');
                        if (me.length > 1 && of('username')) return of('username') + ' ' + of('profile_pic_url');
                    }
                    const me = [...document.querySelectorAll('a[href]')].map(a => [a.getAttribute('href').replaceAll('/', ''), a])
                        .find(([name, a]) => a.getAttribute('href') === `/${name}/`
                            && a.querySelector('img')?.alt === `${name}'s profile picture`);
                    return me ? me[0] + ' ' + me[1].querySelector('img').src : '';
                })()"
            }
        }
    }
    pub fn home(self) -> &'static str {
        match self {
            Source::X => "https://x.com/home",
            Source::Instagram => "https://www.instagram.com/reels/",
        }
    }
    /// The cookie that only exists while signed in.
    pub fn session_cookie(self) -> (&'static str, &'static str) {
        match self {
            Source::X => ("x.com", "auth_token"),
            Source::Instagram => ("instagram.com", "sessionid"),
        }
    }
    pub fn wants(self, url: &str) -> bool {
        match self {
            Source::X => url.contains("/HomeTimeline") || url.contains("/HomeLatestTimeline"),
            Source::Instagram => {
                url.contains("instagram.com/graphql/query")
                    || url.contains("instagram.com/api/graphql")
                    || url.contains("/api/v1/clips/")
                    || url.contains("/api/v1/feed/")
            }
        }
    }
    pub fn parse(self, json: &Value) -> Vec<Post> {
        let mut posts = Vec::new();
        match self {
            Source::X => walk_x(json, &mut posts),
            Source::Instagram => walk_ig(json, &mut posts),
        }
        posts
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Media {
    /// The photo, or the video's poster.
    pub image: String,
    pub video: Option<String>,
    pub w: f32,
    pub h: f32,
}

/// The card under a post that has a link.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preview {
    pub title: String,
    pub site: String,
    pub url: String,
    pub image: Option<Media>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Poll {
    pub choices: Vec<(String, u64)>,
    /// Unix seconds.
    pub ends: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Article {
    pub title: String,
    /// All of it on the article's own page, the start of it elsewhere.
    pub text: String,
    pub cover: Option<Media>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Post {
    pub id: String,
    pub author: String,
    pub handle: String,
    pub avatar: String,
    pub text: String,
    /// Unix seconds.
    pub at: i64,
    pub media: Vec<Media>,
    pub likes: u64,
    pub replies: u64,
    pub reposts: u64,
    pub views: u64,
    pub reposted_by: Option<String>,
    pub quote: Option<Box<Post>>,
    #[serde(default)]
    pub liked: bool,
    #[serde(default)]
    pub reposted: bool,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub following: bool,
    /// The owner marked it Not interested here.
    #[serde(default)]
    pub disliked: bool,
    /// The owner sent it to T3 Code.
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub verified: bool,
    /// The handle this answers.
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub preview: Option<Preview>,
    #[serde(default)]
    pub poll: Option<Poll>,
    #[serde(default)]
    pub article: Option<Article>,
    /// The Community Note that readers added.
    #[serde(default)]
    pub context: Option<String>,
    /// Every link in the text, in full.
    #[serde(default)]
    pub links: Vec<String>,
}

/// Something the owner does to a post from the remote. Each one is a toggle.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Like,
    /// Public: the owner's followers see it.
    Repost,
    Follow,
    /// Instagram only. Saves the post: the website has no "Interested" button, and a save is the
    /// nearest signal it offers.
    Interested,
    /// Instagram only. Hides the author here, and tells the website where it offers that.
    NotInterested,
    /// Goes to T3 Code, never to the site, so [`Act::parse`] doesn't know it.
    Share,
}

impl Act {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "like" => Act::Like,
            "repost" => Act::Repost,
            "follow" => Act::Follow,
            "interested" => Act::Interested,
            "notinterested" => Act::NotInterested,
            _ => return None,
        })
    }

    pub fn flag(self, post: &mut Post) -> &mut bool {
        match self {
            Act::Like => &mut post.liked,
            Act::Repost => &mut post.reposted,
            Act::Follow => &mut post.following,
            Act::Interested => &mut post.saved,
            Act::NotInterested => &mut post.disliked,
            Act::Share => &mut post.shared,
        }
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

/// Counts arrive as numbers in some responses and strings in others.
fn num(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0)
}

// ---- X ----

fn walk_x(v: &Value, out: &mut Vec<Post>) {
    match v {
        Value::Object(map) => {
            if let Some(result) = v.pointer("/tweet_results/result") {
                if map.contains_key("promotedMetadata") {
                    return;
                }
                out.extend(tweet(result, 0));
                return;
            }
            map.values().for_each(|v| walk_x(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| walk_x(v, out)),
        _ => {}
    }
}

/// The posts on a thread's own page, from its HTML: what the post answers, the post, its replies.
/// X packs its data into the page as JSON inside JavaScript strings.
pub fn thread(html: &str) -> Vec<Post> {
    let mut posts = Vec::new();
    let mut whole: Vec<(String, Article)> = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("\"{\\\"") {
        let text = &rest[start..];
        let mut escaped = false;
        let end = text[1..].find(|c| {
            let ends = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            ends
        });
        let Some(end) = end else { break };
        let literal = &text[..end + 2];
        rest = &text[end + 2..];
        let wanted = ["threaded_conversation", "tweet_result_by_rest_id"];
        if wanted.iter().any(|w| literal.contains(w))
            && let Ok(json) = serde_json::from_str::<String>(&plain_escapes(literal))
            && let Ok(json) = serde_json::from_str::<Value>(&json)
        {
            walk_x(&json, &mut posts);
            // X puts an article's full plain_text in its own ArticleByTweetId payload (without legacy/core).
            if let Some(alone) = json.pointer("/data/tweet_result_by_rest_id")
                && let Some(id) = alone["rest_id"]
                    .as_str()
                    .or_else(|| alone.pointer("/result/rest_id").and_then(Value::as_str))
                && let Some(art) = alone.get("result").and_then(article)
            {
                whole.push((id.to_owned(), art));
            }
        }
    }
    // Only the post's own ArticleByTweetId payload has the whole article; keep the longest version.
    for post in &mut posts {
        if let Some((_, best)) = whole
            .iter()
            .filter(|(id, _)| *id == post.id)
            .max_by_key(|(_, a)| a.text.len())
            && best.text.len() > post.article.as_ref().map_or(0, |a| a.text.len())
        {
            post.article = Some(best.clone());
        }
    }
    let mut seen = std::collections::HashSet::new();
    posts.retain(|p| seen.insert(p.id.clone()));
    posts
}

/// JavaScript's `\x3C` as JSON's `\u003C`.
fn plain_escapes(literal: &str) -> String {
    let mut out = String::with_capacity(literal.len());
    let mut chars = literal.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\\' {
            match chars.next() {
                Some('x') => out.push_str("u00"),
                Some(next) => out.push(next),
                None => {}
            }
        }
    }
    out
}

/// A picture with its size, under the names of one of X's several formats.
fn picture(v: &Value, [url, w, h]: [&str; 3]) -> Option<Media> {
    let size = |k| v.pointer(k).and_then(Value::as_f64);
    Some(Media {
        image: v.pointer(url)?.as_str().filter(|u| !u.is_empty())?.to_owned(),
        video: None,
        w: size(w).unwrap_or(1200.0) as f32,
        h: size(h).unwrap_or(628.0) as f32,
    })
}

/// What a card holds: a link's preview or a poll.
fn card(v: &Value) -> (Option<Preview>, Option<Poll>) {
    let legacy = &v["legacy"];
    let values = legacy["binding_values"].as_array();
    let get = |key: &str| {
        values?.iter().find(|b| b["key"] == key).map(|b| &b["value"])
    };
    let string = |key: &str| get(key).and_then(|v| v["string_value"].as_str());
    let name = legacy["name"].as_str().unwrap_or_default();

    if name.starts_with("poll") {
        let choices = (1..=4).map_while(|i| {
            let votes = string(&format!("choice{i}_count")).and_then(|n| n.parse().ok());
            Some((string(&format!("choice{i}_label"))?.to_owned(), votes.unwrap_or(0)))
        });
        let choices: Vec<_> = choices.collect();
        let ends = string("end_datetime_utc").and_then(iso_time).unwrap_or(0);
        return (None, (!choices.is_empty()).then_some(Poll { choices, ends }));
    }
    if let Some(json) = string("unified_card")
        && let Ok(card) = serde_json::from_str::<Value>(json)
    {
        let parts = |key: &str| card[key].as_object().into_iter().flat_map(|m| m.values().cloned());
        let detail = parts("component_objects").find(|c| c["type"] == "details");
        let link = parts("destination_objects").find_map(|d| Some(d.pointer("/data/url_data")?.clone()));
        let (Some(detail), Some(link)) = (detail, link) else { return (None, None) };
        let words = |key: &str| {
            let found = detail.pointer(key).and_then(Value::as_str).unwrap_or_default();
            found.trim_matches(|c: char| c.is_whitespace() || c == '\u{200b}').to_owned()
        };
        let preview = Preview {
            title: words("/data/title/content"),
            site: s(&link["vanity"]),
            url: s(&link["url"]),
            image: parts("media_entities")
                .find_map(|m| picture(&m, ["/media_url_https", "/original_info/width", "/original_info/height"])),
        };
        return (Some(preview), None);
    }
    let Some(title) = string("title") else { return (None, None) };
    let image = ["summary_photo_image", "player_image", "thumbnail_image"]
        .iter()
        .find_map(|key| picture(get(key)?, ["/image_value/url", "/image_value/width", "/image_value/height"]));
    let preview = Preview {
        title: title.to_owned(),
        site: string("vanity_url").or_else(|| string("domain")).unwrap_or_default().to_owned(),
        url: string("card_url").unwrap_or_default().to_owned(),
        image,
    };
    (Some(preview), None)
}

fn article(v: &Value) -> Option<Article> {
    let v = v.pointer("/article/article_results/result")?;
    let text = [&v["plain_text"], &v["preview_text"]].into_iter().find_map(Value::as_str);
    let cover = v.pointer("/cover_media_results/result/media_info");
    Some(Article {
        title: s(&v["title"]),
        text: text.unwrap_or_default().trim().to_owned(),
        cover: cover.and_then(|c| {
            picture(c, ["/original_img_url", "/original_img_width", "/original_img_height"])
                .map(|c| Media { image: format!("{}?name=medium", c.image), ..c })
        }),
    })
}

fn tweet(v: &Value, depth: u8) -> Option<Post> {
    // Tweets with limited replies arrive wrapped one level deeper.
    let v = v.get("tweet").unwrap_or(v);
    let legacy = v.get("legacy")?;
    // X is moving fields out of "legacy", so each is looked up in its new place, then its old one.
    let field = |new: &str, old: &str| {
        let found = v.pointer(new).filter(|f| !f.is_null());
        found.or_else(|| legacy.get(old)).unwrap_or(&Value::Null)
    };
    let quoted_post = v
        .pointer("/quoted_tweet_results/result")
        .or_else(|| v.pointer("/quoted_status_result/result"))
        // The new one has a second wrapper.
        .map(|q| q.get("result").unwrap_or(q));
    let user = v.pointer("/core/user_results/result")?;
    let user_field = |new: &str, old: &str| {
        let found = user.pointer(new).or_else(|| user.pointer(old));
        found.map(s).unwrap_or_default()
    };
    let author = user_field("/core/name", "/legacy/name");
    let handle = user_field("/core/screen_name", "/legacy/screen_name");

    let reposted_post = ["reposted_tweet_results", "retweeted_tweet_results"]
        .iter()
        .find_map(|k| v.get(k)?.get("result"))
        .map(|q| q.get("result").unwrap_or(q))
        .or_else(|| legacy.pointer("/retweeted_status_result/result"));
    if let Some(inner) = reposted_post {
        let mut post = tweet(inner, depth)?;
        post.reposted_by = Some(author);
        return Some(post);
    }

    let note = v.pointer("/note_tweet/note_tweet_results/result");
    let mut text = s(note
        .and_then(|n| n.get("text"))
        .unwrap_or(field("/details/full_text", "full_text")));
    // An answer starts with the names it goes to, which X leaves out.
    if note.is_none()
        && let Some(from) = v.pointer("/details/display_text_range/0").and_then(Value::as_u64)
        && text.starts_with('@')
    {
        text = text.chars().skip(from as usize).collect();
    }
    let note_urls = note
        .and_then(|n| n.pointer("/entity_set/urls"))
        .and_then(Value::as_array);
    let urls = v
        .get("url_entities")
        .or_else(|| legacy.pointer("/entities/urls"))
        .and_then(Value::as_array);
    for url in note_urls.into_iter().chain(urls).flatten() {
        // A quoted post is drawn as a card, so its link is noise.
        let quoted = depth == 0
            && quoted_post.is_some()
            && url["expanded_url"]
                .as_str()
                .is_some_and(|u| u.contains("/status/"));
        let shown = if quoted {
            ""
        } else {
            url["display_url"].as_str().unwrap_or_default()
        };
        if let Some(short) = url["url"].as_str() {
            text = text.replace(short, shown);
        }
    }

    let (mut preview, poll) = v.get("card").map(card).unwrap_or_default();
    let mut links = Vec::new();
    for url in note_urls.into_iter().chain(urls).flatten() {
        let full = s(&url["expanded_url"]);
        if let Some(preview) = &mut preview
            && url["url"] == preview.url.as_str()
        {
            preview.url.clone_from(&full);
        }
        if !full.is_empty() && !links.contains(&full) {
            links.push(full);
        }
    }

    let items = v
        .get("media_entities2")
        .or_else(|| legacy.pointer("/extended_entities/media"))
        .or_else(|| legacy.pointer("/entities/media"))
        .and_then(Value::as_array);
    let mut media = Vec::new();
    for m in items.into_iter().flatten() {
        if let Some(short) = m["url"].as_str() {
            text = text.replace(short, "");
        }
        let video = m
            .pointer("/video_info/variants")
            .and_then(Value::as_array)
            .and_then(|all| best_mp4(all));
        media.push(Media {
            image: format!("{}?name=medium", s(&m["media_url_https"])),
            video,
            w: m.pointer("/original_info/width")
                .and_then(Value::as_f64)
                .unwrap_or(16.0) as f32,
            h: m.pointer("/original_info/height")
                .and_then(Value::as_f64)
                .unwrap_or(9.0) as f32,
        });
    }

    let article = article(v);
    // The link to a post's own photos or article no longer says that is what it is.
    if article.is_some() && text.split_whitespace().count() == 1 {
        text.clear();
    }
    if !media.is_empty()
        && let Some((rest, last)) = text.trim_end().rsplit_once(char::is_whitespace)
        && last.starts_with("https://t.co/")
    {
        text = rest.to_owned();
    }

    Some(Post {
        id: s(&v["rest_id"]),
        author,
        handle,
        avatar: user_field("/avatar/image_url", "/legacy/profile_image_url_https")
            .replace("_normal.", "_x96."),
        text: unescape(text.trim()),
        at: match v.pointer("/details/created_at_ms") {
            Some(ms) => num(ms) as i64 / 1000,
            None => twitter_time(legacy["created_at"].as_str().unwrap_or_default()).unwrap_or(0),
        },
        media,
        likes: num(field("/counts/favorite_count", "favorite_count")),
        replies: num(field("/counts/reply_count", "reply_count")),
        reposts: num(field("/counts/retweet_count", "retweet_count")) + num(field("/counts/quote_count", "quote_count")),
        views: num(&v["views"]["count"]),
        liked: *field("/perspective/favorited", "favorited") == true,
        reposted: *field("/perspective/retweeted", "retweeted") == true,
        saved: false,
        following: user["relationship_perspectives"]["following"] == true
            || user["legacy"]["following"] == true,
        disliked: false,
        shared: false,
        reposted_by: None,
        verified: user.pointer("/verification/is_blue_verified") == Some(&Value::Bool(true))
            || user["is_blue_verified"] == true,
        reply_to: v
            .pointer("/reply_to_user_results/result/core/screen_name")
            .or_else(|| legacy.get("in_reply_to_screen_name"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        preview,
        poll,
        article,
        context: v.pointer("/birdwatch_pivot/note/summary/text").and_then(Value::as_str).map(|t| {
            // Its sources are bare short links, which say nothing.
            let words = t.split(' ').filter(|w| !w.trim().starts_with("https://t.co/"));
            unescape(words.collect::<Vec<_>>().join(" ").trim())
        }),
        links,
        quote: (depth == 0)
            .then_some(quoted_post)
            .flatten()
            .and_then(|q| tweet(q, 1))
            .map(Box::new),
    })
}

/// The sharpest H.264 file whose short side fits this 1080-wide screen.
fn best_mp4(variants: &[Value]) -> Option<String> {
    variants
        .iter()
        .filter(|v| v["content_type"] == "video/mp4")
        .filter_map(|v| {
            let url = v["url"].as_str()?;
            // .../vid/avc1/720x1280/name.mp4; GIFs have no size in the path.
            let short = url
                .split('/')
                .find_map(|part| {
                    let (w, h) = part.split_once('x')?;
                    Some(w.parse::<u64>().ok()?.min(h.parse().ok()?))
                })
                .unwrap_or(0);
            (short <= 1080).then_some((num(&v["bitrate"]), url))
        })
        .max_by_key(|(bitrate, _)| *bitrate)
        .map(|(_, url)| url.to_owned())
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// `Wed Oct 10 20:19:24 +0000 2018` to Unix seconds.
fn twitter_time(text: &str) -> Option<i64> {
    let mut parts = text.split(' ').skip(1);
    let month = "JanFebMarAprMayJunJulAugSepOctNovDec".find(parts.next()?)? as i64 / 3 + 1;
    let day: i64 = parts.next()?.parse().ok()?;
    let mut clock = parts.next()?.split(':').map(|n| n.parse::<i64>().ok());
    let (h, m, sec) = (clock.next()??, clock.next()??, clock.next()??);
    let year: i64 = parts.nth(1)?.parse().ok()?;
    Some(days(year, month, day) * 86_400 + h * 3600 + m * 60 + sec)
}

/// `2026-12-20T10:00:00Z` to Unix seconds.
fn iso_time(text: &str) -> Option<i64> {
    let n = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let clock = n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?;
    Some(days(n(0..4)?, n(5..7)?, n(8..10)?) * 86_400 + clock)
}

fn days(year: i64, month: i64, day: i64) -> i64 {
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

// ---- Instagram ----

fn walk_ig(v: &Value, out: &mut Vec<Post>) {
    match v {
        Value::Object(map) => {
            let is_media = map.contains_key("code")
                && (map.get("image_versions2").is_some_and(Value::is_object)
                    || map.get("carousel_media").is_some_and(Value::is_array));
            if is_media && v.pointer("/user/username").is_some() {
                let ad =
                    map.get("ad_id").is_some_and(|a| !a.is_null()) || map.contains_key("injected");
                if !ad {
                    out.extend(reel(v));
                }
                return;
            }
            map.values().for_each(|v| walk_ig(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| walk_ig(v, out)),
        _ => {}
    }
}

fn reel(v: &Value) -> Option<Post> {
    let media: Vec<Media> = match v["carousel_media"].as_array() {
        Some(slides) if !slides.is_empty() => slides.iter().filter_map(ig_media).collect(),
        _ => ig_media(v).into_iter().collect(),
    };
    if media.is_empty() {
        return None;
    }
    let user = &v["user"];
    let handle = s(&user["username"]);
    let name = s(&user["full_name"]);
    Some(Post {
        id: s(&v["code"]),
        author: if name.is_empty() {
            handle.clone()
        } else {
            name
        },
        handle,
        avatar: s(&user["profile_pic_url"]),
        text: v
            .pointer("/caption/text")
            .map(s)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        at: num(&v["taken_at"]) as i64,
        media,
        likes: num(&v["like_count"]),
        replies: num(&v["comment_count"]),
        views: num(&v["play_count"]).max(num(&v["view_count"])),
        liked: v["has_liked"] == true,
        saved: v["has_viewer_saved"] == true,
        following: user["friendship_status"]["following"] == true,
        ..Post::default()
    })
}

fn ig_media(v: &Value) -> Option<Media> {
    // Candidates come in many sizes and crops: take the largest that isn't wider than the screen.
    let best = |list: &Value| {
        let all = list.as_array()?;
        let fits = all
            .iter()
            .filter(|c| num(&c["width"]) <= 1080)
            .max_by_key(|c| num(&c["width"]));
        let pick = fits.or(all.first())?;
        Some((
            pick["url"].as_str()?.to_owned(),
            num(&pick["width"]),
            num(&pick["height"]),
        ))
    };
    let (image, iw, ih) = best(&v["image_versions2"]["candidates"])?;
    let video = best(&v["video_versions"]).map(|(url, ..)| url);
    let dim = |key: &str, other: u64| match num(&v[key]) {
        0 => other.max(1) as f32,
        n => n as f32,
    };
    Some(Media {
        image,
        video,
        w: dim("original_width", iw),
        h: dim("original_height", ih),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_twitter_dates() {
        assert_eq!(
            twitter_time("Wed Oct 10 20:19:24 +0000 2018"),
            Some(1_539_202_764)
        );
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
    fn parses_a_timeline_and_skips_ads() {
        let t = |id: &str| {
            json!({"rest_id":id,"core":{"user_results":{"result":{"core":{"name":"Ann","screen_name":"ann"}}}},
                "legacy":{"full_text":"hi &amp; bye https://t.co/m","created_at":"Wed Oct 10 20:19:24 +0000 2018",
                "favorite_count":3,"extended_entities":{"media":[{"url":"https://t.co/m","media_url_https":"https://p/a.jpg",
                "original_info":{"width":100,"height":200}}]}}})
        };
        let feed = json!({"data":{"entries":[
            {"itemContent":{"tweet_results":{"result":t("1")}}},
            {"itemContent":{"promotedMetadata":{},"tweet_results":{"result":t("2")}}},
            {"itemContent":{"tweet_results":{"result":{"__typename":"TweetWithVisibilityResults","tweet":t("3")}}}}]}});
        let posts = Source::X.parse(&feed);
        assert_eq!(
            posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["1", "3"]
        );
        assert_eq!(posts[0].text, "hi & bye");
        assert_eq!(posts[0].media[0].h, 200.0);
    }

    #[test]
    fn parses_the_newer_timeline() {
        let post = |id: &str| {
            json!({"rest_id":id,"core":{"user_results":{"result":{"core":{"name":"Ann","screen_name":"ann"}}}},"legacy":{"lang":"en"},
                "details":{"full_text":"see https://t.co/l https://t.co/m","created_at_ms":1_797_649_147_000_i64},
                "counts":{"favorite_count":148,"retweet_count":14,"quote_count":3,"reply_count":34},
                "perspective":{"favorited":true,"retweeted":false},
                "url_entities":[{"url":"https://t.co/l","display_url":"a.com","expanded_url":"https://a.com"}],
                "media_entities2":[{"url":"https://t.co/m","media_url_https":"https://p/a.jpg","original_info":{"width":1,"height":2},
                    "video_info":{"variants":[{"content_type":"video/mp4","bitrate":9,"url":"https://v/a.mp4"}]}}]})
        };
        let mut outer = post("1");
        outer["quoted_tweet_results"] = json!({"rest_id":"2","result":{"__typename":"X","result":post("2")}});
        let posts = Source::X.parse(&json!([{"tweet_results":{"result":outer}}]));
        let p = &posts[0];
        assert_eq!((p.text.as_str(), p.at), ("see a.com", 1_797_649_147));
        assert_eq!((p.likes, p.replies, p.reposts, p.liked), (148, 34, 17, true));
        assert_eq!(p.media[0].video.as_deref(), Some("https://v/a.mp4"));
        assert_eq!(p.media[0].image, "https://p/a.jpg?name=medium");
        assert_eq!(p.quote.as_ref().unwrap().id, "2");
    }

    #[test]
    fn parses_reels() {
        let feed = json!({"data":{"edges":[{"node":{"media":{"code":"abc","taken_at":5,"like_count":9,
            "user":{"username":"bob","full_name":"","profile_pic_url":"p"},"caption":{"text":"yo"},
            "image_versions2":{"candidates":[{"url":"i","width":640,"height":1136}]},
            "video_versions":[{"url":"v","width":720,"height":1280}]}}}]}});
        let posts = Source::Instagram.parse(&feed);
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].media[0].video.as_deref(), Some("v"));
        assert_eq!(posts[0].author, "bob");
    }

    #[test]
    fn reads_a_thread_out_of_its_page() {
        let user = r#"{"user_results":{"result":{"core":{"name":"A","screen_name":"a"},"verification":{"is_blue_verified":true}}}}"#;
        let post = |id: &str, more: &str| {
            format!(r#"{{"tweet_results":{{"result":{{"rest_id":"{id}","legacy":{{}},"core":{user},"details":{{"full_text":"a <b> \"c\""}}{more}}}}}}}"#)
        };
        let note = r#","birdwatch_pivot":{"note":{"summary":{"text":"Not so. https://t.co/x"}}}"#;
        let json = format!(
            r#"{{"data":{{"threaded_conversation_with_injections_v2":[{},{},{{"promotedMetadata":{{}},"tweet_results":{{"result":{{}}}}}}]}}}}"#,
            post("1", note),
            post("2", r#","reply_to_user_results":{"result":{"core":{"screen_name":"a"}}}"#),
        );
        let packed = serde_json::to_string(&json).unwrap().replace('<', "\\x3C");
        let posts = thread(&format!("<script>x({{value:{packed}}})</script>"));
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].text, "a <b> \"c\"");
        assert_eq!(posts[0].context.as_deref(), Some("Not so."));
        assert!(posts[0].verified);
        assert_eq!(posts[1].reply_to.as_deref(), Some("a"));
    }

    #[test]
    fn merges_full_article_text_from_article_by_tweet_id() {
        let user = r#"{"user_results":{"result":{"core":{"name":"A","screen_name":"a"}}}}"#;
        let conv = format!(
            r#"{{"data":{{"threaded_conversation_with_injections_v2":[{{"tweet_results":{{"result":{{"rest_id":"1","legacy":{{}},"core":{user},"details":{{"full_text":""}},"article":{{"article_results":{{"result":{{"title":"T","preview_text":"short"}}}}}}}}}}}}]}}}}"#
        );
        let full = r#"{"data":{"tweet_result_by_rest_id":{"rest_id":"1","result":{"__typename":"Tweet","article":{"article_results":{"result":{"title":"T","plain_text":"the whole long article body"}}}}}}}"#;
        let html = format!(
            "<script>a({{value:{}}});b({{value:{}}})</script>",
            serde_json::to_string(&conv).unwrap(),
            serde_json::to_string(full).unwrap(),
        );
        let posts = thread(&html);
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].article.as_ref().unwrap().text, "the whole long article body");
    }

    #[test]
    fn reads_polls_and_link_previews() {
        let value = |key: &str, text: &str| json!({"key": key, "value": {"string_value": text}});
        let (_, poll) = card(&json!({"legacy": {"name": "poll2choice_text_only", "binding_values": [
            value("choice1_label", "Yes"), value("choice1_count", "3"),
            value("choice2_label", "No"), value("choice2_count", "1"),
            value("end_datetime_utc", "1970-01-02T00:00:01Z"),
        ]}}));
        let poll = poll.unwrap();
        assert_eq!(poll.choices, [("Yes".to_owned(), 3), ("No".to_owned(), 1)]);
        assert_eq!(poll.ends, 86_401);
        let (preview, _) = card(&json!({"legacy": {"name": "summary", "binding_values": [
            value("title", "News"), value("vanity_url", "example.com"), value("card_url", "https://t.co/a"),
        ]}}));
        assert_eq!(preview.unwrap().site, "example.com");
    }

    /// Run by hand on saved pages: `PROBE=DIR cargo test real_pages -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs saved pages"]
    fn real_pages() {
        for file in std::fs::read_dir(std::env::var("PROBE").unwrap()).unwrap().flatten() {
            let text = std::fs::read_to_string(file.path()).unwrap();
            let posts = match serde_json::from_str(&text) {
                Ok(json) => Source::X.parse(&json),
                Err(_) => thread(&text),
            };
            println!("{:?}: {} posts", file.file_name(), posts.len());
            for p in posts {
                let q = p.quote.as_deref();
                println!("  @{} {:?} re {:?} media {} quote {} | {:?} | poll {:?} | article {:?} | note {:?}",
                    p.handle, p.text.chars().take(50).collect::<String>(), p.reply_to, p.media.len(), q.is_some(),
                    p.preview.map(|c| (c.title, c.site, c.url, c.image.is_some())), p.poll,
                    p.article.map(|a| (a.title, a.text.len(), a.cover.is_some())), p.context);
            }
        }
    }
}
