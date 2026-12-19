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
            Source::X => {
                "document.querySelector('nav a[aria-label=Profile]')?.getAttribute('href')?.slice(1) || ''"
            }
            // The menu shows the owner's picture, linked to their page. Authors' link to their reels.
            Source::Instagram => {
                "[...document.querySelectorAll('a[href]')].map(a => [a.getAttribute('href').replaceAll('/', ''), a])
                    .find(([name, a]) => a.getAttribute('href') === `/${name}/`
                        && a.querySelector('img')?.alt === `${name}'s profile picture`)?.[0] || ''"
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

    // The link to a post's own photos no longer says that is what it is.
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
        reposted_by: None,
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
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + h * 3600 + m * 60 + sec)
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
}
