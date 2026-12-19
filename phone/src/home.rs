//! The main screen: the post on the monitor, what can be done to it, and how it scrolls. Each site
//! shows only what makes sense for it.

use super::ui::*;
use super::*;
use rune::{Anim, Spring, Transition, icon};

const TALL: f32 = 84.0;
const LOW: f32 = 54.0;

pub fn view(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let top = row().gap(GAP).child(sites(s, w - 52.0 - GAP)).child(glyph(
        s, "accounts",
        "Accounts",
        &icons::PEOPLE,
        (52.0, 52.0),
        |s, _| {
            s.choosing = true;
            s.send("names");
        },
    ));
    let rest = h - 52.0 - GAP;
    let page = if !s.online {
        offline(s, w, rest)
    } else if !st.open {
        closed(s, w, rest)
    } else if st.viewing > 0 {
        viewing(s, w, rest)
    } else {
        playing(s, w, rest)
    };
    col().w(w).h(h).gap(GAP).child(top).child(page)
}

fn sites(s: &Remote, w: f32) -> El {
    let options = [("x", "X", &icons::X), ("ig", "Instagram", &icons::INSTAGRAM)];
    switch(w, 52.0, options, usize::from(s.status.source == "ig"))
}

/// One thing to do, in the middle of an otherwise empty screen.
fn alone(key: &str, w: f32, h: f32, button: El, name: &str, detail: &str) -> El {
    let words = col()
        .items_center()
        .gap(8.0)
        .child(centred(title(name), w - 40.0))
        .child(centred(body(detail, dim()), w - 60.0));
    screen(key, col().w(w).h(h).items_center().justify_center().gap(44.0).child(button).child(words))
}

fn offline(s: &Remote, w: f32, h: f32) -> El {
    if !s.tried {
        let dot = orb("wait", "Connecting", &icons::DESKTOP, dim(), |_, _| {});
        return alone("connecting", w, h, dot, "Connecting", "Looking for the computer");
    }
    let again = orb("retry", "Try again", &icons::OFFLINE, orange(), |s, _| s.send("status"));
    let why = "Check that Tailscale is on, here and on the computer. Tap to try again.";
    alone("offline", w, h, again, "Can't reach the computer", why)
}

fn closed(s: &Remote, w: f32, h: f32) -> El {
    let open = orb("open", "Open", &icons::PLAY, accent(&s.status.source), |s, tx| s.tap("open", tx));
    let site = if s.status.source == "ig" { "Instagram" } else { "X" };
    alone("closed", w, h, open, "Start scrolling", &format!("Opens {site} on the monitor"))
}

fn playing(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let ig = st.source == "ig";
    let post = st.post.clone().unwrap_or_default();
    let like = Deed {
        command: "like",
        name: if post.liked { "Liked" } else { "Like" },
        off: &icons::HEART,
        lit: &icons::HEART_ON,
        on: post.liked,
        color: red(),
    };
    let repost = Deed {
        command: "repost",
        name: if post.reposted { "Reposted" } else { "Repost" },
        off: &icons::REPOST,
        lit: &icons::REPOST,
        on: post.reposted,
        color: green(),
    };
    let open = Deed {
        command: "view",
        name: if post.media == 1 { "Open" } else { "Open all" },
        off: &icons::PHOTOS,
        lit: &icons::PHOTOS_ON,
        on: false,
        color: ink(),
    };
    // A reel already fills the screen, so only a set of photos has more to open.
    let opens = post.media > usize::from(ig);
    let follow = Deed {
        command: "follow",
        name: if post.following { "Following" } else { "Follow" },
        off: &icons::FOLLOW,
        lit: &icons::FOLLOWING,
        on: post.following,
        color: blue(),
    };
    let share = Deed {
        command: "share",
        name: if post.shared { "Sent" } else { "Send to T3" },
        off: &icons::SEND,
        lit: &icons::SEND_ON,
        on: post.shared,
        color: teal(),
    };
    let replies = match post.replies {
        0 => "Open thread".to_owned(),
        n => format!("Thread · {}", count(n)),
    };
    let deeds = [like, repost, follow, share];
    let each = (w - GAP * (deeds.len() - 1) as f32) / deeds.len() as f32;
    let deeds = row().key("deeds").gap(GAP).children(deeds.iter().map(|d| deed(s, d, each, TALL)));
    let half = (w - GAP) / 2.0;
    let media = opens.then(|| wide(s, &open, if ig { w } else { half }, LOW));
    let opening = if ig {
        media
    } else {
        let wide = if opens { half } else { w };
        let thread = surface(press("thread", "Open thread", |s, tx| s.tap("thread", tx)), raised())
            .size(wide, LOW)
            .radius(20.0)
            .child(
                row()
                    .items_center()
                    .gap(9.0)
                    .child(hop(s, "thread", &icons::THREAD, 20.0, ink()))
                    .child(label(replies, ink())),
            );
        Some(row().gap(GAP).child(thread).children(media))
    };
    let rows = match (ig, opening.is_some()) {
        (true, true) => 5.0,
        (false, false) => 3.0,
        _ => 4.0,
    };
    if st.thread {
        // Reading: the same post and buttons, and one way back.
        let stage = (h - TALL - LOW - 64.0 - GAP * 3.0).max(140.0);
        let back = plain("thread", "Back to the feed", (w, 64.0), true, |s, tx| s.tap("thread", tx));
        return screen("thread", col().w(w).h(h).gap(GAP).child(pad(s, w, stage)).child(deeds).child(volume(s, w)).child(back));
    }
    let stage = (h - TALL - LOW * rows - GAP * (rows + 1.0)).max(140.0);
    let mut page = col().w(w).h(h).gap(GAP).child(pad(s, w, stage)).child(deeds).children(opening);
    if ig {
        page = page.child(ratings(s, &post, w));
    }
    screen(&st.source, page.child(pace(s, w)).child(volume(s, w)).child(leaving(s, w)))
}

/// Interested and Not interested, of which at most one is on.
fn ratings(s: &Remote, post: &Post, w: f32) -> El {
    let half = (w - GAP) / 2.0;
    let up = Deed {
        command: "interested",
        name: "Interested",
        off: &icons::THUMB_UP,
        lit: &icons::THUMB_UP_ON,
        on: post.interested,
        color: violet(),
    };
    let down = Deed {
        command: "notinterested",
        name: "Not interested",
        off: &icons::THUMB_DOWN,
        lit: &icons::THUMB_DOWN_ON,
        on: post.disliked,
        color: orange(),
    };
    row().gap(GAP).child(wide(s, &up, half, LOW)).child(wide(s, &down, half, LOW))
}

/// X moves by itself at a speed; Instagram goes from one reel to the next.
fn pace(s: &Remote, w: f32) -> El {
    let st = &s.status;
    let auto = Deed {
        command: "auto",
        name: if st.source == "ig" { "Auto next" } else { "Auto scroll" },
        off: &icons::PLAY,
        lit: &icons::PLAY,
        on: st.auto,
        color: green(),
    };
    if st.source == "ig" {
        let side = 72.0;
        return row()
            .gap(GAP)
            .child(glyph(s, "prev", "Previous", &icons::UP, (side, LOW), |s, tx| s.tap("prev", tx)))
            .child(wide(s, &auto, w - (side + GAP) * 2.0, LOW))
            .child(glyph(s, "next", "Next", &icons::DOWN, (side, LOW), |s, tx| s.tap("next", tx)));
    }
    let half = (w - GAP) / 2.0;
    let step = |key: &'static str, name: &str, i| {
        press(key, name, move |s, tx| s.tap(key, tx)).size(52.0, LOW).child(hop(s, key, i, 18.0, ink()))
    };
    let speed = row()
        .size(half, LOW)
        .radius(20.0)
        .continuous_corners()
        .fill(raised())
        .items_center()
        .justify_between()
        .child(step("slower", "Slower", &icons::MINUS))
        .child(
            col()
                .items_center()
                .child(label(st.speed.to_string(), ink()))
                .child(text("Speed").font(TextStyle::new(11.0, 600.0).lh(13.0)).color(dim())),
        )
        .child(step("faster", "Faster", &icons::PLUS));
    row().gap(GAP).child(wide(s, &auto, half, LOW)).child(speed)
}

/// The speaker's volume: the sign turns the sound off and on, the bar slides. Refresh sits beside it.
fn volume(s: &Remote, w: f32) -> El {
    const SIGN: f32 = 58.0;
    let round = |e: El| surface(e, raised()).size(SIGN, LOW).radius(20.0);
    let st = &s.status;
    let level = st.volume.unwrap_or(0);
    let silent = st.muted || level == 0;
    let (name, sign) = if silent { ("Sound off", &icons::MUTED) } else { ("Sound on", &icons::SOUND) };
    let track = w - (SIGN + GAP) * 2.0;
    let held = s.turning.is_some();
    let words = match st.volume {
        None => "No speaker".to_owned(),
        Some(_) if st.muted => "Sound off".to_owned(),
        Some(level) => format!("{level}%"),
    };
    // Below the words' end the bar covers them, so they are drawn on it once more in black.
    let line = |color: Color| {
        row()
            .size(track, LOW)
            .px(20.0)
            .items_center()
            .justify_between()
            .child(label("Volume", color))
            .child(label(words.clone(), color))
            .absolute(0.0, 0.0)
    };
    let full = if silent { 0.0 } else { track * f32::from(level) / 100.0 };
    let slide = el()
        .key("volume")
        .role("slider")
        .label(format!("Volume {words}"))
        .size(track, LOW)
        .radius(20.0)
        .continuous_corners()
        .clip_rounded(20.0)
        .fill(raised())
        .press_scale(0.985)
        .child(line(ink()))
        .child(
            el().key("level")
                .size(full, LOW)
                .absolute(0.0, 0.0)
                .clip_rounded(0.0)
                .fill(ink())
                .motion(if held { Spring::new(0.05, 0.0) } else { Spring::new(0.3, 0.0) })
                .child(line(black())),
        )
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag_volume(d, tx))
        .touch_drags_at_once();
    row()
        .gap(GAP)
        .child(
            round(press("mute", name, |s, tx| s.tap("mute", tx)))
                .child(hop(s, "mute", sign, 20.0, if silent { dim() } else { ink() })),
        )
        .child(slide)
        .child(round(press("refresh", "Refresh", |s, tx| s.tap("refresh", tx))).child(if st.refreshing {
            turning(&icons::REFRESH, 20.0, ink())
        } else {
            hop(s, "refresh", &icons::REFRESH, 20.0, ink())
        }))
}

/// Two ways to leave: out of sight but ready, or gone altogether.
fn leaving(s: &Remote, w: f32) -> El {
    let half = (w - GAP) / 2.0;
    let way = |key: &'static str, name: &'static str, sign, color: Color| {
        surface(press(key, name, move |s, tx| s.tap(key, tx)), raised())
            .size(half, LOW)
            .radius(20.0)
            .child(row().items_center().gap(9.0).child(hop(s, key, sign, 19.0, color)).child(label(name, color)))
    };
    row()
        .gap(GAP)
        .child(way("quit", "Background", &icons::DOWN, ink()))
        .child(way("exit", "Quit", &icons::POWER, red()))
}

/// The touch pad, showing the post that is on the monitor. It leans with the finger.
fn pad(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let inner = w - 44.0;
    let glow = accent(&st.source);
    // A reel is paused by a tap; on X that opens the post, so it gets a button.
    let plays = st.source == "x" && st.video;
    let timed = timeline(s, w - 24.0);
    let mut face = el()
        .key("pad")
        .role("button")
        .label("Scroll pad")
        .size(w, h)
        .radius(32.0)
        .continuous_corners()
        .clip_rounded(32.0)
        .fill(card())
        .radial_gradient([0.5, -0.1], [w * 1.1, h * 0.9], [(0.0, card().mix(glow, 0.34)), (1.0, card())])
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
        .touch_drags_at_once();
    if let Some(post) = &st.post {
        face = face.child(
            story(post, inner, if plays { inner - 60.0 } else { inner }, (((h - if timed.is_some() { 230.0 } else { 190.0 }) / 23.0) as usize).max(2))
                .key(post.id.clone())
                .absolute(22.0, 22.0)
                .offset(s.pull.0, s.pull.1)
                .offset_motion(if s.held { Anim::INSTANT } else { Spring::new(0.35, 0.25).into() })
                .transition(
                    Transition::asymmetric(
                        Transition::offset(0.0, 46.0 * s.way).combined(Transition::opacity()),
                        Transition::offset(0.0, -46.0 * s.way).combined(Transition::opacity()),
                    )
                    .springs(rune::SpringPair::new(Spring::new(0.38, 0.1), Spring::new(0.18, 0.0))),
                ),
        );
    } else {
        let (name, detail) = if st.signed_out {
            ("Not signed in", "Add your account under Accounts, at the top right.")
        } else {
            ("Loading", "Getting the first posts")
        };
        let words = col()
            .size(w, h)
            .items_center()
            .justify_center()
            .gap(6.0)
            .child(title(name))
            .child(centred(body(detail, dim()), inner));
        face = face.child(words.absolute(0.0, 0.0));
    }
    let play = plays.then(|| play_button(s, 48.0, 20.0).absolute(w - 48.0 - 18.0, 18.0));
    let face = face.children(pulled(s, w)).child(foot(s, w).absolute(0.0, h - 56.0)).children(burst(s, w, h));
    let timed = timed.map(|t| t.absolute(12.0, h - 56.0 - TIMELINE + 6.0));
    el().key("stage").size(w, h).child(face.absolute(0.0, 0.0)).children(timed).children(play)
}

/// What was just switched on, bursting under the finger or in the middle.
fn burst(s: &Remote, w: f32, h: f32) -> Option<El> {
    let (act, n) = s.burst?;
    let (sign, color) = act_look(act);
    let area = s.burst_at.map_or((w, h), |(x, y)| (x.clamp(70.0, w - 70.0) * 2.0, y.clamp(70.0, h - 70.0) * 2.0));
    Some(crate::burst::burst(sign, color, n, 112.0, area))
}

const TIMELINE: f32 = 44.0;

/// The sign in the gap above a post that is being pulled down.
fn pulled(s: &Remote, w: f32) -> Option<El> {
    if s.pulling == 0.0 {
        return None;
    }
    let part = (s.pulling / ENOUGH).min(1.0);
    let (fill, color) = if part < 1.0 { (raised(), ink()) } else { (ink(), black()) };
    let sign = el()
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .fill(fill)
        .opacity(part)
        .scale(0.5 + part * 0.5)
        .child(icon(&icons::REFRESH, 20.0).color(color).rotate(s.pulling / 30.0));
    let gap = s.pull.1;
    Some(row().key("pulled").w(w).absolute(0.0, (gap + 22.0) / 2.0 - 22.0).justify_center().child(sign))
}

/// Where the video on the monitor is. A finger on it goes back and forth.
fn timeline(s: &Remote, w: f32) -> Option<El> {
    let st = &s.status;
    if !st.video || st.length < 1.0 {
        return None;
    }
    let clock = |secs: f32| format!("{}:{:02}", secs as u32 / 60, secs as u32 % 60);
    let long = w - TIME_W * 2.0;
    let done = (st.time / st.length).clamp(0.0, 1.0) * long;
    let (thick, knob) = if s.scrubbing { (8.0, 20.0) } else { (4.0, 12.0) };
    let time = |t: String| row().size(TIME_W, TIMELINE).center().child(small(t, dim()));
    let middle = |h: f32| (TIMELINE - h) / 2.0;
    let quick = Spring::new(if s.scrubbing { 0.05 } else { 0.25 }, 0.0);
    let bar = |key: &str, w: f32, color: Color| {
        el().key(key.to_owned())
            .size(w, thick)
            .radius(thick / 2.0)
            .absolute(TIME_W, middle(thick))
            .fill(color)
            .motion(quick)
    };
    Some(
        el().key("timeline")
            .role("slider")
            .label(format!("{} of {}", clock(st.time), clock(st.length)))
            .size(w, TIMELINE)
            .child(time(clock(st.time)).absolute(0.0, 0.0))
            .child(time(clock(st.length)).absolute(w - TIME_W, 0.0))
            .child(bar("all", long, ink().alpha(0.2)))
            .child(bar("done", done, ink()))
            .child(
                el().key("knob")
                    .size(knob, knob)
                    .radius(knob / 2.0)
                    .absolute(TIME_W + done - knob / 2.0, middle(knob))
                    .fill(ink())
                    .motion(quick),
            )
            .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.scrub(d, tx))
            .touch_drags_at_once(),
    )
}

/// Plays or pauses the video on the monitor.
fn play_button(s: &Remote, size: f32, sign: f32) -> El {
    let (name, i) = if s.status.paused { ("Play", &icons::PLAY) } else { ("Pause", &icons::PAUSE) };
    surface(press("pause", name, |s, tx| s.tap("pause", tx)), ink().alpha(0.14))
        .size(size, size)
        .radius(size / 2.0)
        .child(hop(s, "pause", i, sign, ink()))
}

fn story(post: &Post, w: f32, name_w: f32, lines: usize) -> El {
    let names = col()
        .w(name_w)
        .gap(1.0)
        .child(heading(post.author.clone()).truncate())
        .child(small(format!("@{}", post.handle), dim()).truncate());
    col()
        .w(w)
        .gap(14.0)
        .child(names)
        .child(body(post.text.clone(), ink().alpha(0.88)).w(w).wrap().max_lines(lines))
        .child(small(format!("{} likes", count(post.likes)), dim()))
}

/// What just happened, or else what the pad does.
fn foot(s: &Remote, w: f32) -> El {
    let st = &s.status;
    let (i, words, color) = if !s.toast.is_empty() {
        (None, s.toast.clone(), ink())
    } else if s.pulling > 0.0 {
        let words = if s.pulling < ENOUGH { "Pull to refresh" } else { "Let go to refresh" };
        (Some(&icons::REFRESH), words.to_owned(), ink())
    } else if !st.note.is_empty() {
        (None, st.note.clone(), orange())
    } else if st.paused && (st.source == "ig" || st.thread) {
        (Some(&icons::PLAY), "Paused. Tap to play".to_owned(), ink())
    } else if st.thread && st.video {
        (Some(&icons::PAUSE), "Swipe to read, tap to pause".to_owned(), dim())
    } else if st.thread {
        (Some(&icons::THREAD), "Swipe to read, tap to go back".to_owned(), dim())
    } else if st.source == "x" && st.post.as_ref().is_some_and(|p| p.media > 0) {
        (Some(&icons::PHOTOS), "Tap to open, swipe left for media".to_owned(), dim())
    } else if st.source == "x" {
        (Some(&icons::THREAD), "Tap to open, double tap to like".to_owned(), dim())
    } else {
        (Some(&icons::PAUSE), "Tap to pause, double tap to like".to_owned(), dim())
    };
    let mut line = row().items_center().gap(7.0);
    if let Some(i) = i {
        line = line.child(icon(i, 13.0).color(color));
    }
    let line = line
        .child(small(words.clone(), color).max_lines(2))
        .key(words)
        .transition(Transition::opacity());
    row().size(w, 56.0).px(22.0).items_center().justify_center().child(line)
}

/// One post's photos, open on the monitor.
fn viewing(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let many = st.post.as_ref().map_or(1, |p| p.media).max(1);
    let stage = h - LOW - 64.0 - GAP * 2.0;
    let dots = (0..many.min(12)).filter(|_| many > 1).map(|i| {
        let here = i + 1 == st.viewing;
        el().key(format!("dot{i}"))
            .size(if here { 26.0 } else { 8.0 }, 8.0)
            .radius(4.0)
            .fill(if here { ink() } else { ink().alpha(0.25) })
            .motion(Spring::new(0.35, 0.2))
    });
    let face = el()
        .key("pad")
        .role("button")
        .label("Photo pad")
        .size(w, stage)
        .radius(32.0)
        .continuous_corners()
        .fill(card())
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
        .touch_drags_at_once()
        .child(
            col()
                .size(w, stage)
                .items_center()
                .justify_center()
                .gap(22.0)
                .child(if st.video {
                    // The whole pad is the button; this only says what it does.
                    let i = if st.paused { &icons::PLAY } else { &icons::PAUSE };
                    el().size(96.0, 96.0).radius(48.0).center().fill(ink().alpha(0.14)).child(hop(s, "pause", i, 36.0, ink()))
                } else {
                    icon(&icons::PHOTOS_ON, 44.0).color(ink())
                })
                .child(title(if many > 1 { format!("{} of {many}", st.viewing) } else { "Open on the monitor".to_owned() }))
                .child(row().gap(7.0).children(dots.collect::<Vec<_>>()))
                .children(match (many > 1, st.video) {
                    (true, true) => Some("Swipe for the next one, tap to pause"),
                    (true, false) => Some("Swipe for the next one"),
                    (false, true) => Some("Tap to pause"),
                    (false, false) => None,
                }
                .map(|hint| body(if st.paused && st.video { "Paused. Tap to play" } else { hint }, dim())))
        )
        .children(burst(s, w, stage));
    let timed = timeline(s, w - 24.0).map(|t| t.absolute(12.0, stage - TIMELINE - 16.0));
    let face = el().key("stage").size(w, stage).child(face.absolute(0.0, 0.0)).children(timed);
    let name = if st.thread { "Back to the thread" } else { "Back to the feed" };
    let back = |w| plain("view", name, (w, 64.0), true, |s, tx| s.tap("view", tx));
    if many == 1 {
        return screen("viewing", col().w(w).h(h).gap(GAP).child(face).child(volume(s, w)).child(back(w)));
    }
    let side = 72.0;
    let bar = row()
        .gap(GAP)
        .child(glyph(s, "prev", "Previous", &icons::LEFT, (side, 64.0), |s, tx| s.tap("prev", tx)))
        .child(back(w - (side + GAP) * 2.0))
        .child(glyph(s, "next", "Next", &icons::RIGHT, (side, 64.0), |s, tx| s.tap("next", tx)));
    screen("viewing", col().w(w).h(h).gap(GAP).child(face).child(volume(s, w)).child(bar))
}

fn act_look(act: &str) -> (&'static rune::Icon, Color) {
    match act {
        "like" => (&icons::HEART_ON, red()),
        "repost" => (&icons::REPOST, green()),
        "follow" => (&icons::FOLLOWING, blue()),
        "share" => (&icons::SEND_ON, teal()),
        "interested" => (&icons::THUMB_UP_ON, violet()),
        _ => (&icons::THUMB_DOWN_ON, orange()),
    }
}
